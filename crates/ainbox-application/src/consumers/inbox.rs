//! Consumer list and explicit shared-read use cases. GET never acknowledges anything.
use std::future::Future;

use ainbox_domain::consumers::{
    credential::ConsumerCredential,
    inbox::{InboxEntryId, InboxWindow},
};

pub mod projection;
use projection::{ConsumerInboxEntry, ConsumerInboxPage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthenticatedConsumer {
    pub id: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumerInboxError {
    Unauthorized,
    Forbidden,
    NotFound,
    Unavailable,
    InvalidPagination,
}

pub trait ConsumerInboxStore: Send + Sync {
    /// Lookup an active Consumer using this exact credential, without normalization.
    fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> impl Future<Output = Result<AuthenticatedConsumer, ConsumerInboxError>> + Send;

    /// Recheck active identity and current read grants in the operation's transaction.
    /// The authenticated identity is NOT a cached authorization capability.
    /// Do not change read state, deliveries, source actions or cursors.
    fn list(
        &self,
        consumer: AuthenticatedConsumer,
        window: InboxWindow,
        include_inactive: bool,
    ) -> impl Future<Output = Result<ConsumerInboxPage, ConsumerInboxError>> + Send;

    /// Transactionally recheck active identity, inbox read AND canMarkRead grants.
    /// Preserve the first shared read time, history and atomic delivery cleanup;
    /// never resolve/answer/close a source interaction or advance a cursor.
    fn mark_read(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
    ) -> impl Future<Output = Result<ConsumerInboxEntry, ConsumerInboxError>> + Send;
}

pub async fn list(
    store: &impl ConsumerInboxStore,
    token: &str,
    after: i64,
    limit: i64,
    include_inactive: bool,
) -> Result<ConsumerInboxPage, ConsumerInboxError> {
    let credential =
        ConsumerCredential::parse(token).map_err(|_| ConsumerInboxError::Unauthorized)?;
    let consumer = store.authenticate(credential).await?;
    let window =
        InboxWindow::parse(after, limit).map_err(|_| ConsumerInboxError::InvalidPagination)?;
    store.list(consumer, window, include_inactive).await
}

pub async fn mark_read(
    store: &impl ConsumerInboxStore,
    token: &str,
    id: i64,
) -> Result<ConsumerInboxEntry, ConsumerInboxError> {
    let credential =
        ConsumerCredential::parse(token).map_err(|_| ConsumerInboxError::Unauthorized)?;
    let consumer = store.authenticate(credential).await?;
    let id = InboxEntryId::parse(id).map_err(|_| ConsumerInboxError::NotFound)?;
    store.mark_read(consumer, id).await
}

#[cfg(test)]
mod tests;
