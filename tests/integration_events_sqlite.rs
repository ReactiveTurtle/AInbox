//! Disposable real HTTP + SQLite checks; no native OpenCode, model, Telegram or PostgreSQL.
use std::path::PathBuf;

use ainbox::{
    service::{InboxService, generate_token, http, token_hash},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, Connection, SqliteConnection, sqlite::SqliteConnectOptions};

const EVENTS: &str = "/v1/integrations/current/events";

struct Fixture {
    path: PathBuf,
    db: SqliteInbox,
    base: String,
    server: tokio::task::JoinHandle<()>,
    client: Client,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn serve(db: SqliteInbox) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, http::core_router(InboxService::new(db)))
            .await
            .unwrap();
    });
    (base, server)
}

fn file() -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/integration-events")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    folder.join("source-events.sqlite3")
}

impl Fixture {
    async fn new() -> Self {
        let path = file();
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
    async fn register(&self) -> String {
        let result: Value = self
            .client
            .post(format!("{}/v1/integrations", self.base))
            .json(&json!({"name":"Fixture","apiBaseUrl":"http://127.0.0.1:1/provider/"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        result["token"].as_str().unwrap().to_owned()
    }
    async fn post(&self, path: &str, token: &str, body: &Value) -> Response {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    async fn event(&self, token: &str, body: &Value, status: u16) -> Value {
        let response = self.post(EVENTS, token, body).await;
        assert_eq!(response.status(), status);
        response.json().await.unwrap()
    }
    async fn inbox(&self, token: &str, history: bool) -> Value {
        self.client
            .get(format!("{}/v1/inbox?includeInactive={history}", self.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    async fn probe(&self) -> SqliteConnection {
        SqliteConnectOptions::new()
            .filename(&self.path)
            .foreign_keys(true)
            .disable_statement_logging()
            .connect()
            .await
            .unwrap()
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

fn active(id: &str) -> Value {
    json!({"state":"active","externalId":id,"title":"Done","message":"Exact reply 😀",
        "sourceRef":{"projectId":"project_one","sessionId":"ses_one","messageId":"msg_one"}})
}
fn obsolete(id: &str) -> Value {
    json!({"state":"obsolete","externalId":id,"reason":"sourceContinued"})
}
async fn count(probe: &mut SqliteConnection, query: &str) -> i64 {
    sqlx::query_scalar(query).fetch_one(probe).await.unwrap()
}

#[tokio::test]
async fn immutable_publish_close_and_scope_preserve_history_and_atomic_admissions() {
    let mut f = Fixture::new().await;
    let token = f.register().await;
    let other = f.register().await;
    let event = active("shared-id");
    assert_eq!(
        f.event(&token, &event, 201).await,
        json!({"externalId":"shared-id","state":"active","changed":true})
    );
    assert_eq!(f.event(&token, &event, 200).await["changed"], false);
    assert_eq!(f.inbox(&other, false).await["items"], json!([]));
    f.event(&other, &event, 201).await;
    let mut edited = event.clone();
    edited["message"] = "Different".into();
    assert_eq!(f.post(EVENTS, &token, &edited).await.status(), 409);
    edited = event.clone();
    edited["sourceRef"]["messageId"] = "msg_other".into();
    assert_eq!(f.post(EVENTS, &token, &edited).await.status(), 409);
    let list = f.inbox(&token, false).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["message"], event["message"]);
    assert!(list["items"][0]["readAtMillis"].is_null());
    let id = list["items"][0]["id"].as_i64().unwrap();
    let closed = f.event(&token, &obsolete("shared-id"), 200).await;
    assert_eq!(
        closed,
        json!({"externalId":"shared-id","state":"obsolete","changed":true})
    );
    let mut repeated_close = obsolete("shared-id");
    repeated_close["reason"] = "withdrawn".into();
    assert_eq!(
        f.event(&token, &repeated_close, 200).await["changed"],
        false
    );
    assert_eq!(
        f.event(&token, &event, 200).await,
        json!({"externalId":"shared-id","state":"obsolete","changed":false})
    );
    assert_eq!(f.post(EVENTS, &token, &edited).await.status(), 409);
    assert_eq!(f.inbox(&token, false).await["items"], json!([]));
    assert_eq!(
        f.inbox(&other, false).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let history = f.inbox(&token, true).await;
    assert_eq!(history["items"][0]["id"], id);
    assert!(history["items"][0]["supersededAtMillis"].is_number());
    assert!(history["items"][0]["readAtMillis"].is_null());
    let mut probe = f.probe().await;
    let (closed_at, cancelled_at, reason): (i64, i64, String) = sqlx::query_as(
        "SELECT n.superseded_at_millis,o.cancelled_at_millis,c.reason FROM notifications n JOIN notification_outbox o ON o.notification_id=n.id JOIN telegram_cleanup_requests c ON c.notification_id=n.id WHERE n.id=?1")
        .bind(id).fetch_one(&mut probe).await.unwrap();
    assert_eq!(closed_at, cancelled_at);
    assert_eq!(reason, "obsolete");
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM telegram_cleanup_requests").await,
        1
    );
    let saved: (String, String) = sqlx::query_as(
        "SELECT source_ref,obsolete_reason FROM integration_items WHERE notification_id=?1",
    )
    .bind(id)
    .fetch_one(&mut probe)
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved.0).unwrap(),
        event["sourceRef"]
    );
    assert_eq!(saved.1, "sourceContinued");
    probe.close().await.unwrap();
    f.stop().await;
}

#[tokio::test]
async fn tombstone_before_publish_survives_restart_and_cannot_be_bypassed_by_old_apis() {
    let mut f = Fixture::new().await;
    let token = f.register().await;
    f.event(&token, &obsolete("late"), 201).await;
    let legacy =
        json!({"externalId":"late","title":"Done","message":"Exact reply 😀","sessionId":null});
    for path in ["/v1/notifications", "/v1/text-requests"] {
        assert_eq!(f.post(path, &token, &legacy).await.status(), 409);
    }
    let mut choice = legacy.clone();
    choice["options"] = json!([{"id":"yes","label":"Yes"}]);
    assert_eq!(f.post("/v1/requests", &token, &choice).await.status(), 409);
    let mut probe = f.probe().await;
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM notifications").await,
        0
    );
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM notification_outbox").await,
        0
    );
    probe.close().await.unwrap();
    f.restart().await;
    assert_eq!(
        f.event(&token, &active("late"), 200).await,
        json!({"externalId":"late","state":"obsolete","changed":true})
    );
    assert_eq!(
        f.event(&token, &active("late"), 200).await["changed"],
        false
    );
    assert_eq!(f.inbox(&token, false).await["items"], json!([]));
    assert_eq!(
        f.inbox(&token, true).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut probe = f.probe().await;
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM notification_outbox").await,
        0
    );
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM telegram_cleanup_requests").await,
        0
    );
    probe.close().await.unwrap();
    // The reverse collision cannot adopt or close a legacy request either.
    let old =
        json!({"externalId":"old-request","title":"Question","message":"Text","sessionId":null});
    assert_eq!(
        f.post("/v1/text-requests", &token, &old).await.status(),
        201
    );
    assert_eq!(
        f.post(EVENTS, &token, &active("old-request"))
            .await
            .status(),
        409
    );
    assert_eq!(
        f.post(EVENTS, &token, &obsolete("old-request"))
            .await
            .status(),
        409
    );
    f.stop().await;
}

#[tokio::test]
async fn outbox_and_cleanup_faults_roll_back_the_whole_lifecycle_transition() {
    let mut f = Fixture::new().await;
    let token = f.register().await;
    let mut probe = f.probe().await;
    sqlx::query("CREATE TRIGGER reject_event_outbox BEFORE INSERT ON notification_outbox BEGIN SELECT RAISE(ABORT,'fixture'); END")
        .execute(&mut probe).await.unwrap();
    assert_eq!(
        f.post(EVENTS, &token, &active("atomic")).await.status(),
        503
    );
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM notifications").await,
        0
    );
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM integration_items").await,
        0
    );
    sqlx::query("DROP TRIGGER reject_event_outbox")
        .execute(&mut probe)
        .await
        .unwrap();
    f.event(&token, &active("atomic"), 201).await;
    sqlx::query("CREATE TRIGGER reject_event_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture'); END")
        .execute(&mut probe).await.unwrap();
    assert_eq!(
        f.post(EVENTS, &token, &obsolete("atomic")).await.status(),
        503
    );
    assert_eq!(
        count(
            &mut probe,
            "SELECT count(*) FROM notifications WHERE superseded_at_millis IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &mut probe,
            "SELECT count(*) FROM notification_outbox WHERE cancelled_at_millis IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &mut probe,
            "SELECT count(*) FROM integration_items WHERE obsolete_at_millis IS NULL"
        )
        .await,
        1
    );
    sqlx::query("DROP TRIGGER reject_event_cleanup")
        .execute(&mut probe)
        .await
        .unwrap();
    f.event(&token, &obsolete("atomic"), 200).await;
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM telegram_cleanup_requests").await,
        1
    );
    probe.close().await.unwrap();
    f.stop().await;
}

#[tokio::test]
async fn concurrent_duplicates_and_publish_close_races_never_leave_an_active_old_item() {
    let mut f = Fixture::new().await;
    let token = f.register().await;
    let event = active("duplicates");
    let responses =
        futures_util::future::join_all((0..6).map(|_| f.post(EVENTS, &token, &event))).await;
    assert_eq!(
        responses
            .iter()
            .filter(|response| response.status() == 201)
            .count(),
        1
    );
    assert!(
        responses
            .iter()
            .all(|response| response.status() == 200 || response.status() == 201)
    );
    let events = [
        active("race"),
        obsolete("race"),
        active("race"),
        obsolete("race"),
    ];
    let responses =
        futures_util::future::join_all(events.iter().map(|event| f.post(EVENTS, &token, event)))
            .await;
    assert!(
        responses
            .iter()
            .all(|response| response.status() == 200 || response.status() == 201)
    );
    assert_eq!(
        f.event(&token, &active("race"), 200).await["state"],
        "obsolete"
    );
    let mut probe = f.probe().await;
    assert_eq!(
        count(
            &mut probe,
            "SELECT count(*) FROM notifications WHERE external_id='race'"
        )
        .await,
        1
    );
    assert_eq!(count(&mut probe, "SELECT count(*) FROM notifications WHERE external_id='race' AND superseded_at_millis IS NULL").await, 0);
    assert_eq!(count(&mut probe, "SELECT count(*) FROM notification_outbox o JOIN notifications n ON n.id=o.notification_id WHERE n.external_id='race' AND o.cancelled_at_millis IS NULL").await, 0);
    assert_eq!(count(&mut probe, "SELECT count(*) FROM notification_outbox o JOIN notifications n ON n.id=o.notification_id WHERE n.external_id='duplicates'").await, 1);
    probe.close().await.unwrap();
    f.stop().await;
}

#[tokio::test]
async fn event_auth_schema_and_body_limits_are_separate_from_open_registration() {
    let mut f = Fixture::new().await;
    let token = f.register().await;
    let spec: Value = f
        .client
        .get(format!("{}/api-docs/openapi.json", f.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        spec["paths"][EVENTS]["post"]["security"],
        json!([{"consumerBearer":[]}])
    );
    let event_schema = &spec["components"]["schemas"]["IntegrationEvent"];
    assert!(!event_schema.is_null());
    let schema_json = serde_json::to_string(event_schema).unwrap();
    assert!(schema_json.contains("externalId"));
    assert!(schema_json.contains("sourceRef"));
    assert!(!schema_json.contains("external_id"));
    assert!(!schema_json.contains("source_ref"));
    assert_eq!(
        f.client
            .post(format!("{}{EVENTS}", f.base))
            .json(&active("no-key"))
            .send()
            .await
            .unwrap()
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
                .bearer_auth(&token)
                .header(header, value)
                .json(&active("browser"))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    let (_, legacy) =
        f.db.create_consumer("legacy", "other", true, true)
            .await
            .unwrap();
    assert_eq!(
        f.post(EVENTS, &legacy, &active("unregistered"))
            .await
            .status(),
        404
    );
    let (_, readonly) =
        f.db.create_consumer("readonly", "other", true, false)
            .await
            .unwrap();
    assert_eq!(
        f.post(EVENTS, &readonly, &active("unregistered"))
            .await
            .status(),
        403
    );
    for extra in ["integrationId", "callback", "inbox", "revision"] {
        let mut forged = active("forged");
        forged[extra] = "other".into();
        assert_eq!(f.post(EVENTS, &token, &forged).await.status(), 422);
    }
    for invalid in [
        json!({"state":"obsolete","externalId":" ","reason":"sourceClosed"}),
        json!({"state":"active","externalId":"id","title":"Done","message":"Text","sourceRef":{}}),
        json!({"state":"active","externalId":"id","title":"Done","message":"Text\0"}),
    ] {
        assert_eq!(f.post(EVENTS, &token, &invalid).await.status(), 400);
    }
    let mut large = active("large");
    large["message"] = "x".repeat(64 * 1024).into();
    f.event(&token, &large, 201).await; // Event must not inherit registration's 16 KiB limit.
    large["message"] = "x".repeat(1024 * 1024 + 1).into();
    assert_eq!(f.post(EVENTS, &token, &large).await.status(), 400);
    large["message"] = "x".repeat(2 * 1024 * 1024).into();
    assert_eq!(f.post(EVENTS, &token, &large).await.status(), 413);
    assert_eq!(
        f.client
            .delete(format!("{}/v1/integrations/current", f.base))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.post(EVENTS, &token, &obsolete("large")).await.status(),
        401
    );
    f.stop().await;
}

#[tokio::test]
async fn migration_preserves_existing_cleanup_admissions_and_foreign_key_constraints() {
    let path = file();
    let mut probe = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    sqlx::query("PRAGMA application_id = 0x41494e42")
        .execute(&mut probe)
        .await
        .unwrap();
    let migrations = sqlx::migrate!("./migrations/sqlite");
    sqlx::migrate::Migrator::with_migrations(migrations.iter().take(3).cloned().collect())
        .run(&mut probe)
        .await
        .unwrap();
    let token = generate_token().unwrap();
    sqlx::query("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','personal',?1,1,1)")
        .bind(token_hash(&token)).execute(&mut probe).await.unwrap();
    sqlx::query("INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis) VALUES(1,1,'one','Old','Read',1),(2,1,'two','Old','Answered',2)")
        .execute(&mut probe).await.unwrap();
    sqlx::query("INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(1,'read'),(2,'answered')")
        .execute(&mut probe).await.unwrap();
    probe.close().await.unwrap();
    let db = SqliteInbox::open(&path).await.unwrap();
    let mut probe = SqliteConnectOptions::new()
        .filename(&path)
        .foreign_keys(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    let reasons: Vec<String> =
        sqlx::query_scalar("SELECT reason FROM telegram_cleanup_requests ORDER BY notification_id")
            .fetch_all(&mut probe)
            .await
            .unwrap();
    assert_eq!(reasons, vec!["read", "answered"]);
    assert_eq!(
        count(&mut probe, "SELECT count(*) FROM pragma_foreign_key_check").await,
        0
    );
    assert!(
        sqlx::query(
            "INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(99,'obsolete')"
        )
        .execute(&mut probe)
        .await
        .is_err()
    );
    assert!(
        sqlx::query(
            "UPDATE telegram_cleanup_requests SET reason='unknown' WHERE notification_id=1"
        )
        .execute(&mut probe)
        .await
        .is_err()
    );
    probe.close().await.unwrap();
    db.close().await;
}
