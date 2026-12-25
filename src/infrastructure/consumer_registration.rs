use ainbox_application::consumers::{
    ConsumerRegistrationStore, RegisteredConsumer, RegistrationUnavailable,
};
use ainbox_domain::consumers::ConsumerName;

use crate::sqlite::SqliteInbox;

impl ConsumerRegistrationStore for SqliteInbox {
    async fn create_consumer(
        &self,
        name: ConsumerName<'_>,
    ) -> Result<RegisteredConsumer, RegistrationUnavailable> {
        // Keep validation, key generation/hash and empty grants in the existing atomic admission.
        let created = self
            .create_inbox_client_admission(None, name.as_str(), &[])
            .await
            .map_err(|_| RegistrationUnavailable)?;
        Ok(RegisteredConsumer {
            id: created.id,
            token: created.token,
        })
    }
}
