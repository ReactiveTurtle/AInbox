//! Real loopback HTTP + disposable SQLite. No native actions, external channels or credentials.
use std::path::PathBuf;

use ainbox::{
    consumers::InboxGrant,
    service::{InboxService, generate_token, http},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

const EVENTS: &str = "/v1/producers/current/events";
const FEED: &str = "/v1/consumers/inbox";
struct Fixture {
    path: PathBuf,
    db: SqliteInbox,
    base: String,
    server: tokio::task::JoinHandle<()>,
    client: Client,
}
struct Source {
    id: i64,
    inbox: String,
    token: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn serve(db: SqliteInbox) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, http::core_router(InboxService::new(db)))
            .await
            .unwrap();
    });
    (base, task)
}
impl Fixture {
    async fn new() -> Self {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/question-tests")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("questions.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, server) = serve(db.clone()).await;
        Self {
            path,
            db,
            base,
            server,
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap(),
        }
    }
    async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Response {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    async fn event(&self, path: &str, token: &str, body: &Value, status: u16) -> Value {
        let response = self.call(Method::POST, path, token, Some(body)).await;
        assert_eq!(response.status(), status);
        response.json().await.unwrap()
    }
    async fn source(&self) -> Source {
        let response: Value = self
            .call(
                Method::POST,
                "/v1/producers",
                "",
                Some(&json!({"name":"Fixture","apiBaseUrl":"http://127.0.0.1:1/provider/"})),
            )
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let id = response["id"].as_i64().unwrap();
        let probe = native::open(&self.path, true).await;
        let inbox = native::scalar(
            &probe,
            "SELECT inbox FROM consumers WHERE id=?1",
            vec![id.into()],
        )
        .await
        .unwrap();
        probe.close().await.unwrap();
        Source {
            id,
            inbox,
            token: response["token"].as_str().unwrap().to_owned(),
        }
    }
    async fn reader(&self, source: &Source, mark: bool) -> ainbox::consumers::CreatedInboxClient {
        self.db
            .admin_create_inbox_client(
                "Viewer",
                &[InboxGrant {
                    inbox: source.inbox.clone(),
                    can_mark_read: mark,
                    ..InboxGrant::default()
                }],
            )
            .await
            .unwrap()
    }
    async fn feed(&self, token: &str, history: bool) -> Value {
        self.call(
            Method::GET,
            &format!("{FEED}?includeInactive={history}"),
            token,
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
    }
    async fn scalar(&self, sql: &str) -> i64 {
        let probe = native::open(&self.path, true).await;
        let count = native::scalar(&probe, sql, vec![]).await.unwrap();
        probe.close().await.unwrap();
        count
    }
    async fn sql(&self, sql: &str) {
        let probe = native::open(&self.path, false).await;
        native::batch(&probe, sql).await.unwrap();
        probe.close().await.unwrap();
    }
    async fn stop(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.db.close().await;
    }
    async fn restart(&mut self) {
        self.stop().await;
        self.db = SqliteInbox::open(&self.path).await.unwrap();
        (self.base, self.server) = serve(self.db.clone()).await;
    }
}
fn question(id: &str) -> Value {
    json!({"externalId":id,"state":"active","title":" Question ","message":"  Exact explanatory text\n😀  ",
    "sourceRef":{"projectId":"project","sessionId":"ses_original","requestId":" request ","executionId":"run_original","messageId":"msg_original"},
    "question":{"fields":[
        {"key":" free ","type":"text","title":" Свободный ответ ","description":"  Вопрос\n😀  ","required":false},
        {"key":"one","type":"singleChoice","title":"Один вариант","required":true,"allowCustom":false,"options":[{"value":" a ","label":" Первый ","description":"  Описание\n  "},{"value":"b","label":"Второй"}]},
        {"key":"many","type":"multipleChoice","title":"Несколько","required":true,"allowCustom":true,"options":[{"value":"x","label":"X"},{"value":"y","label":"Y"}]}
    ]}})
}
fn obsolete(id: &str) -> Value {
    json!({"externalId":id,"state":"obsolete","reason":"answeredElsewhere"})
}

#[tokio::test]
async fn explicit_completion_and_session_title_survive_restart_and_remain_immutable() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let reader = f.reader(&source, true).await;
    let event = json!({"externalId":"presentation","state":"active","title":"Done","message":" Exact 😀 ",
        "completion":{},"sessionTitle":"  Название сессии 💬  ",
        "sourceRef":{"sessionId":"ses_original","messageId":"msg_original"}});
    f.event(EVENTS, &source.token, &event, 201).await;
    let before = f.feed(&reader.token, false).await;
    assert_eq!(before["items"][0]["completion"], json!({}));
    assert_eq!(before["items"][0]["sessionTitle"], event["sessionTitle"]);
    assert_eq!(before["items"][0]["sourceRef"], event["sourceRef"]);
    f.restart().await;
    assert_eq!(f.feed(&reader.token, false).await, before);
    f.event(
        "/v1/integrations/current/events",
        &source.token,
        &event,
        200,
    )
    .await;
    for field in ["completion", "sessionTitle"] {
        let mut changed = event.clone();
        changed.as_object_mut().unwrap().remove(field);
        f.event(EVENTS, &source.token, &changed, 409).await;
    }
    let mut renamed = event.clone();
    renamed["sessionTitle"] = "Renamed".into();
    f.event(EVENTS, &source.token, &renamed, 409).await;
    f.event(EVENTS, &source.token, &obsolete("presentation"), 200)
        .await;
    let inactive = f.feed(&reader.token, true).await;
    assert_eq!(inactive["items"][0]["state"], "inactive");
    assert_eq!(inactive["items"][0]["sessionTitle"], event["sessionTitle"]);
    assert!(inactive["items"][0]["readAtMillis"].is_null());
    f.stop().await;
}

