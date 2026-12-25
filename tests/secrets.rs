//! Root port/error integration. OS access is explicit opt-in and uses one disposable name.
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{ServiceError, admin::LocalAdmin},
};
use axum::{http::StatusCode, response::IntoResponse};
use std::sync::Arc;

struct Unavailable;
impl SecretStore for Unavailable {
    fn get(&self, _: &str) -> Result<Option<String>, SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
}

#[tokio::test]
async fn unavailable_port_maps_to_unchanged_http_response() {
    let error = ServiceError::from(SecretStoreError::Unavailable);
    assert_eq!(error, ServiceError::Unavailable);
    let response = error.into_response();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(
        &body[..],
        br#"{"error":"Inbox storage is unavailable; admission was not confirmed"}"#
    );
}

#[tokio::test]
async fn admin_unlock_secret_failure_is_unavailable_without_leaking_grant_or_backend() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let admin = Arc::new(LocalAdmin::new(Unavailable, origin.clone()).unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, admin.routes()).await.unwrap() });
    let result = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .post(format!("{origin}/admin/unlock"))
        .header("origin", "null")
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant=fixture_private_grant_never_log")
        .send()
        .await;
    task.abort();
    let response = result.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(!response.headers().contains_key("set-cookie"));
    assert_eq!(
        response.text().await.unwrap(),
        r#"{"error":"Inbox storage is unavailable; admission was not confirmed"}"#
    );
}

#[cfg(windows)]
#[test]
#[ignore = "Explicit own disposable Windows credential only; guarded scoped runner supplies unique name"]
fn windows_root_secret_store_crud_and_missing_are_idempotent() {
    use ainbox::secrets::WindowsSecrets;
    let name =
        std::env::var("AINBOX_R057_TEST_CREDENTIAL").expect("explicit disposable credential");
    let suffix = name
        .strip_prefix("r057-03-test:")
        .expect("own test namespace");
    assert_eq!(suffix.len(), 32);
    assert!(suffix.bytes().all(|c| c.is_ascii_hexdigit()));
    let store = WindowsSecrets;
    // The guarded runner invokes this cleanup-only branch in finally even after a failure.
    if std::env::var("AINBOX_R057_CLEANUP_ONLY").as_deref() == Ok("1") {
        assert!(store.delete(&name).is_ok());
        assert!(matches!(store.get(&name), Ok(None)));
        return;
    }
    assert!(
        matches!(store.get(&name), Ok(None)),
        "fresh unique credential must be absent"
    );
    assert!(store.delete(&name).is_ok());
    assert!(store.set(&name, "fixture-value-one").is_ok());
    assert!(matches!(store.get(&name), Ok(Some(value)) if value == "fixture-value-one"));
    assert!(store.set(&name, "fixture-value-two").is_ok());
    assert!(matches!(store.get(&name), Ok(Some(value)) if value == "fixture-value-two"));
    assert!(store.delete(&name).is_ok());
    assert!(matches!(store.get(&name), Ok(None)));
    assert!(store.delete(&name).is_ok());
}

#[cfg(not(windows))]
#[test]
fn unsupported_platform_has_no_plaintext_fallback() {
    use ainbox::secrets::WindowsSecrets;
    assert_eq!(
        WindowsSecrets.get("unused"),
        Err(SecretStoreError::Unavailable)
    );
    assert_eq!(
        WindowsSecrets.set("unused", "unused"),
        Err(SecretStoreError::Unavailable)
    );
    assert_eq!(
        WindowsSecrets.delete("unused"),
        Err(SecretStoreError::Unavailable)
    );
}
