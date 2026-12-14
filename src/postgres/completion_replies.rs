use super::PostgresInbox;
use crate::{
    inbox::Consumer,
    service::{
        ServiceError,
        completion_replies::{CompletionView, ReplyTarget},
        generate_token,
    },
};
use sqlx::Row;
impl PostgresInbox {
    pub async fn completion_target(
        &self,
        c: &Consumer,
        id: i64,
        origin: &str,
    ) -> Result<ReplyTarget, ServiceError> {
        let r=sqlx::query("SELECT n.*,s.directory,r.body AS reply_text,r.native_message_id,r.state,EXISTS(SELECT 1 FROM ainbox.telegram_delivery d WHERE d.notification_id=n.id AND d.answered) AS telegram_answered FROM ainbox.notifications n JOIN ainbox.consumers p ON p.id=n.publisher_id LEFT JOIN ainbox.session_context s ON s.origin=n.opencode_origin AND s.session_id=n.session_id LEFT JOIN ainbox.completion_replies r ON r.notification_id=n.id WHERE n.id=$1 AND p.inbox=$2 AND n.opencode_origin=$3 AND n.completion_idle_id IS NOT NULL")
   .bind(id).bind(&c.inbox).bind(origin).fetch_optional(&self.pool).await.map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
        let state: Option<String> = r.get("state");
        let inactive: Option<i64> = r.get("superseded_at_millis");
        let reply_status =
            if state.as_deref() == Some("sent") || r.get::<bool, _>("telegram_answered") {
                "Sent"
            } else if state.as_deref() == Some("pending") {
                "Pending"
            } else if inactive.is_some() {
                "Unavailable"
            } else {
                "Available"
            };
        Ok(ReplyTarget {
            session: r.get("session_id"),
            idle: r.get("completion_idle_id"),
            native_message: r.get("native_message_id"),
            view: CompletionView {
                outcome: "succeeded",
                completed_at_millis: r.get("created_at_millis"),
                directory: r.get::<Option<String>, _>("directory").unwrap_or_default(),
                full_message: r.get("message"),
                reply_text: r.get("reply_text"),
                reply_status: reply_status.into(),
            },
        })
    }
    pub async fn claim_completion_reply(
        &self,
        id: i64,
        text: &str,
        channel: &str,
        consumer: Option<i64>,
        telegram: Option<(i64, i64)>,
    ) -> Result<Option<String>, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let message = format!("msg_{}", generate_token()?);
        let new:Option<String>=sqlx::query_scalar("INSERT INTO ainbox.completion_replies(notification_id,native_message_id,body,channel,consumer_id) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING RETURNING native_message_id")
   .bind(id).bind(&message).bind(text).bind(channel).bind(consumer).fetch_optional(&mut *tx).await.map_err(unavailable)?;
        if new.is_some() {
            if let Some((bot, update)) = telegram {
                sqlx::query("INSERT INTO ainbox.replies(bot_id,update_id,message_id,session_id,origin,body,state) SELECT $1,$2,$3,n.session_id,n.opencode_origin,$4,'pending' FROM ainbox.notifications n WHERE n.id=$5 ON CONFLICT DO NOTHING")
     .bind(bot).bind(update).bind(&message).bind(text).bind(id).execute(&mut *tx).await.map_err(unavailable)?;
            }
            tx.commit().await.map_err(unavailable)?;
            return Ok(new);
        }
        let old = sqlx::query(
            "SELECT body,state FROM ainbox.completion_replies WHERE notification_id=$1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        if old.get::<String, _>("body") != text {
            return Err(ServiceError::ChoiceConflict);
        }
        // A pending receipt is an uncertain/in-flight dispatch, not permission to resend.
        Ok(None)
    }
    pub async fn completion_reply_sent(&self, id: i64) -> Result<(), ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let changed = sqlx::query("UPDATE ainbox.completion_replies SET state='sent' WHERE notification_id=$1 AND state<>'sent'")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        if changed.rows_affected() != 0 {
            super::delivery::enqueue_cleanup(&mut tx, id, true).await?;
        }
        sqlx::query("UPDATE ainbox.telegram_delivery SET answered=TRUE WHERE notification_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("UPDATE ainbox.replies SET state='sent' WHERE message_id IN (SELECT native_message_id FROM ainbox.completion_replies WHERE notification_id=$1)").bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(())
    }
}
fn unavailable(_: sqlx::Error) -> ServiceError {
    ServiceError::Unavailable
}
