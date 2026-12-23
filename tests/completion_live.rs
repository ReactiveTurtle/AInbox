//! Explicitly authorized real model check. Never prints credentials or source texts.
#![cfg(feature = "legacy-postgres")]
use ainbox::{inbox::InboxPage, postgres::PostgresInbox, service::generate_token};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::{
    env,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct OwnedServer(Option<Child>);
impl OwnedServer {
    fn stop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl Drop for OwnedServer {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn native(
    http: &Client,
    origin: &str,
    password: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, &'static str> {
    let deleting = method == Method::DELETE;
    let mut request = http
        .request(method, format!("{origin}{path}"))
        .basic_auth("opencode", Some(password));
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.map_err(|_| "Native request failed")?;
    if !response.status().is_success() {
        return Err("Native API rejected a test request");
    }
    if deleting {
        return Ok(Value::Null);
    }
    response
        .json()
        .await
        .map_err(|_| "Malformed native test response")
}

async fn inbox(
    http: &Client,
    api: &str,
    key: &str,
    history: bool,
) -> Result<InboxPage, &'static str> {
    let response = http
        .get(format!(
            "{api}/v1/inbox?limit=100&includeInactive={history}"
        ))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "Inbox GET failed")?;
    if !response.status().is_success() {
        return Err("Inbox GET was rejected");
    }
    response.json().await.map_err(|_| "Malformed Inbox page")
}

async fn wait_page(
    http: &Client,
    api: &str,
    key: &str,
    predicate: impl Fn(&InboxPage) -> bool,
) -> Result<InboxPage, &'static str> {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let page = inbox(http, api, key, false).await?;
            if predicate(&page) {
                return Ok(page);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .map_err(|_| "Completion lifecycle did not converge before the deadline")?
}

async fn start(
    server: &mut OwnedServer,
    api: &str,
    url: &str,
    native_connection: (&str, &str),
    key: &str,
    sessions: &[String],
    http: &Client,
) -> Result<(), &'static str> {
    let (origin, password) = native_connection;
    server.0 = Some(
        Command::new(env!("CARGO_BIN_EXE_ainbox"))
            .args(["serve", api.trim_start_matches("http://")])
            .env("AINBOX_DATABASE_URL", url)
            .env("AINBOX_OPENCODE_URL", origin)
            .env("AINBOX_OPENCODE_PASSWORD", password)
            .env("AINBOX_OPENCODE_CONSUMER_KEY", key)
            .env("AINBOX_OPENCODE_SESSIONS", sessions.join(","))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Cannot start owned AInbox test server")?,
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if server
                .0
                .as_mut()
                .unwrap()
                .try_wait()
                .map_err(|_| "Cannot inspect owned child")?
                .is_some()
            {
                return Err("Owned test API exited before readiness");
            }
            if http
                .get(format!("{api}/health"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| "Owned API readiness timed out")?
}

#[tokio::test]
#[ignore = "requires explicit model-call authorization and scripts/check-completion-lifecycle.ps1"]
async fn real_completion_continuation_restart_and_todograph_suppression() {
    let url = env::var("AINBOX_TEST_DATABASE_URL").expect("Select a dedicated test DB");
    let origin = env::var("AINBOX_TEST_OPENCODE_URL").expect("Select the native test server");
    let password = env::var("AINBOX_OPENCODE_PASSWORD").expect("Use protected native auth");
    assert_eq!(
        env::var("AINBOX_ALLOW_COMPLETION_MODEL_CALLS").as_deref(),
        Ok("3"),
        "Authorize up to three model calls explicitly"
    );
    let repository = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test database unavailable"));
    let scope = format!("live_completion_{}", &generate_token().unwrap()[7..23]);
    let (consumer_id, key) = repository
        .create_consumer("opencode", &scope, true, true)
        .await
        .unwrap();
    let http = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let mut sessions = Vec::new();
    let mut owned = OwnedServer(None);
    let result: Result<(), &'static str> = async {
        for managed in [false, true] {
            let created = native(&http, &origin, &password, Method::POST, "/api/session", Some(json!({
                "title":"AInbox isolated completion lifecycle check",
                "location":{"directory":env::current_dir().map_err(|_| "Cannot resolve test directory")?},
                "model":{"providerID":"openai","id":"gpt-6.1-sol","variant":"high"},
                "metadata":if managed {json!({"ainbox":{"createdBy":"todograph"}})} else {json!({})},
                "permissions":[{"action":"*","resource":"*","effect":"deny"}]
            }))).await?;
            let id = created["data"]["id"].as_str().filter(|id| id.starts_with("ses_")).ok_or("Missing test session ID")?.to_owned();
            sessions.push(id);
            if created["data"]["model"]["providerID"] != "openai" || created["data"]["model"]["id"] != "gpt-6.1-sol" || created["data"]["model"]["variant"] != "high" {
                return Err("Native service did not select the explicitly authorized test model");
            }
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| "Cannot reserve a test port")?;
        let api = format!("http://{}", listener.local_addr().map_err(|_| "Cannot read test port")?);
        drop(listener);
        start(&mut owned, &api, &url, (&origin, &password), &key, &sessions, &http).await?;
        let prompt = |marker: &str| json!({"text":format!("Do not call tools or change files. Reply with exactly this single line: {marker}")});
        native(&http, &origin, &password, Method::POST, &format!("/api/session/{}/prompt", sessions[0]), Some(prompt("AINBOX_FIRST_COMPLETION"))).await?;
        let first = wait_page(&http, &api, &key, |page| page.items.len() == 1).await?;
        let first_id = first.items[0].id;
        if first.items[0].session_id.as_deref() != Some(&sessions[0]) { return Err("First completion has a foreign session"); }
        let final_id = &first.items[0].completion.as_ref().ok_or("Missing native completion identity")?.message_id;
        let reference = native(&http, &origin, &password, Method::GET, &format!("/api/session/{}/message/{final_id}",sessions[0]), None).await?;
        let text = reference["data"]["content"].as_array().ok_or("Missing reference content")?.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n");
        if first.items[0].message != text || !text.contains("AINBOX_FIRST_COMPLETION") { return Err("First final text differs from native data"); }

        owned.stop();
        start(&mut owned, &api, &url, (&origin, &password), &key, &sessions, &http).await?;
        let after_restart = inbox(&http, &api, &key, false).await?;
        if after_restart.items.len() != 1 || after_restart.items[0].id != first_id { return Err("Restart lost or duplicated the completion"); }
        native(&http, &origin, &password, Method::POST, &format!("/api/session/{}/prompt",sessions[0]), Some(prompt("AINBOX_SECOND_COMPLETION"))).await?;
        wait_page(&http, &api, &key, |p| p.items.iter().all(|item| item.id != first_id)).await?;
        let second = wait_page(&http, &api, &key, |p| p.items.len() == 1 && p.items[0].id != first_id).await?;
        if !second.items[0].message.contains("AINBOX_SECOND_COMPLETION") { return Err("Wrong continued-session result"); }
        let history = inbox(&http, &api, &key, true).await?;
        if history.items.len() != 2 || history.items[0].superseded_at_millis.is_none() || history.items[0].read_at_millis.is_some() {
            return Err("Continuation did not preserve inactive unread history");
        }

        native(&http, &origin, &password, Method::POST, &format!("/api/session/{}/prompt",sessions[1]), Some(prompt("AINBOX_MANAGED_COMPLETION"))).await?;
        let revision = tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let state = native(&http,&origin,&password,Method::GET,&format!("/api/session/{}",sessions[1]),None).await?;
                if state["data"]["outcome"] == "failed" { return Err("Managed test model execution failed"); }
                if state["data"]["outcome"] == "succeeded" { return state["data"]["time"]["updated"].as_i64().ok_or("Missing native revision"); }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }).await.map_err(|_| "Managed completion timed out")??;
        let pool = sqlx::PgPool::connect(&url).await.map_err(|_| "Test DB verification failed")?;
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let observed: Option<i64> = sqlx::query_scalar("SELECT revision FROM ainbox.opencode_observations WHERE publisher_id=$1 AND session_id=$2 AND created_by_todograph")
                    .bind(consumer_id).bind(&sessions[1]).fetch_optional(&pool).await.map_err(|_| "Cannot verify managed reconciliation")?;
                if observed.is_some_and(|v| v >= revision) { return Ok::<(), &'static str>(()); }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }).await.map_err(|_| "Managed final state was not reconciled")??;
        if inbox(&http,&api,&key,true).await?.items.len() != 2 { return Err("TodoGraph completion was published"); }
        std::fs::create_dir_all("artifacts/completion-live").map_err(|_| "Cannot save live evidence")?;
        std::fs::write("artifacts/completion-live/result.json", json!({"result":"PASS","modelCalls":3,"firstCompletion":true,"exactNativeText":true,"preservedAfterRestart":true,"oldCompletionHidden":true,"unreadHistoryPreserved":true,"newCompletion":true,"todographSuppressed":true}).to_string()).map_err(|_| "Cannot save live report")?;
        Ok(())
    }.await;
    drop(owned);
    let mut cleanup_ok = repository.revoke_consumer(consumer_id).await.is_ok();
    for id in &sessions {
        let _ = native(
            &http,
            &origin,
            &password,
            Method::POST,
            &format!("/api/session/{id}/interrupt?resume=false"),
            None,
        )
        .await;
        cleanup_ok &= native(
            &http,
            &origin,
            &password,
            Method::DELETE,
            &format!("/api/session/{id}"),
            None,
        )
        .await
        .is_ok();
    }
    assert!(cleanup_ok, "Owned test resource cleanup failed");
    assert!(result.is_ok(), "{}", result.unwrap_err());
    println!(
        "LIVE_COMPLETION_PASS model_calls=3 restart=true supersession=true managed_suppression=true cleanup=true"
    );
}
