use super::*;
use crate::secrets::SecretStoreError;
use std::{
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct State {
    calls: Vec<&'static str>,
    saved: Option<ActionConnection>,
    protected: Option<String>,
    writes: usize,
    commit_then_fail: bool,
    set_fail: bool,
    get_fail: bool,
    sql_fail: bool,
    callback_fail: bool,
    recheck_fail: bool,
    auth_error: Option<ConnectionError>,
    profile_error: Option<ConnectionError>,
    rights: Option<(bool, bool)>,
    references: Vec<String>,
}
#[derive(Default)]
struct Fixture(Mutex<State>);
impl Fixture {
    fn call(&self, name: &'static str) {
        self.0.lock().unwrap().calls.push(name);
    }
    fn calls(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().calls.clone()
    }
    fn command(&self) -> Enrollment {
        Enrollment::prepare(ready(authorize(self, &token())).unwrap(), route(), key()).unwrap()
    }
    fn enroll(&self) -> Result<(), ConnectionError> {
        ready(self.command().enroll(self, self, self))
    }
}
impl ConnectionStore for Fixture {
    async fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> Result<SourcePrincipal, ConnectionError> {
        assert_eq!(credential.as_str(), token());
        self.call("auth");
        let state = self.0.lock().unwrap();
        if let Some(error) = state.auth_error {
            return Err(error);
        }
        let (can_read, can_publish) = state.rights.unwrap_or((true, true));
        Ok(SourcePrincipal {
            id: 8,
            inbox: "own".into(),
            can_read,
            can_publish,
        })
    }
    async fn registered_callback(
        &self,
        source: &SourcePrincipal,
    ) -> Result<String, ConnectionError> {
        assert_eq!((source.id, source.inbox.as_str()), (8, "own"));
        self.call("profile");
        let state = self.0.lock().unwrap();
        if let Some(error) = state.profile_error {
            return Err(error);
        }
        if state.recheck_fail && state.calls.iter().filter(|&&c| c == "profile").count() > 1 {
            return Err(ConnectionError::NotFound);
        }
        Ok("registered only".into())
    }
    async fn binding(
        &self,
        _: &SourcePrincipal,
    ) -> Result<Option<ActionConnection>, ConnectionError> {
        self.call("binding");
        Ok(self
            .0
            .lock()
            .unwrap()
            .saved
            .as_ref()
            .map(|b| ActionConnection {
                route_key: b.route_key.clone(),
                credential_ref: b.credential_ref.clone(),
                key_hash: b.key_hash.clone(),
                disabled: b.disabled,
            }))
    }
    async fn activate(
        &self,
        _: &SourcePrincipal,
        binding: ActionConnection,
    ) -> Result<(), ConnectionError> {
        self.call("activate");
        let mut state = self.0.lock().unwrap();
        assert!(!binding.disabled);
        assert_eq!(state.protected.as_deref(), Some(key().as_str()));
        state.references.push(binding.credential_ref.clone());
        if state.sql_fail {
            return Err(ConnectionError::Unavailable);
        }
        state.saved = Some(binding);
        Ok(())
    }
    async fn disable(&self, _: &SourcePrincipal) -> Result<(), ConnectionError> {
        self.call("disable");
        let mut state = self.0.lock().unwrap();
        if let Some(saved) = &mut state.saved {
            saved.disabled = true;
        }
        Ok(())
    }
}
impl CallbackCredentials for Fixture {
    fn validate_callback(&self, registered_url: &str) -> Result<(), ConnectionError> {
        assert_eq!(registered_url, "registered only");
        self.call("validate-url");
        if self.0.lock().unwrap().callback_fail {
            Err(ConnectionError::InvalidCallback)
        } else {
            Ok(())
        }
    }
    fn hash(&self, value: &str) -> Vec<u8> {
        self.call("hash");
        // Deliberately non-cryptographic fake; the production adapter owns SHA256.
        value.as_bytes().to_vec()
    }
    fn reference(&self, source_id: i64, scope: &str, _: &[u8]) -> String {
        assert_eq!(source_id, 8);
        assert_eq!(scope, route());
        self.call("reference");
        "stable-new-reference".into()
    }
}
impl SecretStore for Fixture {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        self.call("get");
        let mut state = self.0.lock().unwrap();
        state.references.push(name.into());
        if state.get_fail {
            return Err(SecretStoreError::Unavailable);
        }
        Ok(state.protected.clone())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError> {
        self.call("set");
        let mut state = self.0.lock().unwrap();
        state.references.push(name.into());
        if state.set_fail {
            return Err(SecretStoreError::Unavailable);
        }
        state.protected = Some(value.into());
        state.writes += 1;
        if state.commit_then_fail {
            state.commit_then_fail = false;
            return Err(SecretStoreError::Unavailable);
        }
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        panic!("never delete protected secret")
    }
}
fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}
fn route() -> String {
    "a".repeat(64)
}
fn key() -> String {
    "b".repeat(64)
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("pure fixture cannot wait"),
    }
}
fn saved() -> ActionConnection {
    ActionConnection {
        route_key: route(),
        key_hash: key().into_bytes(),
        credential_ref: "opaque prior origin/ref".into(),
        disabled: false,
    }
}

