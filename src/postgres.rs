//! PostgreSQL adapter. All data and migration history live in AInbox's own schema.

use sqlx::{
    ConnectOptions, PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions, PgRow},
};

mod choices;
mod completion;
mod completion_replies;
mod delivery;
mod native_permissions;
mod questions;
mod screenshots;
mod screenshot_completion;
mod telegram;
mod text_requests;
mod text_telegram;
mod vk;
mod workspace;

use crate::{
    inbox::{
        Consumer, InboxEntry, InboxPage, NotificationDraft, PublishedNotification,
        SessionCompletion,
    },
    service::{InboxRepository, ServiceError, generate_token, token_hash},
};

#[derive(Clone)]
pub struct PostgresInbox {
    pool: PgPool,
}

impl PostgresInbox {
    #[cfg(test)]
    pub(crate) fn disconnected_fixture() -> Self {
        Self {
            pool: PgPoolOptions::new()
                .connect_lazy("postgresql://fixture:fixture@127.0.0.1:1/unused")
                .unwrap(),
        }
    }

    pub async fn connect(database_url: &str) -> Result<Self, ServiceError> {
        let options = database_url
            .parse::<PgConnectOptions>()
            .map_err(|_| ServiceError::Unavailable)?
            .application_name("ainbox")
            .disable_statement_logging();
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .acquire_timeout(std::time::Duration::from_secs(10))
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET search_path TO ainbox")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(options)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS ainbox")
            .execute(&pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(Self { pool })
    }

    pub async fn create_consumer(
        &self,
        name: &str,
        inbox: &str,
        can_read: bool,
        can_publish: bool,
    ) -> Result<(i64, String), ServiceError> {
        if !valid_name(name) || !valid_name(inbox) || !(can_read || can_publish) {
            return Err(ServiceError::Invalid(
                "Consumer name/inbox must be 1-120 ASCII letters, digits, underscores or hyphens; select read, publish or read-publish",
            ));
        }
        let token = generate_token()?;
        let row = sqlx::query("INSERT INTO ainbox.consumers (name,inbox,key_hash,can_read,can_publish) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (inbox,name) DO NOTHING RETURNING id")
            .bind(name).bind(inbox).bind(token_hash(&token)).bind(can_read).bind(can_publish)
            .fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)?
            .ok_or(ServiceError::Conflict)?;
        Ok((
            row.try_get("id").map_err(|_| ServiceError::Unavailable)?,
            token,
        ))
    }

    pub async fn revoke_consumer(&self, id: i64) -> Result<(), ServiceError> {
        let result = sqlx::query("UPDATE ainbox.consumers SET revoked_at_millis = COALESCE(revoked_at_millis, floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT) WHERE id=$1")
            .bind(id).execute(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound);
        }
        Ok(())
    }
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 120
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

