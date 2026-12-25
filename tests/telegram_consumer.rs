//! External integration package + real core HTTP/file SQLite + fake Bot API only.
use ainbox::{
    consumers::InboxGrant,
    service::{
        InboxService, admin::now, consumer_admin::ConsumerAdminRepository, generate_token, http,
    },
    sqlite::SqliteInbox,
};
use ainbox_telegram::{Adapter, Bot, Consumer, Error};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

const BOT_TOKEN: &str = "7:ONLY_A_FIXTURE_SECRET";
#[path = "support/telegram_background.rs"]
mod background;
#[path = "support/telegram_browser.rs"]
mod browser;
#[path = "support/telegram_continuous.rs"]
mod continuous;
#[path = "support/telegram_control_bridge.rs"]
mod control_bridge;
#[path = "support/telegram_control_management.rs"]
mod control_management;
#[path = "support/telegram_control_provisioning.rs"]
mod control_provisioning;
#[path = "support/telegram_fixture_time.rs"]
mod fixture_time;
#[path = "support/telegram_management.rs"]
mod management;
#[path = "support/minimum_reply.rs"]
mod minimum_reply;
#[path = "support/telegram_multi_device.rs"]
mod multi_device;
#[path = "support/telegram_project_context.rs"]
mod project_context;
#[path = "support/telegram_question_fixture.rs"]
mod question_fixture;
#[path = "support/telegram_questions.rs"]
mod question_flow;
#[path = "support/telegram_read_claim.rs"]
mod read_claim;
#[path = "support/telegram_read_dismissal.rs"]
mod read_dismissal;
use fixture_time::expire_fixture_deadlines;
use read_dismissal::{fixture_remove_v4_reply_assets, fixture_remove_v5_question_assets};
#[path = "support/telegram_test_delivery.rs"]
mod test_delivery;
#[derive(Default)]
struct BotState {
    calls: Vec<(String, Value)>,
    unknown: bool,
    rejected: bool,
    forbid_delete: bool,
    edit_fails: bool,
    obsolete: Option<(String, String, String)>,
    updates: Vec<Value>,
    webhook: bool,
    poll_conflict: bool,
    rate_method: Option<&'static str>,
    rate_seconds: Option<i64>,
    rate_remaining: usize,
    rate_bad_json: bool,
    send_times: Vec<std::time::Instant>,
    stop_on_send: Option<tokio::sync::watch::Sender<bool>>,
    stop_on_delete: Option<tokio::sync::watch::Sender<bool>>,
    identity_failure_once: Option<StatusCode>,
    send_gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}
