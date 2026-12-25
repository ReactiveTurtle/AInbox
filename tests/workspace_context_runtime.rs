//! Opt-in real core/SQLite + fresh Angular + visible Chrome, no working installation.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Core(Child);
impl Core {
    fn stop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
        }
        self.0.wait().unwrap();
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.stop();
    }
}
struct Browser(Child);
impl Browser {
    fn stop(&mut self) {
        if self.0.try_wait().unwrap().is_some() {
            return;
        }
        if let Some(mut stdin) = self.0.stdin.take() {
            let _ = stdin.write_all(b"cancel\n");
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if self.0.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if self.0.try_wait().unwrap().is_none() {
            let _ = Command::new("taskkill.exe")
                .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                .status();
        }
        self.0.wait().unwrap();
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.stop();
    }
}
fn start(exe: &Path, ui: &Path, cwd: &Path, address: &str, log: &Path) -> Core {
    let file = std::fs::File::create(log).unwrap();
    let mut command = Command::new(exe);
    command
        .args(["serve-core", address])
        .current_dir(cwd)
        .stdout(Stdio::from(file.try_clone().unwrap()))
        .stderr(Stdio::from(file));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("AINBOX_") {
            command.env_remove(name);
        }
    }
    command.env("AINBOX_UI_DIR", ui);
    Core(command.spawn().unwrap())
}
async fn ready(core: &mut Core, client: &reqwest::Client, origin: &str) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            assert!(core.0.try_wait().unwrap().is_none(), "owned core exited");
            if let Ok(response) = client.get(format!("{origin}/health")).send().await
                && response.status() == 200
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("own core readiness");
}
#[tokio::test]
#[ignore = "Owned core, visible Chrome and staged assets; use verify-inbox-context.ps1"]
async fn real_owner_inbox_context_navigation_and_read_only_projection() {
    assert!(std::env::var_os("BOY_SCOUT_VERIFY_SESSION").is_some());
    let out = PathBuf::from(std::env::var_os("AINBOX_CONTEXT_RUNTIME_OUTPUT").unwrap());
    let ui = PathBuf::from(std::env::var_os("AINBOX_CONTEXT_RUNTIME_UI").unwrap());
    let directory = out.join("owned-app");
    let cwd = out.join("different-cwd");
    std::fs::create_dir(&directory).unwrap();
    std::fs::create_dir(&cwd).unwrap();
    let executable = directory.join("ainbox.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_ainbox"), &executable).unwrap();
    let reserve = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserve.local_addr().unwrap().to_string();
    drop(reserve);
    let origin = format!("http://{address}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let mut core = start(&executable, &ui, &cwd, &address, &out.join("core.log"));
    ready(&mut core, &client, &origin).await;
    let core_pid = core.0.id();
    let mut browser = Browser(
        Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/check-inbox-context.cjs"))
            .arg(std::env::var_os("AINBOX_CONTEXT_RUNTIME_PLAYWRIGHT").unwrap())
            .arg(&origin)
            .arg(&out)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let exit = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            if let Some(exit) = browser.0.try_wait().unwrap() {
                break exit;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    if exit.is_err() {
        browser.stop();
    }
    assert!(
        exit.expect("own browser deadline").success(),
        "see browser-receipt.json"
    );
    let browser_receipt: Value =
        serde_json::from_slice(&std::fs::read(out.join("browser-receipt.json")).unwrap()).unwrap();
    assert_eq!(browser_receipt["status"], "passed");
    assert_eq!(browser_receipt["chromeExited"], true);
    assert_eq!(browser_receipt["profileRemoved"], true);
    core.stop();
    core = start(
        &executable,
        &ui,
        &cwd,
        &address,
        &out.join("restarted-core.log"),
    );
    ready(&mut core, &client, &origin).await;
    let response: Value = client
        .post(format!("{origin}/admin/auth/login"))
        .header("origin", &origin)
        .header("x-ainbox-admin", "1")
        .json(&json!({"login":"ContextOwner","password":"isolated context fixture password 2026"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_restarted_history(&client, &origin, response["sessionToken"].as_str().unwrap()).await;
    core.stop();
    assert_persisted_reads(&directory, &cwd);
    std::fs::write(out.join("runtime-receipt.json"),serde_json::to_vec_pretty(&json!({"status":"passed","corePid":core_pid,"ownCoresStopped":true,
        "actualRustSqliteAndAngular":true,"contextPersistsAfterRestart":true,"readOnlyInspectionDidNotApplyActions":true,
        "exactlyTwoExplicitReads":true,"databaseAdjacentToOwnExecutable":true,"realTelegramCalls":0,"nativeModelCalls":0,"workingRestarts":0})).unwrap()).unwrap();
}

async fn assert_restarted_history(client: &reqwest::Client, origin: &str, token: &str) {
    let page: Value = client
        .get(format!("{origin}/admin/inbox?history=true"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = page["items"].as_array().unwrap();
    let question = items
        .iter()
        .find(|row| row["requestId"] == "req_context_a")
        .unwrap();
    assert_eq!(question["sessionTitle"], "Оплата · проект A");
    assert_eq!(question["questionFields"][0]["title"], "Куда выкладываем?");
    assert_eq!(question["status"], "pending");
    assert!(question["readAtMillis"].as_i64().unwrap() > 0);
    let active: Value = client
        .get(format!("{origin}/admin/inbox"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(active["items"].as_array().unwrap().len(), 2);
    assert!(
        active["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["readAtMillis"].is_null()
                && row["requestId"] != "req_context_a"
                && row["kind"] != "completion")
    );
}

fn assert_persisted_reads(directory: &Path, cwd: &Path) {
    assert!(!cwd.join("ainbox.sqlite3").exists());
    let db = rusqlite::Connection::open_with_flags(
        directory.join("ainbox.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM owner_account", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM consumer_actions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM notifications WHERE read_at_millis IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}
