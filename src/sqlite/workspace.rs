use super::{SqliteInbox, inbox::enqueue_cleanup, unavailable};
use crate::service::{
    ServiceError,
    admin::now,
    workspace::{
        WorkspaceEntry, WorkspacePage, WorkspaceQuery, WorkspaceReadReceipt, WorkspaceRepository,
    },
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl WorkspaceRepository for SqliteInbox {
    async fn workspace_mark_read(&self, id: i64) -> Result<WorkspaceReadReceipt, ServiceError> {
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            let previous: Option<i64> = tx
                .query_row(
                    "SELECT read_at_millis FROM notifications WHERE id=?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(unavailable)?
                .ok_or(ServiceError::NotFound)?;
            let read_at_millis = match previous {
                Some(timestamp) => timestamp,
                None => {
                    let timestamp = now();
                    tx.execute(
                        "UPDATE notifications SET read_at_millis=?2 WHERE id=?1",
                        params![id, timestamp],
                    )
                    .map_err(unavailable)?;
                    enqueue_cleanup(&tx, id, false)?;
                    timestamp
                }
            };
            tx.commit().map_err(unavailable)?;
            Ok(WorkspaceReadReceipt {
                id: format!("n:{id}"),
                read_at_millis,
            })
        })
        .await
    }

    async fn workspace(&self, query: &WorkspaceQuery) -> Result<WorkspacePage, ServiceError> {
        let (bucket, before, limit) = query.bounds()?;
        let history = query.history;
        self.call(move |connection| {
            // SQLite owns notifications/requests, but no legacy native interactions.
            // Keep the existing n: cursor space and do not invent native questions.
            let mut statement = connection.prepare(
                "SELECT n.id,n.title,n.message,n.session_id,n.created_at_millis,n.read_at_millis,p.name AS source,
                    CASE WHEN t.notification_id IS NOT NULL THEN 'text'
                         WHEN c.notification_id IS NOT NULL THEN 'choice'
                         WHEN n.completion_message_id IS NOT NULL THEN 'completion'
                         ELSE 'notification' END AS kind,
                    CASE WHEN n.superseded_at_millis IS NOT NULL THEN 'closed'
                         ELSE COALESCE(t.status,c.status,
                             CASE WHEN n.read_at_millis IS NULL THEN 'unread' ELSE 'read' END)
                         END AS status
                 FROM notifications n JOIN consumers p ON p.id=n.publisher_id
                 LEFT JOIN text_requests t ON t.notification_id=n.id
                 LEFT JOIN choice_requests c ON c.notification_id=n.id
                 WHERE (?1 > 0 OR n.id < ?2)
                   AND (?3 OR (n.superseded_at_millis IS NULL
                       AND COALESCE(t.status,c.status,'pending') IN ('pending','answered')))
                 ORDER BY n.id DESC LIMIT ?4",
            ).map_err(unavailable)?;
            let mut items = statement
                .query_map(params![bucket, before, history, limit + 1], |row| {
                    Ok(WorkspaceEntry {
                        id: format!("n:{}", row.get::<_, i64>("id")?),
                        kind: row.get("kind")?,
                        status: row.get("status")?,
                        source: row.get("source")?,
                        title: row.get("title")?,
                        message: row.get("message")?,
                        session_id: row.get("session_id")?,
                        created_at_millis: row.get("created_at_millis")?,
                        read_at_millis: row.get("read_at_millis")?,
                    })
                })
                .map_err(unavailable)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(unavailable)?;
            let next_before = if items.len() > limit as usize {
                items.truncate(limit as usize);
                items.last().map(|item| item.id.clone())
            } else {
                None
            };
            Ok(WorkspacePage { items, next_before })
        })
        .await
    }
}
