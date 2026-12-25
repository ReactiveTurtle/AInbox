use ainbox_application::consumers::{
    RegisteredConsumer,
    owner_access::{ConsumerOwnerError, ConsumerOwnerStore, GrantableInbox, InboxSource},
    self_access::{ConsumerGrant, ConsumerProfile},
};
use ainbox_domain::consumers::owner::CreationId;

use crate::{
    consumers::InboxGrant,
    service::{ServiceError, consumer_admin::ConsumerAdminRepository},
    sqlite::SqliteInbox,
};

impl ConsumerOwnerStore for SqliteInbox {
    async fn profiles(&self) -> Result<Vec<ConsumerProfile>, ConsumerOwnerError> {
        self.list_inbox_clients()
            .await
            .map(|profiles| {
                profiles
                    .into_iter()
                    .map(|p| ConsumerProfile {
                        id: p.id,
                        name: p.name,
                        created_at_millis: p.created_at_millis,
                        revoked_at_millis: p.revoked_at_millis,
                        grants: p
                            .grants
                            .into_iter()
                            .map(|g| ConsumerGrant {
                                inbox: g.inbox,
                                can_mark_read: g.can_mark_read,
                                can_create_task: g.can_create_task,
                                can_answer_questions: g.can_answer_questions,
                            })
                            .collect(),
                    })
                    .collect()
            })
            .map_err(owner_error)
    }

    async fn grantable_inboxes(&self) -> Result<Vec<GrantableInbox>, ConsumerOwnerError> {
        ConsumerAdminRepository::grantable_inboxes(self)
            .await
            .map(|inboxes| {
                inboxes
                    .into_iter()
                    .map(|i| GrantableInbox {
                        inbox: i.inbox,
                        sources: i
                            .sources
                            .into_iter()
                            .map(|s| InboxSource {
                                id: s.id,
                                name: s.name,
                            })
                            .collect(),
                    })
                    .collect()
            })
            .map_err(owner_error)
    }

    async fn create(
        &self,
        id: CreationId<'_>,
        name: &str,
        grants: &[ConsumerGrant],
    ) -> Result<RegisteredConsumer, ConsumerOwnerError> {
        // Keep admission-before-draft-validation inside the existing IMMEDIATE transaction.
        self.create_inbox_client(id.as_str(), name, &legacy_grants(grants))
            .await
            .map(|c| RegisteredConsumer {
                id: c.id,
                token: c.token,
            })
            .map_err(owner_error)
    }

    async fn replace_grants(
        &self,
        id: i64,
        grants: &[ConsumerGrant],
    ) -> Result<(), ConsumerOwnerError> {
        self.replace_inbox_grants(id, &legacy_grants(grants))
            .await
            .map_err(owner_error)
    }

    async fn revoke(&self, id: i64) -> Result<(), ConsumerOwnerError> {
        self.revoke_inbox_client(id).await.map_err(owner_error)
    }
}

fn legacy_grants(grants: &[ConsumerGrant]) -> Vec<InboxGrant> {
    grants
        .iter()
        .map(|g| InboxGrant {
            inbox: g.inbox.clone(),
            can_mark_read: g.can_mark_read,
            can_create_task: g.can_create_task,
            can_answer_questions: g.can_answer_questions,
        })
        .collect()
}

fn owner_error(error: ServiceError) -> ConsumerOwnerError {
    match error {
        ServiceError::Invalid(message) => ConsumerOwnerError::Invalid(message),
        ServiceError::NotFound => ConsumerOwnerError::NotFound,
        ServiceError::Conflict => ConsumerOwnerError::Conflict,
        // SQL/worker/key generation/commit failures; revoked replacement is already
        // mapped to Conflict by the legacy atomic helper, never owner Unauthorized.
        _ => ConsumerOwnerError::Unavailable,
    }
}