#[tokio::test]
async fn completion_marker_never_upgrades_old_or_late_obsolete_entries() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let reader = f.reader(&source, false).await;
    let legacy = json!({"externalId":"legacy-presentation","state":"active","title":"Выполнение завершено","message":"Text",
        "sourceRef":{"sessionId":"ses_original","messageId":"msg_original"}});
    f.event(EVENTS, &source.token, &legacy, 201).await;
    let mut upgraded = legacy.clone();
    upgraded["completion"] = json!({});
    f.event(EVENTS, &source.token, &upgraded, 409).await;
    let page = f.feed(&reader.token, false).await;
    assert!(page["items"][0].get("completion").is_none());
    assert!(page["items"][0].get("sessionTitle").is_none());
    f.event(EVENTS, &source.token, &obsolete("late-presentation"), 201)
        .await;
    upgraded["externalId"] = "late-presentation".into();
    upgraded["sessionTitle"] = "Late title".into();
    let receipt = f.event(EVENTS, &source.token, &upgraded, 200).await;
    assert_eq!(receipt["state"], "obsolete");
    assert_eq!(
        f.scalar("SELECT count(*) FROM notification_outbox").await,
        1
    );
    let history = f.feed(&reader.token, true).await;
    assert_eq!(history["items"][1]["completion"], json!({}));
    assert_eq!(history["items"][1]["state"], "inactive");
    f.stop().await;
}

