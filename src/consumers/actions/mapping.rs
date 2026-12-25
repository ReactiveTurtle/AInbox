//! Explicit owned wire/domain moves shared by API and persistence adapters.
use super::{ActionState, AnswerValue, ConsumerActionDraft};
use ainbox_domain::consumers::actions as domain;

impl From<AnswerValue> for domain::AnswerValue {
    fn from(value: AnswerValue) -> Self {
        match value {
            AnswerValue::Text(text) => Self::Text(text),
            AnswerValue::Multiple(values) => Self::Multiple(values),
        }
    }
}
impl From<domain::AnswerValue> for AnswerValue {
    fn from(value: domain::AnswerValue) -> Self {
        match value {
            domain::AnswerValue::Text(text) => Self::Text(text),
            domain::AnswerValue::Multiple(values) => Self::Multiple(values),
        }
    }
}
impl From<ConsumerActionDraft> for domain::ConsumerActionDraft {
    fn from(draft: ConsumerActionDraft) -> Self {
        match draft {
            ConsumerActionDraft::NewTask { operation_id, text } => {
                Self::NewTask { operation_id, text }
            }
            ConsumerActionDraft::AnswerQuestion {
                operation_id,
                answer,
            } => Self::AnswerQuestion {
                operation_id,
                answer: answer
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            },
        }
    }
}
impl From<domain::ConsumerActionDraft> for ConsumerActionDraft {
    fn from(draft: domain::ConsumerActionDraft) -> Self {
        match draft {
            domain::ConsumerActionDraft::NewTask { operation_id, text } => {
                Self::NewTask { operation_id, text }
            }
            domain::ConsumerActionDraft::AnswerQuestion {
                operation_id,
                answer,
            } => Self::AnswerQuestion {
                operation_id,
                answer: answer
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            },
        }
    }
}
impl From<ActionState> for domain::ActionState {
    fn from(state: ActionState) -> Self {
        match state {
            ActionState::Pending => Self::Pending,
            ActionState::Dispatching => Self::Dispatching,
            ActionState::Accepted => Self::Accepted,
            ActionState::Stale => Self::Stale,
            ActionState::Rejected => Self::Rejected,
            ActionState::Unknown => Self::Unknown,
        }
    }
}
impl From<domain::ActionState> for ActionState {
    fn from(state: domain::ActionState) -> Self {
        match state {
            domain::ActionState::Pending => Self::Pending,
            domain::ActionState::Dispatching => Self::Dispatching,
            domain::ActionState::Accepted => Self::Accepted,
            domain::ActionState::Stale => Self::Stale,
            domain::ActionState::Rejected => Self::Rejected,
            domain::ActionState::Unknown => Self::Unknown,
        }
    }
}
