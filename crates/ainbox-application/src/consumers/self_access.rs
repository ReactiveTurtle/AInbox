use ainbox_domain::consumers::credential::ConsumerCredential;
use std::future::Future;

pub struct ConsumerProfile {
    pub id: i64,
    pub name: String,
    pub created_at_millis: i64,
    pub revoked_at_millis: Option<i64>,
    pub grants: Vec<ConsumerGrant>,
}

pub struct ConsumerGrant {
    pub inbox: String,
    pub can_mark_read: bool,
    pub can_create_task: bool,
    pub can_answer_questions: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumerSelfError {
    Unauthorized,
    Unavailable,
}

/// Resolve only the key's own identity, then recheck it in the operation's transaction.
/// No caller-supplied target ID, registration authority or inbox repository is required.
pub trait ConsumerSelfStore: Send + Sync {
    fn current(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> impl Future<Output = Result<ConsumerProfile, ConsumerSelfError>> + Send;

    /// Return success only after revocation and cancellation have committed.
    fn revoke(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> impl Future<Output = Result<(), ConsumerSelfError>> + Send;
}

pub async fn current_consumer(
    store: &impl ConsumerSelfStore,
    token: &str,
) -> Result<ConsumerProfile, ConsumerSelfError> {
    let credential =
        ConsumerCredential::parse(token).map_err(|_| ConsumerSelfError::Unauthorized)?;
    store.current(credential).await
}

pub async fn revoke_current_consumer(
    store: &impl ConsumerSelfStore,
    token: &str,
) -> Result<(), ConsumerSelfError> {
    let credential =
        ConsumerCredential::parse(token).map_err(|_| ConsumerSelfError::Unauthorized)?;
    store.revoke(credential).await
}

#[cfg(test)]
mod tests;
