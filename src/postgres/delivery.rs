use super::PostgresInbox;
use crate::service::{ServiceError, generate_token, token_hash};
use sqlx::Row;

// Anchored bytes require their addressed completion path. A legacy text marker
// must never consume them, even if its session and recipient happen to match.
pub(super) const LEGACY_SCREENSHOT_FOR_UPDATE: &str = "SELECT request_id FROM ainbox.telegram_screenshots WHERE request_id=$1 AND state='staged' AND anchor_message_id IS NULL AND notification_id IS NULL AND opencode_origin=$2 AND session_id=$3 AND revision=$4 AND bot_id=$5 AND chat_id=$6 AND user_id=$7 AND token_ref=$8 FOR UPDATE";

pub struct Job {
    pub id: i64,
    pub body: String,
    pub chat: i64,
    pub token: String,
    pub state: String,
    pub message: Option<i64>,
    pub stale: bool,
    pub read: bool,
    pub screenshot: bool,
}
pub struct CompletionDocument {
    pub delivery: i64,
    pub caption: String,
    pub png: Vec<u8>,
}
pub struct CompletionMessage {
    pub id: i64,
    pub message: i64,
    pub body: String,
    pub answered: bool,
    pub read: bool,
    pub rendered_read: Option<bool>,
    pub screenshot: bool,
}
pub struct CleanupJob {
    pub id: i64,
    pub message: Option<i64>,
    pub answered: bool,
    pub screenshot: bool,
}

pub(super) async fn enqueue_cleanup(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    notification: i64,
    answered: bool,
) -> Result<(), ServiceError> {
    sqlx::query("INSERT INTO ainbox.telegram_cleanup_requests(notification_id,reason) SELECT n.id,$2 FROM ainbox.notifications n WHERE n.id=$1 AND (n.completion_idle_id IS NOT NULL OR EXISTS(SELECT 1 FROM ainbox.text_requests r WHERE r.notification_id=n.id)) ON CONFLICT(notification_id) DO UPDATE SET reason=CASE WHEN EXCLUDED.reason='answered' THEN 'answered' ELSE ainbox.telegram_cleanup_requests.reason END")
        .bind(notification).bind(if answered { "answered" } else { "read" })
        .execute(&mut **tx).await.map_err(|_| ServiceError::Unavailable)?;
    Ok(())
}