#[test]
fn authorization_grammar_rights_and_registration_precede_body() {
    let f = Fixture::default();
    assert!(matches!(
        ready(authorize(&f, "wrong")),
        Err(ConnectionError::Unauthorized)
    ));
    assert!(f.calls().is_empty());
    for (read, publish) in [(false, false), (false, true), (true, false)] {
        let f = Fixture::default();
        f.0.lock().unwrap().rights = Some((read, publish));
        assert!(matches!(
            ready(authorize(&f, &token())),
            Err(ConnectionError::Forbidden)
        ));
        assert_eq!(f.calls(), ["auth"]);
    }
    for error in [ConnectionError::Unauthorized, ConnectionError::Unavailable] {
        let f = Fixture::default();
        f.0.lock().unwrap().auth_error = Some(error);
        assert!(matches!(ready(authorize(&f,&token())),Err(e) if e==error));
        assert_eq!(f.calls(), ["auth"]);
    }
    for error in [ConnectionError::NotFound, ConnectionError::Unavailable] {
        let f = Fixture::default();
        f.0.lock().unwrap().profile_error = Some(error);
        assert!(matches!(ready(authorize(&f,&token())),Err(e) if e==error));
        assert_eq!(f.calls(), ["auth", "profile"]);
    }
}

#[test]
fn invalid_either_key_has_no_locked_operations() {
    for (route, key) in [("A".repeat(64), key()), (route(), "B".repeat(64))] {
        let f = Fixture::default();
        let source = ready(authorize(&f, &token())).unwrap();
        assert!(matches!(
            Enrollment::prepare(source, route, key),
            Err(ConnectionError::InvalidKey)
        ));
        assert_eq!(f.calls(), ["auth", "profile"]);
    }
}

#[test]
fn registration_is_rechecked_and_callback_validated_before_binding() {
    let f = Fixture::default();
    let command = f.command();
    f.0.lock().unwrap().recheck_fail = true;
    assert_eq!(
        ready(command.enroll(&f, &f, &f)),
        Err(ConnectionError::NotFound)
    );
    assert_eq!(f.calls(), ["auth", "profile", "profile"]);
    let f = Fixture::default();
    f.0.lock().unwrap().callback_fail = true;
    assert_eq!(f.enroll(), Err(ConnectionError::InvalidCallback));
    assert_eq!(f.calls(), ["auth", "profile", "profile", "validate-url"]);
}

