//! Technical callback operations and explicit delegation to the existing SQL boundary.
use std::{fmt::Write, sync::Arc};

use ainbox_application::{
    producer_actions::{ActionConnection, CallbackCredentials, ConnectionError, ConnectionStore},
    producers::SourcePrincipal,
};
use ainbox_domain::producers::ProducerCredential;

use crate::{
    inbox::Consumer,
    integrations::actions::ProducerActionConnection,
    service::{ServiceError, integrations::IntegrationRepository, token_hash},
};

pub(crate) mod callback;

pub struct LegacyConnectionStore<R>(pub Arc<R>);

impl<R: IntegrationRepository> ConnectionStore for LegacyConnectionStore<R> {
    async fn authenticate(
        &self,
        credential: ProducerCredential<'_>,
    ) -> Result<SourcePrincipal, ConnectionError> {
        let source = self
            .0
            .consumer(&token_hash(credential.as_str()))
            .await
            .map_err(connection_error)?
            .ok_or(ConnectionError::Unauthorized)?;
        Ok(SourcePrincipal {
            id: source.id,
            inbox: source.inbox,
            can_read: source.can_read,
            can_publish: source.can_publish,
        })
    }

    async fn registered_callback(
        &self,
        source: &SourcePrincipal,
    ) -> Result<String, ConnectionError> {
        self.0
            .integration(&legacy_source(source))
            .await
            .map(|info| info.api_base_url)
            .map_err(connection_error)
    }

    async fn binding(
        &self,
        source: &SourcePrincipal,
    ) -> Result<Option<ActionConnection>, ConnectionError> {
        self.0
            .producer_action_connection(&legacy_source(source))
            .await
            .map(|binding| {
                binding.map(|saved| ActionConnection {
                    route_key: saved.route_key,
                    credential_ref: saved.credential_ref,
                    key_hash: saved.key_hash,
                    disabled: saved.disabled,
                })
            })
            .map_err(connection_error)
    }

    async fn activate(
        &self,
        source: &SourcePrincipal,
        binding: ActionConnection,
    ) -> Result<(), ConnectionError> {
        self.0
            .enroll_producer_action_connection(
                &legacy_source(source),
                ProducerActionConnection {
                    route_key: binding.route_key,
                    credential_ref: binding.credential_ref,
                    key_hash: binding.key_hash,
                    disabled: binding.disabled,
                },
            )
            .await
            .map_err(connection_error)
    }

    async fn disable(&self, source: &SourcePrincipal) -> Result<(), ConnectionError> {
        self.0
            .disable_producer_action_connection(&legacy_source(source))
            .await
            .map_err(connection_error)
    }
}

fn legacy_source(source: &SourcePrincipal) -> Consumer {
    Consumer {
        id: source.id,
        inbox: source.inbox.clone(),
        name: String::new(),
        can_read: source.can_read,
        can_publish: source.can_publish,
    }
}

fn connection_error(error: ServiceError) -> ConnectionError {
    match error {
        ServiceError::Unauthorized => ConnectionError::Unauthorized,
        ServiceError::Forbidden => ConnectionError::Forbidden,
        ServiceError::NotFound => ConnectionError::NotFound,
        ServiceError::Conflict => ConnectionError::Conflict,
        _ => ConnectionError::Unavailable,
    }
}

pub struct CallbackEnvironment {
    core_scope: String,
}

impl CallbackEnvironment {
    pub fn new(core_origin: &str) -> Result<Self, ServiceError> {
        crate::service::admin::validate_origin(core_origin)?;
        Ok(Self {
            core_scope: hex(&token_hash(core_origin)),
        })
    }
}

impl CallbackCredentials for CallbackEnvironment {
    fn validate_callback(&self, registered_url: &str) -> Result<(), ConnectionError> {
        callback::callback_base(registered_url).map_err(|_| ConnectionError::InvalidCallback)
    }
    fn hash(&self, value: &str) -> Vec<u8> {
        token_hash(value)
    }
    fn reference(&self, source_id: i64, route: &str, hash: &[u8]) -> String {
        format!(
            "producer-callback/{}/{}/{}/{}",
            self.core_scope,
            source_id,
            route,
            hex(hash)
        )
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut result, "{byte:02x}").expect("formatting into a String cannot fail");
    }
    result
}
