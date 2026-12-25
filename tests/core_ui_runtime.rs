//! Opt-in visible Chrome on production routers, disposable SQLite and Memory LocalAdmin.
//! The copied executable is checked locked only: no Windows credential operations.
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{
        InboxService,
        admin::{LocalAdmin, prepare_grant},
        consumer_admin::{self, ConsumerAdminRepository},
        http,
        integration_admin::{self, IntegrationAdminRepository},
        workspace,
    },
    sqlite::SqliteInbox,
};
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<HashMap<String, String>>>);
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(name.into(), value.into());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}
// Node owns launchServer's Chrome tree. Give its finally block time to close Chrome
// before falling back to the exact still-live child tree (never a Chrome-name kill).
struct OwnedBrowser(Child);
impl OwnedBrowser {
    fn shutdown(&mut self) -> bool {
        if self.0.try_wait().unwrap().is_some() {
            return false;
        }
        if let Some(mut stdin) = self.0.stdin.take() {
            let _ = stdin.write_all(b"cancel\n");
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while std::time::Instant::now() < deadline {
            if self.0.try_wait().unwrap().is_some() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Keep the Child handle and recheck liveness immediately before taskkill.
        if self.0.try_wait().unwrap().is_none() {
            #[cfg(windows)]
            {
                let result = Command::new("taskkill.exe")
                    .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                    .status()
                    .expect("owned Node tree fallback could not start");
                assert!(
                    result.success() || self.0.try_wait().unwrap().is_some(),
                    "owned Node tree fallback failed"
                );
            }
            #[cfg(not(windows))]
            self.0.kill().expect("owned Node fallback failed");
        }
        self.0.wait().expect("reap owned Node after tree fallback");
        true
    }
}
impl Drop for OwnedBrowser {
    fn drop(&mut self) {
        self.shutdown();
    }
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct GrantFile(PathBuf);
impl Drop for GrantFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[tokio::test]
#[ignore = "visible Chrome opt-in; use scripts/verify-core-ui-runtime.ps1 under invoke-verify"]
async fn native_consumer_ui_and_copied_core_locked_screen() {
    assert!(std::env::var_os("BOY_SCOUT_VERIFY_SESSION").is_some());
    // The owning script creates this unique directory with an owner-only ACL first.
    let output = PathBuf::from(std::env::var_os("AINBOX_UI_TEST_OUTPUT").unwrap());
    let ui = PathBuf::from(std::env::var_os("AINBOX_UI_TEST_ASSETS").unwrap());
    let module = std::env::var_os("AINBOX_UI_TEST_PLAYWRIGHT").unwrap();
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = output.join("fixture.sqlite3");
    assert!(!path.exists());
    let db = SqliteInbox::open(&path).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let secrets = Memory::default();
    let grant = GrantFile(output.join("open.html"));
    prepare_grant(&secrets, &origin, &grant.0).unwrap();
    let admin = Arc::new(
        LocalAdmin::new(secrets, origin.clone())
            .unwrap()
            .with_landing("/?view=consumers")
            .unwrap(),
    );
    let app = http::with_ui(
        http::core_router(InboxService::new(db.clone()))
            .merge(admin.clone().routes())
            .merge(workspace::routes(db.clone(), admin.clone()))
            .merge(consumer_admin::routes(db.clone(), admin.clone()))
            .merge(integration_admin::routes(db.clone(), admin)),
        &ui,
    );
    let mut server = Server(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let app_dir = output.join("owned app");
    let cwd = output.join("different cwd");
    std::fs::create_dir(&app_dir).unwrap();
    std::fs::create_dir(&cwd).unwrap();
    let executable = app_dir.join("ainbox.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_ainbox"), &executable).unwrap();
    let reserve = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserve.local_addr().unwrap();
    drop(reserve);
    let locked_origin = format!("http://{address}");
    let log = std::fs::File::create(output.join("copied-core.log")).unwrap();
    let mut core = OwnedChild(
        Command::new(&executable)
            .args(["serve-core", &address.to_string()])
            .current_dir(&cwd)
            .env("AINBOX_UI_DIR", &ui)
            .env_remove("AINBOX_DATABASE_URL")
            .env_remove("AINBOX_LOG_DIRECTORY")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    );
    std::fs::write(
        output.join("processes.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "nativeTestPid": std::process::id(), "corePid": core.0.id(),
            "executable": executable, "args": ["serve-core", address.to_string()],
            "cwd": cwd, "fixtureOrigin": origin, "lockedOrigin": locked_origin,
            "candidateSha256": std::env::var("AINBOX_UI_TEST_CANDIDATE_SHA256").unwrap(),
        }))
        .unwrap(),
    )
    .unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            assert!(core.0.try_wait().unwrap().is_none(), "copied core exited");
            if let Ok(response) = client.get(format!("{locked_origin}/health")).send().await
                && response.status() == 200
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("copied core readiness");
    let mut browser = OwnedBrowser(
        Command::new("node")
            .arg(project.join("scripts/check-core-ui-runtime.cjs"))
            .arg(module)
            .args([&origin, &locked_origin])
            .arg(&grant.0)
            .arg(&output)
            .current_dir(&project)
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
        browser.shutdown();
    }
    let exit = exit.expect("browser scenario timed out; no automatic retry");
    assert!(
        exit.success(),
        "Chrome scenario failed; see browser-receipt.json"
    );
    drop(grant);
    assert!(app_dir.join("ainbox.sqlite3").is_file());
    assert!(!cwd.join("ainbox.sqlite3").exists());
    drop(core);
    server.0.abort();
    let _ = (&mut server.0).await;
    db.close().await;
    let reopened = SqliteInbox::open(&path).await.unwrap();
    let clients = reopened.list_inbox_clients().await.unwrap();
    assert_eq!(clients.len(), 2);
    assert_eq!(clients[0].name, "Native UI fixture");
    assert!(clients[0].revoked_at_millis.is_some());
    assert_eq!(clients[0].grants.len(), 1);
    assert!(!clients[0].grants[0].can_mark_read);
    assert_eq!(clients[1].name, "Native UI source");
    assert!(clients[1].revoked_at_millis.is_none());
    assert!(clients[1].grants.is_empty());
    let producers = reopened.list_producer_registrations().await.unwrap();
    assert_eq!(producers.len(), 2);
    assert!(producers[0].revoked_at_millis.is_some());
    assert!(producers[1].revoked_at_millis.is_none());
    reopened.close().await;
    std::fs::write(
        output.join("reopen.json"),
        r#"{"passed":true,"assertions":["UI-created and self-registered Consumers remain separate","edited grant preserved","Consumer and Producer revocations preserved independently","same-name Producer registrations retained","copied exe adjacent SQLite, not cwd"]}"#,
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "visible blank Chrome timeout probe; use official invoke-verify"]
async fn owned_chrome_timeout_cleanup() {
    assert!(std::env::var_os("BOY_SCOUT_VERIFY_SESSION").is_some());
    let output = PathBuf::from(std::env::var_os("AINBOX_UI_TEST_OUTPUT").unwrap());
    let mut browser = OwnedBrowser(
        Command::new("node")
            .arg(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/check-core-ui-runtime.cjs"),
            )
            .arg(std::env::var_os("AINBOX_UI_TEST_PLAYWRIGHT").unwrap())
            .args(["http://127.0.0.1:1", "http://127.0.0.1:1", "unused"])
            .arg(&output)
            .env("AINBOX_UI_TEST_TIMEOUT_PROBE", "1")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        while !output.join("timeout-ready.json").exists() {
            assert!(browser.0.try_wait().unwrap().is_none(), "probe Node exited");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("blank Chrome probe readiness");
    let ready: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("timeout-ready.json")).unwrap()).unwrap();
    assert_eq!(ready["nodePid"], browser.0.id());
    assert_eq!(ready["url"], "about:blank");
    let timed_out = tokio::time::timeout(Duration::from_millis(200), async {
        while browser.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(timed_out.is_err(), "injected outer timeout must trigger");
    assert!(
        !browser.shutdown(),
        "probe must exercise cooperative cleanup"
    );
    assert!(browser.0.try_wait().unwrap().is_some(), "Node reaped");
    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("browser-receipt.json")).unwrap())
            .unwrap();
    assert_eq!(receipt["cancelled"], true);
    assert_eq!(receipt["status"], "failed"); // Cancellation must not pass the UI scenario.
    assert_eq!(receipt["chromeExited"], true);
    assert_eq!(receipt["profileRemoved"], true);
    assert!(!PathBuf::from(ready["profile"].as_str().unwrap()).exists());
    assert_eq!(receipt["ownerCreatePosts"], 0);
    assert_eq!(receipt["operations"], serde_json::json!([]));
}

#[tokio::test]
#[ignore = "visible Chrome + real core + production JS, stub native context; official verifier only"]
async fn native_integration_policy_completion_pipeline() {
    assert!(std::env::var_os("BOY_SCOUT_VERIFY_SESSION").is_some());
    let output = PathBuf::from(std::env::var_os("AINBOX_UI_TEST_OUTPUT").unwrap());
    let ui = PathBuf::from(std::env::var_os("AINBOX_UI_TEST_ASSETS").unwrap());
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = output.join("policy-fixture.sqlite3");
    assert!(!path.exists());
    let db = SqliteInbox::open(&path).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let secrets = Memory::default();
    let grant = GrantFile(output.join("open.html"));
    prepare_grant(&secrets, &origin, &grant.0).unwrap();
    let admin = Arc::new(
        LocalAdmin::new(secrets, origin.clone())
            .unwrap()
            .with_landing("/?view=consumers")
            .unwrap(),
    );
    let app = http::with_ui(
        http::core_router(InboxService::new(db.clone()))
            .merge(admin.clone().routes())
            .merge(consumer_admin::routes(db.clone(), admin.clone()))
            .merge(integration_admin::routes(db.clone(), admin)),
        &ui,
    );
    let mut server = Server(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let mut browser = OwnedBrowser(
        Command::new("node")
            .arg(project.join("scripts/check-integration-policy-core.cjs"))
            .arg(std::env::var_os("AINBOX_UI_TEST_PLAYWRIGHT").unwrap())
            .arg(&origin)
            .arg(&grant.0)
            .arg(&output)
            .current_dir(&project)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    std::fs::write(output.join("processes.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "nativeTestPid":std::process::id(), "nodePid":browser.0.id(), "fixtureOrigin":origin,
        "scope":"production Rust/SQLite/Angular/plugin JS; stub public native context; no Windows credentials"
    })).unwrap()).unwrap();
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
        browser.shutdown();
    }
    assert!(
        exit.expect("policy scenario timeout; no retry").success(),
        "see policy-browser-receipt.json"
    );
    drop(grant);
    server.0.abort();
    let _ = (&mut server.0).await;
    db.close().await;
    let probe = native::open(&path, true).await;
    let refs: Vec<String> = native::scalars(
        &probe,
        "SELECT source_ref FROM integration_items ORDER BY notification_id",
    )
    .await
    .unwrap();
    assert_eq!(
        refs.len(),
        2,
        "exactly root and future child admitted, never backlog"
    );
    let refs: Vec<serde_json::Value> = refs
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    assert_eq!(
        refs,
        serde_json::json!([
            {"projectId":"project_policy","sessionId":"ses_root","messageId":"msg_root"},
            {"projectId":"project_policy","sessionId":"ses_child","messageId":"msg_new"}
        ])
        .as_array()
        .unwrap()
        .clone()
    );
    probe.close().await.unwrap();
    std::fs::write(
        output.join("sqlite-proof.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "passed":true,"admissionCount":2,"sourceRefs":refs,"reopenedReadOnly":true
        }))
        .unwrap(),
    )
    .unwrap();
}
