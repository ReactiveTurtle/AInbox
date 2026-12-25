use std::sync::Arc;

use ainbox_application::consumers::actions::{self, ConsumerActionStore};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};

use crate::{
    consumers::actions::{ActionReceipt, ConsumerActionDraft},
    service::ServiceError,
};

mod mapping;

pub fn routes<R: ConsumerActionStore + 'static, S: Clone + Send + Sync + 'static>(
    store: Arc<R>,
) -> Router<S> {
    Router::new()
        .route("/v1/consumers/inbox/{id}/actions", post(action::<R>))
        .route(
            "/v1/consumers/inbox/{id}/actions/{operationId}",
            get(action_status::<R>),
        )
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(axum::middleware::map_response(
            crate::service::http::no_store,
        ))
        .with_state(store)
}

/// Atomically admit one addressed action and its durable job. Never a source/model completion receipt.
#[utoipa::path(post, path="/v1/consumers/inbox/{id}/actions", tag="Consumers",
    params(("id"=i64, Path)), request_body=ConsumerActionDraft, security(("inboxConsumerBearer"=[])),
    responses((status=202, body=ActionReceipt, description="Action and outbox committed"),
    (status=200, body=ActionReceipt, description="Exact own repeat"), (status=400, description="Invalid action/answer"),
    (status=401, description="Invalid/revoked key"), (status=403, description="Missing action grant or browser request"),
    (status=404, description="Entry absent/outside read grants"), (status=409, description="Conflict, stale or not actionable"),
    (status=413, description="Body exceeds 2 MiB"), (status=422, description="Invalid DTO"), (status=503, description="Not durably accepted")))]
pub(crate) async fn action<R: ConsumerActionStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<ConsumerActionDraft>,
) -> Result<Response, ServiceError> {
    let token = super::consumer_auth::bearer(&headers)?;
    let published = actions::admit(store.as_ref(), token, id, mapping::draft(draft))
        .await
        .map_err(mapping::error)?;
    Ok((
        if published.created {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(mapping::receipt(published.receipt)),
    )
        .into_response())
}

/// Read only the caller's receipt while retaining read access; action grants are not needed to reconcile.
#[utoipa::path(get, path="/v1/consumers/inbox/{id}/actions/{operationId}", tag="Consumers",
    params(("id"=i64, Path), ("operationId"=String, Path)), security(("inboxConsumerBearer"=[])),
    responses((status=200, body=ActionReceipt), (status=401, description="Invalid/revoked key"),
    (status=403, description="Browser request"), (status=404, description="Not an own receipt in a readable inbox"),
    (status=503, description="Unavailable")))]
pub(crate) async fn action_status<R: ConsumerActionStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
    Path((id, operation_id)): Path<(i64, String)>,
) -> Result<Json<ActionReceipt>, ServiceError> {
    let token = super::consumer_auth::bearer(&headers)?;
    actions::receipt(store.as_ref(), token, id, &operation_id)
        .await
        .map(mapping::receipt)
        .map(Json)
        .map_err(mapping::error)
}
