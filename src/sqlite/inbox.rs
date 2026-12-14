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
use sqlx::{Row, Sqlite, Transaction, sqlite::SqliteRow};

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
        let row = sqlx::query("INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(inbox,name) DO NOTHING RETURNING id")
            .bind(name).bind(inbox).bind(token_hash(&token)).bind(can_read).bind(can_publish)
            .fetch_optional(&self.pool).await.map_err(unavailable)?.ok_or(ServiceError::Conflict)?;
        Ok((row.try_get("id").map_err(unavailable)?, token))
    }

    pub async fn revoke_consumer(&self, id: i64) -> Result<(), ServiceError> {
        let result = sqlx::query(
            "UPDATE consumers SET revoked_at_millis=COALESCE(revoked_at_millis,?2) WHERE id=?1",
        )
        .bind(id)
        .bind(now())
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound);
        }
        Ok(())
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
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn consumer(&self, hash: &[u8]) -> Result<Option<Consumer>, ServiceError> {
        let row = sqlx::query("SELECT id,name,inbox,can_read,can_publish FROM consumers WHERE key_hash=?1 AND revoked_at_millis IS NULL")
            .bind(hash).fetch_optional(&self.pool).await.map_err(unavailable)?;
        row.map(|row| {
            Ok(Consumer {
                id: row.try_get("id")?,
                name: row.try_get("name")?,
                inbox: row.try_get("inbox")?,
                can_read: row.try_get("can_read")?,
                can_publish: row.try_get("can_publish")?,
            })
        })
        .transpose()
        .map_err(unavailable)
    }

    async fn publish(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedNotification, ServiceError> {
        // Reserve the writer before any read: no deferred read-to-write upgrade races.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let published = admit_notification(&mut tx, consumer, &draft).await?;
        let addressed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM choice_requests WHERE notification_id=?1 UNION ALL SELECT 1 FROM text_requests WHERE notification_id=?1)")
            .bind(published.entry.id).fetch_one(&mut *tx).await.map_err(unavailable)?;
        if addressed {
            return Err(ServiceError::Conflict);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(published)
    }

    async fn list(
        &self,
        consumer: &Consumer,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<InboxPage, ServiceError> {
        let rows = sqlx::query("SELECT n.*,p.name AS source FROM notifications n JOIN consumers p ON p.id=n.publisher_id WHERE p.inbox=?1 AND n.id>?2 AND (?4 OR (n.superseded_at_millis IS NULL AND NOT EXISTS(SELECT 1 FROM text_requests r WHERE r.notification_id=n.id AND r.status IN ('applied','rejected','cancelled')) AND NOT EXISTS(SELECT 1 FROM choice_requests r WHERE r.notification_id=n.id AND r.status IN ('applied','rejected','cancelled')))) ORDER BY n.id LIMIT ?3")
            .bind(&consumer.inbox).bind(after).bind(limit+1).bind(include_inactive)
            .fetch_all(&self.pool).await.map_err(unavailable)?;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(|row| entry(row, row.try_get("source").map_err(unavailable)?))
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if rows.len() > limit as usize {
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(InboxPage { items, next_after })
    }

    async fn mark_read(&self, consumer: &Consumer, id: i64) -> Result<InboxEntry, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let row = sqlx::query("SELECT n.*,p.name AS source FROM notifications n JOIN consumers p ON p.id=n.publisher_id WHERE n.id=?1 AND p.inbox=?2")
            .bind(id).bind(&consumer.inbox).fetch_optional(&mut *tx).await.map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
        let mut result = entry(&row, row.try_get("source").map_err(unavailable)?)?;
        if result.read_at_millis.is_none() {
            let read_at = now();
            sqlx::query("UPDATE notifications SET read_at_millis=?2 WHERE id=?1")
                .bind(id)
                .bind(read_at)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
            enqueue_cleanup(&mut tx, id, false).await?;
            result.read_at_millis = Some(read_at);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}

pub(super) async fn admit_notification(
    tx: &mut Transaction<'_, Sqlite>,
    consumer: &Consumer,
    draft: &NotificationDraft,
) -> Result<PublishedNotification, ServiceError> {
    // Lifecycle-owned IDs (including notification-less tombstones) cannot be reopened
    // or converted to a legacy notice/choice/text request through another endpoint.
    let managed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM integration_items WHERE publisher_id=?1 AND external_id=?2)",
    )
    .bind(consumer.id)
    .bind(&draft.external_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(unavailable)?;
    if managed {
        return Err(ServiceError::Conflict);
    }
    // Caller owns BEGIN IMMEDIATE. IDs follow commit order, not a late deferred writer.
    let inserted = sqlx::query("INSERT INTO notifications(publisher_id,external_id,title,message,session_id,created_at_millis) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(publisher_id,external_id) DO NOTHING RETURNING *")
        .bind(consumer.id).bind(&draft.external_id).bind(&draft.title).bind(&draft.message).bind(&draft.session_id).bind(now())
        .fetch_optional(&mut **tx).await.map_err(unavailable)?;
    let created = inserted.is_some();
    let row = match inserted {
        Some(row) => row,
        None => sqlx::query("SELECT * FROM notifications WHERE publisher_id=?1 AND external_id=?2")
            .bind(consumer.id)
            .bind(&draft.external_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(unavailable)?,
    };
    let entry = entry(&row, consumer.name.clone())?;
    if entry.title != draft.title
        || entry.message != draft.message
        || entry.session_id != draft.session_id
    {
        return Err(ServiceError::Conflict);
    }
    if created {
        sqlx::query(
            "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,?2)",
        )
        .bind(entry.id)
        .bind(entry.created_at_millis)
        .execute(&mut **tx)
        .await
        .map_err(unavailable)?;
    }
    Ok(PublishedNotification { entry, created })
}

pub(super) async fn enqueue_cleanup(
    tx: &mut Transaction<'_, Sqlite>,
    notification: i64,
    answered: bool,
) -> Result<(), ServiceError> {
    sqlx::query("INSERT INTO telegram_cleanup_requests(notification_id,reason) SELECT n.id,?2 FROM notifications n WHERE n.id=?1 AND (n.completion_idle_id IS NOT NULL OR EXISTS(SELECT 1 FROM text_requests r WHERE r.notification_id=n.id)) ON CONFLICT(notification_id) DO UPDATE SET reason=CASE WHEN excluded.reason='answered' THEN 'answered' ELSE telegram_cleanup_requests.reason END")
        .bind(notification).bind(if answered { "answered" } else { "read" }).execute(&mut **tx).await.map_err(unavailable)?;
    Ok(())
}

fn entry(row: &SqliteRow, source: String) -> Result<InboxEntry, ServiceError> {
    let map = || -> Result<InboxEntry, sqlx::Error> {
        Ok(InboxEntry {
            id: row.try_get("id")?,
            source,
            external_id: row.try_get("external_id")?,
            title: row.try_get("title")?,
            message: row.try_get("message")?,
            session_id: row.try_get("session_id")?,
            created_at_millis: row.try_get("created_at_millis")?,
            read_at_millis: row.try_get("read_at_millis")?,
            superseded_at_millis: row.try_get("superseded_at_millis")?,
            completion: match (
                row.try_get::<Option<String>, _>("completion_idle_id")?,
                row.try_get::<Option<String>, _>("completion_message_id")?,
            ) {
                (Some(idle_message_id), Some(message_id)) => Some(SessionCompletion {
                    idle_message_id,
                    message_id,
                }),
                (None, None) => None,
                _ => {
                    return Err(sqlx::Error::ColumnNotFound(
                        "incomplete completion identity".into(),
                    ));
                }
            },
        })
    };
    map().map_err(unavailable)
}
