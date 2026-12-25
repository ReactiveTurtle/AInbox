//! Actual HTTP extraction/authorization parity with only the narrow scenario ports.
#[path = "support/producer_actions.rs"]
mod support;
use ainbox::api::producer_actions;
use ainbox_application::producer_actions::ConnectionError as Error;
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use support::*;

struct Server {
    fixture: Fixture,
    base: String,
    client: Client,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start() -> Self {
        let fixture = Fixture::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = producer_actions::routes(fixture.clone(), fixture.clone(), fixture.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        Self {
            fixture,
            base,
            client,
            task,
        }
    }
    fn request(&self, method: Method) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{PATH}", self.base))
            .bearer_auth(token())
    }
}
async fn status(response: Response, expected: u16) -> Value {
    assert_eq!(response.status(), expected);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let text = response.text().await.unwrap();
    assert!(!text.contains(&"b".repeat(64)));
    if expected == 204 {
        assert!(text.is_empty());
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap()
    }
}

#[tokio::test]
async fn auth_rights_and_registration_precede_every_json_rejection() {
    let s = Server::start().await;
    for (payload, content_type, code) in [
        ("{".into(), Some("application/json"), 400),
        ("x".repeat(16 * 1024 + 1), Some("application/json"), 413),
        ("{}".into(), None, 415),
        ("{}".into(), Some("application/json"), 422),
    ] {
        for (error, rights, expected) in [
            (Some(Error::Unauthorized), (true, true), 401),
            (None, (false, true), 403),
            (None, (true, false), 403),
            (Some(Error::NotFound), (true, true), 404),
            (Some(Error::Unavailable), (true, true), 503),
            (None, (true, true), code),
        ] {
            {
                let mut f = s.fixture.state.lock().unwrap();
                f.calls.clear();
                f.rights = rights;
                f.auth_error = error.filter(|e| *e == Error::Unauthorized);
                f.profile_error = error.filter(|e| *e != Error::Unauthorized);
            }
            let mut r = s.request(Method::PUT).body(payload.clone());
            if let Some(t) = content_type {
                r = r.header("content-type", t);
            }
            let value = status(r.send().await.unwrap(), expected).await;
            if expected == code {
                assert_eq!(value, json!({"error":"invalid_callback_connection"}));
            }
            assert!(!s.fixture.calls().contains(&"binding"));
        }
    }
}

#[tokio::test]
async fn strict_browser_and_single_utf8_case_sensitive_bearer_policy() {
    let s = Server::start().await;
    for method in [Method::PUT, Method::DELETE] {
        for header in ["origin", "sec-fetch-site"] {
            status(
                s.request(method.clone())
                    .header(header, "")
                    .body("{")
                    .send()
                    .await
                    .unwrap(),
                403,
            )
            .await;
        }
        let url = format!("{}{PATH}", s.base);
        for auth in [
            None,
            Some("bearer x".to_owned()),
            Some("Bearer wrong".into()),
            Some(format!("Bearer  {}", token())),
            Some("Bearer ainbox_é".into()),
        ] {
            let mut r = s.client.request(method.clone(), &url).body("{");
            if let Some(auth) = auth {
                r = r.header("authorization", auth);
            }
            status(r.send().await.unwrap(), 401).await;
        }
        let auth = reqwest::header::HeaderValue::from_bytes(b"Bearer \xff").unwrap();
        status(
            s.client
                .request(method.clone(), &url)
                .header("authorization", auth)
                .send()
                .await
                .unwrap(),
            401,
        )
        .await;
        status(
            s.request(method)
                .header("authorization", format!("Bearer {}", token()))
                .send()
                .await
                .unwrap(),
            401,
        )
        .await;
    }
    assert!(s.fixture.calls().is_empty());
}

