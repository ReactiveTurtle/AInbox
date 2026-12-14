//! Disposable consumer/public-HTTP scenarios. No working credentials or external callbacks.
use std::path::PathBuf;

use ainbox::{
    consumers::InboxGrant,
    service::{InboxService, ServiceError, generate_token, http, token_hash},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, Connection, SqliteConnection, sqlite::SqliteConnectOptions};

const FEED: &str = "/v1/consumer/inbox";

struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    server: tokio::task::JoinHandle<()>,
    client: Client,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
struct Source {
    id: i64,
    token: String,
    inbox: String,
}
fn file() -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/consumer-inbox")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    folder.join("consumer.sqlite3")
}
async fn serve(db: SqliteInbox, core: bool) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = if core {
        http::core_router(InboxService::new(db))
    } else {
        http::router(InboxService::new(db))
    };
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (base, task)
}
impl Fixture {
    async fn new() -> Self {
        let path = file();
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, server) = serve(db.clone(), true).await;
        Self {
            db,
            path,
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
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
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
    async fn source(&self) -> Source {
        let response: Value = self
            .client
            .post(format!("{}/v1/integrations", self.base))
            .json(&json!({"name":"Same display name","apiBaseUrl":"http://127.0.0.1:1/provider/"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let id = response["id"].as_i64().unwrap();
        let mut probe = self.probe().await;
        let inbox = sqlx::query_scalar("SELECT inbox FROM consumers WHERE id=?1")
            .bind(id)
            .fetch_one(&mut probe)
            .await
            .unwrap();
        probe.close().await.unwrap();
        Source {
            id,
            token: response["token"].as_str().unwrap().to_owned(),
            inbox,
        }
    }
    async fn notice(&self, source: &Source, external_id: &str) -> Value {
        self.call(Method::POST, "/v1/notifications", &source.token,
            Some(&json!({"externalId":external_id,"title":"Done","message":"Exact body 😀","sessionId":"ses_fixture"})))
            .await.error_for_status().unwrap().json().await.unwrap()
    }
    async fn feed(&self, token: &str, query: &str) -> Value {
        self.call(Method::GET, &format!("{FEED}{query}"), token, None)
            .await
            .error_for_status()
            .unwrap()
            .json()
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
        (self.base, self.server) = serve(self.db.clone(), true).await;
    }
}
fn grant(source: &Source, can_mark_read: bool) -> InboxGrant {
    InboxGrant {
        inbox: source.inbox.clone(),
        can_mark_read,
    }
}
async fn scalar(probe: &mut SqliteConnection, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(probe).await.unwrap()
}

#[tokio::test]
async fn independent_consumer_keys_read_exact_grants_and_cannot_be_used_as_publishers() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    let two = f.source().await;
    let a = f.notice(&one, "same-event").await;
    let b = f.notice(&two, "same-event").await;
    let reader =
        f.db.admin_create_inbox_client("Viewer", &[grant(&one, true)])
            .await
            .unwrap();
    assert_eq!(
        reader.id, one.id,
        "Fixture checks equal numeric IDs across separate roles"
    );
    let page = f.feed(&reader.token, "").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let entry = &page["items"][0];
    assert_eq!(entry["id"], a["id"]);
    assert_eq!(
        entry["source"],
        json!({"id":one.id,"name":"Same display name"})
    );
    assert_eq!(entry["message"], a["message"]);
    assert_eq!(entry["sourceRef"], json!({"sessionId":"ses_fixture"}));
    assert_eq!(entry["state"], "active");
    assert_eq!(entry["canMarkRead"], true);
    assert!(entry["readAtMillis"].is_null());
    assert_eq!(entry.as_object().unwrap().len(), 9);
    for (method, path, body) in [
        (Method::GET, "/v1/inbox".to_owned(), None),
        (Method::GET, "/v1/integrations/current".to_owned(), None),
        (
            Method::POST,
            "/v1/notifications".to_owned(),
            Some(json!({"externalId":"forged","title":"No","message":"No","sessionId":null})),
        ),
        (
            Method::POST,
            "/v1/integrations/current/events".to_owned(),
            Some(json!({"externalId":"forged","state":"obsolete","reason":"sourceClosed"})),
        ),
        (
            Method::POST,
            format!("/v1/requests/{}/reply", a["id"]),
            Some(json!({"optionId":"yes","comment":null})),
        ),
        (
            Method::POST,
            format!("/v1/text-requests/{}/resolve", a["id"]),
            Some(json!({"outcome":"applied","message":null})),
        ),
    ] {
        assert_eq!(
            f.call(method, &path, &reader.token, body.as_ref())
                .await
                .status(),
            401
        );
    }
    assert_eq!(
        f.call(Method::GET, FEED, &one.token, None).await.status(),
        401
    );
    assert_eq!(
        f.call(
            Method::PUT,
            &format!("{FEED}/{}/read", b["id"]),
            &reader.token,
            None
        )
        .await
        .status(),
        404
    );
    let original: Value = f
        .call(Method::GET, "/v1/inbox", &one.token, None)
        .await
        .json()
        .await
        .unwrap();
    assert!(
        original["items"][0]["readAtMillis"].is_null(),
        "GET does not mark read"
    );
    let mut probe = f.probe().await;
    assert_eq!(
        sqlx::query_scalar::<_, Vec<u8>>("SELECT key_hash FROM inbox_clients WHERE id=?1")
            .bind(reader.id)
            .fetch_one(&mut probe)
            .await
            .unwrap(),
        token_hash(&reader.token)
    );
    assert_eq!(
        scalar(&mut probe, "SELECT count(*) FROM notifications").await,
        2
    );
    probe.close().await.unwrap();
    f.stop().await;
}

#[tokio::test]
async fn mark_read_is_shared_idempotent_and_requires_the_current_per_inbox_write_grant() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    let two = f.source().await;
    let a = f.notice(&one, "one").await;
    let b = f.notice(&two, "two").await;
    let writer =
        f.db.admin_create_inbox_client("Channel", &[grant(&one, true), grant(&two, false)])
            .await
            .unwrap();
    let other =
        f.db.admin_create_inbox_client("Other channel", &[grant(&one, false)])
            .await
            .unwrap();
    let path = format!("{FEED}/{}/read", a["id"]);
    let marked: Value = f
        .call(Method::PUT, &path, &writer.token, None)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(marked["readAtMillis"].is_number());
    let repeated: Value = f
        .call(Method::PUT, &path, &writer.token, None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(marked["readAtMillis"], repeated["readAtMillis"]);
    assert_eq!(
        f.feed(&other.token, "").await["items"][0]["readAtMillis"],
        marked["readAtMillis"]
    );
    let owner: Value = f
        .call(Method::GET, "/v1/inbox", &one.token, None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(owner["items"][0]["readAtMillis"], marked["readAtMillis"]);
    assert!(owner["items"][0]["supersededAtMillis"].is_null());
    assert_eq!(
        f.call(
            Method::PUT,
            &format!("{FEED}/{}/read", b["id"]),
            &writer.token,
            None
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        f.call(Method::PUT, &path, &other.token, None)
            .await
            .status(),
        403
    );
    f.db.admin_replace_inbox_grants(writer.id, &[grant(&two, false)])
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::PUT, &path, &writer.token, None)
            .await
            .status(),
        404
    );
    assert_eq!(
        f.feed(&writer.token, "").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.db.admin_replace_inbox_grants(writer.id, &[])
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::GET, FEED, &writer.token, None)
            .await
            .status(),
        403
    );
    f.db.admin_replace_inbox_grants(writer.id, &[grant(&one, false)])
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::PUT, &path, &writer.token, None)
            .await
            .status(),
        403
    );
    f.stop().await;
}

