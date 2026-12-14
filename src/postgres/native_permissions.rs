use super::PostgresInbox;
use crate::service::{ServiceError, native_permissions::PermissionView};
use sqlx::Row;

impl PostgresInbox {
    pub async fn native_permissions(
        &self,
        origin: &str,
        session: &str,
    ) -> Result<Vec<PermissionView>, ServiceError> {
        let rows = sqlx::query("SELECT id,payload,active,answered,message_id,permission_decision,permission_reply_state FROM ainbox.interactions WHERE origin=$1 AND session_id=$2 AND kind='permission' AND (active AND NOT answered OR permission_reply_state IN ('dispatching','unknown') OR permission_decision='reject') ORDER BY id LIMIT 1001")
            .bind(origin).bind(session).fetch_all(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        if rows.len() > 1000 {
            return Err(ServiceError::Unavailable);
        }
        rows.iter().map(permission_view).collect()
    }
    pub async fn native_permission(
        &self,
        origin: &str,
        session: &str,
        id: i64,
    ) -> Result<PermissionView, ServiceError> {
        let row = sqlx::query("SELECT id,payload,active,answered,message_id,permission_decision,permission_reply_state FROM ainbox.interactions WHERE id=$1 AND origin=$2 AND session_id=$3 AND kind='permission'")
            .bind(id).bind(origin).bind(session).fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)?.ok_or(ServiceError::NotFound)?;
        permission_view(&row)
    }
    pub async fn claim_native_permission(
        &self,
        id: i64,
        decision: &str,
        channel: &str,
    ) -> Result<bool, ServiceError> {
        let changed = sqlx::query("UPDATE ainbox.interactions SET permission_decision=$2,permission_reply_state='dispatching',permission_reply_channel=$3 WHERE id=$1 AND kind='permission' AND active AND NOT answered AND permission_reply_state IS NULL")
            .bind(id).bind(decision).bind(channel).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(changed.rows_affected() == 1)
    }
    pub async fn finish_native_permission(&self, id: i64, sent: bool) -> Result<(), ServiceError> {
        sqlx::query("UPDATE ainbox.interactions SET permission_reply_state=$2,answered=answered OR $3 WHERE id=$1 AND permission_reply_state='dispatching'")
            .bind(id).bind(if sent { "sent" } else { "unknown" }).bind(sent).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }
    pub async fn retry_native_permission(
        &self,
        id: i64,
        decision: &str,
    ) -> Result<bool, ServiceError> {
        // Only an explicit reconcile call after a fresh native pending check may repeat the
        // ORIGINAL decision to the SAME native ID. Native request CAS prevents a second grant.
        let changed = sqlx::query("UPDATE ainbox.interactions SET permission_reply_state='dispatching' WHERE id=$1 AND kind='permission' AND active AND NOT answered AND permission_decision=$2 AND permission_reply_state IN ('dispatching','unknown')")
            .bind(id).bind(decision).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        Ok(changed.rows_affected() == 1)
    }
}
fn permission_view(row: &sqlx::postgres::PgRow) -> Result<PermissionView, ServiceError> {
    let payload: crate::opencode::pending::PendingPermission =
        serde_json::from_str(&row.get::<String, _>("payload"))
            .map_err(|_| ServiceError::Unavailable)?;
    let state: Option<String> = row.get("permission_reply_state");
    Ok(PermissionView {
        id: row.get("id"),
        request_id: payload.id,
        session_id: payload.session_id,
        action: payload.action,
        resources: payload.resources,
        reason: payload.message,
        state: match state.as_deref() {
            Some("sent") => "sent",
            Some("dispatching" | "unknown") => "unknown",
            _ if row.get::<bool, _>("active") && !row.get::<bool, _>("answered") => "pending",
            _ => "closed",
        }
        .into(),
        decision: row.get("permission_decision"),
        telegram_delivered: row.get::<Option<i64>, _>("message_id").is_some(),
        parameters: payload
            .metadata
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                (key, text)
            })
            .collect(),
        can_reconcile: matches!(state.as_deref(), Some("dispatching" | "unknown"))
            && row.get::<bool, _>("active")
            && !row.get::<bool, _>("answered"),
    })
}
