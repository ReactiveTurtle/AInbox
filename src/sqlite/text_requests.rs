use super::{
    SqliteInbox,
    inbox::{admit_notification, enqueue_cleanup},
    unavailable,
};
use crate::{
    choices::ChoiceStatus,
    inbox::{Consumer, NotificationDraft},
    service::{ServiceError, admin::now},
    text_requests::*,
};
use sqlx::{Row, Sqlite, Transaction, sqlite::SqliteRow};

impl SqliteInbox {
    pub(super) async fn admit_text(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedText, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let notification = admit_notification(&mut tx, consumer, &draft).await?;
        if notification.created {
            sqlx::query("INSERT INTO text_requests(notification_id) VALUES(?1)")
                .bind(notification.entry.id)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
        }
        let request = match locked(&mut tx, consumer.id, notification.entry.id).await {
            Err(ServiceError::NotFound) => return Err(ServiceError::Conflict),
            result => result?,
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(PublishedText {
            request,
            created: notification.created,
        })
    }

    pub(super) async fn read_text(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        let row = sqlx::query("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM text_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id=?2")
            .bind(consumer.id).bind(id).fetch_optional(&self.pool).await.map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
        decode(&row)
    }

    pub(super) async fn read_texts(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<TextRequestPage, ServiceError> {
        let rows = sqlx::query("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM text_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id>?2 AND (?3 IS NULL OR r.status=?3) ORDER BY n.id LIMIT ?4")
            .bind(consumer.id).bind(after).bind(status.map(ChoiceStatus::text)).bind(limit+1)
            .fetch_all(&self.pool).await.map_err(unavailable)?;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if rows.len() > limit as usize {
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(TextRequestPage { items, next_after })
    }

    pub(super) async fn answer_text(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: TextReplyDraft,
    ) -> Result<TextRequest, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let current = locked(&mut tx, consumer.id, id).await?;
        if current.status == ChoiceStatus::Cancelled {
            return Err(ServiceError::ChoiceConflict);
        }
        if let Some(reply) = &current.reply {
            if reply.text == draft.text && reply.channel == "consumerApi" {
                return Ok(current);
            }
            return Err(ServiceError::ChoiceConflict);
        }
        if current.status != ChoiceStatus::Pending {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query("UPDATE text_requests SET status='answered',reply_text=?2,replied_at_millis=?3,reply_channel='consumerApi' WHERE notification_id=?1")
            .bind(id).bind(&draft.text).bind(now()).execute(&mut *tx).await.map_err(unavailable)?;
        enqueue_cleanup(&mut tx, id, true).await?;
        let result = locked(&mut tx, consumer.id, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }

    pub(super) async fn finish_text(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: TextResolution,
    ) -> Result<TextRequest, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let current = locked(&mut tx, consumer.id, id).await?;
        if current.status == draft.outcome.status() && current.resolution_message == draft.message {
            return Ok(current);
        }
        if current.status != ChoiceStatus::Answered {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query("UPDATE text_requests SET status=?2,resolved_at_millis=?3,resolution_message=?4 WHERE notification_id=?1")
            .bind(id).bind(draft.outcome.status().text()).bind(now()).bind(&draft.message)
            .execute(&mut *tx).await.map_err(unavailable)?;
        let result = locked(&mut tx, consumer.id, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }

    pub(super) async fn close_text(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let current = locked(&mut tx, consumer.id, id).await?;
        if current.status == ChoiceStatus::Cancelled {
            return Ok(current);
        }
        if !matches!(
            current.status,
            ChoiceStatus::Pending | ChoiceStatus::Answered
        ) {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query("UPDATE text_requests SET status='cancelled',resolved_at_millis=?2 WHERE notification_id=?1")
            .bind(id).bind(now()).execute(&mut *tx).await.map_err(unavailable)?;
        let result = locked(&mut tx, consumer.id, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}

async fn locked(
    tx: &mut Transaction<'_, Sqlite>,
    owner: i64,
    id: i64,
) -> Result<TextRequest, ServiceError> {
    let row = sqlx::query("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM text_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id=?2")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await.map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
    decode(&row)
}

fn decode(row: &SqliteRow) -> Result<TextRequest, ServiceError> {
    let read = || -> Result<TextRequest, sqlx::Error> {
        let status = match row.try_get::<String, _>("status")?.as_str() {
            "pending" => ChoiceStatus::Pending,
            "answered" => ChoiceStatus::Answered,
            "applied" => ChoiceStatus::Applied,
            "rejected" => ChoiceStatus::Rejected,
            "cancelled" => ChoiceStatus::Cancelled,
            _ => return Err(sqlx::Error::ColumnNotFound("invalid request status".into())),
        };
        let text: Option<String> = row.try_get("reply_text")?;
        Ok(TextRequest {
            id: row.try_get("id")?,
            external_id: row.try_get("external_id")?,
            title: row.try_get("title")?,
            message: row.try_get("message")?,
            session_id: row.try_get("session_id")?,
            created_at_millis: row.try_get("created_at_millis")?,
            status,
            reply: text
                .map(|text| {
                    Ok::<_, sqlx::Error>(TextReply {
                        text,
                        replied_at_millis: row.try_get("replied_at_millis")?,
                        channel: row.try_get("reply_channel")?,
                    })
                })
                .transpose()?,
            resolved_at_millis: row.try_get("resolved_at_millis")?,
            resolution_message: row.try_get("resolution_message")?,
        })
    };
    read().map_err(unavailable)
}
