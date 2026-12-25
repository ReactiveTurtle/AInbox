use super::{SqliteInbox, inbox::enqueue_cleanup, unavailable};
use crate::integrations::{events::SourceReference, questions::Question};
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
                "SELECT n.id,n.title,n.message,n.session_id,n.completion_message_id,n.created_at_millis,n.read_at_millis,p.name AS source,p.id AS source_id,
                    i.source_ref,i.session_title,i.question,
                    CASE WHEN i.question IS NOT NULL THEN 'form'
                         WHEN t.notification_id IS NOT NULL THEN 'text'
                         WHEN c.notification_id IS NOT NULL THEN 'choice'
                         WHEN i.completion=1 OR n.completion_message_id IS NOT NULL THEN 'completion'
                         ELSE 'notification' END AS kind,
                    CASE WHEN n.superseded_at_millis IS NOT NULL THEN 'closed'
                          WHEN i.question IS NOT NULL THEN 'pending'
                         ELSE COALESCE(t.status,c.status,
                             CASE WHEN n.read_at_millis IS NULL THEN 'unread' ELSE 'read' END)
                         END AS status
                 FROM notifications n JOIN consumers p ON p.id=n.publisher_id
                  LEFT JOIN integration_items i ON i.notification_id=n.id
                 LEFT JOIN text_requests t ON t.notification_id=n.id
                 LEFT JOIN choice_requests c ON c.notification_id=n.id
                 WHERE (?1 > 0 OR n.id < ?2)
                    AND (?3 OR (n.read_at_millis IS NULL AND n.superseded_at_millis IS NULL
                       AND COALESCE(t.status,c.status,'pending') IN ('pending','answered')))
                 ORDER BY n.id DESC LIMIT ?4",
            ).map_err(unavailable)?;
            let mut items = statement
                .query_map(params![bucket, before, history, limit + 1], |row| {
                    let source:Option<SourceReference>=decode_json(row,"source_ref")?;
                    let question:Option<Question>=decode_json(row,"question")?;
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
                        source_id: Some(row.get("source_id")?),
                        session_title: row.get("session_title")?,
                        project_id: source.as_ref().and_then(|reference|reference.project_id.clone()),
                        execution_id: source.as_ref().and_then(|reference|reference.execution_id.clone()),
                        message_id: source.as_ref().and_then(|reference|reference.message_id.clone()).or(row.get("completion_message_id")?),
                        request_id: source.and_then(|reference|reference.request_id),
                        question_fields: question.map_or_else(Vec::new,|question|question.fields.into_iter().map(Into::into).collect()),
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

fn decode_json<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    column: &str,
) -> rusqlite::Result<Option<T>> {
    row.get::<_, Option<String>>(column)?
        .map(|value| {
            serde_json::from_str(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    row.as_ref().column_index(column).unwrap_or(0),
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
}
