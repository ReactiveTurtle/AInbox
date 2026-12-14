//! Durable resolution of explicitly selected PNGs to their original completion.
use super::{PostgresInbox, completion::completion_external_id};
use crate::{inbox::{Consumer, NotificationDraft}, screenshots::{ScreenshotBinding, ScreenshotTarget}, service::ServiceError, session_completion::Completion};
use sqlx::Row;

impl PostgresInbox {
    pub async fn unresolved_screenshot_bindings(&self, origin: &str, session: &str) -> Result<Vec<ScreenshotBinding>, ServiceError> {
        let rows = sqlx::query("SELECT anchor_message_id FROM ainbox.telegram_screenshots WHERE opencode_origin=$1 AND session_id=$2 AND anchor_message_id IS NOT NULL AND state='staged' AND notification_id IS NULL GROUP BY anchor_message_id ORDER BY min(created_at_millis),anchor_message_id LIMIT 50")
            .bind(origin).bind(session).fetch_all(&self.pool).await.map_err(unavailable)?;
        Ok(rows.into_iter().map(|r| ScreenshotBinding{origin:origin.into(),session_id:session.into(),anchor_message_id:r.get("anchor_message_id")}).collect())
    }
    pub async fn note_screenshot_binding(&self, binding: &ScreenshotBinding, reason: Option<&str>, cancel: bool, pending: bool) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.telegram_screenshots SET failure_reason=$4,completion_pending=$6,state=CASE WHEN $5 THEN 'cancelled' ELSE state END WHERE opencode_origin=$1 AND session_id=$2 AND anchor_message_id=$3 AND state='staged' AND notification_id IS NULL AND (failure_reason IS DISTINCT FROM $4 OR completion_pending IS DISTINCT FROM $6 OR $5)")
            .bind(&binding.origin).bind(&binding.session_id).bind(&binding.anchor_message_id).bind(reason).bind(cancel).bind(pending).execute(&self.pool).await.map_err(unavailable)?;
        Ok(())
    }
    /// Resolution is separate from dispatch. The existing sender still checks
    /// the saved target, claims bytes, and never retries an uncertain Bot API call.
    pub async fn resolve_screenshot_binding(&self, publisher: &Consumer, binding: &ScreenshotBinding, completion: &Completion, target: &ScreenshotTarget) -> Result<(), ServiceError> {
        if !publisher.can_publish { return Err(ServiceError::Forbidden); }
        binding.validate()?;
        let draft=NotificationDraft {external_id:completion_external_id(&binding.origin,&binding.session_id,&completion.idle_message_id)?,title:"Сессия завершена".into(),message:completion.text.clone(),session_id:Some(binding.session_id.clone())}.validate().map_err(ServiceError::Invalid)?;
        // A changed recipient is never permission to resend an earlier PNG.
        sqlx::query("UPDATE ainbox.telegram_screenshots SET state='cancelled',failure_reason='Получатель или настройки доставки изменились; PNG сохранён, но не отправлен.' WHERE opencode_origin=$1 AND session_id=$2 AND anchor_message_id=$3 AND state='staged' AND notification_id IS NULL AND (revision<>$4 OR bot_id<>$5 OR chat_id<>$6 OR user_id<>$7 OR token_ref<>$8)")
            .bind(&binding.origin).bind(&binding.session_id).bind(&binding.anchor_message_id).bind(&target.revision).bind(target.bot).bind(target.chat).bind(target.user).bind(&target.token_ref).execute(&self.pool).await.map_err(unavailable)?;
        let mut tx=self.pool.begin().await.map_err(unavailable)?;
        sqlx::query("LOCK TABLE ainbox.notifications IN SHARE ROW EXCLUSIVE MODE").execute(&mut *tx).await.map_err(unavailable)?;
        let managed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM ainbox.opencode_observations WHERE origin=$1 AND session_id=$2 AND created_by_todograph)").bind(&binding.origin).bind(&binding.session_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
        if managed { tx.rollback().await.map_err(unavailable)?; return self.note_screenshot_binding(binding,Some("Итоги сессии управляются TodoGraph; PNG не отправлен."),true,false).await; }
        let pending:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM ainbox.telegram_screenshots WHERE opencode_origin=$1 AND session_id=$2 AND anchor_message_id=$3 AND state='staged' AND notification_id IS NULL)").bind(&binding.origin).bind(&binding.session_id).bind(&binding.anchor_message_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
        if !pending { return tx.commit().await.map_err(unavailable); }
        sqlx::query("INSERT INTO ainbox.notifications(publisher_id,external_id,title,message,session_id,opencode_origin,completion_idle_id,completion_message_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(publisher_id,external_id) DO NOTHING")
            .bind(publisher.id).bind(&draft.external_id).bind(&draft.title).bind(&draft.message).bind(&binding.session_id).bind(&binding.origin).bind(&completion.idle_message_id).bind(&completion.message_id).execute(&mut *tx).await.map_err(unavailable)?;
        let row=sqlx::query("SELECT n.id,n.message,n.opencode_origin,n.session_id,n.completion_idle_id,n.completion_message_id,n.read_at_millis,EXISTS(SELECT 1 FROM ainbox.telegram_delivery d WHERE d.notification_id=n.id) OR EXISTS(SELECT 1 FROM ainbox.telegram_cleanup_requests c WHERE c.notification_id=n.id) AS dispatched FROM ainbox.notifications n WHERE publisher_id=$1 AND external_id=$2 FOR UPDATE")
            .bind(publisher.id).bind(&draft.external_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
        let id:i64=row.get("id");
        if row.get::<String,_>("message")!=completion.text || row.get::<Option<String>,_>("opencode_origin").as_deref()!=Some(&binding.origin) || row.get::<Option<String>,_>("session_id").as_deref()!=Some(&binding.session_id) || row.get::<Option<String>,_>("completion_idle_id").as_deref()!=Some(&completion.idle_message_id) || row.get::<Option<String>,_>("completion_message_id").as_deref()!=Some(&completion.message_id) {
            tx.rollback().await.map_err(unavailable)?;
            return self.note_screenshot_binding(binding,Some("Содержимое исходного итога изменилось; требуется адресная проверка PNG."),true,false).await;
        }
        if row.get::<bool,_>("dispatched") || row.get::<Option<i64>,_>("read_at_millis").is_some() {
            tx.rollback().await.map_err(unavailable)?;
            return self.note_screenshot_binding(binding,Some("Исходный итог уже отправлен или обработан; PNG сохранён, но автоматически отдельно не отправляется."),true,false).await;
        }
        // Lock order is notification -> screenshots, as in the existing queue.
        sqlx::query("UPDATE ainbox.telegram_screenshots SET notification_id=$4,failure_reason=NULL,completion_pending=FALSE WHERE opencode_origin=$1 AND session_id=$2 AND anchor_message_id=$3 AND state='staged' AND notification_id IS NULL")
            .bind(&binding.origin).bind(&binding.session_id).bind(&binding.anchor_message_id).bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("UPDATE ainbox.notifications SET superseded_at_millis=NULL WHERE id=$1").bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("INSERT INTO ainbox.notification_outbox(notification_id) VALUES($1) ON CONFLICT(notification_id) DO NOTHING").bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("UPDATE ainbox.notification_outbox SET cancelled_at_millis=NULL WHERE notification_id=$1").bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
}
fn unavailable(_:sqlx::Error)->ServiceError{ServiceError::Unavailable}
