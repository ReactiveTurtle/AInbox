use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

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
