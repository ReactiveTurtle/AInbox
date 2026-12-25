//! HTTP policy and one external async gate shared by enroll/disable and route clones.
use std::sync::Arc;

use ainbox_application::{
    producer_actions::{self, CallbackCredentials, ConnectionError, ConnectionStore, Enrollment},
    secrets::SecretStore,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::put,
};
use serde::Deserialize;

use crate::service::ServiceError;

// Request-only: deliberately no Debug or Serialize for the reverse secret.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionConnectionDraft {
    route_key: String,
    token: String,
}

struct ConnectionApi<R, C, S> {
    store: R,
    credentials: C,
    secrets: S,
    writes: tokio::sync::Mutex<()>,
}

pub fn routes<
    R: ConnectionStore + 'static,
    C: CallbackCredentials + 'static,
    S: SecretStore + 'static,
>(
    store: R,
    credentials: C,
    secrets: S,
) -> Router {
    Router::new()
        .route(
            "/v1/producers/current/action-connection",
            put(enroll::<R, C, S>).delete(disable::<R, C, S>),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(axum::middleware::map_response(
            crate::service::http::no_store,
        ))
        .with_state(Arc::new(ConnectionApi {
            store,
            credentials,
            secrets,
            writes: tokio::sync::Mutex::new(()),
        }))
}

// Deliberately stricter than Producer self-management: both browser indicators
// and duplicate Authorization values are rejected, without inspecting the body.
fn bearer(headers: &HeaderMap) -> Result<&str, ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let values = headers.get_all("authorization");
    let mut values = values.iter();
    let token = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(ServiceError::Unauthorized)?;
    if values.next().is_some() {
        return Err(ServiceError::Unauthorized);
    }
    Ok(token)
}

#[utoipa::path(put,path="/v1/producers/current/action-connection",tag="Producers",request_body=ActionConnectionDraft,
    security(("producerBearer"=[])),responses((status=204,description="Credential stored and source binding committed; exact retry safe"),
    (status=400,description="Invalid key/scope/registered callback endpoint"),(status=401,description="Invalid/revoked key"),
    (status=403,description="Not a permitted Producer/browser request"),(status=404,description="Not a Producer"),
    (status=409,description="Rotation or disabled binding requires explicit recovery"),(status=413,description="Body exceeds 16 KiB"),
    (status=422,description="Invalid DTO"),(status=503,description="Credential or binding persistence unavailable")))]
