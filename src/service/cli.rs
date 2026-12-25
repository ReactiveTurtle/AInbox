use std::{net::SocketAddr, process::ExitCode};

use crate::service::ServiceError;

pub const USAGE: &str = "Service commands:\n  ainbox serve-core <loopback-address:port>\n  ainbox link-telegram-control <http://127.0.0.1:port> <instance-id> --key-stdin\nserve-core uses ainbox.sqlite3 next to the executable; no PostgreSQL or source/channel workers.\nTelegram control keys use redirected stdin and OS storage, never argv.";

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
    let _logs = if args.first().is_some_and(|command| command == "serve-core") {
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

async fn execute(args: &[String]) -> Result<(), ServiceError> {
    match args {
        [command, address] if command == "serve-core" => {
            let address = address
                .parse::<SocketAddr>()
                .map_err(|_| ServiceError::Invalid("Provide a loopback address:port"))?;
            crate::bootstrap::serve(address).await
        }
        _ => Err(ServiceError::Invalid(USAGE)),
    }
}
