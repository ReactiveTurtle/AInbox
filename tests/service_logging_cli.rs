use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(feature = "legacy-postgres")]
#[test]
fn service_errors_are_logged_but_key_cli_does_not_initialize_file_logging() {
    let root = std::env::temp_dir().join(format!(
        "ainbox-log-cli-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let logs = root.join("logs");
    let output = Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["serve", "127.0.0.1:0"])
        .env("AINBOX_LOG_DIRECTORY", &logs)
        .env_remove("AINBOX_DATABASE_URL")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let text = fs::read_to_string(logs.join("service")).unwrap();
    assert!(text.contains("AINBOX_DATABASE_URL is not configured"));
    // A configured but invalid log destination must not break key/JSON CLI.
    let blocked = root.join("blocked");
    fs::write(&blocked, "unchanged").unwrap();
    let key = Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["key", "create", "test", "test", "read"])
        .env("AINBOX_LOG_DIRECTORY", &blocked)
        .env_remove("AINBOX_DATABASE_URL")
        .output()
        .unwrap();
    let error = String::from_utf8(key.stderr).unwrap();
    assert!(error.contains("AINBOX_DATABASE_URL is not configured"));
    assert!(!error.contains("cannot initialize bounded logs"));
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "unchanged");
    let bad = Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["serve", "127.0.0.1:0"])
        .env("AINBOX_LOG_DIRECTORY", &blocked)
        .env_remove("AINBOX_DATABASE_URL")
        .output()
        .unwrap();
    assert!(
        String::from_utf8(bad.stderr)
            .unwrap()
            .contains("cannot initialize bounded logs")
    );
    fs::remove_dir_all(&root).unwrap();
}

fn temporary_root(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join("opencode").join(format!(
        "ainbox-log-cli-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn core_validation_errors_are_logged_and_blocked_log_path_fails_before_storage() {
    let root = temporary_root("core");
    let logs = root.join("logs");
    // Both CLI variants reject this before current_exe/SQLite/WindowsSecrets/server startup.
    let output = Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["serve-core", "0.0.0.0:0"])
        .env("AINBOX_LOG_DIRECTORY", &logs)
        .env_remove("AINBOX_DATABASE_URL")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let expected = if cfg!(feature = "legacy-postgres") {
        "The initial service listens on loopback only"
    } else {
        "The core service listens on loopback only"
    };
    assert!(String::from_utf8(output.stderr).unwrap().contains(expected));
    assert!(
        fs::read_to_string(logs.join("service"))
            .unwrap()
            .contains(expected)
    );

    let blocked = root.join("blocked");
    fs::write(&blocked, "unchanged").unwrap();
    let bad = Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["serve-core", "0.0.0.0:0"])
        .env("AINBOX_LOG_DIRECTORY", &blocked)
        .env_remove("AINBOX_DATABASE_URL")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
    assert!(
        String::from_utf8(bad.stderr)
            .unwrap()
            .contains("cannot initialize bounded logs")
    );
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "unchanged");
    fs::remove_dir_all(&root).unwrap();
}

#[cfg(not(feature = "legacy-postgres"))]
#[test]
fn default_legacy_serve_and_key_refuse_before_logging_or_server_contact() {
    let root = temporary_root("legacy-refusal");
    fs::create_dir_all(&root).unwrap();
    let logs = root.join("logs");
    let blocked = root.join("blocked");
    fs::write(&blocked, "unchanged").unwrap();
    for args in [
        vec!["serve", "127.0.0.1:0"],
        vec!["key", "create", "test", "test", "read"],
        vec!["key", "revoke", "1"],
    ] {
        for destination in [&logs, &blocked] {
            let output = Command::new(env!("CARGO_BIN_EXE_ainbox"))
                .args(&args)
                .env("AINBOX_LOG_DIRECTORY", destination)
                .env_remove("AINBOX_DATABASE_URL")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            let error = String::from_utf8(output.stderr).unwrap();
            assert!(error.contains("require the explicit legacy-postgres build feature"));
            assert!(error.contains("no server was contacted"));
            assert!(!error.contains("cannot initialize bounded logs"));
            assert!(!logs.exists());
            assert_eq!(fs::read_to_string(&blocked).unwrap(), "unchanged");
        }
    }
    fs::remove_dir_all(&root).unwrap();
}
