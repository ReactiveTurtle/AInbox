//! Consumer-facing data and invariants. No HTTP or database dependencies.

use serde::{Deserialize, Serialize};

pub use ainbox_domain::consumers::actions::MAX_MESSAGE_BYTES;

#[derive(Clone, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationDraft {
    /// Idempotency identifier within the authenticated publisher. Trimmed; 1–200 characters, no controls.
    pub external_id: String,
    /// Trimmed title: 1–240 characters, no controls.
    pub title: String,
    /// Exact nonblank text, at most 1 MiB of UTF-8 bytes. Never silently truncated.
    pub message: String,
    /// Source attribution only; it is never an executable reply target.
    pub session_id: Option<String>,
}

impl NotificationDraft {
    pub fn validate(mut self) -> Result<Self, &'static str> {
        self.external_id = self.external_id.trim().to_owned();
        self.title = self.title.trim().to_owned();
        if !single_line(&self.external_id, 200) || !single_line(&self.title, 240) {
            return Err(
                "externalId must contain 1-200 characters and title 1-240, without control characters",
            );
        }
        if self.message.trim().is_empty() || self.message.len() > MAX_MESSAGE_BYTES {
            return Err("message must be nonempty and at most 1 MiB of UTF-8 text");
        }
        if let Some(session_id) = &mut self.session_id {
            *session_id = session_id.trim().to_owned();
            if !single_line(session_id, 200) {
                return Err("sessionId must contain 1-200 characters when present");
            }
        }
        Ok(self)
    }
}

pub(crate) fn single_line(value: &str, maximum: usize) -> bool {
    !value.is_empty() && value.chars().count() <= maximum && !value.chars().any(char::is_control)
}

#[derive(Clone)]
pub struct Consumer {
    pub id: i64,
    pub name: String,
    pub inbox: String,
    pub can_read: bool,
    pub can_publish: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxEntry {
    pub id: i64,
    pub source: String,
    pub external_id: String,
    pub title: String,
    pub message: String,
    #[schema(required = true)]
    pub session_id: Option<String>,
    /// Unix milliseconds.
    pub created_at_millis: i64,
    /// Unix milliseconds of explicit human acknowledgement, shared by all authorized readers.
    #[schema(required = true)]
    pub read_at_millis: Option<i64>,
    /// Inactive independently of explicit read state. Retained in history.
    #[schema(required = true)]
    pub superseded_at_millis: Option<i64>,
    #[schema(required = true)]
    pub completion: Option<SessionCompletion>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCompletion {
    pub idle_message_id: String,
    pub message_id: String,
}

pub struct PublishedNotification {
    pub entry: InboxEntry,
    pub created: bool,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxPage {
    pub items: Vec<InboxEntry>,
    /// Next page cursor, or null. For later polling retain the last observed entry ID.
    #[schema(required = true)]
    pub next_after: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> NotificationDraft {
        NotificationDraft {
            external_id: " event-1 ".into(),
            title: " Итог ".into(),
            message: "  Точный ответ\n<script>данные</script>\n".into(),
            session_id: Some(" ses_example ".into()),
        }
    }

    #[test]
    fn validation_preserves_the_exact_message() {
        let original = draft();
        let validated = original.clone().validate().unwrap();
        assert_eq!(validated.message, original.message);
        assert_eq!(validated.external_id, "event-1");
        assert_eq!(validated.title, "Итог");
        assert_eq!(validated.session_id.as_deref(), Some("ses_example"));
    }

    #[test]
    fn rejects_invalid_fields_without_silent_truncation() {
        let mut invalid = draft();
        invalid.message = " \n".into();
        assert!(invalid.validate().is_err());
        let mut invalid = draft();
        invalid.message = "x".repeat(MAX_MESSAGE_BYTES + 1);
        assert!(invalid.validate().is_err());
        let mut invalid = draft();
        invalid.title = "a\nb".into();
        assert!(invalid.validate().is_err());
        let mut invalid = draft();
        invalid.external_id = " ".into();
        assert!(invalid.validate().is_err());
        let mut invalid = draft();
        invalid.session_id = Some(" ".into());
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn unknown_command_fields_are_not_accepted_as_notifications() {
        assert!(
            serde_json::from_str::<NotificationDraft>(
                r#"{"externalId":"1","title":"x","message":"x","callback":"http://elsewhere"}"#
            )
            .is_err()
        );
    }
}
