use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Serialize;

pub(crate) use crate::api::pagination::PageQuery;

pub(super) mod choices;
mod integrations;
mod openapi;
pub(super) mod text_requests;
mod ui;

pub fn with_ui(router: Router, directory: &std::path::Path) -> Router {
    ui::attach(router, directory)
}

use crate::{
    inbox::{Consumer, InboxEntry, InboxPage, NotificationDraft},
    service::{InboxRepository, InboxService, ServiceError},
};

pub fn router<R: InboxRepository + 'static>(service: InboxService<R>) -> Router {
    finish(inbox_routes().merge(openapi::swagger_ui()), service)
}

/// SQLite core explicitly opts into registration; legacy routers do not advertise/expose it.
pub fn core_router<
    R: crate::service::integrations::IntegrationRepository
        + ainbox_application::consumers::actions::ConsumerActionStore
        + ainbox_application::consumers::ConsumerRegistrationStore
        + ainbox_application::consumers::self_access::ConsumerSelfStore
        + ainbox_application::consumers::inbox::ConsumerInboxStore
        + ainbox_application::producers::ProducerIdentityStore
        + 'static,
>(
    service: InboxService<R>,
) -> Router {
    let registration = crate::api::consumer_registration::routes(Arc::clone(&service.repository));
    let self_access = crate::api::consumer_self::routes(Arc::clone(&service.repository));
    let consumer_inbox = crate::api::consumer_inbox::routes(Arc::clone(&service.repository));
    let consumer_actions = crate::api::consumer_actions::routes(Arc::clone(&service.repository));
    let producer_identity = crate::api::producer_identity::routes(Arc::clone(&service.repository));
    finish(
        inbox_routes()
            .merge(registration)
            .merge(self_access)
            .merge(consumer_inbox)
            .merge(integrations::routes())
            .merge(producer_identity)
            .merge(consumer_actions)
            .merge(openapi::core_swagger_ui()),
        service,
    )
}

fn inbox_routes<R: InboxRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        .route("/health", get(health::<R>))
        .route("/v1/inbox", get(list::<R>))
        .route("/v1/notifications", post(publish::<R>))
        .route("/v1/notifications/{id}/read", put(mark_read::<R>))
        .merge(choices::routes())
        .merge(text_requests::routes())
}

fn finish<R: InboxRepository + 'static>(
    router: Router<Arc<InboxService<R>>>,
    service: InboxService<R>,
) -> Router {
    router
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(axum::middleware::map_response(no_store))
        .with_state(Arc::new(service))
}

pub(crate) async fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        "cache-control",
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

pub(super) async fn authenticate<R: InboxRepository>(
    service: &InboxService<R>,
    headers: &HeaderMap,
) -> Result<Consumer, ServiceError> {
    // This consumer API has no cookies/admin UI. A cross-origin browser request is never trusted.
    if headers.contains_key("origin") {
        return Err(ServiceError::Forbidden);
    }
    let token = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(ServiceError::Unauthorized)?;
    service.authenticate(token).await
}

#[derive(Serialize, utoipa::ToSchema)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ErrorResponse {
    error: &'static str,
}

/// Check the configured storage.
#[utoipa::path(
    get, path = "/health", tag = "Service", operation_id = "health",
    responses(
        (status = 200, description = "Storage is reachable", body = HealthResponse),
        (status = 503, description = "Storage is unavailable", body = ErrorResponse)
    )
)]
async fn health<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
) -> Result<Json<HealthResponse>, ServiceError> {
    service.health().await?;
    Ok(Json(HealthResponse { status: "ok" }))
}