async fn bot_call(
    State(state): State<Arc<Mutex<BotState>>>,
    Path(method): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let gate = if method == "sendMessage" {
        state.lock().unwrap().send_gate.take()
    } else {
        None
    };
    if let Some((started, release)) = gate {
        started.notify_one();
        release.notified().await;
    }
    let identity_failure = {
        let mut state = state.lock().unwrap();
        if method == "getMe" {
            state.identity_failure_once.take()
        } else {
            None
        }
    };
    if let Some(status) = identity_failure {
        state.lock().unwrap().calls.push((method, body));
        return (
            status,
            Json(json!({"ok":false,"error_code":status.as_u16()})),
        )
            .into_response();
    }
    let (
        unknown,
        rejected,
        forbid_delete,
        edit_fails,
        obsolete,
        count,
        updates,
        webhook,
        poll_conflict,
        limited,
        bad_rate_json,
        stop_on_send,
    ) = {
        let mut state = state.lock().unwrap();
        state.calls.push((method.clone(), body.clone()));
        if method == "sendMessage" {
            state.send_times.push(std::time::Instant::now());
        }
        let limited = if state.rate_method == Some(method.as_str()) && state.rate_remaining > 0 {
            state.rate_remaining -= 1;
            Some(state.rate_seconds)
        } else {
            None
        };
        let stop_on_send = if method == "sendMessage" {
            state.stop_on_send.take()
        } else if method == "deleteMessage" {
            state.stop_on_delete.take()
        } else {
            None
        };
        let count = state
            .calls
            .iter()
            .filter(|(m, _)| m == "sendMessage")
            .count();
        let obsolete = if method == "sendMessage" {
            state.obsolete.take()
        } else {
            None
        };
        (
            state.unknown,
            state.rejected,
            state.forbid_delete,
            state.edit_fails,
            obsolete,
            count,
            state.updates.clone(),
            state.webhook,
            state.poll_conflict,
            limited,
            state.rate_bad_json,
            stop_on_send,
        )
    };
    if let Some(stop) = stop_on_send {
        let _ = stop.send(true);
    }
    if let Some((base, token, external_id)) = obsolete {
        Client::new()
            .post(format!("{base}/v1/producers/current/events"))
            .bearer_auth(token)
            .json(&json!({"externalId":external_id,"state":"obsolete","reason":"sourceContinued"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    if let Some(seconds) = limited {
        if bad_rate_json {
            return (StatusCode::TOO_MANY_REQUESTS, "{broken").into_response();
        }
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":seconds}})),
        )
            .into_response();
    }
    let result = match method.as_str() {
        "getMe" => json!({"id":7,"is_bot":true,"username":"fixture_bot","first_name":"Fixture"}),
        "getWebhookInfo" => json!({"url":if webhook {"https://webhook.invalid/"} else {""}}),
        "getUpdates" if poll_conflict => return (StatusCode::CONFLICT,Json(json!({"ok":false,"error_code":409}))).into_response(),
        "getUpdates" => json!(updates.into_iter().filter(|u|u["update_id"].as_i64().unwrap()>=body["offset"].as_i64().unwrap()).collect::<Vec<_>>()),
        "sendMessage" if unknown => return (StatusCode::OK,"{lost-response").into_response(),
        "sendMessage" if rejected => return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error_code":400,"description":"Bad Request: fixture rejection"}))).into_response(),
        "sendMessage" => json!({"message_id":100 + count as i64}),
        "deleteMessage" if forbid_delete => return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error_code":400,"description":"Bad Request: message can't be deleted"}))).into_response(),
        "deleteMessage" => json!(true),
        "editMessageText" if edit_fails => return (StatusCode::BAD_GATEWAY,Json(json!({"ok":false,"error_code":502}))).into_response(),
        "editMessageText" => json!({"message_id":body["message_id"]}),
        "answerCallbackQuery" => json!(true),
        _ => panic!("Unexpected Bot method {method}"),
    };
    Json(json!({"ok":true,"result":result})).into_response()
}
struct Fixture {
    path: PathBuf,
    db: SqliteInbox,
    core: String,
    bot: String,
    state: Arc<Mutex<BotState>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    reader_id: i64,
    reader_token: String,
    producer_token: String,
    inbox: String,
    callback_secrets: minimum_reply::Memory,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
async fn serve(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    (
        base,
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        }),
    )
}
impl Fixture {
    async fn new() -> Self {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/telegram-consumer-tests")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let db = SqliteInbox::open(&folder.join("core.sqlite3"))
            .await
            .unwrap();
        let callback_secrets = minimum_reply::Memory::default();
        let (core, core_task) =
            minimum_reply::serve_core(db.clone(), callback_secrets.clone()).await;
        let state = Arc::new(Mutex::new(BotState::default()));
        let (bot, bot_task) = serve(
            Router::new()
                .route(&format!("/bot{BOT_TOKEN}/{{method}}"), post(bot_call))
                .with_state(state.clone()),
        )
        .await;
        let client = Client::new();
        let producer: Value = client
            .post(format!("{core}/v1/producers"))
            .json(&json!({"name":"Fixture source","apiBaseUrl":"http://127.0.0.1:1/provider/"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let id = producer["id"].as_i64().unwrap();
        let inbox = db
            .grantable_inboxes()
            .await
            .unwrap()
            .into_iter()
            .find(|i| i.sources.iter().any(|s| s.id == id))
            .unwrap()
            .inbox;
        let reader: Value = client
            .post(format!("{core}/v1/consumers"))
            .json(&json!({"name":"Telegram fixture"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let reader_id = reader["id"].as_i64().unwrap();
        let result = Self {
            callback_secrets,
            path: folder.join("telegram-consumer.sqlite3"),
            db,
            core,
            bot,
            state,
            tasks: vec![core_task, bot_task],
            reader_id,
            reader_token: reader["token"].as_str().unwrap().to_owned(),
            producer_token: producer["token"].as_str().unwrap().to_owned(),
            inbox,
        };
        result.grants(true).await;
        result
    }
    async fn grants(&self, enabled: bool) {
        let grants = if enabled {
            vec![InboxGrant {
                inbox: self.inbox.clone(),
                can_mark_read: false,
                ..InboxGrant::default()
            }]
        } else {
            vec![]
        };
        self.db
            .admin_replace_inbox_grants(self.reader_id, &grants)
            .await
            .unwrap();
    }
    async fn adapter(&self) -> Result<Adapter, Error> {
        Adapter::open(
            &self.path,
            Consumer::new(&self.core, self.reader_id, &self.reader_token)?,
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &self.bot)?,
            42,
            42,
        )
        .await
    }
    async fn event(&self, body: Value) {
        Client::new()
            .post(format!("{}/v1/producers/current/events", self.core))
            .bearer_auth(&self.producer_token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    async fn active(&self, external_id: &str, message: &str) {
        self.event(json!({"externalId":external_id,"state":"active","title":"Итог","message":message,"sourceRef":{"sessionId":format!("ses_{external_id}"),"messageId":format!("msg_{external_id}")}})).await;
    }
    async fn obsolete(&self, external_id: &str) {
        self.event(json!({"externalId":external_id,"state":"obsolete","reason":"sourceContinued"}))
            .await;
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
            .collect()
    }
    async fn feed(&self) -> Value {
        Client::new()
            .get(format!(
                "{}/v1/consumers/inbox?includeInactive=true",
                self.core
            ))
            .bearer_auth(&self.reader_token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

async fn drain_parts(adapter: &mut Adapter) -> usize {
    let mut sent = 0;
    for _ in 0..32 {
        sent += adapter.tick().await.unwrap().sent_parts;
        let status = adapter.status().await.unwrap();
        if status.pending == 0 {
            return sent;
        }
        assert_eq!(status.unknown + status.rejected, 0);
        let wait = (status
            .send_not_before_millis
            .max(status.bot_not_before_millis)
            - now())
        .max(0) as u64;
        tokio::time::sleep(std::time::Duration::from_millis(wait + 15)).await;
    }
    panic!("Fixture delivery did not drain within its bounded pass budget");
}

#[tokio::test]
async fn explicit_completion_renders_check_and_session_title_without_changing_legacy_delivery() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    let message = format!("  Exact text\n{}\n  End  ", "😀<>&я".repeat(1100));
    f.event(
        json!({"externalId":"presentation","state":"active","title":"Выполнение завершено",
        "message":message,"completion":{},"sessionTitle":"Название исходной сессии 💬",
        "sourceRef":{"sessionId":"ses_presentation","messageId":"msg_presentation"}}),
    )
    .await;
    assert!(drain_parts(&mut adapter).await > 1);
    let sends = f.calls("sendMessage");
    let joined = sends
        .iter()
        .map(|body| body["text"].as_str().unwrap())
        .collect::<String>();
    assert!(joined.starts_with("✅ Выполнение завершено\n💬 Название исходной сессии 💬\n"));
    assert!(joined.contains("Сессия: ses_presentation"));
    assert!(joined.ends_with(&message));
    assert!(
        sends
            .iter()
            .all(|body| body["chat_id"] == 42 && body.get("parse_mode").is_none())
    );
    adapter.close().await.unwrap();
    let mut reopened = f.adapter().await.unwrap();
    assert_eq!(reopened.tick().await.unwrap().sent_parts, 0);
    f.active("old-presentation", "Legacy payload").await;
    drain_parts(&mut reopened).await;
    let feed = f.feed().await;
    let legacy = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == "Итог")
        .unwrap();
    let expected = json!([
        legacy["source"]["id"],
        legacy["title"],
        legacy["message"],
        legacy["sourceRef"]
    ])
    .to_string();
    let stored: String = rusqlite::Connection::open(&f.path)
        .unwrap()
        .query_row(
            "SELECT content FROM items WHERE id=?1",
            [legacy["id"].as_i64().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored, expected,
        "old journal identity must be byte-for-byte unchanged"
    );
    let last = f.calls("sendMessage").last().unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(last.starts_with("Итог\nИсточник:"));
    assert!(!last.contains("✅"));
    f.obsolete("presentation").await;
    assert!(reopened.tick().await.unwrap().cleaned_parts > 0);
    assert!(
        f.feed().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["readAtMillis"].is_null())
    );
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn full_http_delivery_is_durable_independent_and_preserves_long_text() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    assert!(!adapter.status().await.unwrap().enabled);
    adapter.set_enabled(true, 1).await.unwrap();
    let text = format!("  before\n{}\n after  ", "😀<>&я".repeat(2000));
    f.active("a", &text).await;
    f.active("b", "Different session").await;
    let sent = drain_parts(&mut adapter).await;
    assert!(sent > 3);
    let sends = f.calls("sendMessage");
    let feed = f.feed().await;
    let b = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["sourceRef"]["sessionId"] == "ses_b")
        .unwrap();
    let b_text = format!(
        "Итог\nИсточник: {} (#{}), AInbox #{}\nСессия: ses_b\n\nDifferent session",
        b["source"]["name"].as_str().unwrap(),
        b["source"]["id"],
        b["id"]
    );
    assert_eq!(
        sends.iter().filter(|body| body["text"] == b_text).count(),
        1
    );
    // Round-robin delivery may interleave B between A's parts; preserve A's wire order.
    let joined = sends
        .iter()
        .filter(|body| body["text"] != b_text)
        .map(|b| b["text"].as_str().unwrap())
        .collect::<String>();
    assert!(joined.contains(&text));
    assert!(joined.contains("ses_a"));
    for send in &sends {
        assert_eq!(send["chat_id"], 42);
        assert!(send["text"].as_str().unwrap().encode_utf16().count() <= 4000);
        assert!(send.get("parse_mode").is_none() && send.get("reply_markup").is_none());
        assert_eq!(send["link_preview_options"]["is_disabled"], true);
    }
    assert_eq!(feed["items"].as_array().unwrap().len(), 2);
    assert!(
        feed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["readAtMillis"].is_null() && i["state"] == "active")
    );
    let other =
        f.db.admin_create_inbox_client(
            "Independent reader",
            &[InboxGrant {
                inbox: f.inbox.clone(),
                can_mark_read: true,
                ..InboxGrant::default()
            }],
        )
        .await
        .unwrap();
    let id = feed["items"][0]["id"].as_i64().unwrap();
    Client::new()
        .put(format!("{}/v1/consumers/inbox/{id}/read", f.core))
        .bearer_auth(other.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let read_cleanup = adapter.tick().await.unwrap().cleaned_parts;
    assert!(
        read_cleanup > 1,
        "Shared read retires delivery without source obsolescence"
    );
    adapter.close().await.unwrap();
    let bytes = std::fs::read(&f.path).unwrap();
    for secret in [&f.reader_token, &f.producer_token, &BOT_TOKEN.to_owned()] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().cutoff_millis, 1);
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 0);
    assert_eq!(f.calls("sendMessage").len(), sends.len());
    f.obsolete("a").await;
    let cleaned = adapter.tick().await.unwrap();
    assert_eq!(
        cleaned.cleaned_parts, 0,
        "Read cleanup is not replayed for source obsolescence"
    );
    assert_eq!(f.calls("deleteMessage").len(), read_cleanup);
    assert_eq!(adapter.status().await.unwrap().sent, 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn no_history_pause_and_reenable_do_not_release_old_pending() {
    let f = Fixture::new().await;
    f.active("old", "Old history").await;
    let mut adapter = f.adapter().await.unwrap();
    let cutoff = now();
    adapter.set_enabled(true, cutoff).await.unwrap();
    adapter.set_enabled(true, cutoff + 100000).await.unwrap();
    assert_eq!(adapter.status().await.unwrap().cutoff_millis, cutoff);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    f.active("new", "New only").await;
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    assert!(
        !f.calls("sendMessage")[0]["text"]
            .as_str()
            .unwrap()
            .contains("Old history")
    );
    adapter.set_enabled(false, now()).await.unwrap();
    f.active("paused", "Must not catch up").await;
    adapter.tick().await.unwrap();
    adapter.set_enabled(true, now()).await.unwrap();
    adapter.tick().await.unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    f.obsolete("new").await;
    adapter.set_enabled(false, now()).await.unwrap();
    assert_eq!(adapter.tick().await.unwrap().cleaned_parts, 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn unknown_and_definitive_rejection_never_replay_or_send_later_parts() {
    for unknown in [true, false] {
        let f = Fixture::new().await;
        let mut adapter = f.adapter().await.unwrap();
        adapter.set_enabled(true, 1).await.unwrap();
        {
            let mut s = f.state.lock().unwrap();
            s.unknown = unknown;
            s.rejected = !unknown;
        }
        f.active("a", &"large ".repeat(2000)).await;
        let report = adapter.tick().await.unwrap();
        assert_eq!(report.unknown_parts, usize::from(unknown));
        assert_eq!(report.rejected_parts, usize::from(!unknown));
        assert_eq!(f.calls("sendMessage").len(), 1);
        adapter.close().await.unwrap();
        let mut adapter = f.adapter().await.unwrap();
        adapter.tick().await.unwrap();
        assert_eq!(f.calls("sendMessage").len(), 1);
        f.obsolete("a").await;
        adapter.tick().await.unwrap();
        assert!(f.calls("deleteMessage").is_empty()); // Unknown ID cannot be invented.
        adapter.close().await.unwrap();
    }
}

#[tokio::test]
async fn continuation_during_send_cleans_receipt_and_cancels_remaining_parts() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", &"😀".repeat(6000)).await;
    f.state.lock().unwrap().obsolete = Some((f.core.clone(), f.producer_token.clone(), "a".into()));
    let report = adapter.tick().await.unwrap();
    assert_eq!(report.sent_parts, 1);
    assert_eq!(report.cleaned_parts, 1);
    assert_eq!(adapter.status().await.unwrap().pending, 0);
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn grant_loss_and_core_failure_are_not_obsolescence() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Sent").await;
    adapter.tick().await.unwrap();
    f.grants(false).await;
    assert_eq!(adapter.tick().await, Err(Error::Forbidden));
    assert!(f.calls("deleteMessage").is_empty());
    f.grants(true).await;
    f.tasks[0].abort();
    assert!(adapter.tick().await.is_err());
    assert!(f.calls("deleteMessage").is_empty());
    assert_eq!(adapter.status().await.unwrap().sent, 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn cleanup_falls_back_to_explicit_status_and_retries_failed_edits() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Sent").await;
    adapter.tick().await.unwrap();
    {
        let mut s = f.state.lock().unwrap();
        s.forbid_delete = true;
        s.edit_fails = true;
    }
    f.obsolete("a").await;
    assert!(adapter.tick().await.is_err());
    assert_eq!(adapter.status().await.unwrap().cleanup, 1);
    f.state.lock().unwrap().edit_fails = false;
    assert_eq!(adapter.tick().await.unwrap().cleaned_parts, 1);
    let edits = f.calls("editMessageText");
    assert_eq!(
        edits.last().unwrap()["reply_markup"]["inline_keyboard"],
        json!([])
    );
    assert!(
        edits.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("Неактуально")
    );
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn journal_rejects_foreign_binding_database_and_concurrent_owner() {
    let f = Fixture::new().await;
    let adapter = f.adapter().await.unwrap();
    assert!(matches!(f.adapter().await, Err(Error::AlreadyRunning)));
    adapter.close().await.unwrap();
    let foreign = Consumer::new(&f.core, f.reader_id + 1, &f.reader_token).unwrap();
    assert!(matches!(
        Adapter::open(
            &f.path,
            foreign,
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
            42,
            42
        )
        .await,
        Err(Error::ForeignState)
    ));
    let adapter = f.adapter().await.unwrap();
    adapter.close().await.unwrap();
    let other = f.path.parent().unwrap().join("foreign");
    std::fs::create_dir(&other).unwrap();
    let path = other.join("telegram-consumer.sqlite3");
    let probe = rusqlite::Connection::open(&path).unwrap();
    probe
        .execute_batch(
            "CREATE TABLE untouched(value TEXT);INSERT INTO untouched VALUES('preserve');",
        )
        .unwrap();
    drop(probe);
    assert!(matches!(
        Adapter::open(
            &path,
            Consumer::new(&f.core, f.reader_id, &f.reader_token).unwrap(),
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
            42,
            42
        )
        .await,
        Err(Error::ForeignState)
    ));
    let probe = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        probe
            .query_row("SELECT value FROM untouched", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "preserve"
    );
    assert_eq!(
        probe
            .query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn crash_started_part_becomes_unknown_not_pending() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Sent").await;
    adapter.tick().await.unwrap();
    adapter.close().await.unwrap();
    let probe = rusqlite::Connection::open(&f.path).unwrap();
    // Simulate crash after durable begin and before durable receipt (owned fixture only).
    probe
        .execute("UPDATE parts SET status='sending',message_id=NULL", [])
        .unwrap();
    drop(probe);
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().unknown, 1);
    adapter.tick().await.unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn question_snapshots_are_not_silently_rendered_as_completions() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.event(json!({"externalId":"question","state":"active","title":"Question","message":"Do not flatten",
        "sourceRef":{"sessionId":"ses_a","requestId":"frm_a"},
        "question":{"fields":[{"type":"text","key":"q","title":"Q","required":true}]}})).await;
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    let messages = f.calls("sendMessage");
    assert!(messages[0]["text"].as_str().unwrap().contains("1. Q"));
    assert!(
        !messages[0]["text"]
            .as_str()
            .unwrap()
            .contains("Выполнение завершено")
    );
    assert!(messages[0].get("reply_markup").is_none()); // Read-only grant is not answer permission.
    // Another independent Consumer still reads the complete question.
    let other =
        f.db.admin_create_inbox_client(
            "Other",
            &[InboxGrant {
                inbox: f.inbox.clone(),
                can_mark_read: true,
                ..InboxGrant::default()
            }],
        )
        .await
        .unwrap();
    let feed: Value = Client::new()
        .get(format!("{}/v1/consumers/inbox", f.core))
        .bearer_auth(other.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(feed["items"][0]["question"].is_object());
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn confirmed_cleanup_is_not_blocked_by_a_later_core_outage() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Sent").await;
    adapter.tick().await.unwrap();
    {
        let mut s = f.state.lock().unwrap();
        s.forbid_delete = true;
        s.edit_fails = true;
    }
    f.obsolete("a").await;
    assert!(adapter.tick().await.is_err());
    assert_eq!(adapter.status().await.unwrap().cleanup, 1);
    adapter.close().await.unwrap();
    f.tasks[0].abort();
    f.state.lock().unwrap().edit_fails = false;
    let mut adapter = f.adapter().await.unwrap();
    // Tick still reports unavailable discovery, but confirmed cleanup was completed first.
    assert!(adapter.tick().await.is_err());
    assert_eq!(adapter.status().await.unwrap().cleanup, 0);
    assert!(f.calls("editMessageText").len() >= 2);
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn source_token_or_empty_grants_never_enable_consumer_delivery() {
    let f = Fixture::new().await;
    let mut wrong_role = Adapter::open(
        &f.path,
        Consumer::new(&f.core, f.reader_id, &f.producer_token).unwrap(),
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
        42,
        42,
    )
    .await
    .unwrap();
    assert_eq!(
        wrong_role.set_enabled(true, 1).await,
        Err(Error::Unauthorized)
    );
    assert!(!wrong_role.status().await.unwrap().enabled);
    wrong_role.close().await.unwrap();
    f.grants(false).await;
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.set_enabled(true, 1).await, Err(Error::Forbidden));
    assert!(!adapter.status().await.unwrap().enabled);
    assert!(f.calls("sendMessage").is_empty());
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn intake_and_receipt_storage_failures_do_not_cause_untracked_retries() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.close().await.unwrap();
    let probe = rusqlite::Connection::open(&f.path).unwrap();
    probe.execute_batch("CREATE TRIGGER fail_intake BEFORE INSERT ON parts BEGIN SELECT RAISE(ABORT,'fixture fault');END;").unwrap();
    drop(probe);
    f.active("a", "Persist before send").await;
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await, Err(Error::Storage));
    assert!(f.calls("sendMessage").is_empty());
    adapter.close().await.unwrap();
    let probe = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        probe
            .query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    probe.execute_batch("DROP TRIGGER fail_intake;CREATE TRIGGER fail_receipt BEFORE UPDATE OF status ON parts WHEN NEW.status='sent' BEGIN SELECT RAISE(ABORT,'fixture fault');END;").unwrap();
    drop(probe);
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await, Err(Error::Storage));
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
    let probe = rusqlite::Connection::open(&f.path).unwrap();
    probe.execute_batch("DROP TRIGGER fail_receipt;").unwrap();
    drop(probe);
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().unknown, 1);
    adapter.tick().await.unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn pause_cancels_durably_discovered_but_not_started_parts() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.close().await.unwrap();
    let probe = rusqlite::Connection::open(&f.path).unwrap();
    probe.execute_batch("CREATE TRIGGER fail_begin BEFORE UPDATE OF status ON parts WHEN NEW.status='sending' BEGIN SELECT RAISE(ABORT,'fixture fault');END;").unwrap();
    drop(probe);
    f.active("a", "Do not replay after pause").await;
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await, Err(Error::Storage));
    assert_eq!(adapter.status().await.unwrap().pending, 1);
    assert!(f.calls("sendMessage").is_empty());
    adapter.close().await.unwrap();
    let probe = rusqlite::Connection::open(&f.path).unwrap();
    probe.execute_batch("DROP TRIGGER fail_begin;").unwrap();
    drop(probe);
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(false, now()).await.unwrap();
    adapter.set_enabled(true, now()).await.unwrap();
    assert_eq!(adapter.status().await.unwrap().pending, 0);
    adapter.tick().await.unwrap();
    assert!(f.calls("sendMessage").is_empty());
    adapter.close().await.unwrap();
}

#[tokio::test]
#[ignore = "internal subprocess fixture; explicitly invoked by separate_process_reopen_preserves_delivery"]
async fn fixture_process_worker() {
    assert_eq!(
        std::env::var("AINBOX_TELEGRAM_FIXTURE_WORKER").as_deref(),
        Ok("owned-loopback-fixture")
    );
    let path = PathBuf::from(std::env::var_os("AINBOX_TELEGRAM_FIXTURE_STATE").unwrap());
    let allowed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/telegram-consumer-tests")
        .canonicalize()
        .unwrap();
    assert!(path.canonicalize().unwrap().starts_with(allowed));
    let core = std::env::var("AINBOX_TELEGRAM_FIXTURE_CORE").unwrap();
    let bot = std::env::var("AINBOX_TELEGRAM_FIXTURE_BOT").unwrap();
    let id = std::env::var("AINBOX_TELEGRAM_FIXTURE_ID")
        .unwrap()
        .parse()
        .unwrap();
    let token = std::env::var("AINBOX_TELEGRAM_FIXTURE_KEY").unwrap();
    let mut adapter = Adapter::open(
        &path,
        Consumer::new(&core, id, &token).unwrap(),
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &bot).unwrap(),
        42,
        42,
    )
    .await
    .unwrap();
    let report = adapter.tick().await.unwrap();
    println!(
        "fixture sent={} unknown={}",
        report.sent_parts, report.unknown_parts
    );
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn separate_process_reopen_preserves_delivery() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.close().await.unwrap();
    f.active("a", "External process").await;
    for expected in [1, 0] {
        let exe = std::env::current_exe().unwrap();
        let path = f.path.clone();
        let core = f.core.clone();
        let bot = f.bot.clone();
        let id = f.reader_id;
        let token = f.reader_token.clone();
        let output = tokio::task::spawn_blocking(move || {
            std::process::Command::new(exe)
                .args([
                    "--exact",
                    "fixture_process_worker",
                    "--ignored",
                    "--nocapture",
                ])
                .env("AINBOX_TELEGRAM_FIXTURE_WORKER", "owned-loopback-fixture")
                .env("AINBOX_TELEGRAM_FIXTURE_STATE", path)
                .env("AINBOX_TELEGRAM_FIXTURE_CORE", core)
                .env("AINBOX_TELEGRAM_FIXTURE_BOT", bot)
                .env("AINBOX_TELEGRAM_FIXTURE_ID", id.to_string())
                .env("AINBOX_TELEGRAM_FIXTURE_KEY", token)
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains(&format!("fixture sent={expected} unknown=0"))
        );
    }
    assert_eq!(f.calls("sendMessage").len(), 1);
}

#[derive(Clone, Default)]
struct FixtureSecrets {
    values: Arc<Mutex<std::collections::BTreeMap<String, String>>>,
    fail_set: Arc<std::sync::atomic::AtomicBool>,
}
impl ainbox_telegram::secrets::SecretStore for FixtureSecrets {
    fn get(&self, reference: &str) -> Result<Option<String>, Error> {
        Ok(self.values.lock().unwrap().get(reference).cloned())
    }
    fn set(&self, reference: &str, value: &str) -> Result<(), Error> {
        if self
            .fail_set
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(Error::Unavailable);
        }
        self.values
            .lock()
            .unwrap()
            .insert(reference.to_owned(), value.to_owned());
        Ok(())
    }
}
fn setup_directory(f: &Fixture) -> PathBuf {
    let dir = f.path.parent().unwrap().join("setup");
    std::fs::create_dir(&dir).unwrap();
    dir
}
#[cfg(windows)]
fn setup_profile(directory: &std::path::Path) -> String {
    let db = rusqlite::Connection::open(directory.join("telegram-setup.sqlite3")).unwrap();
    let body: String = db
        .query_row("SELECT body FROM setup WHERE id=1", [], |r| r.get(0))
        .unwrap();
    serde_json::from_str::<Value>(&body).unwrap()["profile"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn pairing_message(id: i64, user: i64, code: &str, date: i64) -> Value {
    json!({"update_id":id,"message":{"date":date,"text":code,"from":{"id":user,"is_bot":false,"first_name":"Owner"},"chat":{"id":user,"type":"private"}}})
}

#[tokio::test]
async fn setup_self_registers_then_confirms_exact_private_proof_without_grant_bypass() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    let mut setup = Setup::open(&directory, Some(&f.core), secrets.clone())
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    assert_eq!(
        setup.status(now()).await.unwrap().registration,
        "notRegistered"
    );
    setup.connect_bot(BOT_TOKEN.into()).await.unwrap();
    let id = setup.register_consumer().await.unwrap();
    let clients = f.db.list_inbox_clients().await.unwrap();
    assert!(
        clients
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .grants
            .is_empty()
    );
    assert!(matches!(setup.adapter().await, Err(Error::SetupIncomplete)));
    assert!(matches!(
        setup.begin_pairing(false, now()).await,
        Err(Error::Configuration)
    ));
    assert!(f.calls("getUpdates").is_empty());
    let start = now();
    let challenge = setup.begin_pairing(true, start).await.unwrap();
    let mut forged = pairing_message(2, 42, &challenge.command, start / 1000);
    forged["message"]["from"]["is_bot"] = json!(true);
    let mut group = pairing_message(3, 42, &challenge.command, start / 1000);
    group["message"]["chat"]["type"] = json!("group");
    let mut forwarded = pairing_message(4, 42, &challenge.command, start / 1000);
    forwarded["message"]["forward_origin"] = json!({"type":"user"});
    f.state.lock().unwrap().updates = vec![
        pairing_message(1, 42, "/start wrong", start / 1000),
        forged,
        group,
        forwarded,
        pairing_message(5, 42, &challenge.command, start / 1000 - 1),
        pairing_message(6, 42, &challenge.command, start / 1000 + 100),
        pairing_message(7, 42, &challenge.command, start / 1000),
        pairing_message(8, 43, &challenge.command, start / 1000),
    ];
    let status = setup.poll_pairing(start).await.unwrap();
    assert_eq!(status.candidate.unwrap().user_id, 42);
    let polls = f.calls("getUpdates").len();
    setup.poll_pairing(start).await.unwrap();
    assert_eq!(f.calls("getUpdates").len(), polls);
    assert_eq!(
        setup.confirm_pairing(&challenge.id, 43, 43, start).await,
        Err(Error::Conflict)
    );
    setup
        .confirm_pairing(&challenge.id, 42, 42, start)
        .await
        .unwrap();
    assert_eq!(
        setup.confirm_pairing(&challenge.id, 42, 42, start).await,
        Err(Error::Conflict)
    );
    let mut adapter = setup.adapter().await.unwrap();
    assert_eq!(adapter.set_enabled(true, 1).await, Err(Error::Forbidden));
    adapter.close().await.unwrap();
    f.db.admin_replace_inbox_grants(
        id,
        &[InboxGrant {
            inbox: f.inbox.clone(),
            can_mark_read: false,
            ..InboxGrant::default()
        }],
    )
    .await
    .unwrap();
    let mut adapter = setup.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("setup", "New setup path").await;
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    adapter.close().await.unwrap();
    let calls = f.state.lock().unwrap().calls.len();
    let view = Setup::<FixtureSecrets>::read_status(&directory, now()).unwrap();
    assert_eq!(view.recipient.unwrap().chat_id, 42);
    assert_eq!(f.state.lock().unwrap().calls.len(), calls);
    setup.close().await.unwrap();
    let mut setup = Setup::open(&directory, None, secrets.clone())
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    assert_eq!(setup.register_consumer().await.unwrap(), id);
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    setup.close().await.unwrap();
    let bytes = std::fs::read(directory.join("telegram-setup.sqlite3")).unwrap();
    for token in secrets.values.lock().unwrap().values() {
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()));
    }
    let code = challenge.command.strip_prefix("/start ").unwrap();
    assert!(!bytes.windows(code.len()).any(|w| w == code.as_bytes()));
}

#[tokio::test]
async fn setup_recovers_saved_key_after_receipt_fault_with_get_not_second_registration() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    let setup = Setup::open(&directory, Some(&f.core), secrets.clone())
        .await
        .unwrap();
    setup.close().await.unwrap();
    let probe = rusqlite::Connection::open(directory.join("telegram-setup.sqlite3")).unwrap();
    probe.execute_batch("CREATE TRIGGER fail_ready BEFORE UPDATE ON setup WHEN json_extract(NEW.body,'$.registration.state')='ready' BEGIN SELECT RAISE(ABORT,'fixture fault');END;").unwrap();
    drop(probe);
    let mut setup = Setup::open(&directory, None, secrets.clone())
        .await
        .unwrap();
    assert_eq!(setup.register_consumer().await, Err(Error::Storage));
    setup.close().await.unwrap();
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    let probe = rusqlite::Connection::open(directory.join("telegram-setup.sqlite3")).unwrap();
    probe.execute_batch("DROP TRIGGER fail_ready;").unwrap();
    drop(probe);
    let mut setup = Setup::open(&directory, None, secrets).await.unwrap();
    let id = setup.register_consumer().await.unwrap();
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    assert_eq!(setup.status(now()).await.unwrap().consumer_id, Some(id));
    setup.close().await.unwrap();
}

#[tokio::test]
async fn setup_unknown_enrollment_or_missing_revoked_key_never_reenrolls() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    secrets
        .fail_set
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut setup = Setup::open(&directory, Some(&f.core), secrets.clone())
        .await
        .unwrap();
    assert_eq!(setup.register_consumer().await, Err(Error::Unavailable));
    setup.close().await.unwrap();
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    let mut setup = Setup::open(&directory, None, secrets).await.unwrap();
    assert_eq!(
        setup.register_consumer().await,
        Err(Error::RegistrationUnknown)
    );
    setup.close().await.unwrap();
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    let fresh = directory.parent().unwrap().join("fresh");
    std::fs::create_dir(&fresh).unwrap();
    let secrets = FixtureSecrets::default();
    let mut setup = Setup::open(&fresh, Some(&f.core), secrets.clone())
        .await
        .unwrap();
    let id = setup.register_consumer().await.unwrap();
    f.db.admin_revoke_inbox_client(id).await.unwrap();
    assert_eq!(setup.register_consumer().await, Err(Error::Unauthorized));
    secrets.values.lock().unwrap().clear();
    assert_eq!(
        setup.register_consumer().await,
        Err(Error::CredentialMissing)
    );
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 3);
    setup.close().await.unwrap();
}

#[tokio::test]
async fn pairing_checks_ownership_webhook_conflict_expiry_and_exact_candidate() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    let mut setup = Setup::open(&directory, Some(&f.core), secrets)
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    f.state.lock().unwrap().webhook = true;
    assert_eq!(
        setup.connect_bot(BOT_TOKEN.into()).await,
        Err(Error::PollingConflict)
    );
    assert!(setup.status(now()).await.unwrap().bot.is_none());
    f.state.lock().unwrap().webhook = false;
    setup.connect_bot(BOT_TOKEN.into()).await.unwrap();
    let start = now();
    let challenge = setup.begin_pairing(true, start).await.unwrap();
    f.state.lock().unwrap().poll_conflict = true;
    assert!(matches!(
        setup.poll_pairing(start).await,
        Err(Error::PollingConflict)
    ));
    f.state.lock().unwrap().poll_conflict = false;
    f.state.lock().unwrap().updates =
        vec![pairing_message(1, 42, &challenge.command, start / 1000)];
    assert!(matches!(
        setup.poll_pairing(challenge.expires_at).await,
        Err(Error::PairingExpired)
    ));
    assert!(
        setup
            .status(challenge.expires_at)
            .await
            .unwrap()
            .candidate
            .is_none()
    );
    assert_eq!(
        setup
            .confirm_pairing(&challenge.id, 42, 42, challenge.expires_at)
            .await,
        Err(Error::PairingExpired)
    );
    let second = setup.begin_pairing(true, start + 1).await.unwrap();
    // Old proof stays invalid after an explicit new challenge; cursor advances only on a successful batch.
    assert!(
        setup
            .poll_pairing(start + 1)
            .await
            .unwrap()
            .candidate
            .is_none()
    );
    f.state.lock().unwrap().updates =
        vec![pairing_message(2, 42, &second.command, (start + 1) / 1000)];
    assert_eq!(
        setup
            .poll_pairing(start + 1)
            .await
            .unwrap()
            .candidate
            .unwrap()
            .user_id,
        42
    );
    setup.close().await.unwrap();
}

#[tokio::test]
async fn pairing_reads_a_large_but_bounded_batch_of_normal_updates() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let mut setup = Setup::open(&directory, Some(&f.core), FixtureSecrets::default())
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    setup.connect_bot(BOT_TOKEN.into()).await.unwrap();
    let start = now();
    let challenge = setup.begin_pairing(true, start).await.unwrap();
    let mut updates = (1..100)
        .map(|id| pairing_message(id, 42, &"x".repeat(4096), start / 1000))
        .collect::<Vec<_>>();
    updates.push(pairing_message(100, 42, &challenge.command, start / 1000));
    f.state.lock().unwrap().updates = updates;
    let status = setup.poll_pairing(start).await.unwrap();
    assert_eq!(status.candidate.unwrap().user_id, 42);
    assert!(f.calls("sendMessage").is_empty());
    setup.close().await.unwrap();
}

#[tokio::test]
async fn lost_registration_http_receipt_never_causes_a_second_post() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let handler_count = count.clone();
    let core = f.core.clone();
    let (proxy, task) = serve(Router::new().route(
        "/v1/consumers",
        post(move || {
            let count = handler_count.clone();
            let core = core.clone();
            async move {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Client::new()
                    .post(format!("{core}/v1/consumers"))
                    .json(&json!({"name":"Telegram"}))
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap();
                (StatusCode::CREATED, "{lost-response")
            }
        }),
    ))
    .await;
    let mut setup = Setup::open(&directory, Some(&proxy), FixtureSecrets::default())
        .await
        .unwrap();
    assert_eq!(setup.register_consumer().await, Err(Error::InvalidResponse));
    assert_eq!(
        setup.register_consumer().await,
        Err(Error::RegistrationUnknown)
    );
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    setup.close().await.unwrap();
    task.abort();
}

#[tokio::test]
async fn registration_marker_failure_prevents_any_external_enrollment() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    let setup = Setup::open(&directory, Some(&f.core), secrets.clone())
        .await
        .unwrap();
    setup.close().await.unwrap();
    let db = rusqlite::Connection::open(directory.join("telegram-setup.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_marker BEFORE UPDATE ON setup BEGIN SELECT RAISE(ABORT,'fixture fault');END;").unwrap();
    drop(db);
    let mut setup = Setup::open(&directory, None, secrets).await.unwrap();
    assert_eq!(setup.register_consumer().await, Err(Error::Storage));
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 1);
    assert_eq!(
        setup.status(now()).await.unwrap().registration,
        "notRegistered"
    );
    setup.close().await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires staged ainbox-telegram executable; owning verifier invokes against disposable core and its own temporary OS credential"]
async fn standalone_cli_help_init_registration_and_status() {
    struct OwnCredential(String);
    impl Drop for OwnCredential {
        fn drop(&mut self) {
            if let Ok(entry) = keyring::Entry::new("AInbox Telegram Consumer", &self.0) {
                let _ = entry.delete_credential();
            }
        }
    }
    async fn command(exe: PathBuf, directory: PathBuf, args: Vec<String>) -> std::process::Output {
        tokio::task::spawn_blocking(move || {
            std::process::Command::new(exe)
                .arg("--state-dir")
                .arg(directory)
                .args(args)
                .output()
                .unwrap()
        })
        .await
        .unwrap()
    }
    let exe =
        PathBuf::from(std::env::var_os("AINBOX_TELEGRAM_TEST_EXE").expect("Use owning verifier"));
    assert!(exe.is_absolute());
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let help = std::process::Command::new(&exe)
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("run-once"));
    let init = command(
        exe.clone(),
        directory.clone(),
        vec!["init".into(), f.core.clone()],
    )
    .await;
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let profile = setup_profile(&directory);
    let reference = format!("v1/{profile}/consumer");
    assert!(matches!(
        keyring::Entry::new("AInbox Telegram Consumer", &reference)
            .unwrap()
            .get_password(),
        Err(keyring::Error::NoEntry)
    ));
    let own = OwnCredential(reference);
    let first = command(exe.clone(), directory.clone(), vec!["register".into()]).await;
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    let token = keyring::Entry::new("AInbox Telegram Consumer", &own.0)
        .unwrap()
        .get_password()
        .unwrap();
    let again = command(exe.clone(), directory.clone(), vec!["register".into()]).await;
    assert!(again.status.success());
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    let status = command(exe.clone(), directory.clone(), vec!["status".into()]).await;
    assert!(status.status.success());
    let view: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(view["registration"], "registered");
    assert!(view["recipient"].is_null());
    let helper = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/telegram-consumer.ps1");
    let helper_exe = exe.clone();
    let helper_directory = directory.clone();
    let helper_result = tokio::task::spawn_blocking(move || {
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(helper)
            .args(["-Action", "Status", "-Executable"])
            .arg(helper_exe)
            .arg("-StateDirectory")
            .arg(helper_directory)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        helper_result.status.success(),
        "{}",
        String::from_utf8_lossy(&helper_result.stderr)
    );
    let helper_view: Value = serde_json::from_slice(&helper_result.stdout).unwrap();
    assert_eq!(helper_view["consumerId"], view["consumerId"]);
    let invalid_dir = directory.parent().unwrap().join("invalid-cli");
    std::fs::create_dir(&invalid_dir).unwrap();
    let invalid = command(
        exe.clone(),
        invalid_dir.clone(),
        vec!["bot".into(), "FORBIDDEN_ARGUMENT".into()],
    )
    .await;
    assert!(!invalid.status.success());
    assert!(!invalid_dir.join("telegram-setup.sqlite3").exists());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("FORBIDDEN_ARGUMENT"));
    for bytes in [
        &first.stdout,
        &again.stdout,
        &status.stdout,
        &helper_result.stdout,
    ] {
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()));
    }
    assert!(f.calls("sendMessage").is_empty() && f.calls("getUpdates").is_empty());
    drop(own);
    assert!(matches!(
        keyring::Entry::new(
            "AInbox Telegram Consumer",
            &format!("v1/{profile}/consumer")
        )
        .unwrap()
        .get_password(),
        Err(keyring::Error::NoEntry)
    ));
}
