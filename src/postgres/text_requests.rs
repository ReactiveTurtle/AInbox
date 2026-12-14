use super::{PostgresInbox, admit_notification};
use crate::{
    choices::ChoiceStatus,
    inbox::{Consumer, NotificationDraft},
    service::ServiceError,
    text_requests::*,
};
use sqlx::{AssertSqlSafe, Postgres, Row, Transaction, postgres::PgRow};
const SELECT: &str = "SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM ainbox.text_requests r JOIN ainbox.notifications n ON n.id=r.notification_id";
const NOW: &str = "floor(extract(epoch FROM clock_timestamp())*1000)::BIGINT";
// Only static SQL fragments are interpolated; all external values remain bind parameters.
impl PostgresInbox {
    pub(super) async fn admit_text(
        &self,
        c: &Consumer,
        d: NotificationDraft,
    ) -> Result<PublishedText, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let n = admit_notification(&mut tx, c, &d).await?;
        if n.created {
            sqlx::query("INSERT INTO ainbox.text_requests(notification_id) VALUES($1)")
                .bind(n.entry.id)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
        }
        let request = match locked(&mut tx, c.id, n.entry.id).await {
            Err(ServiceError::NotFound) => return Err(ServiceError::Conflict),
            r => r?,
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(PublishedText {
            request,
            created: n.created,
        })
    }
    pub(super) async fn read_text(
        &self,
        c: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        let r = sqlx::query(AssertSqlSafe(format!(
            "{SELECT} WHERE n.publisher_id=$1 AND n.id=$2"
        )))
        .bind(c.id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?
        .ok_or(ServiceError::NotFound)?;
        decode(&r)
    }
    pub(super) async fn read_texts(
        &self,
        c: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<TextRequestPage, ServiceError> {
        let rows=sqlx::query(AssertSqlSafe(format!("{SELECT} WHERE n.publisher_id=$1 AND n.id>$2 AND ($3::TEXT IS NULL OR r.status=$3) ORDER BY n.id LIMIT $4"))).bind(c.id).bind(after).bind(status.map(ChoiceStatus::text)).bind(limit+1).fetch_all(&self.pool).await.map_err(unavailable)?;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if rows.len() > limit as usize {
            items.last().map(|r| r.id)
        } else {
            None
        };
        Ok(TextRequestPage { items, next_after })
    }
    pub(super) async fn answer_text(
        &self,
        c: &Consumer,
        id: i64,
        d: TextReplyDraft,
    ) -> Result<TextRequest, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let r = locked(&mut tx, c.id, id).await?;
        save_reply(&mut tx, id, &r, &d.text, "consumerApi").await?;
        let r = locked(&mut tx, c.id, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(r)
    }
    pub(super) async fn finish_text(
        &self,
        c: &Consumer,
        id: i64,
        d: TextResolution,
    ) -> Result<TextRequest, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let r = locked(&mut tx, c.id, id).await?;
        if r.status == d.outcome.status() && r.resolution_message == d.message {
            return Ok(r);
        }
        if r.status != ChoiceStatus::Answered {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query(AssertSqlSafe(format!("UPDATE ainbox.text_requests SET status=$2,resolved_at_millis={NOW},resolution_message=$3 WHERE notification_id=$1"))).bind(id).bind(d.outcome.status().text()).bind(d.message).execute(&mut *tx).await.map_err(unavailable)?;
        let r = locked(&mut tx, c.id, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(r)
    }
    pub(super) async fn close_text(
        &self,
        c: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let r = locked(&mut tx, c.id, id).await?;
        if r.status == ChoiceStatus::Cancelled {
            return Ok(r);
        }
        if !matches!(r.status, ChoiceStatus::Pending | ChoiceStatus::Answered) {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query(AssertSqlSafe(format!("UPDATE ainbox.text_requests SET status='cancelled',resolved_at_millis={NOW} WHERE notification_id=$1"))).bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        let r = locked(&mut tx, c.id, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(r)
    }
}
pub(super) async fn locked(
    tx: &mut Transaction<'_, Postgres>,
    owner: i64,
    id: i64,
) -> Result<TextRequest, ServiceError> {
    let r = sqlx::query(AssertSqlSafe(format!(
        "{SELECT} WHERE n.publisher_id=$1 AND n.id=$2 FOR UPDATE OF r"
    )))
    .bind(owner)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(unavailable)?
    .ok_or(ServiceError::NotFound)?;
    decode(&r)
}
pub(super) async fn save_reply(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
    r: &TextRequest,
    text: &str,
    channel: &str,
) -> Result<(), ServiceError> {
    if r.status == ChoiceStatus::Cancelled {
        return Err(ServiceError::ChoiceConflict);
    }
    if let Some(reply) = &r.reply {
        return if reply.text == text && reply.channel == channel {
            Ok(())
        } else {
            Err(ServiceError::ChoiceConflict)
        };
    }
    if r.status != ChoiceStatus::Pending {
        return Err(ServiceError::ChoiceConflict);
    }
    sqlx::query(AssertSqlSafe(format!("UPDATE ainbox.text_requests SET status='answered',reply_text=$2,replied_at_millis={NOW},reply_channel=$3 WHERE notification_id=$1"))).bind(id).bind(text).bind(channel).execute(&mut **tx).await.map_err(unavailable)?;
    super::delivery::enqueue_cleanup(tx, id, true).await?;
    Ok(())
}
fn decode(r: &PgRow) -> Result<TextRequest, ServiceError> {
    let read = || -> Result<TextRequest, sqlx::Error> {
        let status = r.try_get::<String, _>("status")?;
        let status = match status.as_str() {
            "pending" => ChoiceStatus::Pending,
            "answered" => ChoiceStatus::Answered,
            "applied" => ChoiceStatus::Applied,
            "rejected" => ChoiceStatus::Rejected,
            "cancelled" => ChoiceStatus::Cancelled,
            _ => return Err(sqlx::Error::ColumnNotFound("invalid request status".into())),
        };
        let text: Option<String> = r.try_get("reply_text")?;
        Ok(TextRequest {
            id: r.try_get("id")?,
            external_id: r.try_get("external_id")?,
            title: r.try_get("title")?,
            message: r.try_get("message")?,
            session_id: r.try_get("session_id")?,
            status,
            reply: text
                .map(|text| {
                    Ok::<_, sqlx::Error>(TextReply {
                        text,
                        replied_at_millis: r.try_get("replied_at_millis")?,
                        channel: r.try_get("reply_channel")?,
                    })
                })
                .transpose()?,
            created_at_millis: r.try_get("created_at_millis")?,
            resolved_at_millis: r.try_get("resolved_at_millis")?,
            resolution_message: r.try_get("resolution_message")?,
        })
    };
    read().map_err(unavailable)
}
fn unavailable(_: sqlx::Error) -> ServiceError {
    ServiceError::Unavailable
}
