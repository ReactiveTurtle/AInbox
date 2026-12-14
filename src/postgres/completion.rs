use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::{
    inbox::{Consumer, NotificationDraft},
    service::ServiceError,
    session_completion::SessionObservation,
};

use super::PostgresInbox;

pub(super) fn completion_external_id(origin: &str, session: &str, idle: &str) -> Result<String, ServiceError> {
    let identity = serde_json::to_vec(&(origin, session, idle)).map_err(|_| ServiceError::Unavailable)?;
    let digest: String = Sha256::digest(identity).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("opencode-completion-{digest}"))
}

impl PostgresInbox {
    /// One source snapshot atomically supersedes old completions and optionally
    /// admits one new completion with its outbox. The first snapshot is a baseline.
    pub async fn reconcile_completion(
        &self,
        consumer: &Consumer,
        origin: &str,
        observation: &SessionObservation,
    ) -> Result<(), ServiceError> {
        if !consumer.can_publish {
            return Err(ServiceError::Forbidden);
        }
        if observation.revision < 0 {
            return Err(ServiceError::Invalid("Invalid source revision"));
        }
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // Same commit-order lock as ordinary publication; no lower-ID late commit.
        sqlx::query("LOCK TABLE ainbox.notifications IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let baseline = sqlx::query("INSERT INTO ainbox.opencode_observations (publisher_id,origin,session_id,revision,created_by_todograph) VALUES ($1,$2,$3,-1,FALSE) ON CONFLICT DO NOTHING RETURNING publisher_id")
            .bind(consumer.id).bind(origin).bind(&observation.session_id)
            .fetch_optional(&mut *tx).await.map_err(unavailable)?.is_some();
        let row = sqlx::query("SELECT revision,created_by_todograph FROM ainbox.opencode_observations WHERE publisher_id=$1 AND origin=$2 AND session_id=$3 FOR UPDATE")
            .bind(consumer.id).bind(origin).bind(&observation.session_id)
            .fetch_one(&mut *tx).await.map_err(unavailable)?;
        let previous: i64 = row.try_get("revision").map_err(unavailable)?;
        let was_managed: bool = row.try_get("created_by_todograph").map_err(unavailable)?;
        // Ownership is sticky. Removing metadata or renaming a session cannot turn
        // a previously confirmed TodoGraph session into a user session.
        let managed = was_managed || observation.created_by_todograph;
        if observation.revision <= previous && managed == was_managed {
            tx.commit().await.map_err(unavailable)?;
            return Ok(());
        }
        let current = if managed {
            None
        } else {
            observation.completion.as_ref()
        };
        sqlx::query("UPDATE ainbox.opencode_observations SET revision=GREATEST(revision,$4),created_by_todograph=$5 WHERE publisher_id=$1 AND origin=$2 AND session_id=$3")
            .bind(consumer.id).bind(origin).bind(&observation.session_id).bind(observation.revision).bind(managed)
            .execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("UPDATE ainbox.notifications n SET superseded_at_millis=floor(extract(epoch FROM clock_timestamp())*1000)::BIGINT WHERE publisher_id=$1 AND opencode_origin=$2 AND session_id=$3 AND superseded_at_millis IS NULL AND completion_idle_id IS DISTINCT FROM $4 AND ($5 OR NOT EXISTS(SELECT 1 FROM ainbox.telegram_screenshots s WHERE s.notification_id=n.id AND s.anchor_message_id IS NOT NULL))")
            .bind(consumer.id).bind(origin).bind(&observation.session_id).bind(current.map(|c| c.idle_message_id.as_str()))
            .bind(managed)
            .execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("UPDATE ainbox.notification_outbox o SET cancelled_at_millis=floor(extract(epoch FROM clock_timestamp())*1000)::BIGINT FROM ainbox.notifications n WHERE o.notification_id=n.id AND n.publisher_id=$1 AND n.opencode_origin=$2 AND n.session_id=$3 AND n.superseded_at_millis IS NOT NULL AND o.cancelled_at_millis IS NULL")
            .bind(consumer.id).bind(origin).bind(&observation.session_id)
            .execute(&mut *tx).await.map_err(unavailable)?;
        if let Some(completion) = current.filter(|_| !baseline && observation.revision > previous) {
            let external_id = completion_external_id(origin, &observation.session_id, &completion.idle_message_id)?;
            let draft = NotificationDraft {
                external_id,
                title: "Сессия завершена".into(),
                message: completion.text.clone(),
                session_id: Some(observation.session_id.clone()),
            }
            .validate()
            .map_err(ServiceError::Invalid)?;
            let inserted = sqlx::query("INSERT INTO ainbox.notifications (publisher_id,external_id,title,message,session_id,opencode_origin,completion_idle_id,completion_message_id) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (publisher_id,external_id) DO NOTHING RETURNING id")
                .bind(consumer.id).bind(&draft.external_id).bind(&draft.title).bind(&draft.message).bind(&draft.session_id)
                .bind(origin).bind(&completion.idle_message_id).bind(&completion.message_id)
                .fetch_optional(&mut *tx).await.map_err(unavailable)?;
            if let Some(row) = inserted {
                let id: i64 = row.try_get("id").map_err(unavailable)?;
                sqlx::query("INSERT INTO ainbox.notification_outbox (notification_id) VALUES ($1)")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(unavailable)?;
            } else {
                let row = sqlx::query("SELECT message,session_id,opencode_origin,completion_idle_id,completion_message_id FROM ainbox.notifications WHERE publisher_id=$1 AND external_id=$2")
                    .bind(consumer.id).bind(&draft.external_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
                if row.try_get::<String, _>("message").map_err(unavailable)? != draft.message
                    || row
                        .try_get::<Option<String>, _>("session_id")
                        .map_err(unavailable)?
                        != draft.session_id
                    || row
                        .try_get::<Option<String>, _>("opencode_origin")
                        .map_err(unavailable)?
                        .as_deref()
                        != Some(origin)
                    || row
                        .try_get::<Option<String>, _>("completion_idle_id")
                        .map_err(unavailable)?
                        .as_deref()
                        != Some(&completion.idle_message_id)
                    || row
                        .try_get::<Option<String>, _>("completion_message_id")
                        .map_err(unavailable)?
                        .as_deref()
                        != Some(&completion.message_id)
                {
                    return Err(ServiceError::Conflict);
                }
            }
        }
        tx.commit().await.map_err(unavailable)
    }
}

fn unavailable(_: sqlx::Error) -> ServiceError {
    ServiceError::Unavailable
}
