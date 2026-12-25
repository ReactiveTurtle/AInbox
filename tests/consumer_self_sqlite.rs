//! Disposable actual HTTP/SQLite self-management, including rollback and exact key binding.
use ainbox::{
    consumers::InboxGrant,
    service::{InboxService, consumers::ConsumerRepository, generate_token, http, token_hash},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use std::path::PathBuf;
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    server: tokio::task::JoinHandle<()>,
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
impl Fixture {
    async fn new() -> Self {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/consumer-self")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("self.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, server) = serve(db.clone()).await;
        Self {
            db,
            path,
            base,
            server,
        }
    }
    async fn call(&self, method: Method, path: &str, token: &str, body: Option<Value>) -> Response {
        let mut request = Client::new()
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    async fn current(&self, token: &str) -> Value {
        self.call(Method::GET, "/v1/consumers/current", token, None)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    async fn restart(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.db.close().await;
        self.db = SqliteInbox::open(&self.path).await.unwrap();
        (self.base, self.server) = serve(self.db.clone()).await;
    }
}

#[tokio::test]
async fn exact_mixed_case_credential_and_projection_survive_restart() {
    let mut f = Fixture::new().await;
    let created = f.db.admin_create_inbox_client("Client", &[]).await.unwrap();
    let token = format!("ainbox_{}", "aB".repeat(32));
    let probe = native::open(&f.path, false).await;
    native::execute(
        &probe,
        "UPDATE inbox_clients SET key_hash=?1 WHERE id=?2",
        vec![token_hash(&token).into(), created.id.into()],
    )
    .await
    .unwrap();
    let info = f.current(&token).await;
    assert_eq!(info["id"], created.id);
    assert_eq!(info.as_object().unwrap().len(), 5);
    assert_eq!(info["grants"], json!([]));
    assert!(info["revokedAtMillis"].is_null());
    // Both grammars accept mixed/upper hex; only exact hashed bytes identify the owner.
    assert!(
        InboxService::new(f.db.clone())
            .authenticate_inbox_client(&token)
            .await
            .is_ok()
    );
    for changed in [token.to_lowercase(), format!(" {token}"), created.token] {
        assert_eq!(
            f.call(Method::GET, "/v1/consumers/current", &changed, None)
                .await
                .status(),
            401
        );
    }
    native::execute(&probe, "CREATE TRIGGER self_read_failure BEFORE UPDATE ON inbox_clients BEGIN SELECT RAISE(ABORT,'fixture'); END", vec![]).await.unwrap();
    let response = f
        .call(Method::DELETE, "/v1/consumers/current", &token, None)
        .await;
    assert_eq!(response.status(), 503);
    assert_eq!(
        f.current(&token).await,
        info,
        "failed revoke must roll back"
    );
    native::execute(&probe, "DROP TRIGGER self_read_failure", vec![])
        .await
        .unwrap();
    probe.close().await.unwrap();
    f.restart().await;
    assert_eq!(f.current(&token).await, info);
    assert_eq!(
        f.call(Method::DELETE, "/v1/consumers/current", &token, None)
            .await
            .status(),
        204
    );
    f.restart().await;
    assert_eq!(
        f.call(Method::GET, "/v1/consumers/current", &token, None)
            .await
            .status(),
        401
    );
}

#[tokio::test]
async fn actual_sqlite_profile_keeps_grant_order_false_omissions_and_storage_failure() {
    let f = Fixture::new().await;
    let probe = native::open(&f.path, false).await;
    // Fixture-only sources supply valid grant inboxes; no production tables are accessed.
    native::execute(&probe, "INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES('a','a',?1,1,1),('z','z',?2,1,1)", vec![token_hash("fixture-a").into(), token_hash("fixture-z").into()]).await.unwrap();
    let created =
        f.db.admin_create_inbox_client(
            "Client",
            &[
                InboxGrant {
                    inbox: "z".into(),
                    can_mark_read: true,
                    can_create_task: true,
                    can_answer_questions: true,
                },
                InboxGrant {
                    inbox: "a".into(),
                    ..InboxGrant::default()
                },
            ],
        )
        .await
        .unwrap();
    let expected = serde_json::to_value(
        f.db.inbox_client_info(&ainbox::consumers::InboxClient { id: created.id })
            .await
            .unwrap(),
    )
    .unwrap();
    let current = f.current(&created.token).await;
    assert_eq!(
        current, expected,
        "new Application path must preserve legacy projection"
    );
    assert_eq!(
        current["grants"],
        json!([
            {"inbox":"a","canMarkRead":false},
            {"inbox":"z","canMarkRead":true,"canCreateTask":true,"canAnswerQuestions":true}
        ])
    );
    native::execute(
        &probe,
        "ALTER TABLE inbox_client_grants RENAME TO fixture_missing_grants",
        vec![],
    )
    .await
    .unwrap();
    assert_eq!(
        f.call(Method::GET, "/v1/consumers/current", &created.token, None)
            .await
            .status(),
        503
    );
    native::execute(
        &probe,
        "ALTER TABLE fixture_missing_grants RENAME TO inbox_client_grants",
        vec![],
    )
    .await
    .unwrap();
    assert_eq!(f.current(&created.token).await, current);
    probe.close().await.unwrap();
}

#[tokio::test]
async fn self_revoke_atomically_cancels_only_own_pending_and_keeps_history_and_started_work() {
    let mut f = Fixture::new().await;
    let own = f.db.admin_create_inbox_client("own", &[]).await.unwrap();
    let other = f.db.admin_create_inbox_client("other", &[]).await.unwrap();
    let probe = native::open(&f.path, false).await;
    seed_action_states(&probe, own.id, other.id).await;
    // Fail after the key UPDATE, inside cancellation: both mutations must roll back.
    native::batch(&probe, "CREATE TRIGGER self_cancel_failure BEFORE UPDATE ON consumer_actions BEGIN SELECT RAISE(ABORT,'fixture-cancel'); END;").await.unwrap();
    assert_eq!(
        f.call(Method::DELETE, "/v1/consumers/current", &own.token, None)
            .await
            .status(),
        503
    );
    assert_eq!(f.current(&own.token).await["id"], own.id);
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM consumer_actions WHERE state='pending'",
            vec![]
        )
        .await
        .unwrap(),
        2
    );
    native::batch(&probe, "DROP TRIGGER self_cancel_failure;")
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::DELETE, "/v1/consumers/current", &own.token, None)
            .await
            .status(),
        204
    );
    let states: String = native::scalar(&probe, "SELECT group_concat(state,',') FROM (SELECT state FROM consumer_actions ORDER BY dispatch_id)", vec![]).await.unwrap();
    assert_eq!(states, "rejected,dispatching,unknown,pending");
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM consumer_action_outbox",
            vec![]
        )
        .await
        .unwrap(),
        3
    );
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM notifications WHERE message='Exact history'",
            vec![]
        )
        .await
        .unwrap(),
        4
    );
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT count(*) FROM consumers WHERE revoked_at_millis IS NULL",
            vec![]
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(f.current(&other.token).await["id"], other.id);
    probe.close().await.unwrap();
    f.restart().await;
    assert_eq!(
        f.call(Method::GET, "/v1/consumers/current", &own.token, None)
            .await
            .status(),
        401
    );
    assert_eq!(f.current(&other.token).await["id"], other.id);
}

