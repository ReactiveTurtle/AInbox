//! Disposable SQLite + real HTTP registration. No native OpenCode, model, Telegram or PostgreSQL.
use ainbox::{
    service::{InboxService, generate_token, http, token_hash},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

fn file() -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/core-registration")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    folder.join("AInbox — регистрации.sqlite3")
}
async fn serve(db: SqliteInbox, core: bool) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = if core {
        http::core_router(InboxService::new(db))
    } else {
        http::router(InboxService::new(db))
    };
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, task)
}
async fn call(
    client: &Client,
    base: &str,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Response {
    let mut request = client.request(method, format!("{base}{path}"));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request.send().await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    response
}
async fn register(client: &Client, base: &str, provider: &str) -> Value {
    let response = call(
        client,
        base,
        Method::POST,
        "/v1/integrations",
        None,
        Some(&json!({"name":"Мой агент","apiBaseUrl":provider})),
    )
    .await;
    assert_eq!(response.status(), 201);
    response.json().await.unwrap()
}

#[tokio::test]
async fn open_registration_is_atomic_scoped_private_revocable_and_restart_safe() {
    let path = file();
    let db = SqliteInbox::open(&path).await.unwrap();
    let (base, server) = serve(db.clone(), true).await;
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let contacted = Arc::new(AtomicUsize::new(0));
    let seen = contacted.clone();
    let provider_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = format!(
        "http://{}/provider",
        provider_listener.local_addr().unwrap()
    );
    let provider_task = tokio::spawn(async move {
        axum::serve(
            provider_listener,
            axum::Router::new().fallback(move || {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                }
            }),
        )
        .await
        .unwrap()
    });
    let draft = json!({"name":"Мой агент","apiBaseUrl":provider});
    for (header, value) in [
        ("Origin", "http://other.invalid"),
        ("Sec-Fetch-Site", "cross-site"),
    ] {
        assert_eq!(
            client
                .post(format!("{base}/v1/integrations"))
                .header(header, value)
                .json(&draft)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    let mut forged = draft.clone();
    forged["inbox"] = "personal".into();
    assert_eq!(
        call(
            &client,
            &base,
            Method::POST,
            "/v1/integrations",
            None,
            Some(&forged)
        )
        .await
        .status(),
        422
    );
    forged = draft.clone();
    forged["permissions"] = json!(["admin"]);
    assert_eq!(
        call(
            &client,
            &base,
            Method::POST,
            "/v1/integrations",
            None,
            Some(&forged)
        )
        .await
        .status(),
        422
    );
    let large = json!({"name":"x".repeat(20000),"apiBaseUrl":provider});
    assert_eq!(
        call(
            &client,
            &base,
            Method::POST,
            "/v1/integrations",
            None,
            Some(&large)
        )
        .await
        .status(),
        413
    );
    for invalid in [
        json!({"name":" ","apiBaseUrl":provider}),
        json!({"name":"Name","apiBaseUrl":"https://user:secret@example.test/"}),
        json!({"name":"Name","apiBaseUrl":"http://example.test/"}),
        json!({"name":"Name","apiBaseUrl":"https://example.test/?token=secret"}),
    ] {
        assert_eq!(
            call(
                &client,
                &base,
                Method::POST,
                "/v1/integrations",
                None,
                Some(&invalid)
            )
            .await
            .status(),
            400
        );
    }
    let one = register(&client, &base, &provider).await;
    let two = register(&client, &base, &provider).await;
    assert_eq!(one.as_object().unwrap().len(), 2);
    assert_ne!(one["id"], two["id"]);
    assert_ne!(one["token"], two["token"]);
    let token = one["token"].as_str().unwrap();
    let other = two["token"].as_str().unwrap();
    assert!(token.starts_with("ainbox_"));
    assert_eq!(token.len(), 71);
    assert_eq!(contacted.load(Ordering::SeqCst), 0);
    assert_eq!(
        call(
            &client,
            &base,
            Method::GET,
            "/v1/integrations/current",
            None,
            None
        )
        .await
        .status(),
        401
    );
    let info: Value = call(
        &client,
        &base,
        Method::GET,
        "/v1/integrations/current",
        Some(token),
        None,
    )
    .await
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(info["id"], one["id"]);
    assert_eq!(info["name"], draft["name"]);
    assert_eq!(info["apiBaseUrl"], format!("{provider}/"));
    assert_eq!(info.as_object().unwrap().len(), 6);
    assert_eq!(info["includeChildSessions"], false);
    assert_eq!(info["enabledSinceMillis"], Value::Null);
    assert!(info.get("token").is_none());
    assert!(info.get("keyHash").is_none());
    let notice = json!({"externalId":"same-event","title":"Done","message":"Exact reply 😀","sessionId":null});
    let own: Value = call(
        &client,
        &base,
        Method::POST,
        "/v1/notifications",
        Some(token),
        Some(&notice),
    )
    .await
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(
        call(&client, &base, Method::GET, "/v1/inbox", Some(other), None)
            .await
            .json::<Value>()
            .await
            .unwrap()["items"],
        json!([])
    );
    let other_notice: Value = call(
        &client,
        &base,
        Method::POST,
        "/v1/notifications",
        Some(other),
        Some(&notice),
    )
    .await
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_ne!(own["id"], other_notice["id"]);
    assert_eq!(
        call(
            &client,
            &base,
            Method::PUT,
            &format!("/v1/notifications/{}/read", own["id"]),
            Some(other),
            None
        )
        .await
        .status(),
        404
    );
    assert_eq!(
        call(
            &client,
            &base,
            Method::GET,
            &format!("/v1/integrations/{}", one["id"]),
            Some(other),
            None
        )
        .await
        .status(),
        404
    );
    for missing in [
        "/api/session",
        "/v1/native-permissions",
        "/admin/telegram",
        "/admin/inbox",
    ] {
        assert_eq!(
            call(&client, &base, Method::GET, missing, Some(token), None)
                .await
                .status(),
            404
        );
    }
    let (_, personal_key) = db
        .create_consumer("existing-owner", "personal", true, true)
        .await
        .unwrap();
    assert_eq!(
        call(
            &client,
            &base,
            Method::GET,
            "/v1/inbox",
            Some(&personal_key),
            None
        )
        .await
        .json::<Value>()
        .await
        .unwrap()["items"],
        json!([])
    );
    assert_eq!(
        call(
            &client,
            &base,
            Method::GET,
            "/v1/integrations/current",
            Some(&personal_key),
            None
        )
        .await
        .status(),
        404
    );
    let spec: Value = client
        .get(format!("{base}/api-docs/openapi.json"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        spec["paths"]["/v1/integrations"]["post"]
            .get("security")
            .is_none_or(|value| value == &json!([]))
    );
    assert_eq!(
        spec["paths"]["/v1/integrations/current"]["get"]["security"],
        json!([{"consumerBearer":[]} ])
    );
    assert!(
        spec["paths"]
            .as_object()
            .unwrap()
            .keys()
            .all(|path| !path.contains("native-permission")
                && (!path.contains("completion")
                    || path == "/v1/producers/current/completion-policy"))
    );
    assert!(spec["paths"]["/v1/producers/current/completion-policy"]["get"].is_object());
    assert!(spec["paths"]["/v1/producers/current/completion-policy"]["put"].is_null());
    let probe = native::open(&path, true).await;
    assert_eq!(
        native::scalar::<Vec<u8>>(
            &probe,
            "SELECT key_hash FROM consumers WHERE id=?1",
            vec![one["id"].as_i64().unwrap().into()]
        )
        .await
        .unwrap(),
        token_hash(token)
    );
    assert!(native::scalar::<bool>(&probe, "SELECT (SELECT inbox FROM consumers WHERE id=?1) <> (SELECT inbox FROM consumers WHERE id=?2)", vec![one["id"].as_i64().unwrap().into(), two["id"].as_i64().unwrap().into()]).await.unwrap());
    probe.close().await.unwrap();
    assert_eq!(
        call(
            &client,
            &base,
            Method::DELETE,
            "/v1/integrations/current",
            Some(token),
            None
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        call(&client, &base, Method::GET, "/v1/inbox", Some(token), None)
            .await
            .status(),
        401
    );
    assert_eq!(
        call(
            &client,
            &base,
            Method::DELETE,
            "/v1/integrations/current",
            Some(token),
            None
        )
        .await
        .status(),
        401
    );
    assert_eq!(
        call(
            &client,
            &base,
            Method::GET,
            "/v1/integrations/current",
            Some(other),
            None
        )
        .await
        .status(),
        200
    );
    server.abort();
    let _ = server.await;
    db.close().await;
    let db = SqliteInbox::open(&path).await.unwrap();
    let (base, server) = serve(db.clone(), true).await;
    assert_eq!(
        call(&client, &base, Method::GET, "/v1/inbox", Some(token), None)
            .await
            .status(),
        401
    );
    let other_info: Value = call(
        &client,
        &base,
        Method::GET,
        "/v1/integrations/current",
        Some(other),
        None,
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(other_info["id"], two["id"]);
    assert_eq!(
        call(&client, &base, Method::GET, "/v1/inbox", Some(other), None)
            .await
            .json::<Value>()
            .await
            .unwrap()["items"],
        json!([other_notice])
    );
    assert_eq!(contacted.load(Ordering::SeqCst), 0);
    server.abort();
    let _ = server.await;
    db.close().await;
    provider_task.abort();
}

#[tokio::test]
async fn failed_registration_leaves_no_key_and_legacy_router_does_not_expose_it() {
    let path = file();
    let db = SqliteInbox::open(&path).await.unwrap();
    let client = Client::new();
    let (legacy, server) = serve(db.clone(), false).await;
    let draft = json!({"name":"Fixture","apiBaseUrl":"http://127.0.0.1:1/provider/"});
    assert_eq!(
        call(
            &client,
            &legacy,
            Method::POST,
            "/v1/integrations",
            None,
            Some(&draft)
        )
        .await
        .status(),
        404
    );
    server.abort();
    let _ = server.await;
    let probe = native::open(&path, false).await;
    native::execute(&probe, "CREATE TRIGGER reject_registration BEFORE INSERT ON integrations BEGIN SELECT RAISE(ABORT,'fixture'); END", vec![]).await.unwrap();
    let (base, server) = serve(db.clone(), true).await;
    assert_eq!(
        call(
            &client,
            &base,
            Method::POST,
            "/v1/integrations",
            None,
            Some(&draft)
        )
        .await
        .status(),
        503
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM consumers", vec![])
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM integrations", vec![])
            .await
            .unwrap(),
        0
    );
    native::execute(&probe, "DROP TRIGGER reject_registration", vec![])
        .await
        .unwrap();
    let results = futures_util::future::join_all((0..4).map(|_| {
        call(
            &client,
            &base,
            Method::POST,
            "/v1/integrations",
            None,
            Some(&draft),
        )
    }))
    .await;
    assert!(results.iter().all(|r| r.status() == 201));
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM consumers", vec![])
            .await
            .unwrap(),
        4
    );
    assert_eq!(
        native::scalar::<i64>(&probe, "SELECT count(*) FROM integrations", vec![])
            .await
            .unwrap(),
        4
    );
    probe.close().await.unwrap();
    server.abort();
    let _ = server.await;
    db.close().await;
}
