//! Own HTTP fixture implementing only ProducerIdentityStore, no legacy supertraits.
use ainbox::api::producer_identity;
use ainbox_application::producers::{
    ProducerIdentityError as Error, ProducerIdentityStore, ProducerProfile, RegisteredProducer,
    SourcePrincipal,
};
use ainbox_domain::producers::{ProducerCredential, ProducerName};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Store {
    calls: Mutex<Vec<(String, String)>>,
    error: Option<Error>,
    rights: (bool, bool),
}
impl ProducerIdentityStore for Store {
    async fn register(
        &self,
        name: ProducerName<'_>,
        raw_base_url: &str,
    ) -> Result<RegisteredProducer, Error> {
        let mut calls = self.calls.lock().unwrap();
        calls.push((name.as_str().into(), raw_base_url.into()));
        if let Some(error) = self.error {
            return Err(error);
        }
        let id = calls.len() as i64;
        Ok(RegisteredProducer {
            id,
            token: format!("ainbox_{id:064x}"),
        })
    }
    async fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> Result<SourcePrincipal, Error> {
        self.calls
            .lock()
            .unwrap()
            .push(("authenticate".into(), credential.as_str().into()));
        Ok(SourcePrincipal {
            id: 41,
            inbox: "own-source".into(),
            can_read: self.rights.0,
            can_publish: self.rights.1,
        })
    }
    async fn current(&self, source: &SourcePrincipal) -> Result<ProducerProfile, Error> {
        assert_eq!((source.id, source.inbox.as_str()), (41, "own-source"));
        self.calls
            .lock()
            .unwrap()
            .push(("current".into(), source.inbox.clone()));
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(ProducerProfile {
            id: 41,
            name: "Агент 😀".into(),
            api_base_url: "https://example.test/api/".into(),
            created_at_millis: 123,
            include_child_sessions: false,
            enabled_since_millis: None,
        })
    }
    async fn revoke(&self, source: &SourcePrincipal) -> Result<(), Error> {
        assert_eq!((source.id, source.inbox.as_str()), (41, "own-source"));
        self.calls
            .lock()
            .unwrap()
            .push(("revoke".into(), source.inbox.clone()));
        self.error.map_or(Ok(()), Err)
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
    async fn start(error: Option<Error>, rights: (bool, bool)) -> Self {
        let store = Arc::new(Store {
            calls: Mutex::default(),
            error,
            rights,
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = producer_identity::routes(Arc::clone(&store));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, store, task }
    }
    fn url(&self, role: &str, current: bool) -> String {
        format!(
            "{}/v1/{role}{}",
            self.base,
            if current { "/current" } else { "" }
        )
    }
}
fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}

#[tokio::test]
async fn both_aliases_preserve_registration_and_exact_self_projection() {
    let server = Server::start(None, (true, true)).await;
    let client = Client::new();
    let mut created = Vec::new();
    for role in ["producers", "integrations"] {
        let response = client
            .post(server.url(role, false))
            .json(&json!({"name":" \t Агент 😀 \n", "apiBaseUrl":"raw reference"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        let registered: Value = response.json().await.unwrap();
        assert_eq!(registered.as_object().unwrap().len(), 2);
        created.push(registered);
        let response = client
            .get(server.url(role, true))
            .bearer_auth(token())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"id":41,"name":"Агент 😀","apiBaseUrl":"https://example.test/api/","createdAtMillis":123,"includeChildSessions":false,"enabledSinceMillis":null})
        );
        let response = client
            .delete(server.url(role, true))
            .bearer_auth(token())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
        assert!(response.bytes().await.unwrap().is_empty());
    }
    assert_ne!(created[0]["id"], created[1]["id"]);
    assert_ne!(created[0]["token"], created[1]["token"]);
    let calls = server.store.calls.lock().unwrap();
    assert_eq!(calls[0], ("Агент 😀".into(), "raw reference".into()));
    assert_eq!(calls[1], ("authenticate".into(), token()));
}

#[tokio::test]
async fn registration_extractors_run_before_browser_policy_and_limit_is_sixteen_kib() {
    let server = Server::start(None, (true, true)).await;
    let client = Client::new();
    for role in ["producers", "integrations"] {
        let url = server.url(role, false);
        for header in ["origin", "sec-fetch-site"] {
            let response = client
                .post(&url)
                .header(header, "")
                .json(&json!({"name":"Agent","apiBaseUrl":"reference"}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 403);
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(
                response.json::<Value>().await.unwrap(),
                json!({"error":"This consumer cannot perform that action"})
            );
            assert_eq!(
                client
                    .post(&url)
                    .header(header, "")
                    .header("content-type", "application/json")
                    .body("{")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                400
            );
            assert_eq!(
                client
                    .post(&url)
                    .header(header, "")
                    .json(&json!({"name":"Agent","apiBaseUrl":"reference","inbox":"forged"}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                422
            );
            assert_eq!(
                client
                    .post(&url)
                    .header(header, "")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                415
            );
            assert_eq!(
                client
                    .post(&url)
                    .header(header, "")
                    .json(&json!({"name":"x".repeat(20000),"apiBaseUrl":"reference"}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                413
            );
        }
        let response = client
            .post(&url)
            .json(&json!({"name":" \n", "apiBaseUrl":"invalid"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"name must contain 1-120 characters without controls"})
        );
    }
    assert!(server.store.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn self_keeps_origin_only_first_authorization_and_exact_case_sensitive_bearer_policy() {
    let server = Server::start(None, (true, true)).await;
    let client = Client::new();
    for role in ["producers", "integrations"] {
        for (method, success) in [(Method::GET, 200), (Method::DELETE, 204)] {
            let url = server.url(role, true);
            for value in [
                "".to_owned(),
                "Bearer bad".into(),
                format!("bearer {}", token()),
                format!("Bearer  {}", token()),
            ] {
                assert_eq!(
                    client
                        .request(method.clone(), &url)
                        .header("authorization", value)
                        .send()
                        .await
                        .unwrap()
                        .status(),
                    401
                );
            }
            assert_eq!(
                client
                    .request(method.clone(), &url)
                    .header(
                        "authorization",
                        reqwest::header::HeaderValue::from_bytes(b"Bearer \xff").unwrap()
                    )
                    .send()
                    .await
                    .unwrap()
                    .status(),
                401
            );
            assert_eq!(
                client
                    .request(method.clone(), &url)
                    .header("origin", "")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                403
            );
            // Own fixture only: intentionally retain the historical first-value semantics,
            // unlike the separately extracted Consumer policy. No real credentials involved.
            let mut headers = reqwest::header::HeaderMap::new();
            headers.append(
                "authorization",
                format!("Bearer {}", token()).parse().unwrap(),
            );
            headers.append(
                "authorization",
                "Bearer ignored-invalid-second".parse().unwrap(),
            );
            headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
            assert_eq!(
                client
                    .request(method.clone(), &url)
                    .headers(headers)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                success
            );
            let mut headers = reqwest::header::HeaderMap::new();
            headers.append("authorization", "Bearer invalid-first".parse().unwrap());
            headers.append(
                "authorization",
                format!("Bearer {}", token()).parse().unwrap(),
            );
            assert_eq!(
                client
                    .request(method.clone(), &url)
                    .headers(headers)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                401
            );
        }
    }
    assert_eq!(server.store.calls.lock().unwrap().len(), 8);
}

#[tokio::test]
async fn self_rights_precede_registered_query_and_each_error_keeps_status_body_and_no_store() {
    for rights in [(false, false), (true, false), (false, true), (true, true)] {
        let server = Server::start(Some(Error::NotFound), rights).await;
        for role in ["producers", "integrations"] {
            for (method, allowed) in [(Method::GET, rights.0), (Method::DELETE, rights.1)] {
                assert_eq!(
                    Client::new()
                        .request(method, server.url(role, true))
                        .bearer_auth(token())
                        .send()
                        .await
                        .unwrap()
                        .status(),
                    if allowed { 404 } else { 403 }
                );
            }
        }
    }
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
        let server = Server::start(Some(error), (true, true)).await;
        for role in ["producers", "integrations"] {
            for method in [Method::GET, Method::DELETE] {
                let response = Client::new()
                    .request(method, server.url(role, true))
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
    }
}

#[tokio::test]
async fn registration_port_errors_preserve_invalid_url_and_unavailable_messages() {
    for (error, status, message) in [
        (
            Error::InvalidBaseUrl,
            400,
            "apiBaseUrl must be an absolute HTTPS or loopback HTTP URL without credentials, query or fragment",
        ),
        (
            Error::Unavailable,
            503,
            "Inbox storage is unavailable; admission was not confirmed",
        ),
    ] {
        let server = Server::start(Some(error), (true, true)).await;
        for role in ["producers", "integrations"] {
            let response = Client::new()
                .post(server.url(role, false))
                .json(&json!({"name":"Agent","apiBaseUrl":"raw"}))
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
}
