//! Consumer inbox HTTP is bound only to the Application-owned read port.
use std::sync::Arc;

use ainbox_application::consumers::inbox::{self, ConsumerInboxError, ConsumerInboxStore};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, put},
};

use super::pagination::PageQuery;
use crate::{
    consumers::{ConsumerInboxEntry, ConsumerInboxPage},
    service::ServiceError,
};

mod projection_map;

pub fn routes<R: ConsumerInboxStore + 'static, S: Clone + Send + Sync + 'static>(
    store: Arc<R>,
) -> Router<S> {
    Router::new()
        .route("/v1/consumers/inbox", get(list::<R>))
        .route("/v1/consumers/inbox/{id}/read", put(mark_read::<R>))
        .route("/v1/consumer/inbox", get(list::<R>))
        .route("/v1/consumer/inbox/{id}/read", put(mark_read::<R>))
        .layer(axum::middleware::map_response(
            crate::service::http::no_store,
        ))
        .with_state(store)
}

/// Read only explicitly granted inboxes. Does not mark read, deliver, close or answer.
#[utoipa::path(get, path="/v1/consumer/inbox", tag="Consumers", params(PageQuery),
    security(("inboxConsumerBearer"=[])), responses((status=200, body=ConsumerInboxPage),
    (status=400, description="Invalid pagination"), (status=401, description="Invalid/revoked consumer key"),
    (status=403, description="No grants or browser request"), (status=503, description="Storage unavailable")))]
pub(crate) async fn list<R: ConsumerInboxStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
    Query(query): Query<PageQuery>,
) -> Result<Json<ConsumerInboxPage>, ServiceError> {
    let token = super::consumer_auth::bearer(&headers)?;
    let page = inbox::list(
        store.as_ref(),
        token,
        query.after.unwrap_or(0),
        query.limit.unwrap_or(50),
        query.include_inactive.unwrap_or(false),
    )
    .await
    .map_err(http_error)?;
    Ok(Json(ConsumerInboxPage {
        items: page.items.into_iter().map(projection_map::entry).collect(),
        next_after: page.next_after,
    }))
}

/// Explicit shared read receipt, requiring the current canMarkRead grant. Not a source action.
#[utoipa::path(put, path="/v1/consumer/inbox/{id}/read", tag="Consumers",
    params(("id"=i64, Path, description="AInbox entry ID in an explicitly granted inbox")),
    security(("inboxConsumerBearer"=[])), responses((status=200, body=ConsumerInboxEntry),
    (status=401, description="Invalid/revoked consumer key"), (status=403, description="Read-only grant or browser request"),
    (status=404, description="Not found or outside granted inboxes"), (status=503, description="Storage unavailable")))]
pub(crate) async fn mark_read<R: ConsumerInboxStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<ConsumerInboxEntry>, ServiceError> {
    let token = super::consumer_auth::bearer(&headers)?;
    inbox::mark_read(store.as_ref(), token, id)
        .await
        .map(projection_map::entry)
        .map(Json)
        .map_err(http_error)
}

fn http_error(error: ConsumerInboxError) -> ServiceError {
    match error {
        ConsumerInboxError::Unauthorized => ServiceError::Unauthorized,
        ConsumerInboxError::Forbidden => ServiceError::Forbidden,
        ConsumerInboxError::NotFound => ServiceError::NotFound,
        ConsumerInboxError::Unavailable => ServiceError::Unavailable,
        ConsumerInboxError::InvalidPagination => {
            ServiceError::Invalid("after must be nonnegative; limit must be 1-100")
        }
    }
}
