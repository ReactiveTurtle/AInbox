use ainbox_application::consumers::self_access::{
    ConsumerGrant, ConsumerProfile, ConsumerSelfError, ConsumerSelfStore,
};
use ainbox_domain::consumers::credential::ConsumerCredential;

use crate::{
    service::{ServiceError, consumers::ConsumerRepository, token_hash},
    sqlite::SqliteInbox,
};

impl ConsumerSelfStore for SqliteInbox {
    async fn current(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<ConsumerProfile, ConsumerSelfError> {
        let client = self
            .inbox_client(&token_hash(credential.as_str()))
            .await
            .map_err(self_error)?
            .ok_or(ConsumerSelfError::Unauthorized)?;
        // Existing read transaction rechecks active_client and orders grants by inbox.
        let info = self.inbox_client_info(&client).await.map_err(self_error)?;
        Ok(ConsumerProfile {
            id: info.id,
            name: info.name,
            created_at_millis: info.created_at_millis,
            revoked_at_millis: info.revoked_at_millis,
            grants: info
                .grants
                .into_iter()
                .map(|grant| ConsumerGrant {
                    inbox: grant.inbox,
                    can_mark_read: grant.can_mark_read,
                    can_create_task: grant.can_create_task,
                    can_answer_questions: grant.can_answer_questions,
                })
                .collect(),
        })
    }

    async fn revoke(&self, credential: ConsumerCredential<'_>) -> Result<(), ConsumerSelfError> {
        let client = self
            .inbox_client(&token_hash(credential.as_str()))
            .await
            .map_err(self_error)?
            .ok_or(ConsumerSelfError::Unauthorized)?;
        // Retain the IMMEDIATE transaction, active-client recheck, cancellation and commit.
        self.revoke_own_inbox_client(&client)
            .await
            .map_err(self_error)
    }
}

fn self_error(error: ServiceError) -> ConsumerSelfError {
    // These SQLite operations return only Unauthorized (active recheck) or Unavailable
    // (SQL/worker/commit failure), including cancel_ungranted's storage operations.
    match error {
        ServiceError::Unauthorized => ConsumerSelfError::Unauthorized,
        _ => ConsumerSelfError::Unavailable,
    }
}