#[tokio::test]
async fn pagination_inactive_history_and_grants_survive_restart_without_reopening_items() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    let reader =
        f.db.admin_create_inbox_client("Reader", &[grant(&one, true)])
            .await
            .unwrap();
    let a = f.notice(&one, "first").await;
    let event = json!({"externalId":"second","state":"active","title":"Second","message":"Final",
        "sourceRef":{"sessionId":"ses_exact","messageId":"msg_exact"}});
    assert_eq!(
        f.call(
            Method::POST,
            "/v1/integrations/current/events",
            &one.token,
            Some(&event)
        )
        .await
        .status(),
        201
    );
    let page = f.feed(&reader.token, "?limit=1").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["nextAfter"], a["id"]);
    let next = f
        .feed(
            &reader.token,
            &format!("?after={}&limit=1", page["nextAfter"]),
        )
        .await;
    assert_eq!(next["items"][0]["sourceRef"], event["sourceRef"]);
    assert!(next["nextAfter"].is_null());
    assert_eq!(
        f.call(
            Method::POST,
            "/v1/integrations/current/events",
            &one.token,
            Some(&json!({"externalId":"second","state":"obsolete","reason":"sourceContinued"}))
        )
        .await
        .status(),
        200
    );
    assert_eq!(
        f.feed(&reader.token, "").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let history = f.feed(&reader.token, "?includeInactive=true").await;
    assert_eq!(history["items"].as_array().unwrap().len(), 2);
    assert_eq!(history["items"][1]["state"], "inactive");
    f.restart().await;
    assert_eq!(
        f.feed(&reader.token, "?includeInactive=true").await,
        history
    );
    let service = InboxService::new(f.db.clone());
    let cached = service
        .authenticate_inbox_client(&reader.token)
        .await
        .unwrap();
    f.db.admin_revoke_inbox_client(reader.id).await.unwrap();
    assert_eq!(
        f.call(Method::GET, FEED, &reader.token, None)
            .await
            .status(),
        401
    );
    assert!(matches!(
        service.consumer_inbox(&cached, 0, 100, true).await,
        Err(ServiceError::Unauthorized)
    ));
    assert!(matches!(
        service
            .consumer_mark_read(&cached, a["id"].as_i64().unwrap())
            .await,
        Err(ServiceError::Unauthorized)
    ));
    assert_eq!(
        f.call(Method::GET, "/v1/inbox", &one.token, None)
            .await
            .status(),
        200
    );
    f.restart().await;
    assert_eq!(
        f.call(Method::GET, FEED, &reader.token, None)
            .await
            .status(),
        401
    );
    f.stop().await;
}

