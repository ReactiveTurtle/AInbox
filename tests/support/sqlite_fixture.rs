//! Native worker probes for disposable test-owned files only. No application storage API.
use rusqlite::{
    OpenFlags,
    types::{FromSql, Value},
};
use sha2::{Digest, Sha384};
use std::{path::Path, time::Duration};
pub use tokio_rusqlite::Connection;

pub async fn open(path: &Path, read_only: bool) -> Connection {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    };
    let db = Connection::open_with_flags(path, flags).await.unwrap();
    db.call(|c| -> rusqlite::Result<()> {
        c.busy_timeout(Duration::from_secs(5))?;
        c.pragma_update(None, "foreign_keys", true)
    })
    .await
    .unwrap();
    db
}

pub async fn scalar<T: FromSql + Send + 'static>(
    db: &Connection,
    sql: &str,
    values: Vec<Value>,
) -> tokio_rusqlite::Result<T> {
    let sql = sql.to_owned();
    db.call(move |c| c.query_row(&sql, rusqlite::params_from_iter(values), |row| row.get(0)))
        .await
}

pub async fn scalars<T: FromSql + Send + 'static>(
    db: &Connection,
    sql: &str,
) -> tokio_rusqlite::Result<Vec<T>> {
    let sql = sql.to_owned();
    db.call(move |c| {
        c.prepare(&sql)?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<T>>>()
    })
    .await
}

pub async fn execute(
    db: &Connection,
    sql: &str,
    values: Vec<Value>,
) -> tokio_rusqlite::Result<usize> {
    let sql = sql.to_owned();
    db.call(move |c| c.execute(&sql, rusqlite::params_from_iter(values)))
        .await
}

pub async fn batch(db: &Connection, sql: &str) -> tokio_rusqlite::Result<()> {
    let sql = sql.to_owned();
    db.call(move |c| c.execute_batch(&sql)).await
}

/// Construct the published SQLx history shape without running the retired driver.
/// The test chooses the historical prefix, then opens the real production adapter.
pub async fn old_prefix(db: &Connection, count: usize) {
    const ASSETS: &[(i64, &str, &str)] = &[
        (
            202611240001,
            "inbox",
            include_str!("../../migrations/sqlite/202611240001_inbox.sql"),
        ),
        (
            202612080001,
            "inbox requests",
            include_str!("../../migrations/sqlite/202612080001_inbox_requests.sql"),
        ),
        (
            202612110001,
            "integrations",
            include_str!("../../migrations/sqlite/202612110001_integrations.sql"),
        ),
        (
            202612110002,
            "integration events",
            include_str!("../../migrations/sqlite/202612110002_integration_events.sql"),
        ),
        (
            202612130001,
            "inbox clients",
            include_str!("../../migrations/sqlite/202612130001_inbox_clients.sql"),
        ),
        (
            202612140001,
            "inbox client creations",
            include_str!("../../migrations/sqlite/202612140001_inbox_client_creations.sql"),
        ),
    ];
    assert!(count <= ASSETS.len());
    db.call(move |c| -> rusqlite::Result<()> {
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.pragma_update(None, "application_id", 0x4149_4e42_i64)?;
        tx.execute_batch("CREATE TABLE _sqlx_migrations(version BIGINT PRIMARY KEY,description TEXT NOT NULL,installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,success BOOLEAN NOT NULL,checksum BLOB NOT NULL,execution_time BIGINT NOT NULL);")?;
        for (version, description, sql) in ASSETS.iter().take(count) {
            tx.execute_batch(sql)?;
            tx.execute("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES(?1,?2,1,?3,0)", rusqlite::params![version, description, Sha384::digest(sql.as_bytes()).to_vec()])?;
        }
        tx.commit()
    }).await.unwrap();
}
