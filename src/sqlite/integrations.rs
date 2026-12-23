use super::{SqliteInbox, unavailable};
use crate::{
    inbox::Consumer,
    integrations::{IntegrationDraft, IntegrationInfo, RegisteredIntegration},
    service::{
        ServiceError, admin::now, generate_token, integrations::IntegrationRepository, token_hash,
    },
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl IntegrationRepository for SqliteInbox {
    async fn completion_policy(
        &self,
        consumer: &Consumer,
    ) -> Result<crate::integrations::CompletionPolicy, ServiceError> {
        // Same Producer identity validation as its existing current metadata surface.
        self.integration(consumer).await?;
        IntegrationAdminRepository::completion_policy(self).await
    }
    async fn producer_action_connection(
        &self,
        consumer: &Consumer,
    ) -> Result<Option<crate::integrations::actions::ProducerActionConnection>, ServiceError> {
        self.read_producer_action_connection(consumer).await
    }
    async fn enroll_producer_action_connection(
        &self,
        consumer: &Consumer,
        connection: crate::integrations::actions::ProducerActionConnection,
    ) -> Result<(), ServiceError> {
        self.save_producer_action_connection(consumer, connection)
            .await
    }
    async fn disable_producer_action_connection(
        &self,
        consumer: &Consumer,
    ) -> Result<(), ServiceError> {
        self.disable_action_connection(consumer).await
    }
    async fn apply_integration_event(
        &self,
        consumer: &Consumer,
        event: crate::integrations::events::IntegrationEvent,
    ) -> Result<crate::integrations::events::PublishedIntegrationEvent, ServiceError> {
        self.admit_integration_event(consumer, event).await
    }

    async fn register_integration(
        &self,
        draft: IntegrationDraft,
    ) -> Result<RegisteredIntegration, ServiceError> {
        let token = generate_token()?;
        // Independent random namespace, never an existing/shared configured publisher inbox.
        let inbox = format!("integration_{}", &generate_token()?[7..]);
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let id = tx.query_row("INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES(?1,?2,?3,1,1) RETURNING id", params![draft.name, inbox, token_hash(&token)], |row| row.get::<_, i64>(0)).map_err(unavailable)?;
            tx.execute("INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(?1,?2,?3)", params![id, draft.api_base_url, now()]).map_err(unavailable)?;
            tx.commit().map_err(unavailable)?;
            Ok(RegisteredIntegration { id, token })
        }).await
    }

    async fn integration(&self, consumer: &Consumer) -> Result<IntegrationInfo, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| connection.query_row("SELECT c.id,c.name,i.api_base_url,i.created_at_millis,i.child_sessions_enabled_since_millis FROM integrations i JOIN consumers c ON c.id=i.consumer_id WHERE c.id=?1 AND c.inbox=?2 AND c.revoked_at_millis IS NULL", params![consumer.id, consumer.inbox], |row| {
            let enabled_since_millis: Option<i64> = row.get("child_sessions_enabled_since_millis")?;
            Ok(IntegrationInfo { id: row.get("id")?, name: row.get("name")?, api_base_url: row.get("api_base_url")?, created_at_millis: row.get("created_at_millis")?, include_child_sessions: enabled_since_millis.is_some(), enabled_since_millis })
        }).optional().map_err(unavailable)?.ok_or(ServiceError::NotFound)).await
    }

    async fn revoke_integration(&self, consumer: &Consumer) -> Result<(), ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let changed = tx.execute("UPDATE consumers SET revoked_at_millis=COALESCE(revoked_at_millis,?3) WHERE id=?1 AND inbox=?2 AND EXISTS(SELECT 1 FROM integrations WHERE consumer_id=?1)", params![consumer.id, consumer.inbox, now()]).map_err(unavailable)?;
            if changed == 0 { return Err(ServiceError::NotFound); }
            super::actions::cancel_for_publisher(&tx, consumer.id)?;
            tx.commit().map_err(unavailable)
        }).await
    }
}

use crate::service::integration_admin::{
    IntegrationAdminRepository, IntegrationPolicy, MAX_SAFE_INTEGER, ProducerRegistration,
};

