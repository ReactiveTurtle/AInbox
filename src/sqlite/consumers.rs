use super::{SqliteInbox, inbox::enqueue_cleanup, unavailable};
use crate::{
    consumers::{
        ConsumerInboxEntry, ConsumerInboxPage, ConsumerItemState, CreatedInboxClient,
        GrantableInbox, InboxClient, InboxClientInfo, InboxGrant, InboxSource,
        actions::{ActionKind, ActionReceipt, ConsumerActionDraft, PublishedAction},
    },
    inbox::single_line,
    integrations::events::{Completion, SourceReference},
    service::{
        ServiceError, admin::now, consumer_admin::ConsumerAdminRepository,
        consumers::ConsumerRepository, generate_token, token_hash,
    },
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use std::collections::{BTreeMap, HashSet};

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
        let request_id = request_id.map(str::to_owned);
        let name = name.to_owned();
        let grants = grants.to_vec();
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            if let Some(request_id) = &request_id {
                let exists: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM inbox_client_creations WHERE request_id=?1)",
                        [request_id],
                        |row| row.get(0),
                    )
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
            validate_grants(&grants)?;
            verify_inboxes(&tx, &grants)?;
            // Never generate/recover a secret on an admitted repeat.
            let token = generate_token()?;
            let id: i64 = tx
                .query_row(
                    include_str!("insert_inbox_client.sql"),
                    params![name, token_hash(&token), now()],
                    |row| row.get(0),
                )
                .map_err(unavailable)?;
            if let Some(request_id) = request_id {
                let admitted: Option<i64> = tx
                    .query_row(
                        include_str!("admit_inbox_client_creation.sql"),
                        params![request_id, id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(unavailable)?;
                if admitted.is_none() {
                    return Err(ServiceError::Conflict);
                }
            }
            insert_grants(&tx, id, &grants)?;
            tx.commit().map_err(unavailable)?;
            Ok(CreatedInboxClient { id, token })
        })
        .await
    }

    /// Privileged internal owner operation. Empty grants removes access without deleting history.
    pub async fn admin_replace_inbox_grants(
        &self,
        id: i64,
        grants: &[InboxGrant],
    ) -> Result<(), ServiceError> {
        validate_grants(grants)?;
        let grants = grants.to_vec();
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            active_client(&tx, id)?;
            verify_inboxes(&tx, &grants)?;
            tx.execute("DELETE FROM inbox_client_grants WHERE client_id=?1", [id])
                .map_err(unavailable)?;
            insert_grants(&tx, id, &grants)?;
            super::actions::cancel_ungranted(&tx, id)?;
            tx.commit().map_err(unavailable)
        })
        .await
    }

    pub async fn admin_revoke_inbox_client(&self, id: i64) -> Result<(), ServiceError> {
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let changed = tx.execute("UPDATE inbox_clients SET revoked_at_millis=COALESCE(revoked_at_millis,?2) WHERE id=?1", params![id, now()]).map_err(unavailable)?;
            if changed == 0 { return Err(ServiceError::NotFound); }
            super::actions::cancel_ungranted(&tx, id)?;
            tx.commit().map_err(unavailable)
        }).await
    }
}