#[tokio::test]
async fn completion_rejects_mixed_question_missing_address_and_forged_marker() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let valid = json!({"externalId":"invalid-presentation","state":"active","title":"Done","message":"Text",
        "completion":{},"sourceRef":{"sessionId":"ses_original","messageId":"msg_original"}});
    for reference in [
        json!({"sessionId":"s"}),
        json!({"messageId":"m"}),
        json!({"sessionId":"s","messageId":"m","requestId":"r"}),
    ] {
        let mut value = valid.clone();
        value["sourceRef"] = reference;
        assert_eq!(
            f.call(Method::POST, EVENTS, &source.token, Some(&value))
                .await
                .status(),
            400
        );
    }
    for marker in [
        Value::Null,
        json!([]),
        json!([{}]),
        json!(true),
        json!({"status":"success"}),
    ] {
        let mut value = valid.clone();
        value["completion"] = marker;
        assert_eq!(
            f.call(Method::POST, EVENTS, &source.token, Some(&value))
                .await
                .status(),
            422
        );
    }
    for title in [
        "".to_owned(),
        " ".into(),
        "Forged\nstatus".into(),
        "я".repeat(241),
    ] {
        let mut value = valid.clone();
        value["sessionTitle"] = title.into();
        assert_eq!(
            f.call(Method::POST, EVENTS, &source.token, Some(&value))
                .await
                .status(),
            400
        );
    }
    let mut mixed = question("mixed-presentation");
    mixed["completion"] = json!({});
    assert_eq!(
        f.call(Method::POST, EVENTS, &source.token, Some(&mixed))
            .await
            .status(),
        400
    );
    assert_eq!(f.scalar("SELECT count(*) FROM notifications").await, 0);
    f.stop().await;
}

#[tokio::test]
async fn typed_question_roundtrip_shared_read_and_reopen_do_not_close_or_cancel_delivery() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let a = f.reader(&source, true).await;
    let b = f.reader(&source, false).await;
    let event = question("roundtrip");
    assert_eq!(
        f.event(EVENTS, &source.token, &event, 201).await,
        json!({"externalId":"roundtrip","state":"active","changed":true})
    );
    let page = f.feed(&a.token, false).await;
    let entry = &page["items"][0];
    assert_eq!(entry["question"], event["question"]);
    assert_eq!(entry["sourceRef"], event["sourceRef"]);
    assert_eq!(entry["message"], event["message"]);
    assert_eq!(entry["title"], "Question");
    assert!(entry["readAtMillis"].is_null());
    assert!(entry.get("canReply").is_none());
    let id = entry["id"].as_i64().unwrap();
    assert_eq!(
        f.call(Method::PUT, &format!("{FEED}/{id}/read"), &b.token, None)
            .await
            .status(),
        403
    );
    let read: Value = f
        .call(Method::PUT, &format!("{FEED}/{id}/read"), &a.token, None)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(read["question"], event["question"]);
    assert!(read["readAtMillis"].is_number());
    assert_eq!(read["state"], "active");
    let shared = f.feed(&b.token, false).await;
    assert_eq!(shared["items"][0]["readAtMillis"], read["readAtMillis"]);
    assert_eq!(
        f.scalar("SELECT count(*) FROM telegram_cleanup_requests")
            .await,
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM notification_outbox WHERE cancelled_at_millis IS NULL")
            .await,
        1
    );
    f.restart().await;
    assert_eq!(f.feed(&a.token, false).await["items"][0], read);
    assert_eq!(
        f.event(EVENTS, &source.token, &event, 200).await["changed"],
        false
    );
    let repeated: Value = f
        .call(
            Method::PUT,
            &format!("/v1/consumer/inbox/{id}/read"),
            &a.token,
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repeated, read);
    f.stop().await;
}