#[tokio::test]
async fn exact_dto_semantic_errors_and_idempotent_statuses_have_no_secret_projection() {
    let s = Server::start().await;
    let mut extra = body();
    extra["apiBaseUrl"] = json!("http://127.0.0.1:1/");
    let r = status(
        s.request(Method::PUT).json(&extra).send().await.unwrap(),
        422,
    )
    .await;
    assert_eq!(r, json!({"error":"invalid_callback_connection"}));
    for field in ["routeKey", "token"] {
        let mut b = body();
        b[field] = json!("A".repeat(64));
        let r = status(s.request(Method::PUT).json(&b).send().await.unwrap(), 400).await;
        assert_eq!(
            r,
            json!({"error":"Callback scope/key must be 256-bit lowercase hex"})
        );
    }
    assert!(!s.fixture.calls().contains(&"binding"));
    s.fixture.state.lock().unwrap().callback_error = true;
    let r = status(
        s.request(Method::PUT).json(&body()).send().await.unwrap(),
        400,
    )
    .await;
    assert_eq!(
        r,
        json!({"error":"Callback requires an explicit IPv4 loopback HTTP root"})
    );
    s.fixture.state.lock().unwrap().callback_error = false;
    for _ in 0..2 {
        status(
            s.request(Method::PUT).json(&body()).send().await.unwrap(),
            204,
        )
        .await;
    }
    assert_eq!(s.fixture.state.lock().unwrap().writes, 1);
    let mut changed = body();
    changed["token"] = json!("c".repeat(64));
    status(
        s.request(Method::PUT).json(&changed).send().await.unwrap(),
        409,
    )
    .await;
    for _ in 0..2 {
        status(s.request(Method::DELETE).send().await.unwrap(), 204).await;
    }
    status(
        s.request(Method::PUT).json(&body()).send().await.unwrap(),
        409,
    )
    .await;
}

