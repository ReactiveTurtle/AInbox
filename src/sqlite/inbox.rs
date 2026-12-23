use super::{SqliteInbox, unavailable};
use crate::{
    choices::{
        ChoiceDraft, ChoicePage, ChoiceReplyDraft, ChoiceRequest, ChoiceResolution, ChoiceStatus,
        PublishedChoice,
    },
    inbox::{
        Consumer, InboxEntry, InboxPage, NotificationDraft, PublishedNotification,
        SessionCompletion,
    },
    service::{InboxRepository, ServiceError, admin::now, generate_token, token_hash},
    text_requests::{PublishedText, TextReplyDraft, TextRequest, TextRequestPage, TextResolution},
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

impl SqliteInbox {
    pub async fn create_consumer(
        &self,
        name: &str,
        inbox: &str,
        can_read: bool,
        can_publish: bool,
    ) -> Result<(i64, String), ServiceError> {
        if !valid_name(name) || !valid_name(inbox) || !(can_read || can_publish) {
            return Err(ServiceError::Invalid(
                "Consumer name/inbox must be 1-120 ASCII letters, digits, underscores or hyphens; select read, publish or read-publish",
            ));
        }
        let token = generate_token()?;
        let name = name.to_owned();
        let inbox = inbox.to_owned();
        self.call(move |connection| {
            let id = connection.query_row("INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(inbox,name) DO NOTHING RETURNING id",
                params![name, inbox, token_hash(&token), can_read, can_publish], |row| row.get(0))
                .optional().map_err(unavailable)?.ok_or(ServiceError::Conflict)?;
            Ok((id, token))
        }).await
    }

    pub async fn revoke_consumer(&self, id: i64) -> Result<(), ServiceError> {
        self.call(move |connection| {
            let changed = connection.execute(
            "UPDATE consumers SET revoked_at_millis=COALESCE(revoked_at_millis,?2) WHERE id=?1",
            params![id, now()],
        ).map_err(unavailable)?;
            if changed == 0 {
                return Err(ServiceError::NotFound);
            }
            Ok(())
        })
        .await
    }
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 120
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

impl InboxRepository for SqliteInbox {
    async fn publish_text(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedText, ServiceError> {
        self.admit_text(consumer, draft).await
    }
    async fn text_request(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        self.read_text(consumer, id).await
    }
    async fn text_requests(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<TextRequestPage, ServiceError> {
        self.read_texts(consumer, status, after, limit).await
    }
    async fn reply_text(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: TextReplyDraft,
    ) -> Result<TextRequest, ServiceError> {
        self.answer_text(consumer, id, draft).await
    }
    async fn resolve_text(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: TextResolution,
    ) -> Result<TextRequest, ServiceError> {
        self.finish_text(consumer, id, draft).await
    }
    async fn cancel_text(&self, consumer: &Consumer, id: i64) -> Result<TextRequest, ServiceError> {
        self.close_text(consumer, id).await
    }
    async fn publish_choice(
        &self,
        consumer: &Consumer,
        draft: ChoiceDraft,
    ) -> Result<PublishedChoice, ServiceError> {
        self.admit_choice(consumer, draft).await
    }
    async fn choice(&self, consumer: &Consumer, id: i64) -> Result<ChoiceRequest, ServiceError> {
        self.read_choice(consumer, id).await
    }
    async fn choices(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<ChoicePage, ServiceError> {
        self.read_choices(consumer, status, after, limit).await
    }
    async fn reply_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: ChoiceReplyDraft,
    ) -> Result<ChoiceRequest, ServiceError> {
        self.answer_choice(consumer, id, draft).await
    }
    async fn resolve_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: ChoiceResolution,
    ) -> Result<ChoiceRequest, ServiceError> {
        self.finish_choice(consumer, id, draft).await
    }
    async fn cancel_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        self.close_choice(consumer, id).await
    }

    async fn health(&self) -> Result<(), ServiceError> {
        self.call(|connection| {
            connection
                .query_row("SELECT 1", [], |_| Ok(()))
                .map_err(unavailable)
        })
        .await
    }

    async fn consumer(&self, hash: &[u8]) -> Result<Option<Consumer>, ServiceError> {
        let hash = hash.to_vec();
        self.call(move |connection| connection.query_row("SELECT id,name,inbox,can_read,can_publish FROM consumers WHERE key_hash=?1 AND revoked_at_millis IS NULL", [hash], |row| {
            Ok(Consumer {
                id: row.get("id")?,
                name: row.get("name")?,
                inbox: row.get("inbox")?,
                can_read: row.get("can_read")?,
                can_publish: row.get("can_publish")?,
            })
        }).optional().map_err(unavailable)).await
    }

    async fn publish(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedNotification, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
        let published = admit_notification(&tx, &consumer, &draft)?;
        let addressed: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM choice_requests WHERE notification_id=?1 UNION ALL SELECT 1 FROM text_requests WHERE notification_id=?1)", [published.entry.id], |row| row.get(0)).map_err(unavailable)?;
        if addressed {
            return Err(ServiceError::Conflict);
        }
        tx.commit().map_err(unavailable)?;
        Ok(published)
        }).await
    }

    async fn list(
        &self,
        consumer: &Consumer,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<InboxPage, ServiceError> {
        let inbox = consumer.inbox.clone();
        self.call(move |connection| {
        let mut statement = connection.prepare("SELECT n.*,p.name AS source FROM notifications n JOIN consumers p ON p.id=n.publisher_id WHERE p.inbox=?1 AND n.id>?2 AND (?4 OR (n.superseded_at_millis IS NULL AND NOT EXISTS(SELECT 1 FROM text_requests r WHERE r.notification_id=n.id AND r.status IN ('applied','rejected','cancelled')) AND NOT EXISTS(SELECT 1 FROM choice_requests r WHERE r.notification_id=n.id AND r.status IN ('applied','rejected','cancelled')))) ORDER BY n.id LIMIT ?3").map_err(unavailable)?;
        let mut items = statement.query_map(params![inbox, after, limit+1, include_inactive], |row| entry(row, row.get("source")?)).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)?;
        let next_after = if items.len() > limit as usize {
            items.truncate(limit as usize);
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(InboxPage { items, next_after })
        }).await
    }

    async fn mark_read(&self, consumer: &Consumer, id: i64) -> Result<InboxEntry, ServiceError> {
        let inbox = consumer.inbox.clone();
        self.call(move |connection| {
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
        let mut result = tx.query_row("SELECT n.*,p.name AS source FROM notifications n JOIN consumers p ON p.id=n.publisher_id WHERE n.id=?1 AND p.inbox=?2", params![id, inbox], |row| entry(row, row.get("source")?)).optional().map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
        if result.read_at_millis.is_none() {
            let read_at = now();
            tx.execute("UPDATE notifications SET read_at_millis=?2 WHERE id=?1", params![id, read_at]).map_err(unavailable)?;
            enqueue_cleanup(&tx, id, false)?;
            result.read_at_millis = Some(read_at);
        }
        tx.commit().map_err(unavailable)?;
        Ok(result)
        }).await
    }
}