#[tokio::test]
async fn immutable_question_collisions_and_completion_alias_compatibility() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let other = f.source().await;
    let reader = f.reader(&source, false).await;
    let event = question("same-id");
    f.event(EVENTS, &source.token, &event, 201).await;
    f.event(
        "/v1/integrations/current/events",
        &source.token,
        &event,
        200,
    )
    .await;
    let mut changes = vec![];
    let mut value = event.clone();
    value.as_object_mut().unwrap().remove("question");
    changes.push(value);
    let mut value = event.clone();
    value["question"]["fields"][0]["required"] = true.into();
    changes.push(value);
    let mut value = event.clone();
    value["question"]["fields"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    changes.push(value);
    let mut value = event.clone();
    value["question"]["fields"][1]["options"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    changes.push(value);
    let mut value = event.clone();
    value["sourceRef"]["requestId"] = "different".into();
    changes.push(value);
    for changed in changes {
        f.event(EVENTS, &source.token, &changed, 409).await;
    }
    f.event(EVENTS, &other.token, &event, 201).await;
    let items = f.feed(&reader.token, false).await;
    assert_eq!(items["items"].as_array().unwrap().len(), 1);
    assert_eq!(items["items"][0]["source"]["id"], source.id);
    let completion = json!({"externalId":"completion","state":"active","title":"Done","message":"Text","sourceRef":{"sessionId":"ses_original","messageId":"msg_original"}});
    f.event(EVENTS, &source.token, &completion, 201).await;
    let mut converted = question("completion");
    converted["title"] = completion["title"].clone();
    converted["message"] = completion["message"].clone();
    converted["sourceRef"] = completion["sourceRef"].clone();
    converted["sourceRef"]["requestId"] = "r".into();
    f.event(EVENTS, &source.token, &converted, 409).await;
    let items = f.feed(&reader.token, false).await;
    assert!(items["items"][1].get("question").is_none());
    assert_eq!(items["items"][1].as_object().unwrap().len(), 10);
    let alias: Value = f
        .call(Method::GET, "/v1/consumer/inbox", &reader.token, None)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alias, items);
    let legacy = json!({"externalId":"same-id","title":"Q","message":"Q","sessionId":null});
    for path in ["/v1/notifications", "/v1/text-requests"] {
        f.event(path, &source.token, &legacy, 409).await;
    }
    let mut choice = legacy;
    choice["options"] = json!([{"id":"yes","label":"Yes"}]);
    f.event("/v1/requests", &source.token, &choice, 409).await;
    f.stop().await;
}

#[tokio::test]
async fn tombstones_and_known_obsolescence_keep_structure_without_resurrection() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let reader = f.reader(&source, true).await;
    f.event(EVENTS, &source.token, &obsolete("late"), 201).await;
    f.restart().await;
    assert_eq!(
        f.event(EVENTS, &source.token, &question("late"), 200).await["state"],
        "obsolete"
    );
    assert_eq!(
        f.event(EVENTS, &source.token, &question("late"), 200).await["changed"],
        false
    );
    assert_eq!(f.feed(&reader.token, false).await["items"], json!([]));
    assert_eq!(
        f.feed(&reader.token, true).await["items"][0]["question"],
        question("late")["question"]
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM notification_outbox").await,
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM telegram_cleanup_requests")
            .await,
        0
    );
    f.event(EVENTS, &source.token, &question("known"), 201)
        .await;
    f.event(EVENTS, &source.token, &obsolete("known"), 200)
        .await;
    let repeated = json!({"externalId":"known","state":"obsolete","reason":"withdrawn"});
    assert_eq!(
        f.event(EVENTS, &source.token, &repeated, 200).await["changed"],
        false
    );
    assert_eq!(
        f.event(EVENTS, &source.token, &question("known"), 200)
            .await["state"],
        "obsolete"
    );
    assert_eq!(
        f.scalar(
            "SELECT count(*) FROM integration_items WHERE obsolete_reason='answeredElsewhere'"
        )
        .await,
        2
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM notification_outbox WHERE cancelled_at_millis IS NOT NULL")
            .await,
        1
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM telegram_cleanup_requests WHERE reason='obsolete'")
            .await,
        1
    );
    f.restart().await;
    let history = f.feed(&reader.token, true).await;
    assert_eq!(history["items"].as_array().unwrap().len(), 2);
    for entry in history["items"].as_array().unwrap() {
        assert_eq!(entry["state"], "inactive");
        assert_eq!(entry["question"], question("known")["question"]);
        assert!(entry["readAtMillis"].is_null());
    }
    f.stop().await;
}

