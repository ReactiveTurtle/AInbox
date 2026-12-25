//! Producer registration and self-management, independent of HTTP, URL parsers and SQL.
use ainbox_domain::producers::{ProducerCredential, ProducerName};
use std::future::Future;

pub struct RegisteredProducer {
    pub id: i64,
    pub token: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProducerProfile {
    pub id: i64,
    pub name: String,
    pub api_base_url: String,
    pub created_at_millis: i64,
    pub include_child_sessions: bool,
    pub enabled_since_millis: Option<i64>,
}

/// Authenticated legacy source, not necessarily a registered Producer. Rights precede
/// the registered-profile lookup; a Consumer-role key never resolves through this port.
pub struct SourcePrincipal {
    pub id: i64,
    pub inbox: String,
    pub can_read: bool,
    pub can_publish: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProducerIdentityError {
    InvalidName,
    InvalidBaseUrl,
    Unauthorized,
    Forbidden,
    NotFound,
    Unavailable,
}

pub trait ProducerIdentityStore: Send + Sync {
    /// Validate/normalize the reference URL before key generation or storage. Create
    /// a fresh source and registration atomically; return the new secret only once.
    fn register(
        &self,
        name: ProducerName<'_>,
        raw_base_url: &str,
    ) -> impl Future<Output = Result<RegisteredProducer, ProducerIdentityError>> + Send;

    /// Exact key bytes identify any active legacy source, without a registered-role prefilter.
    fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> impl Future<Output = Result<SourcePrincipal, ProducerIdentityError>> + Send;

    /// Recheck id + inbox + active source + registration in storage, not just cached flags.
    fn current(
        &self,
        source: &SourcePrincipal,
    ) -> impl Future<Output = Result<ProducerProfile, ProducerIdentityError>> + Send;

    /// Recheck id + inbox + registration in the existing revocation/cancellation transaction.
    /// Cached-source retries preserve the first revocation time; HTTP reauth rejects revoked keys.
    fn revoke(
        &self,
        source: &SourcePrincipal,
    ) -> impl Future<Output = Result<(), ProducerIdentityError>> + Send;
}

pub async fn register_producer(
    store: &impl ProducerIdentityStore,
    name: &str,
    raw_base_url: &str,
) -> Result<RegisteredProducer, ProducerIdentityError> {
    let name = ProducerName::parse(name).map_err(|_| ProducerIdentityError::InvalidName)?;
    store.register(name, raw_base_url).await
}

async fn authenticate(
    store: &impl ProducerIdentityStore,
    token: &str,
) -> Result<SourcePrincipal, ProducerIdentityError> {
    let credential =
        ProducerCredential::parse(token).map_err(|_| ProducerIdentityError::Unauthorized)?;
    store.authenticate(credential).await
}

pub async fn current_producer(
    store: &impl ProducerIdentityStore,
    token: &str,
) -> Result<ProducerProfile, ProducerIdentityError> {
    let source = authenticate(store, token).await?;
    if !source.can_read {
        return Err(ProducerIdentityError::Forbidden);
    }
    store.current(&source).await
}

pub async fn revoke_current_producer(
    store: &impl ProducerIdentityStore,
    token: &str,
) -> Result<(), ProducerIdentityError> {
    let source = authenticate(store, token).await?;
    if !source.can_publish {
        return Err(ProducerIdentityError::Forbidden);
    }
    store.revoke(&source).await
}

#[cfg(test)]
mod tests;
