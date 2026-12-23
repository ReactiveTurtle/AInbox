#![cfg(feature = "legacy-postgres")]
use ainbox::{
    postgres::PostgresInbox,
    secrets::{SecretStore, WindowsSecrets},
    service::{admin::LocalAdmin, generate_token, telegram::TelegramSettings},
    telegram::*,
    telegram_api::TelegramApi,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[derive(Default)]
struct F {
    updates: Vec<Value>,
    replies: Vec<Value>,
    turn: i64,
    sent: Vec<String>,
    deleted: Vec<i64>,
    fail: bool,
    forms: Vec<Value>,
    permissions: Vec<Value>,
    answers: Vec<Value>,
    edits: Vec<Value>,
    edit_fail: bool,
    delete_fail: bool,
    edit_not_modified: bool,
    answer_fail: bool,
    answer_unknown: bool,
    managed: bool,
    prompt_fail: bool,
    form_reads: Vec<String>,
    failed_session: Option<String>,
    markups: Vec<Value>,
    callback_answers: Vec<Value>,
    markup_fail: bool,
    sent_payloads: Vec<Value>,
    pause_history: Option<Arc<tokio::sync::Notify>>,
    history_started: Arc<tokio::sync::Notify>,
    pause_poll: Option<Arc<tokio::sync::Notify>>,
    poll_started: Arc<tokio::sync::Notify>,
    include_fast: bool,
}
async fn native(Path(session): Path<String>, State(f): State<Arc<Mutex<F>>>) -> Json<Value> {
    let f = f.lock().unwrap();
    let n = f.turn;
    Json(
        json!({"data":{"id":session,"title":"Test","agent":"Agent","metadata":{"ainbox":{"createdBy":if f.managed{"todograph"}else{"other"}}},"location":{"directory":if session=="ses_other"{"D:/other-project"}else{"C:/test"}},"time":{"updated":n,"busy":n,"idle":if n%2==0{n}else{n-1}}}}),
    )
}
async fn sessions(State(f): State<Arc<Mutex<F>>>) -> Json<Value> {
    let mut data = vec![json!({"id":"ses_test"}), json!({"id":"ses_other"})];
    if f.lock().unwrap().include_fast {
        data.push(json!({"id":"ses_fast"}));
    }
    Json(json!({"data":data,"cursor":{"next":null}}))
}
async fn messages(State(f): State<Arc<Mutex<F>>>) -> Json<Value> {
    fixture_messages(f, false).await
}
async fn other_messages(State(f): State<Arc<Mutex<F>>>) -> Json<Value> {
    fixture_messages(f, true).await
}
async fn fixture_messages(f: Arc<Mutex<F>>, unrelated: bool) -> Json<Value> {
    let (n, pause, started) = {
        let f = f.lock().unwrap();
        (f.turn, f.pause_history.clone(), f.history_started.clone())
    };
    if let Some(pause) = pause.filter(|_| unrelated) {
        started.notify_one();
        pause.notified().await;
    }
    Json(
        json!({"data":[{"type":"idle","id":format!("msg_i{n}"),"outcome":"succeeded"},{"type":"assistant","id":format!("msg_a{n}"),"finish":"stop","time":{"completed":1},"content":[{"type":"text","text":"Hello"}]}],"cursor":{"next":null}}),
    )
}
async fn bot(
    State(f): State<Arc<Mutex<F>>>,
    Path(method): Path<String>,
    Json(b): Json<Value>,
) -> Json<Value> {
    if method == "getUpdates" {
        let (pause, started) = {
            let f = f.lock().unwrap();
            (f.pause_poll.clone(), f.poll_started.clone())
        };
        if let Some(pause) = pause {
            started.notify_one();
            pause.notified().await;
        }
    }
    let mut f = f.lock().unwrap();
    match method.as_str() {
        "getUpdates" => Json(
            json!({"ok":true,"result":f.updates.iter().filter(|u|u["update_id"].as_i64().unwrap() >= b["offset"].as_i64().unwrap()).collect::<Vec<_>>()}),
        ),
        "editMessageText" => {
            f.edits.push(b.clone());
            if f.edit_fail {
                return Json(json!({"ok":false,"error_code":503}));
            }
            if f.edit_not_modified {
                return Json(
                    json!({"ok":false,"error_code":400,"description":"Bad Request: message is not modified: specified new message content is exactly the same"}),
                );
            }
            Json(json!({"ok":true,"result":{"message_id":b["message_id"]}}))
        }
        "editMessageReplyMarkup" => {
            f.markups.push(b.clone());
            if f.markup_fail {
                return Json(json!({"ok":false,"error_code":503}));
            }
            Json(json!({"ok":true,"result":{"message_id":b["message_id"]}}))
        }
        "answerCallbackQuery" => {
            f.callback_answers.push(b);
            Json(json!({"ok":true,"result":true}))
        }
        "sendMessage" => {
            if f.fail {
                return Json(json!({"ok":false}));
            }
            f.sent.push(b["text"].as_str().unwrap().into());
            f.sent_payloads.push(b.clone());
            Json(json!({"ok":true,"result":{"message_id":f.sent.len()}}))
        }
        "deleteMessage" => {
            if f.delete_fail {
                return Json(json!({"ok":false,"error_code":503}));
            }
            f.deleted.push(b["message_id"].as_i64().unwrap());
            Json(json!({"ok":true,"result":true}))
        }
        _ => panic!(),
    }
}
async fn prompt(
    State(f): State<Arc<Mutex<F>>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut f = f.lock().unwrap();
    f.replies.push(body);
    if f.prompt_fail {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"fixture lost acknowledgement"})),
        );
    }
    (StatusCode::OK, Json(json!({"data":{"id":"x"}})))
}
async fn received_message(
    Path(id): Path<String>,
    State(f): State<Arc<Mutex<F>>>,
) -> (StatusCode, Json<Value>) {
    if f.lock().unwrap().replies.iter().any(|v| v["id"] == id) {
        (
            StatusCode::OK,
            Json(json!({"data":{"type":"user","id":id,"sessionID":"ses_test"}})),
        )
    } else {
        (StatusCode::NOT_FOUND, Json(json!({"error":"missing"})))
    }
}
async fn forms(
    Path(session): Path<String>,
    State(f): State<Arc<Mutex<F>>>,
) -> (StatusCode, Json<Value>) {
    let mut f = f.lock().unwrap();
    f.form_reads.push(session.clone());
    if f.failed_session.as_deref() == Some(&session) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"unavailable"})),
        );
    }
    (
        StatusCode::OK,
        Json(
            json!({"data":f.forms.iter().filter(|q|q["sessionID"] == session).collect::<Vec<_>>()}),
        ),
    )
}
async fn permissions(Path(session): Path<String>, State(f): State<Arc<Mutex<F>>>) -> Json<Value> {
    Json(
        json!({"data":f.lock().unwrap().permissions.iter().filter(|q|q["sessionID"] == session).collect::<Vec<_>>()}),
    )
}
async fn answer(
    State(f): State<Arc<Mutex<F>>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut f = f.lock().unwrap();
    if f.answer_fail {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid answer"})),
        );
    }
    f.answers.push(body);
    if f.answer_unknown {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"lost acknowledgement"})),
        );
    }
    (StatusCode::OK, Json(json!({"data":true})))
}
fn reply(update: i64, message: i64, text: &str) -> Value {
    json!({"update_id":update+100,"message":{"from":{"id":42,"is_bot":false,"first_name":"Owner"},"chat":{"id":42,"type":"private"},"text":text,"reply_to_message":{"message_id":message},"date":1}})
}
fn callback(update: i64, message: i64, data: &str) -> Value {
    json!({"update_id":update,"callback_query":{"id":format!("callback-{update}"),"from":{"id":42,"is_bot":false,"first_name":"Owner"},"message":{"message_id":message,"chat":{"id":42,"type":"private"}},"data":data}})
}
#[tokio::test]
#[ignore]
async fn real_pipeline() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").unwrap();
    let r = PostgresInbox::connect(&url).await.unwrap();
    let (g, s) = r.telegram_settings().await.unwrap();
    if let Some(c) = &s.connection
        && c.token_ref.starts_with("test:")
        && c.bot.username == "test"
        && c.bot.name == "test"
    {
        WindowsSecrets.delete(&c.token_ref).unwrap();
        r.save_telegram_settings(g, &TelegramState::default())
            .await
            .unwrap();
    }
    let (g, s) = r.telegram_settings().await.unwrap();
    assert!(s.connection.is_none());
    let f = Arc::new(Mutex::new(F::default()));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let o = format!("http://{}", l.local_addr().unwrap());
    let suffix = ainbox::service::admin::now();
    let ui_name = format!("ui-{suffix}");
    let routes = Router::new()
        .route(
            "/api/info",
            get(|| async { Json(json!({"version":"2.2.7"})) }),
        )
        .route("/api/session/{session}", get(native))
        .route("/api/session", get(sessions))
        .route(
            "/api/debug/location",
            get(|| async {
                Json(json!([{"directory":"C:/test"},{"directory":"D:/other-project"}]))
            }),
        )
        // Location-scoped routes are empty at the server's default directory.
        .route(
            "/api/form",
            get(|| async { Json(json!({"data":[],"location":{"directory":"C:/home"}})) }),
        )
        .route(
            "/api/permission/request",
            get(|| async { Json(json!({"data":[],"location":{"directory":"C:/home"}})) }),
        )
        .route("/api/session/{session}/form", get(forms))
        .route("/api/session/{session}/permission", get(permissions))
        .route("/api/session/ses_test/form/{id}/reply", post(answer))
        .route("/api/session/ses_test/permission/{id}/reply", post(answer))
        .route("/api/session/ses_test/prompt", post(prompt))
        .route("/api/session/ses_fast/prompt", post(prompt))
        .route("/api/session/ses_fast/form/{id}/reply", post(answer))
        .route("/api/session/ses_fast/permission/{id}/reply", post(answer))
        .route("/api/session/ses_fast/message", get(messages))
        .route("/api/session/ses_test/message", get(messages))
        .route("/api/session/ses_test/message/{id}", get(received_message))
        .route("/api/session/ses_other/message", get(other_messages))
        .route("/bott/{method}", post(bot))
        .with_state(f.clone());
    let routes = routes
        .merge(ainbox::service::http::router(
            ainbox::service::InboxService::new(r.clone()),
        ))
        .merge(
            ainbox::service::completion_replies::CompletionReplies::new(
                r.clone(),
                Some(ainbox::opencode::OpenCodeClient::new(&o, Some("")).unwrap()),
            )
            .allow_consumer(ui_name.clone())
            .routes(),
        );
    let t = tokio::spawn(async move { axum::serve(l, routes).await.unwrap() });
    let key = format!("test:{}", generate_token().unwrap());
    WindowsSecrets.set(&key, "t").unwrap();
    let mut s = TelegramState {
        watch: Some(Watch {
            all: false,
            origin: o.clone(),
            sessions: vec!["ses_test".into()],
        }),
        enabled: true,
        cutoff: r.cutoff().await.unwrap(),
        connection: Some(Connection {
            revision: "x".into(),
            bot: BotIdentity {
                id: ainbox::service::admin::now(),
                username: "test".into(),
                name: "test".into(),
            },
            token_ref: key.clone(),
            recipient: Some(Recipient {
                user_id: 42,
                chat_id: 42,
                name: "Owner".into(),
            }),
        }),
        ..Default::default()
    };
    r.save_telegram_settings(g, &s).await.unwrap();
    let make = || {
        TelegramSettings::new(
            r.clone(),
            WindowsSecrets,
            TelegramApi::loopback_fixture(o.clone()).unwrap(),
            Arc::new(LocalAdmin::new(WindowsSecrets, "http://127.0.0.1:5218".into()).unwrap()),
        )
        .native(o.clone(), "".into())
    };
    make().tick().await.unwrap();
    f.lock().unwrap().turn = 2;
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().sent.len(), 1);
    assert!(f.lock().unwrap().sent[0].contains("Проект"));
    assert!(f.lock().unwrap().sent[0].contains("C:/test"));
    assert!(f.lock().unwrap().sent[0].starts_with("✅"));
    // Existing pre-format messages are edited in place, not re-sent.
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    sqlx::query("UPDATE ainbox.telegram_delivery SET body='Источник: OpenCode\nLegacy final answer' WHERE token_ref=$1")
        .bind(&key).execute(&pool).await.unwrap();
    make().tick().await.unwrap();
    assert!(
        f.lock().unwrap().edits.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .starts_with("✅")
    );
    assert!(
        f.lock().unwrap().edits.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("Legacy final answer")
    );
    // The TodoGraph consumer receives a typed reply capability from AInbox,
    // not an executable target inferred from caller-supplied sessionId.
    let (ui_id, ui_key) = r
        .create_consumer(&ui_name, "personal", true, true)
        .await
        .unwrap();
    let (read_id, read_key) = r
        .create_consumer(&format!("read-{suffix}"), "personal", true, false)
        .await
        .unwrap();
    let (foreign_id, foreign_key) = r
        .create_consumer(&format!("foreign-{suffix}"), "foreign", true, true)
        .await
        .unwrap();
    let (ungranted_id, ungranted_key) = r
        .create_consumer(&format!("ungranted-{suffix}"), "personal", true, true)
        .await
        .unwrap();
    let notification: i64 = sqlx::query_scalar(
        "SELECT id FROM ainbox.notifications WHERE opencode_origin=$1 ORDER BY id DESC LIMIT 1",
    )
    .bind(format!("{o}/"))
    .fetch_one(&pool)
    .await
    .unwrap();
    let api = reqwest::Client::new();
    let view: Value = api
        .get(format!("{o}/v1/notifications/{notification}/completion"))
        .bearer_auth(&ui_key)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(view["replyStatus"], "Available");
    assert_eq!(view["directory"], "C:/test");
    assert_eq!(
        f.lock().unwrap().sent_payloads[0]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "ainbox:read"
    );
    let mut forged = callback(1, 1, "ainbox:read");
    forged["callback_query"]["from"]["id"] = 99.into();
    let mut foreign_chat = callback(2, 1, "ainbox:read");
    foreign_chat["callback_query"]["message"]["chat"]["id"] = 99.into();
    f.lock().unwrap().updates = vec![forged, foreign_chat, callback(3, 999999, "ainbox:read")];
    make().tick().await.unwrap();
    let read: Option<i64> =
        sqlx::query_scalar("SELECT read_at_millis FROM ainbox.notifications WHERE id=$1")
            .bind(notification)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(read.is_none());
    f.lock().unwrap().delete_fail = true;
    f.lock().unwrap().updates = vec![callback(4, 1, "ainbox:read"), callback(5, 1, "ainbox:read")];
    make().tick().await.unwrap();
    let first_read: Option<i64> =
        sqlx::query_scalar("SELECT read_at_millis FROM ainbox.notifications WHERE id=$1")
            .bind(notification)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(first_read.is_some());
    f.lock().unwrap().delete_fail = false;
    sqlx::query("UPDATE ainbox.telegram_delivery SET next_attempt=0 WHERE notification_id=$1")
        .bind(notification)
        .execute(&pool)
        .await
        .unwrap();
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().deleted, vec![1]);
    for key in [&ui_key, &read_key, &ungranted_key] {
        let page: ainbox::inbox::InboxPage = api
            .get(format!("{o}/v1/inbox?limit=100"))
            .bearer_auth(key)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            page.items
                .iter()
                .find(|i| i.id == notification)
                .unwrap()
                .read_at_millis,
            first_read
        );
    }
    assert!(f.lock().unwrap().replies.is_empty());
    assert!(f.lock().unwrap().answers.is_empty());
    assert_eq!(f.lock().unwrap().deleted, vec![1]);
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{notification}/reply"))
            .bearer_auth(&ungranted_key)
            .json(&json!({"text":"Go"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{notification}/reply"))
            .bearer_auth(&read_key)
            .json(&json!({"text":"Go"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{notification}/reply"))
            .bearer_auth(&foreign_key)
            .json(&json!({"text":"Go"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    f.lock().unwrap().prompt_fail = true;
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{notification}/reply"))
            .bearer_auth(&ui_key)
            .json(&json!({"text":"Go"}))
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
    f.lock().unwrap().prompt_fail = false;
    for _ in 0..2 {
        let sent: Value = api
            .post(format!("{o}/v1/notifications/{notification}/reply"))
            .bearer_auth(&ui_key)
            .json(&json!({"text":"Go"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sent["replyStatus"], "Sent");
    }
    assert_eq!(f.lock().unwrap().replies.len(), 1);
    let attributed:Value=api.post(format!("{o}/v1/notifications")).bearer_auth(&ui_key).json(&json!({"externalId":"ordinary-attribution","title":"Plain notice","message":"Not a continuation capability","sessionId":"ses_test"})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let attributed = attributed["id"].as_i64().unwrap();
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{attributed}/reply"))
            .bearer_auth(&ui_key)
            .json(&json!({"text":"must not be sent"}))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    f.lock().unwrap().updates = vec![
        json!({"update_id":101,"message":{"from":{"id":42,"is_bot":false,"first_name":"Owner"},"chat":{"id":42,"type":"private"},"text":"Go","reply_to_message":{"message_id":1},"date":1}}),
    ];
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().replies.len(), 1);
    // Already removed on explicit read; accepting the reply must not recreate it.
    assert_eq!(f.lock().unwrap().deleted, vec![1]);
    let edited = f.lock().unwrap().edits.len();
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().edits.len(), edited);
    assert_eq!(f.lock().unwrap().sent.len(), 1);
    f.lock().unwrap().turn = 3;
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().deleted, vec![1]);
    f.lock().unwrap().turn = 4;
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().sent.len(), 2);
    let next_notification: i64 = sqlx::query_scalar(
        "SELECT id FROM ainbox.notifications WHERE opencode_origin=$1 ORDER BY id DESC LIMIT 1",
    )
    .bind(format!("{o}/"))
    .fetch_one(&pool)
    .await
    .unwrap();
    f.lock().unwrap().turn = 5;
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{next_notification}/reply"))
            .bearer_auth(&ui_key)
            .json(&json!({"text":"stale must not dispatch"}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    f.lock().unwrap().turn = 4;
    f.lock().unwrap().managed = true;
    assert_eq!(
        api.post(format!("{o}/v1/notifications/{next_notification}/reply"))
            .bearer_auth(&ui_key)
            .json(&json!({"text":"managed must not dispatch"}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    f.lock().unwrap().managed = false;
    assert_eq!(f.lock().unwrap().replies.len(), 1);
    f.lock().unwrap().updates = vec![reply(2, 2, "Next turn")];
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().replies.len(), 2);
    f.lock().unwrap().fail = true;
    f.lock().unwrap().turn = 6;
    make().tick().await.unwrap();
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().sent.len(), 2);
    // TodoGraph completion is excluded, but its questions still arrive.
    {
        let mut f = f.lock().unwrap();
        f.fail = false;
        f.managed = true;
        f.forms = vec![
            json!({"id":"frm_test","sessionID":"ses_test","title":"Choose","fields":[{"key":"choice","type":"string","title":"Вариант","description":"Какой вариант?","options":[{"value":"a","label":"Первый"}]}]}),
        ];
    }
    make().tick().await.unwrap();
    let question_id = f.lock().unwrap().sent.len() as i64;
    {
        let f = f.lock().unwrap();
        let text = f.sent.last().unwrap();
        assert!(text.starts_with("🟡 Ожидает ответа"));
        for part in ["Test", "ses_test", "C:/test", "Какой вариант?", "1: Первый"]
        {
            assert!(text.contains(part));
        }
        assert!(!text.contains("JSON"));
        assert_eq!(
            f.sent_payloads.last().unwrap()["reply_markup"]["inline_keyboard"][0][0]["text"],
            "Первый"
        );
    }
    // A button saves a draft, including across worker reconstruction. Duplicate
    // updates never advance/toggle the same answer a second time.
    f.lock().unwrap().updates = vec![
        callback(103, question_id, "form:select:0:0"),
        callback(103, question_id, "form:select:0:0"),
    ];
    make().tick().await.unwrap();
    assert!(f.lock().unwrap().answers.is_empty());
    // Native rejection must never be labelled as answered.
    {
        let mut f = f.lock().unwrap();
        f.updates = vec![callback(104, question_id, "form:submit")];
        f.answer_fail = true;
    }
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().answers.len(), 0);
    // Successful native answer + failed Telegram delete: persist and retry after restart.
    {
        let mut f = f.lock().unwrap();
        f.answer_fail = false;
        f.delete_fail = true;
        f.updates = vec![callback(105, question_id, "form:submit")];
    }
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().answers.len(), 1);
    let rendered: Option<String> = sqlx::query_scalar(
        "SELECT rendered_body FROM ainbox.interactions WHERE origin=$1 AND request_id='frm_test'",
    )
    .bind(format!("{o}/"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(rendered.unwrap().starts_with("🟡"));
    f.lock().unwrap().delete_fail = false;
    let restarted_repository = PostgresInbox::connect(&url).await.unwrap();
    let restarted = TelegramSettings::new(
        restarted_repository,
        WindowsSecrets,
        TelegramApi::loopback_fixture(o.clone()).unwrap(),
        Arc::new(LocalAdmin::new(WindowsSecrets, "http://127.0.0.1:5218".into()).unwrap()),
    )
    .native(o.clone(), "".into());
    restarted.tick().await.unwrap();
    assert_eq!(f.lock().unwrap().answers.len(), 1);
    assert!(f.lock().unwrap().deleted.contains(&question_id));
    let removed: bool = sqlx::query_scalar(
        "SELECT message_removed FROM ainbox.interactions WHERE origin=$1 AND request_id='frm_test'",
    )
    .bind(format!("{o}/"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(removed);
    // Legacy messages with no rendering receipt are removed when closed.
    f.lock().unwrap().forms = vec![
        json!({"id":"frm_closed","sessionID":"ses_test","title":"Old request","fields":[{"key":"value","type":"string"}]}),
    ];
    make().tick().await.unwrap();
    let closed_id = f.lock().unwrap().sent.len() as i64;
    sqlx::query("UPDATE ainbox.interactions SET rendered_body=NULL WHERE origin=$1 AND request_id='frm_closed'")
        .bind(format!("{o}/")).execute(&pool).await.unwrap();
    f.lock().unwrap().forms.clear();
    make().tick().await.unwrap();
    {
        let f = f.lock().unwrap();
        assert!(f.deleted.contains(&closed_id));
        assert_eq!(f.answers.len(), 1);
    }
    // Permissions remain visibly different from ordinary questions.
    f.lock().unwrap().permissions = vec![
        json!({"id":"per_test","sessionID":"ses_test","action":"shell","resources":["cargo test"]}),
    ];
    make().tick().await.unwrap();
    let permission_id = f.lock().unwrap().sent.len() as i64;
    assert!(
        f.lock()
            .unwrap()
            .sent
            .last()
            .unwrap()
            .starts_with("🛡️ Ожидает разрешения")
    );
    f.lock().unwrap().updates = vec![callback(106, permission_id, "permission:reject")];
    make().tick().await.unwrap();
    assert_eq!(
        f.lock().unwrap().answers.last().unwrap()["decision"],
        "reject"
    );
    assert!(f.lock().unwrap().deleted.contains(&permission_id));
    assert!(
        r.question(closed_id, s.connection.as_ref().unwrap().bot.id, 42)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        r.question(permission_id, s.connection.as_ref().unwrap().bot.id, 99)
            .await
            .unwrap()
            .is_none()
    );
    // A question in an unselected parallel session is neither read nor delivered.
    let count = f.lock().unwrap().sent.len();
    f.lock().unwrap().forms = vec![
        json!({"id":"frm_parallel","sessionID":"ses_other","title":"Other project question","fields":[{"key":"value","type":"string"}]}),
    ];
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().sent.len(), count);
    assert!(
        !f.lock()
            .unwrap()
            .form_reads
            .iter()
            .any(|id| id == "ses_other")
    );
    // All sessions explicitly enabled: includes requests outside the default location.
    let (g, mut selected) = r.telegram_settings().await.unwrap();
    selected.watch.as_mut().unwrap().all = true;
    r.save_telegram_settings(g, &selected).await.unwrap();
    make().tick().await.unwrap();
    let parallel_id = f.lock().unwrap().sent.len() as i64;
    assert_eq!(parallel_id as usize, count + 1);
    {
        let f = f.lock().unwrap();
        let text = f.sent.last().unwrap();
        assert!(text.starts_with("🟡"));
        assert!(text.contains("ses_other"));
        assert!(text.contains("D:/other-project"));
    }
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().sent.len() as i64, parallel_id);
    // A failed session read cannot turn a known pending question into 'closed'.
    f.lock().unwrap().failed_session = Some("ses_other".into());
    f.lock().unwrap().forms.push(json!({"id":"frm_healthy","sessionID":"ses_test","title":"Healthy session question","fields":[{"key":"value","type":"string"}]}));
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().sent.len() as i64, parallel_id + 1);
    assert!(
        f.lock()
            .unwrap()
            .sent
            .last()
            .unwrap()
            .contains("Healthy session question")
    );
    assert!(
        r.question(parallel_id, s.connection.as_ref().unwrap().bot.id, 42)
            .await
            .unwrap()
            .is_some()
    );
    f.lock().unwrap().failed_session = None;
    f.lock().unwrap().forms.clear();
    make().tick().await.unwrap();
    assert!(
        r.question(parallel_id, s.connection.as_ref().unwrap().bot.id, 42)
            .await
            .unwrap()
            .is_none()
    );
    f.lock().unwrap().forms = vec![
        json!({"id":"frm_multi","sessionID":"ses_test","title":"Два вопроса","fields":[{"key":"choice","type":"string","required":true,"options":[{"value":"a","label":"Первый"}]},{"key":"comment","type":"string","required":true}]}),
    ];
    make().tick().await.unwrap();
    let multi = f.lock().unwrap().sent.len() as i64;
    f.lock().unwrap().updates = vec![reply(7, multi, "Я выбираю первый")];
    make().tick().await.unwrap(); // no JSON parser error can stall delivery
    assert_eq!(f.lock().unwrap().answers.len(), 2);
    f.lock().unwrap().updates = vec![callback(108, multi, "form:select:0:0")];
    make().tick().await.unwrap();
    f.lock().unwrap().updates = vec![reply(9, multi, "Обычный человеческий ответ")];
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().answers.len(), 2); // no implicit native submit
    f.lock().unwrap().updates = vec![
        callback(110, multi, "form:submit"),
        callback(110, multi, "form:submit"),
    ];
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().answers.len(), 3);
    assert_eq!(
        f.lock().unwrap().answers.last().unwrap(),
        &json!({"answer":{"choice":"a","comment":"Обычный человеческий ответ"}})
    );
    assert_eq!(f.lock().unwrap().replies.len(), 2); // form answers are not prompts
    f.lock().unwrap().forms = vec![
        json!({"id":"frm_uncertain","sessionID":"ses_test","title":"Да или нет","fields":[{"key":"confirm","type":"boolean","required":true}]}),
    ];
    make().tick().await.unwrap();
    let uncertain = f.lock().unwrap().sent.len() as i64;
    f.lock().unwrap().answer_unknown = true;
    f.lock().unwrap().updates = vec![
        callback(111, uncertain, "form:boolean:0:true"),
        callback(112, uncertain, "form:submit"),
    ];
    make().tick().await.unwrap();
    assert_eq!(f.lock().unwrap().answers.len(), 4);
    f.lock().unwrap().answer_unknown = false;
    f.lock().unwrap().updates = vec![callback(113, uncertain, "form:submit")];
    make().tick().await.unwrap();
    assert_eq!(
        f.lock().unwrap().answers.len(),
        4,
        "uncertain dispatch must not be blindly re-posted"
    );
    // Slow history reconciliation must not prevent admission/acknowledgement of
    // an unrelated Telegram read action. Never use the real bot for this probe.
    {
        let mut f = f.lock().unwrap();
        f.managed = false;
        f.include_fast = true;
        f.turn = 7;
        f.forms = vec![
            json!({"id":"frm_latency","sessionID":"ses_fast","title":"Fast choice","fields":[{"key":"choice","type":"boolean","required":true}]}),
        ];
        f.permissions = vec![
            json!({"id":"per_latency","sessionID":"ses_fast","action":"fixture-only","resources":["fixture"]}),
        ];
    }
    make().tick().await.unwrap(); // New unowned session baseline; do not unmark a managed session.
    f.lock().unwrap().turn = 8;
    make().tick().await.unwrap();
    let latency_message:i64=sqlx::query_scalar("SELECT d.message_id FROM ainbox.telegram_delivery d JOIN ainbox.notifications n ON n.id=d.notification_id WHERE n.opencode_origin=$1 AND n.session_id='ses_fast' AND n.superseded_at_millis IS NULL AND d.state='sent' ORDER BY d.id DESC LIMIT 1").bind(format!("{o}/")).fetch_one(&pool).await.unwrap();
    let latency_form: i64 = sqlx::query_scalar(
        "SELECT message_id FROM ainbox.interactions WHERE origin=$1 AND request_id='frm_latency'",
    )
    .bind(format!("{o}/"))
    .fetch_one(&pool)
    .await
    .unwrap();
    let latency_permission: i64 = sqlx::query_scalar(
        "SELECT message_id FROM ainbox.interactions WHERE origin=$1 AND request_id='per_latency'",
    )
    .bind(format!("{o}/"))
    .fetch_one(&pool)
    .await
    .unwrap();
    let reply_count = f.lock().unwrap().replies.len();
    let answer_count = f.lock().unwrap().answers.len();
    let foreign_origin = format!("{}/", o.replace("127.0.0.1", "localhost"));
    r.sync_questions(&foreign_origin,&["ses_fast".into()],&[json!({"id":"frm_latency","sessionID":"ses_fast","kind":"form","title":"Foreign source","fields":[{"key":"choice","type":"boolean","required":true}]})]).await.unwrap();
    let foreign_interaction: i64 = sqlx::query_scalar(
        "SELECT id FROM ainbox.interactions WHERE origin=$1 AND request_id='frm_latency'",
    )
    .bind(&foreign_origin)
    .fetch_one(&pool)
    .await
    .unwrap();
    r.mark_question(
        foreign_interaction,
        999991,
        s.connection.as_ref().unwrap().bot.id,
        42,
        "Fixture from another source",
        "{}",
    )
    .await
    .unwrap();
    // Measure saved text Reply feedback separately from native admission. The
    // background history remains held throughout this probe.
    let text_request: Value = api
        .post(format!("{o}/v1/text-requests"))
        .bearer_auth(&ui_key)
        .json(&json!({"externalId":"latency-text-reply","title":"Text feedback fixture","message":"Reply must be acknowledged without waiting for history","sessionId":"ses_fast"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let text_request_id = text_request["id"].as_i64().unwrap();
    make().text_publisher(ui_name.clone()).tick().await.unwrap();
    let text_message: i64 = sqlx::query_scalar(
        "SELECT message_id FROM ainbox.text_telegram_delivery WHERE request_id=$1 AND part=0",
    )
    .bind(text_request_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    let started = {
        let mut f = f.lock().unwrap();
        f.pause_history = Some(release.clone());
        f.history_started.clone()
    };
    let worker = tokio::spawn(Arc::new(make().text_publisher(ui_name.clone())).run());
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .expect("History scan did not start");
    let began = std::time::Instant::now();
    let reads_before = f.lock().unwrap().form_reads.len();
    f.lock().unwrap().updates = vec![
        callback(198, 999991, "form:boolean:0:true"),
        callback(199, 999991, "form:submit"),
        callback(200, latency_message, "ainbox:read"),
        callback(201, latency_form, "form:boolean:0:true"),
        callback(202, latency_form, "form:submit"),
        callback(203, latency_permission, "permission:reject"),
        reply(104, latency_message, "Continue without full scan"),
        reply(105, text_message, "Text feedback without full scan"),
    ];
    let responsive = tokio::time::timeout(std::time::Duration::from_millis(1500), async {
        loop {
            let done = {
                let f = f.lock().unwrap();
                f.callback_answers
                    .iter()
                    .any(|a| a["callback_query_id"] == "callback-203")
                    && f.replies.len() == reply_count + 1
            };
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    let elapsed = began.elapsed().as_millis();
    let text_stored = tokio::time::timeout(std::time::Duration::from_millis(1500), async {
        loop {
            let status: String = sqlx::query_scalar(
                "SELECT status FROM ainbox.text_requests WHERE notification_id=$1",
            )
            .bind(text_request_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            if status == "answered" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    let text_feedback = tokio::time::timeout(std::time::Duration::from_millis(1500), async {
        loop {
            let rendered = f.lock().unwrap().deleted.contains(&text_message);
            if rendered {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    let targeted_reads = {
        let f = f.lock().unwrap();
        f.form_reads[reads_before..]
            .iter()
            .all(|session| session == "ses_fast")
    };
    let foreign_draft: String =
        sqlx::query_scalar("SELECT telegram_draft FROM ainbox.interactions WHERE id=$1")
            .bind(foreign_interaction)
            .fetch_one(&pool)
            .await
            .unwrap();
    let foreign_unchanged = foreign_draft == "{}";
    let single_owner = r.lock().await.unwrap().is_none();
    // A request already waiting in getUpdates belongs to the old configuration.
    // Disable it and advance the cursor: neither polling nor the old scanner may
    // apply its callback or overwrite the new configuration/offset on return.
    let resume_poll = Arc::new(tokio::sync::Notify::new());
    let poll_started = {
        let mut f = f.lock().unwrap();
        f.pause_poll = Some(resume_poll.clone());
        f.poll_started.clone()
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), poll_started.notified())
        .await
        .expect("Fixture long poll did not start");
    let (g, mut changed) = r.telegram_settings().await.unwrap();
    changed.enabled = false;
    changed.offset = 777;
    r.save_telegram_settings(g, &changed).await.unwrap();
    {
        let mut f = f.lock().unwrap();
        f.updates = vec![callback(250, latency_message, "ainbox:read")];
        f.pause_poll = None;
    }
    resume_poll.notify_waiters();
    f.lock().unwrap().pause_history = None;
    release.notify_waiters();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, after_change) = r.telegram_settings().await.unwrap();
    let config_preserved = !after_change.enabled
        && after_change.offset == 777
        && !f
            .lock()
            .unwrap()
            .callback_answers
            .iter()
            .any(|a| a["callback_query_id"] == "callback-250");
    worker.abort();
    let _ = worker.await;
    std::fs::create_dir_all("artifacts/telegram-latency").unwrap();
    std::fs::write("artifacts/telegram-latency/result.json",json!({"historyHeld":true,"callbackBeforeHistoryRelease":responsive,"allActionsMillis":elapsed,"textReplyStoredBeforeHistoryRelease":text_stored,"textReplyFeedbackBeforeHistoryRelease":text_feedback,"singlePollingOwner":single_owner,"changedConfigPreserved":config_preserved,"targetedNativeReads":targeted_reads,"foreignSourceUnchanged":foreign_unchanged,"realMessages":0,"modelCalls":0}).to_string()).unwrap();
    s.enabled = false;
    let (g, _) = r.telegram_settings().await.unwrap();
    r.save_telegram_settings(g, &s).await.unwrap();
    let (g, _) = r.telegram_settings().await.unwrap();
    r.save_telegram_settings(g, &TelegramState::default())
        .await
        .unwrap();
    WindowsSecrets.delete(&key).unwrap();
    r.revoke_consumer(ui_id).await.unwrap();
    r.revoke_consumer(read_id).await.unwrap();
    r.revoke_consumer(foreign_id).await.unwrap();
    r.revoke_consumer(ungranted_id).await.unwrap();
    t.abort();
    sqlx::query("DELETE FROM ainbox.interactions WHERE origin=$1")
        .bind(&foreign_origin)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.interactions WHERE origin=$1")
        .bind(format!("{o}/"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.text_telegram_delivery WHERE request_id=$1 AND token_ref=$2")
        .bind(text_request_id)
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
    let p = sqlx::PgPool::connect(&url).await.unwrap();
    sqlx::query("DELETE FROM ainbox.telegram_delivery WHERE token_ref=$1")
        .bind(key)
        .execute(&p)
        .await
        .unwrap();
    assert!(
        responsive,
        "Telegram callback waited for unrelated history reconciliation ({elapsed}ms deadline)"
    );
    assert!(
        text_stored,
        "Text Reply storage waited for unrelated history"
    );
    assert!(
        single_owner,
        "A second worker must not acquire delivery ownership"
    );
    assert!(
        targeted_reads,
        "Foreground native validation scanned an unrelated session"
    );
    assert!(
        foreign_unchanged,
        "A lookalike request from another native origin was changed"
    );
    assert!(
        config_preserved,
        "Old polling/scanning snapshot changed a replacement configuration or cursor"
    );
    assert_eq!(f.lock().unwrap().answers.len(), answer_count + 2);
}
