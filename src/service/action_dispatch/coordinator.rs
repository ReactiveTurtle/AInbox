//! Compatibility facade only; orchestration is owned by pure Application.
use super::{ActionDispatchRepository, DispatchReport, ProducerActionTransport};
use crate::{
    infrastructure::producer_dispatch::VerifiedDispatchCredentials, secrets::SecretStore,
    service::ServiceError,
};
use ainbox_application::dispatch as application;

pub struct DispatchCoordinator<
    R: ActionDispatchRepository,
    S: SecretStore,
    T: ProducerActionTransport,
> {
    inner: application::DispatchCoordinator<R, VerifiedDispatchCredentials<S>, T>,
}

impl<R: ActionDispatchRepository, S: SecretStore, T: ProducerActionTransport>
    DispatchCoordinator<R, S, T>
{
    pub fn with_transport(repository: R, secrets: S, transport: T) -> Self {
        Self {
            inner: application::DispatchCoordinator::new(
                repository,
                VerifiedDispatchCredentials(secrets),
                transport,
            ),
        }
    }
    pub async fn recover(&self) -> Result<(), ServiceError> {
        self.inner
            .recover()
            .await
            .map_err(|_| ServiceError::Unavailable)
    }
    pub async fn tick(&mut self) -> Result<DispatchReport, ServiceError> {
        self.inner
            .tick()
            .await
            .map(Into::into)
            .map_err(|_| ServiceError::Unavailable)
    }
    pub async fn run(self, stop: tokio::sync::watch::Receiver<bool>) -> Result<(), ServiceError> {
        crate::bootstrap::dispatch::run(self.inner, stop)
            .await
            .map_err(|_| ServiceError::Unavailable)
    }
}
