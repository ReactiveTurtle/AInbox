use super::*;
use crate::secrets::SecretStoreError;
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Default)]
struct Memory(Mutex<BTreeMap<String, String>>);
impl SecretStore for Memory {
    fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[tokio::test]
async fn local_binding_is_create_only_with_os_secret_and_invalid_channel_does_not_stop_core() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/telegram-control-link-tests")
        .join(crate::service::generate_token().unwrap());
    std::fs::create_dir_all(&directory).unwrap();
    let executable = directory.join("ainbox.exe");
    let core = "http://127.0.0.1:5220";
    let control = "http://127.0.0.1:5223";
    let key = format!("ainbox_control_{}", "a".repeat(64));
    let store = Memory::default();
    assert_eq!(
        load(&executable, core.into(), &store)
            .unwrap()
            .status()
            .await
            .connection,
        "notConfigured"
    );
    let binding = provision(
        &executable,
        control.into(),
        "b".repeat(64),
        key.clone(),
        &store,
    )
    .unwrap();
    let bytes = std::fs::read(directory.join(FILE)).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(&key));
    assert!(!String::from_utf8_lossy(&bytes).contains("telegram-control:v1:"));
    assert_eq!(store.0.lock().unwrap().len(), 1);
    provision(
        &executable,
        control.into(),
        "b".repeat(64),
        key.clone(),
        &store,
    )
    .unwrap();
    assert_eq!(std::fs::read(directory.join(FILE)).unwrap(), bytes);
    assert!(matches!(
        provision(
            &executable,
            control.into(),
            "b".repeat(64),
            format!("ainbox_control_{}", "c".repeat(64)),
            &store
        ),
        Err(ServiceError::Conflict)
    ));
    assert!(matches!(
        provision(
            &executable,
            "http://127.0.0.1:5224".into(),
            "b".repeat(64),
            key,
            &store
        ),
        Err(ServiceError::Conflict)
    ));
    assert_eq!(std::fs::read(directory.join(FILE)).unwrap(), bytes);
    assert_eq!(
        load(&executable, core.into(), &Memory::default())
            .unwrap()
            .status()
            .await
            .connection,
        "unavailable"
    );
    assert_eq!(store.get(&reference(&binding)).unwrap().unwrap().len(), 79);
    std::fs::write(directory.join(FILE), b"{invalid").unwrap();
    assert_eq!(
        load(&executable, core.into(), &store)
            .unwrap()
            .status()
            .await
            .connection,
        "unavailable"
    );
    assert!(
        provision(
            &executable,
            control.into(),
            "b".repeat(64),
            format!("ainbox_control_{}", "a".repeat(64)),
            &store
        )
        .is_err()
    );
    assert_eq!(std::fs::read(directory.join(FILE)).unwrap(), b"{invalid");
}
