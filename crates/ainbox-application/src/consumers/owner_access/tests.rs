use super::*;
use std::{
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct Store {
    calls: Mutex<Vec<String>>,
    error: Option<ConsumerOwnerError>,
}
impl ConsumerOwnerStore for Store {
    async fn profiles(&self) -> Result<Vec<ConsumerProfile>, ConsumerOwnerError> {
        self.calls.lock().unwrap().push("profiles".into());
        self.error.map_or_else(
            || {
                Ok(vec![ConsumerProfile {
                    id: 2,
                    name: "revoked".into(),
                    created_at_millis: 3,
                    revoked_at_millis: Some(4),
                    grants: vec![],
                }])
            },
            Err,
        )
    }
    async fn grantable_inboxes(&self) -> Result<Vec<GrantableInbox>, ConsumerOwnerError> {
        self.calls.lock().unwrap().push("inboxes".into());
        self.error.map_or_else(
            || {
                Ok(vec![GrantableInbox {
                    inbox: " exact ".into(),
                    sources: vec![InboxSource {
                        id: 5,
                        name: "source".into(),
                    }],
                }])
            },
            Err,
        )
    }
    async fn create(
        &self,
        id: CreationId<'_>,
        name: &str,
        grants: &[ConsumerGrant],
    ) -> Result<RegisteredConsumer, ConsumerOwnerError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("create:{}:{name}:{}", id.as_str(), grants.len()));
        self.error.map_or_else(
            || {
                Ok(RegisteredConsumer {
                    id: 2,
                    token: "one-time-fixture".into(),
                })
            },
            Err,
        )
    }
    async fn replace_grants(
        &self,
        id: i64,
        grants: &[ConsumerGrant],
    ) -> Result<(), ConsumerOwnerError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("replace:{id}:{}", grants.len()));
        self.error.map_or(Ok(()), Err)
    }
    async fn revoke(&self, id: i64) -> Result<(), ConsumerOwnerError> {
        self.calls.lock().unwrap().push(format!("revoke:{id}"));
        self.error.map_or(Ok(()), Err)
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("immediate fake only"),
    }
}
const ID: &str = "01234567-89ab-4cde-8f01-23456789abcd";

#[test]
fn malformed_admission_id_never_reaches_port() {
    let store = Store::default();
    assert!(matches!(
        ready(create_consumer(&store, "bad", "", &[])),
        Err(ConsumerOwnerError::Invalid(_))
    ));
    assert!(store.calls.lock().unwrap().is_empty());
}

#[test]
fn drafts_are_not_prevalidated_ahead_of_atomic_admission() {
    let store = Store {
        error: Some(ConsumerOwnerError::Conflict),
        ..Store::default()
    };
    let grants = [ConsumerGrant {
        inbox: "".into(),
        can_mark_read: false,
        can_create_task: false,
        can_answer_questions: false,
    }];
    assert!(matches!(
        ready(create_consumer(&store, ID, "bad\nname", &grants)),
        Err(ConsumerOwnerError::Conflict)
    ));
    assert_eq!(
        *store.calls.lock().unwrap(),
        [format!("create:{ID}:bad\nname:1")]
    );
    // Delegation/order only. SQLite tests prove actual atomic admission.
}

#[test]
fn owner_port_alone_preserves_projections_secret_and_target_ids() {
    let store = Store::default();
    let profiles = ready(list_consumers(&store)).unwrap();
    assert_eq!(
        (profiles[0].id, profiles[0].revoked_at_millis),
        (2, Some(4))
    );
    let inboxes = ready(grantable_inboxes(&store)).unwrap();
    assert_eq!(inboxes[0].inbox, " exact ");
    assert_eq!(
        (
            inboxes[0].sources[0].id,
            inboxes[0].sources[0].name.as_str()
        ),
        (5, "source")
    );
    let created = ready(create_consumer(&store, ID, "name", &[])).unwrap();
    assert_eq!(
        (created.id, created.token.as_str()),
        (2, "one-time-fixture")
    );
    ready(replace_grants(&store, -1, &[])).unwrap();
    ready(revoke_consumer(&store, 0)).unwrap();
    assert_eq!(
        *store.calls.lock().unwrap(),
        [
            "profiles".into(),
            "inboxes".into(),
            format!("create:{ID}:name:0"),
            "replace:-1:0".into(),
            "revoke:0".into()
        ]
    );
}

#[test]
fn every_reachable_port_error_is_preserved_without_success() {
    for error in [
        ConsumerOwnerError::Invalid("existing message"),
        ConsumerOwnerError::NotFound,
        ConsumerOwnerError::Conflict,
        ConsumerOwnerError::Unavailable,
    ] {
        let store = Store {
            error: Some(error),
            ..Store::default()
        };
        assert!(matches!(ready(list_consumers(&store)), Err(e) if e == error));
        assert!(matches!(ready(grantable_inboxes(&store)), Err(e) if e == error));
        assert!(matches!(ready(create_consumer(&store, ID, "name", &[])), Err(e) if e == error));
        assert_eq!(ready(replace_grants(&store, 7, &[])), Err(error));
        assert_eq!(ready(revoke_consumer(&store, 8)), Err(error));
    }
}
