use super::{SqliteInbox, unavailable};
use crate::{
    inbox::{Consumer, NotificationDraft},
    integrations::events::{
        IntegrationEvent, IntegrationEventReceipt, IntegrationItemState, PublishedIntegrationEvent,
        SourceReference,
    },
    integrations::questions::Question,
    service::{ServiceError, admin::now},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

// Owned snapshot; no borrowed row or statement leaves the worker call.
struct Previous {
    obsolete_at: Option<i64>,
    notification: Option<i64>,
    source: Option<String>,
    title: Option<String>,
    message: Option<String>,
    question: Option<String>,
    completion: bool,
    session_title: Option<String>,
}

impl SqliteInbox {
    pub(super) async fn admit_integration_event(
        &self,
        consumer: &Consumer,
        event: IntegrationEvent,
    ) -> Result<PublishedIntegrationEvent, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let registered: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM integrations i JOIN consumers c ON c.id=i.consumer_id WHERE c.id=?1 AND c.inbox=?2 AND c.revoked_at_millis IS NULL)", params![consumer.id, consumer.inbox], |row| row.get(0)).map_err(unavailable)?;
            if !registered { return Err(ServiceError::NotFound); }
            let external_id = event.external_id().to_owned();
            let previous = tx.query_row("SELECT i.*,n.title,n.message FROM integration_items i LEFT JOIN notifications n ON n.id=i.notification_id WHERE i.publisher_id=?1 AND i.external_id=?2", params![consumer.id, external_id], |row| Ok(Previous { obsolete_at: row.get("obsolete_at_millis")?, notification: row.get("notification_id")?, source: row.get("source_ref")?, title: row.get("title")?, message: row.get("message")?, question: row.get("question")?, completion: row.get("completion")?, session_title: row.get("session_title")? })).optional().map_err(unavailable)?;
            let created = previous.is_none();
            if created {
                // Never adopt a legacy notification/question by an ID collision.
                let occupied: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM notifications WHERE publisher_id=?1 AND external_id=?2)", params![consumer.id, external_id], |row| row.get(0)).map_err(unavailable)?;
                if occupied { return Err(ServiceError::Conflict); }
            }
            let timestamp = now();
            let old_obsolete = previous.as_ref().and_then(|row| row.obsolete_at);
            let notification_id = previous.as_ref().and_then(|row| row.notification);
            let changed;
            let obsolete;
            match event {
                IntegrationEvent::Active { title, message, source_ref, question, completion, session_title, .. } => {
                    obsolete = old_obsolete.is_some();
                    if notification_id.is_some() {
                        let saved = previous.as_ref().ok_or(ServiceError::Unavailable)?;
                        let saved_source: Option<SourceReference> = saved.source.as_ref().map(|value| serde_json::from_str(value)).transpose().map_err(|_| ServiceError::Unavailable)?;
                        let saved_question: Option<Question> = saved.question.as_ref().map(|value| serde_json::from_str(value)).transpose().map_err(|_| ServiceError::Unavailable)?;
                        if saved.title.as_ref().ok_or(ServiceError::Unavailable)? != &title || saved.message.as_ref().ok_or(ServiceError::Unavailable)? != &message || saved_source.as_ref() != source_ref.as_deref() || saved_question != question || saved.completion != completion.is_some() || saved.session_title != session_title { return Err(ServiceError::Conflict); }
                        changed = false;
                    } else {
                        let source_json = source_ref.as_ref().map(serde_json::to_string).transpose().map_err(|_| ServiceError::Unavailable)?;
                        let question_json = question.as_ref().map(serde_json::to_string).transpose().map_err(|_| ServiceError::Unavailable)?;
                        let draft = NotificationDraft { external_id: external_id.clone(), title, message, session_id: source_ref.as_ref().and_then(|reference| reference.session_id.clone()) };
                        let id = insert_notification(&tx, consumer.id, &draft, timestamp, old_obsolete)?;
                        if created {
                            tx.execute("INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis,question,completion,session_title) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)", params![consumer.id, external_id, id, source_json, timestamp, question_json, completion.is_some(), session_title]).map_err(unavailable)?;
                        } else {
                            // Late active fills a tombstone; no outbox/action is created.
                            tx.execute("UPDATE integration_items SET notification_id=?3,source_ref=?4,question=?5,completion=?6,session_title=?7 WHERE publisher_id=?1 AND external_id=?2", params![consumer.id, external_id, id, source_json, question_json, completion.is_some(), session_title]).map_err(unavailable)?;
                        }
                        changed = true;
                    }
                }
                IntegrationEvent::Obsolete { reason, .. } => {
                    obsolete = true;
                    changed = old_obsolete.is_none();
                    if created {
                        tx.execute("INSERT INTO integration_items(publisher_id,external_id,created_at_millis,obsolete_at_millis,obsolete_reason) VALUES(?1,?2,?3,?3,?4)", params![consumer.id, external_id, timestamp, reason.text()]).map_err(unavailable)?;
                    } else if changed {
                        tx.execute("UPDATE integration_items SET obsolete_at_millis=?3,obsolete_reason=?4 WHERE publisher_id=?1 AND external_id=?2", params![consumer.id, external_id, timestamp, reason.text()]).map_err(unavailable)?;
                        if let Some(id) = notification_id {
                            tx.execute("UPDATE notifications SET superseded_at_millis=?2 WHERE id=?1", params![id, timestamp]).map_err(unavailable)?;
                            super::actions::cancel_for_entry(&tx, id, reason.text())?;
                            tx.execute("UPDATE notification_outbox SET cancelled_at_millis=COALESCE(cancelled_at_millis,?2) WHERE notification_id=?1", params![id, timestamp]).map_err(unavailable)?;
                            tx.execute("INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(?1,'obsolete') ON CONFLICT(notification_id) DO UPDATE SET reason='obsolete'", [id]).map_err(unavailable)?;
                        }
                    }
                }
            }
            tx.commit().map_err(unavailable)?;
            Ok(PublishedIntegrationEvent { receipt: IntegrationEventReceipt { external_id, state: if obsolete { IntegrationItemState::Obsolete } else { IntegrationItemState::Active }, changed }, created })
        }).await
    }
}