pub(super) fn admit_notification(
    tx: &Connection,
    consumer: &Consumer,
    draft: &NotificationDraft,
) -> Result<PublishedNotification, ServiceError> {
    // Lifecycle-owned IDs (including notification-less tombstones) cannot be reopened
    // or converted to a legacy notice/choice/text request through another endpoint.
    let managed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM integration_items WHERE publisher_id=?1 AND external_id=?2)",
        params![consumer.id, draft.external_id], |row| row.get(0),
    ).map_err(unavailable)?;
    if managed {
        return Err(ServiceError::Conflict);
    }
    // Caller owns BEGIN IMMEDIATE. IDs follow commit order, not a late deferred writer.
    let inserted = tx.query_row("INSERT INTO notifications(publisher_id,external_id,title,message,session_id,created_at_millis) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(publisher_id,external_id) DO NOTHING RETURNING *",
        params![consumer.id, draft.external_id, draft.title, draft.message, draft.session_id, now()], |row| entry(row, consumer.name.clone())).optional().map_err(unavailable)?;
    let created = inserted.is_some();
    let entry = match inserted {
        Some(entry) => entry,
        None => tx
            .query_row(
                "SELECT * FROM notifications WHERE publisher_id=?1 AND external_id=?2",
                params![consumer.id, draft.external_id],
                |row| entry(row, consumer.name.clone()),
            )
            .map_err(unavailable)?,
    };
    if entry.title != draft.title
        || entry.message != draft.message
        || entry.session_id != draft.session_id
    {
        return Err(ServiceError::Conflict);
    }
    if created {
        tx.execute(
            "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,?2)",
            params![entry.id, entry.created_at_millis],
        )
        .map_err(unavailable)?;
    }
    Ok(PublishedNotification { entry, created })
}

pub(super) fn enqueue_cleanup(
    tx: &Connection,
    notification: i64,
    answered: bool,
) -> Result<(), ServiceError> {
    tx.execute("INSERT INTO telegram_cleanup_requests(notification_id,reason) SELECT n.id,?2 FROM notifications n WHERE n.id=?1 AND (n.completion_idle_id IS NOT NULL OR EXISTS(SELECT 1 FROM text_requests r WHERE r.notification_id=n.id)) ON CONFLICT(notification_id) DO UPDATE SET reason=CASE WHEN excluded.reason='answered' THEN 'answered' ELSE telegram_cleanup_requests.reason END",
        params![notification, if answered { "answered" } else { "read" }]).map_err(unavailable)?;
    Ok(())
}

fn entry(row: &Row<'_>, source: String) -> rusqlite::Result<InboxEntry> {
    Ok(InboxEntry {
        id: row.get("id")?,
        source,
        external_id: row.get("external_id")?,
        title: row.get("title")?,
        message: row.get("message")?,
        session_id: row.get("session_id")?,
        created_at_millis: row.get("created_at_millis")?,
        read_at_millis: row.get("read_at_millis")?,
        superseded_at_millis: row.get("superseded_at_millis")?,
        completion: match (
            row.get::<_, Option<String>>("completion_idle_id")?,
            row.get::<_, Option<String>>("completion_message_id")?,
        ) {
            (Some(idle_message_id), Some(message_id)) => Some(SessionCompletion {
                idle_message_id,
                message_id,
            }),
            (None, None) => None,
            _ => {
                return Err(rusqlite::Error::InvalidColumnName(
                    "incomplete completion identity".into(),
                ));
            }
        },
    })
}
