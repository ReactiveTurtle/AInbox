//! Producer enrollment via real local HTTP/SQLite and an injected in-memory secret store.
//! No OS credentials, outbound callback, OpenCode, model or Bot API access.
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{InboxService, generate_token, http, producer_actions},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
#[path = "support/producer_dispatch.rs"]
mod dispatch;
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

const KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ROUTE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PATH: &str = "/v1/producers/current/action-connection";
#[derive(Default)]
struct ProtectedState {
    values: BTreeMap<String, String>,
    writes: usize,
    fail_set: bool,
    commit_then_fail: bool,
    before_get_sql: Option<(PathBuf, String)>,
}
#[derive(Clone, Default)]
struct Memory(Arc<Mutex<ProtectedState>>);
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        let (value, hook) = {
            let mut state = self.0.lock().unwrap();
            (state.values.get(name).cloned(), state.before_get_sql.take())
        };
        if let Some((path, sql)) = hook {
            rusqlite::Connection::open(path)
                .unwrap()
                .execute_batch(&sql)
                .unwrap();
        }
        Ok(value)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError> {
        let mut state = self.0.lock().unwrap();
        if state.fail_set {
            return Err(SecretStoreError::Unavailable);
        }
        state.values.insert(name.to_owned(), value.to_owned());
        state.writes += 1;
        if state.commit_then_fail {
            state.commit_then_fail = false;
            return Err(SecretStoreError::Unavailable);
        }
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().values.remove(name);
        Ok(())
    }
}
struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    server: tokio::task::JoinHandle<()>,
    client: Client,
    producer: Value,
    consumer: Value,
    secrets: Memory,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
