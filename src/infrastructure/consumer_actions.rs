use ainbox_application::consumers::{
    actions::{ActionReceipt, ConsumerActionError, ConsumerActionStore, PublishedAction},
    inbox::AuthenticatedConsumer,
};
use ainbox_domain::consumers::{
    actions::ConsumerActionDraft, credential::ConsumerCredential, inbox::InboxEntryId,
    owner::CreationId,
};

use crate::{
    consumers::{InboxClient, actions as wire},
    service::{ServiceError, consumers::ConsumerRepository, token_hash},
    sqlite::SqliteInbox,
};

impl ConsumerActionStore for SqliteInbox {
    async fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<AuthenticatedConsumer, ConsumerActionError> {
        self.inbox_client(&token_hash(credential.as_str()))
            .await
            .map_err(store_error)?
            .map(|client| AuthenticatedConsumer { id: client.id })
            .ok_or(ConsumerActionError::Unauthorized)
    }

    async fn admit(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        draft: ConsumerActionDraft,
    ) -> Result<PublishedAction, ConsumerActionError> {
        // The existing IMMEDIATE SQL transaction owns rechecks, exact wire-payload
        // comparison, stored Question semantics and atomic action/outbox commit.
        let published = self
            .consumer_action(
                &InboxClient { id: consumer.id },
                id.get(),
                draft_wire(draft),
            )
            .await
            .map_err(store_error)?;
        Ok(PublishedAction {
            created: published.created,
            receipt: receipt(published.receipt),
        })
    }

    async fn receipt(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        operation_id: CreationId<'_>,
    ) -> Result<ActionReceipt, ConsumerActionError> {
        self.consumer_action_receipt(
            &InboxClient { id: consumer.id },
            id.get(),
            operation_id.as_str(),
        )
        .await
        .map(receipt)
        .map_err(store_error)
    }
}

fn draft_wire(draft: ConsumerActionDraft) -> wire::ConsumerActionDraft {
    draft.into()
}

fn receipt(receipt: wire::ActionReceipt) -> ActionReceipt {
    let state = receipt.state.into();
    ActionReceipt {
        operation_id: receipt.operation_id,
        state,
        reason: receipt.reason,
    }
}

fn store_error(error: ServiceError) -> ConsumerActionError {
    match error {
        ServiceError::Unauthorized => ConsumerActionError::Unauthorized,
        ServiceError::Forbidden => ConsumerActionError::Forbidden,
        ServiceError::NotFound => ConsumerActionError::NotFound,
        ServiceError::Conflict => ConsumerActionError::Conflict,
        ServiceError::Invalid(reason) => ConsumerActionError::Invalid(reason),
        ServiceError::Unavailable => ConsumerActionError::Unavailable,
        // The unchanged action repository never emits ChoiceConflict.
        ServiceError::ChoiceConflict => ConsumerActionError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ainbox_domain::consumers::actions as domain;
    use std::collections::BTreeMap;

    const OP: &str = "01234567-89ab-4cde-8f01-23456789abcd";

    #[test]
    fn new_task_mapping_moves_the_original_strings_and_keeps_stored_wire_bytes() {
        let text = "  exact\n😀  ".to_owned();
        let pointer = text.as_ptr();
        let draft = draft_wire(ConsumerActionDraft::NewTask {
            operation_id: OP.into(),
            text,
        });
        let wire::ConsumerActionDraft::NewTask { text, .. } = &draft else {
            panic!("newTask expected")
        };
        assert_eq!(text.as_ptr(), pointer);
        assert_eq!(
            serde_json::to_string(&draft).unwrap(),
            format!(
                "{{\"type\":\"newTask\",\"operationId\":\"{OP}\",\"text\":\"  exact\\n😀  \"}}"
            )
        );
    }

    #[test]
    fn answer_mapping_keeps_sorted_keys_exact_strings_and_multiple_order_duplicates() {
        let answer = BTreeMap::from([
            ("z".into(), domain::AnswerValue::Text("  😀\n ".into())),
            (
                "a".into(),
                domain::AnswerValue::Multiple(vec!["2".into(), "1".into(), "2".into()]),
            ),
            ("empty".into(), domain::AnswerValue::Multiple(vec![])),
        ]);
        let draft = draft_wire(ConsumerActionDraft::AnswerQuestion {
            operation_id: OP.into(),
            answer,
        });
        assert_eq!(
            serde_json::to_string(&draft).unwrap(),
            format!(
                "{{\"type\":\"answerQuestion\",\"operationId\":\"{OP}\",\"answer\":{{\"a\":[\"2\",\"1\",\"2\"],\"empty\":[],\"z\":\"  😀\\n \"}}}}"
            )
        );
    }

    #[test]
    fn every_stored_receipt_state_and_reason_maps_without_loss() {
        for (root, pure) in [
            (wire::ActionState::Pending, domain::ActionState::Pending),
            (
                wire::ActionState::Dispatching,
                domain::ActionState::Dispatching,
            ),
            (wire::ActionState::Accepted, domain::ActionState::Accepted),
            (wire::ActionState::Stale, domain::ActionState::Stale),
            (wire::ActionState::Rejected, domain::ActionState::Rejected),
            (wire::ActionState::Unknown, domain::ActionState::Unknown),
        ] {
            for reason in [None, Some(" exact reason 😀 ".to_owned())] {
                assert_eq!(
                    receipt(wire::ActionReceipt {
                        operation_id: OP.into(),
                        state: root,
                        reason: reason.clone()
                    }),
                    ActionReceipt {
                        operation_id: OP.into(),
                        state: pure,
                        reason
                    }
                );
            }
        }
    }

    #[test]
    fn reachable_storage_errors_remain_distinct() {
        for (root, pure) in [
            (
                ServiceError::Unauthorized,
                ConsumerActionError::Unauthorized,
            ),
            (ServiceError::Forbidden, ConsumerActionError::Forbidden),
            (ServiceError::NotFound, ConsumerActionError::NotFound),
            (ServiceError::Conflict, ConsumerActionError::Conflict),
            (ServiceError::Unavailable, ConsumerActionError::Unavailable),
            (
                ServiceError::Invalid("saved question"),
                ConsumerActionError::Invalid("saved question"),
            ),
        ] {
            assert_eq!(store_error(root), pure);
        }
    }
}
