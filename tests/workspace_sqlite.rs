//! Disposable actual HTTP/SQLite. No OpenCode, model, messenger or production data.
use ainbox::{
    consumers::InboxGrant,
    secrets::SecretStore,
    service::{
        InboxService, ServiceError,
        admin::{LocalAdmin, prepare_grant},
        consumer_admin, generate_token, http,
        workspace::{self, WorkspaceQuery, WorkspaceRepository},
    },
    sqlite::SqliteInbox,
};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<HashMap<String, String>>>);
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, ServiceError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().insert(name.into(), value.into());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}
struct Fixture {
    db: SqliteInbox,
    path: PathBuf,
    base: String,
    cookie: String,
    client: Client,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/workspace-sqlite")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("inbox.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let secrets = Memory::default();
        let file = directory.join("open.html");
        prepare_grant(&secrets, &base, &file).unwrap();
        let html = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        let grant = html
            .split("name=grant value=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let admin = Arc::new(
            LocalAdmin::new(secrets, base.clone())
                .unwrap()
                .with_landing("/#inbox")
                .unwrap(),
        );
        let app = http::core_router(InboxService::new(db.clone()))
            .merge(admin.clone().routes())
            .merge(consumer_admin::routes(db.clone(), admin.clone()))
            .merge(workspace::routes(db.clone(), admin));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let unlocked = client
            .post(format!("{base}/admin/unlock"))
            .header("origin", "null")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("grant={grant}"))
            .send()
            .await
            .unwrap();
        assert_eq!(unlocked.status(), 303);
        assert_eq!(unlocked.headers()["location"], "/#inbox");
        let cookie = unlocked.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self {
            db,
            path,
            base,
            cookie,
            client,
            server,
        }
    }
    async fn register(&self, name: &str) -> String {
        let response: Value = self
            .client
            .post(format!("{}/v1/integrations", self.base))
            .json(&json!({"name":name,"apiBaseUrl":"http://127.0.0.1:1/"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        response["token"].as_str().unwrap().to_owned()
    }
    async fn post(&self, path: &str, token: &str, body: Value) -> Value {
        self.client
            .post(format!("{}{path}", self.base))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    async fn owner(&self, query: &str) -> Response {
        self.client
            .get(format!("{}/admin/inbox{query}", self.base))
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap()
    }
    async fn page(&self, query: &str) -> Value {
        let response = self.owner(query).await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        response.json().await.unwrap()
    }

    fn read_request(&self, id: &str) -> reqwest::RequestBuilder {
        self.client
            .put(format!("{}/admin/inbox/{id}/read", self.base))
            .header("cookie", &self.cookie)
            .header("origin", &self.base)
            .header("x-ainbox-admin", "1")
    }

    async fn mark(&self, id: &str) -> Value {
        let response = self.read_request(id).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let receipt: Value = response.json().await.unwrap();
        assert_eq!(receipt.as_object().unwrap().len(), 2);
        assert_eq!(receipt["id"], id);
        assert!(receipt["readAtMillis"].as_i64().unwrap() > 0);
        receipt
    }
}

#[tokio::test]
async fn sqlite_workspace_requires_owner_not_publisher_and_validates_origin_query_and_logout() {
    let f = Fixture::new().await;
    let publisher = f.register("Source").await;
    let url = format!("{}/admin/inbox", f.base);
    assert_eq!(f.client.get(&url).send().await.unwrap().status(), 401);
    assert_eq!(
        f.client
            .get(&url)
            .bearer_auth(&publisher)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.client
            .get(&url)
            .header("cookie", &f.cookie)
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.client
            .post(&url)
            .header("cookie", &f.cookie)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    for query in [
        "?limit=0",
        "?limit=21",
        "?before=n:0",
        "?before=bad",
        "?unknown=true",
    ] {
        assert_eq!(f.owner(query).await.status(), 400);
    }
    assert_eq!(f.page("").await["items"], json!([]));
    assert_eq!(
        f.client
            .get(format!("{}/admin/telegram", f.base))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        f.client
            .get(format!("{}/admin/session", f.base))
            .header("cookie", &f.cookie)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.client
            .post(format!("{}/admin/lock", f.base))
            .header("cookie", &f.cookie)
            .header("origin", &f.base)
            .header("x-ainbox-admin", "1")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(f.owner("").await.status(), 401);
    f.db.close().await;
}

#[tokio::test]
async fn owner_read_enforces_write_authorization_canonical_ids_and_no_store() {
    let f = Fixture::new().await;
    let producer = f.register("Auth fixture").await;
    let consumer =
        f.db.admin_create_inbox_client("No grants", &[])
            .await
            .unwrap();
    let notice = f
        .post(
            "/v1/notifications",
            &producer,
            json!({"externalId":"auth","title":"Auth","message":"Private"}),
        )
        .await;
    let id = format!("n:{}", notice["id"]);
    let url = format!("{}/admin/inbox/{id}/read", f.base);
    for token in [None, Some(producer.as_str()), Some(consumer.token.as_str())] {
        let mut request = f
            .client
            .put(&url)
            .header("origin", &f.base)
            .header("x-ainbox-admin", "1");
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    for request in [
        f.client
            .put(&url)
            .header("cookie", &f.cookie)
            .header("origin", "https://evil.example")
            .header("x-ainbox-admin", "1"),
        f.read_request(&id).header("host", "evil.example"),
        f.client
            .put(&url)
            .header("cookie", &f.cookie)
            .header("origin", &f.base),
        f.read_request(&id).header("sec-fetch-site", "cross-site"),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    for invalid in [
        "q:1",
        "n:0",
        "n:-1",
        "n:01",
        "n:+1",
        "n:9223372036854775808",
        "n:9223372036854775807",
        "bad",
    ] {
        let response = f.read_request(invalid).send().await.unwrap();
        assert_eq!(response.status(), 404, "{invalid}");
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    assert!(f.page("").await["items"][0]["readAtMillis"].is_null());
    f.mark(&id).await;
    f.db.close().await;
}

#[tokio::test]
async fn owner_read_is_shared_concurrently_idempotent_cross_inbox_and_persistent() {
    let f = Fixture::new().await;
    let a = f.register("A").await;
    let b = f.register("B").await;
    let one = f
        .post(
            "/v1/notifications",
            &a,
            json!({"externalId":"one","title":"One","message":"One"}),
        )
        .await;
    let two = f
        .post(
            "/v1/notifications",
            &b,
            json!({"externalId":"two","title":"Two","message":"Two"}),
        )
        .await;
    let three = f
        .post(
            "/v1/notifications",
            &a,
            json!({"externalId":"three","title":"Three","message":"Three"}),
        )
        .await;
    let probe = native::open(&f.path, true).await;
    let inbox: String = native::scalar(
        &probe,
        "SELECT c.inbox FROM consumers c JOIN notifications n ON n.publisher_id=c.id WHERE n.id=?1",
        vec![one["id"].as_i64().unwrap().into()],
    )
    .await
    .unwrap();
    probe.close().await.unwrap();
    let reader =
        f.db.admin_create_inbox_client(
            "Reader",
            &[InboxGrant {
                inbox,
                can_mark_read: true,
                ..InboxGrant::default()
            }],
        )
        .await
        .unwrap();
    let feed = || {
        f.client
            .get(format!("{}/v1/consumers/inbox", f.base))
            .bearer_auth(&reader.token)
            .send()
    };
    assert!(
        f.page("").await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["readAtMillis"].is_null())
    );
    assert!(
        feed().await.unwrap().json::<Value>().await.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["readAtMillis"].is_null())
    );
    let id = format!("n:{}", one["id"]);
    let (left, right) = tokio::join!(f.mark(&id), f.mark(&id));
    assert_eq!(left, right);
    assert_eq!(left, f.mark(&id).await);
    let consumer_receipt: Value = f
        .client
        .put(format!("{}/v1/consumers/inbox/{}/read", f.base, one["id"]))
        .bearer_auth(&reader.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(consumer_receipt["readAtMillis"], left["readAtMillis"]);
    let items = feed().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(
        items["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == one["id"])
            .unwrap()["readAtMillis"],
        left["readAtMillis"]
    );
    let reverse: Value = f
        .client
        .put(format!(
            "{}/v1/consumers/inbox/{}/read",
            f.base, three["id"]
        ))
        .bearer_auth(&reader.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        f.mark(&format!("n:{}", three["id"])).await["readAtMillis"],
        reverse["readAtMillis"]
    );
    let denied = f
        .client
        .put(format!("{}/v1/consumers/inbox/{}/read", f.base, two["id"]))
        .bearer_auth(&reader.token)
        .send()
        .await
        .unwrap()
        .status();
    assert!(denied == 403 || denied == 404);
    let second = f.mark(&format!("n:{}", two["id"])).await;
    assert_eq!(
        f.client
            .put(format!("{}/v1/consumers/inbox/{}/read", f.base, two["id"]))
            .bearer_auth(&reader.token)
            .send()
            .await
            .unwrap()
            .status(),
        denied
    );
    assert_eq!(
        feed().await.unwrap().json::<Value>().await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    f.db.close().await;
    let reopened = SqliteInbox::open(&f.path).await.unwrap();
    let page = reopened
        .workspace(&WorkspaceQuery::default())
        .await
        .unwrap();
    for (number, timestamp) in [
        (
            one["id"].as_i64().unwrap(),
            left["readAtMillis"].as_i64().unwrap(),
        ),
        (
            two["id"].as_i64().unwrap(),
            second["readAtMillis"].as_i64().unwrap(),
        ),
    ] {
        let entry = page
            .items
            .iter()
            .find(|i| i.id == format!("n:{number}"))
            .unwrap();
        assert_eq!(entry.read_at_millis, Some(timestamp));
        assert_eq!(entry.status, "read");
    }
    reopened.close().await;
}

// Whole source-action rows, not just status: read must never fabricate an answer or
// close/cancel a request or its delivery. Only the disposable fixture is inspected.
async fn action_snapshot(path: &std::path::Path) -> Vec<Vec<String>> {
    let probe = native::open(path, true).await;
    let result = probe
        .call(|connection| -> rusqlite::Result<Vec<Vec<String>>> {
            [
                "text_requests",
                "choice_requests",
                "integration_items",
                "notification_outbox",
            ]
            .iter()
            .map(|table| {
                let mut statement =
                    connection.prepare(&format!("SELECT * FROM {table} ORDER BY 1"))?;
                let count = statement.column_count();
                statement
                    .query_map([], |row| {
                        Ok((0..count)
                            .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                            .collect::<Vec<_>>()
                            .join("|"))
                    })?
                    .collect()
            })
            .collect()
        })
        .await
        .unwrap();
    probe.close().await.unwrap();
    result
}

#[tokio::test]
async fn owner_read_preserves_pending_answered_closed_actions_and_atomic_cleanup() {
    let f = Fixture::new().await;
    let token = f.register("Requests").await;
    for external in ["pending", "answered"] {
        let text = f
            .post(
                "/v1/text-requests",
                &token,
                json!({"externalId":external,"title":external,"message":"Text"}),
            )
            .await;
        if external == "answered" {
            f.post(
                &format!("/v1/text-requests/{}/reply", text["id"]),
                &token,
                json!({"text":"Unchanged answer"}),
            )
            .await;
        }
    }
    f.post("/v1/requests", &token, json!({"externalId":"choice","title":"Choice","message":"Choose","options":[{"id":"yes","label":"Yes"}]})).await;
    for external in ["typed", "closed"] {
        f.post("/v1/producers/current/events", &token, json!({"externalId":external,"state":"active","title":external,"message":"Typed question","sourceRef":{"sessionId":"ses_original","requestId":external},"question":{"fields":[{"key":"text","type":"text","title":"Answer","required":true}]}})).await;
    }
    f.post(
        "/v1/producers/current/events",
        &token,
        json!({"externalId":"closed","state":"obsolete","reason":"sourceClosed"}),
    )
    .await;
    let before = f.page("?history=true").await;
    assert_eq!(before["items"].as_array().unwrap().len(), 5);
    let actions = action_snapshot(&f.path).await;
    let pending = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["title"] == "pending")
        .unwrap();
    let probe = native::open(&f.path, false).await;
    native::batch(&probe, "CREATE TRIGGER fail_owner_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture cleanup failure'); END;").await.unwrap();
    let failed = f
        .read_request(pending["id"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(failed.status(), 503);
    assert_eq!(failed.headers()["cache-control"], "no-store");
    assert_eq!(
        f.page("?history=true").await,
        before,
        "failed cleanup rolls back mark"
    );
    native::batch(&probe, "DROP TRIGGER fail_owner_cleanup;")
        .await
        .unwrap();
    for item in before["items"].as_array().unwrap() {
        let receipt = f.mark(item["id"].as_str().unwrap()).await;
        assert_eq!(receipt, f.mark(item["id"].as_str().unwrap()).await);
    }
    let after = f.page("?history=true").await;
    for (old, new) in before["items"]
        .as_array()
        .unwrap()
        .iter()
        .zip(after["items"].as_array().unwrap())
    {
        let mut expected = old.clone();
        expected["readAtMillis"] = new["readAtMillis"].clone();
        // Existing workspace projection represents typed Producer events as notifications;
        // their actual lifecycle/question payload is checked by action_snapshot below.
        if expected["status"] == "unread" {
            expected["status"] = json!("read");
        }
        assert!(new["readAtMillis"].as_i64().unwrap() > 0);
        assert_eq!(&expected, new, "lifecycle is independent from shared read");
    }
    assert_eq!(action_snapshot(&f.path).await, actions);
    let cleanup: Vec<String> = native::scalars(
        &probe,
        "SELECT reason FROM telegram_cleanup_requests ORDER BY notification_id",
    )
    .await
    .unwrap();
    assert_eq!(cleanup, vec!["read", "answered", "obsolete"]);
    for item in after["items"].as_array().unwrap() {
        f.mark(item["id"].as_str().unwrap()).await;
    }
    assert_eq!(
        native::scalars::<String>(
            &probe,
            "SELECT reason FROM telegram_cleanup_requests ORDER BY notification_id"
        )
        .await
        .unwrap(),
        cleanup
    );
    probe.close().await.unwrap();
    f.db.close().await;
}

#[tokio::test]
async fn sqlite_workspace_keeps_full_text_all_inboxes_pagination_and_obsolete_history_after_reopen()
{
    let f = Fixture::new().await;
    let a = f.register("Source A").await;
    let b = f.register("Source B").await;
    let full = format!(
        "{}\n<script>data, not code</script> 😀",
        "Полный итог\n".repeat(1500)
    );
    let first = f
        .post(
            "/v1/notifications",
            &a,
            json!({"externalId":"first","title":"Full","message":full,"sessionId":"ses_a"}),
        )
        .await;
    let second = f.post("/v1/notifications", &b, json!({"externalId":"second","title":"Other","message":"Other source","sessionId":"ses_b"})).await;
    let event = json!({"state":"active","externalId":"native","title":"Done","message":"Native completion","sourceRef":{"sessionId":"ses_a","messageId":"msg_a"}});
    f.post("/v1/integrations/current/events", &a, event.clone())
        .await;
    f.post("/v1/integrations/current/events", &a, event).await;
    let page = f.page("?limit=1").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["message"], "Native completion");
    let cursor = page["nextBefore"].as_str().unwrap();
    let page = f.page(&format!("?before={cursor}&limit=1")).await;
    assert_eq!(page["items"][0]["id"], format!("n:{}", second["id"]));
    assert_eq!(page["items"][0]["source"], "Source B");
    let page = f
        .page(&format!(
            "?before={}&limit=1",
            page["nextBefore"].as_str().unwrap()
        ))
        .await;
    assert_eq!(page["items"][0]["id"], format!("n:{}", first["id"]));
    assert_eq!(page["items"][0]["message"], full);
    assert_eq!(page["items"][0]["sessionId"], "ses_a");
    assert_eq!(page["items"][0]["status"], "unread");
    assert!(page["nextBefore"].is_null());
    assert_eq!(
        f.page("?before=q:1").await["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let read: Value = f
        .client
        .get(format!("{}/v1/inbox", f.base))
        .bearer_auth(&a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        read["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["readAtMillis"].is_null())
    );
    f.post(
        "/v1/integrations/current/events",
        &a,
        json!({"state":"obsolete","externalId":"native","reason":"sourceContinued"}),
    )
    .await;
    assert_eq!(f.page("").await["items"].as_array().unwrap().len(), 2);
    let history = f.page("?history=true").await;
    assert_eq!(history["items"][0]["status"], "closed");
    f.db.close().await;
    let reopened = SqliteInbox::open(&f.path).await.unwrap();
    let saved = reopened
        .workspace(&WorkspaceQuery {
            history: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(saved.items.len(), 3);
    assert_eq!(saved.items[0].status, "closed");
    assert_eq!(saved.items[2].message, full);
    reopened.close().await;
}

#[tokio::test]
async fn sqlite_workspace_maps_explicit_request_kinds_and_hides_cancelled_not_answered() {
    let f = Fixture::new().await;
    let token = f.register("Requests").await;
    let text = f
        .post(
            "/v1/text-requests",
            &token,
            json!({"externalId":"text","title":"Text","message":"Question","sessionId":"ses_text"}),
        )
        .await;
    let text_id = text["id"].as_i64().unwrap();
    f.post(
        &format!("/v1/text-requests/{text_id}/reply"),
        &token,
        json!({"text":"Answer"}),
    )
    .await;
    let choice = f.post("/v1/requests", &token, json!({"externalId":"choice","title":"Choice","message":"Choose","options":[{"id":"yes","label":"Yes"}]})).await;
    let choice_id = choice["id"].as_i64().unwrap();
    let page = f.page("").await;
    assert_eq!(page["items"][0]["kind"], "choice");
    assert_eq!(page["items"][0]["status"], "pending");
    assert_eq!(page["items"][1]["kind"], "text");
    assert_eq!(page["items"][1]["status"], "answered");
    f.post(
        &format!("/v1/requests/{choice_id}/cancel"),
        &token,
        json!({}),
    )
    .await;
    assert_eq!(f.page("").await["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        f.page("?history=true").await["items"][0]["status"],
        "cancelled"
    );
    f.db.close().await;
}
