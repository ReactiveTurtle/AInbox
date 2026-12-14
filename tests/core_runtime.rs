//! Real CLI subprocess scenario; only staged own executable/SQLite and loopback HTTP.
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn start(executable: &Path, cwd: &Path, port: u16) -> Process {
    Process(
        Command::new(executable)
            .args(["serve-core", &format!("127.0.0.1:{port}")])
            .current_dir(cwd)
            // A core accidentally using legacy startup must fail; these are fixture-only, not real secrets.
            .env(
                "AINBOX_DATABASE_URL",
                "postgresql://fixture:fixture@127.0.0.1:1/unused",
            )
            .env("AINBOX_LOCAL_URL", "http://127.0.0.1:1")
            .env("AINBOX_LOCAL_PASSWORD", "fixture")
            .env_remove("AINBOX_LOG_DIRECTORY")
            .env_remove("AINBOX_UI_DIR")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}
async fn ready(client: &Client, base: &str, child: &mut Process) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "Core exited before becoming ready"
            );
            if let Ok(response) = client.get(format!("{base}/health")).send().await
                && response.status() == 200
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Core did not become ready");
}

#[tokio::test]
async fn cli_core_uses_adjacent_sqlite_ignores_legacy_connections_and_survives_restart() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/core-runtime")
        .join(ainbox::service::generate_token().unwrap());
    let app = root.join("приложение с пробелами");
    let cwd = root.join("другой рабочий каталог");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let executable = app.join(if cfg!(windows) {
        "ainbox.exe"
    } else {
        "ainbox"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_ainbox"), &executable).unwrap();
    // Reserve an ephemeral address; only our child is started and stopped.
    let reserve = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserve.local_addr().unwrap().port();
    drop(reserve);
    let base = format!("http://127.0.0.1:{port}");
    let client = Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    let mut child = start(&executable, &cwd, port);
    ready(&client, &base, &mut child).await;
    let registration: Value = client
        .post(format!("{base}/v1/integrations"))
        .json(&json!({"name":"CLI fixture","apiBaseUrl":"http://127.0.0.1:1/provider/"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = registration["token"].as_str().unwrap();
    let saved: Value = client.post(format!("{base}/v1/notifications")).bearer_auth(token)
        .json(&json!({"externalId":"restart-event","title":"Fixture","message":"Сохранено в файле 😀","sessionId":null}))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert!(app.join("ainbox.sqlite3").is_file());
    assert!(!cwd.join("ainbox.sqlite3").exists());
    assert_eq!(
        client
            .get(format!("{base}/admin/inbox"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    drop(child); // Abrupt stop after acknowledged commit, not a graceful checkpoint.
    let mut restarted = start(&executable, &cwd, port);
    ready(&client, &base, &mut restarted).await;
    let list: Value = client
        .get(format!("{base}/v1/inbox"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["items"], json!([saved]));
    let info: Value = client
        .get(format!("{base}/v1/integrations/current"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["id"], registration["id"]);
    assert!(info.get("token").is_none());
    assert_eq!(
        client
            .delete(format!("{base}/v1/integrations/current"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        client
            .get(format!("{base}/v1/inbox"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    drop(restarted);
    let invalid = Command::new(&executable)
        .args(["serve-core", "0.0.0.0:0"])
        .current_dir(&cwd)
        .env_remove("AINBOX_LOG_DIRECTORY")
        .output()
        .unwrap();
    assert!(!invalid.status.success());
}
