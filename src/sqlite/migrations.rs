//! SQLx-compatible history for the rusqlite transition. No SQLx runtime dependency.
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha384};
use std::time::{Duration, Instant};

const APPLICATION_ID: i64 = 0x4149_4e42;
const HISTORY: &str = "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);";

struct Migration {
    version: i64,
    description: &'static str,
    sql: &'static str,
}
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 202611240001,
        description: "inbox",
        sql: include_str!("../../migrations/sqlite/202611240001_inbox.sql"),
    },
    Migration {
        version: 202612080001,
        description: "inbox requests",
        sql: include_str!("../../migrations/sqlite/202612080001_inbox_requests.sql"),
    },
    Migration {
        version: 202612110001,
        description: "integrations",
        sql: include_str!("../../migrations/sqlite/202612110001_integrations.sql"),
    },
    Migration {
        version: 202612110002,
        description: "integration events",
        sql: include_str!("../../migrations/sqlite/202612110002_integration_events.sql"),
    },
    Migration {
        version: 202612130001,
        description: "inbox clients",
        sql: include_str!("../../migrations/sqlite/202612130001_inbox_clients.sql"),
    },
    Migration {
        version: 202612140001,
        description: "inbox client creations",
        sql: include_str!("../../migrations/sqlite/202612140001_inbox_client_creations.sql"),
    },
    Migration {
        version: 202612160001,
        description: "integration notification policy",
        sql: include_str!(
            "../../migrations/sqlite/202612160001_integration_notification_policy.sql"
        ),
    },
    Migration {
        version: 202612170001,
        description: "integration questions",
        sql: include_str!("../../migrations/sqlite/202612170001_integration_questions.sql"),
    },
    Migration {
        version: 202612190001,
        description: "owner account",
        sql: include_str!("../../migrations/sqlite/202612190001_owner_account.sql"),
    },
    Migration {
        version: 202612220001,
        description: "completion presentation",
        sql: include_str!("../../migrations/sqlite/202612220001_completion_presentation.sql"),
    },
    Migration {
        version: 202612220002,
        description: "consumer actions",
        sql: include_str!("../../migrations/sqlite/202612220002_consumer_actions.sql"),
    },
    Migration {
        version: 202612230001,
        description: "completion policy",
        sql: include_str!("../../migrations/sqlite/202612230001_completion_policy.sql"),
    },
];

// Static errors do not retain SQL, rows, credentials, paths or driver diagnostics.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MigrationError {
    Database,
    ForeignDatabase,
    UnsupportedSqlite,
    InvalidHistory,
}
impl From<rusqlite::Error> for MigrationError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

fn checksum(sql: &str) -> Vec<u8> {
    Sha384::digest(sql.as_bytes()).to_vec()
}
fn supported(version: &str) -> bool {
    let mut parts = version.split('.').map(str::parse::<u32>);
    matches!((parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) if (major,minor,patch) >= (3,51,3))
}