#[tokio::test]
async fn owner_provisioning_is_atomic_and_ordinary_clients_cannot_issue_keys_or_grants() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    assert!(matches!(
        f.db.admin_create_inbox_client(
            "Viewer",
            &[InboxGrant {
                inbox: "*".into(),
                can_mark_read: true
            }]
        )
        .await,
        Err(ServiceError::NotFound)
    ));
    assert!(matches!(
        f.db.admin_create_inbox_client("Viewer", &[grant(&one, true), grant(&one, false)])
            .await,
        Err(ServiceError::Invalid(_))
    ));
    let mut probe = f.probe().await;
    assert_eq!(
        scalar(&mut probe, "SELECT count(*) FROM inbox_clients").await,
        0
    );
    let reader =
        f.db.admin_create_inbox_client("Viewer", &[grant(&one, false)])
            .await
            .unwrap();
    assert!(matches!(
        f.db.admin_replace_inbox_grants(
            reader.id,
            &[InboxGrant {
                inbox: "unknown".into(),
                can_mark_read: true
            }]
        )
        .await,
        Err(ServiceError::NotFound)
    ));
    assert_eq!(
        scalar(&mut probe, "SELECT count(*) FROM inbox_client_grants").await,
        1
    );
    for path in [
        "/v1/consumer/keys",
        "/v1/consumer/grants",
        "/v1/integrations/current/grants",
    ] {
        assert_eq!(
            f.call(
                Method::POST,
                path,
                &reader.token,
                Some(&json!({"inbox":one.inbox,"canMarkRead":true}))
            )
            .await
            .status(),
            404
        );
    }
    let (legacy, task) = serve(f.db.clone(), false).await;
    assert_eq!(
        f.client
            .get(format!("{legacy}{FEED}"))
            .bearer_auth(&reader.token)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    task.abort();
    let _ = task.await;
    probe.close().await.unwrap();
    f.stop().await;
}

