//! OS credential adapter. No plaintext fallback, including on unsupported platforms.
use ainbox_application::secrets::{SecretStore, SecretStoreError};

#[derive(Clone, Copy)]
pub struct WindowsSecrets;

#[cfg(windows)]
impl SecretStore for WindowsSecrets {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        match keyring::Entry::new("AInbox", name)
            .map_err(|_| SecretStoreError::Unavailable)?
            .get_password()
        {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(SecretStoreError::Unavailable),
        }
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError> {
        keyring::Entry::new("AInbox", name)
            .map_err(|_| SecretStoreError::Unavailable)?
            .set_password(value)
            .map_err(|_| SecretStoreError::Unavailable)
    }
    fn delete(&self, name: &str) -> Result<(), SecretStoreError> {
        match keyring::Entry::new("AInbox", name)
            .map_err(|_| SecretStoreError::Unavailable)?
            .delete_credential()
        {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(SecretStoreError::Unavailable),
        }
    }
}

#[cfg(not(windows))]
impl SecretStore for WindowsSecrets {
    fn get(&self, _: &str) -> Result<Option<String>, SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
}