/// Caller selects a local file path; never enable WAL before validating its identity/history.
pub(super) fn prepare(connection: &mut Connection) -> Result<(), MigrationError> {
    let version: String = connection.query_row("SELECT sqlite_version()", [], |row| row.get(0))?;
    if !supported(&version) {
        return Err(MigrationError::UnsupportedSqlite);
    }
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let identity: i64 = tx.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    if identity != APPLICATION_ID {
        let objects: i64 = tx.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
            [],
            |row| row.get(0),
        )?;
        if identity != 0 || objects != 0 {
            return Err(MigrationError::ForeignDatabase);
        }
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    }
    tx.execute_batch(HISTORY)?;
    let applied = {
        let mut statement =
            tx.prepare("SELECT version,success,checksum FROM _sqlx_migrations ORDER BY version")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (index, (version, success, hash)) in applied.iter().enumerate() {
        // History must be a clean prefix: never backfill a hole by replaying already-used DDL.
        let migration = MIGRATIONS
            .get(index)
            .ok_or(MigrationError::InvalidHistory)?;
        if *version != migration.version || *success != 1 || *hash != checksum(migration.sql) {
            return Err(MigrationError::InvalidHistory);
        }
    }
    for migration in &MIGRATIONS[applied.len()..] {
        let started = Instant::now();
        tx.execute_batch(migration.sql)?;
        let elapsed = started.elapsed().as_nanos().min(i64::MAX as u128) as i64;
        tx.execute("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES(?1,?2,1,?3,?4)",
            params![migration.version,migration.description,checksum(migration.sql),elapsed])?;
    }
    tx.commit()?;
    let journal: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if journal != "wal" && journal != "memory" {
        return Err(MigrationError::Database);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old_prefix(count: usize) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .pragma_update(None, "foreign_keys", true)
            .unwrap();
        connection
            .pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        connection.execute_batch(HISTORY).unwrap();
        for migration in MIGRATIONS.iter().take(count) {
            connection.execute_batch(migration.sql).unwrap();
            connection.execute("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time,installed_on) VALUES(?1,?2,1,?3,123,'2000-01-01 00:00:00')",
                params![migration.version,migration.description,checksum(migration.sql)]).unwrap();
        }
        connection
    }
    fn count_history(db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM _sqlx_migrations", [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn fresh_history_and_repeat_preserve_exact_checksums() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db).unwrap();
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
        prepare(&mut db).unwrap();
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
        for migration in MIGRATIONS {
            let saved: Vec<u8> = db
                .query_row(
                    "SELECT checksum FROM _sqlx_migrations WHERE version=?1",
                    [migration.version],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(saved, checksum(migration.sql));
            assert_eq!(saved.len(), 48);
        }
        assert_eq!(
            db.query_row("PRAGMA application_id", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            APPLICATION_ID
        );
        assert_eq!(
            db.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn sqlx_shaped_prefix_keeps_data_hashes_receipts_and_history_rows() {
        let mut db = old_prefix(4);
        db.execute("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','personal',?1,1,1)", [vec![5_u8;32]]).unwrap();
        db.execute_batch("INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(7,1,'old','Old','Preserved 😀',123,456); INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(7,'read');").unwrap();
        prepare(&mut db).unwrap();
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
        assert_eq!(db.query_row("SELECT count(*) FROM _sqlx_migrations WHERE installed_on='2000-01-01 00:00:00' AND execution_time=123", [], |row| row.get::<_,i64>(0)).unwrap(), 4);
        assert_eq!(
            db.query_row(
                "SELECT message,read_at_millis FROM notifications WHERE id=7",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            )
            .unwrap(),
            ("Preserved 😀".to_owned(), 456)
        );
        assert_eq!(
            db.query_row("SELECT key_hash FROM consumers", [], |row| row
                .get::<_, Vec<u8>>(0))
                .unwrap(),
            vec![5_u8; 32]
        );
        assert_eq!(
            db.query_row("SELECT reason FROM telegram_cleanup_requests", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "read"
        );
    }

    #[test]
    fn dirty_changed_missing_and_future_history_fail_without_repairing_it() {
        for change in [
            "UPDATE _sqlx_migrations SET success=0",
            "UPDATE _sqlx_migrations SET checksum=X'00'",
            "DELETE FROM _sqlx_migrations WHERE version=202611240001",
            "UPDATE _sqlx_migrations SET version=999999999999 WHERE version=202612080001",
        ] {
            let mut db = old_prefix(2);
            db.execute_batch(change).unwrap();
            let before = count_history(&db);
            assert_eq!(prepare(&mut db), Err(MigrationError::InvalidHistory));
            assert_eq!(count_history(&db), before);
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE name='integrations'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                0
            );
        }
    }

    #[test]
    fn failed_history_insert_rolls_back_the_new_schema_without_resetting_metadata() {
        let mut db = old_prefix(4);
        db.execute_batch("CREATE TRIGGER reject_new_history BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::Database));
        assert_eq!(count_history(&db), 4);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name='inbox_clients'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        db.execute_batch("DROP TRIGGER reject_new_history").unwrap();
        prepare(&mut db).unwrap();
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
    }

    #[test]
    fn unidentified_foreign_database_is_not_adopted_or_given_history() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE unrelated(body TEXT); INSERT INTO unrelated VALUES('untouched');",
        )
        .unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::ForeignDatabase));
        assert_eq!(
            db.query_row("PRAGMA application_id", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT body FROM unrelated", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "untouched"
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name='_sqlx_migrations'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn safety_version_floor_is_strict() {
        for version in ["3.51.2", "3.9.9", "3.51.3.1", "unknown"] {
            assert!(!supported(version));
        }
        for version in ["3.51.3", "3.54.1", "4.0.0"] {
            assert!(supported(version));
        }
    }

    #[test]
    fn pre_policy_database_preserves_all_existing_rows_and_old_history_exactly() {
        let mut db = old_prefix(6);
        db.execute("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old source','old inbox',?1,1,1)", [vec![9_u8;32]]).unwrap();
        db.execute_batch("INSERT INTO integrations VALUES(1,'http://127.0.0.1:6300/provider/',123); INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(7,1,'old','Old','Preserved 😀',123,456); INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(7,'read');").unwrap();
        // Snapshot all pre-policy tables using their original column projections, including
        // every old history field (not merely re-computed checksums).
        let tables: Vec<String> = db.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*' ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_,_>>().unwrap();
        let snapshots: Vec<_> = tables
            .iter()
            .map(|table| {
                let columns: Vec<String> = db
                    .prepare(&format!("PRAGMA table_info(\"{table}\")"))
                    .unwrap()
                    .query_map([], |r| r.get(1))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                let projection = columns
                    .iter()
                    .map(|c| format!("quote(\"{c}\")"))
                    .collect::<Vec<_>>()
                    .join(" || '|' || ");
                let filter = if table == "_sqlx_migrations" {
                    " WHERE version<=202612140001"
                } else {
                    ""
                };
                let query = format!("SELECT {projection} FROM \"{table}\"{filter} ORDER BY 1");
                let rows = db
                    .prepare(&query)
                    .unwrap()
                    .query_map([], |r| r.get::<_, String>(0))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                (query, rows)
            })
            .collect();
        prepare(&mut db).unwrap();
        for (query, before) in snapshots {
            let after = db
                .prepare(&query)
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(before, after, "{query}");
        }
        assert_eq!(db.query_row("SELECT child_sessions_enabled_since_millis,notification_policy_revision FROM integrations", [], |r| Ok((r.get::<_,Option<i64>>(0)?,r.get::<_,i64>(1)?))).unwrap(), (None,0));
        for value in ["0", "-1", "9007199254740992", "1.5"] {
            assert!(
                db.execute_batch(&format!(
                    "UPDATE integrations SET child_sessions_enabled_since_millis={value}"
                ))
                .is_err()
            );
        }
        assert!(
            db.execute_batch("UPDATE integrations SET notification_policy_revision=-1")
                .is_err()
        );
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
    }

    #[test]
    fn policy_migration_failure_rolls_back_both_columns_and_history() {
        let mut db = old_prefix(6);
        db.execute_batch("CREATE TRIGGER reject_policy BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::Database));
        assert_eq!(count_history(&db), 6);
        assert_eq!(db.query_row("SELECT count(*) FROM pragma_table_info('integrations') WHERE name IN ('child_sessions_enabled_since_millis','notification_policy_revision')", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
    }

    #[test]
    fn question_upgrade_preserves_old_snapshot_and_every_old_history_field() {
        let mut db = old_prefix(7);
        db.execute("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','old',?1,1,1)", [vec![8_u8;32]]).unwrap();
        db.execute_batch("INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(1,'http://127.0.0.1:1/',1); INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(1,1,'old','Title','Exact 😀',1,2); INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis) VALUES(1,'old',1,'{\"requestId\":\"old\"}',1);").unwrap();
        let history = |db: &Connection| {
            db.prepare("SELECT version,description,installed_on,success,checksum,execution_time FROM _sqlx_migrations WHERE version<=202612160001 ORDER BY version").unwrap().query_map([], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,Vec<u8>>(4)?,r.get::<_,i64>(5)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap()
        };
        let before = history(&db);
        prepare(&mut db).unwrap();
        assert_eq!(history(&db), before);
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
        assert_eq!(
            db.query_row(
                "SELECT message,read_at_millis FROM notifications WHERE id=1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            )
            .unwrap(),
            ("Exact 😀".into(), 2)
        );
        assert_eq!(
            db.query_row(
                "SELECT source_ref,question FROM integration_items",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            )
            .unwrap(),
            ("{\"requestId\":\"old\"}".into(), None)
        );
        assert!(
            db.execute_batch("UPDATE integration_items SET question='[]'")
                .is_err()
        );
        assert!(
            db.execute_batch("UPDATE integration_items SET question='invalid'")
                .is_err()
        );
        assert!(db.execute_batch("INSERT INTO integration_items(publisher_id,external_id,created_at_millis,obsolete_at_millis,obsolete_reason,question) VALUES(1,'tombstone',1,1,'withdrawn','{}')").is_err());
    }

    #[test]
    fn failed_question_history_insert_rolls_back_new_column_only() {
        let mut db = old_prefix(7);
        db.execute_batch("CREATE TRIGGER reject_question_history BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::Database));
        assert_eq!(count_history(&db), 7);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM pragma_table_info('integration_items') WHERE name='question'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn owner_upgrade_preserves_every_old_table_and_history_field() {
        let mut db = old_prefix(8);
        db.execute("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','personal',?1,1,1)", [vec![6_u8;32]]).unwrap();
        db.execute_batch("INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(1,'http://127.0.0.1:1/',1); INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(1,1,'old','Old','Preserved 😀',1,2); INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(1,1); INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(1,'read'); INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis) VALUES(1,'old',1,'{\"requestId\":\"old\"}',1);").unwrap();
        let tables: Vec<String> = db.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*' ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        let queries: Vec<_> = tables
            .iter()
            .map(|table| {
                let filter = if table == "_sqlx_migrations" {
                    " WHERE version<=202612170001"
                } else {
                    ""
                };
                // Compare the original columns, including when a later additive migration
                // extends an old table. Every pre-existing value still has to match.
                let columns = db
                    .prepare(&format!("PRAGMA table_info(\"{table}\")"))
                    .unwrap()
                    .query_map([], |row| row.get::<_, String>(1))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                let projection = columns
                    .iter()
                    .map(|name| format!("\"{name}\""))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("SELECT {projection} FROM \"{table}\"{filter} ORDER BY 1")
            })
            .collect();
        let snapshot = |db: &Connection| {
            queries
                .iter()
                .map(|query| {
                    let mut statement = db.prepare(query).unwrap();
                    let columns = statement.column_count();
                    statement
                        .query_map([], |row| {
                            (0..columns)
                                .map(|i| row.get::<_, rusqlite::types::Value>(i))
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .unwrap()
                        .collect::<Result<Vec<_>, _>>()
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let before = snapshot(&db);
        prepare(&mut db).unwrap();
        assert_eq!(snapshot(&db), before);
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
        assert_eq!(
            db.query_row("SELECT count(*) FROM owner_account", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(
            db.execute("INSERT INTO owner_account VALUES(2,'bad','fixture',1)", [])
                .is_err()
        );
    }

    #[test]
    fn owner_migration_history_failure_rolls_back_new_table() {
        let mut db = old_prefix(8);
        db.execute_batch("CREATE TRIGGER reject_owner BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::Database));
        assert_eq!(count_history(&db), 8);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name='owner_account'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn completion_upgrade_preserves_old_content_and_history_without_reclassification() {
        let mut db = old_prefix(9);
        db.execute("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','personal',?1,1,1)", [vec![6_u8;32]]).unwrap();
        db.execute_batch("INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(1,'http://127.0.0.1:1/',1); INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis) VALUES(1,1,'old','Выполнение завершено','Exact 😀',1); INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis) VALUES(1,'old',1,'{\"sessionId\":\"ses_old\",\"messageId\":\"msg_old\"}',1);").unwrap();
        let history = |db: &Connection| {
            db.prepare("SELECT version,description,installed_on,success,checksum,execution_time FROM _sqlx_migrations WHERE version<=202612190001 ORDER BY version").unwrap()
            .query_map([], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?,row.get::<_,Vec<u8>>(4)?,row.get::<_,i64>(5)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap()
        };
        let before = history(&db);
        prepare(&mut db).unwrap();
        assert_eq!(history(&db), before);
        assert_eq!(count_history(&db), MIGRATIONS.len() as i64);
        assert_eq!(
            db.query_row(
                "SELECT completion,session_title,source_ref FROM integration_items",
                [],
                |row| Ok((
                    row.get::<_, bool>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?
                ))
            )
            .unwrap(),
            (
                false,
                None,
                "{\"sessionId\":\"ses_old\",\"messageId\":\"msg_old\"}".into()
            )
        );
        assert_eq!(
            db.query_row("SELECT message FROM notifications", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "Exact 😀"
        );
    }

    #[test]
    fn failed_completion_migration_rolls_back_both_columns_and_history() {
        let mut db = old_prefix(9);
        db.execute_batch("CREATE TRIGGER reject_completion_history BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::Database));
        assert_eq!(count_history(&db), 9);
        assert_eq!(db.query_row("SELECT count(*) FROM pragma_table_info('integration_items') WHERE name IN ('completion','session_title')", [], |row| row.get::<_,i64>(0)).unwrap(), 0);
    }

    #[test]
    fn action_upgrade_never_inherits_read_or_mark_rights_and_preserves_old_history() {
        let mut db = old_prefix(10);
        db.execute("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'old','personal',?1,1,1)", [vec![6_u8;32]]).unwrap();
        db.execute(
            "INSERT INTO inbox_clients(id,name,key_hash,created_at_millis) VALUES(1,'reader',?1,1)",
            [vec![7_u8; 32]],
        )
        .unwrap();
        db.execute_batch("INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(1,'personal',1);").unwrap();
        let checksums = |db: &Connection| {
            db.prepare("SELECT checksum FROM _sqlx_migrations WHERE version<=202612220001 ORDER BY version").unwrap().query_map([], |row| row.get::<_,Vec<u8>>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap()
        };
        let before = checksums(&db);
        prepare(&mut db).unwrap();
        assert_eq!(checksums(&db), before);
        assert_eq!(db.query_row("SELECT can_mark_read,can_create_task,can_answer_questions FROM inbox_client_grants", [], |row| Ok((row.get::<_,bool>(0)?,row.get::<_,bool>(1)?,row.get::<_,bool>(2)?))).unwrap(),(true,false,false));
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM producer_action_connections",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM consumer_actions", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn action_migration_failure_leaves_old_grants_and_no_new_tables() {
        let mut db = old_prefix(10);
        db.execute_batch("CREATE TRIGGER reject_action_history BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(prepare(&mut db), Err(MigrationError::Database));
        assert_eq!(count_history(&db), 10);
        assert_eq!(db.query_row("SELECT count(*) FROM pragma_table_info('inbox_client_grants') WHERE name IN('can_create_task','can_answer_questions')", [], |row| row.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE name IN('consumer_actions','consumer_action_outbox','producer_action_connections')", [], |row| row.get::<_,i64>(0)).unwrap(),0);
    }
}
