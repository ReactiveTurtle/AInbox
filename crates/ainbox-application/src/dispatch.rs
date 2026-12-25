//! Durable producer dispatch orchestration. No transport, credential I/O or runtime.
use ainbox_domain::{
    consumers::actions::{ActionState, ConsumerActionDraft},
    source::SourceReference,
};
use std::future::Future;

mod coordinator;
pub use coordinator::DispatchCoordinator;

/// Internal delivery projection: configured binding and credential reference, never a secret.
pub struct DispatchJob {
    pub ordinal: i64,
    pub dispatch_id: String,
    pub base_url: String,
    pub route_key: String,
    pub credential_ref: String,
    pub key_hash: Vec<u8>,
    pub external_id: String,
    pub source_ref: SourceReference,
    pub action: ConsumerActionDraft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchUnavailable;

pub trait ActionDispatchRepository: Send + Sync {
    fn recover_action_dispatch(
        &self,
    ) -> impl Future<Output = Result<(), DispatchUnavailable>> + Send;
    fn pending_action_job(
        &self,
    ) -> impl Future<Output = Result<Option<DispatchJob>, DispatchUnavailable>> + Send;
    fn started_action_job(
        &self,
        after: i64,
    ) -> impl Future<Output = Result<Option<DispatchJob>, DispatchUnavailable>> + Send;
    fn begin_action_dispatch(
        &self,
        job: &DispatchJob,
    ) -> impl Future<Output = Result<bool, DispatchUnavailable>> + Send;
    fn reject_pending_action(
        &self,
        dispatch_id: &str,
    ) -> impl Future<Output = Result<(), DispatchUnavailable>> + Send;
    fn finish_action_dispatch(
        &self,
        dispatch_id: &str,
        state: ActionState,
    ) -> impl Future<Output = Result<(), DispatchUnavailable>> + Send;
}

/// Resolves an ephemeral verified credential, only after transport binding validation.
pub trait DispatchCredentials: Send + Sync {
    fn resolve(&self, job: &DispatchJob) -> Result<String, DispatchUnavailable>;
}

pub trait ProducerActionTransport: Send + Sync {
    fn validate_binding(&self, job: &DispatchJob) -> Result<(), DispatchUnavailable>;
    fn submit(
        &self,
        job: &DispatchJob,
        key: &str,
    ) -> impl Future<Output = Option<ActionState>> + Send;
    fn reconcile(
        &self,
        job: &DispatchJob,
        key: &str,
    ) -> impl Future<Output = Option<ActionState>> + Send;
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct DispatchReport {
    pub posted: usize,
    pub reconciled: usize,
    pub unknown: usize,
    pub rejected_before_send: usize,
}

#[cfg(test)]
mod tests;
