use std::collections::{BTreeMap, HashSet};

use sqlx::{Row, Sqlite, Transaction, sqlite::SqliteRow};

use super::{SqliteInbox, inbox::enqueue_cleanup, unavailable};
use crate::{
    consumers::{
        ConsumerInboxEntry, ConsumerInboxPage, ConsumerItemState, CreatedInboxClient,
        GrantableInbox, InboxClient, InboxClientInfo, InboxGrant, InboxSource,
    },
    inbox::single_line,
    integrations::events::SourceReference,
    service::{
        ServiceError, admin::now, consumer_admin::ConsumerAdminRepository,
        consumers::ConsumerRepository, generate_token, token_hash,
    },
};

impl SqliteInbox {
    /// Privileged internal owner operation. No public consumer/source route invokes it.
    pub async fn admin_create_inbox_client(
        &self,
        name: &str,
        grants: &[InboxGrant],
    ) -> Result<CreatedInboxClient, ServiceError> {
        self.create_inbox_client_admission(None, name, grants).await
    }

    async fn create_inbox_client_admission(
        &self,
        request_id: Option<&str>,
        name: &str,
        grants: &[InboxGrant],
    ) -> Result<CreatedInboxClient, ServiceError> {
        if request_id.is_some_and(|id| !crate::consumers::valid_creation_id(id)) {
            return Err(ServiceError::Invalid(
                "Idempotency-Key must be one canonical lowercase UUIDv4",
            ));
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        if let Some(request_id) = request_id {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM inbox_client_creations WHERE request_id=?1)",
            )
            .bind(request_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
            if exists {
                return Err(ServiceError::Conflict);
            }
        }
        let name = name.trim();
        if !single_line(name, 120) {
            return Err(ServiceError::Invalid(
                "Client name must contain 1-120 characters without controls",
            ));
        }
        validate_grants(grants)?;
        verify_inboxes(&mut tx, grants).await?;
        // Never generate/recover a secret on an admitted repeat.
        let token = generate_token()?;
        let id: i64 = sqlx::query_scalar(include_str!("insert_inbox_client.sql"))
            .bind(name)
            .bind(token_hash(&token))
            .bind(now())
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
        if let Some(request_id) = request_id {
            let admitted: Option<i64> =
                sqlx::query_scalar(include_str!("admit_inbox_client_creation.sql"))
                    .bind(request_id)
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(unavailable)?;
            if admitted.is_none() {
                return Err(ServiceError::Conflict);
            }
        }
        insert_grants(&mut tx, id, grants).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(CreatedInboxClient { id, token })
    }