#[tokio::test]
async fn mounting_adds_neither_get_nor_legacy_alias() {
    let s = Server::start().await;
    assert_eq!(s.request(Method::GET).send().await.unwrap().status(), 405);
    assert_eq!(
        s.client
            .put(format!(
                "{}/v1/integrations/current/action-connection",
                s.base
            ))
            .bearer_auth(token())
            .json(&body())
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert!(s.fixture.calls().is_empty());
}

async fn sqlite_server() -> (Server, ainbox::sqlite::SqliteInbox, std::path::PathBuf) {
    use ainbox::{
        service::{InboxService, http},
        sqlite::SqliteInbox,
    };
    let folder = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/callback-tests")
        .join(ainbox::service::generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("disable.sqlite3");
    let db = SqliteInbox::open(&path).await.unwrap();
    let fixture = Fixture::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = http::core_router(InboxService::new(db.clone())).merge(
        ainbox::service::producer_actions::routes(
            InboxService::new(db.clone()),
            fixture.clone(),
            base.clone(),
        )
        .unwrap(),
    );
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    (
        Server {
            fixture,
            base,
            client,
            task,
        },
        db,
        path,
    )
}

async fn registered(s: &Server, role: &str, name: &str) -> Value {
    s.client
        .post(format!("{}/v1/{role}", s.base))
        .json(&json!({"name":name,"apiBaseUrl":"http://127.0.0.1:6222/"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn seed_disable_jobs(db: &rusqlite::Connection, own: i64, other: i64, client: i64) {
    for (id, publisher, state, started) in [
        (1_i64, own, "pending", None),
        (2, own, "dispatching", Some(1_i64)),
        (3, own, "unknown", Some(1)),
        (4, other, "pending", None),
    ] {
        db.execute("INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis) VALUES(?1,?2,?3,'History','Exact text',1)",rusqlite::params![id,publisher,id.to_string()]).unwrap();
        db.execute("INSERT INTO consumer_actions(client_id,operation_id,notification_id,dispatch_id,payload,state,created_at_millis) VALUES(?1,?2,?3,?2,'{\"type\":\"newTask\",\"text\":\"task\"}',?4,1)",rusqlite::params![client,id.to_string(),id,state]).unwrap();
        db.execute("INSERT INTO consumer_action_outbox(dispatch_id,created_at_millis,started_at_millis) VALUES(?1,1,?2)",rusqlite::params![id.to_string(),started]).unwrap();
    }
}

fn history(probe: &rusqlite::Connection) -> Vec<(i64, String)> {
    probe
        .prepare("SELECT id,message FROM notifications ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn assert_retained_jobs_and_history(
    probe: &rusqlite::Connection,
    original_history: &[(i64, String)],
) {
    let states: Vec<(i64, String, Option<String>)> = probe
        .prepare(
            "SELECT notification_id,state,reason FROM consumer_actions ORDER BY notification_id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        states,
        vec![
            (1, "rejected".into(), Some("callbackDisabled".into())),
            (2, "dispatching".into(), None),
            (3, "unknown".into(), None),
            (4, "pending".into(), None)
        ]
    );
    let jobs: Vec<String> = probe
        .prepare("SELECT dispatch_id FROM consumer_action_outbox ORDER BY dispatch_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(jobs, ["2", "3", "4"]);
    assert_eq!(history(probe), original_history);
    assert_eq!(
        probe
            .query_row(
                "SELECT count(*) FROM notifications WHERE read_at_millis IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

async fn assert_live_roles_and_read(s: &Server, own_token: &str, consumer: &Value) {
    for (role, key) in [
        ("producers", own_token),
        ("consumers", consumer["token"].as_str().unwrap()),
    ] {
        assert_eq!(
            s.client
                .get(format!("{}/v1/{role}/current", s.base))
                .bearer_auth(key)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
    }
    let feed: Value = s
        .client
        .get(format!("{}/v1/consumers/inbox", s.base))
        .bearer_auth(consumer["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(feed["items"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn sqlite_disable_retains_started_uncertainty_history_grants_and_other_source() {
    use ainbox::{consumers::InboxGrant, service::consumer_admin::ConsumerAdminRepository};
    let (mut s, db, path) = sqlite_server().await;
    let own = registered(&s, "producers", "Own").await;
    let other = registered(&s, "producers", "Other").await;
    // Consumer registration has its own DTO and authority, not Producer registration fields.
    let consumer: Value = s
        .client
        .post(format!("{}/v1/consumers", s.base))
        .json(&json!({"name":"Reader"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let own_token = own["token"].as_str().unwrap();
    let url = format!("{}{PATH}", s.base);
    status(
        s.client
            .put(&url)
            .bearer_auth(own_token)
            .json(&body())
            .send()
            .await
            .unwrap(),
        204,
    )
    .await;
    let inboxes = db.grantable_inboxes().await.unwrap();
    let own_inbox = inboxes
        .iter()
        .find(|i| {
            i.sources
                .iter()
                .any(|source| source.id == own["id"].as_i64().unwrap())
        })
        .unwrap()
        .inbox
        .clone();
    db.admin_replace_inbox_grants(
        consumer["id"].as_i64().unwrap(),
        &[InboxGrant {
            inbox: own_inbox,
            can_create_task: true,
            ..Default::default()
        }],
    )
    .await
    .unwrap();
    let probe = rusqlite::Connection::open(&path).unwrap();
    seed_disable_jobs(
        &probe,
        own["id"].as_i64().unwrap(),
        other["id"].as_i64().unwrap(),
        consumer["id"].as_i64().unwrap(),
    );
    let original_history = history(&probe);
    for _ in 0..2 {
        status(
            s.client
                .delete(&url)
                .bearer_auth(own_token)
                .send()
                .await
                .unwrap(),
            204,
        )
        .await;
    }
    assert_retained_jobs_and_history(&probe, &original_history);
    assert_live_roles_and_read(&s, own_token, &consumer).await;
    assert_eq!(s.fixture.state.lock().unwrap().writes, 1);
    drop(probe);
    s.task.abort();
    let _ = (&mut s.task).await;
    db.close().await;
}
