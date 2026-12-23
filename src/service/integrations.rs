use std::future::Future;

use super::{InboxRepository, InboxService, ServiceError};
use crate::{
    inbox::Consumer,
    integrations::actions::ProducerActionConnection,
    integrations::events::{IntegrationEvent, PublishedIntegrationEvent},
    integrations::{IntegrationDraft, IntegrationInfo, RegisteredIntegration},
};

/// A separate persistence capability; legacy/memory Inbox adapters need not expose registration.
pub trait IntegrationRepository: InboxRepository {
    fn completion_policy(
        &self,
        consumer: &Consumer,
    ) -> impl Future<Output = Result<crate::integrations::CompletionPolicy, ServiceError>> + Send;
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
    pub async fn completion_policy(
        &self,
        consumer: &Consumer,
    ) -> Result<crate::integrations::CompletionPolicy, ServiceError> {
        if !consumer.can_read {
            return Err(ServiceError::Forbidden);
        }
        self.repository.completion_policy(consumer).await
    }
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
        draft.name = draft.name.trim().to_owned();
        if !crate::inbox::single_line(&draft.name, 120) {
            return Err(ServiceError::Invalid(
                "name must contain 1-120 characters without controls",
            ));
        }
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

fn normalize_base_url(value: &str) -> Result<String, ServiceError> {
    const INVALID: ServiceError = ServiceError::Invalid(
        "apiBaseUrl must be an absolute HTTPS or loopback HTTP URL without credentials, query or fragment",
    );
    if value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(INVALID);
    }
    let mut url = reqwest::Url::parse(value).map_err(|_| INVALID)?;
    let loopback = url.host_str().is_some_and(|host| {
        let address = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        host.eq_ignore_ascii_case("localhost")
            || address
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if url.host().is_none()
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(INVALID);
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_base_is_a_reference_not_an_unrestricted_callback_or_secret_container() {
        assert_eq!(
            normalize_base_url("https://example.test/api").unwrap(),
            "https://example.test/api/"
        );
        for value in [
            "http://127.0.0.1:123/api",
            "http://[::1]:123/",
            "http://localhost:123/",
        ] {
            assert!(normalize_base_url(value).is_ok());
        }
        for value in [
            "file:///C:/data",
            "/relative",
            "http://example.test/",
            "https://user:secret@example.test/",
            "https://example.test/?token=secret",
            "https://example.test/#secret",
            "https://example.test/\n",
        ] {
            assert!(normalize_base_url(value).is_err());
        }
    }
}
