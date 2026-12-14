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
    fn fresh_history_and_repeat_preserve_exact_six_checksums() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db).unwrap();
        assert_eq!(count_history(&db), 6);
        prepare(&mut db).unwrap();
        assert_eq!(count_history(&db), 6);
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
        assert_eq!(count_history(&db), 6);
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
        assert_eq!(count_history(&db), 6);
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
}
