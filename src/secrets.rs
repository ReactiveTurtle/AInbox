//! OS credential adapter. No plaintext fallback, including on unsupported platforms.
use crate::service::ServiceError;

pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, ServiceError>;
    fn set(&self, name: &str, value: &str) -> Result<(), ServiceError>;
    fn delete(&self, name: &str) -> Result<(), ServiceError>;
}

#[derive(Clone, Copy)]
pub struct WindowsSecrets;

#[cfg(windows)]
impl SecretStore for WindowsSecrets {
    fn get(&self, name: &str) -> Result<Option<String>, ServiceError> {
        match keyring::Entry::new("AInbox", name)
            .map_err(|_| ServiceError::Unavailable)?
            .get_password()
        {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(ServiceError::Unavailable),
        }
    }
    fn set(&self, name: &str, value: &str) -> Result<(), ServiceError> {
        keyring::Entry::new("AInbox", name)
            .map_err(|_| ServiceError::Unavailable)?
            .set_password(value)
            .map_err(|_| ServiceError::Unavailable)
    }
    fn delete(&self, name: &str) -> Result<(), ServiceError> {
        match keyring::Entry::new("AInbox", name)
            .map_err(|_| ServiceError::Unavailable)?
            .delete_credential()
        {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(ServiceError::Unavailable),
        }
    }
}

#[cfg(not(windows))]
impl SecretStore for WindowsSecrets {
    fn get(&self, _: &str) -> Result<Option<String>, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), ServiceError> {
        Err(ServiceError::Unavailable)
    }
    fn delete(&self, _: &str) -> Result<(), ServiceError> {
        Err(ServiceError::Unavailable)
    }
}
