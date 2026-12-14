use super::{SqliteInbox, unavailable};
use crate::{
    inbox::Consumer,
    integrations::{IntegrationDraft, IntegrationInfo, RegisteredIntegration},
    service::{
        ServiceError, admin::now, generate_token, integrations::IntegrationRepository, token_hash,
    },
};
use sqlx::Row;

impl IntegrationRepository for SqliteInbox {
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
        // The client cannot choose an existing/shared inbox or impersonate a configured publisher.
        // This random namespace is independent of the authentication secret.
        let inbox = format!("integration_{}", &generate_token()?[7..]);
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let id: i64 = sqlx::query_scalar("INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES(?1,?2,?3,1,1) RETURNING id")
            .bind(&draft.name).bind(inbox).bind(token_hash(&token)).fetch_one(&mut *tx).await.map_err(unavailable)?;
        sqlx::query(
            "INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(?1,?2,?3)",
        )
        .bind(id)
        .bind(&draft.api_base_url)
        .bind(now())
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(RegisteredIntegration { id, token })
    }

    async fn integration(&self, consumer: &Consumer) -> Result<IntegrationInfo, ServiceError> {
        let row = sqlx::query("SELECT c.id,c.name,i.api_base_url,i.created_at_millis FROM integrations i JOIN consumers c ON c.id=i.consumer_id WHERE c.id=?1 AND c.inbox=?2 AND c.revoked_at_millis IS NULL")
            .bind(consumer.id).bind(&consumer.inbox).fetch_optional(&self.pool).await.map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
        Ok(IntegrationInfo {
            id: row.try_get("id").map_err(unavailable)?,
            name: row.try_get("name").map_err(unavailable)?,
            api_base_url: row.try_get("api_base_url").map_err(unavailable)?,
            created_at_millis: row.try_get("created_at_millis").map_err(unavailable)?,
        })
    }

    async fn revoke_integration(&self, consumer: &Consumer) -> Result<(), ServiceError> {
        let changed = sqlx::query("UPDATE consumers SET revoked_at_millis=COALESCE(revoked_at_millis,?3) WHERE id=?1 AND inbox=?2 AND EXISTS(SELECT 1 FROM integrations WHERE consumer_id=?1)")
            .bind(consumer.id).bind(&consumer.inbox).bind(now()).execute(&self.pool).await.map_err(unavailable)?;
        if changed.rows_affected() == 0 {
            return Err(ServiceError::NotFound);
        }
        Ok(())
    }
}