async fn enroll<R: ConnectionStore, C: CallbackCredentials, S: SecretStore>(
    State(api): State<Arc<ConnectionApi<R, C, S>>>,
    headers: HeaderMap,
    body: Result<Json<ActionConnectionDraft>, JsonRejection>,
) -> Result<Response, ServiceError> {
    let source = producer_actions::authorize(&api.store, bearer(&headers)?)
        .await
        .map_err(http_error)?;
    let draft = match body {
        Ok(Json(value)) => value,
        Err(error) => {
            return Ok((
                error.status(),
                Json(serde_json::json!({"error":"invalid_callback_connection"})),
            )
                .into_response());
        }
    };
    let command = Enrollment::prepare(source, draft.route_key, draft.token).map_err(http_error)?;
    let _write = api.writes.lock().await;
    command
        .enroll(&api.store, &api.credentials, &api.secrets)
        .await
        .map_err(http_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(delete,path="/v1/producers/current/action-connection",tag="Producers",security(("producerBearer"=[])),
    responses((status=204,description="Own callback disabled; pending actions cancelled, identities/history retained"),
    (status=401,description="Invalid/revoked key"),(status=403,description="Not a permitted Producer/browser request"),
    (status=404,description="Not a Producer"),(status=503,description="Unavailable")))]
async fn disable<R: ConnectionStore, C: CallbackCredentials, S: SecretStore>(
    State(api): State<Arc<ConnectionApi<R, C, S>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    let source = producer_actions::authorize(&api.store, bearer(&headers)?)
        .await
        .map_err(http_error)?;
    let _write = api.writes.lock().await;
    producer_actions::disable(&api.store, source)
        .await
        .map_err(http_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn http_error(error: ConnectionError) -> ServiceError {
    match error {
        ConnectionError::Unauthorized => ServiceError::Unauthorized,
        ConnectionError::Forbidden => ServiceError::Forbidden,
        ConnectionError::NotFound => ServiceError::NotFound,
        ConnectionError::InvalidKey => {
            ServiceError::Invalid("Callback scope/key must be 256-bit lowercase hex")
        }
        ConnectionError::InvalidCallback => {
            ServiceError::Invalid("Callback requires an explicit IPv4 loopback HTTP root")
        }
        ConnectionError::Conflict => ServiceError::Conflict,
        ConnectionError::Unavailable => ServiceError::Unavailable,
    }
}

/// Schema-only contribution. Enrollment is mounted only with an explicitly injected store.
#[derive(utoipa::OpenApi)]
#[openapi(paths(enroll, disable))]
pub(crate) struct ProducerActionApiDoc;

#[cfg(test)]
#[path = "../../tests/support/producer_actions.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    fn headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Bearer {}", fixture::token()).parse().unwrap(),
        );
        headers
    }
    fn draft(changed: bool) -> Result<Json<ActionConnectionDraft>, JsonRejection> {
        let mut value = fixture::body();
        if changed {
            value["token"] = serde_json::json!("c".repeat(64));
        }
        Ok(Json(serde_json::from_value(value).unwrap()))
    }
    fn poll<T>(future: std::pin::Pin<&mut impl Future<Output = T>>) -> Poll<T> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[tokio::test]
    async fn shared_gate_spans_callback_binding_secret_commit_and_disable_across_clones() {
        // Manual polling deterministically reaches the gate. No sleeps, HTTP timing,
        // scheduler assumptions or broad repository fake are needed.
        for (stage, operation) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)] {
            assert_eq!(fixture::PATH, "/v1/producers/current/action-connection");
            let f = fixture::Fixture::default();
            f.state.lock().unwrap().hold_binding = stage == 0;
            f.state.lock().unwrap().hold_activation = stage == 1;
            let api = Arc::new(ConnectionApi {
                store: f.clone(),
                credentials: f.clone(),
                secrets: f.clone(),
                writes: tokio::sync::Mutex::new(()),
            });
            let mut first = pin!(enroll(State(api.clone()), headers(), draft(false)));
            assert!(poll(first.as_mut()).is_pending());
            let mut expected = vec!["auth", "profile", "profile", "callback", "hash", "binding"];
            if stage == 1 {
                expected.extend(["reference", "get", "set", "activate"]);
                assert!(f.state.lock().unwrap().saved.is_none());
            }
            assert_eq!(f.calls(), expected);
            let mut second = pin!(async {
                if operation == 2 {
                    disable(State(api.clone()), headers())
                        .await
                        .map(IntoResponse::into_response)
                } else {
                    enroll(State(api.clone()), headers(), draft(operation == 1)).await
                }
            });
            assert!(poll(second.as_mut()).is_pending());
            expected.extend(["auth", "profile"]);
            assert_eq!(f.calls(), expected);
            // Invalid semantic keys do not wait behind this gate.
            let mut bad = draft(false).unwrap().0;
            bad.token = "bad".into();
            let mut invalid = pin!(enroll(State(api.clone()), headers(), Ok(Json(bad))));
            assert!(matches!(
                poll(invalid.as_mut()),
                Poll::Ready(Err(ServiceError::Invalid(_)))
            ));
            f.state.lock().unwrap().hold_binding = false;
            f.state.lock().unwrap().hold_activation = false;
            f.release.notify_one();
            assert!(
                matches!(poll(first.as_mut()),Poll::Ready(Ok(response)) if response.status()==204)
            );
            match poll(second.as_mut()) {
                Poll::Ready(Err(ServiceError::Conflict)) if operation == 1 => {}
                Poll::Ready(Ok(response)) if operation != 1 => assert_eq!(response.status(), 204),
                _ => panic!("queued continuation did not preserve serialization"),
            }
            let state = f.state.lock().unwrap();
            assert_eq!(state.writes, 1);
            assert_eq!(state.saved.as_ref().unwrap().disabled, operation == 2);
            if operation == 2 {
                let activation = state.calls.iter().position(|&c| c == "activate").unwrap();
                let disable = state.calls.iter().position(|&c| c == "disable").unwrap();
                assert!(activation < disable);
            }
        }
    }
}
