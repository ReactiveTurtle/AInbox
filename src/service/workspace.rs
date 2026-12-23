//! Local owner's workspace. Consumer keys/rights are never exposed to the browser.
use std::{future::Future, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};

use crate::{
    secrets::SecretStore,
    service::{ServiceError, admin::LocalAdmin},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub source: String,
    pub title: String,
    pub message: String,
    pub session_id: Option<String>,
    pub created_at_millis: Option<i64>,
    #[serde(default)]
    pub read_at_millis: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReadReceipt {
    pub id: String,
    pub read_at_millis: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacePage {
    pub items: Vec<WorkspaceEntry>,
    pub next_before: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceQuery {
    pub before: Option<String>,
    #[serde(default)]
    pub history: bool,
    pub limit: Option<i64>,
}

impl WorkspaceQuery {
    pub fn bounds(&self) -> Result<(i32, i64, i64), ServiceError> {
        let limit = self.limit.unwrap_or(10);
        if !(1..=20).contains(&limit) {
            return Err(ServiceError::Invalid("limit must be between 1 and 20"));
        }
        let Some(cursor) = &self.before else {
            return Ok((2, i64::MAX, limit));
        };
        let (kind, id) = cursor
            .split_once(':')
            .ok_or(ServiceError::Invalid("Invalid workspace cursor"))?;
        let bucket = match kind {
            "q" => 1,
            "n" => 0,
            _ => return Err(ServiceError::Invalid("Invalid workspace cursor")),
        };
        let id = id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(ServiceError::Invalid("Invalid workspace cursor"))?;
        Ok((bucket, id, limit))
    }
}

pub trait WorkspaceRepository: Send + Sync {
    fn workspace_mark_read(
        &self,
        id: i64,
    ) -> impl Future<Output = Result<WorkspaceReadReceipt, ServiceError>> + Send;

    fn workspace(
        &self,
        query: &WorkspaceQuery,
    ) -> impl Future<Output = Result<WorkspacePage, ServiceError>> + Send;
}

struct Workspace<R, S: SecretStore> {
    repository: R,
    admin: Arc<LocalAdmin<S>>,
}

pub fn routes<R: WorkspaceRepository + 'static, S: SecretStore + 'static>(
    repository: R,
    admin: Arc<LocalAdmin<S>>,
) -> Router {
    Router::new()
        .route("/admin/inbox", get(list::<R, S>))
        .route("/admin/inbox/{id}/read", put(mark_read::<R, S>))
        .layer(axum::middleware::map_response(
            crate::service::http::no_store,
        ))
        .with_state(Arc::new(Workspace { repository, admin }))
}

async fn list<R: WorkspaceRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<Workspace<R, S>>>,
    headers: HeaderMap,
    Query(query): Query<WorkspaceQuery>,
) -> Result<Json<WorkspacePage>, ServiceError> {
    app.admin.authorize(&headers, false)?;
    query.bounds()?;
    Ok(Json(app.repository.workspace(&query).await?))
}

async fn mark_read<R: WorkspaceRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<Workspace<R, S>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<WorkspaceReadReceipt>, ServiceError> {
    app.admin.authorize(&headers, true)?;
    let number = id
        .strip_prefix("n:")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|number| *number > 0 && id == format!("n:{number}"))
        .ok_or(ServiceError::NotFound)?;
    Ok(Json(app.repository.workspace_mark_read(number).await?))
}