impl ConsumerAdminRepository for SqliteInbox {
    async fn list_inbox_clients(&self) -> Result<Vec<InboxClientInfo>, ServiceError> {
        self.call(|connection| {
            let tx = connection.transaction().map_err(unavailable)?;
            let mut by_client: BTreeMap<i64, Vec<InboxGrant>> = BTreeMap::new();
            {
                let mut statement = tx.prepare("SELECT client_id,inbox,can_mark_read,can_create_task,can_answer_questions FROM inbox_client_grants ORDER BY client_id,inbox").map_err(unavailable)?;
                let grants = statement.query_map([], |row| Ok((row.get::<_, i64>("client_id")?, InboxGrant { inbox: row.get("inbox")?, can_mark_read: row.get("can_mark_read")?, can_create_task: row.get("can_create_task")?, can_answer_questions: row.get("can_answer_questions")? }))).map_err(unavailable)?;
                for grant in grants {
                    let (id, grant) = grant.map_err(unavailable)?;
                    by_client.entry(id).or_default().push(grant);
                }
            }
            let result = {
                let mut statement = tx.prepare("SELECT id,name,created_at_millis,revoked_at_millis FROM inbox_clients ORDER BY id").map_err(unavailable)?;
                statement.query_map([], |row| {
                    let id = row.get("id")?;
                    Ok(InboxClientInfo { id, name: row.get("name")?, created_at_millis: row.get("created_at_millis")?, revoked_at_millis: row.get("revoked_at_millis")?, grants: by_client.remove(&id).unwrap_or_default() })
                }).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)?
            };
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }

    async fn grantable_inboxes(&self) -> Result<Vec<GrantableInbox>, ServiceError> {
        self.call(|connection| {
            let mut statement = connection
                .prepare("SELECT id,name,inbox FROM consumers ORDER BY inbox,id")
                .map_err(unavailable)?;
            let sources = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>("inbox")?,
                        InboxSource {
                            id: row.get("id")?,
                            name: row.get("name")?,
                        },
                    ))
                })
                .map_err(unavailable)?;
            let mut inboxes: BTreeMap<String, Vec<InboxSource>> = BTreeMap::new();
            for source in sources {
                let (inbox, source) = source.map_err(unavailable)?;
                inboxes.entry(inbox).or_default().push(source);
            }
            Ok(inboxes
                .into_iter()
                .map(|(inbox, sources)| GrantableInbox { inbox, sources })
                .collect())
        })
        .await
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
    async fn register_inbox_client(&self, name: &str) -> Result<CreatedInboxClient, ServiceError> {
        // Reuse atomic creation, never privileged caller-supplied grants/admission.
        self.create_inbox_client_admission(None, name, &[]).await
    }

    async fn inbox_client_info(
        &self,
        client: &InboxClient,
    ) -> Result<InboxClientInfo, ServiceError> {
        let id = client.id;
        self.call(move |connection| {
            let tx = connection.transaction().map_err(unavailable)?;
            active_client(&tx, id)?;
            let mut info = tx.query_row(
                "SELECT id,name,created_at_millis,revoked_at_millis FROM inbox_clients WHERE id=?1",
                [id],
                |row| Ok(InboxClientInfo {
                    id: row.get("id")?,
                    name: row.get("name")?,
                    created_at_millis: row.get("created_at_millis")?,
                    revoked_at_millis: row.get("revoked_at_millis")?,
                    grants: Vec::new(),
                }),
            ).map_err(unavailable)?;
            info.grants = {
                let mut statement = tx.prepare("SELECT inbox,can_mark_read,can_create_task,can_answer_questions FROM inbox_client_grants WHERE client_id=?1 ORDER BY inbox").map_err(unavailable)?;
                statement.query_map([id], |row| Ok(InboxGrant {
                    inbox: row.get("inbox")?,
                    can_mark_read: row.get("can_mark_read")?,
                    can_create_task: row.get("can_create_task")?,
                    can_answer_questions: row.get("can_answer_questions")?,
                })).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)?
            };
            tx.commit().map_err(unavailable)?;
            Ok(info)
        }).await
    }

    async fn revoke_own_inbox_client(&self, client: &InboxClient) -> Result<(), ServiceError> {
        let id = client.id;
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            // Recheck the cached principal under the write lock; no arbitrary target ID.
            active_client(&tx, id)?;
            tx.execute(
                "UPDATE inbox_clients SET revoked_at_millis=?2 WHERE id=?1",
                params![id, now()],
            )
            .map_err(unavailable)?;
            super::actions::cancel_ungranted(&tx, id)?;
            tx.commit().map_err(unavailable)
        })
        .await
    }

    async fn inbox_client(&self, hash: &[u8]) -> Result<Option<InboxClient>, ServiceError> {
        let hash = hash.to_vec();
        self.call(move |connection| {
            connection
                .query_row(
                    "SELECT id FROM inbox_clients WHERE key_hash=?1 AND revoked_at_millis IS NULL",
                    [hash],
                    |row| Ok(InboxClient { id: row.get(0)? }),
                )
                .optional()
                .map_err(unavailable)
        })
        .await
    }

    async fn consumer_inbox(
        &self,
        client: &InboxClient,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<ConsumerInboxPage, ServiceError> {
        let client = client.id;
        self.call(move |connection| {
            // Authorization and rows share a snapshot; concurrent revoke applies next request.
            let tx = connection.transaction().map_err(unavailable)?;
            active_client(&tx, client)?;
            let granted: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM inbox_client_grants WHERE client_id=?1)",
                    [client],
                    |row| row.get(0),
                )
                .map_err(unavailable)?;
            if !granted {
                return Err(ServiceError::Forbidden);
            }
            let mut items = entries(&tx, client, after, limit + 1, include_inactive, None)?;
            let next_after = if items.len() > limit as usize {
                items.truncate(limit as usize);
                items.last().map(|item| item.id)
            } else {
                None
            };
            tx.commit().map_err(unavailable)?;
            Ok(ConsumerInboxPage { items, next_after })
        })
        .await
    }

    async fn consumer_mark_read(
        &self,
        client: &InboxClient,
        id: i64,
    ) -> Result<ConsumerInboxEntry, ServiceError> {
        let client = client.id;
        self.call(move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unavailable)?;
            active_client(&tx, client)?;
            let current = entries(&tx, client, 0, 1, true, Some(id))?
                .pop()
                .ok_or(ServiceError::NotFound)?;
            if !current.can_mark_read {
                return Err(ServiceError::Forbidden);
            }
            if current.read_at_millis.is_none() {
                tx.execute(
                    "UPDATE notifications SET read_at_millis=?2 WHERE id=?1",
                    params![id, now()],
                )
                .map_err(unavailable)?;
                enqueue_cleanup(&tx, id, false)?;
            }
            let result = entries(&tx, client, 0, 1, true, Some(id))?
                .pop()
                .ok_or(ServiceError::NotFound)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        })
        .await
    }

    async fn consumer_action(
        &self,
        client: &InboxClient,
        id: i64,
        draft: ConsumerActionDraft,
    ) -> Result<PublishedAction, ServiceError> {
        self.admit_consumer_action(client, id, draft).await
    }

    async fn consumer_action_receipt(
        &self,
        client: &InboxClient,
        id: i64,
        operation_id: &str,
    ) -> Result<ActionReceipt, ServiceError> {
        self.read_consumer_action(client, id, operation_id).await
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

fn verify_inboxes(connection: &Connection, grants: &[InboxGrant]) -> Result<(), ServiceError> {
    for grant in grants {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM consumers WHERE inbox=?1)",
                [&grant.inbox],
                |row| row.get(0),
            )
            .map_err(unavailable)?;
        if !exists {
            return Err(ServiceError::NotFound);
        }
    }
    Ok(())
}

