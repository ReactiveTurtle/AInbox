use sqlx::{Row, Sqlite, Transaction};

use super::{SqliteInbox, unavailable};
use crate::{
    inbox::{Consumer, NotificationDraft},
    integrations::events::{
        IntegrationEvent, IntegrationEventReceipt, IntegrationItemState, PublishedIntegrationEvent,
        SourceReference,
    },
    service::{ServiceError, admin::now},
};

impl SqliteInbox {
    pub(super) async fn admit_integration_event(
        &self,
        consumer: &Consumer,
        event: IntegrationEvent,
    ) -> Result<PublishedIntegrationEvent, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let registered: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM integrations i JOIN consumers c ON c.id=i.consumer_id WHERE c.id=?1 AND c.inbox=?2 AND c.revoked_at_millis IS NULL)")
            .bind(consumer.id).bind(&consumer.inbox).fetch_one(&mut *tx).await.map_err(unavailable)?;
        if !registered {
            return Err(ServiceError::NotFound);
        }
        let external_id = event.external_id().to_owned();
        let previous = sqlx::query("SELECT i.*,n.title,n.message FROM integration_items i LEFT JOIN notifications n ON n.id=i.notification_id WHERE i.publisher_id=?1 AND i.external_id=?2")
            .bind(consumer.id).bind(&external_id).fetch_optional(&mut *tx).await.map_err(unavailable)?;
        let created = previous.is_none();
        if created {
            // No adoption of an existing legacy notice/question/permission by matching its ID.
            let occupied: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM notifications WHERE publisher_id=?1 AND external_id=?2)")
                .bind(consumer.id).bind(&external_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
            if occupied {
                return Err(ServiceError::Conflict);
            }
        }
        let timestamp = now();
        let old_obsolete = previous
            .as_ref()
            .map(|row| row.try_get::<Option<i64>, _>("obsolete_at_millis"))
            .transpose()
            .map_err(unavailable)?
            .flatten();
        let notification_id = previous
            .as_ref()
            .map(|row| row.try_get::<Option<i64>, _>("notification_id"))
            .transpose()
            .map_err(unavailable)?
            .flatten();
        let changed;
        let obsolete;
        match event {
            IntegrationEvent::Active {
                title,
                message,
                source_ref,
                ..
            } => {
                obsolete = old_obsolete.is_some();
                if notification_id.is_some() {
                    let row = previous.as_ref().ok_or(ServiceError::Unavailable)?;
                    let saved_source: Option<String> =
                        row.try_get("source_ref").map_err(unavailable)?;
                    let saved_source: Option<SourceReference> = saved_source
                        .map(|value| serde_json::from_str(&value))
                        .transpose()
                        .map_err(|_| ServiceError::Unavailable)?;
                    if row.try_get::<String, _>("title").map_err(unavailable)? != title
                        || row.try_get::<String, _>("message").map_err(unavailable)? != message
                        || saved_source != source_ref
                    {
                        return Err(ServiceError::Conflict);
                    }
                    changed = false;
                } else {
                    let source_json = source_ref
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()
                        .map_err(|_| ServiceError::Unavailable)?;
                    let draft = NotificationDraft {
                        external_id: external_id.clone(),
                        title,
                        message,
                        session_id: source_ref
                            .as_ref()
                            .and_then(|reference| reference.session_id.clone()),
                    };
                    let id =
                        insert_notification(&mut tx, consumer.id, &draft, timestamp, old_obsolete)
                            .await?;
                    if created {
                        sqlx::query("INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis) VALUES(?1,?2,?3,?4,?5)")
                            .bind(consumer.id).bind(&external_id).bind(id).bind(source_json).bind(timestamp)
                            .execute(&mut *tx).await.map_err(unavailable)?;
                    } else {
                        // Late active fills a tombstone's history, never an outbox/action.
                        sqlx::query("UPDATE integration_items SET notification_id=?3,source_ref=?4 WHERE publisher_id=?1 AND external_id=?2")
                            .bind(consumer.id).bind(&external_id).bind(id).bind(source_json)
                            .execute(&mut *tx).await.map_err(unavailable)?;
                    }
                    changed = true;
                }
            }
            IntegrationEvent::Obsolete { reason, .. } => {
                obsolete = true;
                changed = old_obsolete.is_none();
                if created {
                    sqlx::query("INSERT INTO integration_items(publisher_id,external_id,created_at_millis,obsolete_at_millis,obsolete_reason) VALUES(?1,?2,?3,?3,?4)")
                        .bind(consumer.id).bind(&external_id).bind(timestamp).bind(reason.text())
                        .execute(&mut *tx).await.map_err(unavailable)?;
                } else if changed {
                    sqlx::query("UPDATE integration_items SET obsolete_at_millis=?3,obsolete_reason=?4 WHERE publisher_id=?1 AND external_id=?2")
                        .bind(consumer.id).bind(&external_id).bind(timestamp).bind(reason.text())
                        .execute(&mut *tx).await.map_err(unavailable)?;
                    if let Some(id) = notification_id {
                        sqlx::query("UPDATE notifications SET superseded_at_millis=?2 WHERE id=?1")
                            .bind(id)
                            .bind(timestamp)
                            .execute(&mut *tx)
                            .await
                            .map_err(unavailable)?;
                        sqlx::query("UPDATE notification_outbox SET cancelled_at_millis=COALESCE(cancelled_at_millis,?2) WHERE notification_id=?1")
                            .bind(id).bind(timestamp).execute(&mut *tx).await.map_err(unavailable)?;
                        sqlx::query("INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(?1,'obsolete') ON CONFLICT(notification_id) DO UPDATE SET reason='obsolete'")
                            .bind(id).execute(&mut *tx).await.map_err(unavailable)?;
                    }
                }
            }
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(PublishedIntegrationEvent {
            receipt: IntegrationEventReceipt {
                external_id,
                state: if obsolete {
                    IntegrationItemState::Obsolete
                } else {
                    IntegrationItemState::Active
                },
                changed,
            },
            created,
        })
    }
}

// Dedicated insertion: the legacy admit helper intentionally rejects lifecycle-owned IDs.
// A tombstone's late active is inserted already inactive and never receives an outbox row.
async fn insert_notification(
    tx: &mut Transaction<'_, Sqlite>,
    publisher: i64,
    draft: &NotificationDraft,
    timestamp: i64,
    obsolete_at: Option<i64>,
) -> Result<i64, ServiceError> {
    let id: i64 = sqlx::query_scalar("INSERT INTO notifications(publisher_id,external_id,title,message,session_id,created_at_millis,superseded_at_millis) VALUES(?1,?2,?3,?4,?5,?6,?7) RETURNING id")
        .bind(publisher).bind(&draft.external_id).bind(&draft.title).bind(&draft.message)
        .bind(&draft.session_id).bind(timestamp).bind(obsolete_at)
        .fetch_one(&mut **tx).await.map_err(unavailable)?;
    if obsolete_at.is_none() {
        sqlx::query(
            "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,?2)",
        )
        .bind(id)
        .bind(timestamp)
        .execute(&mut **tx)
        .await
        .map_err(unavailable)?;
    }
    Ok(id)
}
