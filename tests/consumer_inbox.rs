//! Actual HTTP adapter with ONLY the ConsumerInboxStore port implemented.
use ainbox::api::consumer_inbox;
use ainbox_application::consumers::inbox::{
    AuthenticatedConsumer, ConsumerInboxError as Error, ConsumerInboxStore,
    projection::{ConsumerInboxEntry, ConsumerInboxPage, ConsumerItemState, InboxSource},
};
use ainbox_domain::consumers::{
    credential::ConsumerCredential,
    inbox::{InboxEntryId, InboxWindow},
};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Store {
    events: Mutex<Vec<String>>,
    auth_error: Option<Error>,
    operation_error: Option<Error>,
}
fn entry() -> ConsumerInboxEntry {
    ConsumerInboxEntry {
        id: 9,
        source: InboxSource {
            id: 2,
            name: " Source 🦀 ".into(),
        },
        title: " Title ".into(),
        message: "  Exact\nданные 🦀  ".into(),
        source_ref: None,
        created_at_millis: 123,
        read_at_millis: None,
        state: ConsumerItemState::Active,
        can_mark_read: true,
        question: None,
        completion: None,
        session_title: None,
        project_context: None,
        available_actions: vec![],
    }
}
impl ConsumerInboxStore for Store {
    async fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<AuthenticatedConsumer, Error> {
        self.events
            .lock()
            .unwrap()
            .push(format!("auth:{}", credential.as_str()));
        self.auth_error
            .map_or(Ok(AuthenticatedConsumer { id: 41 }), Err)
    }
    async fn list(
        &self,
        consumer: AuthenticatedConsumer,
        window: InboxWindow,
        include_inactive: bool,
    ) -> Result<ConsumerInboxPage, Error> {
        assert_eq!(consumer.id, 41);
        self.events.lock().unwrap().push(format!(
            "list:{}/{}/{}",
            window.after(),
            window.limit(),
            include_inactive
        ));
        if let Some(error) = self.operation_error {
            return Err(error);
        }
        Ok(ConsumerInboxPage {
            items: vec![entry()],
            next_after: Some(9),
        })
    }
    async fn mark_read(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
    ) -> Result<ConsumerInboxEntry, Error> {
        assert_eq!(consumer.id, 41);
        self.events
            .lock()
            .unwrap()
            .push(format!("read:{}", id.get()));
        if let Some(error) = self.operation_error {
            return Err(error);
        }
        let mut result = entry();
        result.read_at_millis = Some(456);
        Ok(result)
    }
}

struct Server {
    base: String,
    store: Arc<Store>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start(auth_error: Option<Error>, operation_error: Option<Error>) -> Self {
        let store = Arc::new(Store {
            auth_error,
            operation_error,
            ..Store::default()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = consumer_inbox::routes(Arc::clone(&store));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, store, task }
    }
}
fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}
const ALIASES: [&str; 2] = ["/v1/consumer/inbox", "/v1/consumers/inbox"];

#[tokio::test]
async fn aliases_use_only_narrow_port_and_get_never_marks_read() {
    let server = Server::start(None, None).await;
    let client = Client::new();
    for alias in ALIASES {
        let response = client
            .get(format!("{}{alias}", server.base))
            .bearer_auth(token())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let value = response.json::<Value>().await.unwrap();
        assert_eq!(
            value,
            json!({"items":[{"id":9,"source":{"id":2,"name":" Source 🦀 "},"title":" Title ","message":"  Exact\nданные 🦀  ","sourceRef":null,"createdAtMillis":123,"readAtMillis":null,"state":"active","canMarkRead":true,"availableActions":[]}],"nextAfter":9})
        );
    }
    assert_eq!(
        *server.store.events.lock().unwrap(),
        [
            format!("auth:{}", token()),
            "list:0/50/false".into(),
            format!("auth:{}", token()),
            "list:0/50/false".into()
        ]
    );
    server.store.events.lock().unwrap().clear();
    for alias in ALIASES {
        let response = client
            .put(format!("{}{alias}/9/read", server.base))
            .bearer_auth(token())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.json::<Value>().await.unwrap()["readAtMillis"], 456);
    }
    assert_eq!(
        *server.store.events.lock().unwrap(),
        [
            format!("auth:{}", token()),
            "read:9".into(),
            format!("auth:{}", token()),
            "read:9".into()
        ]
    );
}