fn insert_grants(
    connection: &Connection,
    id: i64,
    grants: &[InboxGrant],
) -> Result<(), ServiceError> {
    for grant in grants {
        connection
            .execute(
                "INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read,can_create_task,can_answer_questions) VALUES(?1,?2,?3,?4,?5)",
                params![id, grant.inbox, grant.can_mark_read, grant.can_create_task, grant.can_answer_questions],
            )
            .map_err(unavailable)?;
    }
    Ok(())
}

pub(super) fn active_client(connection: &Connection, id: i64) -> Result<(), ServiceError> {
    let active: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox_clients WHERE id=?1 AND revoked_at_millis IS NULL)",
            [id],
            |row| row.get(0),
        )
        .map_err(unavailable)?;
    if active {
        Ok(())
    } else {
        Err(ServiceError::Unauthorized)
    }
}

pub(super) fn entries(
    connection: &Connection,
    client: i64,
    after: i64,
    limit: i64,
    include_inactive: bool,
    id: Option<i64>,
) -> Result<Vec<ConsumerInboxEntry>, ServiceError> {
    // Keep the fixed SQL shared with the independent schema/query diagnostic.
    let mut statement = connection
        .prepare(include_str!("consumer_entries.sql"))
        .map_err(unavailable)?;
    statement
        .query_map(
            params![client, after, id, id, include_inactive, limit],
            decode,
        )
        .map_err(unavailable)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(unavailable)
}

fn decode(row: &Row<'_>) -> rusqlite::Result<ConsumerInboxEntry> {
    let question_json: Option<String> = row.get("question")?;
    let question = question_json
        .map(|json| {
            serde_json::from_str(&json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    row.as_ref().column_index("question").unwrap_or(0),
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()?;
    let source_json: Option<String> = row.get("source_ref")?;
    let source_ref = if let Some(json) = source_json {
        Some(serde_json::from_str(&json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                row.as_ref().column_index("source_ref").unwrap_or(0),
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?)
    } else {
        let session_id: Option<String> = row.get("session_id")?;
        let message_id: Option<String> = row.get("completion_message_id")?;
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
    let active: bool = row.get("active")?;
    let completion = row
        .get::<_, Option<bool>>("completion")?
        .filter(|value| *value)
        .map(|_| Completion {});
    let mut available_actions = Vec::new();
    if active && row.get::<_, bool>("action_ready")? {
        if completion.is_some() && row.get::<_, bool>("can_create_task")? {
            available_actions.push(ActionKind::NewTask);
        }
        if question.is_some() && row.get::<_, bool>("can_answer_questions")? {
            available_actions.push(ActionKind::AnswerQuestion);
        }
    }
    Ok(ConsumerInboxEntry {
        id: row.get("id")?,
        source: InboxSource {
            id: row.get("source_id")?,
            name: row.get("source_name")?,
        },
        title: row.get("title")?,
        message: row.get("message")?,
        source_ref,
        created_at_millis: row.get("created_at_millis")?,
        read_at_millis: row.get("read_at_millis")?,
        state: if active {
            ConsumerItemState::Active
        } else {
            ConsumerItemState::Inactive
        },
        can_mark_read: row.get("can_mark_read")?,
        question,
        completion,
        session_title: row.get("session_title")?,
        available_actions,
    })
}
