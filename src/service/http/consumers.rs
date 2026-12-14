use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, put},
};

use crate::{
    consumers::{ConsumerInboxEntry, ConsumerInboxPage, InboxClient},
    service::{InboxService, ServiceError, consumers::ConsumerRepository},
};

pub(super) fn routes<R: ConsumerRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        .route("/v1/consumer/inbox", get(list::<R>))
        .route("/v1/consumer/inbox/{id}/read", put(mark_read::<R>))
}

async fn authenticate<R: ConsumerRepository>(
    service: &InboxService<R>,
    headers: &HeaderMap,
) -> Result<InboxClient, ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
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
