//! Independent Inbox API-client identities and read contracts, not publisher permissions.
use serde::{Deserialize, Serialize};

use crate::integrations::events::{Completion, SourceReference};
use crate::integrations::questions::Question;

pub mod actions;

#[derive(Clone, Copy)]
pub struct InboxClient {
    pub id: i64,
}

/// Public Consumer registration never accepts grants, role or callback configuration.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsumerRegistration {
    pub name: String,
}

/// Internal owner operation input. Not accepted by any public consumer endpoint.
#[derive(Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxGrant {
    pub inbox: String,
    pub can_mark_read: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_create_task: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_answer_questions: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Returned once to the registering client or provisioning owner; never available through GET.
#[derive(Serialize, utoipa::ToSchema)]
pub struct CreatedInboxClient {
    pub id: i64,
    pub token: String,
}

/// Canonical lowercase UUIDv4, generated once per explicit owner creation attempt.
/// This is an operation identifier, never an authentication credential.
pub(crate) fn valid_creation_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(*byte, b'a'..=b'f')
            }
        })
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxClientInfo {
    pub id: i64,
    pub name: String,
    pub created_at_millis: i64,
    pub revoked_at_millis: Option<i64>,
    pub grants: Vec<InboxGrant>,
}

/// A grant covers all sources sharing this exact inbox, including its history.
#[derive(Serialize)]
pub struct GrantableInbox {
    pub inbox: String,
    pub sources: Vec<InboxSource>,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxSource {
    pub id: i64,
    /// Unverified source display name, not an authorization identity.
    pub name: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConsumerItemState {
    Active,
    Inactive,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsumerInboxEntry {
    pub id: i64,
    pub source: InboxSource,
    pub title: String,
    pub message: String,
    #[schema(required = true)]
    pub source_ref: Option<SourceReference>,
    pub created_at_millis: i64,
    #[schema(required = true)]
    pub read_at_millis: Option<i64>,
    /// Inbox visibility only, not source reachability or permission to answer an interaction.
    pub state: ConsumerItemState,
    /// Current grant for this item, not a promise that a later request remains authorized.
    pub can_mark_read: bool,
    /// Saved question only, never an action grant. Absent for ordinary notifications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Question)]
    pub question: Option<Question>,
    /// Explicit source marker, not a permission to start another execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<Completion>,
    /// Immutable display snapshot, never an action address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// Advisory current actions, rechecked transactionally on POST.
    #[serde(default)]
    pub available_actions: Vec<actions::ActionKind>,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsumerInboxPage {
    pub items: Vec<ConsumerInboxEntry>,
    /// Pagination of one snapshot/pass, not a change-event cursor. Refresh existing pages for changes.
    #[schema(required = true)]
    pub next_after: Option<i64>,
}
