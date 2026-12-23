//! File-backed SQLite storage. Production integration/delivery migrate in subsequent slices.
use std::path::Path;
use tokio_rusqlite::Connection;

use crate::service::ServiceError;

mod action_dispatch;
mod actions;
mod choices;
mod consumers;
mod events;
mod inbox;
mod integrations;
mod migrations;
mod owner_accounts;
mod text_requests;
mod workspace;

#[cfg(test)]
const APPLICATION_ID: i64 = 0x4149_4e42;

#[derive(Clone)]
pub struct SqliteInbox {
    connection: Connection,
}

impl SqliteInbox {
    /// Opens only a new/empty file or an identified AInbox database. Parent must already exist.
    pub async fn open(path: &Path) -> Result<Self, ServiceError> {
        if !path.is_absolute() || path.file_name().is_none() || network_or_device_path(path) {
            return Err(ServiceError::Invalid(
                "Select an absolute local SQLite file path",
            ));
        }
        let connection = Connection::open(path).await.map_err(unavailable)?;
        let db = Self { connection };
        // Identity, SQLx history and all DDL are checked atomically before enabling WAL.
        let prepared = db
            .call(|connection| {
                migrations::prepare(connection).map_err(|error| match error {
                    migrations::MigrationError::ForeignDatabase => {
                        ServiceError::Invalid("The selected file is not an AInbox database")
                    }
                    migrations::MigrationError::UnsupportedSqlite => {
                        ServiceError::Invalid("SQLite 3.51.3 or later is required for WAL safety")
                    }
                    _ => ServiceError::Unavailable,
                })?;
                let journal: String = connection
                    .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                    .map_err(unavailable)?;
                if journal != "wal" {
                    return Err(ServiceError::Unavailable);
                }
                Ok(())
            })
            .await;
        if let Err(error) = prepared {
            db.close().await;
            return Err(error);
        }
        Ok(db)
    }

    pub async fn close(&self) {
        // Closing any clone closes the shared worker; queued calls complete first.
        let _ = self.connection.clone().close().await;
    }

    async fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut rusqlite::Connection) -> Result<T, ServiceError> + Send + 'static,
    ) -> Result<T, ServiceError> {
        self.connection
            .call(operation)
            .await
            .map_err(|error| match error {
                tokio_rusqlite::Error::Error(error) => error,
                _ => ServiceError::Unavailable,
            })
    }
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

fn unavailable(_: rusqlite::Error) -> ServiceError {
    ServiceError::Unavailable
}

#[cfg(test)]
mod tests;
