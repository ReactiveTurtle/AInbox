//! Disposable native SQLite and real loopback HTTP; Memory LocalAdmin only.
use ainbox::{
    secrets::SecretStore,
    service::{
        InboxService, ServiceError,
        admin::{LocalAdmin, now},
        generate_token, http, integration_admin,
        integration_admin::{IntegrationAdminRepository, MAX_SAFE_INTEGER},
        token_hash,
    },
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, RequestBuilder, Response};
use serde_json::{Value, json};
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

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
    client: Client,
    cookie: String,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/integration-policy")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        Self::at(folder.join("policy.sqlite3")).await
    }
    async fn at(path: PathBuf) -> Self {
        let db = SqliteInbox::open(&path).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let secrets = Memory::default();
        let grant = generate_token().unwrap();
        secrets
            .set(
                &format!("admin-grant:{base}"),
                &json!({"hash":token_hash(&grant),"expires":now()+60_000}).to_string(),
            )
            .unwrap();
        let admin = Arc::new(LocalAdmin::new(secrets, base.clone()).unwrap());
        let app = http::core_router(InboxService::new(db.clone()))
            .merge(admin.clone().routes())
            .merge(integration_admin::routes(db.clone(), admin));
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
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
            client,
            cookie,
            task,
        }
    }
    fn owner(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("origin", &self.base)
            .header("x-ainbox-admin", "1")
    }
    fn update(&self, id: i64, enabled: bool, revision: i64) -> RequestBuilder {
        self.owner(Method::PUT, &policy_path(id))
            .json(&json!({"includeChildSessions":enabled,"expectedRevision":revision}))
    }
    async fn register(&self, name: &str) -> Value {
        let response = self
            .client
            .post(format!("{}/v1/integrations", self.base))
            .json(&json!({"name":name,"apiBaseUrl":"http://127.0.0.1:6300/private-provider/"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        response.json().await.unwrap()
    }
    async fn current_response(&self, token: &str) -> Response {
        self.client
            .get(format!("{}/v1/integrations/current", self.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
    async fn current(&self, token: &str) -> Value {
        let response = self.current_response(token).await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        response.json().await.unwrap()
    }
    async fn stop(&self) {
        self.task.abort();
        self.db.close().await;
    }
    async fn dispose(&self) {
        self.stop().await;
        let folder = self.path.parent().unwrap();
        assert_eq!(
            folder.parent().unwrap().file_name().unwrap(),
            "integration-policy"
        );
        std::fs::remove_dir_all(folder).unwrap();
    }
}
fn policy_path(id: i64) -> String {
    format!("/admin/integrations/{id}/notification-policy")
}

#[tokio::test]
async fn global_completion_default_is_shared_cas_protected_and_survives_reopen() {
    let f = Fixture::new().await;
    let a = f.register("Project A").await;
    let b = f.register("Project B").await;
    let read = |token: String| {
        f.client
            .get(format!("{}/v1/producers/current/completion-policy", f.base))
            .bearer_auth(token)
    };
    let initial = json!({"enabled":true,"revision":0,"enabledSinceMillis":0});
    for token in [a["token"].as_str().unwrap(), b["token"].as_str().unwrap()] {
        let response = read(token.into()).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.json::<Value>().await.unwrap(), initial);
    }
    let response = f
        .owner(Method::PUT, "/admin/completion-policy")
        .json(&json!({"enabled":false,"expectedRevision":0}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let off = response.json::<Value>().await.unwrap();
    assert_eq!(
        off,
        json!({"enabled":false,"revision":1,"enabledSinceMillis":null})
    );
    assert_eq!(
        read(b["token"].as_str().unwrap().into())
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        off
    );
    assert_eq!(
        f.owner(Method::PUT, "/admin/completion-policy")
            .json(&json!({"enabled":false,"expectedRevision":0}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        f.owner(Method::PUT, "/admin/completion-policy")
            .json(&json!({"enabled":false,"expectedRevision":1}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        off
    );
    let response = f
        .owner(Method::PUT, "/admin/completion-policy")
        .json(&json!({"enabled":true,"expectedRevision":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let on = response.json::<Value>().await.unwrap();
    assert_eq!(on["revision"], 2);
    assert!(on["enabledSinceMillis"].as_i64().unwrap() > 0);
    f.stop().await;
    let reopened = Fixture::at(f.path.clone()).await;
    assert_eq!(
        reopened
            .owner(Method::GET, "/admin/completion-policy")
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        on
    );
    assert_eq!(
        reopened.current(a["token"].as_str().unwrap()).await["includeChildSessions"],
        false
    );
    reopened.dispose().await;
}

#[tokio::test]
async fn global_completion_policy_does_not_grant_owner_or_other_role_access() {
    let f = Fixture::new().await;
    let producer = f.register("Project").await;
    let path = format!("{}/v1/producers/current/completion-policy", f.base);
    assert_eq!(f.client.get(&path).send().await.unwrap().status(), 401);
    assert_eq!(
        f.client
            .get(&path)
            .bearer_auth(producer["token"].as_str().unwrap())
            .header("origin", &f.base)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.client
            .get(&path)
            .bearer_auth(producer["token"].as_str().unwrap())
            .header("sec-fetch-site", "same-origin")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let client = f
        .client
        .post(format!("{}/v1/consumers", f.base))
        .json(&json!({"name":"Viewer"}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        f.client
            .get(&path)
            .bearer_auth(client["token"].as_str().unwrap())
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.client
            .put(format!("{}/admin/completion-policy", f.base))
            .bearer_auth(producer["token"].as_str().unwrap())
            .json(&json!({"enabled":false,"expectedRevision":0}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let invalid = f
        .owner(Method::PUT, "/admin/completion-policy")
        .json(&json!({"enabled":false,"expectedRevision":-1}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 400);
    assert_eq!(
        f.owner(Method::GET, "/admin/completion-policy")
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["revision"],
        0
    );
    f.client
        .delete(format!("{}/v1/producers/current", f.base))
        .bearer_auth(producer["token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(
        f.client
            .get(&path)
            .bearer_auth(producer["token"].as_str().unwrap())
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    f.dispose().await;
}
fn replace_header(
    request: RequestBuilder,
    name: &'static str,
    value: &'static str,
) -> RequestBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(name, value.parse().unwrap());
    let request = request.headers(headers);
    assert_eq!(
        request
            .try_clone()
            .unwrap()
            .build()
            .unwrap()
            .headers()
            .get_all(name)
            .iter()
            .count(),
        1
    );
    request
}
async fn committed(request: RequestBuilder, id: i64, name: &str, enabled: bool, revision: i64) {
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"id":id,"name":name,"includeChildSessions":enabled,"revision":revision})
    );
}

#[tokio::test]
async fn owner_policy_transitions_source_scope_and_restart() {
    let f = Fixture::new().await;
    let a = f.register("Self asserted 😀").await;
    let b = f.register("Other").await;
    let id = a["id"].as_i64().unwrap();
    let token = a["token"].as_str().unwrap();
    let other = b["token"].as_str().unwrap();
    let current = f.current(token).await;
    assert_eq!(current["id"], id);
    assert_eq!(current["includeChildSessions"], false);
    assert_eq!(current["enabledSinceMillis"], Value::Null);
    assert_eq!(current.as_object().unwrap().len(), 6);
    assert!(!current.to_string().contains(token));
    let list = f
        .owner(Method::GET, "/admin/integrations")
        .send()
        .await
        .unwrap();
    assert_eq!(list.headers()["cache-control"], "no-store");
    assert_eq!(
        list.json::<Value>().await.unwrap(),
        json!([
            {"id":id,"name":"Self asserted 😀","includeChildSessions":false,"revision":0},
            {"id":b["id"],"name":"Other","includeChildSessions":false,"revision":0}
        ])
    );
    committed(f.update(id, false, 0), id, "Self asserted 😀", false, 0).await;
    let before = now();
    committed(f.update(id, true, 0), id, "Self asserted 😀", true, 1).await;
    let first = f.current(token).await["enabledSinceMillis"]
        .as_i64()
        .unwrap();
    assert!((before..=now()).contains(&first));
    assert!((1..=MAX_SAFE_INTEGER).contains(&first));
    committed(f.update(id, true, 1), id, "Self asserted 😀", true, 1).await;
    assert_eq!(f.current(token).await["enabledSinceMillis"], first);
    assert_eq!(f.update(id, true, 0).send().await.unwrap().status(), 409);
    assert_eq!(f.current(other).await["includeChildSessions"], false);
    assert_eq!(f.current(other).await["enabledSinceMillis"], Value::Null);
    committed(f.update(id, false, 1), id, "Self asserted 😀", false, 2).await;
    assert_eq!(f.current(token).await["enabledSinceMillis"], Value::Null);
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    committed(f.update(id, true, 2), id, "Self asserted 😀", true, 3).await;
    let cutoff = f.current(token).await["enabledSinceMillis"]
        .as_i64()
        .unwrap();
    assert!(cutoff > first);
    f.stop().await;
    let restarted = Fixture::at(f.path.clone()).await;
    assert_eq!(restarted.current(token).await["enabledSinceMillis"], cutoff);
    committed(
        restarted.update(id, true, 3),
        id,
        "Self asserted 😀",
        true,
        3,
    )
    .await;
    assert_eq!(
        restarted
            .client
            .delete(format!("{}/v1/integrations/current", restarted.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(restarted.current_response(token).await.status(), 401);
    assert_eq!(
        restarted
            .update(id, false, 3)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let list: Value = restarted
        .owner(Method::GET, "/admin/integrations")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], b["id"]);
    restarted.dispose().await;
}

#[tokio::test]
async fn concurrent_expected_revision_has_one_winner_across_independent_connections() {
    let f = Fixture::new().await;
    let registration = f.register("Concurrent").await;
    let id = registration["id"].as_i64().unwrap();
    let other = Fixture::at(f.path.clone()).await;
    let (a, b) = tokio::join!(
        f.update(id, true, 0).send(),
        other.update(id, true, 0).send()
    );
    let mut statuses = [a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    let snapshot = f.current(registration["token"].as_str().unwrap()).await;
    assert_eq!(
        other.update(id, false, 0).send().await.unwrap().status(),
        409
    );
    assert_eq!(
        f.current(registration["token"].as_str().unwrap()).await,
        snapshot
    );
    other.stop().await;
    f.dispose().await;
}

#[tokio::test]
async fn strict_owner_body_host_origin_cookie_and_headers_no_bearer_admin() {
    let f = Fixture::new().await;
    let registration = f.register("Strict").await;
    let id = registration["id"].as_i64().unwrap();
    let token = registration["token"].as_str().unwrap();
    let path = policy_path(id);
    for (body, status) in [
        (
            json!({"includeChildSessions":true,"expectedRevision":0,"enabledSinceMillis":1}),
            422,
        ),
        (
            json!({"includeChildSessions":true,"expectedRevision":0,"extra":false}),
            422,
        ),
        (
            json!({"includeChildSessions":"true","expectedRevision":0}),
            422,
        ),
        (
            json!({"includeChildSessions":true,"expectedRevision":0.5}),
            422,
        ),
        (
            json!({"includeChildSessions":true,"expectedRevision":"0"}),
            422,
        ),
        (
            json!({"includeChildSessions":true,"expectedRevision":null}),
            422,
        ),
        (json!({"includeChildSessions":true}), 422),
        (
            json!({"includeChildSessions":null,"expectedRevision":0}),
            422,
        ),
        (
            json!({"includeChildSessions":true,"expectedRevision":-1}),
            400,
        ),
        (
            json!({"includeChildSessions":true,"expectedRevision":MAX_SAFE_INTEGER+1}),
            400,
        ),
    ] {
        let response = f
            .owner(Method::PUT, &path)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{body}");
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    for bad_id in [0, -1] {
        assert_eq!(
            f.update(bad_id, true, 0).send().await.unwrap().status(),
            400
        );
    }
    assert_eq!(
        f.update(i64::MAX, true, 0).send().await.unwrap().status(),
        404
    );
    assert_eq!(
        f.owner(
            Method::PUT,
            "/admin/integrations/not-an-id/notification-policy"
        )
        .json(&json!({"includeChildSessions":true,"expectedRevision":0}))
        .send()
        .await
        .unwrap()
        .status(),
        400
    );
    for (header, value, status) in [
        ("origin", "http://foreign.invalid", 403),
        ("host", "foreign.invalid", 403),
        ("sec-fetch-site", "cross-site", 403),
        ("x-ainbox-admin", "0", 403),
        ("cookie", "ainbox_admin=invalid", 401),
    ] {
        assert_eq!(
            replace_header(f.update(id, true, 0), header, value)
                .send()
                .await
                .unwrap()
                .status(),
            status
        );
    }
    // Missing Origin / X-header / Cookie, one at a time (not duplicate headers).
    for missing in ["origin", "x-ainbox-admin", "cookie"] {
        let mut request = f.update(id, true, 0).build().unwrap();
        request.headers_mut().remove(missing);
        assert_eq!(
            f.client.execute(request).await.unwrap().status(),
            if missing == "cookie" { 401 } else { 403 }
        );
    }
    for (method, route) in [
        (Method::GET, "/admin/integrations".to_owned()),
        (Method::PUT, path),
    ] {
        let mut request = f
            .client
            .request(method, format!("{}{route}", f.base))
            .bearer_auth(token)
            .header("origin", &f.base)
            .header("x-ainbox-admin", "1");
        if route.ends_with("notification-policy") {
            request = request.json(&json!({"includeChildSessions":true,"expectedRevision":0}));
        }
        assert_eq!(request.send().await.unwrap().status(), 401);
    }
    assert_eq!(f.current(token).await["includeChildSessions"], false);
    committed(f.update(id, false, 0), id, "Strict", false, 0).await;
    // Existing source read authorization remains required; no policy query for another ID.
    let (_, ordinary) =
        f.db.create_consumer("Ordinary", "personal", true, true)
            .await
            .unwrap();
    assert_eq!(f.current_response(&ordinary).await.status(), 404);
    assert_eq!(
        f.client
            .get(format!(
                "{}/v1/integrations/{id}/notification-policy",
                f.base
            ))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let schema: Value = f
        .client
        .get(format!("{}/api-docs/openapi.json", f.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        schema["components"]["schemas"]["IntegrationInfo"]["properties"]["includeChildSessions"]
            .is_object()
    );
    assert!(
        schema["components"]["schemas"]["IntegrationInfo"]["properties"]["enabledSinceMillis"]
            .is_object()
    );
    assert!(schema["components"]["securitySchemes"]["adminBearer"].is_null());
    f.dispose().await;
}

#[tokio::test]
async fn repository_revision_limit_is_checked_without_partial_writes() {
    let f = Fixture::new().await;
    let registration = f.register("Limit").await;
    let id = registration["id"].as_i64().unwrap();
    let connection = tokio_rusqlite::Connection::open(&f.path).await.unwrap();
    connection
        .call(move |c| {
            c.execute(
                "UPDATE integrations SET notification_policy_revision=?1 WHERE consumer_id=?2",
                rusqlite::params![MAX_SAFE_INTEGER, id],
            )
        })
        .await
        .unwrap();
    assert!(matches!(
        f.db.set_integration_policy(id, true, MAX_SAFE_INTEGER)
            .await,
        Err(ServiceError::Conflict)
    ));
    committed(
        f.update(id, false, MAX_SAFE_INTEGER),
        id,
        "Limit",
        false,
        MAX_SAFE_INTEGER,
    )
    .await;
    assert_eq!(
        f.current(registration["token"].as_str().unwrap()).await["enabledSinceMillis"],
        Value::Null
    );
    connection.close().await.unwrap();
    f.dispose().await;
}

#[tokio::test]
async fn source_without_read_permission_cannot_read_its_own_policy() {
    let f = Fixture::new().await;
    let registration = f.register("Publish only fixture").await;
    let id = registration["id"].as_i64().unwrap();
    let token = registration["token"].as_str().unwrap();
    committed(f.update(id, true, 0), id, "Publish only fixture", true, 1).await;
    // Test-owned database only: no new public permission mutation endpoint.
    let probe = native::open(&f.path, false).await;
    native::execute(
        &probe,
        "UPDATE consumers SET can_read=0 WHERE id=?1",
        vec![id.into()],
    )
    .await
    .unwrap();
    let response = f.current_response(token).await;
    assert_eq!(response.status(), 403);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: Value = response.json().await.unwrap();
    assert!(body.get("includeChildSessions").is_none());
    assert!(body.get("enabledSinceMillis").is_none());
    assert!(!body.to_string().contains(token));
    probe.close().await.unwrap();
    f.dispose().await;
}

#[tokio::test]
async fn authentic_pre_policy_file_upgrades_through_production_adapter_without_loss() {
    use sha2::{Digest, Sha256, Sha384};
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/integration-policy")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("policy.sqlite3");
    let old = native::open(&path, false).await;
    // Historical six assets only, with their original SHA384 SQLx history. Never
    // create the current schema and delete migration records to simulate an old file.
    native::old_prefix(&old, 6).await;
    assert_eq!(native::scalar::<i64>(&old, "SELECT count(*) FROM pragma_table_info('integrations') WHERE name IN ('child_sessions_enabled_since_millis','notification_policy_revision')", vec![]).await.unwrap(), 0);
    let token = generate_token().unwrap();
    native::execute(&old, "INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(41,'Historical source','historical inbox',?1,1,1)", vec![token_hash(&token).into()]).await.unwrap();
    native::batch(&old, "INSERT INTO integrations VALUES(41,'http://127.0.0.1:6300/provider/',123); INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(7,41,'old','Old','Preserved 😀',123,456); INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(7,'read'); UPDATE _sqlx_migrations SET installed_on='2000-01-01 00:00:00',execution_time=123;").await.unwrap();
    let snapshots = old.call(|c| -> rusqlite::Result<Vec<(String, Vec<String>)>> {
        let tables = c.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*' ORDER BY name")?.query_map([], |r| r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
        tables.iter().map(|table| {
            let columns = c.prepare(&format!("PRAGMA table_info(\"{table}\")"))?.query_map([], |r| r.get::<_,String>(1))?.collect::<Result<Vec<_>,_>>()?;
            let projection = columns.iter().map(|column| format!("quote(\"{column}\")")).collect::<Vec<_>>().join(" || '|' || ");
            let filter = if table == "_sqlx_migrations" { " WHERE version<=202612140001" } else { "" };
            let query = format!("SELECT {projection} FROM \"{table}\"{filter} ORDER BY 1");
            let rows = c.prepare(&query)?.query_map([], |r| r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
            Ok((query,rows))
        }).collect()
    }).await.unwrap();
    old.close().await.unwrap();
    // Keep an authentic corrupt pre-policy file too, before any production upgrade.
    let corrupt_path = folder.join("corrupt.sqlite3");
    std::fs::copy(&path, &corrupt_path).unwrap();
    let corrupt = native::open(&corrupt_path, false).await;
    native::execute(
        &corrupt,
        "UPDATE _sqlx_migrations SET checksum=X'00' WHERE version=202612140001",
        vec![],
    )
    .await
    .unwrap();
    corrupt.close().await.unwrap();
    let corrupt_before = Sha256::digest(std::fs::read(&corrupt_path).unwrap());
    assert!(SqliteInbox::open(&corrupt_path).await.is_err());
    assert_eq!(
        corrupt_before,
        Sha256::digest(std::fs::read(&corrupt_path).unwrap())
    );

    let upgraded = SqliteInbox::open(&path).await.unwrap();
    let probe = native::open(&path, true).await;
    for (query, before) in snapshots {
        assert_eq!(
            native::scalars::<String>(&probe, &query).await.unwrap(),
            before,
            "{query}"
        );
    }
    assert_eq!(
        native::scalar::<i64>(&probe, "PRAGMA application_id", vec![])
            .await
            .unwrap(),
        0x4149_4e42
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM _sqlx_migrations", vec![])
            .await
            .unwrap(),
        12
    );
    assert_eq!(
        native::scalar::<Vec<u8>>(
            &probe,
            "SELECT checksum FROM _sqlx_migrations WHERE version=202612230001",
            vec![]
        )
        .await
        .unwrap(),
        Sha384::digest(include_bytes!(
            "../migrations/sqlite/202612230001_completion_policy.sql"
        ))
        .to_vec()
    );
    assert_eq!(
        native::scalar::<Vec<u8>>(
            &probe,
            "SELECT checksum FROM _sqlx_migrations WHERE version=202612160001",
            vec![]
        )
        .await
        .unwrap(),
        Sha384::digest(include_bytes!(
            "../migrations/sqlite/202612160001_integration_notification_policy.sql"
        ))
        .to_vec()
    );
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT notification_policy_revision FROM integrations WHERE consumer_id=41",
            vec![]
        )
        .await
        .unwrap(),
        0
    );
    probe.close().await.unwrap();
    upgraded.close().await;
    // Reopen over HTTP: the original key still resolves the original source/inbox.
    let f = Fixture::at(path).await;
    let current = f.current(&token).await;
    assert_eq!(current["id"], 41);
    assert_eq!(current["name"], "Historical source");
    assert_eq!(current["includeChildSessions"], false);
    assert_eq!(current["enabledSinceMillis"], Value::Null);

    let foreign_path = folder.join("foreign.sqlite3");
    let foreign = native::open(&foreign_path, false).await;
    native::batch(
        &foreign,
        "CREATE TABLE unrelated(body TEXT); INSERT INTO unrelated VALUES('untouched');",
    )
    .await
    .unwrap();
    foreign.close().await.unwrap();
    let foreign_before = Sha256::digest(std::fs::read(&foreign_path).unwrap());
    assert!(SqliteInbox::open(&foreign_path).await.is_err());
    assert_eq!(
        foreign_before,
        Sha256::digest(std::fs::read(&foreign_path).unwrap())
    );
    f.dispose().await;
}
