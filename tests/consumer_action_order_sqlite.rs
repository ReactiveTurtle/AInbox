//! Additional real HTTP/SQLite ordering proof for an already admitted operation.
use ainbox::{
    consumers::InboxGrant,
    service::{InboxService, consumer_admin::ConsumerAdminRepository, generate_token, http},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::path::PathBuf;
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

const OP: &str = "01234567-89ab-4cde-8f01-23456789abcd";
struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    task: tokio::task::JoinHandle<()>,
    client: Client,
    reader: Value,
    inbox: String,
    id: i64,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/action-tests")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("core.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = http::core_router(InboxService::new(db.clone()));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::new();
        let producer: Value = client
            .post(format!("{base}/v1/producers"))
            .json(&json!({"name":"Action order fixture","apiBaseUrl":"http://127.0.0.1:1/"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let reader: Value = client
            .post(format!("{base}/v1/consumers"))
            .json(&json!({"name":"Action order reader"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let inbox = db
            .grantable_inboxes()
            .await
            .unwrap()
            .into_iter()
            .find(|i| {
                i.sources
                    .iter()
                    .any(|s| Some(s.id) == producer["id"].as_i64())
            })
            .unwrap()
            .inbox;
        let probe = native::open(&path, false).await;
        native::batch(&probe,&format!("INSERT INTO producer_action_connections(publisher_id,route_key,credential_ref,key_hash) VALUES({},'{}','fixture-only',zeroblob(32))",producer["id"],"a".repeat(64))).await.unwrap();
        probe.close().await.unwrap();
        let event = json!({"externalId":"order","state":"active","title":"Complete","message":"Exact result","completion":{},"sourceRef":{"sessionId":"ses_fixture","messageId":"msg_fixture"}});
        client
            .post(format!("{base}/v1/producers/current/events"))
            .bearer_auth(producer["token"].as_str().unwrap())
            .json(&event)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let probe = native::open(&path, true).await;
        let id = native::scalar(
            &probe,
            "SELECT id FROM notifications WHERE external_id='order'",
            vec![],
        )
        .await
        .unwrap();
        probe.close().await.unwrap();
        Self {
            db,
            path,
            base,
            task,
            client,
            reader,
            inbox,
            id,
        }
    }
    async fn grants(&self, action: bool) {
        self.db
            .admin_replace_inbox_grants(
                self.reader["id"].as_i64().unwrap(),
                &[InboxGrant {
                    inbox: self.inbox.clone(),
                    can_create_task: action,
                    ..InboxGrant::default()
                }],
            )
            .await
            .unwrap();
    }
    async fn post(&self, id: i64, token: &str, body: &Value) -> Response {
        let response = self
            .client
            .post(format!("{}/v1/consumers/inbox/{id}/actions", self.base))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    fn token(&self) -> &str {
        self.reader["token"].as_str().unwrap()
    }
    async fn counts(&self) -> (i64, i64) {
        let probe = native::open(&self.path, true).await;
        let actions = native::scalar(&probe, "SELECT count(*) FROM consumer_actions", vec![])
            .await
            .unwrap();
        let outbox = native::scalar(
            &probe,
            "SELECT count(*) FROM consumer_action_outbox",
            vec![],
        )
        .await
        .unwrap();
        probe.close().await.unwrap();
        (actions, outbox)
    }
}

#[tokio::test]
async fn invalid_draft_on_existing_operation_precedes_grant_repeat_but_not_auth_or_entry() {
    let f = Fixture::new().await;
    f.grants(true).await;
    let valid = json!({"type":"newTask","operationId":OP,"text":" exact\n😀 "});
    assert_eq!(f.post(f.id, f.token(), &valid).await.status(), 202);
    assert_eq!(f.post(f.id, f.token(), &valid).await.status(), 200);
    assert_eq!(f.counts().await, (1, 1));
    let invalid = json!({"type":"newTask","operationId":OP,"text":" \n "});
    let response = f.post(f.id, f.token(), &invalid).await;
    assert_eq!(response.status(), 400);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"],
        "newTask requires nonblank text without NUL, at most 1 MiB"
    );
    f.grants(false).await;
    assert_eq!(f.post(f.id, f.token(), &invalid).await.status(), 400);
    assert_eq!(f.post(f.id, f.token(), &valid).await.status(), 403);
    assert_eq!(f.post(0, f.token(), &invalid).await.status(), 404);
    let unknown = generate_token().unwrap();
    assert_eq!(f.post(0, &unknown, &invalid).await.status(), 401);
    let receipt = f
        .client
        .get(format!(
            "{}/v1/consumers/inbox/{}/actions/{OP}",
            f.base, f.id
        ))
        .bearer_auth(f.token())
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), 200);
    assert_eq!(
        receipt.json::<Value>().await.unwrap(),
        json!({"operationId":OP,"state":"rejected","reason":"accessRevoked"})
    );
    assert_eq!(f.counts().await, (1, 0));
}
