use super::PostgresInbox;
use crate::service::ServiceError;
use serde_json::Value;
use sqlx::Row;
pub struct QuestionMessage {
    pub id: i64,
    pub payload: Value,
    pub context: String,
    pub active: bool,
    pub answered: bool,
    pub message: Option<i64>,
    pub rendered: Option<String>,
    pub draft: crate::telegram_forms::Draft,
    pub rendered_markup: Option<String>,
}
pub struct QuestionInput {
    pub id: i64,
    pub origin: String,
    pub payload: Value,
    pub draft: crate::telegram_forms::Draft,
}
impl PostgresInbox {
    pub async fn sync_questions(
        &self,
        o: &str,
        sessions: &[String],
        items: &[Value],
    ) -> Result<(), ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query(
            "UPDATE ainbox.interactions SET active=FALSE WHERE origin=$1 AND session_id=ANY($2)",
        )
        .bind(o)
        .bind(sessions)
        .execute(&mut *tx)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        for i in items {
            sqlx::query("INSERT INTO ainbox.interactions(origin,session_id,kind,request_id,payload) VALUES($1,$2,$3,$4,$5) ON CONFLICT(origin,kind,request_id) DO UPDATE SET active=TRUE").bind(o).bind(i["sessionID"].as_str()).bind(i["kind"].as_str()).bind(i["id"].as_str()).bind(i.to_string()).execute(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
        }
        tx.commit().await.map_err(|_| ServiceError::Unavailable)
    }
    pub async fn questions(
        &self,
        origin: &str,
        bot: i64,
        chat: i64,
        sessions: &[String],
    ) -> Result<Vec<QuestionMessage>, ServiceError> {
        let rows = sqlx::query(
            "SELECT i.*,c.title,c.directory,c.agent FROM ainbox.interactions i LEFT JOIN ainbox.session_context c ON c.origin=i.origin AND c.session_id=i.session_id WHERE i.origin=$1 AND i.session_id=ANY($4) AND NOT i.message_removed AND (i.active AND NOT i.answered AND i.message_id IS NULL OR i.bot_id=$2 AND i.chat_id=$3 AND i.message_id IS NOT NULL) ORDER BY i.id",
        )
        .bind(origin).bind(bot).bind(chat).bind(sessions)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        rows.iter()
            .map(|r| {
                let session: String = r.get("session_id");
                let title: Option<String> = r.get("title");
                let agent: Option<String> = r.get("agent");
                let dir: Option<String> = r.get("directory");
                Ok(QuestionMessage {
                    id: r.get("id"),
                    payload: serde_json::from_str(&r.get::<String, _>("payload"))
                        .map_err(|_| ServiceError::Unavailable)?,
                    context: crate::format::context(
                        agent.as_deref().unwrap_or("OpenCode"),
                        title.as_deref().unwrap_or(&session),
                        &session,
                        dir.as_deref().unwrap_or("неизвестен"),
                    ),
                    active: r.get("active"),
                    answered: r.get("answered"),
                    message: r.get("message_id"),
                    rendered: r.get("rendered_body"),
                    rendered_markup: r.get("rendered_markup"),
                    draft: serde_json::from_str(&r.get::<String, _>("telegram_draft"))
                        .map_err(|_| ServiceError::Unavailable)?,
                })
            })
            .collect()
    }
    pub async fn mark_question(
        &self,
        id: i64,
        m: i64,
        b: i64,
        c: i64,
        body: &str,
        markup: &str,
    ) -> Result<(), ServiceError> {
        sqlx::query(
            "UPDATE ainbox.interactions SET message_id=$2,bot_id=$3,chat_id=$4,rendered_body=$5,rendered_markup=$6 WHERE id=$1",
        )
        .bind(id)
        .bind(m)
        .bind(b)
        .bind(c)
        .bind(body)
        .bind(markup)
        .execute(&self.pool)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn question_answered(&self, m: i64, b: i64, c: i64) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.interactions SET answered=TRUE WHERE message_id=$1 AND bot_id=$2 AND chat_id=$3").bind(m).bind(b).bind(c).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn question_rendered(
        &self,
        id: i64,
        body: &str,
        markup: &str,
    ) -> Result<(), ServiceError> {
        sqlx::query(
            "UPDATE ainbox.interactions SET rendered_body=$2,rendered_markup=$3 WHERE id=$1",
        )
        .bind(id)
        .bind(body)
        .bind(markup)
        .execute(&self.pool)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn question_removed(&self, id: i64) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.interactions SET message_removed=TRUE WHERE id=$1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn question(&self, m: i64, b: i64, c: i64) -> Result<Option<Value>, ServiceError> {
        Ok(self.question_input(m, b, c).await?.map(|q| q.payload))
    }
    pub async fn question_input(
        &self,
        m: i64,
        b: i64,
        c: i64,
    ) -> Result<Option<QuestionInput>, ServiceError> {
        let r=sqlx::query("SELECT id,origin,payload,telegram_draft FROM ainbox.interactions WHERE active AND NOT answered AND NOT message_removed AND message_id=$1 AND bot_id=$2 AND chat_id=$3").bind(m).bind(b).bind(c).fetch_optional(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        r.map(|r| {
            Ok(QuestionInput {
                id: r.get("id"),
                origin: r.get("origin"),
                payload: serde_json::from_str(&r.get::<String, _>("payload"))
                    .map_err(|_| ServiceError::Unavailable)?,
                draft: serde_json::from_str(&r.get::<String, _>("telegram_draft"))
                    .map_err(|_| ServiceError::Unavailable)?,
            })
        })
        .transpose()
    }
    pub async fn save_question_draft(
        &self,
        id: i64,
        draft: &crate::telegram_forms::Draft,
    ) -> Result<(), ServiceError> {
        let value = serde_json::to_string(draft).map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("UPDATE ainbox.interactions SET telegram_draft=$2 WHERE id=$1")
            .bind(id)
            .bind(value)
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
}