// Legacy admit rejects lifecycle-owned IDs. Late active arrives already inactive.
fn insert_notification(
    connection: &Connection,
    publisher: i64,
    draft: &NotificationDraft,
    timestamp: i64,
    obsolete_at: Option<i64>,
) -> Result<i64, ServiceError> {
    let id = connection.query_row("INSERT INTO notifications(publisher_id,external_id,title,message,session_id,created_at_millis,superseded_at_millis) VALUES(?1,?2,?3,?4,?5,?6,?7) RETURNING id", params![publisher, draft.external_id, draft.title, draft.message, draft.session_id, timestamp, obsolete_at], |row| row.get::<_, i64>(0)).map_err(unavailable)?;
    if obsolete_at.is_none() {
        connection
            .execute(
                "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,?2)",
                params![id, timestamp],
            )
            .map_err(unavailable)?;
    }
    Ok(id)
}

/// A checked result from the source retires only the addressed saved entry.
/// Kept with the lifecycle owner so delivery code does not write its tables directly.
pub(super) fn retire_after_action(
    connection: &Connection,
    id: i64,
    reason: &str,
) -> Result<(), ServiceError> {
    let timestamp = now();
    connection.execute("UPDATE integration_items SET obsolete_reason=CASE WHEN obsolete_at_millis IS NULL THEN ?3 ELSE obsolete_reason END,obsolete_at_millis=COALESCE(obsolete_at_millis,?2) WHERE notification_id=?1",params![id,timestamp,reason]).map_err(unavailable)?;
    connection.execute("UPDATE notifications SET superseded_at_millis=COALESCE(superseded_at_millis,?2) WHERE id=?1",params![id,timestamp]).map_err(unavailable)?;
    connection.execute("UPDATE notification_outbox SET cancelled_at_millis=COALESCE(cancelled_at_millis,?2) WHERE notification_id=?1",params![id,timestamp]).map_err(unavailable)?;
    connection.execute("INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(?1,'obsolete') ON CONFLICT(notification_id) DO UPDATE SET reason='obsolete'",[id]).map_err(unavailable)?;
    Ok(())
}
