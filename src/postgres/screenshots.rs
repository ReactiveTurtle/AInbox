use super::PostgresInbox;
use crate::{
    screenshots::{
        ScreenshotBinding, ScreenshotSource, ScreenshotState, ScreenshotTarget, ScreenshotView,
    },
    service::ServiceError,
};
use sqlx::Row;

fn view(r: &sqlx::postgres::PgRow) -> Result<ScreenshotView, ServiceError> {
    let session: Option<String> = r.get("session_id");
    let anchor: Option<String> = r.get("anchor_message_id");
    let binding = match anchor {
        Some(anchor_message_id) => Some(ScreenshotBinding {
            origin: r
                .get::<Option<String>, _>("opencode_origin")
                .ok_or(ServiceError::Unavailable)?,
            session_id: session.clone().ok_or(ServiceError::Unavailable)?,
            anchor_message_id,
        }),
        None => None,
    };
    let attachment = if binding.is_none() {
        session.map(|_| crate::screenshots::attachment_reference(r.get("request_id")))
    } else {
        None
    };
    Ok(ScreenshotView {
        request_id: r.get("request_id"),
        state: ScreenshotState::parse(r.get("state"))?,
        message_id: r.get("message_id"),
        created_at_millis: r.get("created_at_millis"),
        attachment,
        binding,
        failure_reason: r.get("failure_reason"),
    })
}

fn admission_view(
    row: &sqlx::postgres::PgRow,
    target: &ScreenshotTarget,
    png: &[u8],
    source: Option<&ScreenshotSource>,
    anchor: Option<&str>,
) -> Result<ScreenshotView, ServiceError> {
    if row.get::<Vec<u8>, _>("png") != png
        || row.get::<String, _>("revision") != target.revision
        || row.get::<i64, _>("bot_id") != target.bot
        || row.get::<i64, _>("chat_id") != target.chat
        || row.get::<i64, _>("user_id") != target.user
        || row.get::<String, _>("token_ref") != target.token_ref
        || row.get::<Option<String>, _>("opencode_origin").as_deref()
            != source.map(|s| s.origin.as_str())
        || row.get::<Option<String>, _>("session_id").as_deref()
            != source.map(|s| s.session.as_str())
        || row.get::<Option<String>, _>("anchor_message_id").as_deref() != anchor
    {
        return Err(ServiceError::Conflict);
    }
    view(row)
}

