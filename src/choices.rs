//! Addressed choices belong to the publisher; no workflow execution or native-chat inference.
use serde::{Deserialize, Serialize};

use crate::inbox::{NotificationDraft, single_line};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChoiceDraft {
    pub external_id: String,
    pub title: String,
    pub message: String,
    pub session_id: Option<String>,
    pub options: Vec<ChoiceOption>,
}

impl ChoiceDraft {
    pub fn validate(mut self) -> Result<Self, &'static str> {
        let notification = self.notification().validate()?;
        if self.message.contains('\0') {
            return Err("message must not contain NUL");
        }
        self.external_id = notification.external_id;
        self.title = notification.title;
        self.session_id = notification.session_id;
        if !(1..=32).contains(&self.options.len()) {
            return Err("A request needs 1-32 options");
        }
        let mut ids = std::collections::HashSet::new();
        for option in &mut self.options {
            option.id = option.id.trim().to_owned();
            option.label = option.label.trim().to_owned();
            if !single_line(&option.id, 128)
                || !single_line(&option.label, 240)
                || !ids.insert(option.id.clone())
                || option.description.as_ref().is_some_and(|text| {
                    text.len() > 16000 || text.trim().is_empty() || text.contains('\0')
                })
            {
                return Err(
                    "Use unique nonempty option IDs (1-128 characters), labels (1-240) and optional descriptions (1-16000 UTF-8 bytes)",
                );
            }
        }
        Ok(self)
    }
    pub fn notification(&self) -> NotificationDraft {
        NotificationDraft {
            external_id: self.external_id.clone(),
            title: self.title.clone(),
            message: self.message.clone(),
            session_id: self.session_id.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChoiceStatus {
    Pending,
    Answered,
    Applied,
    Rejected,
    Cancelled,
}
impl ChoiceStatus {
    pub fn text(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Answered => "answered",
            Self::Applied => "applied",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChoiceReplyDraft {
    pub option_id: String,
    pub comment: Option<String>,
}
impl ChoiceReplyDraft {
    pub fn validate(mut self) -> Result<Self, &'static str> {
        self.option_id = self.option_id.trim().to_owned();
        if !single_line(&self.option_id, 128)
            || self
                .comment
                .as_ref()
                .is_some_and(|text| text.len() > 16000 || text.contains('\0'))
        {
            return Err(
                "Use a nonempty optionId (1-128 characters) and comment up to 16000 UTF-8 bytes",
            );
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChoiceOutcome {
    Applied,
    Rejected,
}
impl ChoiceOutcome {
    pub fn status(self) -> ChoiceStatus {
        match self {
            Self::Applied => ChoiceStatus::Applied,
            Self::Rejected => ChoiceStatus::Rejected,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChoiceResolution {
    pub option_id: String,
    pub outcome: ChoiceOutcome,
    pub message: Option<String>,
}
impl ChoiceResolution {
    pub fn validate(mut self) -> Result<Self, &'static str> {
        self.option_id = self.option_id.trim().to_owned();
        if !single_line(&self.option_id, 128)
            || self
                .message
                .as_ref()
                .is_some_and(|text| text.len() > 16000 || text.contains('\0'))
            || self.outcome == ChoiceOutcome::Rejected
                && self
                    .message
                    .as_ref()
                    .is_none_or(|text| text.trim().is_empty())
        {
            return Err(
                "Resolve the exact optionId; rejection needs a message (up to 16000 UTF-8 bytes)",
            );
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceReply {
    pub option_id: String,
    pub comment: Option<String>,
    pub replied_at_millis: i64,
    /// Attribution of the authenticated client, not a claim of human approval.
    pub channel: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceRequest {
    /// Also the ID of the atomically published notification.
    pub id: i64,
    pub external_id: String,
    pub title: String,
    pub message: String,
    pub session_id: Option<String>,
    pub options: Vec<ChoiceOption>,
    pub status: ChoiceStatus,
    pub reply: Option<ChoiceReply>,
    pub created_at_millis: i64,
    pub resolved_at_millis: Option<i64>,
    pub resolution_message: Option<String>,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChoicePage {
    pub items: Vec<ChoiceRequest>,
    pub next_after: Option<i64>,
}
pub struct PublishedChoice {
    pub request: ChoiceRequest,
    pub created: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft() -> ChoiceDraft {
        ChoiceDraft {
            external_id: " task:execution:interaction ".into(),
            title: " Pick ".into(),
            message: "Result".into(),
            session_id: None,
            options: vec![ChoiceOption {
                id: "next".into(),
                label: "Continue".into(),
                description: Some("The result was accepted".into()),
            }],
        }
    }
    #[test]
    fn validates_options_without_guessing_routes_or_commands() {
        assert_eq!(
            draft().validate().unwrap().external_id,
            "task:execution:interaction"
        );
        let mut duplicate = draft();
        duplicate.options.push(duplicate.options[0].clone());
        assert!(duplicate.validate().is_err());
        let mut empty = draft();
        empty.options.clear();
        assert!(empty.validate().is_err());
        let mut nul = draft();
        nul.message.push('\0');
        assert!(nul.validate().is_err());
        assert!(
            ChoiceReplyDraft {
                option_id: "next".into(),
                comment: Some("bad\0text".into())
            }
            .validate()
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChoiceReplyDraft>(
                r#"{"optionId":"next","callback":"http://x"}"#
            )
            .is_err()
        );
        assert!(
            ChoiceResolution {
                option_id: "next".into(),
                outcome: ChoiceOutcome::Rejected,
                message: None
            }
            .validate()
            .is_err()
        );
    }
}
