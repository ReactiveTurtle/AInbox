use crate::{
    integrations::events::{IntegrationEvent, IntegrationEventReceipt},
    integrations::{IntegrationDraft, IntegrationInfo, RegisteredIntegration},
    service::{InboxService, ServiceError, integrations::IntegrationRepository},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use std::sync::Arc;

pub(super) fn routes<R: IntegrationRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        .route("/v1/producers", post(register::<R>))
        .route(
            "/v1/producers/current/completion-policy",
            get(completion_policy::<R>),
        )
        .route(
            "/v1/producers/current",
            get(current::<R>).delete(revoke::<R>),
        )
        // Compatibility aliases share the same identity and handlers, not new registration state.
        .route("/v1/integrations", post(register::<R>))
        .route(
            "/v1/integrations/current",
            get(current::<R>).delete(revoke::<R>),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        // Event messages retain the outer 2 MiB limit, not registration's 16 KiB limit.
        .merge(
            Router::new()
                .route("/v1/producers/current/events", post(event::<R>))
                .route("/v1/integrations/current/events", post(event::<R>)),
        )
}

/// Apply an immutable source snapshot or terminal obsolescence in the caller's namespace.
/// Late active snapshots fill history only; receipts do not confirm external delivery.
#[utoipa::path(post, path="/v1/integrations/current/events", tag="Integrations",
    request_body=IntegrationEvent, security(("consumerBearer"=[])),
    responses((status=201, body=IntegrationEventReceipt, description="New item/tombstone committed"),
    (status=200, body=IntegrationEventReceipt, description="Existing item; current state returned"),
    (status=400, description="Invalid fields"), (status=401, description="Invalid/revoked key"),
    (status=403, description="Browser request or insufficient rights"),
    (status=404, description="Not a registered integration"),
    (status=409, description="Immutable content or API-kind collision"),
    (status=413, description="Body exceeds 2 MiB"), (status=422, description="Invalid schema"),
    (status=503, description="Storage unavailable; admission not confirmed")))]
pub(super) async fn event<R: IntegrationRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Json(event): Json<IntegrationEvent>,
) -> Result<Response, ServiceError> {
    if headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let consumer = super::authenticate(&service, &headers).await?;
    let result = service.apply_integration_event(&consumer, event).await?;
    Ok((
        if result.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(result.receipt),
    )
        .into_response())
}

/// Create an independent provider identity and return its secret once. No enrollment approval.
/// This saves the provider URL without making an outbound request or trusting the provider's name.
#[utoipa::path(post, path="/v1/integrations", tag="Integrations", request_body=IntegrationDraft,
    responses((status=201, body=RegisteredIntegration, description="Integration committed; token shown once"),
    (status=400, description="Invalid name or API base URL"), (status=403, description="Browser Origin/Fetch Metadata rejected"),
    (status=413, description="Body exceeds 16 KiB"), (status=503, description="Storage unavailable")))]
pub(super) async fn register<R: IntegrationRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Json(draft): Json<IntegrationDraft>,
) -> Result<(StatusCode, Json<RegisteredIntegration>), ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    Ok((
        StatusCode::CREATED,
        Json(service.register_integration(draft).await?),
    ))
}

/// Read only this integration's connection metadata. The token/hash is never returned.
#[utoipa::path(get, path="/v1/integrations/current", tag="Integrations", security(("consumerBearer"=[])),
    responses((status=200, body=IntegrationInfo), (status=401, description="Invalid/revoked key"),
    (status=403, description="Origin or insufficient rights"), (status=404, description="Not a registered integration")))]
pub(super) async fn current<R: IntegrationRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
) -> Result<Json<IntegrationInfo>, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(service.integration(&consumer).await?))
}

/// Read the instance completion default as a registered Producer, never as an owner.
#[utoipa::path(get, path="/v1/producers/current/completion-policy", tag="Integrations", security(("consumerBearer"=[])),
    responses((status=200, body=crate::integrations::CompletionPolicy), (status=401, description="Invalid/revoked key"),
    (status=403, description="Browser or insufficient rights"), (status=404, description="Not a Producer")))]
pub(super) async fn completion_policy<R: IntegrationRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
) -> Result<Json<crate::integrations::CompletionPolicy>, ServiceError> {
    if headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(service.completion_policy(&consumer).await?))
}

/// Revoke this integration's token. Does not delete notification/history or revoke another source.
#[utoipa::path(delete, path="/v1/integrations/current", tag="Integrations", security(("consumerBearer"=[])),
    responses((status=204, description="Revoked"), (status=401, description="Invalid/revoked key"),
    (status=403, description="Origin or insufficient rights"), (status=404, description="Not a registered integration")))]
pub(super) async fn revoke<R: IntegrationRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    service.revoke_integration(&consumer).await?;
    Ok(StatusCode::NO_CONTENT)
}
