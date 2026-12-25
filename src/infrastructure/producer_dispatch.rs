//! Registered producer HTTP transport and compatibility construction.
use crate::{
    infrastructure::producer_actions::callback::callback_base,
    secrets::SecretStore,
    service::{
        ServiceError,
        action_dispatch::{ActionDispatchRepository, DispatchCoordinator},
    },
};
use ainbox_application::dispatch::{DispatchJob, DispatchUnavailable, ProducerActionTransport};
use ainbox_domain::consumers::actions::ActionState;
use serde::Deserialize;
use std::time::Duration;

mod credentials;
mod payload;
#[cfg(test)]
mod tests;
pub use credentials::VerifiedDispatchCredentials;

pub type ActionDispatcher<R, S> = DispatchCoordinator<R, S, HttpProducerActionTransport>;
impl<R: ActionDispatchRepository, S: SecretStore> ActionDispatcher<R, S> {
    pub fn new(repository: R, secrets: S) -> Result<Self, ServiceError> {
        Ok(Self::with_transport(
            repository,
            secrets,
            HttpProducerActionTransport::new()?,
        ))
    }
}

pub struct HttpProducerActionTransport {
    client: reqwest::Client,
}
impl HttpProducerActionTransport {
    pub fn new() -> Result<Self, ServiceError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(Self { client })
    }
    fn prefix(job: &DispatchJob) -> String {
        format!(
            "{}ainbox/v1/connections/{}/actions",
            job.base_url, job.route_key
        )
    }
    async fn receipt(
        &self,
        request: reqwest::RequestBuilder,
        job: &DispatchJob,
        key: &str,
    ) -> Option<ActionState> {
        let mut response = request.bearer_auth(key).send().await.ok()?;
        if !matches!(response.status().as_u16(), 200 | 202)
            || response
                .content_length()
                .is_some_and(|size| size > 64 * 1024)
        {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > 64 * 1024 {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        let result: DispatchReceipt = serde_json::from_slice(&bytes).ok()?;
        if result.dispatch_id != job.dispatch_id {
            return None;
        }
        Some(result.state.into())
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DispatchReceipt {
    dispatch_id: String,
    state: crate::consumers::actions::ActionState,
}

impl ProducerActionTransport for HttpProducerActionTransport {
    fn validate_binding(&self, job: &DispatchJob) -> Result<(), DispatchUnavailable> {
        callback_base(&job.base_url).map_err(|_| DispatchUnavailable)?;
        if job.route_key.len() != 64
            || !job
                .route_key
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(DispatchUnavailable);
        }
        Ok(())
    }
    async fn submit(&self, job: &DispatchJob, key: &str) -> Option<ActionState> {
        let body = payload::body(job).ok()?;
        let request = self.client.post(Self::prefix(job)).json(&body);
        self.receipt(request, job, key).await
    }
    async fn reconcile(&self, job: &DispatchJob, key: &str) -> Option<ActionState> {
        // Generated AInbox identity, never an arbitrary source-provided path.
        if !job.dispatch_id.starts_with("dispatch_")
            || job.dispatch_id.len() != 73
            || !job.dispatch_id[9..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let request = self
            .client
            .get(format!("{}/{}", Self::prefix(job), job.dispatch_id));
        self.receipt(request, job, key).await
    }
}
