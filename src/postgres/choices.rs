use super::{PostgresInbox, admit_notification};
use crate::{choices::*, inbox::Consumer, service::ServiceError};
use sqlx::{Postgres, Row, Transaction, postgres::PgRow};

impl PostgresInbox {
    pub(super) async fn admit_choice(
        &self,
        consumer: &Consumer,
        draft: ChoiceDraft,
    ) -> Result<PublishedChoice, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let notification = admit_notification(&mut tx, consumer, &draft.notification()).await?;
        if notification.created {
            sqlx::query(
                "INSERT INTO ainbox.choice_requests(notification_id,options) VALUES($1,$2)",
            )
            .bind(notification.entry.id)
            .bind(serde_json::to_string(&draft.options).map_err(|_| ServiceError::Unavailable)?)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        }
        let request = match locked(&mut tx, consumer, notification.entry.id).await {
            Err(ServiceError::NotFound) => return Err(ServiceError::Conflict), // Never promote an ordinary notification.
            result => result?,
        };
        if request.options != draft.options {
            return Err(ServiceError::Conflict);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(PublishedChoice {
            request,
            created: notification.created,
        })
    }
    pub(super) async fn read_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        let row = sqlx::query("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM ainbox.choice_requests r JOIN ainbox.notifications n ON n.id=r.notification_id WHERE n.publisher_id=$1 AND n.id=$2")
            .bind(consumer.id)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(unavailable)?
            .ok_or(ServiceError::NotFound)?;
        decode(&row)
    }
    pub(super) async fn read_choices(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<ChoicePage, ServiceError> {
        let rows = sqlx::query("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM ainbox.choice_requests r JOIN ainbox.notifications n ON n.id=r.notification_id WHERE n.publisher_id=$1 AND n.id>$2 AND ($3::TEXT IS NULL OR r.status=$3) ORDER BY n.id LIMIT $4")
            .bind(consumer.id).bind(after).bind(status.map(ChoiceStatus::text)).bind(limit+1)
            .fetch_all(&self.pool).await.map_err(unavailable)?;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if rows.len() > limit as usize {
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(ChoicePage { items, next_after })
    }
    pub(super) async fn answer_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        reply: ChoiceReplyDraft,
    ) -> Result<ChoiceRequest, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let current = locked(&mut tx, consumer, id).await?;
        if current.status == ChoiceStatus::Cancelled {
            return Err(ServiceError::ChoiceConflict);
        }
        if let Some(saved) = &current.reply {
            if saved.option_id == reply.option_id
                && saved.comment == reply.comment
                && saved.channel == "consumerApi"
            {
                return Ok(current);
            }
            return Err(ServiceError::ChoiceConflict);
        }
        if current.status != ChoiceStatus::Pending {
            return Err(ServiceError::ChoiceConflict);
        }
        if !current
            .options
            .iter()
            .any(|option| option.id == reply.option_id)
        {
            return Err(ServiceError::Invalid("Unknown optionId for this request"));
        }
        sqlx::query("UPDATE ainbox.choice_requests SET status='answered',selected_option_id=$2,reply_comment=$3,replied_at_millis=floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT,reply_channel='consumerApi' WHERE notification_id=$1")
            .bind(id).bind(&reply.option_id).bind(&reply.comment).execute(&mut *tx).await.map_err(unavailable)?;
        let result = locked(&mut tx, consumer, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
    pub(super) async fn finish_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        resolution: ChoiceResolution,
    ) -> Result<ChoiceRequest, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let current = locked(&mut tx, consumer, id).await?;
        if current.reply.as_ref().map(|reply| reply.option_id.as_str())
            != Some(resolution.option_id.as_str())
        {
            return Err(ServiceError::ChoiceConflict);
        }
        let status = resolution.outcome.status();
        if current.status == status && current.resolution_message == resolution.message {
            return Ok(current);
        }
        if current.status != ChoiceStatus::Answered {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query("UPDATE ainbox.choice_requests SET status=$2,resolved_at_millis=floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT,resolution_message=$3 WHERE notification_id=$1")
            .bind(id).bind(status.text()).bind(&resolution.message).execute(&mut *tx).await.map_err(unavailable)?;
        let result = locked(&mut tx, consumer, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
    pub(super) async fn close_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let current = locked(&mut tx, consumer, id).await?;
        if current.status == ChoiceStatus::Cancelled {
            return Ok(current);
        }
        if !matches!(
            current.status,
            ChoiceStatus::Pending | ChoiceStatus::Answered
        ) {
            return Err(ServiceError::ChoiceConflict);
        }
        sqlx::query("UPDATE ainbox.choice_requests SET status='cancelled',resolved_at_millis=floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT WHERE notification_id=$1")
            .bind(id).execute(&mut *tx).await.map_err(unavailable)?;
        let result = locked(&mut tx, consumer, id).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}

async fn locked(
    tx: &mut Transaction<'_, Postgres>,
    consumer: &Consumer,
    id: i64,
) -> Result<ChoiceRequest, ServiceError> {
    let row = sqlx::query("SELECT n.id,n.external_id,n.title,n.message,n.session_id,n.created_at_millis,r.* FROM ainbox.choice_requests r JOIN ainbox.notifications n ON n.id=r.notification_id WHERE n.publisher_id=$1 AND n.id=$2 FOR UPDATE OF r")
    .bind(consumer.id)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(unavailable)?
    .ok_or(ServiceError::NotFound)?;
    decode(&row)
}
fn decode(row: &PgRow) -> Result<ChoiceRequest, ServiceError> {
    let read = || -> Result<ChoiceRequest, sqlx::Error> {
        let status: String = row.try_get("status")?;
        let status = match status.as_str() {
            "pending" => ChoiceStatus::Pending,
            "answered" => ChoiceStatus::Answered,
            "applied" => ChoiceStatus::Applied,
            "rejected" => ChoiceStatus::Rejected,
            "cancelled" => ChoiceStatus::Cancelled,
            _ => return Err(sqlx::Error::ColumnNotFound("invalid choice state".into())),
        };
        let selected: Option<String> = row.try_get("selected_option_id")?;
        let options: String = row.try_get("options")?;
        Ok(ChoiceRequest {
            id: row.try_get("id")?,
            external_id: row.try_get("external_id")?,
            title: row.try_get("title")?,
            message: row.try_get("message")?,
            session_id: row.try_get("session_id")?,
            created_at_millis: row.try_get("created_at_millis")?,
            options: serde_json::from_str(&options)
                .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
            status,
            reply: selected
                .map(|option_id| {
                    Ok::<_, sqlx::Error>(ChoiceReply {
                        option_id,
                        comment: row.try_get("reply_comment")?,
                        replied_at_millis: row.try_get("replied_at_millis")?,
                        channel: row.try_get("reply_channel")?,
                    })
                })
                .transpose()?,
            resolved_at_millis: row.try_get("resolved_at_millis")?,
            resolution_message: row.try_get("resolution_message")?,
        })
    };
    read().map_err(unavailable)
}
fn unavailable(_: sqlx::Error) -> ServiceError {
    ServiceError::Unavailable
}
