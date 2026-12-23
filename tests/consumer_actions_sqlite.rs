//! Loopback HTTP + disposable SQLite only. No outbound/native/Bot/OS credential calls.
use ainbox::{
    consumers::InboxGrant,
    service::{InboxService, consumer_admin::ConsumerAdminRepository, generate_token, http},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use std::path::PathBuf;
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

const OP: &str = "58e7d0ac-ab8f-4dc9-a6f8-849c2153b2a1";
const OP2: &str = "58e7d0ac-ab8f-4dc9-a6f8-849c2153b2a2";
const FEED: &str = "/v1/consumers/inbox";

struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    server: tokio::task::JoinHandle<()>,
    client: Client,
    producer: Value,
    reader: Value,
    inbox: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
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
fn token(identity: &Value) -> &str {
    identity["token"].as_str().unwrap()
}
fn action(operation: &str) -> Value {
    json!({"operationId":operation,"type":"newTask","text":"  Новое поручение\n😀  "})
}
fn completion(external: &str) -> Value {
    json!({"externalId":external,"state":"active","title":"Выполнение завершено","message":"Exact result",
        "completion":{},"sessionTitle":format!("Session {external}"),
        "sourceRef":{"sessionId":format!("ses_{external}"),"messageId":format!("msg_{external}")}})
}
fn question(external: &str) -> Value {
    json!({"externalId":external,"state":"active","title":"Question","message":"Explain",
    "sourceRef":{"sessionId":"ses_original","requestId":format!("frm_{external}")},
    "question":{"fields":[
        {"key":" free ","type":"text","title":"Text","required":false},
        {"key":"one","type":"singleChoice","title":"One","required":true,"allowCustom":false,"options":[{"value":" a ","label":"A"},{"value":"b","label":"B"}]},
        {"key":"many","type":"multipleChoice","title":"Many","required":true,"allowCustom":false,"options":[{"value":"x","label":"X"},{"value":"y","label":"Y"}]}
    ]}})
}
impl Fixture {
    async fn new() -> Self {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/action-tests")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("core.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, server) = serve(db.clone()).await;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let producer: Value = client
            .post(format!("{base}/v1/producers"))
            .json(&json!({"name":"Fixture","apiBaseUrl":"http://127.0.0.1:1/"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let reader: Value = client
            .post(format!("{base}/v1/consumers"))
            .json(&json!({"name":"Fixture reader"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let inbox = db
            .grantable_inboxes()
            .await
            .unwrap()
            .into_iter()
            .find(|inbox| {
                inbox
                    .sources
                    .iter()
                    .any(|source| source.id == producer["id"].as_i64().unwrap())
            })
            .unwrap()
            .inbox;
        Self {
            db,
            path,
            base,
            server,
            client,
            producer,
            reader,
            inbox,
        }
    }
    async fn call(
        &self,
        method: Method,
        path: &str,
        credential: &str,
        body: Option<&Value>,
    ) -> Response {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(credential);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    async fn grants(&self, task: bool, answer: bool) {
        self.db
            .admin_replace_inbox_grants(
                self.reader["id"].as_i64().unwrap(),
                &[InboxGrant {
                    inbox: self.inbox.clone(),
                    can_mark_read: true,
                    can_create_task: task,
                    can_answer_questions: answer,
                }],
            )
            .await
            .unwrap();
    }
    async fn sql(&self, sql: &str) {
        let probe = native::open(&self.path, false).await;
        native::batch(&probe, sql).await.unwrap();
        probe.close().await.unwrap();
    }
    async fn scalar(&self, sql: &str) -> i64 {
        let probe = native::open(&self.path, true).await;
        let value = native::scalar(&probe, sql, vec![]).await.unwrap();
        probe.close().await.unwrap();
        value
    }
    async fn connect_fixture(&self) {
        // Test-owned metadata only, not public enrollment and not a working credential.
        self.sql(&format!("INSERT INTO producer_action_connections(publisher_id,route_key,credential_ref,key_hash) VALUES({},'{}','fixture-only',zeroblob(32))",self.producer["id"],"a".repeat(64))).await;
    }
    async fn publish(&self, event: Value) -> i64 {
        assert!(
            self.call(
                Method::POST,
                "/v1/producers/current/events",
                token(&self.producer),
                Some(&event)
            )
            .await
            .status()
            .is_success()
        );
        let probe = native::open(&self.path, true).await;
        let id = native::scalar(
            &probe,
            "SELECT id FROM notifications WHERE publisher_id=?1 AND external_id=?2",
            vec![
                self.producer["id"].as_i64().unwrap().into(),
                event["externalId"].as_str().unwrap().to_owned().into(),
            ],
        )
        .await
        .unwrap();
        probe.close().await.unwrap();
        id
    }
    async fn send(&self, id: i64, body: &Value, status: u16) -> Value {
        let response = self
            .call(
                Method::POST,
                &format!("{FEED}/{id}/actions"),
                token(&self.reader),
                Some(body),
            )
            .await;
        assert_eq!(response.status(), status);
        if status == 200 || status == 202 {
            response.json().await.unwrap()
        } else {
            Value::Null
        }
    }
    async fn status(&self, id: i64, operation: &str, status: u16) -> Value {
        let response = self
            .call(
                Method::GET,
                &format!("{FEED}/{id}/actions/{operation}"),
                token(&self.reader),
                None,
            )
            .await;
        assert_eq!(response.status(), status);
        if status == 200 {
            response.json().await.unwrap()
        } else {
            Value::Null
        }
    }
    async fn feed(&self) -> Value {
        self.call(
            Method::GET,
            &format!("{FEED}?includeInactive=true"),
            token(&self.reader),
            None,
        )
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
async fn read_mark_and_registration_never_grant_actions() {
    let f = Fixture::new().await;
    let id = f.publish(completion("read-only")).await;
    f.send(id, &action(OP), 404).await;
    f.grants(false, false).await;
    f.connect_fixture().await;
    assert_eq!(f.feed().await["items"][0]["availableActions"], json!([]));
    f.send(id, &action(OP), 403).await;
    assert_eq!(
        f.call(
            Method::POST,
            &format!("{FEED}/{id}/actions"),
            token(&f.producer),
            Some(&action(OP))
        )
        .await
        .status(),
        401
    );
    for path in ["/v1/consumers", "/v1/producers"] {
        let body = if path.ends_with("consumers") {
            json!({"name":"Escalation","canCreateTask":true})
        } else {
            json!({"name":"Escalation","apiBaseUrl":"http://127.0.0.1:1/","canAnswerQuestions":true})
        };
        assert_eq!(
            f.call(Method::POST, path, "", Some(&body)).await.status(),
            422
        );
    }
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 0);
}

#[tokio::test]
async fn addressed_admission_is_atomic_repeatable_and_survives_restart() {
    let mut f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let one = f.publish(completion("one")).await;
    let two = f.publish(completion("two")).await;
    assert_eq!(
        f.feed().await["items"][0]["availableActions"],
        json!(["newTask"])
    );
    let accepted = f.send(one, &action(OP), 202).await;
    assert_eq!(accepted, json!({"operationId":OP,"state":"pending"}));
    assert_eq!(f.send(one, &action(OP), 200).await, accepted);
    let mut changed = action(OP);
    changed["text"] = "Different".into();
    f.send(one, &changed, 409).await;
    f.send(two, &action(OP), 409).await;
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 1);
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        1
    );
    let feed = f.feed().await;
    assert_eq!(feed["items"][0]["availableActions"], json!([]));
    assert_eq!(feed["items"][0]["state"], "active");
    assert!(feed["items"][0]["readAtMillis"].is_null());
    assert_eq!(
        f.scalar("SELECT count(*) FROM telegram_cleanup_requests")
            .await,
        0
    );
    f.restart().await;
    assert_eq!(f.status(one, OP, 200).await, accepted);
    assert_eq!(f.send(one, &action(OP), 200).await, accepted);
    let other =
        f.db.admin_create_inbox_client(
            "Other",
            &[InboxGrant {
                inbox: f.inbox.clone(),
                can_create_task: true,
                ..InboxGrant::default()
            }],
        )
        .await
        .unwrap();
    assert_eq!(
        f.call(
            Method::GET,
            &format!("{FEED}/{one}/actions/{OP}"),
            &other.token,
            None
        )
        .await
        .status(),
        404
    );
    assert_eq!(
        f.call(
            Method::POST,
            &format!("{FEED}/{two}/actions"),
            &other.token,
            Some(&action(OP))
        )
        .await
        .status(),
        202
    );
    assert_eq!(
        f.scalar("SELECT count(DISTINCT dispatch_id) FROM consumer_actions")
            .await,
        2
    );
}

#[tokio::test]
async fn action_requires_explicit_type_live_connection_and_active_entry() {
    let f = Fixture::new().await;
    f.grants(true, true).await;
    let id = f.publish(completion("unbound")).await;
    f.send(id, &action(OP), 409).await;
    assert_eq!(f.feed().await["items"][0]["availableActions"], json!([]));
    f.connect_fixture().await;
    let mut legacy = completion("legacy");
    legacy.as_object_mut().unwrap().remove("completion");
    let legacy_id = f.publish(legacy).await;
    f.send(legacy_id, &action(OP), 409).await;
    f.call(
        Method::POST,
        "/v1/producers/current/events",
        token(&f.producer),
        Some(&json!({"externalId":"unbound","state":"obsolete","reason":"sourceContinued"})),
    )
    .await
    .error_for_status()
    .unwrap();
    f.send(id, &action(OP), 409).await;
    let question_id = f.publish(question("not-a-completion")).await;
    f.send(question_id, &action(OP), 409).await;
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 0);
}

#[tokio::test]
async fn answers_validate_exact_saved_fields_and_preserve_custom_text() {
    let f = Fixture::new().await;
    f.grants(false, true).await;
    f.connect_fixture().await;
    let id = f.publish(question("typed")).await;
    assert_eq!(
        f.feed().await["items"][0]["availableActions"],
        json!(["answerQuestion"])
    );
    for answer in [
        json!({}),
        json!({"one":"a","many":["x"]}),
        json!({"one":" a ","many":[]}),
        json!({"one":" a ","many":["x","x"]}),
        json!({"one":" a ","many":"x"}),
        json!({"one":[" a "],"many":["x"]}),
        json!({"one":" a ","many":["x"],"unknown":"value"}),
    ] {
        f.send(
            id,
            &json!({"operationId":OP,"type":"answerQuestion","answer":answer}),
            400,
        )
        .await;
    }
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 0);
    let body = json!({"operationId":OP,"type":"answerQuestion","answer":{" free ":"  Text\n😀  ","one":" a ","many":["x","y"]}});
    f.send(id, &body, 202).await;
    f.send(id, &body, 200).await;
    let probe = native::open(&f.path, true).await;
    let saved: String = native::scalar(&probe, "SELECT payload FROM consumer_actions", vec![])
        .await
        .unwrap();
    probe.close().await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap(), body);
    let mut custom = question("custom");
    custom["question"]["fields"][1]["allowCustom"] = true.into();
    custom["question"]["fields"][2]["allowCustom"] = true.into();
    let custom_id = f.publish(custom).await;
    f.send(custom_id,&json!({"operationId":OP2,"type":"answerQuestion","answer":{"one":" custom ","many":["other"]}}),202).await;
}

#[tokio::test]
async fn concurrent_operations_and_repeated_same_operation_never_create_two_jobs() {
    let f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("race")).await;
    let a = action(OP);
    let b = action(OP2);
    let path = format!("{FEED}/{id}/actions");
    let (a, b) = tokio::join!(
        f.call(Method::POST, &path, token(&f.reader), Some(&a)),
        f.call(Method::POST, &path, token(&f.reader), Some(&b))
    );
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [202, 409]);
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        1
    );
    let id = f.publish(completion("same-race")).await;
    let path = format!("{FEED}/{id}/actions");
    let a = action("58e7d0ac-ab8f-4dc9-a6f8-849c2153b2a3");
    let (a, b) = tokio::join!(
        f.call(Method::POST, &path, token(&f.reader), Some(&a)),
        f.call(Method::POST, &path, token(&f.reader), Some(&a))
    );
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 202]);
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        2
    );
}

