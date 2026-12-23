use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};

use ainbox::opencode::{OpenCodeClient, ReadError};

const USAGE: &str = "Usage: ainbox <server-origin> <session-id>\n\
    Or: ainbox next [--diagnostics] <server-origin> <session-id>\n\
    Or: ainbox pending <server-origin> <session-id>\n\
    Reads the latest successful reply, or waits for one new successful reply.\n\
    pending reads structured forms and permissions without answering them.\n\
    Set AINBOX_OPENCODE_PASSWORD for OpenCode Basic Auth (username: opencode).\n\
    Exit codes: 0 = found, 1 = error, 2 = invalid arguments, 3 = no supported reply.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    #[cfg(not(feature = "legacy-postgres"))]
    if args.first().is_some_and(|command| command == "all") {
        eprintln!(
            "AInbox: all requires the explicit legacy-postgres build feature; no server was contacted"
        );
        return ExitCode::FAILURE;
    }
    #[cfg(feature = "legacy-postgres")]
    if args == ["all"] {
        let result: Result<(), ainbox::service::ServiceError> = async {
            let url = env::var("AINBOX_DATABASE_URL")
                .map_err(|_| ainbox::service::ServiceError::Unavailable)?;
            let origin = env::var("AINBOX_LOCAL_URL")
                .map_err(|_| ainbox::service::ServiceError::Unavailable)?;
            let r = ainbox::postgres::PostgresInbox::connect(&url).await?;
            let (g, mut s) = r.telegram_settings().await?;
            if s.connection
                .as_ref()
                .and_then(|c| c.recipient.as_ref())
                .is_none()
            {
                return Err(ainbox::service::ServiceError::Unavailable);
            }
            s.watch = Some(ainbox::telegram::Watch {
                all: true,
                sessions: vec![],
                origin,
            });
            s.cutoff = r.cutoff().await?;
            s.enabled = true;
            r.save_telegram_settings(g, &s).await
        }
        .await;
        return if result.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if args.first().is_some_and(|arg| arg == "admin") {
        let result = match args.as_slice() {
            [_, action, origin] if action == "wait" => {
                ainbox::service::admin::wait_for_grant(&ainbox::secrets::WindowsSecrets, origin)
                    .await
            }
            [_, action, origin, file] if action == "prepare" => {
                ainbox::service::admin::prepare_grant(
                    &ainbox::secrets::WindowsSecrets,
                    origin,
                    std::path::Path::new(file),
                )
            }
            _ => Err(ainbox::service::ServiceError::Invalid(
                "Usage: ainbox admin prepare <http://127.0.0.1:port> <owner-only-new-html-file>",
            )),
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => {
                eprintln!(
                    "AInbox: local settings grant could not be prepared; verify origin, Windows credentials and owner-only output path"
                );
                ExitCode::FAILURE
            }
        };
    }
    if args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h") {
        println!("{USAGE}\n\n{}", ainbox::service::cli::USAGE);
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|command| {
        matches!(
            command.as_str(),
            "serve" | "serve-core" | "key" | "link-telegram-control"
        )
    }) {
        return ainbox::service::cli::run(&args).await;
    }
    let (mode, server, session_id) = match args.as_slice() {
        [server, session] => (ReadMode::Latest, server.as_str(), session.as_str()),
        [command, server, session] if command == "next" => (
            ReadMode::Next { diagnostics: false },
            server.as_str(),
            session.as_str(),
        ),
        [command, flag, server, session] if command == "next" && flag == "--diagnostics" => (
            ReadMode::Next { diagnostics: true },
            server.as_str(),
            session.as_str(),
        ),
        [command, server, session] if command == "pending" => {
            (ReadMode::Pending, server.as_str(), session.as_str())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    let password = match env::var("AINBOX_OPENCODE_PASSWORD") {
        Ok(password) => Some(password),
        Err(env::VarError::NotPresent) => None,
        Err(_) => {
            eprintln!("AINBOX_OPENCODE_PASSWORD must be valid Unicode");
            return ExitCode::FAILURE;
        }
    };
    let client = match OpenCodeClient::new(server, password.as_deref()) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("AInbox: {error}");
            return ExitCode::FAILURE;
        }
    };

    match read(&client, session_id, mode).await {
        Ok(Some(output)) => {
            let mut stdout = io::stdout().lock();
            if serde_json::to_writer_pretty(&mut stdout, &output).is_err()
                || writeln!(stdout).is_err()
            {
                eprintln!("AInbox: could not write the result");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("AInbox: successful execution has no supported final text");
            ExitCode::from(3)
        }
        Err(error) => {
            eprintln!("AInbox: {error}");
            ExitCode::FAILURE
        }
    }
}

enum ReadMode {
    Latest,
    Next { diagnostics: bool },
    Pending,
}

async fn read(
    client: &OpenCodeClient,
    session_id: &str,
    mode: ReadMode,
) -> Result<Option<serde_json::Value>, ReadError> {
    if matches!(mode, ReadMode::Pending) {
        return Ok(Some(serde_json::json!(
            client.pending_requests(session_id).await?
        )));
    }
    if let ReadMode::Next { diagnostics } = mode {
        let mut subscription = client.subscribe_completions(session_id).await?;
        if diagnostics {
            subscription.enable_diagnostics();
        }
        eprintln!(
            "AInbox: subscribed to session {session_id}; waiting for a new successful execution"
        );
        let completion = subscription.next_reply().await?;
        Ok(completion.reply.map(|reply| {
            serde_json::json!({
                "eventId": completion.event_id, "sessionId": session_id,
                "messageId": reply.message_id, "text": reply.text,
            })
        }))
    } else {
        Ok(client.latest_reply(session_id).await?.map(|reply| {
            serde_json::json!({
                "sessionId": session_id, "messageId": reply.message_id, "text": reply.text,
            })
        }))
    }
}
