use std::future::Future;

use crate::infrastructure::producer_identity::base_url::normalize_base_url;

use super::{InboxRepository, InboxService, ServiceError};
use crate::{
    inbox::Consumer,
    integrations::actions::ProducerActionConnection,
    integrations::events::{IntegrationEvent, PublishedIntegrationEvent},
    integrations::{IntegrationDraft, IntegrationInfo, RegisteredIntegration},
};

/// A separate persistence capability; legacy/memory Inbox adapters need not expose registration.
pub trait IntegrationRepository: InboxRepository {
    fn producer_action_connection(
        &self,
        consumer: &Consumer,
    ) -> impl Future<Output = Result<Option<ProducerActionConnection>, ServiceError>> + Send;
    fn enroll_producer_action_connection(
        &self,
        consumer: &Consumer,
        connection: ProducerActionConnection,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
    fn disable_producer_action_connection(
        &self,
        consumer: &Consumer,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
    fn apply_integration_event(
        &self,
        consumer: &Consumer,
        event: IntegrationEvent,
    ) -> impl Future<Output = Result<PublishedIntegrationEvent, ServiceError>> + Send;
    fn register_integration(
        &self,
        draft: IntegrationDraft,
    ) -> impl Future<Output = Result<RegisteredIntegration, ServiceError>> + Send;
    fn integration(
        &self,
        consumer: &Consumer,
    ) -> impl Future<Output = Result<IntegrationInfo, ServiceError>> + Send;
    fn revoke_integration(
        &self,
        consumer: &Consumer,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

impl<R: IntegrationRepository> InboxService<R> {
    pub async fn apply_integration_event(
        &self,
        consumer: &Consumer,
        event: IntegrationEvent,
    ) -> Result<PublishedIntegrationEvent, ServiceError> {
        if !consumer.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository
            .apply_integration_event(consumer, event.validate().map_err(ServiceError::Invalid)?)
            .await
    }
    pub async fn register_integration(
        &self,
        mut draft: IntegrationDraft,
    ) -> Result<RegisteredIntegration, ServiceError> {
        draft.name = ainbox_domain::producers::ProducerName::parse(&draft.name)
            .map_err(|_| {
                ServiceError::Invalid("name must contain 1-120 characters without controls")
            })?
            .as_str()
            .to_owned();
        draft.api_base_url = normalize_base_url(&draft.api_base_url)?;
        self.repository.register_integration(draft).await
    }

    pub async fn integration(&self, consumer: &Consumer) -> Result<IntegrationInfo, ServiceError> {
        if !consumer.can_read {
            return Err(ServiceError::Forbidden);
        }
        self.repository.integration(consumer).await
    }

    pub async fn revoke_integration(&self, consumer: &Consumer) -> Result<(), ServiceError> {
        if !consumer.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository.revoke_integration(consumer).await
    }
}