fn token(identity: &Value) -> &str {
    identity["token"].as_str().unwrap()
}
fn body() -> Value {
    json!({"routeKey":ROUTE,"token":KEY})
}
async fn serve(db: SqliteInbox, secrets: Memory) -> (String, tokio::task::JoinHandle<()>) {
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
impl Fixture {
    async fn new(url: &str) -> Self {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/callback-tests")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("core.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let secrets = Memory::default();
        let (base, server) = serve(db.clone(), secrets.clone()).await;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let producer = client
            .post(format!("{base}/v1/producers"))
            .json(&json!({"name":"Fixture","apiBaseUrl":url}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let consumer = client
            .post(format!("{base}/v1/consumers"))
            .json(&json!({"name":"Reader"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        Self {
            db,
            path,
            base,
            server,
            client,
            producer,
            consumer,
            secrets,
        }
    }
    async fn call(
        &self,
        method: Method,
        path: &str,
        credential: &str,
        payload: Option<&Value>,
    ) -> Response {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(credential);
        if let Some(payload) = payload {
            request = request.json(payload);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    async fn enroll(&self, payload: &Value, status: u16) {
        let response = self
            .call(Method::PUT, PATH, token(&self.producer), Some(payload))
            .await;
        assert_eq!(response.status(), status);
        let text = response.text().await.unwrap();
        assert!(!text.contains(KEY));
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
    async fn restart(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.db.close().await;
        self.db = SqliteInbox::open(&self.path).await.unwrap();
        (self.base, self.server) = serve(self.db.clone(), self.secrets.clone()).await;
    }
}

#[tokio::test]
async fn enrollment_is_source_bound_secret_free_idempotent_and_survives_restart() {
    let mut f = Fixture::new("http://127.0.0.1:6222/").await;
    f.enroll(&body(), 204).await;
    f.enroll(&body(), 204).await;
    assert_eq!(
        f.scalar("SELECT count(*) FROM producer_action_connections")
            .await,
        1
    );
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
    let probe = native::open(&f.path, true).await;
    let reference: String = native::scalar(
        &probe,
        "SELECT credential_ref FROM producer_action_connections",
        vec![],
    )
    .await
    .unwrap();
    let hash: Vec<u8> = native::scalar(
        &probe,
        "SELECT key_hash FROM producer_action_connections",
        vec![],
    )
    .await
    .unwrap();
    probe.close().await.unwrap();
    assert!(!reference.contains(KEY));
    assert_eq!(hash, ainbox::service::token_hash(KEY));
    assert_eq!(f.secrets.get(&reference).unwrap().as_deref(), Some(KEY));
    let current = f
        .call(
            Method::GET,
            "/v1/producers/current",
            token(&f.producer),
            None,
        )
        .await
        .text()
        .await
        .unwrap();
    assert!(!current.contains(KEY));
    assert_eq!(
        f.call(Method::GET, PATH, token(&f.producer), None)
            .await
            .status(),
        405
    );
    f.restart().await;
    f.enroll(&body(), 204).await;
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
    assert_eq!(f.scalar("SELECT count(*) FROM integrations").await, 1);
}

#[tokio::test]
async fn changed_scope_key_or_disabled_connection_is_not_silently_rotated() {
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    f.enroll(&body(), 204).await;
    for field in ["routeKey", "token"] {
        let mut changed = body();
        changed[field] = "c".repeat(64).into();
        f.enroll(&changed, 409).await;
    }
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
    assert_eq!(
        f.call(Method::DELETE, PATH, token(&f.producer), None)
            .await
            .status(),
        204
    );
    assert_eq!(
        f.call(Method::DELETE, PATH, token(&f.producer), None)
            .await
            .status(),
        204
    );
    f.enroll(&body(), 409).await;
    assert_eq!(
        f.scalar(
            "SELECT count(*) FROM producer_action_connections WHERE disabled_at_millis IS NULL"
        )
        .await,
        0
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/producers/current",
            token(&f.producer),
            None
        )
        .await
        .status(),
        200
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/consumers/current",
            token(&f.consumer),
            None
        )
        .await
        .status(),
        200
    );
}

#[tokio::test]
async fn failed_secret_persistence_never_activates_and_same_put_recovers_unknown_write() {
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    f.secrets.0.lock().unwrap().fail_set = true;
    f.enroll(&body(), 503).await;
    assert_eq!(
        f.scalar("SELECT count(*) FROM producer_action_connections")
            .await,
        0
    );
    {
        let mut state = f.secrets.0.lock().unwrap();
        state.fail_set = false;
        state.commit_then_fail = true;
    }
    f.enroll(&body(), 503).await;
    assert_eq!(
        f.scalar("SELECT count(*) FROM producer_action_connections")
            .await,
        0
    );
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
    f.enroll(&body(), 204).await;
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn failed_metadata_commit_retains_only_protected_orphan_and_retries_same_binding() {
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    f.sql("CREATE TRIGGER reject_binding BEFORE INSERT ON producer_action_connections BEGIN SELECT RAISE(ABORT,'fixture'); END;").await;
    f.enroll(&body(), 503).await;
    assert_eq!(
        f.scalar("SELECT count(*) FROM producer_action_connections")
            .await,
        0
    );
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
    f.sql("DROP TRIGGER reject_binding").await;
    f.enroll(&body(), 204).await;
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn mismatched_protected_value_is_not_overwritten_or_exposed() {
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    f.enroll(&body(), 204).await;
    {
        let mut state = f.secrets.0.lock().unwrap();
        for value in state.values.values_mut() {
            *value = "FOREIGN_PROTECTED_VALUE".into();
        }
    }
    let response = f
        .call(Method::PUT, PATH, token(&f.producer), Some(&body()))
        .await;
    assert_eq!(response.status(), 503);
    let text = response.text().await.unwrap();
    assert!(!text.contains(KEY) && !text.contains("FOREIGN_PROTECTED_VALUE"));
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn only_registered_literal_loopback_root_is_eligible_for_callback() {
    for url in [
        "https://example.invalid/",
        "http://localhost:6222/",
        "http://[::1]:6222/",
        "http://127.0.0.1:6222/provider/",
    ] {
        let f = Fixture::new(url).await;
        f.enroll(&body(), 400).await;
        assert_eq!(f.secrets.0.lock().unwrap().writes, 0);
        assert_eq!(
            f.scalar("SELECT count(*) FROM producer_action_connections")
                .await,
            0
        );
    }
}

#[tokio::test]
async fn consumer_revoked_key_browser_and_forged_target_cannot_enroll() {
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    assert_eq!(
        f.call(Method::PUT, PATH, token(&f.consumer), Some(&body()))
            .await
            .status(),
        401
    );
    for header in ["origin", "sec-fetch-site"] {
        assert_eq!(
            f.client
                .put(format!("{}{PATH}", f.base))
                .bearer_auth(token(&f.producer))
                .header(header, "fixture")
                .json(&body())
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    assert_eq!(
        f.client
            .put(format!("{}{PATH}", f.base))
            .bearer_auth(token(&f.producer))
            .header("authorization", "Bearer duplicate")
            .json(&body())
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for field in ["apiBaseUrl", "producerId", "callbackUrl", KEY] {
        let mut forged = body();
        forged[field] = "ignored".into();
        f.enroll(&forged, 422).await;
    }
    for invalid in ["".to_owned(), "UPPERCASE".into(), "x".repeat(64)] {
        let mut invalid_body = body();
        invalid_body["token"] = invalid.into();
        f.enroll(&invalid_body, 400).await;
    }
    assert_eq!(
        f.call(
            Method::DELETE,
            "/v1/producers/current",
            token(&f.producer),
            None
        )
        .await
        .status(),
        204
    );
    f.enroll(&body(), 401).await;
    assert_eq!(f.secrets.0.lock().unwrap().writes, 0);
}

#[tokio::test]
async fn concurrent_same_put_has_one_binding_and_one_store_write() {
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    let payload = body();
    let (a, b) = tokio::join!(
        f.call(Method::PUT, PATH, token(&f.producer), Some(&payload)),
        f.call(Method::PUT, PATH, token(&f.producer), Some(&payload))
    );
    assert_eq!(a.status(), 204);
    assert_eq!(b.status(), 204);
    assert_eq!(
        f.scalar("SELECT count(*) FROM producer_action_connections")
            .await,
        1
    );
    assert_eq!(f.secrets.0.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn disabling_binding_cancels_pending_job_without_revoking_roles_or_read_rights() {
    use ainbox::service::consumer_admin::ConsumerAdminRepository;
    let f = Fixture::new("http://127.0.0.1:6222/").await;
    f.enroll(&body(), 204).await;
    let inbox = f.db.grantable_inboxes().await.unwrap()[0].inbox.clone();
    f.db.admin_replace_inbox_grants(
        f.consumer["id"].as_i64().unwrap(),
        &[ainbox::consumers::InboxGrant {
            inbox,
            can_create_task: true,
            ..Default::default()
        }],
    )
    .await
    .unwrap();
    let event = json!({"externalId":"callback-disable","state":"active","title":"Done","message":"Text","completion":{},"sourceRef":{"sessionId":"ses_original","messageId":"msg_original"}});
    f.call(
        Method::POST,
        "/v1/producers/current/events",
        token(&f.producer),
        Some(&event),
    )
    .await
    .error_for_status()
    .unwrap();
    let feed: Value = f
        .call(Method::GET, "/v1/consumers/inbox", token(&f.consumer), None)
        .await
        .json()
        .await
        .unwrap();
    let id = feed["items"][0]["id"].as_i64().unwrap();
    let op = "58e7d0ac-ab8f-4dc9-a6f8-849c2153b2a1";
    let action = json!({"operationId":op,"type":"newTask","text":"Exact task"});
    assert_eq!(
        f.call(
            Method::POST,
            &format!("/v1/consumers/inbox/{id}/actions"),
            token(&f.consumer),
            Some(&action)
        )
        .await
        .status(),
        202
    );
    assert_eq!(
        f.call(Method::DELETE, PATH, token(&f.producer), None)
            .await
            .status(),
        204
    );
    let receipt: Value = f
        .call(
            Method::GET,
            &format!("/v1/consumers/inbox/{id}/actions/{op}"),
            token(&f.consumer),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(receipt["state"], "rejected");
    assert_eq!(receipt["reason"], "callbackDisabled");
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumers WHERE revoked_at_millis IS NOT NULL")
            .await,
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM inbox_clients WHERE revoked_at_millis IS NOT NULL")
            .await,
        0
    );
}
