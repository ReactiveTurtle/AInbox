//! Own state only. The native process test opts into its own OS-store entry.
use ainbox_telegram::{Error, secrets::SecretStore, setup::Setup};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<BTreeMap<String, String>>>);
impl SecretStore for Memory {
    fn get(&self, key: &str) -> Result<Option<String>, Error> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), Error> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
}
fn directory() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/native-background-fixtures")
        .join(ainbox::service::generate_token().unwrap())
        .join("state with spaces");
    std::fs::create_dir_all(&path).unwrap();
    path
}
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap()
}

#[tokio::test]
async fn shared_host_uses_one_owner_and_releases_it_after_graceful_stop() {
    let directory = directory();
    let secrets = Memory::default();
    let mut setup = Setup::open(&directory, Some("http://127.0.0.1:1/"), secrets.clone())
        .await
        .unwrap();
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    drop(socket);
    let key = format!("ainbox_control_{}", "a".repeat(64));
    let binding = setup.configure_control(&origin, key.clone()).await.unwrap();
    let (ready, observed) = tokio::sync::oneshot::channel();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let host = tokio::spawn(ainbox_telegram::server::serve(
        setup,
        move |_| {
            let _ = ready.send(());
            Ok(())
        },
        async {
            let _ = stopped.await;
        },
    ));
    observed.await.unwrap();
    let status = client()
        .get(format!("{origin}/control/v1/status"))
        .bearer_auth(&key)
        .header("x-ainbox-control-instance", &binding.instance_id)
        .send()
        .await
        .unwrap();
    assert_eq!(status.status(), 200);
    let body: Value = status.json().await.unwrap();
    assert_eq!(body["setup"]["registration"], "notRegistered");
    assert!(body["setup"]["delivery"].is_null());
    assert!(matches!(
        Setup::open(&directory, None, secrets.clone()).await,
        Err(Error::AlreadyRunning)
    ));
    stop.send(()).unwrap();
    host.await.unwrap().unwrap();
    Setup::open(&directory, None, secrets)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
}

#[tokio::test]
async fn shared_host_refuses_foreign_listener_without_rebinding_or_retaining_state_lock() {
    let directory = directory();
    let secrets = Memory::default();
    let mut setup = Setup::open(&directory, Some("http://127.0.0.1:1/"), secrets.clone())
        .await
        .unwrap();
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    setup
        .configure_control(&origin, format!("ainbox_control_{}", "b".repeat(64)))
        .await
        .unwrap();
    let result = ainbox_telegram::server::serve(
        setup,
        |_| panic!("Foreign listener must prevent readiness"),
        std::future::pending(),
    )
    .await;
    assert!(matches!(result, Err(Error::Unavailable)));
    Setup::open(&directory, None, secrets)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    assert!(socket.local_addr().is_ok());
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires staged native GUI binary; one own temporary OS credential, no Bot/core/startup writes"]
async fn native_gui_host_survives_without_console_restarts_and_refuses_a_second_owner() {
    use ainbox_telegram::secrets::WindowsSecrets;
    use std::{
        process::{Child, Command, Stdio},
        time::Instant,
    };
    struct OwnChild(Child);
    impl Drop for OwnChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    struct OwnSecret(String);
    impl Drop for OwnSecret {
        fn drop(&mut self) {
            if let Ok(entry) = keyring::Entry::new("AInbox Telegram Consumer", &self.0) {
                let _ = entry.delete_credential();
            }
        }
    }
    let exe = PathBuf::from(
        std::env::var_os("AINBOX_TELEGRAM_BACKGROUND_TEST_EXE").expect("Use owning verifier"),
    );
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts/native-background");
    assert!(exe.starts_with(&root) && exe.file_name().unwrap() == "ainbox-telegram-background.exe");
    let pe = std::fs::read(&exe).unwrap();
    let offset = u32::from_le_bytes(pe[60..64].try_into().unwrap()) as usize;
    assert_eq!(&pe[offset..offset + 4], b"PE\0\0");
    assert_eq!(
        u16::from_le_bytes(pe[offset + 24 + 68..offset + 24 + 70].try_into().unwrap()),
        2,
        "Must be Windows GUI subsystem"
    );
    let directory = directory();
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    drop(socket);
    let mut setup = Setup::open(&directory, Some("http://127.0.0.1:1/"), WindowsSecrets)
        .await
        .unwrap();
    let profile = {
        let db = rusqlite::Connection::open_with_flags(
            directory.join("telegram-setup.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let body: String = db
            .query_row("SELECT body FROM setup WHERE id=1", [], |row| row.get(0))
            .unwrap();
        serde_json::from_str::<Value>(&body).unwrap()["profile"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let _secret = OwnSecret(format!("v1/{profile}/control"));
    let key = format!("ainbox_control_{}", "c".repeat(64));
    setup.configure_control(&origin, key.clone()).await.unwrap();
    setup.close().await.unwrap();
    let before = std::fs::read(directory.join("telegram-setup.sqlite3")).unwrap();
    let command = || {
        let mut command = Command::new(&exe);
        command
            .arg("--state-dir")
            .arg(&directory)
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("AINBOX_") {
                command.env_remove(name);
            }
        }
        command
    };
    for _ in 0..2 {
        // No CREATE_NO_WINDOW flag: the executable itself must be GUI-subsystem.
        let mut child = OwnChild(command().spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "Own native host exited before readiness"
            );
            if client()
                .get(format!("{origin}/control/v1/status"))
                .bearer_auth(&key)
                .header("x-ainbox-control-instance", &profile)
                .send()
                .await
                .is_ok_and(|response| response.status() == 200)
            {
                break;
            }
            assert!(Instant::now() < deadline, "Own host readiness timeout");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(child.0.try_wait().unwrap().is_none());
        let mut second = OwnChild(command().spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(exit) = second.0.try_wait().unwrap() {
                assert!(!exit.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Duplicate owner did not refuse startup"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(
            client()
                .get(format!("{origin}/control/v1/status"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        drop(second);
        drop(child);
    }
    assert_eq!(
        std::fs::read(directory.join("telegram-setup.sqlite3")).unwrap(),
        before
    );
    assert!(!directory.join("telegram-consumer.sqlite3").exists());
    Setup::open(&directory, None, WindowsSecrets)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
}