#[tokio::test]
async fn query_extraction_errors_precede_browser_auth_and_storage() {
    let server = Server::start(Some(Error::Unavailable), None).await;
    for alias in ALIASES {
        for query in [
            "after=abc",
            "limit=9223372036854775808",
            "unknown=true",
            "includeInactive=wrong",
            "limit=2&limit=3",
        ] {
            let response = Client::new()
                .get(format!("{}{alias}?{query}", server.base))
                .header("origin", "")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 400, "{alias}?{query}");
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert!(
                response
                    .text()
                    .await
                    .unwrap()
                    .contains("Failed to deserialize query string")
            );
        }
    }
    assert!(server.store.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn browser_exact_header_and_credential_gates_precede_lookup() {
    let server = Server::start(None, None).await;
    let client = Client::new();
    for (method, suffix) in [(Method::GET, ""), (Method::PUT, "/9/read")] {
        for alias in ALIASES {
            let url = format!("{}{alias}{suffix}", server.base);
            check_header_gates(&client, method.clone(), &url).await;
        }
    }
    assert!(server.store.events.lock().unwrap().is_empty());
}

async fn check_header_gates(client: &Client, method: Method, url: &str) {
    for authorization in [
        None,
        Some("Bearer bad".into()),
        Some(format!("bearer {}", token())),
        Some(format!("Bearer  {}", token())),
    ] {
        let mut request = client.request(method.clone(), url);
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        assert_eq!(request.send().await.unwrap().status(), 401);
    }
    let response = client
        .request(method.clone(), url)
        .bearer_auth(token())
        .header("authorization", format!("Bearer {}", token()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    let response = client
        .request(method.clone(), url)
        .header(
            "authorization",
            reqwest::header::HeaderValue::from_bytes(b"Bearer \xff").unwrap(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    for header in ["origin", "sec-fetch-site"] {
        let response = client
            .request(method.clone(), url)
            .header(header, "")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"This consumer cannot perform that action"})
        );
    }
}

#[tokio::test]
async fn auth_lookup_precedes_invalid_page_and_positive_id_validation() {
    for (auth_error, status) in [
        (Some(Error::Unauthorized), 401),
        (Some(Error::Unavailable), 503),
        (None, 400),
    ] {
        let server = Server::start(auth_error, Some(Error::Forbidden)).await;
        for alias in ALIASES {
            let response = Client::new()
                .get(format!("{}{alias}?after=-1&limit=0", server.base))
                .bearer_auth(token())
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), status);
            if status == 400 {
                assert_eq!(
                    response.json::<Value>().await.unwrap(),
                    json!({"error":"after must be nonnegative; limit must be 1-100"})
                );
            }
            let response = Client::new()
                .put(format!("{}{alias}/0/read", server.base))
                .bearer_auth(token())
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if auth_error.is_none() { 404 } else { status }
            );
        }
        assert_eq!(server.store.events.lock().unwrap().len(), 4);
        assert!(
            server
                .store
                .events
                .lock()
                .unwrap()
                .iter()
                .all(|v| v == &format!("auth:{}", token()))
        );
    }
}

#[tokio::test]
async fn transactional_recheck_errors_preserve_status_body_and_no_store() {
    for (error, status, message) in [
        (
            Error::Unauthorized,
            401,
            "A valid consumer bearer key is required",
        ),
        (
            Error::Forbidden,
            403,
            "This consumer cannot perform that action",
        ),
        (
            Error::NotFound,
            404,
            "Entry not found in this consumer's inbox",
        ),
        (
            Error::Unavailable,
            503,
            "Inbox storage is unavailable; admission was not confirmed",
        ),
    ] {
        let server = Server::start(None, Some(error)).await;
        for alias in ALIASES {
            for (method, suffix) in [
                (Method::GET, "?after=7&limit=1&includeInactive=true"),
                (Method::PUT, "/9/read"),
            ] {
                let response = Client::new()
                    .request(method, format!("{}{alias}{suffix}", server.base))
                    .bearer_auth(token())
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), status);
                assert_eq!(response.headers()["cache-control"], "no-store");
                assert_eq!(
                    response.json::<Value>().await.unwrap(),
                    json!({"error":message})
                );
            }
        }
        let events = server.store.events.lock().unwrap();
        assert_eq!(events.len(), 8);
        assert_eq!(events[1], "list:7/1/true");
        assert_eq!(events[3], "read:9");
    }
}