impl IntegrationAdminRepository for SqliteInbox {
    async fn completion_policy(
        &self,
    ) -> Result<crate::integrations::CompletionPolicy, ServiceError> {
        self.call(|db| {
            db.query_row(
                "SELECT enabled,revision,enabled_since_millis FROM completion_policy WHERE id=1",
                [],
                completion_policy_row,
            )
            .map_err(unavailable)
        })
        .await
    }
    async fn set_completion_policy(
        &self,
        enabled: bool,
        expected_revision: i64,
    ) -> Result<crate::integrations::CompletionPolicy, ServiceError> {
        if !(0..=MAX_SAFE_INTEGER).contains(&expected_revision) {
            return Err(ServiceError::Invalid(
                "Supply safe nonnegative expectedRevision",
            ));
        }
        self.call(move |db| {
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let mut policy=tx.query_row("SELECT enabled,revision,enabled_since_millis FROM completion_policy WHERE id=1",[],completion_policy_row).map_err(unavailable)?;
            if policy.revision != expected_revision { return Err(ServiceError::Conflict); }
            if policy.enabled != enabled {
                let revision=policy.revision.checked_add(1).filter(|value|*value<=MAX_SAFE_INTEGER).ok_or(ServiceError::Conflict)?;
                let cutoff=if enabled { let timestamp=now(); if !(1..=MAX_SAFE_INTEGER).contains(&timestamp) {return Err(ServiceError::Unavailable);} Some(timestamp) } else {None};
                tx.execute("UPDATE completion_policy SET enabled=?1,revision=?2,enabled_since_millis=?3 WHERE id=1",params![enabled,revision,cutoff]).map_err(unavailable)?;
                policy.enabled=enabled; policy.revision=revision; policy.enabled_since_millis=cutoff;
            }
            tx.commit().map_err(unavailable)?;
            Ok(policy)
        }).await
    }
    async fn list_producer_registrations(&self) -> Result<Vec<ProducerRegistration>, ServiceError> {
        self.call(|connection| {
            let mut statement = connection.prepare("SELECT c.id,c.name,i.created_at_millis,c.revoked_at_millis,c.can_read,c.can_publish FROM integrations i JOIN consumers c ON c.id=i.consumer_id ORDER BY c.id").map_err(unavailable)?;
            statement.query_map([], |row| Ok(ProducerRegistration {
                id: row.get("id")?, name: row.get("name")?,
                created_at_millis: row.get("created_at_millis")?,
                revoked_at_millis: row.get("revoked_at_millis")?,
                can_read_own: row.get("can_read")?, can_publish: row.get("can_publish")?,
            })).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)
        }).await
    }

    async fn revoke_producer_registration(&self, id: i64) -> Result<(), ServiceError> {
        self.call(move |connection| {
            // Only registered Producers; same numeric Consumer ID is a different identity.
            // Revocation and cancellation of unstarted source actions share one transaction.
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let changed = tx.execute("UPDATE consumers SET revoked_at_millis=COALESCE(revoked_at_millis,?2) WHERE id=?1 AND EXISTS(SELECT 1 FROM integrations WHERE consumer_id=?1)", params![id, now()]).map_err(unavailable)?;
            if changed == 0 { return Err(ServiceError::NotFound); }
            super::actions::cancel_for_publisher(&tx, id)?;
            tx.commit().map_err(unavailable)
        }).await
    }

    async fn list_integration_policies(&self) -> Result<Vec<IntegrationPolicy>, ServiceError> {
        self.call(|connection| {
            let mut statement = connection.prepare("SELECT c.id,c.name,i.child_sessions_enabled_since_millis,i.notification_policy_revision FROM integrations i JOIN consumers c ON c.id=i.consumer_id WHERE c.revoked_at_millis IS NULL ORDER BY c.id").map_err(unavailable)?;
            statement.query_map([], policy_row).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)
        }).await
    }

    async fn set_integration_policy(
        &self,
        id: i64,
        include_child_sessions: bool,
        expected_revision: i64,
    ) -> Result<IntegrationPolicy, ServiceError> {
        if id <= 0 || !(0..=MAX_SAFE_INTEGER).contains(&expected_revision) {
            return Err(ServiceError::Invalid(
                "Supply a positive integration id and safe nonnegative expectedRevision",
            ));
        }
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let mut policy = tx.query_row("SELECT c.id,c.name,i.child_sessions_enabled_since_millis,i.notification_policy_revision FROM integrations i JOIN consumers c ON c.id=i.consumer_id WHERE c.id=?1 AND c.revoked_at_millis IS NULL", [id], policy_row).optional().map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
            // Compare even on a no-op, under the same write transaction as the update.
            if policy.revision != expected_revision { return Err(ServiceError::Conflict); }
            if policy.include_child_sessions != include_child_sessions {
                let revision = policy.revision.checked_add(1).filter(|value| *value <= MAX_SAFE_INTEGER).ok_or(ServiceError::Conflict)?;
                let cutoff = if include_child_sessions {
                    let timestamp = now();
                    if !(1..=MAX_SAFE_INTEGER).contains(&timestamp) { return Err(ServiceError::Unavailable); }
                    Some(timestamp)
                } else { None };
                tx.execute("UPDATE integrations SET child_sessions_enabled_since_millis=?2,notification_policy_revision=?3 WHERE consumer_id=?1", params![id,cutoff,revision]).map_err(unavailable)?;
                policy.include_child_sessions = include_child_sessions;
                policy.revision = revision;
            }
            tx.commit().map_err(unavailable)?;
            Ok(policy)
        }).await
    }
}

fn policy_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<IntegrationPolicy> {
    Ok(IntegrationPolicy {
        id: row.get("id")?,
        name: row.get("name")?,
        include_child_sessions: row
            .get::<_, Option<i64>>("child_sessions_enabled_since_millis")?
            .is_some(),
        revision: row.get("notification_policy_revision")?,
    })
}

fn completion_policy_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<crate::integrations::CompletionPolicy> {
    Ok(crate::integrations::CompletionPolicy {
        enabled: row.get(0)?,
        revision: row.get(1)?,
        enabled_since_millis: row.get(2)?,
    })
}
