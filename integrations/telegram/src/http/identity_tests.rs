use super::*;
use axum::{Json, Router, routing::post};

async fn identity(status: StatusCode, envelope: Value) -> Result<(), Error> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route(
        "/bot7:ONLY_A_FIXTURE_SECRET/getMe",
        post(move || {
            let envelope = envelope.clone();
            async move { (status, Json(envelope)) }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let result = Bot::loopback_fixture(7, "7:ONLY_A_FIXTURE_SECRET".into(), &origin)
        .unwrap()
        .verify_identity()
        .await;
    server.abort();
    result
}

#[tokio::test]
async fn server_errors_are_retryable_not_bad_credentials() {
    for status in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::BAD_GATEWAY,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        assert_eq!(
            identity(status, json!({"ok":false,"error_code":status.as_u16()})).await,
            Err(Error::Unavailable)
        );
    }
}

#[tokio::test]
async fn actual_auth_failures_and_foreign_bot_identity_still_fail_closed() {
    for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        assert_eq!(
            identity(status, json!({"ok":false,"error_code":status.as_u16()})).await,
            Err(Error::Unauthorized)
        );
    }
    assert_eq!(
        identity(
            StatusCode::OK,
            json!({"ok":true,"result":{"id":8,"is_bot":true}})
        )
        .await,
        Err(Error::Unauthorized)
    );
    assert_eq!(
        identity(
            StatusCode::OK,
            json!({"ok":true,"result":{"id":7,"is_bot":false}})
        )
        .await,
        Err(Error::Unauthorized)
    );
}

#[tokio::test]
async fn own_identity_succeeds_and_confirmed_flood_wait_keeps_its_deadline() {
    assert_eq!(
        identity(
            StatusCode::OK,
            json!({"ok":true,"result":{"id":7,"is_bot":true}})
        )
        .await,
        Ok(())
    );
    assert_eq!(
        identity(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"ok":false,"error_code":429,"parameters":{"retry_after":2}})
        )
        .await,
        Err(Error::RateLimited(2))
    );
}
