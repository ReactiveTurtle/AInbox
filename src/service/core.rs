//! Independently runnable SQLite Inbox core. No native/source or channel workers are constructed.
use crate::{
    service::{InboxService, ServiceError, http},
    sqlite::SqliteInbox,
};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

pub async fn serve(address: SocketAddr) -> Result<(), ServiceError> {
    if !address.ip().is_loopback() {
        return Err(ServiceError::Invalid(
            "The core service listens on loopback only",
        ));
    }
    let ui_directory = std::env::var_os("AINBOX_UI_DIR").map(PathBuf::from);
    if ui_directory
        .as_ref()
        .is_some_and(|path| !path.join("index.html").is_file())
    {
        return Err(ServiceError::Invalid(
            "AINBOX_UI_DIR must contain the built Angular index.html",
        ));
    }
    let executable = std::env::current_exe().map_err(|_| ServiceError::Unavailable)?;
    let repository = SqliteInbox::open(&database_path(&executable)?).await?;
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(_) => {
            repository.close().await;
            return Err(ServiceError::Unavailable);
        }
    };
    crate::service_diagnostic!(
        "AInbox core: listening on {}",
        listener
            .local_addr()
            .map_err(|_| ServiceError::Unavailable)?
    );
    let mut app = http::core_router(InboxService::new(repository.clone()));
    let bound = listener
        .local_addr()
        .map_err(|_| ServiceError::Unavailable)?;
    // Preserve other-loopback/IPv6 core API behavior; LocalAdmin remains exact IPv4 loopback.
    if bound.ip() == std::net::Ipv4Addr::LOCALHOST {
        let admin = std::sync::Arc::new(
            super::admin::LocalAdmin::new(
                crate::secrets::WindowsSecrets,
                format!("http://{bound}"),
            )?
            .with_landing("/?view=consumers")?,
        );
        app = app
            .merge(admin.clone().routes())
            .merge(super::consumer_admin::routes(repository.clone(), admin));
    }
    if let Some(directory) = &ui_directory {
        app = http::with_ui(app, directory);
    }
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => break,
                    _ = tokio::time::sleep(Duration::from_secs(3600)) => super::logging::maintain(),
                }
            }
        })
        .await
        .map_err(|_| ServiceError::Unavailable);
    repository.close().await;
    result
}

fn database_path(executable: &Path) -> Result<PathBuf, ServiceError> {
    if !executable.is_absolute() || executable.file_name().is_none() {
        return Err(ServiceError::Invalid(
            "Cannot determine the application directory",
        ));
    }
    Ok(executable
        .parent()
        .ok_or(ServiceError::Unavailable)?
        .join("ainbox.sqlite3"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn database_is_next_to_executable_not_the_working_directory() {
        let executable = std::env::temp_dir().join("AInbox app").join("ainbox.exe");
        assert_eq!(
            database_path(&executable).unwrap(),
            executable.parent().unwrap().join("ainbox.sqlite3")
        );
        assert!(database_path(Path::new("relative/ainbox.exe")).is_err());
    }
}
