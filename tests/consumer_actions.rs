//! Loopback HTTP with ONLY the Application action port; no repository/DB/native.
use ainbox::api::consumer_actions;
use ainbox_application::consumers::{
    actions::{ActionReceipt, ConsumerActionError as Error, ConsumerActionStore, PublishedAction},
    inbox::AuthenticatedConsumer,
};
use ainbox_domain::consumers::{
    actions::{ActionState, ConsumerActionDraft},
    credential::ConsumerCredential,
    inbox::InboxEntryId,
    owner::CreationId,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const OP: &str = "01234567-89ab-4cde-8f01-23456789abcd";
const FEED: &str = "/v1/consumers/inbox";
fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}
fn draft() -> Value {
    json!({"type":"newTask","operationId":OP,"text":"  exact\n😀  "})
}

#[derive(Default)]
struct Store {
    events: Mutex<Vec<String>>,
    drafts: Mutex<Vec<ConsumerActionDraft>>,
    auth_error: Option<Error>,
    operation_error: Option<Error>,
    repeat: bool,
    state: Option<ActionState>,
    reason: Option<String>,
}
impl Store {
    fn result(&self, operation: &str) -> ActionReceipt {
        ActionReceipt {
            operation_id: operation.into(),
            state: self.state.unwrap_or(ActionState::Pending),
            reason: self.reason.clone(),
        }
    }
}
impl ConsumerActionStore for Store {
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
    async fn admit(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        draft: ConsumerActionDraft,
    ) -> Result<PublishedAction, Error> {
        assert_eq!(consumer.id, 41);
        self.events
            .lock()
            .unwrap()
            .push(format!("admit:{}:{}", id.get(), draft.operation_id()));
        let receipt = self.result(draft.operation_id());
        self.drafts.lock().unwrap().push(draft);
        if let Some(error) = self.operation_error {
            return Err(error);
        }
        Ok(PublishedAction {
            created: !self.repeat,
            receipt,
        })
    }
    async fn receipt(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        operation: CreationId<'_>,
    ) -> Result<ActionReceipt, Error> {
        assert_eq!(consumer.id, 41);
        self.events
            .lock()
            .unwrap()
            .push(format!("receipt:{}:{}", id.get(), operation.as_str()));
        self.operation_error
            .map_or(Ok(self.result(operation.as_str())), Err)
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
    async fn start(store: Store) -> Self {
        let store = Arc::new(store);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = consumer_actions::routes(Arc::clone(&store));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, store, task }
    }
    fn url(&self, suffix: &str) -> String {
        format!("{}{FEED}/{suffix}", self.base)
    }
    async fn post(&self, id: &str, body: Value) -> Response {
        Client::new()
            .post(self.url(&format!("{id}/actions")))
            .bearer_auth(token())
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    async fn get(&self, id: &str, op: &str) -> Response {
        Client::new()
            .get(self.url(&format!("{id}/actions/{op}")))
            .bearer_auth(token())
            .send()
            .await
            .unwrap()
    }
}
async fn status(response: Response, expected: u16) {
    assert_eq!(response.status(), expected);
    assert_eq!(response.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn fresh_and_repeat_keep_wire_receipt_and_exact_payload_through_only_port() {
    for repeat in [false, true] {
        let server = Server::start(Store {
            repeat,
            ..Store::default()
        })
        .await;
        let response = server.post("9", draft()).await;
        assert_eq!(response.status(), if repeat { 200 } else { 202 });
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"operationId":OP,"state":"pending"})
        );
        assert_eq!(
            server.get("9", OP).await.json::<Value>().await.unwrap(),
            json!({"operationId":OP,"state":"pending"})
        );
        assert_eq!(
            *server.store.events.lock().unwrap(),
            [
                format!("auth:{}", token()),
                format!("admit:9:{OP}"),
                format!("auth:{}", token()),
                format!("receipt:9:{OP}")
            ]
        );
        assert_eq!(
            *server.store.drafts.lock().unwrap(),
            [ConsumerActionDraft::NewTask {
                operation_id: OP.into(),
                text: "  exact\n😀  ".into()
            }]
        );
    }
}

#[tokio::test]
async fn all_six_receipt_states_and_optional_reason_remain_wire_compatible() {
    for (state, name) in [
        (ActionState::Pending, "pending"),
        (ActionState::Dispatching, "dispatching"),
        (ActionState::Accepted, "accepted"),
        (ActionState::Stale, "stale"),
        (ActionState::Rejected, "rejected"),
        (ActionState::Unknown, "unknown"),
    ] {
        for reason in [None, Some(" exact reason 😀 ".to_owned())] {
            let server = Server::start(Store {
                state: Some(state),
                reason: reason.clone(),
                ..Store::default()
            })
            .await;
            for response in [server.post("9", draft()).await, server.get("9", OP).await] {
                let value = response.json::<Value>().await.unwrap();
                assert_eq!(value["state"], name);
                assert_eq!(value["operationId"], OP);
                match &reason {
                    Some(reason) => assert_eq!(value["reason"], *reason),
                    None => assert!(value.get("reason").is_none()),
                }
            }
        }
    }
}

