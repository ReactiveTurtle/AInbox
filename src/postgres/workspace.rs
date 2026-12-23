use super::PostgresInbox;
use crate::service::{
    ServiceError,
    workspace::{
        WorkspaceEntry, WorkspacePage, WorkspaceQuery, WorkspaceReadReceipt, WorkspaceRepository,
    },
};
use serde_json::Value;
use sqlx::Row;

impl WorkspaceRepository for PostgresInbox {
    async fn workspace_mark_read(&self, id: i64) -> Result<WorkspaceReadReceipt, ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let previous: Option<i64> = sqlx::query_scalar(
            "SELECT read_at_millis FROM ainbox.notifications WHERE id=$1 FOR NO KEY UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ServiceError::Unavailable)?
        .ok_or(ServiceError::NotFound)?;
        let read_at_millis = match previous {
            Some(timestamp) => timestamp,
            None => {
                let timestamp = sqlx::query_scalar("UPDATE ainbox.notifications SET read_at_millis=floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT WHERE id=$1 RETURNING read_at_millis")
                    .bind(id).fetch_one(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?;
                super::delivery::enqueue_cleanup(&mut tx, id, false).await?;
                timestamp
            }
        };
        tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
        Ok(WorkspaceReadReceipt {
            id: format!("n:{id}"),
            read_at_millis,
        })
    }

    async fn workspace(&self, query: &WorkspaceQuery) -> Result<WorkspacePage, ServiceError> {
        let (bucket, before, limit) = query.bounds()?;
        // Native questions have no creation timestamp. Keep them as an explicit group
        // ahead of notifications rather than inventing chronology across two ID spaces.
        let rows = sqlx::query(r#"
            SELECT * FROM (
                SELECT 1 AS bucket, i.id, i.kind,
                    CASE WHEN i.answered THEN 'answered' WHEN i.active THEN 'pending' ELSE 'closed' END AS status,
                    'OpenCode'::text AS source, i.session_id, NULL::bigint AS created_at_millis,
                    i.payload AS message, NULL::text AS title, NULL::bigint AS read_at_millis
                FROM ainbox.interactions i WHERE ($1 OR (i.active AND NOT i.answered))
                UNION ALL
                SELECT 0 AS bucket, n.id,
                    CASE WHEN t.notification_id IS NOT NULL THEN 'text' WHEN c.notification_id IS NOT NULL THEN 'choice'
                         WHEN n.completion_message_id IS NOT NULL THEN 'completion' ELSE 'notification' END AS kind,
                    CASE WHEN n.superseded_at_millis IS NOT NULL THEN 'closed'
                         ELSE COALESCE(t.status, c.status, CASE WHEN n.read_at_millis IS NULL THEN 'unread' ELSE 'read' END) END AS status,
                    p.name AS source, n.session_id, n.created_at_millis, n.message, n.title, n.read_at_millis
                FROM ainbox.notifications n JOIN ainbox.consumers p ON p.id=n.publisher_id
                LEFT JOIN ainbox.text_requests t ON t.notification_id=n.id
                LEFT JOIN ainbox.choice_requests c ON c.notification_id=n.id
                WHERE ($1 OR (n.superseded_at_millis IS NULL
                    AND COALESCE(t.status,c.status,'pending') IN ('pending','answered')))
            ) entries WHERE (bucket,id) < ($2,$3) ORDER BY bucket DESC,id DESC LIMIT $4
        "#).bind(query.history).bind(bucket).bind(before).bind(limit + 1)
            .fetch_all(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        let more = rows.len() > limit as usize;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(|row| {
                let native = row
                    .try_get::<i32, _>("bucket")
                    .map_err(|_| ServiceError::Unavailable)?
                    == 1;
                let id: i64 = row.try_get("id").map_err(|_| ServiceError::Unavailable)?;
                let kind: String = row.try_get("kind").map_err(|_| ServiceError::Unavailable)?;
                let status: String = row
                    .try_get("status")
                    .map_err(|_| ServiceError::Unavailable)?;
                let mut message: String = row
                    .try_get("message")
                    .map_err(|_| ServiceError::Unavailable)?;
                let title = if native {
                    let payload: Value =
                        serde_json::from_str(&message).map_err(|_| ServiceError::Unavailable)?;
                    let title = payload[if kind == "permission" {
                        "action"
                    } else {
                        "title"
                    }]
                    .as_str()
                    .unwrap_or(if kind == "permission" {
                        "Запрос разрешения"
                    } else {
                        "Вопрос агента"
                    })
                    .to_owned();
                    message = crate::format::question_readonly(
                        &payload,
                        status == "pending",
                        status == "answered",
                    );
                    title
                } else {
                    row.try_get("title")
                        .map_err(|_| ServiceError::Unavailable)?
                };
                Ok(WorkspaceEntry {
                    id: format!("{}:{id}", if native { "q" } else { "n" }),
                    kind,
                    status,
                    source: row
                        .try_get("source")
                        .map_err(|_| ServiceError::Unavailable)?,
                    title,
                    message,
                    session_id: row
                        .try_get("session_id")
                        .map_err(|_| ServiceError::Unavailable)?,
                    created_at_millis: row
                        .try_get("created_at_millis")
                        .map_err(|_| ServiceError::Unavailable)?,
                    read_at_millis: row
                        .try_get("read_at_millis")
                        .map_err(|_| ServiceError::Unavailable)?,
                })
            })
            .collect::<Result<Vec<_>, ServiceError>>()?;
        let next_before = if more {
            items.last().map(|entry| entry.id.clone())
        } else {
            None
        };
        Ok(WorkspacePage { items, next_before })
    }
}