impl PostgresInbox {
    pub async fn recover_screenshots(&self) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.telegram_screenshots SET state='unknown' WHERE state='sending' AND session_id IS NULL")
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn admit_screenshot(
        &self,
        id: &str,
        target: &ScreenshotTarget,
        png: &[u8],
    ) -> Result<ScreenshotView, ServiceError> {
        self.admit_screenshot_from(id, target, png, None).await
    }
    pub async fn admit_screenshot_from(
        &self,
        id: &str,
        target: &ScreenshotTarget,
        png: &[u8],
        source: Option<&ScreenshotSource>,
    ) -> Result<ScreenshotView, ServiceError> {
        self.admit_screenshot_bound(id, target, png, source, None)
            .await
    }
    /// Persists an exact binding atomically with the bytes. A repeated RequestId
    /// must keep the original binding, target, PNG and delivery state.
    /// Does not query OpenCode, authorize an upload or create delivery jobs.
    pub async fn admit_anchored_screenshot(
        &self,
        id: &str,
        target: &ScreenshotTarget,
        png: &[u8],
        binding: &ScreenshotBinding,
    ) -> Result<ScreenshotView, ServiceError> {
        binding.validate()?;
        let source = ScreenshotSource {
            origin: binding.origin.clone(),
            session: binding.session_id.clone(),
        };
        self.admit_screenshot_bound(
            id,
            target,
            png,
            Some(&source),
            Some(&binding.anchor_message_id),
        )
        .await
    }
    /// Read-only replay. A missing request must stay missing until its native
    /// source is admitted; never use INSERT to probe for a previous acknowledgement.
    pub async fn replay_anchored_screenshot(
        &self,
        id: &str,
        target: &ScreenshotTarget,
        png: &[u8],
        binding: &ScreenshotBinding,
    ) -> Result<Option<ScreenshotView>, ServiceError> {
        binding.validate()?;
        crate::screenshots::validate_id(id)?;
        crate::screenshots::validate_png(png)?;
        let row = sqlx::query("SELECT * FROM ainbox.telegram_screenshots WHERE request_id=$1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let source = ScreenshotSource {
            origin: binding.origin.clone(),
            session: binding.session_id.clone(),
        };
        row.as_ref()
            .map(|row| {
                admission_view(
                    row,
                    target,
                    png,
                    Some(&source),
                    Some(&binding.anchor_message_id),
                )
            })
            .transpose()
    }
    async fn admit_screenshot_bound(
        &self,
        id: &str,
        target: &ScreenshotTarget,
        png: &[u8],
        source: Option<&ScreenshotSource>,
        anchor: Option<&str>,
    ) -> Result<ScreenshotView, ServiceError> {
        crate::screenshots::validate_id(id)?;
        crate::screenshots::validate_png(png)?;
        sqlx::query("INSERT INTO ainbox.telegram_screenshots(request_id,revision,bot_id,chat_id,user_id,token_ref,png,opencode_origin,session_id,state,anchor_message_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT(request_id) DO NOTHING")
            .bind(id).bind(&target.revision).bind(target.bot).bind(target.chat).bind(target.user).bind(&target.token_ref).bind(png)
            .bind(source.map(|s| s.origin.as_str())).bind(source.map(|s| s.session.as_str())).bind(if source.is_some() { "staged" } else { "pending" }).bind(anchor)
            .execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        let row = sqlx::query("SELECT * FROM ainbox.telegram_screenshots WHERE request_id=$1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        admission_view(&row, target, png, source, anchor)
    }
    pub async fn screenshot(&self, id: &str) -> Result<ScreenshotView, ServiceError> {
        let row = sqlx::query("SELECT request_id,state,message_id,created_at_millis,opencode_origin,session_id,anchor_message_id,failure_reason FROM ainbox.telegram_screenshots WHERE request_id=$1")
            .bind(id).fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)?.ok_or(ServiceError::NotFound)?;
        view(&row)
    }
    pub async fn pending_screenshots(
        &self,
    ) -> Result<Vec<(String, ScreenshotTarget)>, ServiceError> {
        let rows = sqlx::query("SELECT request_id,revision,bot_id,chat_id,user_id,token_ref FROM ainbox.telegram_screenshots WHERE state='pending' AND session_id IS NULL ORDER BY created_at_millis,request_id LIMIT 10")
            .fetch_all(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(rows
            .into_iter()
            .map(|r| {
                (
                    r.get("request_id"),
                    ScreenshotTarget {
                        revision: r.get("revision"),
                        bot: r.get("bot_id"),
                        chat: r.get("chat_id"),
                        user: r.get("user_id"),
                        token_ref: r.get("token_ref"),
                    },
                )
            })
            .collect())
    }
    pub async fn claim_screenshot(&self, id: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        sqlx::query_scalar("UPDATE ainbox.telegram_screenshots SET state='sending' WHERE request_id=$1 AND state='pending' RETURNING png")
            .bind(id).fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)
    }
    pub async fn finish_screenshot(
        &self,
        id: &str,
        state: ScreenshotState,
        message: Option<i64>,
    ) -> Result<(), ServiceError> {
        let source = match state {
            ScreenshotState::Cancelled if message.is_none() => "pending",
            ScreenshotState::Sent if message.is_some_and(|id| id > 0) => "sending",
            ScreenshotState::Failed | ScreenshotState::Unknown if message.is_none() => "sending",
            _ => {
                return Err(ServiceError::Invalid(
                    "Invalid screenshot delivery transition",
                ));
            }
        };
        sqlx::query("UPDATE ainbox.telegram_screenshots SET state=$2,message_id=$3 WHERE request_id=$1 AND state=$4")
            .bind(id).bind(state.as_str()).bind(message).bind(source).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