#[tokio::test]
async fn answer_mapping_preserves_order_duplicates_empty_and_exact_utf8_values() {
    let server = Server::start(Store::default()).await;
    status(server.post("9",json!({"type":"answerQuestion","operationId":OP,"answer":{" z ":"  😀\n ","a":["2","1","2"],"empty":[]}})).await,202).await;
    let drafts = server.store.drafts.lock().unwrap();
    let ConsumerActionDraft::AnswerQuestion { answer, .. } = &drafts[0] else {
        panic!("answer expected")
    };
    assert_eq!(
        answer.keys().map(String::as_str).collect::<Vec<_>>(),
        [" z ", "a", "empty"]
    );
    assert_eq!(
        answer[" z "],
        ainbox_domain::consumers::actions::AnswerValue::Text("  😀\n ".into())
    );
    assert_eq!(
        answer["a"],
        ainbox_domain::consumers::actions::AnswerValue::Multiple(vec![
            "2".into(),
            "1".into(),
            "2".into()
        ])
    );
    assert_eq!(
        answer["empty"],
        ainbox_domain::consumers::actions::AnswerValue::Multiple(vec![])
    );
}

#[tokio::test]
async fn browser_and_exact_single_utf8_bearer_are_checked_before_application() {
    let server = Server::start(Store::default()).await;
    let client = Client::new();
    for method in [Method::POST, Method::GET] {
        let url = if method == Method::POST {
            server.url("9/actions")
        } else {
            server.url(&format!("9/actions/{OP}"))
        };
        let request = || client.request(method.clone(), &url).json(&draft());
        for authorization in [
            "".to_owned(),
            format!("bearer {}", token()),
            format!("Bearer  {}", token()),
            "Bearer ainbox_abc".into(),
        ] {
            status(
                request()
                    .header("authorization", authorization)
                    .send()
                    .await
                    .unwrap(),
                401,
            )
            .await;
        }
        status(
            request()
                .bearer_auth(token())
                .header("authorization", format!("Bearer {}", token()))
                .send()
                .await
                .unwrap(),
            401,
        )
        .await;
        let non_utf8 = reqwest::header::HeaderValue::from_bytes(b"Bearer \xff").unwrap();
        status(
            request()
                .header("authorization", non_utf8)
                .send()
                .await
                .unwrap(),
            401,
        )
        .await;
        for header in ["origin", "sec-fetch-site"] {
            status(
                request()
                    .bearer_auth(token())
                    .header(header, "cross-site")
                    .send()
                    .await
                    .unwrap(),
                403,
            )
            .await;
        }
    }
    assert!(server.store.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn path_json_content_type_unknown_fields_and_size_reject_before_handler_auth() {
    let server = Server::start(Store::default()).await;
    let client = Client::new();
    status(server.post("not-an-integer", draft()).await, 400).await;
    let url = server.url("9/actions");
    status(
        client
            .post(&url)
            .header("origin", "untrusted")
            .header("content-type", "application/json")
            .body("{")
            .send()
            .await
            .unwrap(),
        400,
    )
    .await;
    status(client.post(&url).body("{}").send().await.unwrap(), 415).await;
    for body in [
        json!({}),
        json!({"type":"newTask","operationId":OP,"text":"task","actorId":41}),
        json!({"type":"permission","operationId":OP}),
    ] {
        status(
            client
                .post(&url)
                .header("origin", "untrusted")
                .json(&body)
                .send()
                .await
                .unwrap(),
            422,
        )
        .await;
    }
    status(
        client
            .post(&url)
            .header("origin", "untrusted")
            .json(&json!({"type":"newTask","operationId":OP,"text":"x".repeat(2*1024*1024)}))
            .send()
            .await
            .unwrap(),
        413,
    )
    .await;
    status(server.get("bad", OP).await, 400).await;
    assert!(server.store.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn unknown_key_or_storage_failure_wins_over_entry_and_draft_policy() {
    for (error, code) in [(Error::Unauthorized, 401), (Error::Unavailable, 503)] {
        let server = Server::start(Store {
            auth_error: Some(error),
            ..Store::default()
        })
        .await;
        status(
            server
                .post("0", json!({"type":"newTask","operationId":"bad","text":""}))
                .await,
            code,
        )
        .await;
        status(server.get("0", "bad").await, code).await;
        assert_eq!(
            *server.store.events.lock().unwrap(),
            [format!("auth:{}", token()), format!("auth:{}", token())]
        );
    }
}

#[tokio::test]
async fn entry_then_draft_then_transaction_error_precedence_is_preserved() {
    let server = Server::start(Store {
        operation_error: Some(Error::Forbidden),
        ..Store::default()
    })
    .await;
    let invalid = json!({"type":"newTask","operationId":"bad","text":""});
    status(server.post("0", invalid.clone()).await, 404).await;
    let response = server.post("9", invalid).await;
    assert_eq!(response.status(), 400);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"],
        "operationId must be a canonical lowercase UUIDv4"
    );
    status(server.get("9", "bad").await, 404).await;
    assert_eq!(server.store.events.lock().unwrap().len(), 3);
    status(server.post("9", draft()).await, 403).await;
}

#[tokio::test]
async fn every_reachable_port_error_keeps_its_http_status_and_no_store() {
    for (error, code) in [
        (Error::Unauthorized, 401),
        (Error::Forbidden, 403),
        (Error::NotFound, 404),
        (Error::Conflict, 409),
        (Error::Unavailable, 503),
        (Error::Invalid("saved question"), 400),
    ] {
        let server = Server::start(Store {
            operation_error: Some(error),
            ..Store::default()
        })
        .await;
        status(server.post("9", draft()).await, code).await;
        status(server.get("9", OP).await, code).await;
    }
}
