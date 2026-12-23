use super::{
    SqliteInbox,
    inbox::{admit_notification, enqueue_cleanup},
    unavailable,
};
use crate::{
    choices::ChoiceStatus,
    inbox::{Consumer, NotificationDraft},
    service::{ServiceError, admin::now},
    text_requests::*,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

const SELECT: &str = "SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM text_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id=?2";

impl SqliteInbox {
    pub(super) async fn admit_text(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedText, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            let notification = admit_notification(&tx, &consumer, &draft)?;
            if notification.created {
                tx.execute(
                    "INSERT INTO text_requests(notification_id) VALUES(?1)",
                    [notification.entry.id],
                )
                .map_err(unavailable)?;
            }
            let request = match locked(&tx, consumer.id, notification.entry.id) {
                Err(ServiceError::NotFound) => return Err(ServiceError::Conflict),
                result => result?,
            };
            tx.commit().map_err(unavailable)?;
            Ok(PublishedText {
                request,
                created: notification.created,
            })
        })
        .await
    }

    pub(super) async fn read_text(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        let owner = consumer.id;
        self.call(move |connection| locked(connection, owner, id))
            .await
    }

    pub(super) async fn read_texts(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<TextRequestPage, ServiceError> {
        let owner = consumer.id;
        self.call(move |connection| {
            let mut statement = connection.prepare("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM text_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id>?2 AND (?3 IS NULL OR r.status=?3) ORDER BY n.id LIMIT ?4").map_err(unavailable)?;
            let mut items = statement.query_map(params![owner, after, status.map(ChoiceStatus::text), limit+1], decode).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)?;
            let next_after = if items.len() > limit as usize {
                items.truncate(limit as usize);
                items.last().map(|item| item.id)
            } else { None };
            Ok(TextRequestPage { items, next_after })
        }).await
    }

    pub(super) async fn answer_text(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: TextReplyDraft,
    ) -> Result<TextRequest, ServiceError> {
        let owner = consumer.id;
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let current = locked(&tx, owner, id)?;
            if current.status == ChoiceStatus::Cancelled { return Err(ServiceError::ChoiceConflict); }
            if let Some(reply) = &current.reply {
                if reply.text == draft.text && reply.channel == "consumerApi" { return Ok(current); }
                return Err(ServiceError::ChoiceConflict);
            }
            if current.status != ChoiceStatus::Pending { return Err(ServiceError::ChoiceConflict); }
            tx.execute("UPDATE text_requests SET status='answered',reply_text=?2,replied_at_millis=?3,reply_channel='consumerApi' WHERE notification_id=?1", params![id, draft.text, now()]).map_err(unavailable)?;
            enqueue_cleanup(&tx, id, true)?;
            let result = locked(&tx, owner, id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }

    pub(super) async fn finish_text(
        &self,
        consumer: &Consumer,
        id: i64,
        draft: TextResolution,
    ) -> Result<TextRequest, ServiceError> {
        let owner = consumer.id;
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let current = locked(&tx, owner, id)?;
            if current.status == draft.outcome.status() && current.resolution_message == draft.message { return Ok(current); }
            if current.status != ChoiceStatus::Answered { return Err(ServiceError::ChoiceConflict); }
            tx.execute("UPDATE text_requests SET status=?2,resolved_at_millis=?3,resolution_message=?4 WHERE notification_id=?1", params![id, draft.outcome.status().text(), now(), draft.message]).map_err(unavailable)?;
            let result = locked(&tx, owner, id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }

    pub(super) async fn close_text(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<TextRequest, ServiceError> {
        let owner = consumer.id;
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let current = locked(&tx, owner, id)?;
            if current.status == ChoiceStatus::Cancelled { return Ok(current); }
            if !matches!(current.status, ChoiceStatus::Pending | ChoiceStatus::Answered) { return Err(ServiceError::ChoiceConflict); }
            tx.execute("UPDATE text_requests SET status='cancelled',resolved_at_millis=?2 WHERE notification_id=?1", params![id, now()]).map_err(unavailable)?;
            let result = locked(&tx, owner, id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }
}

fn locked(connection: &Connection, owner: i64, id: i64) -> Result<TextRequest, ServiceError> {
    connection
        .query_row(SELECT, params![owner, id], decode)
        .optional()
        .map_err(unavailable)?
        .ok_or(ServiceError::NotFound)
}

fn decode(row: &Row<'_>) -> rusqlite::Result<TextRequest> {
    let status = match row.get::<_, String>("status")?.as_str() {
        "pending" => ChoiceStatus::Pending,
        "answered" => ChoiceStatus::Answered,
        "applied" => ChoiceStatus::Applied,
        "rejected" => ChoiceStatus::Rejected,
        "cancelled" => ChoiceStatus::Cancelled,
        _ => {
            return Err(rusqlite::Error::InvalidColumnName(
                "invalid request status".into(),
            ));
        }
    };
    let text: Option<String> = row.get("reply_text")?;
    Ok(TextRequest {
        id: row.get("id")?,
        external_id: row.get("external_id")?,
        title: row.get("title")?,
        message: row.get("message")?,
        session_id: row.get("session_id")?,
        created_at_millis: row.get("created_at_millis")?,
        status,
        reply: text
            .map(|text| {
                Ok::<_, rusqlite::Error>(TextReply {
                    text,
                    replied_at_millis: row.get("replied_at_millis")?,
                    channel: row.get("reply_channel")?,
                })
            })
            .transpose()?,
        resolved_at_millis: row.get("resolved_at_millis")?,
        resolution_message: row.get("resolution_message")?,
    })
}
