//! Separate role registration with real loopback HTTP and disposable SQLite only.
use std::path::PathBuf;

use ainbox::{
    consumers::{InboxClient, InboxGrant},
    service::{
        InboxService, ServiceError, consumer_admin::ConsumerAdminRepository,
        consumers::ConsumerRepository, generate_token, http, token_hash,
    },
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};

#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    task: tokio::task::JoinHandle<()>,
    client: Client,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/role-registration")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("roles.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, task) = serve(db.clone(), true).await;
        Self {
            db,
            path,
            base,
            task,
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap(),
        }
    }
    async fn call(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Response {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    async fn register(&self, role: &str) -> Value {
        let body = if role == "producers" {
            json!({"name":"Одно имя 😀","apiBaseUrl":"http://127.0.0.1:1/provider/"})
        } else {
            json!({"name":"Одно имя 😀"})
        };
        let response = self
            .call(Method::POST, &format!("/v1/{role}"), None, Some(body))
            .await;
        assert_eq!(response.status(), 201);
        let value: Value = response.json().await.unwrap();
        assert_eq!(value.as_object().unwrap().len(), 2);
        value
    }
    async fn stop(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
        self.db.close().await;
    }
    async fn restart(&mut self) {
        self.stop().await;
        self.db = SqliteInbox::open(&self.path).await.unwrap();
        (self.base, self.task) = serve(self.db.clone(), true).await;
    }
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
fn token(registration: &Value) -> &str {
    registration["token"].as_str().unwrap()
}

#[tokio::test]
async fn self_registration_is_live_but_ungranted_hashed_separate_and_restart_safe() {
    let mut f = Fixture::new().await;
    let producer = f.register("producers").await;
    let consumer = f.register("consumers").await;
    let another = f.register("consumers").await;
    assert_eq!(
        producer["id"], consumer["id"],
        "Same numeric IDs must not conflate roles"
    );
    assert_ne!(consumer["id"], another["id"]);
    assert!(token(&consumer) != token(&another));
    assert!(token(&consumer) != token(&producer));
    assert_eq!(token(&consumer).len(), 71);
    assert!(token(&consumer).starts_with("ainbox_"));
    let current: Value = f
        .call(
            Method::GET,
            "/v1/consumers/current",
            Some(token(&consumer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(current["id"], consumer["id"]);
    assert_eq!(current["name"], "Одно имя 😀");
    assert_eq!(current["grants"], json!([]));
    assert!(current["createdAtMillis"].as_i64().unwrap() > 0);
    assert!(current["revokedAtMillis"].is_null());
    assert_eq!(current.as_object().unwrap().len(), 5);
    for path in ["/v1/consumers/inbox", "/v1/consumer/inbox"] {
        assert_eq!(
            f.call(Method::GET, path, Some(token(&consumer)), None)
                .await
                .status(),
            403
        );
    }
    let probe = native::open(&f.path, false).await;
    assert!(
        native::scalar::<Vec<u8>>(
            &probe,
            "SELECT key_hash FROM inbox_clients WHERE id=?1",
            vec![consumer["id"].as_i64().unwrap().into()]
        )
        .await
        .unwrap()
            == token_hash(token(&consumer))
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM inbox_client_grants", vec![])
            .await
            .unwrap(),
        0
    );
    probe.close().await.unwrap();
    let registrations = f.db.list_inbox_clients().await.unwrap();
    assert_eq!(registrations.len(), 2);
    f.restart().await;
    let reopened: Value = f
        .call(
            Method::GET,
            "/v1/consumers/current",
            Some(token(&consumer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reopened, current);
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/producers/current",
            Some(token(&producer)),
            None
        )
        .await
        .status(),
        200
    );
    f.stop().await;
}

#[tokio::test]
async fn role_tokens_grants_aliases_and_self_revocation_cannot_cross_boundaries() {
    let mut f = Fixture::new().await;
    let producer = f.register("producers").await;
    let consumer = f.register("consumers").await;
    let other = f.register("consumers").await;
    for (method, path, key, body) in [
        (Method::GET, "/v1/producers/current", token(&consumer), None),
        (
            Method::DELETE,
            "/v1/producers/current",
            token(&consumer),
            None,
        ),
        (
            Method::GET,
            "/v1/integrations/current",
            token(&consumer),
            None,
        ),
        (
            Method::POST,
            "/v1/producers/current/events",
            token(&consumer),
            Some(json!({"externalId":"forged","state":"obsolete","reason":"sourceClosed"})),
        ),
        (Method::GET, "/v1/consumers/current", token(&producer), None),
        (
            Method::DELETE,
            "/v1/consumers/current",
            token(&producer),
            None,
        ),
        (Method::GET, "/v1/consumers/inbox", token(&producer), None),
    ] {
        assert_eq!(f.call(method, path, Some(key), body).await.status(), 401);
    }
    for path in ["/v1/consumers/current", "/v1/producers/current"] {
        assert_eq!(f.call(Method::GET, path, None, None).await.status(), 401);
    }
    let producer_info: Value = f
        .call(
            Method::GET,
            "/v1/producers/current",
            Some(token(&producer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let legacy_info: Value = f
        .call(
            Method::GET,
            "/v1/integrations/current",
            Some(token(&producer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(producer_info, legacy_info);
    let event = json!({"externalId":"canonical-event","state":"active","title":"Done","message":"Exact body","sourceRef":{"sessionId":"ses_fixture","messageId":"msg_fixture"}});
    let receipt: Value = f
        .call(
            Method::POST,
            "/v1/producers/current/events",
            Some(token(&producer)),
            Some(event.clone()),
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let replay: Value = f
        .call(
            Method::POST,
            "/v1/integrations/current/events",
            Some(token(&producer)),
            Some(event),
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(receipt["externalId"], "canonical-event");
    assert_eq!(replay["externalId"], receipt["externalId"]);
    assert_eq!(receipt["state"], "active");
    assert_eq!(receipt["changed"], true);
    assert_eq!(replay["changed"], false);
    let probe = native::open(&f.path, false).await;
    let inbox: String = native::scalar(
        &probe,
        "SELECT inbox FROM consumers WHERE id=?1",
        vec![producer["id"].as_i64().unwrap().into()],
    )
    .await
    .unwrap();
    probe.close().await.unwrap();
    f.db.admin_replace_inbox_grants(
        consumer["id"].as_i64().unwrap(),
        &[InboxGrant {
            inbox,
            can_mark_read: true,
            ..InboxGrant::default()
        }],
    )
    .await
    .unwrap();
    let page: Value = f
        .call(
            Method::GET,
            "/v1/consumers/inbox",
            Some(token(&consumer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert!(page["items"][0]["readAtMillis"].is_null());
    let id = page["items"][0]["id"].as_i64().unwrap();
    let read: Value = f
        .call(
            Method::PUT,
            &format!("/v1/consumers/inbox/{id}/read"),
            Some(token(&consumer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let legacy_read: Value = f
        .call(
            Method::PUT,
            &format!("/v1/consumer/inbox/{id}/read"),
            Some(token(&consumer)),
            None,
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(read["readAtMillis"], legacy_read["readAtMillis"]);
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/consumers/inbox",
            Some(token(&other)),
            None
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        f.call(
            Method::DELETE,
            "/v1/consumers/current",
            Some(token(&consumer)),
            None
        )
        .await
        .status(),
        204
    );
    for path in [
        "/v1/consumers/current",
        "/v1/consumers/inbox",
        "/v1/consumer/inbox",
    ] {
        assert_eq!(
            f.call(Method::GET, path, Some(token(&consumer)), None)
                .await
                .status(),
            401
        );
    }
    let cached = InboxClient {
        id: consumer["id"].as_i64().unwrap(),
    };
    assert!(matches!(
        f.db.inbox_client_info(&cached).await,
        Err(ServiceError::Unauthorized)
    ));
    assert!(matches!(
        f.db.revoke_own_inbox_client(&cached).await,
        Err(ServiceError::Unauthorized)
    ));
    assert_eq!(
        f.call(
            Method::DELETE,
            "/v1/consumers/current",
            Some(token(&consumer)),
            None
        )
        .await
        .status(),
        401
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/consumers/current",
            Some(token(&other)),
            None
        )
        .await
        .status(),
        200
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/producers/current",
            Some(token(&producer)),
            None
        )
        .await
        .status(),
        200
    );
    assert_eq!(
        f.call(
            Method::DELETE,
            "/v1/producers/current",
            Some(token(&producer)),
            None
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/integrations/current",
            Some(token(&producer)),
            None
        )
        .await
        .status(),
        401
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/consumers/current",
            Some(token(&other)),
            None
        )
        .await
        .status(),
        200
    );
    f.restart().await;
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/consumers/current",
            Some(token(&consumer)),
            None
        )
        .await
        .status(),
        401
    );
    assert_eq!(
        f.call(
            Method::GET,
            "/v1/producers/current",
            Some(token(&producer)),
            None
        )
        .await
        .status(),
        401
    );
    let registrations = f.db.list_inbox_clients().await.unwrap();
    assert_eq!(registrations.len(), 2);
    assert!(
        registrations
            .iter()
            .find(|row| row.id == consumer["id"].as_i64().unwrap())
            .unwrap()
            .revoked_at_millis
            .is_some()
    );
    f.stop().await;
}

#[tokio::test]
async fn registration_rejects_browser_escalation_and_rolls_back_storage_failures() {
    let mut f = Fixture::new().await;
    for (header, value) in [
        ("Origin", "http://other.invalid"),
        ("Sec-Fetch-Site", "same-origin"),
    ] {
        assert_eq!(
            f.client
                .post(format!("{}/v1/consumers", f.base))
                .header(header, value)
                .json(&json!({"name":"Client"}))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    for extra in ["grants", "permissions", "inbox", "id", "apiBaseUrl", "role"] {
        let mut body = json!({"name":"Client"});
        body[extra] = json!([]);
        assert_eq!(
            f.call(Method::POST, "/v1/consumers", None, Some(body))
                .await
                .status(),
            422
        );
    }
    for name in [" ".to_owned(), "bad\nname".to_owned(), "x".repeat(121)] {
        assert_eq!(
            f.call(
                Method::POST,
                "/v1/consumers",
                None,
                Some(json!({"name":name}))
            )
            .await
            .status(),
            400
        );
    }
    assert_eq!(
        f.call(
            Method::POST,
            "/v1/consumers",
            None,
            Some(json!({"name":"x".repeat(20000)}))
        )
        .await
        .status(),
        413
    );
    assert_eq!(
        f.call(
            Method::POST,
            "/v1/producers",
            None,
            Some(json!({"name":"No provider"}))
        )
        .await
        .status(),
        422
    );
    let probe = native::open(&f.path, false).await;
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM inbox_clients", vec![])
            .await
            .unwrap(),
        0
    );
    native::execute(&probe, "CREATE TRIGGER reject_client BEFORE INSERT ON inbox_clients BEGIN SELECT RAISE(ABORT,'fixture'); END", vec![]).await.unwrap();
    assert_eq!(
        f.call(
            Method::POST,
            "/v1/consumers",
            None,
            Some(json!({"name":"Rollback"}))
        )
        .await
        .status(),
        503
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM inbox_clients", vec![])
            .await
            .unwrap(),
        0
    );
    native::execute(&probe, "DROP TRIGGER reject_client", vec![])
        .await
        .unwrap();
    let replies = futures_util::future::join_all((0..4).map(|_| f.register("consumers"))).await;
    let ids: std::collections::HashSet<_> = replies
        .iter()
        .map(|value| value["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM inbox_client_grants", vec![])
            .await
            .unwrap(),
        0
    );
    probe.close().await.unwrap();
    let (legacy, task) = serve(f.db.clone(), false).await;
    for path in ["/v1/producers", "/v1/consumers"] {
        assert_eq!(
            f.client
                .post(format!("{legacy}{path}"))
                .json(&json!({"name":"No"}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    task.abort();
    let _ = task.await;
    f.stop().await;
}

#[tokio::test]
async fn openapi_exposes_distinct_role_security_and_keeps_old_paths() {
    let mut f = Fixture::new().await;
    let spec: Value = f
        .call(Method::GET, "/api-docs/openapi.json", None, None)
        .await
        .json()
        .await
        .unwrap();
    assert!(spec["paths"]["/v1/producers"]["post"].is_object());
    assert!(spec["paths"]["/v1/consumers"]["post"].is_object());
    assert!(
        spec["paths"]["/v1/consumers"]["post"]
            .get("security")
            .is_none_or(|value| value == &json!([]))
    );
    assert_eq!(
        spec["paths"]["/v1/producers/current"]["get"]["security"],
        json!([{"producerBearer":[]}])
    );
    assert_eq!(
        spec["paths"]["/v1/consumers/current"]["get"]["security"],
        json!([{"inboxConsumerBearer":[]}])
    );
    assert_eq!(
        spec["paths"]["/v1/consumers/inbox"]["get"]["security"],
        json!([{"inboxConsumerBearer":[]}])
    );
    for path in [
        "/v1/integrations",
        "/v1/integrations/current",
        "/v1/integrations/current/events",
        "/v1/consumer/inbox",
        "/v1/consumer/inbox/{id}/read",
    ] {
        assert!(spec["paths"][path].is_object());
    }
    for method in ["get", "delete"] {
        assert_eq!(
            spec["paths"]["/v1/consumers/current"][method]["tags"],
            json!(["Consumers"])
        );
    }
    assert!(spec["components"]["securitySchemes"]["producerBearer"].is_object());
    f.stop().await;
}
