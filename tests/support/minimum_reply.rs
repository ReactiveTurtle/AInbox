use super::*;
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{action_dispatch::ActionDispatcher, producer_actions},
};
use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
    process::{Child, Command, Stdio},
};

#[derive(Clone, Default)]
pub(super) struct Memory(Arc<Mutex<BTreeMap<String, String>>>);
impl SecretStore for Memory {
    fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}
pub(super) async fn serve_core(
    db: SqliteInbox,
    secrets: Memory,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = http::core_router(InboxService::new(db.clone()))
        .merge(producer_actions::routes(InboxService::new(db), secrets, base.clone()).unwrap());
    (
        base,
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        }),
    )
}
pub(super) struct Native(pub(super) Child);
impl Drop for Native {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
async fn native(f: &Fixture, lose: bool) -> (Native, PathBuf) {
    spawn_native(f, if lose { "--lose-native-result" } else { "" }, false).await
}
pub(super) async fn native_questions(f: &Fixture, lose: bool) -> (Native, PathBuf) {
    spawn_native(
        f,
        if lose {
            "--questions-lose-result"
        } else {
            "--questions"
        },
        true,
    )
    .await
}
pub(super) async fn native_questions_project(f: &Fixture) -> (Native, PathBuf) {
    spawn_native(f, "--questions-project", true).await
}
async fn spawn_native(f: &Fixture, mode: &str, questions: bool) -> (Native, PathBuf) {
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserved.local_addr().unwrap().port();
    drop(reserved);
    let output = f.path.parent().unwrap().join("native-calls.json");
    let mut command = Command::new("node");
    command
        .arg("integrations/opencode/tests/fixtures/minimum-reply-worker.mjs")
        .arg(format!("{}/", f.core))
        .arg(port.to_string())
        .arg(&output);
    if !mode.is_empty() {
        command.arg(mode);
    }
    let mut child = Native(
        command
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        tokio::task::spawn_blocking(move || {
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "AINBOX_MINIMUM_READY");
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let inbox =
        f.db.grantable_inboxes()
            .await
            .unwrap()
            .into_iter()
            .find(|inbox| inbox.sources.iter().any(|source| source.name == "OpenCode"))
            .unwrap()
            .inbox;
    f.db.admin_replace_inbox_grants(
        f.reader_id,
        &[InboxGrant {
            inbox,
            can_create_task: !questions,
            can_answer_questions: questions,
            ..InboxGrant::default()
        }],
    )
    .await
    .unwrap();
    (child, output)
}
fn update(id: i64, user: i64, target: i64, text: &str) -> Value {
    json!({"update_id":id,"message":{"message_id":200+id,"date":now()/1000,"from":{"id":user,"is_bot":false},"chat":{"id":user,"type":"private"},"text":text,
        "reply_to_message":{"message_id":target,"from":{"id":7,"is_bot":true}}}})
}
#[tokio::test]
async fn telegram_reply_reaches_real_core_and_node_runtime_exact_sessions_without_duplicates() {
    let f = Fixture::new().await;
    let (mut native, output) = native(&f, false).await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    assert!(!adapter.status().await.unwrap().replies_enabled);
    assert_eq!(drain_parts(&mut adapter).await, 2);
    assert!(f.calls("getUpdates").is_empty());
    adapter.set_replies_enabled(true, 0).await.unwrap();
    f.state.lock().unwrap().updates = vec![
        update(1, 99, 101, "FOREIGN"),
        update(2, 42, 999, "UNKNOWN TARGET"),
        update(3, 42, 101, "  Task one\n😀  "),
        update(4, 42, 102, "Task two"),
    ];
    let mut dispatcher = ActionDispatcher::new(f.db.clone(), f.callback_secrets.clone()).unwrap();
    for _ in 0..6 {
        expire_fixture_deadlines(&f);
        adapter.tick().await.unwrap();
        dispatcher.tick().await.unwrap();
    }
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["sessionID"], "ses_one");
    assert_eq!(calls[0]["text"], "  Task one\n😀  ");
    assert_eq!(calls[1]["sessionID"], "ses_two");
    assert_eq!(calls[1]["text"], "Task two");
    assert!(calls.iter().all(|call| call["delivery"] == "queue"));
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    expire_fixture_deadlines(&f);
    adapter.tick().await.unwrap();
    dispatcher.tick().await.unwrap();
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(calls.len(), 2);
    let entries = f.feed().await;
    assert!(
        entries["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["state"] == "inactive" && entry["readAtMillis"].is_null())
    );
    assert_eq!(f.calls("deleteMessage").len(), 2);
    adapter.set_replies_enabled(false, 0).await.unwrap();
    let polls = f.calls("getUpdates").len();
    expire_fixture_deadlines(&f);
    adapter.tick().await.unwrap();
    assert_eq!(f.calls("getUpdates").len(), polls);
    adapter.close().await.unwrap();
    writeln!(native.0.stdin.as_mut().unwrap(), "quit").unwrap();
}
#[tokio::test]
async fn lost_native_result_remains_unknown_without_applying_the_reply_twice() {
    let f = Fixture::new().await;
    let (mut native, output) = native(&f, true).await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    drain_parts(&mut adapter).await;
    adapter.set_replies_enabled(true, 0).await.unwrap();
    f.state.lock().unwrap().updates = vec![update(1, 42, 101, "Apply once")];
    let mut dispatcher = ActionDispatcher::new(f.db.clone(), f.callback_secrets.clone()).unwrap();
    for _ in 0..5 {
        expire_fixture_deadlines(&f);
        adapter.tick().await.unwrap();
        dispatcher.tick().await.unwrap();
    }
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(calls.len(), 1);
    assert!(f.calls("sendMessage").iter().any(|body| {
        body["text"]
            .as_str()
            .unwrap()
            .contains("Результат передачи неизвестен")
    }));
    assert!(f.calls("deleteMessage").is_empty());
    adapter.close().await.unwrap();
    writeln!(native.0.stdin.as_mut().unwrap(), "quit").unwrap();
}

#[tokio::test]
async fn v3_journal_upgrade_keeps_delivery_and_defaults_replies_off() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("old-journal", "Preserved old notification").await;
    adapter.tick().await.unwrap();
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    fixture_remove_v4_reply_assets(&db);
    drop(db);
    let mut adapter = f.adapter().await.unwrap();
    let status = adapter.status().await.unwrap();
    assert!(status.enabled);
    assert!(!status.replies_enabled);
    assert_eq!(status.sent, 1);
    expire_fixture_deadlines(&f);
    adapter.tick().await.unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    assert!(f.calls("getUpdates").is_empty());
    adapter.close().await.unwrap();
}
