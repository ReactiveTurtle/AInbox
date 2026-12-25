//! Producer reverse-API enrollment. Callers serialize continuations externally;
//! no runtime lock, URL parser, hash implementation or persistence lives here.
use crate::{producers::SourcePrincipal, secrets::SecretStore};
use ainbox_domain::{producer_actions::hex_key, producers::ProducerCredential};
use std::future::Future;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionError {
    Unauthorized,
    Forbidden,
    NotFound,
    InvalidKey,
    InvalidCallback,
    Conflict,
    Unavailable,
}

/// Internal binding metadata, never the protected reverse secret.
pub struct ActionConnection {
    pub route_key: String,
    pub credential_ref: String,
    pub key_hash: Vec<u8>,
    pub disabled: bool,
}

/// Only the capabilities this scenario needs; no registration/revocation or inbox API.
pub trait ConnectionStore: Send + Sync {
    fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> impl Future<Output = Result<SourcePrincipal, ConnectionError>> + Send;
    fn registered_callback(
        &self,
        source: &SourcePrincipal,
    ) -> impl Future<Output = Result<String, ConnectionError>> + Send;
    fn binding(
        &self,
        source: &SourcePrincipal,
    ) -> impl Future<Output = Result<Option<ActionConnection>, ConnectionError>> + Send;
    fn activate(
        &self,
        source: &SourcePrincipal,
        binding: ActionConnection,
    ) -> impl Future<Output = Result<(), ConnectionError>> + Send;
    fn disable(
        &self,
        source: &SourcePrincipal,
    ) -> impl Future<Output = Result<(), ConnectionError>> + Send;
}

/// Technical operations over exact bytes, not a second enrollment algorithm.
pub trait CallbackCredentials: Send + Sync {
    fn validate_callback(&self, registered_url: &str) -> Result<(), ConnectionError>;
    fn hash(&self, value: &str) -> Vec<u8>;
    fn reference(&self, source_id: i64, route: &str, hash: &[u8]) -> String;
}

pub struct AuthorizedSource(SourcePrincipal);

/// Run before examining a transport body rejection. Both flags are required here,
/// unlike the separate Producer self-management read/revoke policies.
pub async fn authorize(
    store: &impl ConnectionStore,
    token: &str,
) -> Result<AuthorizedSource, ConnectionError> {
    let credential = ProducerCredential::parse(token).map_err(|_| ConnectionError::Unauthorized)?;
    let source = store.authenticate(credential).await?;
    if !source.can_read || !source.can_publish {
        return Err(ConnectionError::Forbidden);
    }
    store.registered_callback(&source).await?;
    Ok(AuthorizedSource(source))
}

// Request secrets deliberately have no Debug/Serialize, including prevalidated commands.
pub struct Enrollment {
    source: AuthorizedSource,
    route_key: String,
    token: String,
}

impl Enrollment {
    /// Validate both fields before waiting for the external shared write gate.
    pub fn prepare(
        source: AuthorizedSource,
        route_key: String,
        token: String,
    ) -> Result<Self, ConnectionError> {
        if !hex_key(&route_key) || !hex_key(&token) {
            return Err(ConnectionError::InvalidKey);
        }
        Ok(Self {
            source,
            route_key,
            token,
        })
    }

    /// Caller holds the same gate as disable for this entire continuation.
    pub async fn enroll(
        self,
        store: &impl ConnectionStore,
        credentials: &impl CallbackCredentials,
        secrets: &impl SecretStore,
    ) -> Result<(), ConnectionError> {
        let source = &self.source.0;
        let callback = store.registered_callback(source).await?;
        credentials.validate_callback(&callback)?;
        let key_hash = credentials.hash(&self.token);
        let credential_ref = if let Some(saved) = store.binding(source).await? {
            if saved.disabled || saved.route_key != self.route_key || saved.key_hash != key_hash {
                return Err(ConnectionError::Conflict);
            }
            saved.credential_ref
        } else {
            credentials.reference(source.id, &self.route_key, &key_hash)
        };
        match secrets
            .get(&credential_ref)
            .map_err(|_| ConnectionError::Unavailable)?
        {
            Some(stored) if credentials.hash(&stored) != key_hash => {
                return Err(ConnectionError::Unavailable);
            }
            Some(_) => {}
            None => secrets
                .set(&credential_ref, &self.token)
                .map_err(|_| ConnectionError::Unavailable)?,
        }
        // A protected write may commit then fail; no activation in that case.
        // SQL failure leaves only an orphan: an exact retry reconciles the same reference.
        store
            .activate(
                source,
                ActionConnection {
                    route_key: self.route_key,
                    credential_ref,
                    key_hash,
                    disabled: false,
                },
            )
            .await
    }
}

/// No callback/key/secret operations: existing transaction owns cancellation details.
/// Caller holds the enrollment gate, after the initial authorization above.
pub async fn disable(
    store: &impl ConnectionStore,
    source: AuthorizedSource,
) -> Result<(), ConnectionError> {
    store.disable(&source.0).await
}

#[cfg(test)]
mod tests;
