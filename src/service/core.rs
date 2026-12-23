//! SQLite Inbox core with durable Producer action dispatch, not native collectors or channel workers.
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
        let origin = format!("http://{bound}");
        app = app.merge(super::producer_actions::routes(
            InboxService::new(repository.clone()),
            crate::secrets::WindowsSecrets,
            origin.clone(),
        )?);
        let bridge = super::telegram_control::link::load(
            &executable,
            origin.clone(),
            &crate::secrets::WindowsSecrets,
        )?;
        app = app.merge(owner_routes_with_telegram(
            repository.clone(),
            crate::secrets::WindowsSecrets,
            origin,
            bridge,
        )?);
    }
    if let Some(directory) = &ui_directory {
        app = http::with_ui(app, directory);
    }
    let (dispatch_stop, dispatch_rx) = tokio::sync::watch::channel(false);
    let dispatch_task = if bound.ip() == std::net::Ipv4Addr::LOCALHOST {
        let dispatcher = super::action_dispatch::ActionDispatcher::new(
            repository.clone(),
            crate::secrets::WindowsSecrets,
        )?;
        Some(tokio::spawn(async move {
            let result = dispatcher.run(dispatch_rx).await;
            if result.is_err() {
                crate::service_diagnostic!(
                    "AInbox core: action dispatcher stopped with a storage failure"
                );
            }
            result
        }))
    } else {
        None
    };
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
    let _ = dispatch_stop.send(true);
    if let Some(task) = dispatch_task
        && task.await.is_err()
    {
        crate::service_diagnostic!("AInbox core: action dispatcher task failed");
    }
    repository.close().await;
    result
}

/// The same SQLite owner surface used by serve-core and disposable HTTP tests.
pub fn owner_routes<S: crate::secrets::SecretStore + 'static>(
    repository: SqliteInbox,
    secrets: S,
    origin: String,
) -> Result<axum::Router, ServiceError> {
    let bridge = super::telegram_control::TelegramControl::unconfigured(origin.clone())?;
    owner_routes_with_telegram(repository, secrets, origin, bridge)
}

/// Explicitly injected binding; fixtures never discover or read working credentials.
pub fn owner_routes_with_telegram<S: crate::secrets::SecretStore + 'static>(
    repository: SqliteInbox,
    secrets: S,
    origin: String,
    bridge: super::telegram_control::TelegramControl,
) -> Result<axum::Router, ServiceError> {
    let admin = std::sync::Arc::new(super::admin::LocalAdmin::new_password(secrets, origin)?);
    Ok(admin
        .clone()
        .routes()
        .merge(super::owner_auth::routes(
            repository.clone(),
            admin.clone(),
        )?)
        .merge(super::consumer_admin::routes(
            repository.clone(),
            admin.clone(),
        ))
        .merge(super::workspace::routes(repository.clone(), admin.clone()))
        .merge(super::integration_admin::routes(repository, admin.clone()))
        .merge(super::telegram_control::routes(bridge, admin)))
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
