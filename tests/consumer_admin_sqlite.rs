//! Saved owner HTTP/SQLite checks. Memory grant store; no real OS credentials/channels.
use ainbox::{
    secrets::SecretStore,
    service::{
        InboxService, ServiceError,
        admin::{LocalAdmin, now},
        consumer_admin::{self, ConsumerAdminRepository},
        generate_token, http, token_hash,
    },
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Value, json};
use sqlx::{Connection, sqlite::SqliteConnectOptions};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<HashMap<String, String>>>);
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, ServiceError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().insert(name.into(), value.into());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}
struct Fixture {
    db: SqliteInbox,
    path: std::path::PathBuf,
    base: String,
    client: Client,
    cookie: String,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let folder = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/consumer-admin")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("owner.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let secrets = Memory::default();
        let grant = generate_token().unwrap();
        secrets
            .set(
                &format!("admin-grant:{base}"),
                &json!({"hash":token_hash(&grant),"expires":now()+60_000}).to_string(),
            )
            .unwrap();
        let admin = Arc::new(
            LocalAdmin::new(secrets, base.clone())
                .unwrap()
                .with_landing("/?view=consumers")
                .unwrap(),
        );
        let app = http::core_router(InboxService::new(db.clone()))
            .merge(admin.clone().routes())
            .merge(consumer_admin::routes(db.clone(), admin));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let unlocked = client
            .post(format!("{base}/admin/unlock"))
            .header("origin", "null")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("grant={grant}"))
            .send()
            .await
            .unwrap();
        assert_eq!(unlocked.status(), 303);
        assert_eq!(unlocked.headers()["location"], "/?view=consumers");
        let cookie = unlocked.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self {
            db,
            path,
            base,
            client,
            cookie,
            server,
        }
    }
    fn owner(&self, method: Method, path: &str) -> RequestBuilder {
        let create = method == Method::POST && path == "/admin/consumers";
        let request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("origin", &self.base)
            .header("x-ainbox-admin", "1");
        if create {
            request.header("idempotency-key", creation_id())
        } else {
            request
        }
    }
    async fn stop(&self) {
        self.server.abort();
        self.db.close().await;
    }
}

fn creation_id() -> String {
    let token = generate_token().unwrap();
    let hex = &token[7..];
    format!(
        "{}-{}-4{}-8{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..15],
        &hex[15..18],
        &hex[18..30]
    )
}

fn create_with_id(f: &Fixture, request_id: &str) -> RequestBuilder {
    f.client
        .post(format!("{}/admin/consumers", f.base))
        .header("cookie", &f.cookie)
        .header("origin", &f.base)
        .header("x-ainbox-admin", "1")
        .header("idempotency-key", request_id)
}