/// Read this consumer's Inbox without marking records read or consuming them for others.
///
/// Requires read permission. TodoGraph can both publish and read with a read-publish key;
/// explicit read state is shared, while delivery and pagination remain independent.
#[utoipa::path(
    get, path = "/v1/inbox", tag = "Inbox", operation_id = "listInbox",
    params(PageQuery), security(("consumerBearer" = [])),
    responses(
        (status = 200, description = "Page ordered by ascending entry ID", body = InboxPage),
        (status = 400, description = "Invalid query; extractor errors may be plain text"),
        (status = 401, description = "Missing, invalid or revoked consumer key", body = ErrorResponse),
        (status = 403, description = "Missing read permission or an Origin header was supplied", body = ErrorResponse),
        (status = 503, description = "Storage is unavailable", body = ErrorResponse)
    )
)]
async fn list<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Query(query): Query<PageQuery>,
) -> Result<Json<InboxPage>, ServiceError> {
    let consumer = authenticate(&service, &headers).await?;
    Ok(Json(
        service
            .list(
                &consumer,
                query.after.unwrap_or(0),
                query.limit.unwrap_or(50),
                query.include_inactive.unwrap_or(false),
            )
            .await?,
    ))
}

/// Persist a notification and its delivery outbox record in one transaction.
///
/// Requires publish permission. Source is the authenticated publisher, never a request field.
/// Reuse externalId after an unknown HTTP outcome: exact repeats return the existing entry.
/// Acceptance does not mean Telegram delivery. sessionId is attribution, not a reply command.
#[utoipa::path(
    post, path = "/v1/notifications", tag = "Inbox", operation_id = "publishNotification",
    request_body = NotificationDraft, security(("consumerBearer" = [])),
    responses(
        (status = 201, description = "Notification and delivery outbox committed", body = InboxEntry),
        (status = 200, description = "Exact idempotent repeat", body = InboxEntry),
        (status = 400, description = "Invalid fields or JSON syntax; extractor errors may be plain text"),
        (status = 401, description = "Missing, invalid or revoked consumer key", body = ErrorResponse),
        (status = 403, description = "Missing publish permission or an Origin header was supplied", body = ErrorResponse),
        (status = 409, description = "Same externalId has different content for this source", body = ErrorResponse),
        (status = 413, description = "JSON body exceeds 2 MiB"),
        (status = 415, description = "Content-Type must be application/json"),
        (status = 422, description = "JSON does not match the request schema"),
        (status = 503, description = "Storage is unavailable; admission was not confirmed", body = ErrorResponse)
    )
)]
async fn publish<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Json(draft): Json<NotificationDraft>,
) -> Result<Response, ServiceError> {
    let consumer = authenticate(&service, &headers).await?;
    let published = service.publish(&consumer, draft).await?;
    let status = if published.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(published.entry)).into_response())
}

/// Mark a notification explicitly read, shared by all authorized readers of its Inbox.
///
/// Requires read permission. Repeating the action preserves the first read time.
/// Does not confirm delivery, resolve an interaction or change delivery cursors.
#[utoipa::path(
    put, path = "/v1/notifications/{id}/read", tag = "Inbox", operation_id = "markNotificationRead",
    params(("id" = i64, Path, description = "Notification ID in the consumer's Inbox")),
    security(("consumerBearer" = [])),
    responses(
        (status = 200, description = "Shared explicit read state", body = InboxEntry),
        (status = 400, description = "Invalid numeric path parameter"),
        (status = 401, description = "Missing, invalid or revoked consumer key", body = ErrorResponse),
        (status = 403, description = "Missing read permission or an Origin header was supplied", body = ErrorResponse),
        (status = 404, description = "Entry is absent or belongs to another Inbox", body = ErrorResponse),
        (status = 503, description = "Storage is unavailable", body = ErrorResponse)
    )
)]
async fn mark_read<R: InboxRepository>(
    State(service): State<Arc<InboxService<R>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<InboxEntry>, ServiceError> {
    let consumer = authenticate(&service, &headers).await?;
    Ok(Json(service.mark_read(&consumer, id).await?))
}

impl IntoResponse for ServiceError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "A valid consumer bearer key is required",
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "This consumer cannot perform that action",
            ),
            Self::Invalid(message) => (StatusCode::BAD_REQUEST, message),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "externalId already has different content for this source",
            ),
            Self::ChoiceConflict => (
                StatusCode::CONFLICT,
                "The addressed request is closed, already has another answer, or the resolution differs",
            ),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "Entry not found in this consumer's inbox",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Inbox storage is unavailable; admission was not confirmed",
            ),
        };
        (
            status,
            [("cache-control", "no-store")],
            Json(ErrorResponse { error: message }),
        )
            .into_response()
    }
}
