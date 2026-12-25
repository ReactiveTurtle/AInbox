use ainbox_application::producers::{
    ProducerIdentityError, ProducerIdentityStore, ProducerProfile, RegisteredProducer,
    SourcePrincipal,
};
use ainbox_domain::producers::{ProducerCredential, ProducerName};

use crate::{
    inbox::Consumer,
    integrations::IntegrationDraft,
    service::{InboxRepository, ServiceError, integrations::IntegrationRepository, token_hash},
    sqlite::SqliteInbox,
};

pub(crate) mod base_url;

impl ProducerIdentityStore for SqliteInbox {
    async fn register(
        &self,
        name: ProducerName<'_>,
        raw_base_url: &str,
    ) -> Result<RegisteredProducer, ProducerIdentityError> {
        let api_base_url = base_url::normalize_base_url(raw_base_url)
            .map_err(|_| ProducerIdentityError::InvalidBaseUrl)?;
        let registered = self
            .register_integration(IntegrationDraft {
                name: name.as_str().to_owned(),
                api_base_url,
            })
            .await
            .map_err(identity_error)?;
        Ok(RegisteredProducer {
            id: registered.id,
            token: registered.token,
        })
    }

    async fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> Result<SourcePrincipal, ProducerIdentityError> {
        let source = self
            .consumer(&token_hash(credential.as_str()))
            .await
            .map_err(identity_error)?
            .ok_or(ProducerIdentityError::Unauthorized)?;
        Ok(SourcePrincipal {
            id: source.id,
            inbox: source.inbox,
            can_read: source.can_read,
            can_publish: source.can_publish,
        })
    }

    async fn current(
        &self,
        source: &SourcePrincipal,
    ) -> Result<ProducerProfile, ProducerIdentityError> {
        let info = self
            .integration(&legacy_source(source))
            .await
            .map_err(identity_error)?;
        Ok(ProducerProfile {
            id: info.id,
            name: info.name,
            api_base_url: info.api_base_url,
            created_at_millis: info.created_at_millis,
            include_child_sessions: info.include_child_sessions,
            enabled_since_millis: info.enabled_since_millis,
        })
    }

    async fn revoke(&self, source: &SourcePrincipal) -> Result<(), ProducerIdentityError> {
        self.revoke_integration(&legacy_source(source))
            .await
            .map_err(identity_error)
    }
}

fn legacy_source(source: &SourcePrincipal) -> Consumer {
    Consumer {
        id: source.id,
        inbox: source.inbox.clone(),
        // Existing integration/revoke SQL uses only id + inbox; names are read from storage.
        name: String::new(),
        can_read: source.can_read,
        can_publish: source.can_publish,
    }
}

fn identity_error(error: ServiceError) -> ProducerIdentityError {
    match error {
        ServiceError::Unauthorized => ProducerIdentityError::Unauthorized,
        ServiceError::Forbidden => ProducerIdentityError::Forbidden,
        ServiceError::NotFound => ProducerIdentityError::NotFound,
        // Existing SQL/hash/key generation/commit paths otherwise return Unavailable.
        _ => ProducerIdentityError::Unavailable,
    }
}
