use crate::{
    choices::*,
    service::{InboxRepository, InboxService, ServiceError},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use std::sync::Arc;

pub(super) fn routes<R: InboxRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        .route("/v1/requests", get(list::<R>).post(publish::<R>))
        .route("/v1/requests/{id}", get(read::<R>))
        .route("/v1/requests/{id}/reply", post(reply::<R>))
        .route("/v1/requests/{id}/resolve", post(resolve::<R>))
        .route("/v1/requests/{id}/cancel", post(cancel::<R>))
}

/// Atomically save an immutable addressed choice, its notification and delivery outbox.
/// The authenticated publisher owns it. sessionId remains attribution, never an executable target.
#[utoipa::path(post, path="/v1/requests", tag="Addressed choices", operation_id="publishChoice",
    request_body=ChoiceDraft, security(("consumerBearer"=[])),
    responses((status=201, body=ChoiceRequest, description="Committed request, notification and outbox"),
        (status=200, body=ChoiceRequest, description="Exact idempotent repeat; no new delivery"),
        (status=409, description="externalId belongs to different content or an ordinary notification"),
        (status=401, description="Invalid or revoked key"), (status=403, description="Missing permission or Origin header"), (status=503, description="Storage unavailable")))]
pub(super) async fn publish<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Json(draft): Json<ChoiceDraft>,
) -> Result<Response, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    let result = service.publish_choice(&consumer, draft).await?;
    Ok((
        if result.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(result.request),
    )
        .into_response())
}

#[derive(Deserialize, utoipa::IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in=Query)]
pub(super) struct ChoiceQuery {
    status: Option<ChoiceStatus>,
    after: Option<i64>,
    limit: Option<i64>,
}

/// Owner-only list. For unacknowledged answers, begin a NEW status=answered scan at after=0 each polling cycle.
/// nextAfter paginates only the current scan, not an update/event cursor.
#[utoipa::path(get, path="/v1/requests", tag="Addressed choices", operation_id="listChoices", params(ChoiceQuery), security(("consumerBearer"=[])), responses((status=200, body=ChoicePage, description="This publisher's requests; no other publisher's choices"), (status=401, description="Invalid or revoked key"), (status=403, description="Missing permission or Origin header"), (status=503, description="Storage unavailable")))]
pub(super) async fn list<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Query(query): Query<ChoiceQuery>,
) -> Result<Json<ChoicePage>, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(
        service
            .choices(
                &consumer,
                query.status,
                query.after.unwrap_or(0),
                query.limit.unwrap_or(50),
            )
            .await?,
    ))
}

#[utoipa::path(get, path="/v1/requests/{id}", tag="Addressed choices", operation_id="getChoice", params(("id"=i64, Path)), security(("consumerBearer"=[])), responses((status=200, body=ChoiceRequest, description="Exact addressed request"), (status=404, description="Absent or owned by another publisher"), (status=401, description="Invalid or revoked key"), (status=403, description="Missing permission or Origin header"), (status=503, description="Storage unavailable")))]
pub(super) async fn read<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<ChoiceRequest>, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(service.choice(&consumer, id).await?))
}

/// Authorized publisher UI adapter submits an explicit option; read permission alone cannot answer.
/// The recorded channel is consumerApi, not a fabricated native/human approval claim.
#[utoipa::path(post, path="/v1/requests/{id}/reply", tag="Addressed choices", operation_id="replyChoice", params(("id"=i64, Path)), request_body=ChoiceReplyDraft, security(("consumerBearer"=[])), responses((status=200, body=ChoiceRequest, description="First answer or exact retry"), (status=409, description="Closed request or conflicting answer"), (status=401, description="Invalid or revoked key"), (status=403, description="Missing permission or Origin header"), (status=503, description="Storage unavailable")))]
pub(super) async fn reply<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<ChoiceReplyDraft>,
) -> Result<Json<ChoiceRequest>, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(service.reply_choice(&consumer, id, draft).await?))
}

/// Publisher acknowledges its OWN workflow action after checking current run/execution/version and reconciling uncertain outcomes.
/// AInbox records this receipt; it does not execute the action and cannot promise exactly-once across systems.
#[utoipa::path(post, path="/v1/requests/{id}/resolve", tag="Addressed choices", operation_id="resolveChoice", params(("id"=i64, Path)), request_body=ChoiceResolution, security(("consumerBearer"=[])), responses((status=200, body=ChoiceRequest, description="Applied/rejected receipt or exact retry"), (status=409, description="No matching answer, cancelled or conflicting receipt"), (status=401, description="Invalid or revoked key"), (status=403, description="Missing permission or Origin header"), (status=503, description="Storage unavailable")))]
pub(super) async fn resolve<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<ChoiceResolution>,
) -> Result<Json<ChoiceRequest>, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(service.resolve_choice(&consumer, id, draft).await?))
}

#[utoipa::path(post, path="/v1/requests/{id}/cancel", tag="Addressed choices", operation_id="cancelChoice", params(("id"=i64, Path)), security(("consumerBearer"=[])), responses((status=200, body=ChoiceRequest, description="Cancelled pending/answered request, with previous answer retained"), (status=409, description="Already applied or rejected; history cannot be cancelled"), (status=401, description="Invalid or revoked key"), (status=403, description="Missing permission or Origin header"), (status=503, description="Storage unavailable")))]
pub(super) async fn cancel<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<ChoiceRequest>, ServiceError> {
    let consumer = super::authenticate(&service, &headers).await?;
    Ok(Json(service.cancel_choice(&consumer, id).await?))
}
