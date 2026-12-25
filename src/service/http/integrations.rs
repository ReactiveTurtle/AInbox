use crate::{
    integrations::events::{IntegrationEvent, IntegrationEventReceipt},
    service::{InboxService, ServiceError, integrations::IntegrationRepository},
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use std::sync::Arc;

pub(super) fn routes<R: IntegrationRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        // Event messages retain the outer 2 MiB limit, not registration's 16 KiB limit.
        .route("/v1/producers/current/events", post(event::<R>))
        .route("/v1/integrations/current/events", post(event::<R>))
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
