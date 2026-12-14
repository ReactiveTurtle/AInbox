use super::{
    PostgresInbox,
    text_requests::{locked, save_reply},
};
use crate::{service::ServiceError, text_requests::TextReplyDraft};
use sqlx::Row;
pub struct TextDelivery {
    pub request: i64,
    pub part: i32,
    pub body: String,
    pub status: String,
    pub state: String,
    pub message: Option<i64>,
    pub rendered: Option<String>,
}
pub struct TextCleanupJob {
    pub request: i64,
    pub part: i32,
    pub message: Option<i64>,
    pub answered: bool,
}
impl PostgresInbox {
    pub async fn next_text_cleanup(
        &self,
        publisher: &str,
        bot: i64,
        chat: i64,
        token: &str,
    ) -> Result<Option<TextCleanupJob>, ServiceError> {
        let row = sqlx::query("SELECT d.request_id,d.part,d.message_id,q.reason FROM ainbox.text_telegram_delivery d JOIN ainbox.telegram_cleanup_requests q ON q.notification_id=d.request_id JOIN ainbox.notifications n ON n.id=d.request_id JOIN ainbox.consumers c ON c.id=n.publisher_id WHERE c.name=$1 AND c.inbox='personal' AND c.revoked_at_millis IS NULL AND d.bot_id=$2 AND d.chat_id=$3 AND d.token_ref=$4 AND d.state IN ('pending','sent') AND d.next_attempt<=$5 ORDER BY d.request_id,d.part LIMIT 1")
            .bind(publisher).bind(bot).bind(chat).bind(token).bind(crate::service::admin::now())
            .fetch_optional(&self.pool).await.map_err(unavailable)?;
        Ok(row.map(|r| TextCleanupJob {
            request: r.get("request_id"),
            part: r.get("part"),
            message: r.get("message_id"),
            answered: r.get::<String, _>("reason") == "answered",
        }))
    }
    pub async fn delay_text_cleanup(&self, request: i64, part: i32) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.text_telegram_delivery SET next_attempt=$3 WHERE request_id=$1 AND part=$2")
            .bind(request).bind(part).bind(crate::service::admin::now() + 10_000)
            .execute(&self.pool).await.map_err(unavailable)?;
        Ok(())
    }
    pub async fn telegram_text_reply(
        &self,
        publisher: &str,
        bot: i64,
        chat: i64,
        message: i64,
        text: String,
    ) -> Result<bool, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let row=sqlx::query("SELECT d.request_id,n.publisher_id FROM ainbox.text_telegram_delivery d JOIN ainbox.notifications n ON n.id=d.request_id JOIN ainbox.consumers c ON c.id=n.publisher_id WHERE d.bot_id=$1 AND d.chat_id=$2 AND d.message_id=$3 AND c.name=$4 AND c.inbox='personal' AND c.revoked_at_millis IS NULL")
   .bind(bot).bind(chat).bind(message).bind(publisher).fetch_optional(&mut *tx).await.map_err(unavailable)?;
        let Some(row) = row else { return Ok(false) };
        let id = row.get("request_id");
        let owner = row.get("publisher_id");
        if let Ok(draft) = (TextReplyDraft { text }).validate() {
            let request = locked(&mut tx, owner, id).await?;
            match save_reply(&mut tx, id, &request, &draft.text, "telegram").await {
                Ok(()) => {}
                Err(ServiceError::ChoiceConflict) => {}
                Err(e) => return Err(e),
            }
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(true)
    }
    pub async fn queue_text(
        &self,
        publisher: &str,
        bot: i64,
        chat: i64,
        token: &str,
    ) -> Result<(), ServiceError> {
        let rows=sqlx::query("SELECT n.id,n.title,n.message,c.name FROM ainbox.text_requests r JOIN ainbox.notifications n ON n.id=r.notification_id JOIN ainbox.consumers c ON c.id=n.publisher_id WHERE r.status='pending' AND c.name=$1 AND c.inbox='personal' AND c.revoked_at_millis IS NULL AND NOT EXISTS(SELECT 1 FROM ainbox.telegram_cleanup_requests q WHERE q.notification_id=n.id) AND NOT EXISTS(SELECT 1 FROM ainbox.text_telegram_delivery d WHERE d.request_id=n.id) ORDER BY n.id")
   .bind(publisher).fetch_all(&self.pool).await.map_err(unavailable)?;
        for r in rows {
            let id: i64 = r.get("id");
            let source: String = r.get("name");
            let title: String = r.get("title");
            let message: String = r.get("message");
            let body = format!("Источник: {source}\n{title}\n\n{message}");
            let mut tx = self.pool.begin().await.map_err(unavailable)?;
            for (part, body) in super::delivery::split(&body).into_iter().enumerate() {
                sqlx::query("INSERT INTO ainbox.text_telegram_delivery(request_id,part,bot_id,chat_id,token_ref,body) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
     .bind(id).bind(part as i32).bind(bot).bind(chat).bind(token).bind(body).execute(&mut *tx).await.map_err(unavailable)?;
            }
            tx.commit().await.map_err(unavailable)?;
        }
        Ok(())
    }
    pub async fn text_deliveries(
        &self,
        publisher: &str,
        bot: i64,
        chat: i64,
    ) -> Result<Vec<TextDelivery>, ServiceError> {
        sqlx::query("SELECT d.*,r.status FROM ainbox.text_telegram_delivery d JOIN ainbox.text_requests r ON r.notification_id=d.request_id JOIN ainbox.notifications n ON n.id=d.request_id JOIN ainbox.consumers c ON c.id=n.publisher_id WHERE c.name=$1 AND c.inbox='personal' AND c.revoked_at_millis IS NULL AND d.bot_id=$2 AND d.chat_id=$3 AND d.state IN ('pending','sent') AND NOT EXISTS(SELECT 1 FROM ainbox.telegram_cleanup_requests q WHERE q.notification_id=n.id) ORDER BY d.request_id,d.part")
   .bind(publisher).bind(bot).bind(chat).fetch_all(&self.pool).await.map_err(unavailable).map(|rows|rows.into_iter().map(|r|TextDelivery{request:r.get("request_id"),part:r.get("part"),body:r.get("body"),status:r.get("status"),state:r.get("state"),message:r.get("message_id"),rendered:r.get("rendered_status")}).collect())
    }
    pub async fn finish_text_delivery(
        &self,
        id: i64,
        part: i32,
        state: &str,
        message: Option<i64>,
        status: Option<&str>,
    ) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.text_telegram_delivery SET state=$3,message_id=COALESCE($4,message_id),rendered_status=COALESCE($5,rendered_status) WHERE request_id=$1 AND part=$2")
   .bind(id).bind(part).bind(state).bind(message).bind(status).execute(&self.pool).await.map_err(unavailable)?;
        Ok(())
    }
}
fn unavailable(_: sqlx::Error) -> ServiceError {
    ServiceError::Unavailable
}
