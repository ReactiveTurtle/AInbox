//! Real LocalAdmin/settings HTTP workflow + VK protocol fixture. No DB, credentials, real VK or model calls.
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{
        ServiceError,
        admin::{LocalAdmin, now},
        generate_token, token_hash,
        vk::{VkRepository, VkSettings},
    },
    vk::VkState,
    vk_api::VkApi,
};
use axum::{
    Json, Router,
    extract::{Form, Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const TOKEN: &str = "vk_fixture_community_token_never_real";

#[test]
fn vk_agent_contract_is_available_without_promising_delivery_or_secret_workarounds() {
    let instructions = include_str!("../AGENTS.md");
    let contract = include_str!("../docs/vk-settings.md");
    for required in [
        "docs/vk-settings.md",
        "Автодоставка и ответы VK НЕ включены",
        "не добавлять fallback poller",
        "Не принимать token в чате агента",
    ] {
        assert!(instructions.contains(required));
    }
    for required in [
        "pollingOwnershipConfirmed",
        "/admin/vk/pairing/confirm",
        "При 401",
        "при 409",
        "Недоступность AInbox/VK не разрешает локальный fallback",
        "настоящих VK/OpenCode запросов",
    ] {
        assert!(contract.contains(required));
    }
}
#[derive(Clone, Default)]
struct Secrets(Arc<Mutex<HashMap<String, String>>>);
impl SecretStore for Secrets {
    fn get(&self, n: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(n).cloned())
    }
    fn set(&self, n: &str, v: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(n.into(), v.into());
        Ok(())
    }
    fn delete(&self, n: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(n);
        Ok(())
    }
}
#[derive(Clone, Default)]
struct Repository(Arc<Mutex<(i64, VkState, bool)>>);
impl VkRepository for Repository {
    async fn vk_settings(&self) -> Result<(i64, VkState), ServiceError> {
        let s = self.0.lock().unwrap();
        Ok((s.0, s.1.clone()))
    }
    async fn save_vk_settings(&self, generation: i64, state: &VkState) -> Result<(), ServiceError> {
        let mut s = self.0.lock().unwrap();
        if s.2 {
            s.2 = false;
            return Err(ServiceError::Unavailable);
        }
        if s.0 != generation {
            return Err(ServiceError::Conflict);
        }
        s.0 += 1;
        s.1 = state.clone();
        Ok(())
    }
}
struct Fixture {
    origin: String,
    app_origin: String,
    secrets: Secrets,
    updates: Vec<Value>,
    sent: Vec<i64>,
    calls: Vec<String>,
    failure: Option<String>,
    code: i64,
    poll_failure: Option<i64>,
    server_override: Option<String>,
    missing_messages: bool,
    disabled: bool,
}
type Shared = Arc<Mutex<Fixture>>;
async fn api(
    State(f): State<Shared>,
    Path(method): Path<String>,
    Form(body): Form<HashMap<String, String>>,
) -> Json<Value> {
    let mut f = f.lock().unwrap();
    f.calls.push(method.clone());
    assert_eq!(body.get("v").map(String::as_str), Some("5.199"));
    if body.get("access_token").map(String::as_str) != Some(TOKEN)
        || f.failure.as_deref() == Some(&method)
    {
        return Json(
            json!({"error":{"error_code":f.code,"error_msg":format!("secret {TOKEN}"),"request_params":body}}),
        );
    }
    let value = match method.as_str() {
        "groups.getTokenPermissions" => {
            json!({"mask":4096,"permissions":[{"name":"messages","setting":if f.missing_messages {0}else{1}}]})
        }
        "groups.getById" => {
            assert_eq!(body["group_ids"], "123");
            json!({"groups":[{"id":123,"name":"Тестовое сообщество с длинным русским названием"}]})
        }
        "groups.getLongPollSettings" => {
            assert_eq!(body["group_id"], "123");
            json!({"is_enabled":!f.disabled,"api_version":"5.199","events":{"message_new":true}})
        }
        "groups.getLongPollServer" => {
            assert_eq!(body["group_id"], "123");
            json!({"server":f.server_override.clone().unwrap_or_else(||format!("{}/longpoll",f.origin)),"key":"private_long_poll_key","ts":"100"})
        }
        "messages.send" => {
            assert!(body["random_id"].parse::<i32>().unwrap() > 0);
            assert!(!body.contains_key("keyboard"));
            assert!(body["message"].starts_with("AInbox: тестовое сообщение."));
            assert_eq!(body["dont_parse_links"], "1");
            f.sent.push(body["peer_id"].parse().unwrap());
            json!(71)
        }
        _ => panic!("Unapproved VK method"),
    };
    Json(json!({"response":value}))
}
async fn longpoll(
    State(f): State<Shared>,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
) -> Json<Value> {
    let mut f = f.lock().unwrap();
    f.calls.push("BotsLongPoll".into());
    assert_eq!(query["act"], "a_check");
    assert_eq!(query["key"], "private_long_poll_key");
    assert_eq!(query["wait"], "10");
    if let Some(failed) = f.poll_failure.take() {
        return Json(json!({"failed":failed,"ts":"200"}));
    }
    Json(json!({"ts":"101","updates":std::mem::take(&mut f.updates)}))
}
fn update(code: &str, user: i64, peer: i64, group: i64, date: i64) -> Value {
    json!({"type":"message_new","group_id":group,"object":{"message":{"from_id":user,"peer_id":peer,"date":date,"out":0,"fwd_messages":[],"text":code}}})
}
async fn control(State(f): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    let mut f = f.lock().unwrap();
    if let Some(command) = body["command"].as_str() {
        f.updates.push(update(
            command,
            body["userId"].as_i64().unwrap_or(42),
            body["peerId"].as_i64().unwrap_or(42),
            body["groupId"].as_i64().unwrap_or(123),
            body["date"].as_i64().unwrap_or(now() / 1000),
        ));
    }
    if let Some(method) = body["failure"].as_str() {
        f.failure = (!method.is_empty()).then(|| method.into());
    }
    if let Some(code) = body["code"].as_i64() {
        f.code = code;
    }
    Json(json!({"sent":f.sent,"calls":f.calls}))
}
async fn grant(State(f): State<Shared>) -> Json<Value> {
    let f = f.lock().unwrap();
    let token = generate_token().unwrap();
    f.secrets
        .set(
            &format!("admin-grant:{}", f.app_origin),
            &json!({"hash":token_hash(&token),"expires":now()+60_000}).to_string(),
        )
        .unwrap();
    Json(json!({"grant":token}))
}
async fn telegram_status(
    State(admin): State<Arc<LocalAdmin<Secrets>>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ServiceError> {
    admin.authorize(&headers, false)?;
    Ok(Json(
        json!({"revision":null,"bot":null,"recipient":null,"pairing":null,"deliveryEnabled":false,"unknown":0,"watch":null}),
    ))
}
async fn inbox(
    State(admin): State<Arc<LocalAdmin<Secrets>>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ServiceError> {
    admin.authorize(&headers, false)?;
    Ok(Json(json!({"items":[],"nextBefore":null})))
}

#[tokio::test(flavor = "current_thread")]
async fn vk_connection_pairing_and_private_test_roundtrip() {
    let vk_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let vk_origin = format!("http://{}", vk_listener.local_addr().unwrap());
    let origin = format!("http://{}", app_listener.local_addr().unwrap());
    let secrets = Secrets::default();
    secrets
        .set("telegram:sentinel", "not-a-real-token")
        .unwrap();
    let repository = Repository::default();
    let fixture = Arc::new(Mutex::new(Fixture {
        origin: vk_origin.clone(),
        app_origin: origin.clone(),
        secrets: secrets.clone(),
        updates: vec![],
        sent: vec![],
        calls: vec![],
        failure: None,
        code: 5,
        poll_failure: None,
        server_override: None,
        missing_messages: false,
        disabled: false,
    }));
    let vk_app = Router::new()
        .route("/method/{method}", post(api))
        .route("/longpoll", get(longpoll))
        .route("/__fixture", post(control))
        .route("/__grant", get(grant))
        .with_state(fixture.clone());
    let vk_task = tokio::spawn(async move { axum::serve(vk_listener, vk_app).await.unwrap() });
    let admin = Arc::new(LocalAdmin::new(secrets.clone(), origin.clone()).unwrap());
    let create = || {
        Arc::new(VkSettings::new(
            repository.clone(),
            secrets.clone(),
            VkApi::loopback_fixture(vk_origin.clone()).unwrap(),
            admin.clone(),
        ))
    };
    let browser_routes = Router::new()
        .route("/admin/telegram", get(telegram_status))
        .route("/admin/inbox", get(inbox))
        .with_state(admin.clone());
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status":"ok"})) }))
        .merge(admin.clone().routes())
        .merge(create().routes())
        .merge(browser_routes);
    let app = ainbox::service::http::with_ui(
        app,
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/dist/workspace-verify/browser"),
    );
    let task = tokio::spawn(async move { axum::serve(app_listener, app).await.unwrap() });
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    assert_eq!(
        client
            .get(format!("{origin}/admin/vk"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let proof: Value = client
        .get(format!("{vk_origin}/__grant"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let unlocked = client
        .post(format!("{origin}/admin/unlock"))
        .header("origin", "null")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("grant={}", proof["grant"].as_str().unwrap()))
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
    let write = |method: reqwest::Method, suffix: &str, body: Value| {
        client
            .request(method, format!("{origin}/admin/vk{suffix}"))
            .header("cookie", &cookie)
            .header("origin", &origin)
            .header("x-ainbox-admin", "1")
            .json(&body)
    };
    let status = || {
        client
            .get(format!("{origin}/admin/vk"))
            .header("cookie", &cookie)
    };
    assert_eq!(
        client
            .put(format!("{origin}/admin/vk"))
            .header("cookie", &cookie)
            .header("origin", "https://evil.example")
            .json(&json!({"groupId":123,"token":TOKEN,"expectedRevision":null}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert!(fixture.lock().unwrap().calls.is_empty());
    let saved = write(
        reqwest::Method::PUT,
        "",
        json!({"groupId":123,"token":TOKEN,"expectedRevision":null}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(saved.status(), 200);
    assert_eq!(saved.headers()["cache-control"], "no-store");
    let saved: Value = saved.json().await.unwrap();
    let revision = saved["revision"].as_str().unwrap().to_owned();
    assert!(saved["recipient"].is_null());
    assert!(!saved.to_string().contains(TOKEN));
    assert!(!saved.to_string().contains("token_ref"));
    assert_eq!(fixture.lock().unwrap().calls.len(), 4);
    assert!(
        !fixture
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|s| s == "BotsLongPoll")
    );
    let durable = repository.vk_settings().await.unwrap().1;
    assert!(!serde_json::to_string(&durable).unwrap().contains(TOKEN));
    assert_eq!(
        secrets
            .get(&durable.connection.as_ref().unwrap().token_ref)
            .unwrap()
            .as_deref(),
        Some(TOKEN)
    );
    for method in [
        "groups.getTokenPermissions",
        "groups.getById",
        "groups.getLongPollSettings",
        "groups.getLongPollServer",
    ] {
        fixture.lock().unwrap().failure = Some(method.into());
        fixture.lock().unwrap().code = 15;
        let r = write(
            reqwest::Method::PUT,
            "",
            json!({"groupId":123,"token":TOKEN,"expectedRevision":revision}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), 502);
        let text = r.text().await.unwrap();
        assert!(text.contains(method) && text.contains("15"));
        assert!(
            !text.contains(TOKEN)
                && !text.contains("request_params")
                && !text.contains("private_long_poll_key")
        );
        assert_eq!(
            status()
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()["revision"],
            revision
        );
    }
    fixture.lock().unwrap().failure = None;
    for which in ["permission", "longpoll"] {
        fixture.lock().unwrap().missing_messages = which == "permission";
        fixture.lock().unwrap().disabled = which == "longpoll";
        let r = write(
            reqwest::Method::PUT,
            "",
            json!({"groupId":123,"token":TOKEN,"expectedRevision":revision}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), 502);
    }
    fixture.lock().unwrap().missing_messages = false;
    fixture.lock().unwrap().disabled = false;
    fixture.lock().unwrap().server_override = Some("https://evil.example/steal".into());
    assert_eq!(
        write(
            reqwest::Method::PUT,
            "",
            json!({"groupId":123,"token":TOKEN,"expectedRevision":revision})
        )
        .send()
        .await
        .unwrap()
        .status(),
        502
    );
    fixture.lock().unwrap().server_override = None;
    let secret_count = secrets.0.lock().unwrap().len();
    repository.0.lock().unwrap().2 = true;
    assert_eq!(
        write(
            reqwest::Method::PUT,
            "",
            json!({"groupId":123,"token":TOKEN,"expectedRevision":revision})
        )
        .send()
        .await
        .unwrap()
        .status(),
        503
    );
    assert_eq!(secrets.0.lock().unwrap().len(), secret_count);
    assert_eq!(
        write(reqwest::Method::POST, "/test", json!({"revision":revision}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        write(
            reqwest::Method::POST,
            "/pairing",
            json!({"revision":revision,"pollingOwnershipConfirmed":false})
        )
        .send()
        .await
        .unwrap()
        .status(),
        400
    );
    let started: Value = write(
        reqwest::Method::POST,
        "/pairing",
        json!({"revision":revision,"pollingOwnershipConfirmed":true}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let command = started["command"].as_str().unwrap();
    assert_eq!(command.len(), 39);
    assert!(
        !status()
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
            .contains(&command[7..])
    );
    fixture.lock().unwrap().updates = vec![
        update("/start wrong", 42, 42, 123, now() / 1000),
        update(command, 42, -42, 123, now() / 1000),
        update(command, 42, 42, 124, now() / 1000),
        update(command, 42, 42, 123, 1),
    ];
    let wrong: Value = write(
        reqwest::Method::POST,
        "/pairing/check",
        json!({"revision":revision}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert!(wrong["pairing"]["candidate"].is_null());
    fixture.lock().unwrap().updates = vec![
        update(command, 42, 42, 123, now() / 1000),
        update(command, 43, 43, 123, now() / 1000),
    ];
    let candidate: Value = write(
        reqwest::Method::POST,
        "/pairing/check",
        json!({"revision":revision}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(candidate["pairing"]["candidate"]["userId"], 42);
    assert!(candidate["recipient"].is_null());
    assert_eq!(
        write(reqwest::Method::POST, "/test", json!({"revision":revision}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let pairing = candidate["pairing"]["id"].as_str().unwrap();
    assert_eq!(
        write(
            reqwest::Method::POST,
            "/pairing/confirm",
            json!({"revision":revision,"pairingId":pairing,"userId":43,"peerId":43})
        )
        .send()
        .await
        .unwrap()
        .status(),
        400
    );
    for _ in 0..2 {
        assert_eq!(
            write(
                reqwest::Method::POST,
                "/pairing/confirm",
                json!({"revision":revision,"pairingId":pairing,"userId":42,"peerId":42})
            )
            .send()
            .await
            .unwrap()
            .status(),
            200
        );
    }
    let sent: Value = write(reqwest::Method::POST, "/test", json!({"revision":revision}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sent["messageId"], 71);
    assert_eq!(fixture.lock().unwrap().sent, vec![42]);
    // The PostgreSQL adapter uses this exact serialized state; this checks the encoding, not a real DB restart.
    let restored: VkState = serde_json::from_str(
        &serde_json::to_string(&repository.vk_settings().await.unwrap().1).unwrap(),
    )
    .unwrap();
    assert_eq!(restored.connection.unwrap().recipient.unwrap().peer_id, 42);
    let new_pair: Value = write(
        reqwest::Method::POST,
        "/pairing",
        json!({"revision":revision,"pollingOwnershipConfirmed":true}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert!(new_pair["settings"]["recipient"].is_null());
    for failed in [1, 2] {
        fixture.lock().unwrap().poll_failure = Some(failed);
        assert_eq!(
            write(
                reqwest::Method::POST,
                "/pairing/check",
                json!({"revision":revision})
            )
            .send()
            .await
            .unwrap()
            .status(),
            200
        );
    }
    fixture.lock().unwrap().poll_failure = Some(3);
    assert_eq!(
        write(
            reqwest::Method::POST,
            "/pairing/check",
            json!({"revision":revision})
        )
        .send()
        .await
        .unwrap()
        .status(),
        400
    );
    assert!(repository.vk_settings().await.unwrap().1.pairing.is_none());
    let _: Value = write(
        reqwest::Method::POST,
        "/pairing",
        json!({"revision":revision,"pollingOwnershipConfirmed":true}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    repository
        .0
        .lock()
        .unwrap()
        .1
        .pairing
        .as_mut()
        .unwrap()
        .expires = now() - 1;
    assert_eq!(
        write(
            reqwest::Method::POST,
            "/pairing/check",
            json!({"revision":revision})
        )
        .send()
        .await
        .unwrap()
        .status(),
        400
    );
    assert_eq!(
        write(
            reqwest::Method::POST,
            "/disconnect",
            json!({"revision":"stale"})
        )
        .send()
        .await
        .unwrap()
        .status(),
        409
    );
    assert_eq!(
        write(
            reqwest::Method::POST,
            "/disconnect",
            json!({"revision":revision})
        )
        .send()
        .await
        .unwrap()
        .status(),
        200
    );
    assert!(
        repository
            .vk_settings()
            .await
            .unwrap()
            .1
            .connection
            .is_none()
    );
    assert!(
        secrets
            .get(&durable.connection.unwrap().token_ref)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        secrets.get("telegram:sentinel").unwrap().as_deref(),
        Some("not-a-real-token")
    );
    if let Ok(playwright) = std::env::var("AINBOX_VK_BROWSER_PLAYWRIGHT") {
        let browser_origin = origin.clone();
        let browser_fixture = vk_origin.clone();
        let result = tokio::task::spawn_blocking(move || {
            std::process::Command::new("node")
                .arg("scripts/check-vk-ui.cjs")
                .arg(playwright)
                .arg(browser_origin)
                .arg(browser_fixture)
                .status()
                .unwrap()
        })
        .await
        .unwrap();
        assert!(
            result.success(),
            "Visible Chrome VK connection check failed"
        );
    }
    task.abort();
    vk_task.abort();
}
