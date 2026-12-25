//! Immutable source snapshots and terminal obsolescence, without native source types.
use serde::{Deserialize, Serialize};

use super::project_context::ProjectContext;
use super::questions::Question;
use crate::inbox::{NotificationDraft, single_line};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceReference {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl SourceReference {
    fn validate(&self) -> Result<(), &'static str> {
        let fields = [
            &self.project_id,
            &self.session_id,
            &self.execution_id,
            &self.message_id,
            &self.request_id,
        ];
        if fields.iter().all(|field| field.is_none())
            || fields
                .into_iter()
                .flatten()
                .any(|value| value.trim().is_empty() || !single_line(value, 200))
        {
            return Err(
                "sourceRef must contain at least one nonblank 1-200 character identifier without controls",
            );
        }
        Ok(())
    }
}

impl From<SourceReference> for ainbox_domain::source::SourceReference {
    fn from(reference: SourceReference) -> Self {
        Self {
            project_id: reference.project_id,
            session_id: reference.session_id,
            execution_id: reference.execution_id,
            message_id: reference.message_id,
            request_id: reference.request_id,
        }
    }
}

/// Explicit successful execution marker, never inferred from source names or IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct Completion {}

impl<'de> Deserialize<'de> for Completion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A derived empty struct also accepts an empty JSON array. This marker
        // deliberately accepts only the contract's empty object, not [] or null.
        let fields =
            std::collections::BTreeMap::<String, serde::de::IgnoredAny>::deserialize(deserializer)?;
        if fields.is_empty() {
            Ok(Self {})
        } else {
            Err(serde::de::Error::custom(
                "completion must be an empty object",
            ))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ObsoleteReason {
    SourceContinued,
    SourceClosed,
    AnsweredElsewhere,
    Replaced,
    Withdrawn,
}

impl ObsoleteReason {
    pub(crate) fn text(&self) -> &'static str {
        match self {
            Self::SourceContinued => "sourceContinued",
            Self::SourceClosed => "sourceClosed",
            Self::AnsweredElsewhere => "answeredElsewhere",
            Self::Replaced => "replaced",
            Self::Withdrawn => "withdrawn",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum IntegrationEvent {
    Active {
        #[serde(rename = "externalId")]
        external_id: String,
        title: String,
        message: String,
        #[serde(rename = "sourceRef")]
        source_ref: Option<Box<SourceReference>>,
        /// Read-only question snapshot. Requires sourceRef.requestId; not permission to reply.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "question_if_present"
        )]
        #[schema(value_type = Question)]
        question: Option<Question>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "completion_if_present"
        )]
        completion: Option<Completion>,
        #[serde(
            default,
            rename = "sessionTitle",
            skip_serializing_if = "Option::is_none"
        )]
        session_title: Option<String>,
        #[serde(
            default,
            rename = "projectContext",
            skip_serializing_if = "Option::is_none"
        )]
        project_context: Option<ProjectContext>,
    },
    Obsolete {
        #[serde(rename = "externalId")]
        external_id: String,
        reason: ObsoleteReason,
    },
}

// Missing means a text event. Explicit null is not a typed question object.
fn question_if_present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Question>, D::Error> {
    Question::deserialize(deserializer).map(Some)
}

fn completion_if_present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Completion>, D::Error> {
    Completion::deserialize(deserializer).map(Some)
}

impl IntegrationEvent {
    pub fn external_id(&self) -> &str {
        match self {
            Self::Active { external_id, .. } | Self::Obsolete { external_id, .. } => external_id,
        }
    }

