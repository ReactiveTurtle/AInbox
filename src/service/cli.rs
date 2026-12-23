use std::{net::SocketAddr, process::ExitCode};

use crate::service::ServiceError;
#[cfg(feature = "legacy-postgres")]
use crate::{
    postgres::PostgresInbox,
    service::{InboxService, http},
};
#[cfg(feature = "legacy-postgres")]
use std::env;

pub const USAGE: &str = "Service commands:\n  ainbox serve-core <loopback-address:port>\n  ainbox serve <loopback-address:port>\n  ainbox key create <consumer-name> <inbox> <read|publish|read-publish>\n  ainbox key revoke <consumer-id>\n  ainbox link-telegram-control <http://127.0.0.1:port> <instance-id> --key-stdin\nserve-core uses ainbox.sqlite3 next to the executable; no PostgreSQL or source/channel workers.\nLegacy serve/key require AINBOX_DATABASE_URL for a dedicated existing PostgreSQL database.\nKeys are printed once; do not put them or database credentials in command arguments. Telegram control keys use redirected stdin and OS storage, never argv.";

pub async fn run(args: &[String]) -> ExitCode {
    if args
        .first()
        .is_some_and(|command| command == "link-telegram-control")
    {
        return match link_telegram(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => {
                eprintln!(
                    "AInbox: Telegram control link could not be prepared; verify explicit endpoint/instance, redirected stdin and OS credentials. No secrets were printed."
                );
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(not(feature = "legacy-postgres"))]
    if args
        .first()
        .is_some_and(|command| matches!(command.as_str(), "serve" | "key"))
    {
        eprintln!(
            "AInbox: serve/key require the explicit legacy-postgres build feature; no server was contacted\n{USAGE}"
        );
        return ExitCode::FAILURE;
    }
    let _logs = if args
        .first()
        .is_some_and(|command| matches!(command.as_str(), "serve" | "serve-core"))
    {
        match super::logging::start_from_environment() {
            Ok(guard) => Some(guard),
            Err(_) => {
                eprintln!(
                    "AInbox: cannot initialize bounded logs; check AINBOX_LOG_DIRECTORY permissions and that no other service owns it. Service was not started."
                );
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    match execute(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let message = match error {
                ServiceError::Invalid(message) => message,
                ServiceError::Conflict => {
                    "Consumer name is already registered in this inbox; no key was changed"
                }
                ServiceError::NotFound => "Consumer was not found",
                _ => {
                    "AInbox storage or HTTP service is unavailable; check storage permissions and listener availability"
                }
            };
            crate::service_diagnostic!("AInbox: {message}");
            ExitCode::FAILURE
        }
    }
}

fn link_telegram(args: &[String]) -> Result<(), ServiceError> {
    use std::io::{IsTerminal, Read, Write};
    let [command, origin, instance, flag] = args else {
        return Err(ServiceError::Invalid(
            "Usage: ainbox link-telegram-control <http://127.0.0.1:port> <instance-id> --key-stdin",
        ));
    };
    if command != "link-telegram-control" || flag != "--key-stdin" || std::io::stdin().is_terminal()
    {
        return Err(ServiceError::Invalid(
            "Use redirected stdin for the control key",
        ));
    }
    super::admin::validate_origin(origin)?;
    if instance.len() != 64 || !instance.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ServiceError::Invalid("Invalid control instance"));
    }
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(130)
        .read_to_end(&mut bytes)
        .map_err(|_| ServiceError::Unavailable)?;
    if bytes.len() > 129 {
        return Err(ServiceError::Invalid("Invalid control key"));
    }
    let key = String::from_utf8(bytes).map_err(|_| ServiceError::Invalid("Invalid control key"))?;
    let executable = std::env::current_exe().map_err(|_| ServiceError::Unavailable)?;
    let binding = super::telegram_control::link::provision(
        &executable,
        origin.clone(),
        instance.clone(),
        key.trim_end_matches(['\r', '\n']).to_owned(),
        &crate::secrets::WindowsSecrets,
    )?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &binding).map_err(|_| ServiceError::Unavailable)?;
    writeln!(out).map_err(|_| ServiceError::Unavailable)
}

#[cfg(not(feature = "legacy-postgres"))]
async fn execute(args: &[String]) -> Result<(), ServiceError> {
    match args {
        [command, address] if command == "serve-core" => {
            let address = address
                .parse::<SocketAddr>()
                .map_err(|_| ServiceError::Invalid("Provide a loopback address:port"))?;
            super::core::serve(address).await
        }
        _ => Err(ServiceError::Invalid(USAGE)),
    }
}

#[cfg(feature = "legacy-postgres")]
async fn execute(args: &[String]) -> Result<(), ServiceError> {
    // Validate command/scope before touching the configured server.
    let mode = match args {
        [command, address] if matches!(command.as_str(), "serve" | "serve-core") => {
            let address = address
                .parse::<SocketAddr>()
                .map_err(|_| ServiceError::Invalid("Provide a loopback address:port"))?;
            if !address.ip().is_loopback() {
                return Err(ServiceError::Invalid(
                    "The initial service listens on loopback only",
                ));
            }
            if command == "serve-core" {
                return super::core::serve(address).await;
            }
            Mode::Serve(address)
        }
        [command, action, name, inbox, permissions] if command == "key" && action == "create" => {
            let rights = match permissions.as_str() {
                "read" => (true, false),
                "publish" => (false, true),
                "read-publish" => (true, true),
                _ => return Err(ServiceError::Invalid(USAGE)),
            };
            Mode::Create(name, inbox, rights)
        }
        [command, action, id] if command == "key" && action == "revoke" => Mode::Revoke(
            id.parse()
                .map_err(|_| ServiceError::Invalid("Provide a numeric consumer ID"))?,
        ),
        _ => return Err(ServiceError::Invalid(USAGE)),
    };
    let database_url = env::var("AINBOX_DATABASE_URL").map_err(|_| {
        ServiceError::Invalid(
            "AINBOX_DATABASE_URL is not configured; do not pass credentials in command arguments",
        )
    })?;
    let repository = PostgresInbox::connect(&database_url).await?;
    match mode {
        Mode::Serve(address) => {
            let ui_directory = env::var_os("AINBOX_UI_DIR").map(std::path::PathBuf::from);
            if ui_directory
                .as_ref()
                .is_some_and(|directory| !directory.join("index.html").is_file())
            {
                return Err(ServiceError::Invalid(
                    "AINBOX_UI_DIR must contain the built Angular index.html",
                ));
            }
            let monitor = crate::service::monitor::CompletionMonitor::from_env(repository.clone())?;
            if let Some(monitor) = &monitor {
                monitor.validate_publisher().await?;
                if monitor.reconcile().await.is_err() {
                    crate::service_diagnostic!(
                        "AInbox: OpenCode reconciliation is unavailable; serving stored Inbox and retrying in the background"
                    );
                }
            }
            let listener = tokio::net::TcpListener::bind(address)
                .await
                .map_err(|_| ServiceError::Unavailable)?;
            crate::service_diagnostic!(
                "AInbox: listening on {}",
                listener
                    .local_addr()
                    .map_err(|_| ServiceError::Unavailable)?
            );
            let worker = monitor.map(|monitor| tokio::spawn(monitor.run()));
            // Preserve serve's existing loopback IPv6/other-loopback contract.
            // The initial Windows settings helper deliberately targets 127.0.0.1 only.
            let bound = listener
                .local_addr()
                .map_err(|_| ServiceError::Unavailable)?;
            let mut delivery = None;
            let settings = if bound.ip() == std::net::Ipv4Addr::LOCALHOST {
                let admin = std::sync::Arc::new(crate::service::admin::LocalAdmin::new(
                    crate::secrets::WindowsSecrets,
                    format!("http://{bound}"),
                )?);
                let mut t = crate::service::telegram::TelegramSettings::new(
                    repository.clone(),
                    crate::secrets::WindowsSecrets,
                    crate::telegram_api::TelegramApi::new()
                        .map_err(|_| ServiceError::Unavailable)?,
                    admin.clone(),
                );
                if let (Ok(o), Ok(p)) = (
                    env::var("AINBOX_LOCAL_URL"),
                    env::var("AINBOX_LOCAL_PASSWORD"),
                ) {
                    t = t.native(o, p);
                }
                if let Ok(publisher) = env::var("AINBOX_TELEGRAM_TEXT_PUBLISHER") {
                    t = t.text_publisher(publisher);
                }
                let telegram =
                    std::sync::Arc::new(crate::service::telegram::TelegramSettings::new(
                        repository.clone(),
                        crate::secrets::WindowsSecrets,
                        crate::telegram_api::TelegramApi::new()
                            .map_err(|_| ServiceError::Unavailable)?,
                        admin.clone(),
                    ));
                let _ = telegram;
                let telegram = std::sync::Arc::new(t);
                delivery = Some(tokio::spawn(telegram.clone().run()));
                let workspace =
                    crate::service::workspace::routes(repository.clone(), admin.clone());
                let vk = std::sync::Arc::new(crate::service::vk::VkSettings::new(
                    repository.clone(),
                    crate::secrets::WindowsSecrets,
                    crate::vk_api::VkApi::new().map_err(|_| ServiceError::Unavailable)?,
                    admin.clone(),
                ));
                Some(
                    admin
                        .routes()
                        .merge(telegram.routes())
                        .merge(workspace)
                        .merge(vk.routes()),
                )
            } else {
                None
            };
            let native_reply_client = match (
                env::var("AINBOX_LOCAL_URL"),
                env::var("AINBOX_LOCAL_PASSWORD"),
            ) {
                (Ok(origin), Ok(password)) => Some(
                    crate::opencode::OpenCodeClient::new(&origin, Some(&password))
                        .map_err(|_| ServiceError::Unavailable)?,
                ),
                _ => None,
            };
            let mut completions = crate::service::completion_replies::CompletionReplies::new(
                repository.clone(),
                native_reply_client.clone(),
            );
            if let Ok(consumer) = env::var("AINBOX_COMPLETION_REPLY_CONSUMER") {
                completions = completions.allow_consumer(consumer);
            }
            let completion_routes = completions.routes();
            let mut permissions = crate::service::native_permissions::NativePermissions::new(
                repository.clone(),
                native_reply_client,
            );
            if let Ok(consumer) = env::var("AINBOX_NATIVE_PERMISSION_CONSUMER") {
                permissions = permissions.allow_consumer(consumer);
            }
            let mut app = http::router(InboxService::new(repository))
                .merge(completion_routes)
                .merge(permissions.routes());
            if let Some(settings) = settings {
                app = app.merge(settings);
            }
            if let Some(directory) = &ui_directory {
                app = http::with_ui(app, directory);
            }
            let result = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    loop {
                        tokio::select! {
                            _ = tokio::signal::ctrl_c() => break,
                            _ = tokio::time::sleep(std::time::Duration::from_secs(3600)) => super::logging::maintain(),
                        }
                    }
                })
                .await
                .map_err(|_| ServiceError::Unavailable);
            if let Some(worker) = worker {
                worker.abort();
                let _ = worker.await;
            }
            if let Some(d) = delivery {
                d.abort();
            }
            result?;
        }
        Mode::Create(name, inbox, (read, publish)) => {
            let (id, key) = repository
                .create_consumer(name, inbox, read, publish)
                .await?;
            println!("{}", serde_json::json!({ "consumerId": id, "key": key }));
        }
        Mode::Revoke(id) => {
            repository.revoke_consumer(id).await?;
            println!("Consumer key revoked");
        }
    }
    Ok(())
}

#[cfg(feature = "legacy-postgres")]
enum Mode<'a> {
    Serve(SocketAddr),
    Create(&'a str, &'a str, (bool, bool)),
    Revoke(i64),
}
