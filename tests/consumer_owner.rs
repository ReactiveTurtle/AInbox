//! Only the Application owner port is implemented, no legacy/admin/inbox repository.
use ainbox_application::consumers::{
    RegisteredConsumer,
    owner_access::{ConsumerOwnerError, ConsumerOwnerStore, GrantableInbox, InboxSource},
    self_access::{ConsumerGrant, ConsumerProfile},
};
use ainbox_domain::consumers::owner::CreationId;
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[path = "support/consumer_owner.rs"]
mod support;
use support::{ID, Server};

#[derive(Clone, Default)]
struct Store {
    calls: Arc<Mutex<Vec<String>>>,
    error: Option<ConsumerOwnerError>,
}
impl ConsumerOwnerStore for Store {
    async fn profiles(&self) -> Result<Vec<ConsumerProfile>, ConsumerOwnerError> {
        self.calls.lock().unwrap().push("profiles".into());
        self.error.map_or_else(
            || {
                Ok(vec![ConsumerProfile {
                    id: 7,
                    name: "old".into(),
                    created_at_millis: 10,
                    revoked_at_millis: Some(11),
                    grants: vec![ConsumerGrant {
                        inbox: " exact ".into(),
                        can_mark_read: false,
                        can_create_task: true,
                        can_answer_questions: false,
                    }],
                }])
            },
            Err,
        )
    }
    async fn grantable_inboxes(&self) -> Result<Vec<GrantableInbox>, ConsumerOwnerError> {
        self.calls.lock().unwrap().push("inboxes".into());
        self.error.map_or_else(
            || {
                Ok(vec![GrantableInbox {
                    inbox: " exact ".into(),
                    sources: vec![InboxSource {
                        id: 8,
                        name: "source".into(),
                    }],
                }])
            },
            Err,
        )
    }
    async fn create(
        &self,
        id: CreationId<'_>,
        name: &str,
        grants: &[ConsumerGrant],
    ) -> Result<RegisteredConsumer, ConsumerOwnerError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("create:{}:{name}:{}", id.as_str(), grants.len()));
        self.error.map_or_else(
            || {
                Ok(RegisteredConsumer {
                    id: 9,
                    token: "one-time-fixture".into(),
                })
            },
            Err,
        )
    }
    async fn replace_grants(
        &self,
        id: i64,
        grants: &[ConsumerGrant],
    ) -> Result<(), ConsumerOwnerError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("replace:{id}:{}", grants.len()));
        self.error.map_or(Ok(()), Err)
    }
    async fn revoke(&self, id: i64) -> Result<(), ConsumerOwnerError> {
        self.calls.lock().unwrap().push(format!("revoke:{id}"));
        self.error.map_or(Ok(()), Err)
    }
}