impl PostgresInbox {
    pub async fn next_completion_cleanup(
        &self,
        bot: i64,
        chat: i64,
        token: &str,
    ) -> Result<Option<CleanupJob>, ServiceError> {
        let row = sqlx::query("SELECT d.id,d.message_id,c.reason,d.screenshot_request_id IS NOT NULL AS screenshot FROM ainbox.telegram_delivery d JOIN ainbox.telegram_cleanup_requests c ON c.notification_id=d.notification_id WHERE d.bot_id=$1 AND d.chat_id=$2 AND d.token_ref=$3 AND d.state IN ('pending','sent') AND d.next_attempt<=$4 ORDER BY d.id LIMIT 1")
            .bind(bot).bind(chat).bind(token).bind(crate::service::admin::now())
            .fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(row.map(|r| CleanupJob {
            id: r.get("id"),
            message: r.get("message_id"),
            answered: r.get::<String, _>("reason") == "answered",
            screenshot: r.get("screenshot"),
        }))
    }
    pub async fn reply_done(
        &self,
        b: i64,
        u: i64,
        chat: i64,
        message: i64,
    ) -> Result<(), ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("UPDATE ainbox.replies SET state='sent' WHERE bot_id=$1 AND update_id=$2")
            .bind(b)
            .bind(u)
            .execute(&mut *tx)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("UPDATE ainbox.telegram_delivery SET answered=TRUE WHERE bot_id=$1 AND chat_id=$2 AND notification_id IN (SELECT notification_id FROM ainbox.telegram_delivery WHERE bot_id=$1 AND chat_id=$2 AND message_id=$3)")
            .bind(b).bind(chat).bind(message).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
        let newly_sent: Vec<i64> = sqlx::query_scalar("UPDATE ainbox.completion_replies SET state='sent' WHERE state<>'sent' AND notification_id IN (SELECT notification_id FROM ainbox.telegram_delivery WHERE bot_id=$1 AND chat_id=$2 AND message_id=$3) RETURNING notification_id")
            .bind(b).bind(chat).bind(message).fetch_all(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
        for notification in newly_sent {
            enqueue_cleanup(&mut tx, notification, true).await?;
        }
        tx.commit().await.map_err(|_| ServiceError::Unavailable)
    }
    pub async fn completion_messages(
        &self,
        bot: i64,
        chat: i64,
        token: &str,
    ) -> Result<Vec<CompletionMessage>, ServiceError> {
        let rows = sqlx::query("SELECT d.id,d.message_id,d.body,d.answered,d.read_markup_state,d.screenshot_request_id IS NOT NULL AS screenshot,n.read_at_millis IS NOT NULL AS is_read FROM ainbox.telegram_delivery d JOIN ainbox.notifications n ON n.id=d.notification_id WHERE d.bot_id=$1 AND d.chat_id=$2 AND d.token_ref=$3 AND d.state='sent' AND d.message_id IS NOT NULL AND n.superseded_at_millis IS NULL AND NOT EXISTS(SELECT 1 FROM ainbox.telegram_cleanup_requests c WHERE c.notification_id=n.id) ORDER BY d.id")
            .bind(bot).bind(chat).bind(token).fetch_all(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(rows
            .into_iter()
            .map(|r| CompletionMessage {
                id: r.get("id"),
                message: r.get("message_id"),
                body: r.get("body"),
                answered: r.get("answered"),
                read: r.get("is_read"),
                rendered_read: r.get("read_markup_state"),
                screenshot: r.get("screenshot"),
            })
            .collect())
    }
    pub async fn telegram_mark_read(
        &self,
        bot: i64,
        chat: i64,
        message: i64,
    ) -> Result<bool, ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let row = sqlx::query("SELECT n.id,n.read_at_millis FROM ainbox.notifications n WHERE n.completion_idle_id IS NOT NULL AND EXISTS(SELECT 1 FROM ainbox.telegram_delivery d WHERE d.notification_id=n.id AND d.bot_id=$1 AND d.chat_id=$2 AND d.message_id=$3 AND d.state IN ('sent','removed')) FOR NO KEY UPDATE OF n")
            .bind(bot).bind(chat).bind(message).fetch_optional(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
        let Some(row) = row else { return Ok(false) };
        if row.get::<Option<i64>, _>("read_at_millis").is_none() {
            let id: i64 = row.get("id");
            sqlx::query("UPDATE ainbox.notifications SET read_at_millis=$2 WHERE id=$1")
                .bind(id)
                .bind(crate::service::admin::now())
                .execute(&mut *tx)
                .await
                .map_err(|_| ServiceError::Unavailable)?;
            enqueue_cleanup(&mut tx, id, false).await?;
        }
        tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
        Ok(true)
    }
    pub async fn completion_read_rendered(&self, id: i64, read: bool) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.telegram_delivery SET read_markup_state=$2 WHERE id=$1")
            .bind(id)
            .bind(read)
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn completion_rendered(&self, id: i64, body: &str) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.telegram_delivery SET body=$2 WHERE id=$1")
            .bind(id)
            .bind(body)
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn target(
        &self,
        bot: i64,
        chat: i64,
        id: i64,
    ) -> Result<Option<(String, String, i64)>, ServiceError> {
        let r=sqlx::query("SELECT n.id,n.opencode_origin,n.session_id FROM ainbox.telegram_delivery d JOIN ainbox.notifications n ON n.id=d.notification_id WHERE d.bot_id=$1 AND d.chat_id=$2 AND d.message_id=$3").bind(bot).bind(chat).bind(id).fetch_optional(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        Ok(r.map(|r| (r.get("opencode_origin"), r.get("session_id"), r.get("id"))))
    }
    pub async fn accept(
        &self,
        b: i64,
        u: i64,
        notification: i64,
        o: &str,
        s: &str,
        t: &str,
    ) -> Result<Option<String>, ServiceError> {
        let _ = (o, s); // Mapping is validated by the caller; persisted target comes from notification.
        match self
            .claim_completion_reply(notification, t, "telegram", None, Some((b, u)))
            .await
        {
            Err(ServiceError::ChoiceConflict) => Ok(None),
            result => result,
        }
    }
    pub async fn context(
        &self,
        o: &str,
        id: &str,
        c: (String, String, String),
    ) -> Result<(), ServiceError> {
        sqlx::query("INSERT INTO ainbox.session_context VALUES($1,$2,$3,$4,$5) ON CONFLICT(origin,session_id) DO UPDATE SET title=$3,directory=$4,agent=$5").bind(o).bind(id).bind(c.0).bind(c.1).bind(c.2).execute(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn publisher(&self) -> Result<crate::inbox::Consumer, ServiceError> {
        sqlx::query("INSERT INTO ainbox.consumers(name,inbox,key_hash,can_read,can_publish) VALUES ('native','personal',$1,TRUE,TRUE) ON CONFLICT(inbox,name) DO NOTHING")
            .bind(token_hash(&generate_token()?)).execute(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        let row=sqlx::query("SELECT id FROM ainbox.consumers WHERE name='native' AND inbox='personal' AND revoked_at_millis IS NULL").fetch_one(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        Ok(crate::inbox::Consumer {
            id: row.get("id"),
            name: "native".into(),
            inbox: "personal".into(),
            can_read: true,
            can_publish: true,
        })
    }
    pub async fn cutoff(&self) -> Result<i64, ServiceError> {
        sqlx::query_scalar("SELECT COALESCE(max(id),0) FROM ainbox.notifications")
            .fetch_one(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)
    }
    pub async fn lock(
        &self,
    ) -> Result<Option<sqlx::pool::PoolConnection<sqlx::Postgres>>, ServiceError> {
        let mut c = self
            .pool
            .acquire()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        c.close_on_drop();
        let ok: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(61512)")
            .fetch_one(&mut *c)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(ok.then_some(c))
    }
    pub async fn check_delivery_lock(
        &self,
        connection: &mut sqlx::pool::PoolConnection<sqlx::Postgres>,
    ) -> Result<(), ServiceError> {
        sqlx::query("SELECT 1")
            .execute(&mut **connection)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn queue(
        &self,
        bot: i64,
        token: &str,
        chat: i64,
        cutoff: i64,
        sessions: &[String],
        origin: &str,
    ) -> Result<(), ServiceError> {
        let rows=sqlx::query("SELECT n.id,n.message,n.session_id,c.title,c.directory,c.agent FROM ainbox.notifications n LEFT JOIN ainbox.session_context c ON c.origin=n.opencode_origin AND c.session_id=n.session_id WHERE n.opencode_origin=$1 AND n.session_id=ANY($2) AND n.id>$3 AND n.superseded_at_millis IS NULL AND NOT EXISTS(SELECT 1 FROM ainbox.telegram_delivery d WHERE d.notification_id=n.id)")
            .bind(origin).bind(sessions).bind(cutoff).fetch_all(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        for r in rows {
            let id: i64 = r.get("id");
            let body: String = r.get("message");
            let parsed = crate::screenshots::completion_attachments(&body);
            let invalid_reference = parsed.is_err();
            let (body, mut attachments) = parsed.unwrap_or_else(|_| (body, Vec::new()));
            let id_session: String = r.get("session_id");
            let title: Option<String> = r.get("title");
            let dir: Option<String> = r.get("directory");
            let agent: Option<String> = r.get("agent");
            let mut text = crate::format::completion(
                agent.as_deref().unwrap_or("OpenCode"),
                title.as_deref().unwrap_or(&id_session),
                &id_session,
                dir.as_deref().unwrap_or("неизвестен"),
                &body,
            );
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|_| ServiceError::Unavailable)?;
            let eligible: bool = sqlx::query_scalar("SELECT superseded_at_millis IS NULL AND NOT EXISTS(SELECT 1 FROM ainbox.telegram_cleanup_requests c WHERE c.notification_id=$1) FROM ainbox.notifications WHERE id=$1 FOR NO KEY UPDATE")
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| ServiceError::Unavailable)?;
            // An unverified binding may belong to this completion. A binding
            // confirmed Pending belongs to the still-running execution instead.
            let unresolved:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM ainbox.telegram_screenshots WHERE opencode_origin=$1 AND session_id=$2 AND anchor_message_id IS NOT NULL AND state='staged' AND notification_id IS NULL AND NOT completion_pending)")
                .bind(origin).bind(&id_session).fetch_one(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
            let queued: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM ainbox.telegram_delivery WHERE notification_id=$1)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
            if queued || !eligible || unresolved {
                tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
                continue;
            }
            let bound:Vec<String>=sqlx::query_scalar("SELECT request_id FROM ainbox.telegram_screenshots WHERE notification_id=$1 AND anchor_message_id IS NOT NULL AND state='staged' ORDER BY created_at_millis,request_id FOR UPDATE")
                .bind(id).fetch_all(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
            let bound_ids:std::collections::HashSet<_>=bound.iter().cloned().collect();
            for request in &bound { if !attachments.contains(request) { attachments.push(request.clone()); } }
            let mut unavailable = invalid_reference || attachments.len()>10;
            if !attachments.is_empty() {
                let (_, settings) = self.telegram_settings().await?;
                let target = crate::screenshots::ScreenshotTarget::from_settings(&settings)
                    .ok_or(ServiceError::Conflict)?;
                if !settings.enabled
                    || target.bot != bot
                    || target.chat != chat
                    || target.token_ref != token
                {
                    return Err(ServiceError::Conflict);
                }
                let mut lock_order: Vec<_> = attachments.iter().collect();
                lock_order.sort_unstable();
                for request in lock_order {
                    let query=if bound_ids.contains(request) {
                        "SELECT request_id FROM ainbox.telegram_screenshots WHERE request_id=$1 AND state='staged' AND anchor_message_id IS NOT NULL AND opencode_origin=$2 AND session_id=$3 AND revision=$4 AND bot_id=$5 AND chat_id=$6 AND user_id=$7 AND token_ref=$8 AND notification_id=$9 FOR UPDATE"
                    } else { LEGACY_SCREENSHOT_FOR_UPDATE };
                    let mut lookup = sqlx::query(query)
                        .bind(request)
                        .bind(origin)
                        .bind(&id_session)
                        .bind(&target.revision)
                        .bind(bot)
                        .bind(chat)
                        .bind(target.user)
                        .bind(token);
                    if bound_ids.contains(request) { lookup=lookup.bind(id); }
                    let available=lookup.fetch_optional(&mut *tx)
                        .await
                        .map_err(|_| ServiceError::Unavailable)?;
                    unavailable |= available.is_none();
                }
                if !unavailable {
                    for request in &attachments {
                        sqlx::query("UPDATE ainbox.telegram_screenshots SET state='pending',notification_id=$2 WHERE request_id=$1")
                            .bind(request).bind(id).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
                    }
                }
            }
            if unavailable {
                // Never leak/consume another session's file or stop unrelated completions.
                // Keep the entire answer visible and explicitly report the missing attachment.
                text.push_str(
                    "\n\n⚠️ Не удалось прикрепить скриншоты: проверьте привязку к итогу, получателя и лимит 10 PNG.",
                );
                sqlx::query("UPDATE ainbox.telegram_screenshots SET state='cancelled',failure_reason='Вложения не поставлены в отправку: проверьте лимит 10 PNG и исходного получателя.' WHERE notification_id=$1 AND anchor_message_id IS NOT NULL AND state='staged'")
                    .bind(id).execute(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
                attachments.clear();
            }
            for (i, part) in crate::screenshots::completion_parts(&text, attachments.len())
                .iter()
                .enumerate()
            {
                let part = crate::format::completion_status(part, false);
                sqlx::query("INSERT INTO ainbox.telegram_delivery(notification_id,part,bot_id,token_ref,chat_id,body,state,screenshot_request_id) VALUES ($1,$2,$3,$4,$5,$6,'pending',$7)").bind(id).bind(i as i32).bind(bot).bind(token).bind(chat).bind(part).bind(attachments.get(i)).execute(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
            }
            tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
        }
        Ok(())
    }
    pub async fn next(
        &self,
        active: bool,
        token: &str,
        sessions: &[String],
    ) -> Result<Option<Job>, ServiceError> {
        let row = sqlx::query(
            "SELECT d.*, (n.superseded_at_millis IS NOT NULL) AS stale,
                    n.read_at_millis IS NOT NULL AS is_read
             FROM ainbox.telegram_delivery d JOIN ainbox.notifications n ON n.id=d.notification_id
             WHERE d.state IN ('pending','sent')
               AND NOT EXISTS(SELECT 1 FROM ainbox.telegram_cleanup_requests c WHERE c.notification_id=n.id)
               AND (n.superseded_at_millis IS NOT NULL OR
                    $2 AND d.state='pending' AND d.token_ref=$3 AND n.session_id=ANY($4)
                    AND (NOT EXISTS(SELECT 1 FROM ainbox.telegram_delivery image
                                    WHERE image.notification_id=d.notification_id AND image.screenshot_request_id IS NOT NULL)
                         OR NOT EXISTS(SELECT 1 FROM ainbox.telegram_delivery earlier
                                       WHERE earlier.notification_id=d.notification_id AND earlier.part<d.part
                                         AND earlier.state NOT IN ('sent','removed'))))
               AND d.next_attempt<=$1
             ORDER BY (n.superseded_at_millis IS NOT NULL) DESC,d.id LIMIT 1",
        ).bind(crate::service::admin::now()).bind(active).bind(token).bind(sessions)
            .fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(row.map(|r| Job {
            id: r.get("id"),
            body: r.get("body"),
            chat: r.get("chat_id"),
            token: r.get("token_ref"),
            state: r.get("state"),
            message: r.get("message_id"),
            stale: r.get("stale"),
            read: r.get("is_read"),
            screenshot: r
                .get::<Option<String>, _>("screenshot_request_id")
                .is_some(),
        }))
    }
    /// Claim all documents of one completion together before its single album request.
    pub async fn claim_completion_documents(
        &self,
        id: i64,
        target: &crate::screenshots::ScreenshotTarget,
    ) -> Result<Vec<CompletionDocument>, ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let rows = sqlx::query("SELECT d.id,d.body,s.png,s.revision,s.bot_id,s.chat_id,s.user_id,s.token_ref FROM ainbox.telegram_delivery d JOIN ainbox.telegram_screenshots s ON s.request_id=d.screenshot_request_id WHERE d.notification_id=(SELECT notification_id FROM ainbox.telegram_delivery WHERE id=$1) AND d.state='pending' AND s.state='pending' ORDER BY d.part FOR UPDATE OF d,s")
            .bind(id).fetch_all(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
        if rows.iter().any(|row| {
            row.get::<String, _>("revision") != target.revision
                || row.get::<i64, _>("bot_id") != target.bot
                || row.get::<i64, _>("chat_id") != target.chat
                || row.get::<i64, _>("user_id") != target.user
                || row.get::<String, _>("token_ref") != target.token_ref
        }) {
            sqlx::query("UPDATE ainbox.telegram_screenshots SET state='cancelled' WHERE notification_id=(SELECT notification_id FROM ainbox.telegram_delivery WHERE id=$1) AND state='pending'")
                .bind(id).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
            sqlx::query("UPDATE ainbox.telegram_delivery SET state='removed' WHERE notification_id=(SELECT notification_id FROM ainbox.telegram_delivery WHERE id=$1) AND state='pending'")
                .bind(id).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
            tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
            return Ok(Vec::new());
        }
        let mut documents = Vec::new();
        for row in rows {
            let delivery: i64 = row.get("id");
            sqlx::query("UPDATE ainbox.telegram_delivery SET state='sending' WHERE id=$1")
                .bind(delivery)
                .execute(&mut *tx)
                .await
                .map_err(|_| ServiceError::Unavailable)?;
            sqlx::query("UPDATE ainbox.telegram_screenshots SET state='sending' WHERE request_id=(SELECT screenshot_request_id FROM ainbox.telegram_delivery WHERE id=$1)")
                .bind(delivery).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
            documents.push(CompletionDocument {
                delivery,
                caption: row.get("body"),
                png: row.get("png"),
            });
        }
        tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
        Ok(documents)
    }
    /// An album acknowledgement is committed as a unit; a crash leaves unknown, not a resend.
    pub async fn finish_completion_documents(
        &self,
        ids: &[i64],
        messages: Option<&[i64]>,
    ) -> Result<(), ServiceError> {
        if let Some(messages) = messages
            && (messages.len() != ids.len() || messages.iter().any(|m| *m <= 0))
        {
            return Err(ServiceError::Invalid("Invalid document acknowledgement"));
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        for (index, id) in ids.iter().enumerate() {
            let state = if messages.is_some() {
                "sent"
            } else {
                "unknown"
            };
            let message = messages.map(|m| m[index]);
            sqlx::query("UPDATE ainbox.telegram_delivery SET state=$2,message_id=$3 WHERE id=$1 AND state='sending'")
                .bind(id).bind(state).bind(message).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
            sqlx::query("UPDATE ainbox.telegram_screenshots SET state=$2,message_id=$3 WHERE request_id=(SELECT screenshot_request_id FROM ainbox.telegram_delivery WHERE id=$1) AND state='sending'")
                .bind(id).bind(state).bind(message).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
        }
        tx.commit().await.map_err(|_| ServiceError::Unavailable)
    }
    pub async fn finish(
        &self,
        id: i64,
        state: &str,
        message: Option<i64>,
    ) -> Result<(), ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("UPDATE ainbox.telegram_delivery SET state=$2,message_id=COALESCE($3,message_id) WHERE id=$1").bind(id).bind(state).bind(message).execute(&mut *tx).await.map_err(|_|ServiceError::Unavailable)?;
        if matches!(state, "removed" | "blocked") {
            sqlx::query("UPDATE ainbox.telegram_screenshots SET state='cancelled' WHERE request_id=(SELECT screenshot_request_id FROM ainbox.telegram_delivery WHERE id=$1) AND state='pending'")
                .bind(id).execute(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
        }
        tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn delay(&self, id: i64) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.telegram_delivery SET next_attempt=$2 WHERE id=$1")
            .bind(id)
            .bind(crate::service::admin::now() + 10_000)
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn recover(&self) -> Result<(), ServiceError> {
        sqlx::query(
            "UPDATE ainbox.text_telegram_delivery SET state='unknown' WHERE state='sending'",
        )
        .execute(&self.pool)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("UPDATE ainbox.telegram_delivery SET state='unknown' WHERE state='sending'")
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("UPDATE ainbox.telegram_screenshots s SET state='unknown' FROM ainbox.telegram_delivery d WHERE d.screenshot_request_id=s.request_id AND d.state='unknown' AND s.state='sending'")
            .execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn unused(&self, token: &str) -> Result<bool, ServiceError> {
        sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM ainbox.telegram_delivery WHERE token_ref=$1 AND state NOT IN ('removed','blocked') UNION ALL SELECT 1 FROM ainbox.text_telegram_delivery WHERE token_ref=$1 AND state NOT IN ('removed','skipped'))").bind(token).fetch_one(&self.pool).await.map_err(|_|ServiceError::Unavailable)
    }
    pub async fn stats(&self) -> Result<(i64, i64), ServiceError> {
        let row=sqlx::query("SELECT count(*) FILTER(WHERE state='unknown') AS unknown,count(*) FILTER(WHERE state='sent') AS sent FROM (SELECT state FROM ainbox.telegram_delivery UNION ALL SELECT state FROM ainbox.text_telegram_delivery) deliveries").fetch_one(&self.pool).await.map_err(|_|ServiceError::Unavailable)?;
        Ok((row.get("unknown"), row.get("sent")))
    }
}
pub(super) fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut s = String::new();
    let mut n = 0;
    for c in text.chars() {
        if n + c.len_utf16() > 4000 {
            parts.push(s);
            s = String::new();
            n = 0;
        }
        s.push(c);
        n += c.len_utf16();
    }
    if !s.is_empty() {
        parts.push(s);
    }
    parts
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode() {
        let s = "😀".repeat(5000);
        let p = split(&s);
        assert_eq!(p.concat(), s);
        assert!(p.iter().all(|s| s.encode_utf16().count() <= 4000));
    }
}
