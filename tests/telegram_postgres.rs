//! Opt-in isolated UI/API/PostgreSQL scenario. Never contacts real Telegram or OpenCode.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    postgres::PostgresInbox,
    secrets::{SecretStore, WindowsSecrets},
    service::{
        InboxService,
        admin::LocalAdmin,
        admin::{now, prepare_grant},
        http,
        telegram::TelegramSettings,
    },
    telegram_api::TelegramApi,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::post,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "123456:ainbox_fixture_token_not_a_real_bot";
#[derive(Default)]
struct Fixture {
    webhook: bool,
    conflict: bool,
    fail: bool,
    updates: Vec<Value>,
    sent: Vec<i64>,
    calls: Vec<String>,
}
async fn api(
    State(f): State<Arc<Mutex<Fixture>>>,
    Path((bot, method)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let mut f = f.lock().unwrap();
    f.calls.push(method.clone());
    if bot != format!("bot{TOKEN}") {
        return Json(json!({"ok":false,"error_code":401,"description":"must never be exposed"}));
    }
    if f.fail {
        return Json(json!({"ok":false,"error_code":500,"description":"sensitive upstream error"}));
    }
    let result = match method.as_str() {
        "getMe" => {
            json!({"id":123456,"is_bot":true,"username":"ainbox_fixture_bot","first_name":"AInbox Fixture"})
        }
        "getWebhookInfo" => json!({"url":if f.webhook {"https://existing.example/hook"} else {""}}),
        "getUpdates" => {
            if f.conflict {
                return Json(json!({"ok":false,"error_code":409}));
            }
            assert_eq!(body["allowed_updates"], json!(["message"]));
            assert_eq!(body["timeout"], 10);
            json!(f.updates.iter().filter(|u| u["update_id"].as_i64().unwrap() >= body["offset"].as_i64().unwrap()).cloned().collect::<Vec<_>>())
        }
        "sendMessage" => {
            f.sent.push(body["chat_id"].as_i64().unwrap());
            json!({"message_id":1})
        }
        _ => panic!("Unapproved Bot API method"),
    };
    Json(json!({"ok":true,"result":result}))
}
async fn control(State(f): State<Arc<Mutex<Fixture>>>, Json(body): Json<Value>) -> Json<Value> {
    let mut f = f.lock().unwrap();
    if let Some(v) = body["webhook"].as_bool() {
        f.webhook = v;
    }
    if let Some(v) = body["conflict"].as_bool() {
        f.conflict = v;
    }
    if let Some(v) = body["fail"].as_bool() {
        f.fail = v;
    }
    if let Some(command) = body["command"].as_str() {
        let id = f.updates.len() as i64 + 1;
        f.updates.push(json!({"update_id":id,"message":{"from":{"id":body["userId"],"is_bot":false,"first_name":body["name"]},"chat":{"id":body["chatId"],"type":body["chatType"].as_str().unwrap_or("private")},"date":body["date"].as_i64().unwrap_or(now()/1000),"text":command}}));
    }
    Json(json!({"sent":f.sent,"calls":f.calls}))
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "Requires the dedicated AInbox test database, Windows Credential Manager and optional visible Chrome"]
async fn isolated_telegram_settings_with_postgres_and_optional_chrome() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL")
        .expect("Explicit dedicated test database required");
    let repository = PostgresInbox::connect(&url).await.unwrap();
    let (_, initial) = repository.telegram_settings().await.unwrap();
    assert!(
        initial.connection.is_none(),
        "Use an unconfigured dedicated test database, never overwrite a configured bot"
    );
    let fixture = Arc::new(Mutex::new(Fixture::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fixture_origin = format!("http://{}", listener.local_addr().unwrap());
    let fixture_task = tokio::spawn({
        let routes = Router::new()
            .route("/{bot}/{method}", post(api))
            .route("/__fixture", post(control))
            .with_state(fixture.clone());
        async move { axum::serve(listener, routes).await.unwrap() }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let admin = Arc::new(LocalAdmin::new(WindowsSecrets, origin.clone()).unwrap());
    let settings = Arc::new(TelegramSettings::new(
        repository.clone(),
        WindowsSecrets,
        TelegramApi::loopback_fixture(fixture_origin.clone()).unwrap(),
        admin.clone(),
    ));
    let routes = http::with_ui(
        http::router(InboxService::new(repository.clone()))
            .merge(ainbox::service::workspace::routes(
                repository.clone(),
                admin.clone(),
            ))
            .merge(admin.routes())
            .merge(settings.routes()),
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/dist/ainbox-web/browser"),
    );
    let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    assert_eq!(
        client
            .get(format!("{origin}/admin/telegram"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    if let Ok(playwright) = std::env::var("AINBOX_BROWSER_PLAYWRIGHT") {
        // Keep the async HTTP host alive while Chrome automation executes in a blocking task.
        let browser_origin = origin.clone();
        let browser_fixture = fixture_origin.clone();
        let status = tokio::task::spawn_blocking(move || {
            std::process::Command::new("node")
                .arg("scripts/check-telegram-ui.cjs")
                .arg(playwright)
                .arg(browser_origin)
                .arg(browser_fixture)
                .status()
                .unwrap()
        })
        .await
        .unwrap();
        assert!(
            status.success(),
            "Visible Chrome scenario failed; inspect artifacts/telegram-settings/browser"
        );
    } else {
        // Direct HTTP functional scenario uses a fake grant only; never prints its content.
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts/telegram-settings");
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join(format!(
            "{}.html",
            ainbox::service::generate_token().unwrap()
        ));
        prepare_grant(&WindowsSecrets, &origin, &file).unwrap();
        let html = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let grant = html
            .split("name=grant value=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let response = client
            .post(format!("{origin}/admin/unlock"))
            .header("origin", "null")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("grant={grant}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 303);
        let cookie = response.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let write = |method: reqwest::Method, path: &str, body: Value| {
            client
                .request(method, format!("{origin}/admin/telegram{path}"))
                .header("cookie", &cookie)
                .header("origin", &origin)
                .header("x-ainbox-admin", "1")
                .json(&body)
        };
        let saved: Value = write(
            reqwest::Method::PUT,
            "",
            json!({"token":TOKEN,"expectedRevision":null}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let revision = saved["revision"].as_str().unwrap();
        assert!(!saved.to_string().contains(TOKEN));
        let (generation, stored) = repository.telegram_settings().await.unwrap();
        assert!(!serde_json::to_string(&stored).unwrap().contains(TOKEN));
        repository
            .save_telegram_settings(generation, &stored)
            .await
            .unwrap();
        assert_eq!(
            repository.save_telegram_settings(generation, &stored).await,
            Err(ainbox::service::ServiceError::Conflict)
        );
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
        fixture.lock().unwrap().webhook = true;
        assert_eq!(
            write(
                reqwest::Method::POST,
                "/pairing",
                json!({"revision":revision,"pollingOwnershipConfirmed":true})
            )
            .send()
            .await
            .unwrap()
            .status(),
            409
        );
        fixture.lock().unwrap().webhook = false;
        let challenge: Value = write(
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
        let command = challenge["command"].as_str().unwrap();
        // Wrong writer and group can't become candidates; a valid exact private proof can.
        fixture.lock().unwrap().updates = vec![
            json!({"update_id":1,"message":{"from":{"id":13,"is_bot":false,"first_name":"Wrong"},"chat":{"id":13,"type":"private"},"date":now()/1000,"text":"/start wrong"}}),
            json!({"update_id":2,"message":{"from":{"id":42,"is_bot":false,"first_name":"Owner"},"chat":{"id":42,"type":"private"},"date":now()/1000,"text":command}}),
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
        let body = json!({"revision":revision,"pairingId":candidate["pairing"]["id"],"userId":42,"chatId":42});
        for _ in 0..2 {
            assert_eq!(
                write(reqwest::Method::POST, "/pairing/confirm", body.clone())
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
        assert_eq!(
            write(reqwest::Method::POST, "/test", json!({"revision":revision}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(fixture.lock().unwrap().sent, vec![42]);
        let reconnected = PostgresInbox::connect(&url).await.unwrap();
        assert_eq!(
            reconnected
                .telegram_settings()
                .await
                .unwrap()
                .1
                .connection
                .unwrap()
                .recipient
                .unwrap()
                .chat_id,
            42
        );
        let old_secret = repository
            .telegram_settings()
            .await
            .unwrap()
            .1
            .connection
            .unwrap()
            .token_ref;
        let replaced: Value = write(
            reqwest::Method::PUT,
            "",
            json!({"token":TOKEN,"expectedRevision":revision}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let new_revision = replaced["revision"].as_str().unwrap();
        assert_ne!(revision, new_revision);
        assert!(replaced["recipient"].is_null());
        assert!(WindowsSecrets.get(&old_secret).unwrap().is_none());
        assert_eq!(
            write(reqwest::Method::POST, "/test", json!({"revision":revision}))
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
        let expired: Value = write(
            reqwest::Method::POST,
            "/pairing",
            json!({"revision":new_revision,"pollingOwnershipConfirmed":true}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let (generation, mut stored) = repository.telegram_settings().await.unwrap();
        stored.pairing.as_mut().unwrap().expires = now() - 1;
        repository
            .save_telegram_settings(generation, &stored)
            .await
            .unwrap();
        assert_eq!(
            write(
                reqwest::Method::POST,
                "/pairing/check",
                json!({"revision":new_revision})
            )
            .send()
            .await
            .unwrap()
            .status(),
            400
        );
        assert_eq!(write(reqwest::Method::POST,"/pairing/confirm",json!({"revision":new_revision,"pairingId":expired["settings"]["pairing"]["id"],"userId":42,"chatId":42})).send().await.unwrap().status(),400);
        assert_eq!(
            write(
                reqwest::Method::POST,
                "/disconnect",
                json!({"revision":new_revision})
            )
            .send()
            .await
            .unwrap()
            .status(),
            200
        );
    }
    assert!(
        repository
            .telegram_settings()
            .await
            .unwrap()
            .1
            .connection
            .is_none(),
        "Owned fixture connection must be removed by scenario"
    );
    WindowsSecrets
        .delete(&format!("admin-grant:{origin}"))
        .unwrap();
    task.abort();
    fixture_task.abort();
}