#[tokio::test]
async fn owner_issues_exact_grants_once_updates_revokes_and_never_lists_secret() {
    let f = Fixture::new().await;
    let (_, publisher) =
        f.db.create_consumer("One", "personal", true, true)
            .await
            .unwrap();
    f.db.create_consumer("Two", "personal", true, true)
        .await
        .unwrap();
    assert_eq!(
        f.owner(Method::GET, "/admin/session")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let catalog: Value = f
        .owner(Method::GET, "/admin/consumer-inboxes")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog.as_array().unwrap().len(), 1);
    assert_eq!(catalog[0]["inbox"], "personal");
    assert_eq!(catalog[0]["sources"].as_array().unwrap().len(), 2);
    let draft = json!({"name":"Channel","grants":[{"inbox":"personal","canMarkRead":false}]});
    let response = f
        .owner(Method::POST, "/admin/consumers")
        .json(&draft)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let created: Value = response.json().await.unwrap();
    let id = created["id"].as_i64().unwrap();
    let token = created["token"].as_str().unwrap();
    assert_eq!(created.as_object().unwrap().len(), 2);
    assert_eq!(
        f.client
            .get(format!("{}/v1/consumer/inbox", f.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    for rejected in [token, &publisher] {
        assert_eq!(
            f.client
                .post(format!("{}/admin/consumers", f.base))
                .bearer_auth(rejected)
                .header("origin", &f.base)
                .header("x-ainbox-admin", "1")
                .json(&draft)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    let listed = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap();
    assert_eq!(listed.headers()["cache-control"], "no-store");
    let listed: Value = listed.json().await.unwrap();
    assert!(!listed.to_string().contains(token));
    assert!(!listed.to_string().contains("hash"));
    assert_eq!(listed[0]["grants"], draft["grants"]);
    assert_eq!(listed[0].as_object().unwrap().len(), 5);
    let grants = format!("/admin/consumers/{id}/grants");
    assert_eq!(
        f.owner(Method::PUT, &grants)
            .json(&json!({"grants":[]}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.client
            .get(format!("{}/v1/consumer/inbox", f.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.owner(Method::PUT, &grants)
            .json(&json!({"grants":draft["grants"]}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let revoke = format!("/admin/consumers/{id}/revoke");
    assert_eq!(
        f.owner(Method::POST, &revoke)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.owner(Method::POST, &revoke)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.owner(Method::PUT, &grants)
            .json(&json!({"grants":[]}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        f.client
            .get(format!("{}/v1/consumer/inbox", f.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let listed: Value = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(listed[0]["revokedAtMillis"].is_number());
    f.stop().await;
}

#[tokio::test]
async fn missing_grant_host_origin_csrf_and_locked_cookie_cannot_issue_or_change_keys() {
    let f = Fixture::new().await;
    f.db.create_consumer("Source", "personal", true, true)
        .await
        .unwrap();
    let draft = json!({"name":"Channel","grants":[{"inbox":"personal","canMarkRead":true}]});
    for path in [
        "/admin/session",
        "/admin/consumers",
        "/admin/consumer-inboxes",
    ] {
        assert_eq!(
            f.client
                .get(format!("{}{path}", f.base))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            f.owner(Method::GET, path)
                .header("origin", "https://evil.example")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    for request in [
        f.client
            .post(format!("{}/admin/consumers", f.base))
            .header("cookie", &f.cookie),
        f.client
            .post(format!("{}/admin/consumers", f.base))
            .header("cookie", &f.cookie)
            .header("origin", &f.base),
        f.owner(Method::POST, "/admin/consumers")
            .header("origin", "https://evil.example"),
        f.owner(Method::POST, "/admin/consumers")
            .header("host", "evil.example"),
        f.owner(Method::POST, "/admin/consumers")
            .header("sec-fetch-site", "cross-site"),
    ] {
        assert_eq!(request.json(&draft).send().await.unwrap().status(), 403);
    }
    let empty: Value = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty, json!([]));
    assert_eq!(
        f.owner(Method::POST, "/admin/lock")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.owner(Method::POST, "/admin/consumers")
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.owner(Method::PUT, "/admin/consumers/1/grants")
            .json(&json!({"grants":[]}))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.owner(Method::POST, "/admin/consumers/1/revoke")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    f.stop().await;
}

#[tokio::test]
async fn invalid_unknown_rights_and_inboxes_do_not_create_or_replace_consumer_grants() {
    let f = Fixture::new().await;
    f.db.create_consumer("Source", "personal", true, true)
        .await
        .unwrap();
    for (draft, status) in [
        (json!({"name":" ","grants":[]}), 400),
        (
            json!({"name":"Channel","grants":[{"inbox":"*","canMarkRead":true}]}),
            404,
        ),
        (
            json!({"name":"Channel","grants":[{"inbox":"personal","canMarkRead":true,"canReply":true}]}),
            422,
        ),
        (
            json!({"name":"Channel","grants":[],"token":"chosen-secret"}),
            422,
        ),
    ] {
        assert_eq!(
            f.owner(Method::POST, "/admin/consumers")
                .json(&draft)
                .send()
                .await
                .unwrap()
                .status(),
            status
        );
    }
    let list: Value = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list, json!([]));
    f.stop().await;
}

#[tokio::test]
async fn create_requires_one_canonical_uuid_header_and_checks_owner_first() {
    let f = Fixture::new().await;
    let draft = json!({"name":"Channel","grants":[]});
    let missing = f
        .client
        .post(format!("{}/admin/consumers", f.base))
        .header("cookie", &f.cookie)
        .header("origin", &f.base)
        .header("x-ainbox-admin", "1");
    assert_eq!(missing.json(&draft).send().await.unwrap().status(), 400);
    for bad in [
        "",
        "not-a-uuid",
        "00000000-0000-1000-8000-000000000000",
        "00000000-0000-4000-c000-000000000000",
        "AAAAAAAA-0000-4000-8000-000000000000",
        "00000000-0000-4000-8000-000000000000,00000000-0000-4000-8000-000000000000",
    ] {
        assert_eq!(
            create_with_id(&f, bad)
                .json(&draft)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    let id = creation_id();
    assert_eq!(
        create_with_id(&f, &id)
            .header("idempotency-key", &id)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        f.client
            .post(format!("{}/admin/consumers", f.base))
            .header("origin", &f.base)
            .header("x-ainbox-admin", "1")
            .header("idempotency-key", &id)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let clients: Value = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(clients, json!([]));
    f.stop().await;
}

#[tokio::test]
async fn repeated_or_changed_create_id_returns_conflict_without_secret_even_after_revoke() {
    let f = Fixture::new().await;
    f.db.create_consumer("Source", "personal", true, true)
        .await
        .unwrap();
    let request_id = creation_id();
    let draft = json!({"name":"Channel","grants":[{"inbox":"personal","canMarkRead":false}]});
    let first = create_with_id(&f, &request_id)
        .json(&draft)
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 201);
    let first: Value = first.json().await.unwrap();
    for body in [
        &draft,
        &json!({"name":"Other","grants":[]}),
        &json!({"name":" ","grants":[]}),
    ] {
        let response = create_with_id(&f, &request_id)
            .json(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 409);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"creation_already_admitted"})
        );
    }
    assert_eq!(
        f.owner(
            Method::POST,
            &format!("/admin/consumers/{}/revoke", first["id"])
        )
        .send()
        .await
        .unwrap()
        .status(),
        204
    );
    assert_eq!(
        create_with_id(&f, &request_id)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let list: Value = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], draft["name"]);
    assert_eq!(list[0]["grants"], draft["grants"]);
    assert!(!list.to_string().contains(first["token"].as_str().unwrap()));
    f.stop().await;
}

#[tokio::test]
async fn concurrent_create_has_one_winner_and_reopened_database_keeps_admission() {
    let f = Fixture::new().await;
    let request_id = creation_id();
    let draft = json!({"name":"Channel","grants":[]});
    let (one, two) = tokio::join!(
        create_with_id(&f, &request_id).json(&draft).send(),
        create_with_id(&f, &request_id).json(&draft).send()
    );
    let mut statuses = [
        one.unwrap().status().as_u16(),
        two.unwrap().status().as_u16(),
    ];
    statuses.sort();
    assert_eq!(statuses, [201, 409]);
    let list: Value = f
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    f.stop().await;
    let reopened = SqliteInbox::open(&f.path).await.unwrap();
    assert!(matches!(
        reopened
            .create_inbox_client(&request_id, "Other", &[])
            .await,
        Err(ServiceError::Conflict)
    ));
    assert_eq!(reopened.list_inbox_clients().await.unwrap().len(), 1);
    reopened.close().await;
}

#[tokio::test]
async fn failed_grants_roll_back_identity_hash_and_creation_admission_together() {
    let f = Fixture::new().await;
    f.db.create_consumer("Source", "personal", true, true)
        .await
        .unwrap();
    let mut probe = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&f.path)
            .foreign_keys(true),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER reject_creation_grant BEFORE INSERT ON inbox_client_grants BEGIN SELECT RAISE(ABORT,'fixture'); END")
        .execute(&mut probe).await.unwrap();
    let request_id = creation_id();
    let draft = json!({"name":"Channel","grants":[{"inbox":"personal","canMarkRead":false}]});
    assert_eq!(
        create_with_id(&f, &request_id)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
    for table in [
        "inbox_clients",
        "inbox_client_grants",
        "inbox_client_creations",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&mut probe)
                .await
                .unwrap(),
            0
        );
    }
    sqlx::query("DROP TRIGGER reject_creation_grant")
        .execute(&mut probe)
        .await
        .unwrap();
    assert_eq!(
        create_with_id(&f, &request_id)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    assert_eq!(
        create_with_id(&f, &request_id)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    probe.close().await.unwrap();
    f.stop().await;
}