    /// Privileged internal owner operation. Empty grants removes access without deleting history.
    pub async fn admin_replace_inbox_grants(
        &self,
        id: i64,
        grants: &[InboxGrant],
    ) -> Result<(), ServiceError> {
        validate_grants(grants)?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        active_client(&mut tx, id).await?;
        verify_inboxes(&mut tx, grants).await?;
        sqlx::query("DELETE FROM inbox_client_grants WHERE client_id=?1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        insert_grants(&mut tx, id, grants).await?;
        tx.commit().await.map_err(unavailable)
    }

    pub async fn admin_revoke_inbox_client(&self, id: i64) -> Result<(), ServiceError> {
        let changed = sqlx::query(
            "UPDATE inbox_clients SET revoked_at_millis=COALESCE(revoked_at_millis,?2) WHERE id=?1",
        )
        .bind(id)
        .bind(now())
        .execute(&self.pool)
        .await
        .map_err(unavailable)?;
        if changed.rows_affected() == 0 {
            return Err(ServiceError::NotFound);
        }
        Ok(())
    }
}

impl ConsumerAdminRepository for SqliteInbox {
    async fn list_inbox_clients(&self) -> Result<Vec<InboxClientInfo>, ServiceError> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let rows = sqlx::query(
            "SELECT id,name,created_at_millis,revoked_at_millis FROM inbox_clients ORDER BY id",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(unavailable)?;
        let grants = sqlx::query("SELECT client_id,inbox,can_mark_read FROM inbox_client_grants ORDER BY client_id,inbox")
            .fetch_all(&mut *tx).await.map_err(unavailable)?;
        let mut by_client: BTreeMap<i64, Vec<InboxGrant>> = BTreeMap::new();
        for row in grants {
            by_client
                .entry(row.try_get("client_id").map_err(unavailable)?)
                .or_default()
                .push(InboxGrant {
                    inbox: row.try_get("inbox").map_err(unavailable)?,
                    can_mark_read: row.try_get("can_mark_read").map_err(unavailable)?,
                });
        }
        let mut result = Vec::new();
        for row in rows {
            let id = row.try_get("id").map_err(unavailable)?;
            result.push(InboxClientInfo {
                id,
                name: row.try_get("name").map_err(unavailable)?,
                created_at_millis: row.try_get("created_at_millis").map_err(unavailable)?,
                revoked_at_millis: row.try_get("revoked_at_millis").map_err(unavailable)?,
                grants: by_client.remove(&id).unwrap_or_default(),
            });
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
    async fn grantable_inboxes(&self) -> Result<Vec<GrantableInbox>, ServiceError> {
        let rows = sqlx::query("SELECT id,name,inbox FROM consumers ORDER BY inbox,id")
            .fetch_all(&self.pool)
            .await
            .map_err(unavailable)?;
        let mut inboxes: BTreeMap<String, Vec<InboxSource>> = BTreeMap::new();
        for row in rows {
            inboxes
                .entry(row.try_get("inbox").map_err(unavailable)?)
                .or_default()
                .push(InboxSource {
                    id: row.try_get("id").map_err(unavailable)?,
                    name: row.try_get("name").map_err(unavailable)?,
                });
        }
        Ok(inboxes
            .into_iter()
            .map(|(inbox, sources)| GrantableInbox { inbox, sources })
            .collect())
    }
    async fn create_inbox_client(
        &self,
        request_id: &str,
        name: &str,
        grants: &[InboxGrant],
    ) -> Result<CreatedInboxClient, ServiceError> {
        self.create_inbox_client_admission(Some(request_id), name, grants)
            .await
    }
    async fn replace_inbox_grants(
        &self,
        id: i64,
        grants: &[InboxGrant],
    ) -> Result<(), ServiceError> {
        // A revoked client is an owner conflict, not an expired browser session.
        self.admin_replace_inbox_grants(id, grants)
            .await
            .map_err(|error| match error {
                ServiceError::Unauthorized => ServiceError::Conflict,
                error => error,
            })
    }
    async fn revoke_inbox_client(&self, id: i64) -> Result<(), ServiceError> {
        self.admin_revoke_inbox_client(id).await
    }
}

impl ConsumerRepository for SqliteInbox {
    async fn inbox_client(&self, hash: &[u8]) -> Result<Option<InboxClient>, ServiceError> {
        let id: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM inbox_clients WHERE key_hash=?1 AND revoked_at_millis IS NULL",
        )
        .bind(hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(id.map(|id| InboxClient { id }))
    }

    async fn consumer_inbox(
        &self,
        client: &InboxClient,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<ConsumerInboxPage, ServiceError> {
        // All reads share one snapshot; a concurrent revoke applies to the next request.
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        active_client(&mut tx, client.id).await?;
        let granted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM inbox_client_grants WHERE client_id=?1)",
        )
        .bind(client.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        if !granted {
            return Err(ServiceError::Forbidden);
        }
        let mut items =
            entries(&mut tx, client.id, after, limit + 1, include_inactive, None).await?;
        let next_after = if items.len() > limit as usize {
            items.truncate(limit as usize);
            items.last().map(|item| item.id)
        } else {
            None
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(ConsumerInboxPage { items, next_after })
    }

    async fn consumer_mark_read(
        &self,
        client: &InboxClient,
        id: i64,
    ) -> Result<ConsumerInboxEntry, ServiceError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        active_client(&mut tx, client.id).await?;
        let current = entries(&mut tx, client.id, 0, 1, true, Some(id))
            .await?
            .pop()
            .ok_or(ServiceError::NotFound)?;
        if !current.can_mark_read {
            return Err(ServiceError::Forbidden);
        }
        if current.read_at_millis.is_none() {
            sqlx::query("UPDATE notifications SET read_at_millis=?2 WHERE id=?1")
                .bind(id)
                .bind(now())
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
            enqueue_cleanup(&mut tx, id, false).await?;
        }
        let result = entries(&mut tx, client.id, 0, 1, true, Some(id))
            .await?
            .pop()
            .ok_or(ServiceError::NotFound)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}

fn validate_grants(grants: &[InboxGrant]) -> Result<(), ServiceError> {
    let mut seen = HashSet::new();
    if grants.iter().any(|grant| {
        grant.inbox.trim().is_empty()
            || !single_line(&grant.inbox, 120)
            || !seen.insert(&grant.inbox)
    }) {
        return Err(ServiceError::Invalid(
            "Inbox grants must be unique exact nonblank 1-120 character names without controls",
        ));
    }
    Ok(())
}

async fn verify_inboxes(
    tx: &mut Transaction<'_, Sqlite>,
    grants: &[InboxGrant],
) -> Result<(), ServiceError> {
    for grant in grants {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM consumers WHERE inbox=?1)")
                .bind(&grant.inbox)
                .fetch_one(&mut **tx)
                .await
                .map_err(unavailable)?;
        if !exists {
            return Err(ServiceError::NotFound);
        }
    }
    Ok(())
}

async fn insert_grants(
    tx: &mut Transaction<'_, Sqlite>,
    id: i64,
    grants: &[InboxGrant],
) -> Result<(), ServiceError> {
    for grant in grants {
        sqlx::query(
            "INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(?1,?2,?3)",
        )
        .bind(id)
        .bind(&grant.inbox)
        .bind(grant.can_mark_read)
        .execute(&mut **tx)
        .await
        .map_err(unavailable)?;
    }
    Ok(())
}

async fn active_client(tx: &mut Transaction<'_, Sqlite>, id: i64) -> Result<(), ServiceError> {
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM inbox_clients WHERE id=?1 AND revoked_at_millis IS NULL)",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await
    .map_err(unavailable)?;
    if active {
        Ok(())
    } else {
        Err(ServiceError::Unauthorized)
    }
}

async fn entries(
    tx: &mut Transaction<'_, Sqlite>,
    client: i64,
    after: i64,
    limit: i64,
    include_inactive: bool,
    id: Option<i64>,
) -> Result<Vec<ConsumerInboxEntry>, ServiceError> {
    // The fixed SQL is also used unchanged by the independent schema/query diagnostic.
    sqlx::query(include_str!("consumer_entries.sql"))
        .bind(client)
        .bind(after)
        .bind(id)
        .bind(id)
        .bind(include_inactive)
        .bind(limit)
        .fetch_all(&mut **tx)
        .await
        .map_err(unavailable)?
        .iter()
        .map(decode)
        .collect()
}

fn decode(row: &SqliteRow) -> Result<ConsumerInboxEntry, ServiceError> {
    let source_json: Option<String> = row.try_get("source_ref").map_err(unavailable)?;
    let source_ref = if let Some(json) = source_json {
        Some(serde_json::from_str(&json).map_err(|_| ServiceError::Unavailable)?)
    } else {
        let session_id: Option<String> = row.try_get("session_id").map_err(unavailable)?;
        let message_id: Option<String> =
            row.try_get("completion_message_id").map_err(unavailable)?;
        if session_id.is_some() || message_id.is_some() {
            Some(SourceReference {
                session_id,
                message_id,
                ..Default::default()
            })
        } else {
            None
        }
    };
    Ok(ConsumerInboxEntry {
        id: row.try_get("id").map_err(unavailable)?,
        source: InboxSource {
            id: row.try_get("source_id").map_err(unavailable)?,
            name: row.try_get("source_name").map_err(unavailable)?,
        },
        title: row.try_get("title").map_err(unavailable)?,
        message: row.try_get("message").map_err(unavailable)?,
        source_ref,
        created_at_millis: row.try_get("created_at_millis").map_err(unavailable)?,
        read_at_millis: row.try_get("read_at_millis").map_err(unavailable)?,
        state: if row.try_get("active").map_err(unavailable)? {
            ConsumerItemState::Active
        } else {
            ConsumerItemState::Inactive
        },
        can_mark_read: row.try_get("can_mark_read").map_err(unavailable)?,
    })
}
