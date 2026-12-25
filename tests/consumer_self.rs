//! Only ConsumerSelfStore is implemented: no InboxRepository or registration port.
use ainbox::api::consumer_self;
use ainbox_application::consumers::self_access::{
    ConsumerGrant, ConsumerProfile, ConsumerSelfError, ConsumerSelfStore,
};
use ainbox_domain::consumers::credential::ConsumerCredential;
use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Store {
    calls: Mutex<Vec<(&'static str, String)>>,
    error: Option<ConsumerSelfError>,
}
impl ConsumerSelfStore for Store {
    async fn current(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<ConsumerProfile, ConsumerSelfError> {
        self.calls
            .lock()
            .unwrap()
            .push(("current", credential.as_str().into()));
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(ConsumerProfile {
            id: 41,
            name: "Клиент 😀".into(),
            created_at_millis: 123,
            revoked_at_millis: None,
            grants: vec![
                ConsumerGrant {
                    inbox: "a".into(),
                    can_mark_read: false,
                    can_create_task: false,
                    can_answer_questions: false,
                },
                ConsumerGrant {
                    inbox: "z".into(),
                    can_mark_read: true,
                    can_create_task: true,
                    can_answer_questions: true,
                },
            ],
        })
    }
    async fn revoke(&self, credential: ConsumerCredential<'_>) -> Result<(), ConsumerSelfError> {
        self.calls
            .lock()
            .unwrap()
            .push(("revoke", credential.as_str().into()));
        self.error.map_or(Ok(()), Err)
    }
}

struct Server {
    url: String,
    store: Arc<Store>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start(error: Option<ConsumerSelfError>) -> Self {
        let store = Arc::new(Store {
            error,
            ..Store::default()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/v1/consumers/current",
            listener.local_addr().unwrap()
        );
        let router = consumer_self::routes(Arc::clone(&store));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url, store, task }
    }
}
fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}

#[tokio::test]
async fn narrow_self_http_preserves_projection_and_committed_delete() {
    let server = Server::start(None).await;
    let client = Client::new();
    let response = client
        .get(&server.url)
        .bearer_auth(token())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({
            "id":41,"name":"Клиент 😀","createdAtMillis":123,"revokedAtMillis":null,
            "grants":[{"inbox":"a","canMarkRead":false},{"inbox":"z","canMarkRead":true,"canCreateTask":true,"canAnswerQuestions":true}]
        })
    );
    let response = client
        .delete(&server.url)
        .bearer_auth(token())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert!(response.bytes().await.unwrap().is_empty());
    assert_eq!(
        *server.store.calls.lock().unwrap(),
        [("current", token()), ("revoke", token())]
    );
}

#[tokio::test]
async fn self_header_and_format_gates_precede_every_port_call() {
    let server = Server::start(None).await;
    let client = Client::new();
    for method in [Method::GET, Method::DELETE] {
        for authorization in [
            None,
            Some("bearer bad".to_owned()),
            Some("Bearer bad".to_owned()),
            Some(format!("bearer {}", token())),
            Some(format!("Bearer  {}", token())),
        ] {
            let mut request = client.request(method.clone(), &server.url);
            if let Some(value) = authorization {
                request = request.header("authorization", value);
            }
            assert_eq!(request.send().await.unwrap().status(), 401);
        }
        let response = client
            .request(method.clone(), &server.url)
            .bearer_auth(token())
            .header("authorization", format!("Bearer {}", token()))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        let response = client
            .request(method.clone(), &server.url)
            .header(
                "authorization",
                reqwest::header::HeaderValue::from_bytes(b"Bearer \xff").unwrap(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        for header in ["origin", "sec-fetch-site"] {
            // Browser rejection wins even when authentication is missing/malformed.
            let response = client
                .request(method.clone(), &server.url)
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
    assert!(server.store.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn self_port_errors_keep_existing_status_body_and_no_store() {
    for (error, status, message) in [
        (
            ConsumerSelfError::Unauthorized,
            401,
            "A valid consumer bearer key is required",
        ),
        (
            ConsumerSelfError::Unavailable,
            503,
            "Inbox storage is unavailable; admission was not confirmed",
        ),
    ] {
        let server = Server::start(Some(error)).await;
        for method in [Method::GET, Method::DELETE] {
            let response = Client::new()
                .request(method, &server.url)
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
        assert_eq!(server.store.calls.lock().unwrap().len(), 2);
    }
}