#[tokio::test]
async fn question_admission_late_fill_and_cleanup_failures_roll_back_atomically() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    f.sql("CREATE TRIGGER reject_question BEFORE INSERT ON integration_items WHEN NEW.question IS NOT NULL BEGIN SELECT RAISE(ABORT,'fixture'); END;").await;
    f.event(EVENTS, &source.token, &question("atomic"), 503)
        .await;
    for table in ["notifications", "notification_outbox", "integration_items"] {
        assert_eq!(f.scalar(&format!("SELECT count(*) FROM {table}")).await, 0);
    }
    f.sql("DROP TRIGGER reject_question;").await;
    f.event(EVENTS, &source.token, &question("atomic"), 201)
        .await;
    f.sql("CREATE TRIGGER reject_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture'); END;").await;
    f.event(EVENTS, &source.token, &obsolete("atomic"), 503)
        .await;
    assert_eq!(f.scalar("SELECT count(*) FROM integration_items WHERE obsolete_at_millis IS NULL AND question IS NOT NULL").await, 1);
    assert_eq!(
        f.scalar("SELECT count(*) FROM notifications WHERE superseded_at_millis IS NULL")
            .await,
        1
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM notification_outbox WHERE cancelled_at_millis IS NULL")
            .await,
        1
    );
    f.sql("DROP TRIGGER reject_cleanup;").await;
    f.event(EVENTS, &source.token, &obsolete("atomic"), 200)
        .await;
    f.event(EVENTS, &source.token, &obsolete("late"), 201).await;
    f.sql("CREATE TRIGGER reject_fill BEFORE UPDATE OF question ON integration_items BEGIN SELECT RAISE(ABORT,'fixture'); END;").await;
    f.event(EVENTS, &source.token, &question("late"), 503).await;
    assert_eq!(f.scalar("SELECT count(*) FROM notifications").await, 1);
    assert_eq!(f.scalar("SELECT count(*) FROM integration_items WHERE external_id='late' AND notification_id IS NULL AND question IS NULL").await, 1);
    f.sql("DROP TRIGGER reject_fill;").await;
    f.event(EVENTS, &source.token, &question("late"), 200).await;
    assert_eq!(
        f.scalar("SELECT count(*) FROM notification_outbox").await,
        1
    );
    f.stop().await;
}

#[tokio::test]
async fn invalid_schema_and_values_are_rejected_without_partial_questions() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let event = question("invalid");
    let mut invalid = vec![];
    let mut value = event.clone();
    value.as_object_mut().unwrap().remove("sourceRef");
    invalid.push(value);
    let mut value = event.clone();
    value["sourceRef"]
        .as_object_mut()
        .unwrap()
        .remove("requestId");
    invalid.push(value);
    let mut value = event.clone();
    value["sourceRef"]["requestId"] = " ".into();
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"] = json!([]);
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][1]["options"] = json!([]);
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][1]["options"][1]["value"] = " a ".into();
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][1]["key"] = " free ".into();
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][0]["description"] = "\0".into();
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][0]["description"] = "я".repeat(512 * 1024).into();
    invalid.push(value);
    for value in invalid {
        f.event(EVENTS, &source.token, &value, 400).await;
    }
    let mut invalid = vec![];
    let mut value = event.clone();
    value["question"] = Value::Null;
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["callback"] = "http://other/".into();
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][0]["options"] = json!([]);
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][0]["when"] = json!([]);
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][1]
        .as_object_mut()
        .unwrap()
        .remove("allowCustom");
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][0]
        .as_object_mut()
        .unwrap()
        .remove("required");
    invalid.push(value);
    let mut value = event.clone();
    value["question"]["fields"][1]["options"][0]["url"] = "http://other/".into();
    invalid.push(value);
    let mut value = obsolete("bad");
    value["question"] = event["question"].clone();
    invalid.push(value);
    for value in invalid {
        assert_eq!(
            f.call(Method::POST, EVENTS, &source.token, Some(&value))
                .await
                .status(),
            422
        );
    }
    let mut huge = event;
    huge["question"]["fields"][0]["description"] = "x".repeat(2 * 1024 * 1024).into();
    assert_eq!(
        f.call(Method::POST, EVENTS, &source.token, Some(&huge))
            .await
            .status(),
        413
    );
    assert_eq!(f.scalar("SELECT count(*) FROM notifications").await, 0);
    f.stop().await;
}