#[tokio::test]
async fn removing_action_grant_cancels_pending_but_retains_readable_own_receipt() {
    let f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("revoke")).await;
    f.send(id, &action(OP), 202).await;
    f.grants(false, false).await;
    assert_eq!(
        f.status(id, OP, 200).await,
        json!({"operationId":OP,"state":"rejected","reason":"accessRevoked"})
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
    f.send(id, &action(OP), 403).await;
    f.grants(true, false).await;
    assert_eq!(f.send(id, &action(OP), 200).await["state"], "rejected");
    f.send(id, &action(OP2), 202).await;
    f.db.admin_replace_inbox_grants(f.reader["id"].as_i64().unwrap(), &[])
        .await
        .unwrap();
    f.status(id, OP, 404).await;
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
}

#[tokio::test]
async fn unknown_outcome_is_not_released_by_revoke_restart_or_new_operation_id() {
    let mut f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("unknown")).await;
    f.send(id, &action(OP), 202).await;
    f.sql("UPDATE consumer_actions SET state='unknown',reason='outcomeUnknown'; UPDATE consumer_action_outbox SET started_at_millis=1;").await;
    f.grants(false, false).await;
    assert_eq!(f.status(id, OP, 200).await["state"], "unknown");
    f.restart().await;
    f.grants(true, false).await;
    assert_eq!(f.send(id, &action(OP), 200).await["state"], "unknown");
    f.send(id, &action(OP2), 409).await;
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 1);
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        1
    );
}

