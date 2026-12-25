//! Actual HTTP/SQLite source-neutral project snapshot; no working/native/Bot changes.
use ainbox::{
    consumers::InboxGrant,
    service::{InboxService, generate_token, http},
    sqlite::SqliteInbox,
};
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
    client: reqwest::Client,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/project-context-tests")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("core.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, server) = Self::serve(db.clone()).await;
        Self {
            db,
            path,
            base,
            server,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap(),
        }
    }
    async fn serve(db: SqliteInbox) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        (
            base,
            tokio::spawn(async move {
                axum::serve(listener, http::core_router(InboxService::new(db)))
                    .await
                    .unwrap();
            }),
        )
    }
    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        token: &str,
        body: Option<&Value>,
        status: u16,
    ) -> Value {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), status);
        if status == 422 {
            Value::String(response.text().await.unwrap())
        } else {
            response.json().await.unwrap()
        }
    }
    async fn post(&self, path: &str, token: &str, body: &Value, status: u16) -> Value {
        self.call(reqwest::Method::POST, path, token, Some(body), status)
            .await
    }
    async fn source_and_reader(&self) -> (String, String) {
        let source = self
            .post(
                "/v1/producers",
                "",
                &json!({"name":"OpenCode","apiBaseUrl":"http://127.0.0.1:1/provider/"}),
                201,
            )
            .await;
        let probe = native::open(&self.path, true).await;
        let inbox = native::scalar::<String>(
            &probe,
            "SELECT inbox FROM consumers WHERE id=?1",
            vec![source["id"].as_i64().unwrap().into()],
        )
        .await
        .unwrap();
        probe.close().await.unwrap();
        let reader = self
            .db
            .admin_create_inbox_client(
                "Viewer",
                &[InboxGrant {
                    inbox,
                    can_mark_read: true,
                    ..Default::default()
                }],
            )
            .await
            .unwrap();
        (source["token"].as_str().unwrap().into(), reader.token)
    }
    async fn feed(&self, token: &str) -> Value {
        self.call(
            reqwest::Method::GET,
            "/v1/consumers/inbox?includeInactive=true",
            token,
            None,
            200,
        )
        .await
    }
    async fn restart(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.db.close().await;
        self.db = SqliteInbox::open(&self.path).await.unwrap();
        (self.base, self.server) = Self::serve(self.db.clone()).await;
    }
}
fn event() -> Value {
    json!({"externalId":"same-question","state":"active","title":"Question","message":"Exact explanation",
    "sourceRef":{"projectId":"project_a","sessionId":"ses_a","requestId":"frm_a"},"sessionTitle":"A session",
    "projectContext":{"title":"AInbox <b>literal</b>","iconText":"📁"},
    "question":{"fields":[{"key":"note","title":"Comment","type":"text","required":false}]}})
}

#[tokio::test]
async fn project_context_is_exact_immutable_grant_scoped_and_survives_restart_and_retirement() {
    let mut f = Fixture::new().await;
    let (source_a, reader_a) = f.source_and_reader().await;
    let (source_b, reader_b) = f.source_and_reader().await;
    let a = event();
    let mut b = event();
    b["sourceRef"] = json!({"projectId":"project_b","sessionId":"ses_b","requestId":"frm_b"});
    b["projectContext"] = json!({"title":"Other project","iconText":"🧰"});
    for (token, event) in [(&source_a, &a), (&source_b, &b)] {
        f.post("/v1/producers/current/events", token, event, 201)
            .await;
    }
    let before_a = f.feed(&reader_a).await;
    let before_b = f.feed(&reader_b).await;
    for (page, original) in [(&before_a, &a), (&before_b, &b)] {
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            page["items"][0]["projectContext"],
            original["projectContext"]
        );
        assert_eq!(page["items"][0]["sourceRef"], original["sourceRef"]);
        assert!(page["items"][0]["readAtMillis"].is_null());
    }
    f.restart().await;
    assert_eq!(f.feed(&reader_a).await, before_a);
    assert_eq!(f.feed(&reader_b).await, before_b);
    let replay = f
        .post("/v1/integrations/current/events", &source_a, &a, 200)
        .await;
    assert_eq!(replay["changed"], false);
    for context in [
        Value::Null,
        json!({"title":"Renamed","iconText":"📁"}),
        json!({"title":a["projectContext"]["title"],"iconText":"🧰"}),
    ] {
        let mut changed = a.clone();
        changed["projectContext"] = context;
        f.post("/v1/producers/current/events", &source_a, &changed, 409)
            .await;
    }
    f.post(
        "/v1/producers/current/events",
        &source_a,
        &json!({"externalId":"same-question","state":"obsolete","reason":"answeredElsewhere"}),
        200,
    )
    .await;
    let history = f.feed(&reader_a).await;
    assert_eq!(history["items"][0]["state"], "inactive");
    assert_eq!(history["items"][0]["projectContext"], a["projectContext"]);
    assert_eq!(f.feed(&reader_b).await, before_b);
    f.db.close().await;
}

#[tokio::test]
async fn old_snapshots_stay_absent_and_late_active_never_revives_or_delivers_a_retired_item() {
    let f = Fixture::new().await;
    let (source, reader) = f.source_and_reader().await;
    let mut old = event();
    old.as_object_mut().unwrap().remove("projectContext");
    f.post("/v1/producers/current/events", &source, &old, 201)
        .await;
    assert!(
        f.feed(&reader).await["items"][0]
            .get("projectContext")
            .is_none()
    );
    f.post("/v1/producers/current/events", &source, &event(), 409)
        .await;
    f.post(
        "/v1/producers/current/events",
        &source,
        &json!({"externalId":"late","state":"obsolete","reason":"sourceClosed"}),
        201,
    )
    .await;
    let mut late = event();
    late["externalId"] = "late".into();
    let response = f
        .post("/v1/producers/current/events", &source, &late, 200)
        .await;
    assert_eq!(response["state"], "obsolete");
    let page = f.feed(&reader).await;
    let late = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["state"] == "inactive")
        .unwrap();
    assert_eq!(late["projectContext"], event()["projectContext"]);
    let probe = native::open(&f.path, true).await;
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM notification_outbox", vec![])
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM consumer_actions", vec![])
            .await
            .unwrap(),
        0
    );
    probe.close().await.unwrap();
    f.db.close().await;
}

#[tokio::test]
async fn project_context_validation_requires_bound_project_and_bounded_plain_text() {
    let f = Fixture::new().await;
    let (source, _) = f.source_and_reader().await;
    for (context, status) in [
        (json!({"title":""}), 400),
        (json!({"title":"\nHidden"}), 400),
        (json!({"title":"x".repeat(241)}), 400),
        (json!({"title":"A","iconText":""}), 400),
        (json!({"title":"A","iconText":"📁".repeat(17)}), 400),
        (json!({"title":"A","url":"https://invalid.test"}), 422),
        (json!([]), 422),
    ] {
        let mut bad = event();
        bad["projectContext"] = context;
        f.post("/v1/producers/current/events", &source, &bad, status)
            .await;
    }
    let mut missing = event();
    missing["sourceRef"]
        .as_object_mut()
        .unwrap()
        .remove("projectId");
    f.post("/v1/producers/current/events", &source, &missing, 400)
        .await;
    let mut no_icon = event();
    no_icon["projectContext"] = json!({"title":"Exact project"});
    f.post("/v1/producers/current/events", &source, &no_icon, 201)
        .await;
    f.db.close().await;
}
