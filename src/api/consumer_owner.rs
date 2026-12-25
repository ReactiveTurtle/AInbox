//! Owner-only Consumer management; bearer credentials never confer owner authority.
use std::sync::Arc;

use ainbox_application::consumers::{
    owner_access::{self, ConsumerOwnerError, ConsumerOwnerStore},
    self_access::{ConsumerGrant, ConsumerProfile},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;

use crate::{
    consumers::{CreatedInboxClient, GrantableInbox, InboxClientInfo, InboxGrant, InboxSource},
    secrets::SecretStore,
    service::{ServiceError, admin::LocalAdmin},
};

struct Owner<R, S: SecretStore> {
    store: R,
    admin: Arc<LocalAdmin<S>>,
}

pub fn routes<R: ConsumerOwnerStore + 'static, S: SecretStore + 'static>(
    store: R,
    admin: Arc<LocalAdmin<S>>,
) -> Router {
    Router::new()
        .route("/admin/session", get(session::<R, S>))
        .route("/admin/consumer-inboxes", get(inboxes::<R, S>))
        .route("/admin/consumers", get(list::<R, S>).post(create::<R, S>))
        .route("/admin/consumers/{id}/grants", put(replace::<R, S>))
        .route("/admin/consumers/{id}/revoke", post(revoke::<R, S>))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(axum::middleware::map_response(
            crate::service::http::no_store,
        ))
        .with_state(Arc::new(Owner { store, admin }))
}

async fn session<R: ConsumerOwnerStore, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn inboxes<R: ConsumerOwnerStore, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Vec<GrantableInbox>>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    let inboxes = owner_access::grantable_inboxes(&owner.store)
        .await
        .map_err(http_error)?;
    Ok(Json(
        inboxes
            .into_iter()
            .map(|i| GrantableInbox {
                inbox: i.inbox,
                sources: i
                    .sources
                    .into_iter()
                    .map(|s| InboxSource {
                        id: s.id,
                        name: s.name,
                    })
                    .collect(),
            })
            .collect(),
    ))
}

async fn list<R: ConsumerOwnerStore, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Vec<InboxClientInfo>>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(
        owner_access::list_consumers(&owner.store)
            .await
            .map_err(http_error)?
            .into_iter()
            .map(wire_profile)
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateClient {
    name: String,
    grants: Vec<InboxGrant>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceGrants {
    grants: Vec<InboxGrant>,
}

async fn create<R: ConsumerOwnerStore, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Json(draft): Json<CreateClient>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    let values = headers.get_all("idempotency-key");
    let mut values = values.iter();
    let request_id = values
        .next()
        .and_then(|value| value.to_str().ok())
        .filter(|value| crate::consumers::valid_creation_id(value))
        .ok_or(ServiceError::Invalid(
            "Idempotency-Key must be one canonical lowercase UUIDv4",
        ))?;
    if values.next().is_some() {
        return Err(ServiceError::Invalid("Supply exactly one Idempotency-Key"));
    }
    match owner_access::create_consumer(
        &owner.store,
        request_id,
        &draft.name,
        &application_grants(draft.grants),
    )
    .await
    .map_err(http_error)
    {
        Ok(c) => Ok((
            StatusCode::CREATED,
            Json(CreatedInboxClient {
                id: c.id,
                token: c.token,
            }),
        )
            .into_response()),
        Err(ServiceError::Conflict) => Ok((
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error":"creation_already_admitted"})),
        )
            .into_response()),
        Err(error) => Err(error),
    }
}

async fn replace<R: ConsumerOwnerStore, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<ReplaceGrants>,
) -> Result<StatusCode, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner_access::replace_grants(&owner.store, id, &application_grants(draft.grants))
        .await
        .map_err(http_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke<R: ConsumerOwnerStore, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner_access::revoke_consumer(&owner.store, id)
        .await
        .map_err(http_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn application_grants(grants: Vec<InboxGrant>) -> Vec<ConsumerGrant> {
    grants
        .into_iter()
        .map(|g| ConsumerGrant {
            inbox: g.inbox,
            can_mark_read: g.can_mark_read,
            can_create_task: g.can_create_task,
            can_answer_questions: g.can_answer_questions,
        })
        .collect()
}

fn wire_profile(p: ConsumerProfile) -> InboxClientInfo {
    InboxClientInfo {
        id: p.id,
        name: p.name,
        created_at_millis: p.created_at_millis,
        revoked_at_millis: p.revoked_at_millis,
        grants: p
            .grants
            .into_iter()
            .map(|g| InboxGrant {
                inbox: g.inbox,
                can_mark_read: g.can_mark_read,
                can_create_task: g.can_create_task,
                can_answer_questions: g.can_answer_questions,
            })
            .collect(),
    }
}

fn http_error(error: ConsumerOwnerError) -> ServiceError {
    match error {
        ConsumerOwnerError::Invalid(message) => ServiceError::Invalid(message),
        ConsumerOwnerError::NotFound => ServiceError::NotFound,
        ConsumerOwnerError::Conflict => ServiceError::Conflict,
        ConsumerOwnerError::Unavailable => ServiceError::Unavailable,
    }
}
