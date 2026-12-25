use super::*;
use std::{
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

struct Store {
    calls: Mutex<Vec<(String, String)>>,
    read: bool,
    publish: bool,
    auth_error: Option<ProducerIdentityError>,
    operation_error: Option<ProducerIdentityError>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            read: true,
            publish: true,
            auth_error: None,
            operation_error: None,
        }
    }
}
impl ProducerIdentityStore for Store {
    async fn register(
        &self,
        name: ProducerName<'_>,
        raw_base_url: &str,
    ) -> Result<RegisteredProducer, ProducerIdentityError> {
        self.calls
            .lock()
            .unwrap()
            .push((name.as_str().into(), raw_base_url.into()));
        if let Some(error) = self.operation_error {
            return Err(error);
        }
        Ok(RegisteredProducer {
            id: 8,
            token: token(),
        })
    }
    async fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> Result<SourcePrincipal, ProducerIdentityError> {
        self.calls
            .lock()
            .unwrap()
            .push(("authenticate".into(), credential.as_str().into()));
        if let Some(error) = self.auth_error {
            return Err(error);
        }
        Ok(SourcePrincipal {
            id: 8,
            inbox: "own-source".into(),
            can_read: self.read,
            can_publish: self.publish,
        })
    }
    async fn current(
        &self,
        source: &SourcePrincipal,
    ) -> Result<ProducerProfile, ProducerIdentityError> {
        assert_eq!((source.id, source.inbox.as_str()), (8, "own-source"));
        self.calls
            .lock()
            .unwrap()
            .push(("current".into(), source.inbox.clone()));
        if let Some(error) = self.operation_error {
            return Err(error);
        }
        Ok(ProducerProfile {
            id: 8,
            name: "Agent".into(),
            api_base_url: "reference".into(),
            created_at_millis: 123,
            include_child_sessions: false,
            enabled_since_millis: None,
        })
    }
    async fn revoke(&self, source: &SourcePrincipal) -> Result<(), ProducerIdentityError> {
        assert_eq!((source.id, source.inbox.as_str()), (8, "own-source"));
        self.calls
            .lock()
            .unwrap()
            .push(("revoke".into(), source.inbox.clone()));
        self.operation_error.map_or(Ok(()), Err)
    }
}
fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("pure fixture must complete immediately"),
    }
}

#[test]
fn invalid_name_precedes_url_or_storage_and_trimmed_name_is_the_only_registration_authority() {
    let store = Store {
        operation_error: Some(ProducerIdentityError::InvalidBaseUrl),
        ..Store::default()
    };
    for name in ["", " \t\n", "bad\0name"] {
        assert!(matches!(
            ready(register_producer(&store, name, "invalid")),
            Err(ProducerIdentityError::InvalidName)
        ));
    }
    assert!(store.calls.lock().unwrap().is_empty());
    assert!(matches!(
        ready(register_producer(
            &store,
            "\n Agent 😀 \t",
            " raw technical reference "
        )),
        Err(ProducerIdentityError::InvalidBaseUrl)
    ));
    assert_eq!(
        *store.calls.lock().unwrap(),
        [("Agent 😀".into(), " raw technical reference ".into())]
    );
    let store = Store::default();
    let registered = ready(register_producer(&store, "Agent", "raw")).unwrap();
    assert_eq!((registered.id, registered.token), (8, token()));
}

#[test]
fn invalid_keys_never_authenticate_and_exact_upper_mixed_case_bytes_are_preserved() {
    let store = Store::default();
    for token in ["", "ainbox_short", " Bearer invalid"] {
        assert_eq!(
            ready(current_producer(&store, token)),
            Err(ProducerIdentityError::Unauthorized)
        );
        assert_eq!(
            ready(revoke_current_producer(&store, token)),
            Err(ProducerIdentityError::Unauthorized)
        );
    }
    assert!(store.calls.lock().unwrap().is_empty());
    for token in [token(), format!("ainbox_{}", "F".repeat(64))] {
        let profile = ready(current_producer(&store, &token)).unwrap();
        assert_eq!(profile.id, 8);
        assert!(!profile.include_child_sessions);
        assert_eq!(profile.enabled_since_millis, None);
        ready(revoke_current_producer(&store, &token)).unwrap();
        let calls = store.calls.lock().unwrap();
        assert_eq!(
            calls[calls.len() - 4],
            ("authenticate".into(), token.clone())
        );
        assert_eq!(calls[calls.len() - 2], ("authenticate".into(), token));
    }
}

#[test]
fn legacy_nonregistered_source_rights_precede_not_found_and_flags_are_not_unified() {
    for (read, publish) in [(false, false), (true, false), (false, true), (true, true)] {
        let store = Store {
            read,
            publish,
            operation_error: Some(ProducerIdentityError::NotFound),
            ..Store::default()
        };
        assert_eq!(
            ready(current_producer(&store, &token())),
            Err(if read {
                ProducerIdentityError::NotFound
            } else {
                ProducerIdentityError::Forbidden
            })
        );
        assert_eq!(
            ready(revoke_current_producer(&store, &token())),
            Err(if publish {
                ProducerIdentityError::NotFound
            } else {
                ProducerIdentityError::Forbidden
            })
        );
        assert_eq!(
            store.calls.lock().unwrap().len(),
            2 + usize::from(read) + usize::from(publish)
        );
    }
}

#[test]
fn authentication_errors_precede_rights_and_store_query_errors_are_not_reclassified() {
    for error in [
        ProducerIdentityError::Unauthorized,
        ProducerIdentityError::Unavailable,
    ] {
        let store = Store {
            read: false,
            publish: false,
            auth_error: Some(error),
            ..Store::default()
        };
        assert_eq!(ready(current_producer(&store, &token())), Err(error));
        assert_eq!(ready(revoke_current_producer(&store, &token())), Err(error));
        assert_eq!(store.calls.lock().unwrap().len(), 2);
    }
    for error in [
        ProducerIdentityError::Forbidden,
        ProducerIdentityError::NotFound,
        ProducerIdentityError::Unavailable,
    ] {
        let store = Store {
            operation_error: Some(error),
            ..Store::default()
        };
        assert_eq!(ready(current_producer(&store, &token())), Err(error));
        assert_eq!(ready(revoke_current_producer(&store, &token())), Err(error));
        assert_eq!(store.calls.lock().unwrap().len(), 4);
    }
}
