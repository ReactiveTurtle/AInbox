use std::sync::Arc;

use ainbox_application::consumers::{
    ConsumerRegistrationStore, RegisterConsumerError, register_consumer,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};

use crate::{
    consumers::{ConsumerRegistration, CreatedInboxClient},
    service::ServiceError,
};

/// Bound separately from the other routes: registration needs no InboxService.
pub fn routes<R: ConsumerRegistrationStore + 'static, S: Clone + Send + Sync + 'static>(
    store: Arc<R>,
) -> Router<S> {
    Router::new()
        .route("/v1/consumers", post(register::<R>))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(store)
}

/// Registers a Consumer immediately, with no inbox grants and no Producer/admin permissions.
/// Each explicit POST creates a separate identity; a lost secret is never returned by GET.
#[utoipa::path(post, path="/v1/consumers", tag="Consumers", operation_id="registerConsumer",
    request_body=ConsumerRegistration, responses(
    (status=201, body=CreatedInboxClient, description="Consumer committed; live secret returned once, no inbox grants"),
    (status=400, description="Invalid name"), (status=403, description="Browser request"),
    (status=413, description="Registration JSON exceeds 16 KiB"), (status=422, description="Invalid schema or unknown fields"),
    (status=503, description="Registration not confirmed")))]
pub(crate) async fn register<R: ConsumerRegistrationStore>(
    State(store): State<Arc<R>>,
    headers: HeaderMap,
    Json(draft): Json<ConsumerRegistration>,
) -> Result<(StatusCode, Json<CreatedInboxClient>), ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let created = register_consumer(store.as_ref(), &draft.name)
        .await
        .map_err(|error| match error {
            RegisterConsumerError::InvalidName => {
                ServiceError::Invalid("name must contain 1-120 characters without controls")
            }
            RegisterConsumerError::Unavailable => ServiceError::Unavailable,
        })?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedInboxClient {
            id: created.id,
            token: created.token,
        }),
    ))
}
