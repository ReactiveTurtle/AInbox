use super::*;
use axum::{http::HeaderMap, routing::get};
use serde_json::json;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn pinned_bridge_rejects_foreign_metadata_secret_echo_oversize_and_redirects() {
    let core = "http://127.0.0.1:5220";
    let instance = "e".repeat(64);
    let key = format!("ainbox_control_{}", "f".repeat(64));
    let good = json!({"protocolVersion":1,"instanceId":instance,"setup":{"coreOrigin":format!("{core}/"),"registration":"notRegistered"}});
    let response = Arc::new(Mutex::new((StatusCode::OK, good.to_string(), false)));
    let state = response.clone();
    let expected_key = key.clone();
    let expected_instance = instance.clone();
    let trap = Arc::new(AtomicUsize::new(0));
    let reached = trap.clone();
    let router = Router::new()
        .route(
            "/control/v1/status",
            get(move |headers: HeaderMap| {
                let state = state.clone();
                let key = expected_key.clone();
                let instance = expected_instance.clone();
                async move {
                    assert_eq!(headers["authorization"], format!("Bearer {key}"));
                    assert_eq!(headers["x-ainbox-control-instance"], instance);
                    for name in ["origin", "cookie", "sec-fetch-site", "x-ainbox-admin"] {
                        assert!(!headers.contains_key(name));
                    }
                    let (code, body, redirect) = state.lock().unwrap().clone();
                    let mut response = (code, body).into_response();
                    if redirect {
                        response
                            .headers_mut()
                            .insert("location", "/trap".parse().unwrap());
                    }
                    response
                }
            }),
        )
        .route(
            "/trap",
            get(move || {
                let reached = reached.clone();
                async move {
                    reached.fetch_add(1, Ordering::SeqCst);
                    StatusCode::OK
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let bridge =
        TelegramControl::pinned(core.into(), &origin, instance.clone(), key.clone()).unwrap();
    assert_eq!(bridge.status().await.connection, "available");
    let mut wrong_instance = good.clone();
    wrong_instance["instanceId"] = json!("0".repeat(64));
    let mut wrong_version = good.clone();
    wrong_version["protocolVersion"] = json!(2);
    let mut wrong_core = good.clone();
    wrong_core["setup"]["coreOrigin"] = json!("http://127.0.0.1:1/");
    let mut extra = good.clone();
    extra["token"] = json!(key);
    let mut echo = good.clone();
    echo["setup"]["bot"] = json!({"id":7,"username":"fixture_bot","name":key});
    for data in [wrong_instance, wrong_version, wrong_core, extra, echo] {
        *response.lock().unwrap() = (StatusCode::OK, data.to_string(), false);
        let status = bridge.status().await;
        assert_eq!(status.connection, "unavailable");
        assert!(status.status.is_none());
    }
    *response.lock().unwrap() = (StatusCode::OK, " ".repeat(64 * 1024 + 1), false);
    assert_eq!(bridge.status().await.connection, "unavailable");
    *response.lock().unwrap() = (StatusCode::FOUND, String::new(), true);
    assert_eq!(bridge.status().await.connection, "unavailable");
    assert_eq!(trap.load(Ordering::SeqCst), 0);
    *response.lock().unwrap() = (StatusCode::UNAUTHORIZED, String::new(), false);
    assert_eq!(bridge.status().await.connection, "unavailable");
    assert!(matches!(
        bridge.failure(StatusCode::UNAUTHORIZED, b""),
        Err(ServiceError::Unavailable)
    ));
    server.abort();
}

#[tokio::test]
async fn bridge_is_unconfigured_without_network_and_rejects_noncanonical_or_role_keys() {
    let core = "http://127.0.0.1:5220";
    let status = TelegramControl::unconfigured(core.into())
        .unwrap()
        .status()
        .await;
    assert_eq!(status.connection, "notConfigured");
    assert!(status.status.is_none());
    let key = format!("ainbox_control_{}", "a".repeat(64));
    for origin in [
        "http://localhost:5223",
        "http://127.1:5223",
        "http://127.0.0.1:5223/",
        "https://127.0.0.1:5223",
        "http://127.0.0.1:5223/?x=1",
    ] {
        assert!(TelegramControl::pinned(core.into(), origin, "a".repeat(64), key.clone()).is_err());
    }
    assert!(
        TelegramControl::pinned(
            core.into(),
            "http://127.0.0.1:5223",
            "a".repeat(64),
            super::super::generate_token().unwrap()
        )
        .is_err()
    );
}
