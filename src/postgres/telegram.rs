use super::PostgresInbox;
use crate::{service::ServiceError, telegram::TelegramState};
use sqlx::Row;

impl PostgresInbox {
    pub async fn telegram_settings(&self) -> Result<(i64, TelegramState), ServiceError> {
        let row = sqlx::query(
            "SELECT generation,payload::text AS payload FROM ainbox.telegram_settings WHERE id=1",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        let raw: String = row
            .try_get("payload")
            .map_err(|_| ServiceError::Unavailable)?;
        Ok((
            row.try_get("generation")
                .map_err(|_| ServiceError::Unavailable)?,
            serde_json::from_str(&raw).map_err(|_| ServiceError::Unavailable)?,
        ))
    }
    pub async fn save_telegram_settings(
        &self,
        generation: i64,
        state: &TelegramState,
    ) -> Result<(), ServiceError> {
        let raw = serde_json::to_string(state).map_err(|_| ServiceError::Unavailable)?;
        let result = sqlx::query("UPDATE ainbox.telegram_settings SET payload=$1::jsonb,generation=generation+1 WHERE id=1 AND generation=$2")
            .bind(raw).bind(generation).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        if result.rows_affected() != 1 {
            return Err(ServiceError::Conflict);
        }
        Ok(())
    }
}
