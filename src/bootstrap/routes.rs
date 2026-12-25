//! Owner route composition with explicit storage, secrets, origin and control binding.
use crate::{
    service::{ServiceError, admin, integration_admin, owner_auth, telegram_control, workspace},
    sqlite::SqliteInbox,
};
use ainbox_application::secrets::SecretStore;

/// The same SQLite owner surface used by serve-core and disposable HTTP tests.
pub fn owner_routes<S: SecretStore + 'static>(
    repository: SqliteInbox,
    secrets: S,
    origin: String,
) -> Result<axum::Router, ServiceError> {
    let bridge = telegram_control::TelegramControl::unconfigured(origin.clone())?;
    owner_routes_with_telegram(repository, secrets, origin, bridge)
}

/// Explicitly injected binding; fixtures never discover or read working credentials.
pub fn owner_routes_with_telegram<S: SecretStore + 'static>(
    repository: SqliteInbox,
    secrets: S,
    origin: String,
    bridge: telegram_control::TelegramControl,
) -> Result<axum::Router, ServiceError> {
    let admin = std::sync::Arc::new(admin::LocalAdmin::new_password(secrets, origin)?);
    Ok(admin
        .clone()
        .routes()
        .merge(owner_auth::routes(repository.clone(), admin.clone())?)
        .merge(crate::api::consumer_owner::routes(
            repository.clone(),
            admin.clone(),
        ))
        .merge(workspace::routes(repository.clone(), admin.clone()))
        .merge(integration_admin::routes(repository, admin.clone()))
        .merge(telegram_control::routes(bridge, admin)))
}
