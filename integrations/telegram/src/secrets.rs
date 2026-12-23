//! Own OS-store namespace. No fallback to a config file or environment variables.
use crate::Error;

pub trait SecretStore: Send + Sync {
    fn get(&self, reference: &str) -> Result<Option<String>, Error>;
    fn set(&self, reference: &str, value: &str) -> Result<(), Error>;
}

pub struct WindowsSecrets;
#[cfg(windows)]
impl SecretStore for WindowsSecrets {
    fn get(&self, reference: &str) -> Result<Option<String>, Error> {
        match keyring::Entry::new("AInbox Telegram Consumer", reference)
            .map_err(|_| Error::Unavailable)?
            .get_password()
        {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(Error::Unavailable),
        }
    }
    fn set(&self, reference: &str, value: &str) -> Result<(), Error> {
        keyring::Entry::new("AInbox Telegram Consumer", reference)
            .map_err(|_| Error::Unavailable)?
            .set_password(value)
            .map_err(|_| Error::Unavailable)
    }
}
#[cfg(not(windows))]
impl SecretStore for WindowsSecrets {
    fn get(&self, _: &str) -> Result<Option<String>, Error> {
        Err(Error::Unavailable)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), Error> {
        Err(Error::Unavailable)
    }
}
