use super::*;
use std::{
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct Store {
    calls: Mutex<Vec<(&'static str, String)>>,
    error: Option<ConsumerSelfError>,
}

impl ConsumerSelfStore for Store {
    async fn current(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<ConsumerProfile, ConsumerSelfError> {
        self.calls
            .lock()
            .unwrap()
            .push(("current", credential.as_str().into()));
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(ConsumerProfile {
            id: 7,
            name: "own consumer".into(),
            created_at_millis: 123,
            revoked_at_millis: None,
            grants: vec![],
        })
    }

    async fn revoke(&self, credential: ConsumerCredential<'_>) -> Result<(), ConsumerSelfError> {
        self.calls
            .lock()
            .unwrap()
            .push(("revoke", credential.as_str().into()));
        self.error.map_or(Ok(()), Err)
    }
}

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the in-memory fixture must complete immediately"),
    }
}

#[test]
fn self_usecases_require_only_the_narrow_port_and_keep_exact_credential_bytes() {
    let store = Store::default();
    let token = format!("ainbox_{}", "aB".repeat(32));
    let profile = ready(current_consumer(&store, &token)).unwrap();
    assert_eq!(profile.id, 7);
    assert_eq!(profile.name, "own consumer");
    assert_eq!(profile.created_at_millis, 123);
    assert_eq!(profile.revoked_at_millis, None);
    assert!(profile.grants.is_empty());
    ready(revoke_current_consumer(&store, &token)).unwrap();
    assert_eq!(
        *store.calls.lock().unwrap(),
        [("current", token.clone()), ("revoke", token)]
    );
}

#[test]
fn invalid_credentials_never_reach_either_store_operation() {
    let store = Store::default();
    for token in ["", "ainbox_short", " Bearer invalid"] {
        assert!(matches!(
            ready(current_consumer(&store, token)),
            Err(ConsumerSelfError::Unauthorized)
        ));
        assert_eq!(
            ready(revoke_current_consumer(&store, token)),
            Err(ConsumerSelfError::Unauthorized)
        );
    }
    assert!(store.calls.lock().unwrap().is_empty());
}

#[test]
fn both_operations_preserve_port_errors_without_reporting_success() {
    let token = format!("ainbox_{}", "F".repeat(64));
    for error in [
        ConsumerSelfError::Unauthorized,
        ConsumerSelfError::Unavailable,
    ] {
        let store = Store {
            error: Some(error),
            ..Store::default()
        };
        assert!(matches!(ready(current_consumer(&store, &token)), Err(actual) if actual == error));
        assert_eq!(ready(revoke_current_consumer(&store, &token)), Err(error));
        assert_eq!(store.calls.lock().unwrap().len(), 2);
    }
}
