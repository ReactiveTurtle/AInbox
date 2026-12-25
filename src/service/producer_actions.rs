//! Compatibility factory. The sole enrollment algorithm lives in Application.
use super::{InboxService, ServiceError, integrations::IntegrationRepository};
use crate::{
    infrastructure::producer_actions::{CallbackEnvironment, LegacyConnectionStore},
    secrets::SecretStore,
};

pub use crate::api::producer_actions::ActionConnectionDraft;
pub(super) use crate::api::producer_actions::ProducerActionApiDoc;

pub fn routes<R: IntegrationRepository + 'static, S: SecretStore + 'static>(
    service: InboxService<R>,
    secrets: S,
    core_origin: String,
) -> Result<axum::Router, ServiceError> {
    let credentials = CallbackEnvironment::new(&core_origin)?;
    Ok(crate::api::producer_actions::routes(
        LegacyConnectionStore(service.repository),
        credentials,
        secrets,
    ))
}
