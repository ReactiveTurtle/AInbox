use std::sync::Arc;

use ainbox_application::producers::{
    ProducerIdentityError, ProducerIdentityStore, current_producer, register_producer,
    revoke_current_producer,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};

use crate::{
    integrations::{IntegrationDraft, IntegrationInfo, RegisteredIntegration},
    service::ServiceError,
};

/// Identity routes need only their Application port. Event publication stays on its legacy boundary.
pub fn routes<R: ProducerIdentityStore + 'static, S: Clone + Send + Sync + 'static>(
    store: Arc<R>,
) -> Router<S> {
    Router::new()
        .route("/v1/producers", post(register::<R>))
        .route(
            "/v1/producers/current",
            get(current::<R>).delete(revoke::<R>),
        )
        .route("/v1/integrations", post(register::<R>))
        .route(
            "/v1/integrations/current",
            get(current::<R>).delete(revoke::<R>),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(store)
}

/// Create an independent provider identity and return its secret once. No enrollment approval.
/// This saves the provider URL without making an outbound request or trusting the provider's name.
#[utoipa::path(post, path="/v1/integrations", tag="Integrations", request_body=IntegrationDraft,
    responses((status=201, body=RegisteredIntegration, description="Integration committed; token shown once"),
    (status=400, description="Invalid name or API base URL"), (status=403, description="Browser Origin/Fetch Metadata rejected"),
    (status=413, description="Body exceeds 16 KiB"), (status=503, description="Storage unavailable")))]
pub(crate) async fn register<R: ProducerIdentityStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
    Json(draft): Json<IntegrationDraft>,
) -> Result<(StatusCode, Json<RegisteredIntegration>), ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let registered = register_producer(store.as_ref(), &draft.name, &draft.api_base_url)
        .await
        .map_err(http_error)?;
    Ok((
        StatusCode::CREATED,
        Json(RegisteredIntegration {
            id: registered.id,
            token: registered.token,
        }),
    ))
}

/// Read only this integration's connection metadata. The token/hash is never returned.
#[utoipa::path(get, path="/v1/integrations/current", tag="Integrations", security(("consumerBearer"=[])),
    responses((status=200, body=IntegrationInfo), (status=401, description="Invalid/revoked key"),
    (status=403, description="Origin or insufficient rights"), (status=404, description="Not a registered integration")))]
pub(crate) async fn current<R: ProducerIdentityStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
) -> Result<Json<IntegrationInfo>, ServiceError> {
    let token = bearer(&headers)?;
    let profile = current_producer(store.as_ref(), token)
        .await
        .map_err(http_error)?;
    Ok(Json(IntegrationInfo {
        id: profile.id,
        name: profile.name,
        api_base_url: profile.api_base_url,
        created_at_millis: profile.created_at_millis,
        include_child_sessions: profile.include_child_sessions,
        enabled_since_millis: profile.enabled_since_millis,
    }))
}

/// Revoke this integration's token. Does not delete notification/history or revoke another source.
#[utoipa::path(delete, path="/v1/integrations/current", tag="Integrations", security(("consumerBearer"=[])),
    responses((status=204, description="Revoked"), (status=401, description="Invalid/revoked key"),
    (status=403, description="Origin or insufficient rights"), (status=404, description="Not a registered integration")))]
pub(crate) async fn revoke<R: ProducerIdentityStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    let token = bearer(&headers)?;
    revoke_current_producer(store.as_ref(), token)
        .await
        .map_err(http_error)?;
    Ok(StatusCode::NO_CONTENT)
}

// Exact historical Producer self policy: Origin only, first Authorization value,
// UTF-8 + case-sensitive prefix. Do not substitute the stricter Consumer policy.
fn bearer(headers: &HeaderMap) -> Result<&str, ServiceError> {
    if headers.contains_key("origin") {
        return Err(ServiceError::Forbidden);
    }
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(ServiceError::Unauthorized)
}

fn http_error(error: ProducerIdentityError) -> ServiceError {
    match error {
        ProducerIdentityError::InvalidName => {
            ServiceError::Invalid("name must contain 1-120 characters without controls")
        }
        ProducerIdentityError::InvalidBaseUrl => ServiceError::Invalid(
            "apiBaseUrl must be an absolute HTTPS or loopback HTTP URL without credentials, query or fragment",
        ),
        ProducerIdentityError::Unauthorized => ServiceError::Unauthorized,
        ProducerIdentityError::Forbidden => ServiceError::Forbidden,
        ProducerIdentityError::NotFound => ServiceError::NotFound,
        ProducerIdentityError::Unavailable => ServiceError::Unavailable,
    }
}
