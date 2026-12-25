use std::sync::Arc;

use ainbox_application::consumers::self_access::{
    ConsumerSelfError, ConsumerSelfStore, current_consumer, revoke_current_consumer,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};

use crate::{
    consumers::{InboxClientInfo, InboxGrant},
    service::ServiceError,
};

/// Self-management is bound only to its Application-owned port, not InboxService.
pub fn routes<R: ConsumerSelfStore + 'static, S: Clone + Send + Sync + 'static>(
    store: Arc<R>,
) -> Router<S> {
    Router::new()
        .route(
            "/v1/consumers/current",
            get(current::<R>).delete(revoke::<R>),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(store)
}

/// Only this active Consumer's metadata and explicitly granted inboxes; never its token/hash.
#[utoipa::path(get, path="/v1/consumers/current", tag="Consumers", operation_id="getCurrentConsumer",
    security(("inboxConsumerBearer"=[])), responses((status=200, body=InboxClientInfo),
    (status=401, description="Invalid/revoked Consumer key"), (status=403, description="Browser request"),
    (status=503, description="Storage unavailable")))]
pub(crate) async fn current<R: ConsumerSelfStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
) -> Result<Json<InboxClientInfo>, ServiceError> {
    let token = super::consumer_auth::bearer(&headers)?;
    let profile = current_consumer(store.as_ref(), token)
        .await
        .map_err(http_error)?;
    Ok(Json(InboxClientInfo {
        id: profile.id,
        name: profile.name,
        created_at_millis: profile.created_at_millis,
        revoked_at_millis: profile.revoked_at_millis,
        grants: profile
            .grants
            .into_iter()
            .map(|grant| InboxGrant {
                inbox: grant.inbox,
                can_mark_read: grant.can_mark_read,
                can_create_task: grant.can_create_task,
                can_answer_questions: grant.can_answer_questions,
            })
            .collect(),
    }))
}

/// Revokes only the caller's Consumer key, not another registration or its Producer role/history.
#[utoipa::path(delete, path="/v1/consumers/current", tag="Consumers", operation_id="revokeCurrentConsumer",
    security(("inboxConsumerBearer"=[])), responses((status=204, description="Own Consumer key revoked"),
    (status=401, description="Invalid/revoked Consumer key"), (status=403, description="Browser request"),
    (status=503, description="Revoke not confirmed")))]
pub(crate) async fn revoke<R: ConsumerSelfStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    let token = super::consumer_auth::bearer(&headers)?;
    revoke_current_consumer(store.as_ref(), token)
        .await
        .map_err(http_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn http_error(error: ConsumerSelfError) -> ServiceError {
    match error {
        ConsumerSelfError::Unauthorized => ServiceError::Unauthorized,
        ConsumerSelfError::Unavailable => ServiceError::Unavailable,
    }
}
