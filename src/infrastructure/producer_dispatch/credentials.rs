//! Existing OS lookup and key binding policy at the infrastructure boundary.
use crate::{secrets::SecretStore, service::token_hash};
use ainbox_application::dispatch::{DispatchCredentials, DispatchJob, DispatchUnavailable};
use ainbox_domain::producer_actions::hex_key;

pub struct VerifiedDispatchCredentials<S: SecretStore>(pub S);

impl<S: SecretStore> DispatchCredentials for VerifiedDispatchCredentials<S> {
    fn resolve(&self, job: &DispatchJob) -> Result<String, DispatchUnavailable> {
        let key = self
            .0
            .get(&job.credential_ref)
            .map_err(|_| DispatchUnavailable)?
            .ok_or(DispatchUnavailable)?;
        if !hex_key(&key) || token_hash(&key) != job.key_hash {
            return Err(DispatchUnavailable);
        }
        Ok(key)
    }
}
