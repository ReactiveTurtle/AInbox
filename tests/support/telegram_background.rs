//! Windows helper operational check, with shortcut ONLY in our disposable folder.
use super::*;

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires staged binaries; own OS credentials/hidden child and fixture shortcut, never real Startup"]
async fn background_preparation_previews_links_and_launches_only_owned_fixture() {
    use sha2::Digest;
    use std::{
        process::{Child, Command, Stdio},
        time::Duration,
    };
    fn command(file: &std::path::Path) -> Command {
        let mut command = Command::new(file);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("AINBOX_") {
                command.env_remove(name);
            }
        }
        // Native Rust spawning does not apply pwsh's Windows PowerShell compatibility
        // environment fixup. Let Windows PowerShell compose its own default module path
        // instead of importing PowerShell 7 modules inherited from invoke-verify.
        command.env_remove("PSModulePath");
        command
    }
    struct OwnTree(Child);
    impl Drop for OwnTree {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = Command::new("taskkill.exe")
                    .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = self.0.wait();
        }
    }
    struct OwnCredentials {
        directory: PathBuf,
        origin: String,
    }
    impl Drop for OwnCredentials {
        fn drop(&mut self) {
            let profile = (|| -> Option<String> {
                let db = rusqlite::Connection::open_with_flags(
                    self.directory.join("telegram-setup.sqlite3"),
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )
                .ok()?;
                let body: String = db
                    .query_row("SELECT body FROM setup WHERE id=1", [], |r| r.get(0))
                    .ok()?;
                let body: Value = serde_json::from_str(&body).ok()?;
                let profile = body["profile"].as_str()?;
                (profile.len() == 64 && profile.bytes().all(|b| b.is_ascii_hexdigit()))
                    .then(|| profile.to_owned())
            })();
            if let Some(profile) = profile {
                for (service, reference) in [
                    ("AInbox Telegram Consumer", format!("v1/{profile}/control")),
                    (
                        "AInbox",
                        format!("telegram-control:v1:{}:{profile}", self.origin),
                    ),
                ] {
                    if let Ok(entry) = keyring::Entry::new(service, &reference) {
                        let _ = entry.delete_credential();
                    }
                }
            }
        }
    }
    let f = Fixture::new().await;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let folder = f.path.parent().unwrap().join("background with spaces");
    std::fs::create_dir(&folder).unwrap();
    let core_dir = folder.join("core");
    let adapter_dir = folder.join("adapter");
    let startup = folder.join("startup fixture");
    for path in [&core_dir, &adapter_dir, &startup] {
        std::fs::create_dir(path).unwrap();
    }
    let core = core_dir.join("ainbox.exe");
    let adapter = adapter_dir.join("ainbox-telegram.exe");
    std::fs::copy(
        std::env::var_os("AINBOX_CORE_TEST_EXE").expect("Use owning verifier"),
        &core,
    )
    .unwrap();
    std::fs::copy(
        std::env::var_os("AINBOX_TELEGRAM_TEST_EXE").expect("Use owning verifier"),
        &adapter,
    )
    .unwrap();
    let launcher = adapter_dir.join("start-telegram-adapter.ps1");
    std::fs::copy(root.join("scripts/start-telegram-adapter.ps1"), &launcher).unwrap();
    let state = folder.join("state data");
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    let origin = format!("http://{address}");
    let core_hash = sha2::Sha256::digest(std::fs::read(&core).unwrap())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>();
    let adapter_hash = sha2::Sha256::digest(std::fs::read(&adapter).unwrap())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>();
    let helper = |apply: bool| {
        let mut process = command(std::path::Path::new("powershell.exe"));
        process
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(root.join("scripts/prepare-telegram-control.ps1"))
            .arg("-CoreExecutable")
            .arg(&core)
            .arg("-AdapterExecutable")
            .arg(&adapter)
            .arg("-StateDirectory")
            .arg(&state)
            .args([
                "-CoreOrigin",
                &f.core,
                "-ControlOrigin",
                &origin,
                "-ExpectedCoreSha256",
                &core_hash,
                "-ExpectedAdapterSha256",
                &adapter_hash,
                "-EnableAutostart",
            ])
            .arg("-StartupDirectory")
            .arg(&startup);
        if apply {
            process.arg("-Apply");
        }
        process.output().unwrap()
    };
    let preview = helper(false);
    assert!(preview.status.success(), "Preparation preview failed");
    assert!(!state.exists());
    assert!(!core_dir.join("telegram-control.json").exists());
    assert!(!startup.join("AInbox Telegram.lnk").exists());
    let credentials = OwnCredentials {
        directory: state.clone(),
        origin: origin.clone(),
    };
    let applied = helper(true);
    assert!(
        applied.status.success(),
        "Fixture preparation failed; public receipt: {}; sanitized helper diagnostic: {}",
        String::from_utf8_lossy(&applied.stdout),
        String::from_utf8_lossy(&applied.stderr)
    );
    let receipt: Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(receipt["applied"], true);
    assert_eq!(receipt["autostartCreated"], true);
    assert_eq!(receipt["botConfigured"], false);
    assert_eq!(receipt["deliveryEnabled"], false);
    let profile = receipt["instanceId"].as_str().unwrap();
    let key = keyring::Entry::new("AInbox", &format!("telegram-control:v1:{origin}:{profile}"))
        .unwrap()
        .get_password()
        .unwrap();
    assert!(!String::from_utf8_lossy(&applied.stdout).contains(&key));
    assert!(!String::from_utf8_lossy(&applied.stderr).contains(&key));
    let metadata = std::fs::read(core_dir.join("telegram-control.json")).unwrap();
    assert!(!String::from_utf8_lossy(&metadata).contains(&key));
    let shortcut = startup.join("AInbox Telegram.lnk");
    assert!(shortcut.is_file());
    let inspected=command(std::path::Path::new("powershell.exe")).args(["-NoProfile","-Command","$s=New-Object -ComObject WScript.Shell;$l=$s.CreateShortcut($env:AINBOX_SHORTCUT_FIXTURE);@{target=$l.TargetPath;arguments=$l.Arguments;style=$l.WindowStyle}|ConvertTo-Json -Compress"])
        .env("AINBOX_SHORTCUT_FIXTURE",&shortcut).output().unwrap();
    assert!(inspected.status.success());
    let link: Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert!(
        link["target"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .ends_with("powershell.exe")
    );
    let arguments = link["arguments"].as_str().unwrap();
    assert!(
        arguments.contains("Hidden")
            && arguments.contains(state.to_str().unwrap())
            && arguments.contains(adapter.to_str().unwrap())
    );
    assert_eq!(link["style"], 7);
    assert!(!arguments.contains(&key));
    assert!(!helper(true).status.success());
    assert_eq!(
        std::fs::read(core_dir.join("telegram-control.json")).unwrap(),
        metadata
    );
    drop(socket);
    let mut child = OwnTree(
        command(std::path::Path::new("powershell.exe"))
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&launcher)
            .arg("-Executable")
            .arg(&adapter)
            .arg("-StateDirectory")
            .arg(&state)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "Own hidden launcher exited before readiness"
            );
            if client
                .get(format!("{origin}/control/v1/status"))
                .bearer_auth(&key)
                .header("x-ainbox-control-instance", profile)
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
    drop(child);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if std::net::TcpListener::bind(address).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    drop(credentials);
    for (service, reference) in [
        ("AInbox Telegram Consumer", format!("v1/{profile}/control")),
        ("AInbox", format!("telegram-control:v1:{origin}:{profile}")),
    ] {
        assert!(matches!(
            keyring::Entry::new(service, &reference)
                .unwrap()
                .get_password(),
            Err(keyring::Error::NoEntry)
        ));
    }
    assert!(f.state.lock().unwrap().calls.is_empty());
}