#[tokio::test]
async fn source_obsolescence_and_revocation_cancel_only_unstarted_actions() {
    let f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("obsolete")).await;
    f.send(id, &action(OP), 202).await;
    f.call(
        Method::POST,
        "/v1/producers/current/events",
        token(&f.producer),
        Some(&json!({"externalId":"obsolete","state":"obsolete","reason":"sourceContinued"})),
    )
    .await
    .error_for_status()
    .unwrap();
    assert_eq!(f.status(id, OP, 200).await["state"], "stale");
    let next = f.publish(completion("producer-revoke")).await;
    f.send(next, &action(OP2), 202).await;
    assert_eq!(
        f.call(
            Method::DELETE,
            "/v1/producers/current",
            token(&f.producer),
            None
        )
        .await
        .status(),
        204
    );
    assert_eq!(f.status(next, OP2, 200).await["reason"], "producerRevoked");
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
    assert_eq!(
        f.scalar(
            "SELECT count(*) FROM producer_action_connections WHERE disabled_at_millis IS NULL"
        )
        .await,
        0
    );
    assert!(
        f.feed().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["readAtMillis"].is_null() && item["availableActions"] == json!([]))
    );
}

#[tokio::test]
async fn failed_outbox_insert_rolls_back_action_before_acceptance() {
    let f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("rollback")).await;
    f.sql("CREATE TRIGGER reject_action_job BEFORE INSERT ON consumer_action_outbox BEGIN SELECT RAISE(ABORT,'fixture'); END;").await;
    f.send(id, &action(OP), 503).await;
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 0);
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
    f.status(id, OP, 404).await;
    f.sql("DROP TRIGGER reject_action_job").await;
    f.send(id, &action(OP), 202).await;
}

