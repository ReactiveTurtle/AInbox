use std::future::Future;

use ainbox_domain::consumers::owner::CreationId;

use super::{
    RegisteredConsumer,
    self_access::{ConsumerGrant, ConsumerProfile},
};

pub struct InboxSource {
    pub id: i64,
    pub name: String,
}

pub struct GrantableInbox {
    pub inbox: String,
    pub sources: Vec<InboxSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumerOwnerError {
    Invalid(&'static str),
    NotFound,
    Conflict,
    Unavailable,
}

/// Owner authority is provided by the protected caller, not by Consumer credentials.
pub trait ConsumerOwnerStore: Send + Sync {
    fn profiles(
        &self,
    ) -> impl Future<Output = Result<Vec<ConsumerProfile>, ConsumerOwnerError>> + Send;
    fn grantable_inboxes(
        &self,
    ) -> impl Future<Output = Result<Vec<GrantableInbox>, ConsumerOwnerError>> + Send;

    /// Atomically check admission FIRST, then Domain ConsumerName/grant-name rules,
    /// inbox existence, key creation, grants and admission; return only after commit.
    /// An admitted retry conflicts even with an invalid new name/grants and NEVER
    /// generates or recovers another secret. Do not prevalidate the draft before admission.
    fn create(
        &self,
        id: CreationId<'_>,
        name: &str,
        grants: &[ConsumerGrant],
    ) -> impl Future<Output = Result<RegisteredConsumer, ConsumerOwnerError>> + Send;

    /// Validate Domain grant names before the transaction; inside it recheck active
    /// target and inboxes, replace grants and cancel only eligible jobs, then commit.
    fn replace_grants(
        &self,
        id: i64,
        grants: &[ConsumerGrant],
    ) -> impl Future<Output = Result<(), ConsumerOwnerError>> + Send;

    /// Idempotent targeted revoke, preserving its first timestamp and history.
    /// Success requires committed revocation and eligible job cancellation.
    fn revoke(&self, id: i64) -> impl Future<Output = Result<(), ConsumerOwnerError>> + Send;
}

pub async fn list_consumers(
    store: &impl ConsumerOwnerStore,
) -> Result<Vec<ConsumerProfile>, ConsumerOwnerError> {
    store.profiles().await
}

pub async fn grantable_inboxes(
    store: &impl ConsumerOwnerStore,
) -> Result<Vec<GrantableInbox>, ConsumerOwnerError> {
    store.grantable_inboxes().await
}

pub async fn create_consumer(
    store: &impl ConsumerOwnerStore,
    request_id: &str,
    name: &str,
    grants: &[ConsumerGrant],
) -> Result<RegisteredConsumer, ConsumerOwnerError> {
    let id = CreationId::parse(request_id).map_err(|_| {
        ConsumerOwnerError::Invalid("Idempotency-Key must be one canonical lowercase UUIDv4")
    })?;
    store.create(id, name, grants).await
}

pub async fn replace_grants(
    store: &impl ConsumerOwnerStore,
    id: i64,
    grants: &[ConsumerGrant],
) -> Result<(), ConsumerOwnerError> {
    store.replace_grants(id, grants).await
}

pub async fn revoke_consumer(
    store: &impl ConsumerOwnerStore,
    id: i64,
) -> Result<(), ConsumerOwnerError> {
    store.revoke(id).await
}

#[cfg(test)]
mod tests;
