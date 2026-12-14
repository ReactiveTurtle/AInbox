//! Publisher-owned free-text requests. Replies are data, never executable targets.
use crate::{
    choices::{ChoiceOutcome, ChoiceStatus},
    inbox::NotificationDraft,
};
use serde::{Deserialize, Serialize};

pub fn validate_draft(draft: NotificationDraft) -> Result<NotificationDraft, &'static str> {
    let draft = draft.validate()?;
    if draft.message.contains('\0') {
        return Err("message must not contain NUL");
    }
    Ok(draft)
}
#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextReplyDraft {
    pub text: String,
}
impl TextReplyDraft {
    pub fn validate(self) -> Result<Self, &'static str> {
        if self.text.trim().is_empty() || self.text.len() > 16000 || self.text.contains('\0') {
            return Err("Reply text must contain 1-16000 UTF-8 bytes without NUL");
        }
        Ok(self)
    }
}
#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextResolution {
    pub outcome: ChoiceOutcome,
    pub message: Option<String>,
}
impl TextResolution {
    pub fn validate(self) -> Result<Self, &'static str> {
        if self
            .message
            .as_ref()
            .is_some_and(|v| v.len() > 16000 || v.contains('\0'))
            || self.outcome == ChoiceOutcome::Rejected
                && self.message.as_ref().is_none_or(|v| v.trim().is_empty())
        {
            return Err("A rejected reply needs an explanation (up to 16000 bytes)");
        }
        Ok(self)
    }
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextReply {
    pub text: String,
    pub replied_at_millis: i64,
    pub channel: String,
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRequest {
    pub id: i64,
    pub external_id: String,
    pub title: String,
    pub message: String,
    pub session_id: Option<String>,
    pub status: ChoiceStatus,
    pub reply: Option<TextReply>,
    pub created_at_millis: i64,
    pub resolved_at_millis: Option<i64>,
    pub resolution_message: Option<String>,
}
#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRequestPage {
    pub items: Vec<TextRequest>,
    pub next_after: Option<i64>,
}
pub struct PublishedText {
    pub request: TextRequest,
    pub created: bool,
}
