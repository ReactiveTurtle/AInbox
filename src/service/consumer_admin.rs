//! Owner-only key provisioning. These routes never accept publisher/consumer bearer credentials.
use std::{future::Future, sync::Arc};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;

use super::{ServiceError, admin::LocalAdmin};
use crate::{
    consumers::{CreatedInboxClient, GrantableInbox, InboxClientInfo, InboxGrant},
    secrets::SecretStore,
};

pub trait ConsumerAdminRepository: Send + Sync {
    fn list_inbox_clients(
        &self,
    ) -> impl Future<Output = Result<Vec<InboxClientInfo>, ServiceError>> + Send;
    fn grantable_inboxes(
        &self,
    ) -> impl Future<Output = Result<Vec<GrantableInbox>, ServiceError>> + Send;
    fn create_inbox_client(
        &self,
        request_id: &str,
        name: &str,
        grants: &[InboxGrant],
    ) -> impl Future<Output = Result<CreatedInboxClient, ServiceError>> + Send;
    fn replace_inbox_grants(
        &self,
        id: i64,
        grants: &[InboxGrant],
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
    fn revoke_inbox_client(&self, id: i64)
    -> impl Future<Output = Result<(), ServiceError>> + Send;
}

struct Owner<R, S: SecretStore> {
    repository: R,
    admin: Arc<LocalAdmin<S>>,
}

pub fn routes<R: ConsumerAdminRepository + 'static, S: SecretStore + 'static>(
    repository: R,
    admin: Arc<LocalAdmin<S>>,
) -> Router {
    Router::new()
        .route("/admin/session", get(session::<R, S>))
        .route("/admin/consumer-inboxes", get(inboxes::<R, S>))
        .route("/admin/consumers", get(list::<R, S>).post(create::<R, S>))
        .route("/admin/consumers/{id}/grants", put(replace::<R, S>))
        .route("/admin/consumers/{id}/revoke", post(revoke::<R, S>))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(axum::middleware::map_response(super::http::no_store))
        .with_state(Arc::new(Owner { repository, admin }))
}

async fn session<R: ConsumerAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(StatusCode::NO_CONTENT)
}
async fn inboxes<R: ConsumerAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Vec<GrantableInbox>>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(owner.repository.grantable_inboxes().await?))
}
async fn list<R: ConsumerAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Vec<InboxClientInfo>>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(owner.repository.list_inbox_clients().await?))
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

async fn create<R: ConsumerAdminRepository, S: SecretStore + 'static>(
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
    match owner
        .repository
        .create_inbox_client(request_id, &draft.name, &draft.grants)
        .await
    {
        Ok(created) => Ok((StatusCode::CREATED, Json(created)).into_response()),
        Err(ServiceError::Conflict) => Ok((
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error":"creation_already_admitted"})),
        )
            .into_response()),
        Err(error) => Err(error),
    }
}
async fn replace<R: ConsumerAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<ReplaceGrants>,
) -> Result<StatusCode, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner
        .repository
        .replace_inbox_grants(id, &draft.grants)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn revoke<R: ConsumerAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner.repository.revoke_inbox_client(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
