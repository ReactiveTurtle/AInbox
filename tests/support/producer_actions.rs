//! Narrow in-memory scenario ports; no Inbox/Integration repositories or OS secrets.
use ainbox_application::{
    producer_actions::{
        ActionConnection, CallbackCredentials, ConnectionError as Error, ConnectionStore,
    },
    producers::SourcePrincipal,
    secrets::{SecretStore, SecretStoreError},
};
use ainbox_domain::producers::ProducerCredential;
use std::sync::{Arc, Mutex};

pub const PATH: &str = "/v1/producers/current/action-connection";
pub fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}
pub fn body() -> serde_json::Value {
    serde_json::json!({"routeKey":"a".repeat(64),"token":"b".repeat(64)})
}

pub struct State {
    pub calls: Vec<&'static str>,
    pub rights: (bool, bool),
    pub auth_error: Option<Error>,
    pub profile_error: Option<Error>,
    pub callback_error: bool,
    pub saved: Option<ActionConnection>,
    pub secret: Option<String>,
    pub writes: usize,
    pub hold_binding: bool,
    pub hold_activation: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            calls: vec![],
            rights: (true, true),
            auth_error: None,
            profile_error: None,
            callback_error: false,
            saved: None,
            secret: None,
            writes: 0,
            hold_binding: false,
            hold_activation: false,
        }
    }
}
#[derive(Clone, Default)]
pub struct Fixture {
    pub state: Arc<Mutex<State>>,
    pub release: Arc<tokio::sync::Notify>,
}
impl Fixture {
    pub fn calls(&self) -> Vec<&'static str> {
        self.state.lock().unwrap().calls.clone()
    }
    fn call(&self, name: &'static str) {
        self.state.lock().unwrap().calls.push(name);
    }
}
impl ConnectionStore for Fixture {
    async fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> Result<SourcePrincipal, Error> {
        assert_eq!(credential.as_str(), token());
        self.call("auth");
        let s = self.state.lock().unwrap();
        if let Some(error) = s.auth_error {
            return Err(error);
        }
        Ok(SourcePrincipal {
            id: 8,
            inbox: "own".into(),
            can_read: s.rights.0,
            can_publish: s.rights.1,
        })
    }
    async fn registered_callback(&self, source: &SourcePrincipal) -> Result<String, Error> {
        assert_eq!((source.id, source.inbox.as_str()), (8, "own"));
        self.call("profile");
        self.state
            .lock()
            .unwrap()
            .profile_error
            .map_or(Ok("registered".into()), Err)
    }
    async fn binding(&self, _: &SourcePrincipal) -> Result<Option<ActionConnection>, Error> {
        self.call("binding");
        let hold = self.state.lock().unwrap().hold_binding;
        if hold {
            self.release.notified().await;
        }
        let s = self.state.lock().unwrap();
        Ok(s.saved.as_ref().map(|b| ActionConnection {
            route_key: b.route_key.clone(),
            credential_ref: b.credential_ref.clone(),
            key_hash: b.key_hash.clone(),
            disabled: b.disabled,
        }))
    }
    async fn activate(&self, _: &SourcePrincipal, binding: ActionConnection) -> Result<(), Error> {
        self.call("activate");
        let hold = self.state.lock().unwrap().hold_activation;
        if hold {
            self.release.notified().await;
        }
        self.state.lock().unwrap().saved = Some(binding);
        Ok(())
    }
    async fn disable(&self, _: &SourcePrincipal) -> Result<(), Error> {
        self.call("disable");
        if let Some(b) = &mut self.state.lock().unwrap().saved {
            b.disabled = true;
        }
        Ok(())
    }
}
impl CallbackCredentials for Fixture {
    fn validate_callback(&self, url: &str) -> Result<(), Error> {
        assert_eq!(url, "registered");
        self.call("callback");
        if self.state.lock().unwrap().callback_error {
            Err(Error::InvalidCallback)
        } else {
            Ok(())
        }
    }
    fn hash(&self, value: &str) -> Vec<u8> {
        self.call("hash");
        value.as_bytes().to_vec()
    }
    fn reference(&self, id: i64, route: &str, _: &[u8]) -> String {
        assert_eq!(id, 8);
        self.call("reference");
        format!("fake/{id}/{route}")
    }
}
impl SecretStore for Fixture {
    fn get(&self, _: &str) -> Result<Option<String>, SecretStoreError> {
        self.call("get");
        Ok(self.state.lock().unwrap().secret.clone())
    }
    fn set(&self, _: &str, value: &str) -> Result<(), SecretStoreError> {
        self.call("set");
        let mut s = self.state.lock().unwrap();
        s.secret = Some(value.into());
        s.writes += 1;
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        panic!("enrollment/disable never deletes")
    }
}
