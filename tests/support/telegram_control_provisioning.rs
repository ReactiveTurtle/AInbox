//! Own state and ephemeral credentials only. No real Telegram or working installation.
use super::*;
use ainbox_telegram::setup::Setup;

#[tokio::test]
async fn control_link_uses_separate_secret_and_never_resets_existing_binding() {
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    let mut setup = Setup::open(&directory, Some(&f.core), secrets.clone())
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let key = format!("ainbox_control_{}", "a".repeat(64));
    assert!(matches!(
        setup
            .configure_control(&origin, f.reader_token.clone())
            .await,
        Err(Error::Configuration)
    ));
    assert!(matches!(
        setup.configure_control(&f.core, key.clone()).await,
        Err(Error::Conflict)
    ));
    assert!(secrets.values.lock().unwrap().is_empty());
    let binding = setup.configure_control(&origin, key.clone()).await.unwrap();
    assert_eq!(binding.control_origin, origin);
    assert_eq!(
        setup
            .configure_control(&origin, key.clone())
            .await
            .unwrap()
            .instance_id,
        binding.instance_id
    );
    assert!(matches!(
        setup
            .configure_control(&origin, format!("ainbox_control_{}", "b".repeat(64)))
            .await,
        Err(Error::Conflict)
    ));
    assert_eq!(secrets.values.lock().unwrap().len(), 1);
    let (_, control) = setup.control_server().await.unwrap();
    let server =
        tokio::spawn(async move { axum::serve(listener, control.routes()).await.unwrap() });
    let response = Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{origin}/control/v1/status"))
        .bearer_auth(&key)
        .header("x-ainbox-control-instance", &binding.instance_id)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response.text().await.unwrap().contains(&key));
    server.abort();
    setup.close().await.unwrap();
    assert!(
        !String::from_utf8_lossy(&std::fs::read(directory.join("telegram-setup.sqlite3")).unwrap())
            .contains(&key)
    );
    assert!(f.state.lock().unwrap().calls.is_empty());
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires staged core/adapter binaries; own temporary OS credentials, no Bot API or working installation"]
async fn standalone_control_cli_links_os_credentials_and_serves_through_copied_core() {
    use std::{
        io::Write,
        process::{Child, Command, Stdio},
        time::Duration,
    };
    struct OwnChild(Child);
    impl Drop for OwnChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    struct Credentials(Vec<(&'static str, String)>);
    impl Drop for Credentials {
        fn drop(&mut self) {
            for (service, name) in &self.0 {
                if let Ok(entry) = keyring::Entry::new(service, name) {
                    let _ = entry.delete_credential();
                }
            }
        }
    }
    fn command(exe: &std::path::Path) -> Command {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new(exe);
        // A direct native process, without a console window or shell launcher.
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("AINBOX_") {
                command.env_remove(name);
            }
        }
        command
    }
    fn input(mut command: Command, key: &str) -> std::process::Output {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(key.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!String::from_utf8_lossy(&output.stdout).contains(key));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(key));
        output
    }
    let core_source =
        PathBuf::from(std::env::var_os("AINBOX_CORE_TEST_EXE").expect("Use owning verifier"));
    let adapter =
        PathBuf::from(std::env::var_os("AINBOX_TELEGRAM_TEST_EXE").expect("Use owning verifier"));
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let core_dir = f.path.parent().unwrap().join("copied-core");
    std::fs::create_dir(&core_dir).unwrap();
    let core = core_dir.join("ainbox.exe");
    std::fs::copy(core_source, &core).unwrap();
    let core_socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let control_socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let core_address = core_socket.local_addr().unwrap();
    let origin = format!("http://{core_address}");
    let control_origin = format!("http://{}", control_socket.local_addr().unwrap());
    let initialized = command(&adapter)
        .arg("--state-dir")
        .arg(&directory)
        .args(["init", &origin])
        .output()
        .unwrap();
    assert!(initialized.status.success());
    let profile = setup_profile(&directory);
    let references = vec![
        ("AInbox Telegram Consumer", format!("v1/{profile}/control")),
        (
            "AInbox",
            format!("telegram-control:v1:{control_origin}:{profile}"),
        ),
    ];
    for (service, name) in &references {
        assert!(matches!(
            keyring::Entry::new(service, name).unwrap().get_password(),
            Err(keyring::Error::NoEntry)
        ));
    }
    let credentials = Credentials(references.clone());
    let key = format!("ainbox_control_{}", "c".repeat(64));
    let mut configure = command(&adapter);
    configure.arg("--state-dir").arg(&directory).args([
        "configure-control",
        &control_origin,
        "--key-stdin",
    ]);
    let configured = input(configure, &key);
    assert!(configured.status.success());
    let binding: Value = serde_json::from_slice(&configured.stdout).unwrap();
    assert_eq!(binding["instanceId"], profile);
    let mut link = command(&core);
    link.args([
        "link-telegram-control",
        &control_origin,
        &profile,
        "--key-stdin",
    ]);
    assert!(input(link, &key).status.success());
    assert!(
        !String::from_utf8_lossy(&std::fs::read(core_dir.join("telegram-control.json")).unwrap())
            .contains(&key)
    );
    drop(control_socket);
    let mut control_process = OwnChild(
        command(&adapter)
            .arg("--state-dir")
            .arg(&directory)
            .arg("serve")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                control_process.0.try_wait().unwrap().is_none(),
                "Own adapter exited before readiness"
            );
            if client
                .get(format!("{control_origin}/control/v1/status"))
                .bearer_auth(&key)
                .header("x-ainbox-control-instance", &profile)
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    drop(core_socket);
    let mut core_process = OwnChild(
        command(&core)
            .args(["serve-core", &core_address.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                core_process.0.try_wait().unwrap().is_none(),
                "Own copied core exited before readiness"
            );
            if client
                .get(format!("{origin}/health"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let session: Value = client
        .post(format!("{origin}/admin/auth/register"))
        .header("origin", &origin)
        .header("x-ainbox-admin", "1")
        .json(&json!({"login":"owner","password":"own-cli-test-password"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let status: Value = client
        .get(format!("{origin}/admin/channels/telegram"))
        .bearer_auth(session["sessionToken"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["connection"], "available");
    assert_eq!(status["status"]["instanceId"], profile);
    assert_eq!(status["status"]["setup"]["registration"], "notRegistered");
    assert!(!status.to_string().contains(&key));
    drop(core_process);
    drop(control_process);
    drop(credentials);
    for (service, name) in &references {
        assert!(matches!(
            keyring::Entry::new(service, name).unwrap().get_password(),
            Err(keyring::Error::NoEntry)
        ));
    }
    assert!(f.state.lock().unwrap().calls.is_empty());
}
