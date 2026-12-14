//! File-backed SQLite storage. Production integration/delivery migrate in subsequent slices.
use std::{path::Path, time::Duration};

use sqlx::{
    ConnectOptions, Connection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};

use crate::service::ServiceError;

mod choices;
mod consumers;
mod events;
mod inbox;
mod integrations;
mod text_requests;

const APPLICATION_ID: i64 = 0x4149_4e42; // AINB, not an arbitrary user SQLite database.

#[derive(Clone)]
pub struct SqliteInbox {
    pool: SqlitePool,
}

impl SqliteInbox {
    /// Opens only a new/empty file or an identified AInbox database. Parent must already exist.
    pub async fn open(path: &Path) -> Result<Self, ServiceError> {
        if !path.is_absolute() || path.file_name().is_none() || network_or_device_path(path) {
            return Err(ServiceError::Invalid(
                "Select an absolute local SQLite file path",
            ));
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(5))
            .disable_statement_logging();

        // Do not set journal_mode=WAL before verifying file identity: that would modify a foreign DB.
        let mut connection = options.connect().await.map_err(unavailable)?;
        let version: String = sqlx::query_scalar("SELECT sqlite_version()")
            .fetch_one(&mut connection)
            .await
            .map_err(unavailable)?;
        if !supported_version(&version) {
            return Err(ServiceError::Invalid(
                "SQLite 3.51.3 or later is required for WAL safety",
            ));
        }
        let mut tx = connection
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(unavailable)?;
        let identity: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
        if identity != APPLICATION_ID {
            let objects: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
            if identity != 0 || objects != 0 {
                return Err(ServiceError::Invalid(
                    "The selected file is not an AInbox database",
                ));
            }
            sqlx::query("PRAGMA application_id = 0x41494e42")
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
        }
        // SQLite's SQLx migration lock is a no-op. The outer IMMEDIATE transaction owns migration
        // admission; SQLx's nested migration transactions use savepoints on the same connection.
        sqlx::migrate!("./migrations/sqlite")
            .run(&mut *tx)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        connection.close().await.map_err(unavailable)?;

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options.journal_mode(SqliteJournalMode::Wal))
            .await
            .map_err(unavailable)?;
        let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .map_err(unavailable)?;
        if journal != "wal" {
            pool.close().await;
            return Err(ServiceError::Unavailable);
        }
        Ok(Self { pool })
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

fn supported_version(version: &str) -> bool {
    let mut parts = version.split('.').map(str::parse::<u32>);
    matches!((parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None)
            if (major, minor, patch) >= (3, 51, 3))
}

fn network_or_device_path(path: &Path) -> bool {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        return !matches!(
            prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        );
    }
    let _ = path;
    false
}

fn unavailable(_: sqlx::Error) -> ServiceError {
    ServiceError::Unavailable
}

#[cfg(test)]
mod tests;