impl InboxRepository for PostgresInbox {
    async fn publish_text(
        &self,
        c: &Consumer,
        d: NotificationDraft,
    ) -> Result<crate::text_requests::PublishedText, ServiceError> {
        self.admit_text(c, d).await
    }
    async fn text_request(
        &self,
        c: &Consumer,
        id: i64,
    ) -> Result<crate::text_requests::TextRequest, ServiceError> {
        self.read_text(c, id).await
    }
    async fn text_requests(
        &self,
        c: &Consumer,
        status: Option<crate::choices::ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<crate::text_requests::TextRequestPage, ServiceError> {
        self.read_texts(c, status, after, limit).await
    }
    async fn reply_text(
        &self,
        c: &Consumer,
        id: i64,
        d: crate::text_requests::TextReplyDraft,
    ) -> Result<crate::text_requests::TextRequest, ServiceError> {
        self.answer_text(c, id, d).await
    }
    async fn resolve_text(
        &self,
        c: &Consumer,
        id: i64,
        d: crate::text_requests::TextResolution,
    ) -> Result<crate::text_requests::TextRequest, ServiceError> {
        self.finish_text(c, id, d).await
    }
    async fn cancel_text(
        &self,
        c: &Consumer,
        id: i64,
    ) -> Result<crate::text_requests::TextRequest, ServiceError> {
        self.close_text(c, id).await
    }
    async fn publish_choice(
        &self,
        c: &Consumer,
        d: crate::choices::ChoiceDraft,
    ) -> Result<crate::choices::PublishedChoice, ServiceError> {
        self.admit_choice(c, d).await
    }
    async fn choice(
        &self,
        c: &Consumer,
        id: i64,
    ) -> Result<crate::choices::ChoiceRequest, ServiceError> {
        self.read_choice(c, id).await
    }
    async fn choices(
        &self,
        c: &Consumer,
        status: Option<crate::choices::ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<crate::choices::ChoicePage, ServiceError> {
        self.read_choices(c, status, after, limit).await
    }
    async fn reply_choice(
        &self,
        c: &Consumer,
        id: i64,
        r: crate::choices::ChoiceReplyDraft,
    ) -> Result<crate::choices::ChoiceRequest, ServiceError> {
        self.answer_choice(c, id, r).await
    }
    async fn resolve_choice(
        &self,
        c: &Consumer,
        id: i64,
        r: crate::choices::ChoiceResolution,
    ) -> Result<crate::choices::ChoiceRequest, ServiceError> {
        self.finish_choice(c, id, r).await
    }
    async fn cancel_choice(
        &self,
        c: &Consumer,
        id: i64,
    ) -> Result<crate::choices::ChoiceRequest, ServiceError> {
        self.close_choice(c, id).await
    }
    async fn health(&self) -> Result<(), ServiceError> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(())
    }

    async fn consumer(&self, hash: &[u8]) -> Result<Option<Consumer>, ServiceError> {
        let row = sqlx::query("SELECT id,name,inbox,can_read,can_publish FROM ainbox.consumers WHERE key_hash=$1 AND revoked_at_millis IS NULL")
            .bind(hash).fetch_optional(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        row.map(|row| {
            Ok(Consumer {
                id: row.try_get("id")?,
                name: row.try_get("name")?,
                inbox: row.try_get("inbox")?,
                can_read: row.try_get("can_read")?,
                can_publish: row.try_get("can_publish")?,
            })
        })
        .transpose()
        .map_err(|_: sqlx::Error| ServiceError::Unavailable)
    }

    async fn publish(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedNotification, ServiceError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let published = admit_notification(&mut transaction, consumer, &draft).await?;
        let is_choice: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM ainbox.choice_requests WHERE notification_id=$1 UNION ALL SELECT 1 FROM ainbox.text_requests WHERE notification_id=$1)",
        )
        .bind(published.entry.id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
        if is_choice {
            return Err(ServiceError::Conflict);
        }
        transaction
            .commit()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(published)
    }

    async fn list(
        &self,
        consumer: &Consumer,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<InboxPage, ServiceError> {
        let rows = sqlx::query("SELECT n.*,p.name AS source FROM ainbox.notifications n JOIN ainbox.consumers p ON p.id=n.publisher_id WHERE p.inbox=$1 AND n.id>$2 AND ($4 OR (n.superseded_at_millis IS NULL AND NOT EXISTS (SELECT 1 FROM ainbox.text_requests r WHERE r.notification_id=n.id AND r.status IN ('applied','rejected','cancelled')) AND NOT EXISTS (SELECT 1 FROM ainbox.choice_requests r WHERE r.notification_id=n.id AND r.status IN ('applied','rejected','cancelled')))) ORDER BY n.id ASC LIMIT $3")
            .bind(&consumer.inbox).bind(after).bind(limit+1).bind(include_inactive)
            .fetch_all(&self.pool).await.map_err(|_| ServiceError::Unavailable)?;
        let more = rows.len() > limit as usize;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(|row| {
                entry(
                    row,
                    row.try_get("source")
                        .map_err(|_| ServiceError::Unavailable)?,
                    row.try_get("read_at_millis")
                        .map_err(|_| ServiceError::Unavailable)?,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = more.then(|| items.last().map(|item| item.id)).flatten();
        Ok(InboxPage { items, next_after })
    }

    async fn mark_read(&self, consumer: &Consumer, id: i64) -> Result<InboxEntry, ServiceError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let was_read: Option<i64> = sqlx::query_scalar("SELECT n.read_at_millis FROM ainbox.notifications n JOIN ainbox.consumers p ON p.id=n.publisher_id WHERE n.id=$1 AND p.inbox=$2 FOR NO KEY UPDATE OF n")
            .bind(id).bind(&consumer.inbox).fetch_optional(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?
            .ok_or(ServiceError::NotFound)?;
        let row = sqlx::query("UPDATE ainbox.notifications n SET read_at_millis=COALESCE(n.read_at_millis,floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT) FROM ainbox.consumers p WHERE p.id=n.publisher_id AND n.id=$1 AND p.inbox=$2 RETURNING n.*,p.name AS source")
            .bind(id).bind(&consumer.inbox).fetch_optional(&mut *tx).await.map_err(|_| ServiceError::Unavailable)?
            .ok_or(ServiceError::NotFound)?;
        if was_read.is_none() {
            delivery::enqueue_cleanup(&mut tx, id, false).await?;
        }
        let result = entry(
            &row,
            row.try_get("source")
                .map_err(|_| ServiceError::Unavailable)?,
            row.try_get("read_at_millis")
                .map_err(|_| ServiceError::Unavailable)?,
        )?;
        tx.commit().await.map_err(|_| ServiceError::Unavailable)?;
        Ok(result)
    }
}

async fn admit_notification(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    consumer: &Consumer,
    draft: &NotificationDraft,
) -> Result<PublishedNotification, ServiceError> {
    // Identity allocation must follow commit order: otherwise a cursor could
    // skip an earlier ID whose transaction commits after the next page was read.
    // Personal-inbox writes are short; readers are not blocked by this lock.
    sqlx::query("LOCK TABLE ainbox.notifications IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut **transaction)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
    let inserted = sqlx::query("INSERT INTO ainbox.notifications (publisher_id,external_id,title,message,session_id) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (publisher_id,external_id) DO NOTHING RETURNING *")
            .bind(consumer.id).bind(&draft.external_id).bind(&draft.title).bind(&draft.message).bind(&draft.session_id)
            .fetch_optional(&mut **transaction).await.map_err(|_| ServiceError::Unavailable)?;
    let created = inserted.is_some();
    let row = match inserted {
        Some(row) => row,
        None => sqlx::query(
            "SELECT * FROM ainbox.notifications WHERE publisher_id=$1 AND external_id=$2",
        )
        .bind(consumer.id)
        .bind(&draft.external_id)
        .fetch_one(&mut **transaction)
        .await
        .map_err(|_| ServiceError::Unavailable)?,
    };
    let read_at = row
        .try_get("read_at_millis")
        .map_err(|_| ServiceError::Unavailable)?;
    let entry = entry(&row, consumer.name.clone(), read_at)?;
    if entry.title != draft.title
        || entry.message != draft.message
        || entry.session_id != draft.session_id
    {
        return Err(ServiceError::Conflict);
    }
    if created {
        sqlx::query("INSERT INTO ainbox.notification_outbox (notification_id) VALUES ($1)")
            .bind(entry.id)
            .execute(&mut **transaction)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
    }
    Ok(PublishedNotification { entry, created })
}

fn entry(
    row: &PgRow,
    source: String,
    read_at_millis: Option<i64>,
) -> Result<InboxEntry, ServiceError> {
    let map = || -> Result<InboxEntry, sqlx::Error> {
        Ok(InboxEntry {
            id: row.try_get("id")?,
            source,
            external_id: row.try_get("external_id")?,
            title: row.try_get("title")?,
            message: row.try_get("message")?,
            session_id: row.try_get("session_id")?,
            created_at_millis: row.try_get("created_at_millis")?,
            read_at_millis,
            superseded_at_millis: row.try_get("superseded_at_millis")?,
            completion: match (
                row.try_get::<Option<String>, _>("completion_idle_id")?,
                row.try_get::<Option<String>, _>("completion_message_id")?,
            ) {
                (Some(idle_message_id), Some(message_id)) => Some(SessionCompletion {
                    idle_message_id,
                    message_id,
                }),
                (None, None) => None,
                _ => {
                    return Err(sqlx::Error::ColumnNotFound(
                        "incomplete completion identity".into(),
                    ));
                }
            },
        })
    };
    map().map_err(|_| ServiceError::Unavailable)
}
