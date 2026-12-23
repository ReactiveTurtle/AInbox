use super::{SqliteInbox, inbox::admit_notification, unavailable};
use crate::{
    choices::*,
    inbox::Consumer,
    service::{ServiceError, admin::now},
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

const SELECT: &str = "SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM choice_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id=?2";

impl SqliteInbox {
    pub(super) async fn admit_choice(
        &self,
        consumer: &Consumer,
        draft: ChoiceDraft,
    ) -> Result<PublishedChoice, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            let notification = admit_notification(&tx, &consumer, &draft.notification())?;
            if notification.created {
                tx.execute(
                    "INSERT INTO choice_requests(notification_id,options) VALUES(?1,?2)",
                    params![
                        notification.entry.id,
                        serde_json::to_string(&draft.options)
                            .map_err(|_| ServiceError::Unavailable)?
                    ],
                )
                .map_err(unavailable)?;
            }
            let request = match locked(&tx, &consumer, notification.entry.id) {
                Err(ServiceError::NotFound) => return Err(ServiceError::Conflict),
                result => result?,
            };
            if request.options != draft.options {
                return Err(ServiceError::Conflict);
            }
            tx.commit().map_err(unavailable)?;
            Ok(PublishedChoice {
                request,
                created: notification.created,
            })
        })
        .await
    }

    pub(super) async fn read_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| locked(connection, &consumer, id))
            .await
    }

    pub(super) async fn read_choices(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<ChoicePage, ServiceError> {
        let owner = consumer.id;
        self.call(move |connection| {
            let mut statement = connection.prepare("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM choice_requests r JOIN notifications n ON n.id=r.notification_id WHERE n.publisher_id=?1 AND n.id>?2 AND (?3 IS NULL OR r.status=?3) ORDER BY n.id LIMIT ?4").map_err(unavailable)?;
            let mut items = statement.query_map(params![owner, after, status.map(ChoiceStatus::text), limit+1], decode).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)?;
            let next_after = if items.len() > limit as usize {
                items.truncate(limit as usize);
                items.last().map(|item| item.id)
            } else { None };
            Ok(ChoicePage { items, next_after })
        }).await
    }

    pub(super) async fn answer_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        reply: ChoiceReplyDraft,
    ) -> Result<ChoiceRequest, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let current = locked(&tx, &consumer, id)?;
            if current.status == ChoiceStatus::Cancelled { return Err(ServiceError::ChoiceConflict); }
            if let Some(saved) = &current.reply {
                if saved.option_id == reply.option_id && saved.comment == reply.comment && saved.channel == "consumerApi" { return Ok(current); }
                return Err(ServiceError::ChoiceConflict);
            }
            if current.status != ChoiceStatus::Pending { return Err(ServiceError::ChoiceConflict); }
            if !current.options.iter().any(|option| option.id == reply.option_id) {
                return Err(ServiceError::Invalid("Unknown optionId for this request"));
            }
            tx.execute("UPDATE choice_requests SET status='answered',selected_option_id=?2,reply_comment=?3,replied_at_millis=?4,reply_channel='consumerApi' WHERE notification_id=?1", params![id, reply.option_id, reply.comment, now()]).map_err(unavailable)?;
            let result = locked(&tx, &consumer, id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }

    pub(super) async fn finish_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        resolution: ChoiceResolution,
    ) -> Result<ChoiceRequest, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let current = locked(&tx, &consumer, id)?;
            if current.reply.as_ref().map(|reply| reply.option_id.as_str()) != Some(resolution.option_id.as_str()) { return Err(ServiceError::ChoiceConflict); }
            let status = resolution.outcome.status();
            if current.status == status && current.resolution_message == resolution.message { return Ok(current); }
            if current.status != ChoiceStatus::Answered { return Err(ServiceError::ChoiceConflict); }
            tx.execute("UPDATE choice_requests SET status=?2,resolved_at_millis=?3,resolution_message=?4 WHERE notification_id=?1", params![id, status.text(), now(), resolution.message]).map_err(unavailable)?;
            let result = locked(&tx, &consumer, id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }

    pub(super) async fn close_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let current = locked(&tx, &consumer, id)?;
            if current.status == ChoiceStatus::Cancelled { return Ok(current); }
            if !matches!(current.status, ChoiceStatus::Pending | ChoiceStatus::Answered) { return Err(ServiceError::ChoiceConflict); }
            tx.execute("UPDATE choice_requests SET status='cancelled',resolved_at_millis=?2 WHERE notification_id=?1", params![id, now()]).map_err(unavailable)?;
            let result = locked(&tx, &consumer, id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }
}

fn locked(
    connection: &Connection,
    consumer: &Consumer,
    id: i64,
) -> Result<ChoiceRequest, ServiceError> {
    connection
        .query_row(SELECT, params![consumer.id, id], decode)
        .optional()
        .map_err(unavailable)?
        .ok_or(ServiceError::NotFound)
}

fn decode(row: &Row<'_>) -> rusqlite::Result<ChoiceRequest> {
    let status = match row.get::<_, String>("status")?.as_str() {
        "pending" => ChoiceStatus::Pending,
        "answered" => ChoiceStatus::Answered,
        "applied" => ChoiceStatus::Applied,
        "rejected" => ChoiceStatus::Rejected,
        "cancelled" => ChoiceStatus::Cancelled,
        _ => {
            return Err(rusqlite::Error::InvalidColumnName(
                "invalid choice state".into(),
            ));
        }
    };
    let selected: Option<String> = row.get("selected_option_id")?;
    let options: String = row.get("options")?;
    Ok(ChoiceRequest {
        id: row.get("id")?,
        external_id: row.get("external_id")?,
        title: row.get("title")?,
        message: row.get("message")?,
        session_id: row.get("session_id")?,
        created_at_millis: row.get("created_at_millis")?,
        options: serde_json::from_str(&options).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                row.as_ref().column_index("options").unwrap_or(0),
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        status,
        reply: selected
            .map(|option_id| {
                Ok::<_, rusqlite::Error>(ChoiceReply {
                    option_id,
                    comment: row.get("reply_comment")?,
                    replied_at_millis: row.get("replied_at_millis")?,
                    channel: row.get("reply_channel")?,
                })
            })
            .transpose()?,
        resolved_at_millis: row.get("resolved_at_millis")?,
        resolution_message: row.get("resolution_message")?,
    })
}
