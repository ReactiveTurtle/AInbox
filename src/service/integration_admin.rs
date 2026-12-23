//! Owner-only Producer registry, token revocation and policy. Source classification stays outside core.
use std::{future::Future, sync::Arc};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::HeaderMap,
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};

use super::{ServiceError, admin::LocalAdmin};
use crate::secrets::SecretStore;

pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationPolicy {
    pub id: i64,
    /// Self-asserted integration label, not a trusted identity assertion.
    pub name: String,
    pub include_child_sessions: bool,
    pub revision: i64,
}

/// Owner registry projection; no provider URL, token/hash or inferred online state.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProducerRegistration {
    pub id: i64,
    pub name: String,
    pub created_at_millis: i64,
    pub revoked_at_millis: Option<i64>,
    pub can_read_own: bool,
    pub can_publish: bool,
}

pub trait IntegrationAdminRepository: Send + Sync {
    fn completion_policy(
        &self,
    ) -> impl Future<Output = Result<crate::integrations::CompletionPolicy, ServiceError>> + Send;
    fn set_completion_policy(
        &self,
        enabled: bool,
        expected_revision: i64,
    ) -> impl Future<Output = Result<crate::integrations::CompletionPolicy, ServiceError>> + Send;
    fn list_producer_registrations(
        &self,
    ) -> impl Future<Output = Result<Vec<ProducerRegistration>, ServiceError>> + Send;
    fn revoke_producer_registration(
        &self,
        id: i64,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
    fn list_integration_policies(
        &self,
    ) -> impl Future<Output = Result<Vec<IntegrationPolicy>, ServiceError>> + Send;
    fn set_integration_policy(
        &self,
        id: i64,
        include_child_sessions: bool,
        expected_revision: i64,
    ) -> impl Future<Output = Result<IntegrationPolicy, ServiceError>> + Send;
}

struct Owner<R, S: SecretStore> {
    repository: R,
    admin: Arc<LocalAdmin<S>>,
}

pub fn routes<R: IntegrationAdminRepository + 'static, S: SecretStore + 'static>(
    repository: R,
    admin: Arc<LocalAdmin<S>>,
) -> Router {
    Router::new()
        .route(
            "/admin/completion-policy",
            get(completion_policy::<R, S>).put(update_completion_policy::<R, S>),
        )
        .route("/admin/producers", get(producers::<R, S>))
        .route(
            "/admin/producers/{id}/revoke",
            post(revoke_producer::<R, S>),
        )
        .route("/admin/integrations", get(list::<R, S>))
        .route(
            "/admin/integrations/{id}/notification-policy",
            put(update::<R, S>),
        )
        .layer(DefaultBodyLimit::max(4096))
        .layer(axum::middleware::map_response(super::http::no_store))
        .with_state(Arc::new(Owner { repository, admin }))
}

async fn producers<R: IntegrationAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ProducerRegistration>>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(owner.repository.list_producer_registrations().await?))
}

async fn completion_policy<R: IntegrationAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<crate::integrations::CompletionPolicy>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(owner.repository.completion_policy().await?))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateCompletionPolicy {
    enabled: bool,
    expected_revision: i64,
}
async fn update_completion_policy<R: IntegrationAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Json(draft): Json<UpdateCompletionPolicy>,
) -> Result<Json<crate::integrations::CompletionPolicy>, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    Ok(Json(
        owner
            .repository
            .set_completion_policy(draft.enabled, draft.expected_revision)
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeProducer {}

async fn revoke_producer<R: IntegrationAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(_draft): Json<RevokeProducer>,
) -> Result<axum::http::StatusCode, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    if id <= 0 {
        return Err(ServiceError::Invalid("Supply a positive Producer id"));
    }
    owner.repository.revoke_producer_registration(id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn list<R: IntegrationAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Vec<IntegrationPolicy>>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(owner.repository.list_integration_policies().await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdatePolicy {
    include_child_sessions: bool,
    expected_revision: i64,
}

async fn update<R: IntegrationAdminRepository, S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(draft): Json<UpdatePolicy>,
) -> Result<Json<IntegrationPolicy>, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    Ok(Json(
        owner
            .repository
            .set_integration_policy(id, draft.include_child_sessions, draft.expected_revision)
            .await?,
    ))
}
