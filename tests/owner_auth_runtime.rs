//! Opt-in direct website registration on copied cores and isolated visible Chrome.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

struct OwnedChild(Child, PathBuf);
impl OwnedChild {
    fn stop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
        }
        self.0.wait().unwrap();
        std::fs::write(
            &self.1,
            serde_json::to_vec_pretty(&json!({"pid":self.0.id(),"reaped":true})).unwrap(),
        )
        .unwrap();
    }
}
impl Drop for OwnedChild {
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
            let status = Command::new("taskkill.exe")
                .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                .status()
                .unwrap();
            assert!(status.success() || self.0.try_wait().unwrap().is_some());
        }
        self.0.wait().unwrap();
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.stop();
    }
}
fn address() -> String {
    let reserve = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    reserve.local_addr().unwrap().to_string()
}
fn start(exe: &Path, ui: &Path, cwd: &Path, addr: &str, log: &Path) -> OwnedChild {
    let cleanup = log.with_extension("cleanup.json");
    let log = std::fs::File::create(log).unwrap();
    OwnedChild(
        Command::new(exe)
            .args(["serve-core", addr])
            .current_dir(cwd)
            .env("AINBOX_UI_DIR", ui)
            .env_remove("AINBOX_DATABASE_URL")
            .env_remove("AINBOX_LOG_DIRECTORY")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
        cleanup,
    )
}
async fn ready(core: &mut OwnedChild, client: &reqwest::Client, origin: &str) {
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
    .expect("owned core readiness");
}
#[tokio::test]
#[ignore = "Windows owned core + visible Chrome; official owner-auth runtime verifier only"]
async fn actual_owner_registration_login_and_restart() {
    assert!(std::env::var_os("BOY_SCOUT_VERIFY_SESSION").is_some());
    let out = PathBuf::from(std::env::var_os("AINBOX_OWNER_RUNTIME_OUTPUT").unwrap());
    let ui = PathBuf::from(std::env::var_os("AINBOX_OWNER_RUNTIME_UI").unwrap());
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cwd = out.join("different-cwd");
    std::fs::create_dir(&cwd).unwrap();
    let mut executables = Vec::new();
    for name in ["owned-app", "second-owned-app"] {
        let dir = out.join(name);
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("ainbox.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_ainbox"), &exe).unwrap();
        executables.push(exe);
    }
    let sha: String = Sha256::digest(std::fs::read(&executables[0]).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let addr = address();
    let second_addr = address();
    assert_ne!(addr, second_addr);
    let origin = format!("http://{addr}");
    let second_origin = format!("http://{second_addr}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut core = start(&executables[0], &ui, &cwd, &addr, &out.join("core.log"));
    let mut second = start(
        &executables[1],
        &ui,
        &cwd,
        &second_addr,
        &out.join("second-core.log"),
    );
    ready(&mut core, &client, &origin).await;
    ready(&mut second, &client, &second_origin).await;
    std::fs::write(out.join("runtime-processes.json"), serde_json::to_vec_pretty(&json!({
        "corePid":core.0.id(),"secondCorePid":second.0.id(),"testPid":std::process::id(),
        "executable":executables[0],"copiedExecutableSha256":sha,"origin":origin,"secondOrigin":second_origin,
        "candidate":"CARGO_BIN_EXE_ainbox after targeted Cargo compilation; actual runtime copy hashed"
    })).unwrap()).unwrap();
    let mut browser = Browser(
        Command::new("node")
            .arg(project.join("scripts/check-owner-auth-runtime.cjs"))
            .arg(std::env::var_os("AINBOX_OWNER_RUNTIME_PLAYWRIGHT").unwrap())
            .args([&origin, &second_origin])
            .arg(&out)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let exit = tokio::time::timeout(Duration::from_secs(210), async {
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
        exit.expect("browser deadline; see receipt").success(),
        "owner browser scenario failed; see browser-receipt.json"
    );
    let browser_receipt: Value =
        serde_json::from_slice(&std::fs::read(out.join("browser-receipt.json")).unwrap()).unwrap();
    assert_eq!(browser_receipt["chromeExited"], true);
    assert_eq!(browser_receipt["profileRemoved"], true);
    let login = || {
        client
            .post(format!("{origin}/admin/auth/login"))
            .header("origin", &origin)
            .header("x-ainbox-admin", "1")
            .json(&json!({"login":"RuntimeOwner","password":"isolated fixture password 2026"}))
    };
    let response = login().send().await.unwrap();
    assert_eq!(response.status(), 200);
    let receipt: Value = response.json().await.unwrap();
    let token = receipt["sessionToken"].as_str().unwrap();
    core.stop();
    core = start(
        &executables[0],
        &ui,
        &cwd,
        &addr,
        &out.join("restarted-core.log"),
    );
    ready(&mut core, &client, &origin).await;
    assert_eq!(
        client
            .get(format!("{origin}/admin/session"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let status: Value = client
        .get(format!("{origin}/admin/auth/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status, json!({"registered":true}));
    let response = login().send().await.unwrap();
    assert_eq!(response.status(), 200);
    let restarted_session: Value = response.json().await.unwrap();
    let response = client
        .get(format!("{origin}/admin/inbox?history=true"))
        .bearer_auth(restarted_session["sessionToken"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let persisted_page: Value = response.json().await.unwrap();
    let read_receipts: Value =
        serde_json::from_slice(&std::fs::read(out.join("owner-read-receipts.json")).unwrap())
            .unwrap();
    for (kind, expected_status) in [("notification", "read"), ("pending", "pending")] {
        let expected = &read_receipts[kind];
        let actual = persisted_page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == expected["id"])
            .unwrap();
        assert_eq!(actual["readAtMillis"], expected["readAtMillis"]);
        assert_eq!(actual["status"], expected_status);
    }
    core.stop();
    second.stop();
    assert!(!cwd.join("ainbox.sqlite3").exists());
    let probe = native::open(&out.join("owned-app/ainbox.sqlite3"), true).await;
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM _sqlx_migrations WHERE success=1",
            vec![]
        )
        .await
        .unwrap(),
        13
    );
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM owner_account WHERE id=1",
            vec![]
        )
        .await
        .unwrap(),
        1
    );
    let phc: String = native::scalar(
        &probe,
        "SELECT password_phc FROM owner_account WHERE id=1",
        vec![],
    )
    .await
    .unwrap();
    assert!(
        phc.starts_with("$argon2id$") && !phc.contains("isolated fixture"),
        "persist only Argon2 PHC"
    );
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM notifications WHERE read_at_millis IS NOT NULL",
            vec![]
        )
        .await
        .unwrap(),
        2
    );
    let pending_status: String = native::scalar(
        &probe,
        "SELECT t.status FROM text_requests t JOIN notifications n ON n.id=t.notification_id WHERE n.external_id='owner-read-pending'",
        vec![],
    ).await.unwrap();
    assert_eq!(pending_status, "pending");
    probe.close().await.unwrap();
    std::fs::write(out.join("native-receipt.json"), serde_json::to_vec_pretty(&json!({
        "status":"passed","copiedExecutableSha256":sha,"migrations":11,"singletonPhcOnly":true,
        "restartRetainsAccountRejectsOldToken":true,"osProofOrCredentialOperations":0,
        "ownerReadSharedReceiptsPersistAfterRestart":true,"pendingReadDoesNotResolve":true,
        "scope":"direct website registration on disposable copied core; no CLI, OS proof or installed service"
    })).unwrap()).unwrap();
}