#[tokio::test]
async fn roles_grants_revocation_and_browser_guards_remain_separate_from_questions() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let other = f.source().await;
    let consumer: Value = f
        .call(
            Method::POST,
            "/v1/consumers",
            "",
            Some(&json!({"name":"Self-registered"})),
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let key = consumer["token"].as_str().unwrap();
    assert_eq!(f.call(Method::GET, FEED, key, None).await.status(), 403);
    f.event(EVENTS, key, &question("foreign-role"), 401).await;
    f.event(EVENTS, "", &question("unauthorized"), 401).await;
    assert_eq!(
        f.call(Method::GET, FEED, &source.token, None)
            .await
            .status(),
        401
    );
    for (header, value) in [
        ("Origin", "http://other.invalid"),
        ("Sec-Fetch-Site", "same-origin"),
    ] {
        assert_eq!(
            f.client
                .post(format!("{}{EVENTS}", f.base))
                .bearer_auth(&source.token)
                .header(header, value)
                .json(&question("browser"))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    f.event(EVENTS, &source.token, &question("only-one"), 201)
        .await;
    f.db.admin_replace_inbox_grants(
        consumer["id"].as_i64().unwrap(),
        &[InboxGrant {
            inbox: other.inbox,
            can_mark_read: true,
            ..InboxGrant::default()
        }],
    )
    .await
    .unwrap();
    assert_eq!(f.feed(key, false).await["items"], json!([]));
    f.db.admin_replace_inbox_grants(
        consumer["id"].as_i64().unwrap(),
        &[InboxGrant {
            inbox: source.inbox,
            can_mark_read: true,
            ..InboxGrant::default()
        }],
    )
    .await
    .unwrap();
    let page = f.feed(key, false).await;
    let id = page["items"][0]["id"].as_i64().unwrap();
    assert_eq!(
        page["items"][0]["question"],
        question("only-one")["question"]
    );
    for (path, body) in [
        (
            format!("/v1/requests/{id}/reply"),
            json!({"optionId":"yes"}),
        ),
        (
            format!("/v1/text-requests/{id}/reply"),
            json!({"text":"Answer"}),
        ),
    ] {
        assert_eq!(
            f.call(Method::POST, &path, key, Some(&body)).await.status(),
            401
        );
    }
    f.db.admin_replace_inbox_grants(consumer["id"].as_i64().unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(f.call(Method::GET, FEED, key, None).await.status(), 403);
    assert_eq!(
        f.call(Method::PUT, &format!("{FEED}/{id}/read"), key, None)
            .await
            .status(),
        404
    );
    assert_eq!(
        f.call(Method::DELETE, "/v1/consumers/current", key, None)
            .await
            .status(),
        204
    );
    assert_eq!(f.call(Method::GET, FEED, key, None).await.status(), 401);
    assert_eq!(
        f.call(Method::DELETE, "/v1/producers/current", &source.token, None)
            .await
            .status(),
        204
    );
    f.event(EVENTS, &source.token, &obsolete("only-one"), 401)
        .await;
    f.stop().await;
}

#[tokio::test]
async fn concurrent_duplicates_and_active_obsolete_race_preserve_one_question() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let event = question("duplicates");
    let responses = futures_util::future::join_all(
        (0..6).map(|_| f.call(Method::POST, EVENTS, &source.token, Some(&event))),
    )
    .await;
    assert_eq!(responses.iter().filter(|r| r.status() == 201).count(), 1);
    assert!(
        responses
            .iter()
            .all(|r| r.status() == 201 || r.status() == 200)
    );
    let events = [
        question("race"),
        obsolete("race"),
        question("race"),
        obsolete("race"),
    ];
    let responses = futures_util::future::join_all(
        events
            .iter()
            .map(|event| f.call(Method::POST, EVENTS, &source.token, Some(event))),
    )
    .await;
    assert!(
        responses
            .iter()
            .all(|r| r.status() == 201 || r.status() == 200)
    );
    assert_eq!(
        f.event(EVENTS, &source.token, &question("race"), 200).await["state"],
        "obsolete"
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM integration_items WHERE question IS NOT NULL")
            .await,
        2
    );
    assert_eq!(f.scalar("SELECT count(*) FROM notifications WHERE external_id='race' AND superseded_at_millis IS NULL").await, 0);
    assert_eq!(f.scalar("SELECT count(*) FROM notification_outbox o JOIN notifications n ON n.id=o.notification_id WHERE n.external_id='race' AND o.cancelled_at_millis IS NULL").await, 0);
    f.stop().await;
}

#[tokio::test]
async fn source_neutral_request_requires_no_invented_session_and_json_key_order_is_irrelevant() {
    let mut f = Fixture::new().await;
    let source = f.source().await;
    let reader = f.reader(&source, false).await;
    let mut event = question("source-neutral");
    event["sourceRef"] = json!({"requestId":"workflow-request"});
    f.event(EVENTS, &source.token, &event, 201).await;
    let raw = format!(
        "{{\"question\":{},\"sourceRef\":{},\"message\":{},\"title\":{},\"state\":\"active\",\"externalId\":\"source-neutral\"}}",
        event["question"], event["sourceRef"], event["message"], event["title"]
    );
    let repeated: Value = f
        .client
        .post(format!("{}{EVENTS}", f.base))
        .bearer_auth(&source.token)
        .header("Content-Type", "application/json")
        .body(raw)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repeated["changed"], false);
    let entry = &f.feed(&reader.token, false).await["items"][0];
    assert_eq!(entry["sourceRef"], event["sourceRef"]);
    assert_eq!(entry["question"], event["question"]);
    assert!(entry["sourceRef"].get("sessionId").is_none());
    f.stop().await;
}

#[tokio::test]
async fn openapi_exposes_optional_typed_question_without_actions_or_changed_routes() {
    let mut f = Fixture::new().await;
    let spec: Value = f
        .call(Method::GET, "/api-docs/openapi.json", "", None)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let schemas = &spec["components"]["schemas"];
    assert!(!schemas["Question"].is_null());
    assert!(!schemas["QuestionField"].is_null());
    let fields = serde_json::to_string(&schemas["QuestionField"]).unwrap();
    for name in ["text", "singleChoice", "multipleChoice", "allowCustom"] {
        assert!(fields.contains(name), "{name}");
    }
    assert!(!fields.contains("allow_custom"));
    assert!(
        schemas["ConsumerInboxEntry"]["properties"]
            .get("question")
            .is_some()
    );
    assert!(
        !schemas["ConsumerInboxEntry"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("question"))
    );
    assert!(
        serde_json::to_string(&schemas["IntegrationEvent"])
            .unwrap()
            .contains("question")
    );
    assert_eq!(
        spec["paths"][EVENTS]["post"]["security"],
        json!([{"producerBearer":[]}])
    );
    assert_eq!(
        spec["paths"][FEED]["get"]["security"],
        json!([{"inboxConsumerBearer":[]}])
    );
    assert!(
        spec["paths"]
            .get("/v1/consumers/inbox/{id}/reply")
            .is_none()
    );
    assert!(
        spec["paths"]
            .get("/v1/producers/current/questions")
            .is_none()
    );
    f.stop().await;
}
