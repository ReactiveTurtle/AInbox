//! Basic addressed-action policy. Saved Question semantics remain with admission.
use std::collections::BTreeMap;

use super::owner::CreationId;

pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    NewTask,
    AnswerQuestion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionState {
    Pending,
    Dispatching,
    Accepted,
    Stale,
    Rejected,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerValue {
    Text(String),
    Multiple(Vec<String>),
}

pub enum AnswerValueRef<'a> {
    Text(&'a str),
    Multiple(&'a [String]),
}

impl AnswerValue {
    pub fn as_ref(&self) -> AnswerValueRef<'_> {
        match self {
            Self::Text(text) => AnswerValueRef::Text(text),
            Self::Multiple(values) => AnswerValueRef::Multiple(values),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
        match self {
            Self::NewTask { operation_id, text } => validate_new_task(operation_id, text),
            Self::AnswerQuestion {
                operation_id,
                answer,
            } => validate_answer_payload(
                operation_id,
                answer
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_ref())),
            ),
        }
    }
}

fn validate_operation_id(operation_id: &str) -> Result<(), &'static str> {
    CreationId::parse(operation_id)
        .map(|_| ())
        .map_err(|_| "operationId must be a canonical lowercase UUIDv4")
}

pub fn validate_new_task(operation_id: &str, text: &str) -> Result<(), &'static str> {
    validate_operation_id(operation_id)?;
    if text.trim().is_empty() || text.contains('\0') || text.len() > MAX_MESSAGE_BYTES {
        return Err("newTask requires nonblank text without NUL, at most 1 MiB");
    }
    Ok(())
}

pub fn validate_answer_payload<'a>(
    operation_id: &str,
    answer: impl IntoIterator<Item = (&'a str, AnswerValueRef<'a>)>,
) -> Result<(), &'static str> {
    validate_operation_id(operation_id)?;
    let mut bytes = 0_usize;
    for (key, value) in answer {
        bytes = bytes.saturating_add(key.len());
        match value {
            AnswerValueRef::Text(text) => add_text_bytes(&mut bytes, text)?,
            AnswerValueRef::Multiple(values) => {
                for text in values {
                    add_text_bytes(&mut bytes, text)?;
                }
            }
        }
    }
    // Keep this after the entire iteration: even a later NUL wins over budget.
    if bytes > MAX_MESSAGE_BYTES {
        return Err("Answer string values must not exceed 1 MiB");
    }
    Ok(())
}

fn add_text_bytes(bytes: &mut usize, text: &str) -> Result<(), &'static str> {
    if text.contains('\0') {
        return Err("Answer must not contain NUL");
    }
    *bytes = bytes.saturating_add(text.len());
    Ok(())
}

#[cfg(test)]
mod tests;