#[test]
fn conflict_is_before_any_secret_access_or_reference_derivation() {
    for variant in 0..3 {
        let f = Fixture::default();
        let mut b = saved();
        match variant {
            0 => b.disabled = true,
            1 => b.route_key = "c".repeat(64),
            _ => b.key_hash = vec![0],
        }
        f.0.lock().unwrap().saved = Some(b);
        assert_eq!(f.enroll(), Err(ConnectionError::Conflict));
        assert_eq!(
            f.calls(),
            [
                "auth",
                "profile",
                "profile",
                "validate-url",
                "hash",
                "binding"
            ]
        );
    }
}

#[test]
fn new_binding_orders_protected_write_before_activation_and_retry_never_sets() {
    let f = Fixture::default();
    assert_eq!(f.enroll(), Ok(()));
    assert_eq!(
        f.calls(),
        [
            "auth",
            "profile",
            "profile",
            "validate-url",
            "hash",
            "binding",
            "reference",
            "get",
            "set",
            "activate"
        ]
    );
    f.0.lock().unwrap().calls.clear();
    assert_eq!(f.enroll(), Ok(()));
    assert_eq!(
        f.calls(),
        [
            "auth",
            "profile",
            "profile",
            "validate-url",
            "hash",
            "binding",
            "get",
            "hash",
            "activate"
        ]
    );
    assert_eq!(f.0.lock().unwrap().writes, 1);
}

#[test]
fn existing_reference_is_reused_byte_for_byte_even_if_secret_missing() {
    let f = Fixture::default();
    f.0.lock().unwrap().saved = Some(saved());
    assert_eq!(f.enroll(), Ok(()));
    let state = f.0.lock().unwrap();
    assert_eq!(state.references, vec!["opaque prior origin/ref"; 3]);
    assert!(!state.calls.contains(&"reference"));
}

#[test]
fn unavailable_or_mismatched_secret_never_overwrites_or_activates() {
    for mode in 0..3 {
        let f = Fixture::default();
        {
            let mut s = f.0.lock().unwrap();
            match mode {
                0 => s.get_fail = true,
                1 => s.set_fail = true,
                _ => s.protected = Some("other".into()),
            }
        }
        assert_eq!(f.enroll(), Err(ConnectionError::Unavailable));
        let s = f.0.lock().unwrap();
        assert_eq!(s.writes, 0);
        assert!(!s.calls.contains(&"activate"));
        if mode == 2 {
            assert_eq!(s.protected.as_deref(), Some("other"));
            assert!(!s.calls.contains(&"set"));
        }
    }
}

#[test]
fn commit_then_failure_and_sql_orphan_reconcile_without_second_write() {
    for sql_failure in [false, true] {
        let f = Fixture::default();
        {
            let mut s = f.0.lock().unwrap();
            s.sql_fail = sql_failure;
            s.commit_then_fail = !sql_failure;
        }
        assert_eq!(f.enroll(), Err(ConnectionError::Unavailable));
        {
            let mut s = f.0.lock().unwrap();
            assert!(s.saved.is_none());
            assert_eq!(s.writes, 1);
            assert_eq!(s.calls.contains(&"activate"), sql_failure);
            s.sql_fail = false;
            s.calls.clear();
        }
        assert_eq!(f.enroll(), Ok(()));
        let s = f.0.lock().unwrap();
        assert_eq!(s.writes, 1);
        assert!(!s.calls.contains(&"set"));
        assert!(s.references.iter().all(|r| r == "stable-new-reference"));
    }
}

#[test]
fn disable_needs_only_initial_authorization_and_existing_transaction() {
    for existing in [false, true] {
        let f = Fixture::default();
        if existing {
            f.0.lock().unwrap().saved = Some(saved());
        }
        for _ in 0..2 {
            let source = ready(authorize(&f, &token())).unwrap();
            assert_eq!(ready(disable(&f, source)), Ok(()));
        }
        assert_eq!(
            f.calls(),
            ["auth", "profile", "disable", "auth", "profile", "disable"]
        );
        assert_eq!(f.0.lock().unwrap().writes, 0);
    }
}
