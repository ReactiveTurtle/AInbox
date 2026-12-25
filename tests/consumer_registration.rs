//! The HTTP adapter runs against only a registration port, without InboxRepository.
use std::sync::{Arc, Mutex};

use ainbox::api::consumer_registration;
use ainbox_application::consumers::{
    ConsumerRegistrationStore, RegisteredConsumer, RegistrationUnavailable,
};
use ainbox_domain::consumers::ConsumerName;
use serde_json::{Value, json};

#[derive(Default)]
struct Store {
    names: Mutex<Vec<String>>,
    unavailable: bool,
}
impl ConsumerRegistrationStore for Store {
    async fn create_consumer(
        &self,
        name: ConsumerName<'_>,
    ) -> Result<RegisteredConsumer, RegistrationUnavailable> {
        self.names.lock().unwrap().push(name.as_str().to_owned());
        if self.unavailable {
            return Err(RegistrationUnavailable);
        }
        Ok(RegisteredConsumer {
            id: 41,
            token: "one-time-fixture".into(),
        })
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
    async fn start(unavailable: bool) -> Self {
        let store = Arc::new(Store {
            unavailable,
            ..Store::default()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1/consumers", listener.local_addr().unwrap());
        let router = consumer_registration::routes(Arc::clone(&store));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, store, task }
    }
}

#[tokio::test]
async fn narrow_registration_http_preserves_validation_and_error_bodies() {
    let server = Server::start(false).await;
    let client = reqwest::Client::new();
    let response = client
        .post(&server.base)
        .json(&json!({"name":" \t Клиент 😀 \n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"id":41,"token":"one-time-fixture"})
    );
    assert_eq!(*server.store.names.lock().unwrap(), ["Клиент 😀"]);
    for name in [" ".to_owned(), "bad\nname".to_owned(), "😀".repeat(121)] {
        let response = client
            .post(&server.base)
            .json(&json!({"name":name}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"name must contain 1-120 characters without controls"})
        );
    }
    for header in ["Origin", "Sec-Fetch-Site"] {
        let response = client
            .post(&server.base)
            .header(header, "same-origin")
            .json(&json!({"name":"Client"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"This consumer cannot perform that action"})
        );
    }
    assert_eq!(
        client
            .post(&server.base)
            .json(&json!({"name":"x","grants":[]}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    assert_eq!(
        client
            .post(&server.base)
            .json(&json!({"name":"x".repeat(20000)}))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert_eq!(
        client
            .post(&server.base)
            .header("content-type", "application/json")
            .body("{")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        server.store.names.lock().unwrap().len(),
        1,
        "rejected requests must not reach admission"
    );
}

#[tokio::test]
async fn narrow_registration_http_preserves_unavailable_body() {
    let server = Server::start(true).await;
    let response = reqwest::Client::new()
        .post(&server.base)
        .json(&json!({"name":"Client"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"error":"Inbox storage is unavailable; admission was not confirmed"})
    );
}

#[tokio::test]
async fn narrow_registration_accepts_exact_body_limit_and_unicode_name_boundary() {
    let server = Server::start(false).await;
    let client = reqwest::Client::new();
    for name in ["x".to_owned(), "😀".repeat(120)] {
        let json = serde_json::to_string(&json!({"name":name})).unwrap();
        // JSON whitespace exercises the transport limit independently of name validation.
        let body = format!("{json}{}", " ".repeat(16 * 1024 - json.len()));
        assert_eq!(body.len(), 16 * 1024);
        let response = client
            .post(&server.base)
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        assert_eq!(server.store.names.lock().unwrap().last(), Some(&name));
        let response = client
            .post(&server.base)
            .header("content-type", "application/json")
            .body(format!("{body} "))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 413);
    }
    assert_eq!(server.store.names.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn narrow_registration_rejects_schema_and_empty_browser_headers_before_store() {
    let server = Server::start(false).await;
    let client = reqwest::Client::new();
    for body in ["{}", r#"{"name":null}"#, r#"{"name":1}"#, "[]"] {
        let response = client
            .post(&server.base)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 422, "schema: {body}");
    }
    for header in ["Origin", "Sec-Fetch-Site"] {
        let response = client
            .post(&server.base)
            .header(header, "")
            .json(&json!({"name":"Client"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403, "header presence: {header}");
    }
    assert!(server.store.names.lock().unwrap().is_empty());
}
