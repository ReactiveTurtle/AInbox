//! Provider identity, independent of OpenCode and notification channels.
use serde::{Deserialize, Serialize};

pub mod actions;
pub mod events;
pub mod questions;

/// Shared preference for completion only; never authorizes questions or actions.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompletionPolicy {
    pub enabled: bool,
    pub revision: i64,
    pub enabled_since_millis: Option<i64>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationDraft {
    pub name: String,
    /// Provider API base URL; registration stores it but does not contact it.
    pub api_base_url: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredIntegration {
    pub id: i64,
    /// Secret returned only on creation; never available through GET.
    pub token: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInfo {
    pub id: i64,
    pub name: String,
    pub api_base_url: String,
    pub created_at_millis: i64,
    /// Source-side classification/enforcement; not retroactive notification filtering.
    pub include_child_sessions: bool,
    pub enabled_since_millis: Option<i64>,
}
