use ainbox_application::consumers::actions::{self as application, ConsumerActionError};
use ainbox_domain::consumers::actions as domain;

use crate::{consumers::actions as wire, service::ServiceError};

pub(super) fn draft(draft: wire::ConsumerActionDraft) -> domain::ConsumerActionDraft {
    // Move only. Basic policy must run in the auth-first Application use case.
    draft.into()
}

pub(super) fn receipt(receipt: application::ActionReceipt) -> wire::ActionReceipt {
    let state = receipt.state.into();
    wire::ActionReceipt {
        operation_id: receipt.operation_id,
        state,
        reason: receipt.reason,
    }
}

pub(super) fn error(error: ConsumerActionError) -> ServiceError {
    match error {
        ConsumerActionError::Unauthorized => ServiceError::Unauthorized,
        ConsumerActionError::Forbidden => ServiceError::Forbidden,
        ConsumerActionError::NotFound => ServiceError::NotFound,
        ConsumerActionError::Conflict => ServiceError::Conflict,
        ConsumerActionError::Unavailable => ServiceError::Unavailable,
        ConsumerActionError::Invalid(reason) => ServiceError::Invalid(reason),
    }
}
