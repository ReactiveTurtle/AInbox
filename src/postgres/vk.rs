use super::PostgresInbox;
use crate::{
    service::{ServiceError, vk::VkRepository},
    vk::VkState,
};
use sqlx::Row;

impl VkRepository for PostgresInbox {
    async fn vk_settings(&self) -> Result<(i64, VkState), ServiceError> {
        let row = sqlx::query(
            "SELECT generation,payload::text AS payload FROM ainbox.vk_settings WHERE id=1",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        Ok((
            row.try_get("generation")
                .map_err(|_| ServiceError::Unavailable)?,
            serde_json::from_str(
                &row.try_get::<String, _>("payload")
                    .map_err(|_| ServiceError::Unavailable)?,
            )
            .map_err(|_| ServiceError::Unavailable)?,
        ))
    }
    async fn save_vk_settings(&self, generation: i64, state: &VkState) -> Result<(), ServiceError> {
        let raw = serde_json::to_string(state).map_err(|_| ServiceError::Unavailable)?;
        let result = sqlx::query("UPDATE ainbox.vk_settings SET payload=$1::jsonb,generation=generation+1 WHERE id=1 AND generation=$2")
            .bind(raw).bind(generation).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        if result.rows_affected() != 1 {
            return Err(ServiceError::Conflict);
        }
        Ok(())
    }
}
