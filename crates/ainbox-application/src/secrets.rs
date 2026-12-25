//! Credential storage port. Platform failures expose no credential or backend details.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretStoreError {
    Unavailable,
}

pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError>;
    fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError>;
    fn delete(&self, name: &str) -> Result<(), SecretStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Unavailable;
    impl SecretStore for Unavailable {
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

    #[test]
    fn port_is_object_safe_send_sync_and_usable_without_root_or_io() {
        let store: &(dyn SecretStore + Send + Sync) = &Unavailable;
        assert_eq!(store.get("fixture"), Err(SecretStoreError::Unavailable));
        assert_eq!(
            store.set("fixture", "value"),
            Err(SecretStoreError::Unavailable)
        );
        assert_eq!(store.delete("fixture"), Err(SecretStoreError::Unavailable));
    }
}
