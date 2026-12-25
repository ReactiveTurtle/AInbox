use super::*;
use std::{
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

const OP: &str = "01234567-89ab-4cde-8f01-23456789abcd";
fn token() -> String {
    format!("ainbox_{}", "a".repeat(64))
}
fn draft(operation_id: &str, text: &str) -> ConsumerActionDraft {
    ConsumerActionDraft::NewTask {
        operation_id: operation_id.into(),
        text: text.into(),
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("immediate pure fake expected"),
    }
}
#[derive(Default)]
struct Store {
    calls: Mutex<Vec<String>>,
    auth_error: Option<ConsumerActionError>,
    action_error: Option<ConsumerActionError>,
    repeat: bool,
}
impl ConsumerActionStore for Store {
    async fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<AuthenticatedConsumer, ConsumerActionError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("auth:{}", credential.as_str()));
        self.auth_error
            .map_or(Ok(AuthenticatedConsumer { id: 42 }), Err)
    }
    async fn admit(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        draft: ConsumerActionDraft,
    ) -> Result<PublishedAction, ConsumerActionError> {
        self.calls.lock().unwrap().push(format!(
            "admit:{}:{}:{}",
            consumer.id,
            id.get(),
            draft.operation_id()
        ));
        if let Some(error) = self.action_error {
            return Err(error);
        }
        Ok(PublishedAction {
            created: !self.repeat,
            receipt: result(draft.operation_id()),
        })
    }
    async fn receipt(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        operation_id: CreationId<'_>,
    ) -> Result<ActionReceipt, ConsumerActionError> {
        self.calls.lock().unwrap().push(format!(
            "receipt:{}:{}:{}",
            consumer.id,
            id.get(),
            operation_id.as_str()
        ));
        self.action_error
            .map_or(Ok(result(operation_id.as_str())), Err)
    }
}
fn result(operation_id: &str) -> ActionReceipt {
    ActionReceipt {
        operation_id: operation_id.into(),
        state: ActionState::Pending,
        reason: None,
    }
}

#[test]
fn malformed_credentials_never_reach_any_store_operation() {
    let store = Store::default();
    for bad in ["", "bearer", "ainbox_abc"] {
        assert_eq!(
            ready(admit(&store, bad, -1, draft("bad", ""))),
            Err(ConsumerActionError::Unauthorized)
        );
        assert_eq!(
            ready(receipt(&store, bad, -1, "bad")),
            Err(ConsumerActionError::Unauthorized)
        );
    }
    assert!(store.calls.lock().unwrap().is_empty());
}

#[test]
fn active_lookup_error_wins_over_invalid_entry_and_draft_or_receipt() {
    for error in [
        ConsumerActionError::Unauthorized,
        ConsumerActionError::Unavailable,
    ] {
        let store = Store {
            auth_error: Some(error),
            ..Store::default()
        };
        assert_eq!(
            ready(admit(&store, &token(), -1, draft("bad", ""))),
            Err(error)
        );
        assert_eq!(ready(receipt(&store, &token(), -1, "bad")), Err(error));
        assert_eq!(
            *store.calls.lock().unwrap(),
            [format!("auth:{}", token()), format!("auth:{}", token())]
        );
    }
}

#[test]
fn positive_entry_is_checked_after_auth_and_before_draft_policy() {
    let store = Store::default();
    for id in [i64::MIN, -1, 0] {
        assert_eq!(
            ready(admit(&store, &token(), id, draft("bad", ""))),
            Err(ConsumerActionError::NotFound)
        );
        assert_eq!(
            ready(receipt(&store, &token(), id, "bad")),
            Err(ConsumerActionError::NotFound)
        );
    }
    assert_eq!(store.calls.lock().unwrap().len(), 6);
    assert!(
        store
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|c| c.starts_with("auth:"))
    );
}

#[test]
fn draft_policy_precedes_transaction_grants_and_duplicate_checks() {
    let store = Store {
        action_error: Some(ConsumerActionError::Forbidden),
        ..Store::default()
    };
    assert_eq!(
        ready(admit(&store, &token(), 1, draft("bad", ""))),
        Err(ConsumerActionError::Invalid(
            "operationId must be a canonical lowercase UUIDv4"
        ))
    );
    assert_eq!(
        ready(admit(&store, &token(), 1, draft(OP, ""))),
        Err(ConsumerActionError::Invalid(
            "newTask requires nonblank text without NUL, at most 1 MiB"
        ))
    );
    assert_eq!(
        ready(receipt(&store, &token(), 1, "bad")),
        Err(ConsumerActionError::NotFound)
    );
    assert_eq!(store.calls.lock().unwrap().len(), 3);
    assert!(
        store
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|c| c.starts_with("auth:"))
    );
}

#[test]
fn only_resolved_actor_and_exact_address_reach_the_narrow_port() {
    for repeat in [false, true] {
        let store = Store {
            repeat,
            ..Store::default()
        };
        let published = ready(admit(&store, &token(), i64::MAX, draft(OP, "  task\n😀 "))).unwrap();
        assert_eq!(published.created, !repeat);
        assert_eq!(published.receipt, result(OP));
        assert_eq!(ready(receipt(&store, &token(), 7, OP)).unwrap(), result(OP));
        assert_eq!(
            *store.calls.lock().unwrap(),
            [
                format!("auth:{}", token()),
                format!("admit:42:{}:{OP}", i64::MAX),
                format!("auth:{}", token()),
                format!("receipt:42:7:{OP}")
            ]
        );
    }
}

#[test]
fn reachable_transaction_errors_are_not_hidden_or_reclassified() {
    for error in [
        ConsumerActionError::Unauthorized,
        ConsumerActionError::Forbidden,
        ConsumerActionError::NotFound,
        ConsumerActionError::Conflict,
        ConsumerActionError::Unavailable,
        ConsumerActionError::Invalid("saved question"),
    ] {
        let store = Store {
            action_error: Some(error),
            ..Store::default()
        };
        assert_eq!(
            ready(admit(&store, &token(), 1, draft(OP, "task"))),
            Err(error)
        );
        assert_eq!(ready(receipt(&store, &token(), 1, OP)), Err(error));
    }
}