#[tokio::test]
async fn owner_port_alone_serves_exact_wire_projection_and_writes() {
    let store = Store::default();
    let server = Server::start(store.clone()).await;
    assert_eq!(
        server
            .owner(Method::GET, "/admin/session")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let response = server
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!([{"id":7,"name":"old","createdAtMillis":10,"revokedAtMillis":11,"grants":[{"inbox":" exact ","canMarkRead":false,"canCreateTask":true}]}])
    );
    let response = server
        .owner(Method::GET, "/admin/consumer-inboxes")
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!([{"inbox":" exact ","sources":[{"id":8,"name":"source"}]}])
    );
    let response = server
        .owner(Method::POST, "/admin/consumers")
        .header("idempotency-key", ID)
        .json(&json!({"name":"new","grants":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"id":9,"token":"one-time-fixture"})
    );
    let response = server
        .owner(Method::PUT, "/admin/consumers/-1/grants")
        .json(&json!({"grants":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert!(response.bytes().await.unwrap().is_empty());
    let response = server
        .owner(Method::POST, "/admin/consumers/0/revoke")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        *store.calls.lock().unwrap(),
        [
            "profiles".into(),
            "inboxes".into(),
            format!("create:{ID}:new:0"),
            "replace:-1:0".into(),
            "revoke:0".into()
        ]
    );
}

#[tokio::test]
async fn owner_auth_and_browser_write_gates_precede_port_calls() {
    let store = Store::default();
    let s = Server::start(store.clone()).await;
    for (method, path, body) in [
        (Method::GET, "/admin/session", json!(null)),
        (Method::GET, "/admin/consumers", json!(null)),
        (Method::GET, "/admin/consumer-inboxes", json!(null)),
        (
            Method::POST,
            "/admin/consumers",
            json!({"name":"n","grants":[]}),
        ),
        (
            Method::PUT,
            "/admin/consumers/7/grants",
            json!({"grants":[]}),
        ),
        (Method::POST, "/admin/consumers/7/revoke", json!(null)),
    ] {
        let request = || {
            s.client
                .request(method.clone(), format!("{}{path}", s.base))
                .header("origin", &s.base)
                .header("x-ainbox-admin", "1")
                .header("idempotency-key", ID)
                .json(&body)
        };
        assert_eq!(request().send().await.unwrap().status(), 401);
        assert_eq!(
            request()
                .bearer_auth(format!("ainbox_{}", "ab".repeat(32)))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            request()
                .header("cookie", "ainbox_admin=invalid")
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        for (header, value) in [
            ("origin", "http://evil.invalid"),
            ("sec-fetch-site", "cross-site"),
            ("host", "evil.invalid"),
        ] {
            let mut r = request().header("cookie", &s.cookie).build().unwrap();
            r.headers_mut().insert(
                reqwest::header::HeaderName::from_bytes(header.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
            assert_eq!(s.client.execute(r).await.unwrap().status(), 403);
        }
        if method != Method::GET {
            for missing in ["origin", "x-ainbox-admin"] {
                let mut r = request().header("cookie", &s.cookie).build().unwrap();
                r.headers_mut().remove(missing);
                assert_eq!(s.client.execute(r).await.unwrap().status(), 403);
            }
        }
    }
    assert!(store.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn header_precedence_schema_body_limit_and_no_store_are_unchanged() {
    let store = Store::default();
    let s = Server::start(store.clone()).await;
    for (first, second, message) in [
        (
            "bad",
            ID,
            "Idempotency-Key must be one canonical lowercase UUIDv4",
        ),
        (ID, "bad", "Supply exactly one Idempotency-Key"),
    ] {
        let response = s
            .owner(Method::POST, "/admin/consumers")
            .header("idempotency-key", first)
            .header("idempotency-key", second)
            .json(&json!({"name":"n","grants":[]}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":message})
        );
    }
    for body in [
        json!({"name":"n","grants":[],"token":"chosen"}),
        json!({"name":"n","grants":[{"inbox":"a","canMarkRead":false,"canReply":true}]}),
    ] {
        // Json extractor rejects before the handler's authorization (unchanged).
        assert_eq!(
            s.client
                .post(format!("{}/admin/consumers", s.base))
                .json(&body)
                .send()
                .await
                .unwrap()
                .status(),
            422
        );
    }
    let response = s
        .owner(Method::POST, "/admin/consumers")
        .header("idempotency-key", ID)
        .json(&json!({"name":"x".repeat(65*1024),"grants":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(store.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn port_errors_preserve_create_conflict_and_no_false_write_success() {
    for (error, status) in [
        (ConsumerOwnerError::Invalid("fixture"), 400),
        (ConsumerOwnerError::NotFound, 404),
        (ConsumerOwnerError::Conflict, 409),
        (ConsumerOwnerError::Unavailable, 503),
    ] {
        let s = Server::start(Store {
            error: Some(error),
            ..Store::default()
        })
        .await;
        let response = s
            .owner(Method::POST, "/admin/consumers")
            .header("idempotency-key", ID)
            .json(&json!({"name":"bad\nname","grants":[{"inbox":"","canMarkRead":false}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(response.headers()["cache-control"], "no-store");
        if error == ConsumerOwnerError::Conflict {
            assert_eq!(
                response.json::<Value>().await.unwrap(),
                json!({"error":"creation_already_admitted"})
            );
        }
        assert_eq!(
            s.owner(Method::PUT, "/admin/consumers/7/grants")
                .json(&json!({"grants":[]}))
                .send()
                .await
                .unwrap()
                .status(),
            status
        );
        assert_eq!(
            s.owner(Method::POST, "/admin/consumers/7/revoke")
                .send()
                .await
                .unwrap()
                .status(),
            status
        );
    }
}
