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
    integrations::questions::QuestionField,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub question_fields: Vec<WorkspaceQuestionField>,
}

/// Read-only presentation: no field keys, option values, answers or action credentials.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceQuestionField {
    #[serde(rename = "type")]
    pub kind: WorkspaceFieldKind,
    pub title: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<WorkspaceQuestionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_custom: Option<bool>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceFieldKind {
    Text,
    SingleChoice,
    MultipleChoice,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct WorkspaceQuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
impl From<QuestionField> for WorkspaceQuestionField {
    fn from(field: QuestionField) -> Self {
        let (kind, title, required, description, options, allow_custom) = match field {
            QuestionField::Text {
                title,
                required,
                description,
                ..
            } => (
                WorkspaceFieldKind::Text,
                title,
                required,
                description,
                Vec::new(),
                None,
            ),
            QuestionField::SingleChoice {
                title,
                required,
                description,
                options,
                allow_custom,
                ..
            } => (
                WorkspaceFieldKind::SingleChoice,
                title,
                required,
                description,
                options,
                Some(allow_custom),
            ),
            QuestionField::MultipleChoice {
                title,
                required,
                description,
                options,
                allow_custom,
                ..
            } => (
                WorkspaceFieldKind::MultipleChoice,
                title,
                required,
                description,
                options,
                Some(allow_custom),
            ),
        };
        Self {
            kind,
            title,
            required,
            description,
            options: options
                .into_iter()
                .map(|option| WorkspaceQuestionOption {
                    label: option.label,
                    description: option.description,
                })
                .collect(),
            allow_custom,
        }
    }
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