#[tokio::test]
async fn browser_and_invalid_requests_are_rejected_and_swagger_separates_reader_credentials() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    let reader =
        f.db.admin_create_inbox_client("Viewer", &[grant(&one, true)])
            .await
            .unwrap();
    assert_eq!(
        f.client
            .get(format!("{}{FEED}", f.base))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for (header, value) in [
        ("Origin", "http://127.0.0.1"),
        ("Sec-Fetch-Site", "same-origin"),
    ] {
        assert_eq!(
            f.client
                .get(format!("{}{FEED}", f.base))
                .bearer_auth(&reader.token)
                .header(header, value)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    for query in ["?limit=0", "?limit=101", "?after=-1"] {
        assert_eq!(
            f.call(Method::GET, &format!("{FEED}{query}"), &reader.token, None)
                .await
                .status(),
            400
        );
    }
    let mut repeated_headers = reqwest::header::HeaderMap::new();
    let bearer: reqwest::header::HeaderValue = format!("Bearer {}", reader.token).parse().unwrap();
    repeated_headers.append(reqwest::header::AUTHORIZATION, bearer.clone());
    repeated_headers.append(reqwest::header::AUTHORIZATION, bearer);
    assert_eq!(
        f.client
            .get(format!("{}{FEED}", f.base))
            .headers(repeated_headers)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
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
        spec["paths"][FEED]["get"]["security"],
        json!([{"inboxConsumerBearer":[]}])
    );
    assert_eq!(
        spec["paths"]["/v1/consumer/inbox/{id}/read"]["put"]["security"],
        json!([{"inboxConsumerBearer":[]}])
    );
    assert!(spec["components"]["securitySchemes"]["inboxConsumerBearer"].is_object());
    assert!(spec["paths"]["/v1/consumer/keys"].is_null());
    f.stop().await;
}

#[tokio::test]
async fn failed_read_cleanup_rolls_back_the_shared_receipt_and_does_not_close_or_cancel_delivery() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    let text: Value = f.call(Method::POST, "/v1/text-requests", &one.token,
        Some(&json!({"externalId":"text","title":"Question","message":"Read only","sessionId":null}))).await.error_for_status().unwrap().json().await.unwrap();
    let reader =
        f.db.admin_create_inbox_client("Channel", &[grant(&one, true)])
            .await
            .unwrap();
    let mut probe = f.probe().await;
    sqlx::query("CREATE TRIGGER reject_consumer_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture'); END")
        .execute(&mut probe).await.unwrap();
    let path = format!("{FEED}/{}/read", text["id"]);
    assert_eq!(
        f.call(Method::PUT, &path, &reader.token, None)
            .await
            .status(),
        503
    );
    assert!(f.feed(&reader.token, "").await["items"][0]["readAtMillis"].is_null());
    assert_eq!(
        scalar(
            &mut probe,
            "SELECT count(*) FROM notification_outbox WHERE cancelled_at_millis IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &mut probe,
            "SELECT count(*) FROM text_requests WHERE status='pending'"
        )
        .await,
        1
    );
    sqlx::query("DROP TRIGGER reject_consumer_cleanup")
        .execute(&mut probe)
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::PUT, &path, &reader.token, None)
            .await
            .status(),
        200
    );
    assert_eq!(
        f.call(Method::PUT, &path, &reader.token, None)
            .await
            .status(),
        200
    );
    assert_eq!(
        scalar(
            &mut probe,
            "SELECT count(*) FROM telegram_cleanup_requests WHERE reason='read'"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &mut probe,
            "SELECT count(*) FROM text_requests WHERE status='pending'"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &mut probe,
            "SELECT count(*) FROM notification_outbox WHERE cancelled_at_millis IS NULL"
        )
        .await,
        1
    );
    probe.close().await.unwrap();
    f.stop().await;
}

#[tokio::test]
async fn client_migration_preserves_existing_inbox_data_and_enforces_new_identity_constraints() {
    let path = file();
    let mut connection = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    sqlx::query("PRAGMA application_id = 0x41494e42")
        .execute(&mut connection)
        .await
        .unwrap();
    let migrations = sqlx::migrate!("./migrations/sqlite");
    sqlx::migrate::Migrator::with_migrations(migrations.iter().take(4).cloned().collect())
        .run(&mut connection)
        .await
        .unwrap();
    sqlx::query("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','personal',?1,1,1)")
        .bind(token_hash(&generate_token().unwrap())).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(10,1,'old','Old','Preserved',123,456)")
        .execute(&mut connection).await.unwrap();
    connection.close().await.unwrap();
    let db = SqliteInbox::open(&path).await.unwrap();
    let client = db
        .admin_create_inbox_client(
            "Reader",
            &[InboxGrant {
                inbox: "personal".into(),
                can_mark_read: false,
            }],
        )
        .await
        .unwrap();
    let service = InboxService::new(db.clone());
    let principal = service
        .authenticate_inbox_client(&client.token)
        .await
        .unwrap();
    let page = service
        .consumer_inbox(&principal, 0, 100, true)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, 10);
    assert_eq!(page.items[0].message, "Preserved");
    assert_eq!(page.items[0].read_at_millis, Some(456));
    let mut connection = SqliteConnectOptions::new()
        .filename(&path)
        .foreign_keys(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    assert!(
        sqlx::query(
            "INSERT INTO inbox_clients(name,key_hash,created_at_millis) VALUES('invalid',X'00',1)"
        )
        .execute(&mut connection)
        .await
        .is_err()
    );
    assert!(sqlx::query("INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(999,'personal',1)").execute(&mut connection).await.is_err());
    assert!(
        sqlx::query("UPDATE inbox_client_grants SET can_mark_read=2")
            .execute(&mut connection)
            .await
            .is_err()
    );
    assert_eq!(
        scalar(
            &mut connection,
            "SELECT count(*) FROM pragma_foreign_key_check"
        )
        .await,
        0
    );
    connection.close().await.unwrap();
    db.close().await;
}