    pub fn validate(self) -> Result<Self, &'static str> {
        match self {
            Self::Active {
                external_id,
                title,
                message,
                source_ref,
                question,
                completion,
                session_title,
                project_context,
            } => {
                if message.contains('\0') {
                    return Err("message must not contain NUL");
                }
                if let Some(reference) = &source_ref {
                    reference.validate()?;
                }
                if let Some(question) = &question {
                    if source_ref
                        .as_ref()
                        .and_then(|reference| reference.request_id.as_ref())
                        .is_none()
                    {
                        return Err("Question requires sourceRef.requestId");
                    }
                    question.validate()?;
                }
                if completion.is_some()
                    && (question.is_some()
                        || source_ref.as_ref().is_none_or(|reference| {
                            reference.session_id.is_none()
                                || reference.message_id.is_none()
                                || reference.request_id.is_some()
                        }))
                {
                    return Err(
                        "Completion requires exact session/message references and no question/request",
                    );
                }
                if let Some(title) = &session_title
                    && (title.trim().is_empty()
                        || !single_line(title, 240)
                        || source_ref
                            .as_ref()
                            .is_none_or(|reference| reference.session_id.is_none()))
                {
                    return Err(
                        "sessionTitle requires a session reference and 1-240 characters without controls",
                    );
                }
                let draft = NotificationDraft {
                    external_id,
                    title,
                    message,
                    session_id: None,
                }
                .validate()?;
                if let Some(context) = &project_context {
                    context.validate()?;
                    if source_ref
                        .as_ref()
                        .is_none_or(|reference| reference.project_id.is_none())
                    {
                        return Err("projectContext requires sourceRef.projectId");
                    }
                }
                Ok(Self::Active {
                    external_id: draft.external_id,
                    title: draft.title,
                    message: draft.message,
                    source_ref,
                    question,
                    completion,
                    session_title,
                    project_context,
                })
            }
            Self::Obsolete {
                external_id,
                reason,
            } => {
                let external_id = external_id.trim().to_owned();
                if !single_line(&external_id, 200) {
                    return Err("externalId must contain 1-200 characters without controls");
                }
                Ok(Self::Obsolete {
                    external_id,
                    reason,
                })
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationItemState {
    Active,
    Obsolete,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationEventReceipt {
    pub external_id: String,
    /// Current saved state, which may be obsolete even for an active publication.
    pub state: IntegrationItemState,
    pub changed: bool,
}

pub struct PublishedIntegrationEvent {
    pub receipt: IntegrationEventReceipt,
    pub created: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalize_address_and_title_but_preserve_message_and_source_identity() {
        let event: IntegrationEvent = serde_json::from_value(json!({"state":"active",
            "externalId":" event ","title":" Done ","message":"  Exact\n😀  ",
            "sourceRef":{"sessionId":"ses_source","messageId":"msg_source"}}))
        .unwrap();
        let result = serde_json::to_value(event.validate().unwrap()).unwrap();
        assert_eq!(result["externalId"], "event");
        assert_eq!(result["title"], "Done");
        assert_eq!(result["message"], "  Exact\n😀  ");
        assert_eq!(
            result["sourceRef"],
            json!({"sessionId":"ses_source","messageId":"msg_source"})
        );
    }

    #[test]
    fn reject_empty_invalid_or_invented_source_fields_and_payloads() {
        for reference in [
            json!({}),
            json!({"sessionId":" "}),
            json!({"sessionId":"s\n"}),
            json!({"requestId":"x".repeat(201)}),
        ] {
            let event: IntegrationEvent = serde_json::from_value(json!({"state":"active",
                "externalId":"id","title":"Done","message":"Text","sourceRef":reference}))
            .unwrap();
            assert!(event.validate().is_err());
        }
        for value in [
            json!({"state":"obsolete","externalId":"id","reason":"sourceClosed","callback":"http://other/"}),
            json!({"state":"obsolete","externalId":"id","reason":"networkError"}),
            json!({"state":"active","externalId":"id","title":"Done","message":"Text","sourceRef":{"nativeCommand":"grant"}}),
            json!({"state":"obsolete","externalId":"id","reason":"sourceClosed","message":"Text"}),
        ] {
            assert!(serde_json::from_value::<IntegrationEvent>(value).is_err());
        }
        let event: IntegrationEvent = serde_json::from_value(json!({"state":"active",
            "externalId":"id","title":"Done","message":"Text\0"}))
        .unwrap();
        assert!(event.validate().is_err());
    }
}
