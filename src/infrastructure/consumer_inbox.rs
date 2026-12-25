use ainbox_application::consumers::inbox::{
    AuthenticatedConsumer, ConsumerInboxError, ConsumerInboxStore, projection,
};
use ainbox_domain::consumers::{
    credential::ConsumerCredential,
    inbox::{InboxEntryId, InboxWindow},
};

use crate::{
    consumers::InboxClient,
    service::{ServiceError, consumers::ConsumerRepository, token_hash},
    sqlite::SqliteInbox,
};

mod projection_map;
pub(crate) use projection_map::entry;

impl ConsumerInboxStore for SqliteInbox {
    async fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<AuthenticatedConsumer, ConsumerInboxError> {
        self.inbox_client(&token_hash(credential.as_str()))
            .await
            .map_err(store_error)?
            .map(|client| AuthenticatedConsumer { id: client.id })
            .ok_or(ConsumerInboxError::Unauthorized)
    }

    async fn list(
        &self,
        consumer: AuthenticatedConsumer,
        window: InboxWindow,
        include_inactive: bool,
    ) -> Result<projection::ConsumerInboxPage, ConsumerInboxError> {
        // Existing read transaction rechecks active_client and current grants.
        let page = self
            .consumer_inbox(
                &InboxClient { id: consumer.id },
                window.after(),
                window.limit(),
                include_inactive,
            )
            .await
            .map_err(store_error)?;
        Ok(projection::ConsumerInboxPage {
            items: page.items.into_iter().map(entry).collect(),
            next_after: page.next_after,
        })
    }

    async fn mark_read(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
    ) -> Result<projection::ConsumerInboxEntry, ConsumerInboxError> {
        // Keep the unchanged IMMEDIATE transaction, grant rechecks and atomic cleanup.
        self.consumer_mark_read(&InboxClient { id: consumer.id }, id.get())
            .await
            .map(entry)
            .map_err(store_error)
    }
}

fn store_error(error: ServiceError) -> ConsumerInboxError {
    match error {
        ServiceError::Unauthorized => ConsumerInboxError::Unauthorized,
        ServiceError::Forbidden => ConsumerInboxError::Forbidden,
        ServiceError::NotFound => ConsumerInboxError::NotFound,
        ServiceError::Unavailable => ConsumerInboxError::Unavailable,
        // These unchanged SQL operations never validate drafts or admit actions.
        ServiceError::Invalid(_) | ServiceError::Conflict | ServiceError::ChoiceConflict => {
            ConsumerInboxError::Unavailable
        }
    }
}
