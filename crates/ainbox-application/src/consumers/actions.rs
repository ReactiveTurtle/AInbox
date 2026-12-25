//! Auth-first addressed action admission and own receipt reconciliation.
use std::future::Future;

use ainbox_domain::consumers::{
    actions::{ActionState, ConsumerActionDraft},
    credential::ConsumerCredential,
    inbox::InboxEntryId,
    owner::CreationId,
};

use super::inbox::AuthenticatedConsumer;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionReceipt {
    pub operation_id: String,
    pub state: ActionState,
    pub reason: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PublishedAction {
    pub created: bool,
    pub receipt: ActionReceipt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumerActionError {
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    Unavailable,
    Invalid(&'static str),
}

pub trait ConsumerActionStore: Send + Sync {
    /// Resolve this exact credential to an active Consumer. Never normalize it.
    fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> impl Future<Output = Result<AuthenticatedConsumer, ConsumerActionError>> + Send;

    /// Atomically recheck active identity, readable entry and action grant BEFORE
    /// returning even an admitted repeat. Identity is not an authorization capability.
    /// Compare exact own operation/entry/payload; new admission validates the stored
    /// Question and commits action plus outbox together, without external execution.
    fn admit(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        draft: ConsumerActionDraft,
    ) -> impl Future<Output = Result<PublishedAction, ConsumerActionError>> + Send;

    /// Recheck active identity/read grants and return only its own entry receipt.
    /// Reconciliation needs no action grant and changes no state or delivery.
    fn receipt(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
        operation_id: CreationId<'_>,
    ) -> impl Future<Output = Result<ActionReceipt, ConsumerActionError>> + Send;
}

pub async fn admit(
    store: &impl ConsumerActionStore,
    token: &str,
    id: i64,
    draft: ConsumerActionDraft,
) -> Result<PublishedAction, ConsumerActionError> {
    let credential =
        ConsumerCredential::parse(token).map_err(|_| ConsumerActionError::Unauthorized)?;
    let consumer = store.authenticate(credential).await?;
    let id = InboxEntryId::parse(id).map_err(|_| ConsumerActionError::NotFound)?;
    draft.validate().map_err(ConsumerActionError::Invalid)?;
    store.admit(consumer, id, draft).await
}

pub async fn receipt(
    store: &impl ConsumerActionStore,
    token: &str,
    id: i64,
    operation_id: &str,
) -> Result<ActionReceipt, ConsumerActionError> {
    let credential =
        ConsumerCredential::parse(token).map_err(|_| ConsumerActionError::Unauthorized)?;
    let consumer = store.authenticate(credential).await?;
    let id = InboxEntryId::parse(id).map_err(|_| ConsumerActionError::NotFound)?;
    let operation_id =
        CreationId::parse(operation_id).map_err(|_| ConsumerActionError::NotFound)?;
    store.receipt(consumer, id, operation_id).await
}

#[cfg(test)]
mod tests;