async fn seed_action_states(probe: &tokio_rusqlite::Connection, own: i64, other: i64) {
    native::execute(probe, "INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES('source','source',?1,1,1)", vec![token_hash("fixture-source").into()]).await.unwrap();
    let source: i64 = native::scalar(
        probe,
        "SELECT id FROM consumers WHERE inbox='source'",
        vec![],
    )
    .await
    .unwrap();
    for (index, client, state, started) in [
        (1_i64, own, "pending", None),
        (2, own, "dispatching", Some(1_i64)),
        (3, own, "unknown", Some(1)),
        (4, other, "pending", None),
    ] {
        native::execute(probe, "INSERT INTO notifications(publisher_id,external_id,title,message,created_at_millis) VALUES(?1,?2,'Title','Exact history',1)", vec![source.into(), index.to_string().into()]).await.unwrap();
        let notification: i64 = native::scalar(
            probe,
            "SELECT id FROM notifications WHERE external_id=?1",
            vec![index.to_string().into()],
        )
        .await
        .unwrap();
        native::execute(probe, "INSERT INTO consumer_actions(client_id,operation_id,notification_id,dispatch_id,payload,state,created_at_millis) VALUES(?1,?2,?3,?2,'{\"type\":\"newTask\",\"text\":\"task\"}',?4,1)", vec![client.into(), index.to_string().into(), notification.into(), state.to_owned().into()]).await.unwrap();
        native::execute(probe, "INSERT INTO consumer_action_outbox(dispatch_id,created_at_millis,started_at_millis) VALUES(?1,1,?2)", vec![index.to_string().into(), started.map_or(rusqlite::types::Value::Null, Into::into)]).await.unwrap();
    }
}