#[tokio::test]
async fn browser_forged_address_and_invalid_body_do_not_admit_an_action() {
    let f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("guard")).await;
    let path = format!("{FEED}/{id}/actions");
    for header in ["origin", "sec-fetch-site"] {
        assert_eq!(
            f.client
                .post(format!("{}{path}", f.base))
                .bearer_auth(token(&f.reader))
                .header(header, "fixture")
                .json(&action(OP))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    assert_eq!(
        f.client
            .post(format!("{}{path}", f.base))
            .bearer_auth(token(&f.reader))
            .header("authorization", "Bearer duplicate")
            .json(&action(OP))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for field in [
        "sourceRef",
        "sessionId",
        "producerId",
        "callbackUrl",
        "token",
    ] {
        let mut forged = action(OP);
        forged[field] = "foreign".into();
        f.send(id, &forged, 422).await;
    }
    let mut invalid = action("not-uuid");
    f.send(id, &invalid, 400).await;
    invalid = action(OP);
    invalid["text"] = " \n ".into();
    f.send(id, &invalid, 400).await;
    invalid["text"] = "nul\0text".into();
    f.send(id, &invalid, 400).await;
    let mut foreign = f.producer.clone();
    foreign["token"] = generate_token().unwrap().into();
    assert_eq!(
        f.call(Method::POST, &path, token(&foreign), Some(&action(OP)))
            .await
            .status(),
        401
    );
    f.send(id + 100, &action(OP), 404).await;
    assert_eq!(f.scalar("SELECT count(*) FROM consumer_actions").await, 0);
}

#[tokio::test]
async fn source_revoke_racing_admission_leaves_no_pending_external_job() {
    let f = Fixture::new().await;
    f.grants(true, false).await;
    f.connect_fixture().await;
    let id = f.publish(completion("source-race")).await;
    let path = format!("{FEED}/{id}/actions");
    let body = action(OP);
    let (admission, revoke) = tokio::join!(
        f.call(Method::POST, &path, token(&f.reader), Some(&body)),
        f.call(
            Method::DELETE,
            "/v1/producers/current",
            token(&f.producer),
            None
        )
    );
    assert!([202, 409].contains(&admission.status().as_u16()));
    assert_eq!(revoke.status(), 204);
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_actions WHERE state='pending'")
            .await,
        0
    );
}
