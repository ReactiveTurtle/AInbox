//! Addressed user actions. No callback addresses, source selection or credentials in consumer input.
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
    inbox::MAX_MESSAGE_BYTES,
    integrations::questions::{Question, QuestionField},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    NewTask,
    AnswerQuestion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum AnswerValue {
    Text(String),
    Multiple(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConsumerActionDraft {
    NewTask {
        operation_id: String,
        text: String,
    },
    AnswerQuestion {
        operation_id: String,
        answer: BTreeMap<String, AnswerValue>,
    },
}

impl ConsumerActionDraft {
    pub fn operation_id(&self) -> &str {
        match self {
            Self::NewTask { operation_id, .. } | Self::AnswerQuestion { operation_id, .. } => {
                operation_id
            }
        }
    }
    pub fn kind(&self) -> ActionKind {
        match self {
            Self::NewTask { .. } => ActionKind::NewTask,
            Self::AnswerQuestion { .. } => ActionKind::AnswerQuestion,
        }
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if !super::valid_creation_id(self.operation_id()) {
            return Err("operationId must be a canonical lowercase UUIDv4");
        }
        match self {
            Self::NewTask { text, .. }
                if text.trim().is_empty()
                    || text.contains('\0')
                    || text.len() > MAX_MESSAGE_BYTES =>
            {
                Err("newTask requires nonblank text without NUL, at most 1 MiB")
            }
            Self::AnswerQuestion { answer, .. } => {
                let mut bytes = 0_usize;
                for (key, value) in answer {
                    bytes = bytes.saturating_add(key.len());
                    match value {
                        AnswerValue::Text(text) => {
                            if text.contains('\0') {
                                return Err("Answer must not contain NUL");
                            }
                            bytes = bytes.saturating_add(text.len());
                        }
                        AnswerValue::Multiple(values) => {
                            for text in values {
                                if text.contains('\0') {
                                    return Err("Answer must not contain NUL");
                                }
                                bytes = bytes.saturating_add(text.len());
                            }
                        }
                    }
                }
                if bytes > MAX_MESSAGE_BYTES {
                    return Err("Answer string values must not exceed 1 MiB");
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

pub fn validate_answer(
    question: &Question,
    answer: &BTreeMap<String, AnswerValue>,
) -> Result<(), &'static str> {
    let mut keys = HashSet::new();
    for field in &question.fields {
        let (key, required) = match field {
            QuestionField::Text { key, required, .. }
            | QuestionField::SingleChoice { key, required, .. }
            | QuestionField::MultipleChoice { key, required, .. } => (key, *required),
        };
        keys.insert(key.as_str());
        let Some(value) = answer.get(key) else {
            if required {
                return Err("A required question field is missing");
            }
            continue;
        };
        match (field, value) {
            (QuestionField::Text { .. }, AnswerValue::Text(text))
                if !required || !text.trim().is_empty() => {}
            (
                QuestionField::SingleChoice {
                    options,
                    allow_custom,
                    ..
                },
                AnswerValue::Text(text),
            ) if !text.trim().is_empty()
                && (*allow_custom || options.iter().any(|option| option.value == *text)) => {}
            (
                QuestionField::MultipleChoice {
                    options,
                    allow_custom,
                    ..
                },
                AnswerValue::Multiple(values),
            ) => {
                let unique: HashSet<_> = values.iter().collect();
                if (required && values.is_empty())
                    || unique.len() != values.len()
                    || values.iter().any(|text| {
                        text.trim().is_empty()
                            || (!*allow_custom
                                && !options.iter().any(|option| option.value == *text))
                    })
                {
                    return Err("Invalid multiple-choice answer");
                }
            }
            _ => return Err("Answer does not match the saved question field"),
        }
    }
    if answer.keys().any(|key| !keys.contains(key.as_str())) {
        return Err("Answer contains an unknown question field");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ActionState {
    Pending,
    Dispatching,
    Accepted,
    Stale,
    Rejected,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionReceipt {
    pub operation_id: String,
    pub state: ActionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub struct PublishedAction {
    pub created: bool,
    pub receipt: ActionReceipt,
}
