use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};

use crate::{
    consumers::{
        ConsumerInboxEntry, ConsumerInboxPage, ConsumerRegistration, CreatedInboxClient,
        InboxClient, InboxClientInfo,
        actions::{ActionReceipt, ConsumerActionDraft},
    },
    service::{InboxService, ServiceError, consumers::ConsumerRepository},
};

pub(super) fn routes<R: ConsumerRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        .route("/v1/consumers", post(register::<R>))
        .route(
            "/v1/consumers/current",
            get(current::<R>).delete(revoke::<R>),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        .merge(
            Router::new()
                .route("/v1/consumers/inbox", get(list::<R>))
                .route("/v1/consumers/inbox/{id}/read", put(mark_read::<R>))
                .route("/v1/consumers/inbox/{id}/actions", post(action::<R>))
                .route(
                    "/v1/consumers/inbox/{id}/actions/{operationId}",
                    get(action_status::<R>),
                )
                // Existing consumers keep their exact keys, grants and routes.
                .route("/v1/consumer/inbox", get(list::<R>))
                .route("/v1/consumer/inbox/{id}/read", put(mark_read::<R>)),
        )
}

/// Registers a Consumer immediately, with no inbox grants and no Producer/admin permissions.
/// Each explicit POST creates a separate identity; a lost secret is never returned by GET.
#[utoipa::path(post, path="/v1/consumers", tag="Consumers", operation_id="registerConsumer",
    request_body=ConsumerRegistration, responses(
    (status=201, body=CreatedInboxClient, description="Consumer committed; live secret returned once, no inbox grants"),
    (status=400, description="Invalid name"), (status=403, description="Browser request"),
    (status=413, description="Registration JSON exceeds 16 KiB"), (status=422, description="Invalid schema or unknown fields"),
    (status=503, description="Registration not confirmed")))]
pub(super) async fn register<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Json(draft): Json<ConsumerRegistration>,
) -> Result<(StatusCode, Json<CreatedInboxClient>), ServiceError> {
    reject_browser(&headers)?;
    Ok((
        StatusCode::CREATED,
        Json(service.register_inbox_client(draft).await?),
    ))
}

/// Only this active Consumer's metadata and explicitly granted inboxes; never its token/hash.
#[utoipa::path(get, path="/v1/consumers/current", tag="Consumers", operation_id="getCurrentConsumer",
    security(("inboxConsumerBearer"=[])), responses((status=200, body=InboxClientInfo),
    (status=401, description="Invalid/revoked Consumer key"), (status=403, description="Browser request"),
    (status=503, description="Storage unavailable")))]
pub(super) async fn current<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
) -> Result<Json<InboxClientInfo>, ServiceError> {
    let client = authenticate(&service, &headers).await?;
    Ok(Json(service.inbox_client_info(&client).await?))
}

/// Revokes only the caller's Consumer key, not another registration or its Producer role/history.
#[utoipa::path(delete, path="/v1/consumers/current", tag="Consumers", operation_id="revokeCurrentConsumer",
    security(("inboxConsumerBearer"=[])), responses((status=204, description="Own Consumer key revoked"),
    (status=401, description="Invalid/revoked Consumer key"), (status=403, description="Browser request"),
    (status=503, description="Revoke not confirmed")))]
pub(super) async fn revoke<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    let client = authenticate(&service, &headers).await?;
    service.revoke_own_inbox_client(&client).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn reject_browser(headers: &HeaderMap) -> Result<(), ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    Ok(())
}

async fn authenticate<R: ConsumerRepository>(
    service: &InboxService<R>,
    headers: &HeaderMap,
) -> Result<InboxClient, ServiceError> {
    reject_browser(headers)?;
    let authorization = headers.get_all("authorization");
    let mut values = authorization.iter();
    let token = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(ServiceError::Unauthorized)?;
    if values.next().is_some() {
        return Err(ServiceError::Unauthorized);
    }
    service.authenticate_inbox_client(token).await
}

/// Read only explicitly granted inboxes. Does not mark read, deliver, close or answer.
#[utoipa::path(get, path="/v1/consumer/inbox", tag="Consumers", params(super::PageQuery),
    security(("inboxConsumerBearer"=[])), responses((status=200, body=ConsumerInboxPage),
    (status=400, description="Invalid pagination"), (status=401, description="Invalid/revoked consumer key"),
    (status=403, description="No grants or browser request"), (status=503, description="Storage unavailable")))]
pub(super) async fn list<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Query(query): Query<super::PageQuery>,
) -> Result<Json<ConsumerInboxPage>, ServiceError> {
    let client = authenticate(&service, &headers).await?;
    Ok(Json(
        service
            .consumer_inbox(
                &client,
                query.after.unwrap_or(0),
                query.limit.unwrap_or(50),
                query.include_inactive.unwrap_or(false),
            )
            .await?,
    ))
}

/// Explicit shared read receipt, requiring the current canMarkRead grant. Not a source action.
#[utoipa::path(put, path="/v1/consumer/inbox/{id}/read", tag="Consumers",
    params(("id"=i64, Path, description="AInbox entry ID in an explicitly granted inbox")),
    security(("inboxConsumerBearer"=[])), responses((status=200, body=ConsumerInboxEntry),
    (status=401, description="Invalid/revoked consumer key"), (status=403, description="Read-only grant or browser request"),
    (status=404, description="Not found or outside granted inboxes"), (status=503, description="Storage unavailable")))]
pub(super) async fn mark_read<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<ConsumerInboxEntry>, ServiceError> {
    let client = authenticate(&service, &headers).await?;
    Ok(Json(service.consumer_mark_read(&client, id).await?))
}

/// Atomically admit one addressed action and its durable job. Never a source/model completion receipt.
#[utoipa::path(post, path="/v1/consumers/inbox/{id}/actions", tag="Consumers",
    params(("id"=i64, Path)), request_body=ConsumerActionDraft, security(("inboxConsumerBearer"=[])),
    responses((status=202, body=ActionReceipt, description="Action and outbox committed"),
    (status=200, body=ActionReceipt, description="Exact own repeat"), (status=400, description="Invalid action/answer"),
    (status=401, description="Invalid/revoked key"), (status=403, description="Missing action grant or browser request"),
    (status=404, description="Entry absent/outside read grants"), (status=409, description="Conflict, stale or not actionable"),
    (status=413, description="Body exceeds 2 MiB"), (status=422, description="Invalid DTO"), (status=503, description="Not durably accepted")))]
pub(super) async fn action<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<ConsumerActionDraft>,
) -> Result<Response, ServiceError> {
    let client = authenticate(&service, &headers).await?;
    let published = service.consumer_action(&client, id, draft).await?;
    Ok((
        if published.created {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(published.receipt),
    )
        .into_response())
}

/// Read only the caller's receipt while retaining read access; action grants are not needed to reconcile.
#[utoipa::path(get, path="/v1/consumers/inbox/{id}/actions/{operationId}", tag="Consumers",
    params(("id"=i64, Path), ("operationId"=String, Path)), security(("inboxConsumerBearer"=[])),
    responses((status=200, body=ActionReceipt), (status=401, description="Invalid/revoked key"),
    (status=403, description="Browser request"), (status=404, description="Not an own receipt in a readable inbox"),
    (status=503, description="Unavailable")))]
pub(super) async fn action_status<R: ConsumerRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path((id, operation_id)): Path<(i64, String)>,
) -> Result<Json<ActionReceipt>, ServiceError> {
    let client = authenticate(&service, &headers).await?;
    Ok(Json(
        service
            .consumer_action_receipt(&client, id, &operation_id)
            .await?,
    ))
}
