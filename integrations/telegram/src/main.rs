//! Local operational commands and explicitly started continuous Consumer worker.
use ainbox_telegram::{Error, secrets::WindowsSecrets, setup::Setup};
use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

const HELP: &str = "ainbox-telegram --state-dir <absolute-owned-directory> <command>
Commands:
  init <http://127.0.0.1:port/>  Create a separate adapter profile (no network)
  status                       Read local setup state (no credentials/network)
  configure-control <http://127.0.0.1:port> --key-stdin  Offline OS-store control link
  serve                        Explicit managed control server and single delivery worker
  bot --token-stdin             Verify/store bot token from redirected stdin only
  register                     Self-register Consumer once; initial grants empty
  pair --polling-ownership-confirmed  Issue one-use /start command (no getUpdates yet)
  poll-pair                    One long-poll attempt for the current challenge
  confirm <pairing-id> <user-id> <chat-id>  Confirm the displayed private candidate
  enable                       Explicitly enable NEW notifications (requires grants)
  pause                        Cancel not-started delivery parts
  run-once                     One explicit snapshot/delivery/cleanup tick
  run                          Continuous worker; Ctrl+C drains the current I/O and stops

No autostart, replies, permissions or core admin access. Stop run before changing setup/pause.
Never pass a bot/Consumer token in arguments or environment variables.
";

fn now() -> Result<i64, Error> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Unavailable)
}
fn output(value: impl serde::Serialize) -> Result<(), Error> {
    writeln!(
        std::io::stdout().lock(),
        "{}",
        serde_json::to_string(&value).map_err(|_| Error::Storage)?
    )
    .map_err(|_| Error::Unavailable)
}
async fn run() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] {
        print!("{HELP}");
        return Ok(());
    }
    if args.len() < 3 || args[0] != "--state-dir" {
        return Err(Error::Configuration);
    }
    let directory = PathBuf::from(&args[1]);
    if !directory.is_absolute() || !directory.is_dir() {
        return Err(Error::Configuration);
    }
    let command = args[2].as_str();
    let rest = &args[3..];
    // Validate ALL argument shapes before opening any state or reading a secret.
    let valid = match command {
        "init" => rest.len() == 1,
        "status" | "register" | "poll-pair" | "enable" | "pause" | "run-once" | "run" | "serve" => {
            rest.is_empty()
        }
        "bot" => rest == ["--token-stdin"],
        "configure-control" => rest.len() == 2 && rest[1] == "--key-stdin",
        "pair" => rest == ["--polling-ownership-confirmed"],
        "confirm" => {
            rest.len() == 3
                && rest[1..]
                    .iter()
                    .all(|v| v.parse::<i64>().is_ok_and(|id| id > 0))
        }
        _ => false,
    };
    if !valid {
        return Err(Error::Configuration);
    }
    if command == "status" {
        return output(Setup::<WindowsSecrets>::read_status(&directory, now()?)?);
    }
    let mut setup = Setup::open(
        &directory,
        if command == "init" {
            Some(rest[0].as_str())
        } else {
            None
        },
        WindowsSecrets,
    )
    .await?;
    if command == "serve" {
        return serve(setup).await;
    }
    let result=async {
        match command {
            "init"=>{},
            "configure-control"=>{
                if std::io::stdin().is_terminal() { return Err(Error::Configuration); }
                let mut bytes=Vec::new();std::io::stdin().take(130).read_to_end(&mut bytes).map_err(|_|Error::Configuration)?;
                if bytes.len()>129 { return Err(Error::Configuration); }
                let key=String::from_utf8(bytes).map_err(|_|Error::Configuration)?;
                return output(setup.configure_control(&rest[0],key.trim_end_matches(['\r','\n']).to_owned()).await?);
            },
            "bot"=>{
                if std::io::stdin().is_terminal() {return Err(Error::Configuration);}
                let mut bytes=Vec::new();std::io::stdin().take(259).read_to_end(&mut bytes).map_err(|_|Error::Configuration)?;
                if bytes.len()>258 {return Err(Error::Configuration);}
                let token=String::from_utf8(bytes).map_err(|_|Error::Configuration)?;
                setup.connect_bot(token.trim_end_matches(['\r','\n']).to_owned()).await?;
            },
            "register"=>{let id=setup.register_consumer().await?;output(serde_json::json!({"consumerId":id,"registered":true,"grantsAutomaticallyAssigned":false}))?;},
            "pair"=>return output(setup.begin_pairing(true,now()?).await?),
            "poll-pair"=>return output(setup.poll_pairing(now()?).await?),
            "confirm"=>setup.confirm_pairing(&rest[0],rest[1].parse().map_err(|_|Error::Configuration)?,rest[2].parse().map_err(|_|Error::Configuration)?,now()?).await?,
            "enable"|"pause"|"run-once"|"run"=>{
                let mut adapter=setup.adapter().await?;
                let operation=async {
                    if command=="run" {
                        let (sender,receiver)=tokio::sync::watch::channel(false);
                        let signal=tokio::spawn(async move {let result=tokio::signal::ctrl_c().await;let _=sender.send(true);result});
                        let outcome=ainbox_telegram::runner::run_until(&mut adapter,receiver,|event|output(event)).await;
                        signal.abort();
                        let signal_failed=matches!(signal.await,Ok(Err(_)));
                        outcome?;
                        if signal_failed {return Err(Error::Unavailable);}
                        output(serde_json::json!({"state":"stopped"}))
                    } else if command=="run-once" {
                        let r=adapter.tick().await?;
                        output(serde_json::json!({"report":r,"delivery":adapter.status().await?}))
                    } else {adapter.set_enabled(command=="enable",now()?).await?;output(serde_json::json!({"enabled":command=="enable"}))}
                }.await;
                adapter.close().await?;
                operation?;
            },
            _=>return Err(Error::Configuration),
        }
        output(setup.status(now()?).await?)
    }.await;
    setup.close().await?;
    result
}
async fn serve(setup: Setup<WindowsSecrets>) -> Result<(), Error> {
    let prepared = async {
        let (binding, control) = setup.control_server().await?;
        let address = binding
            .control_origin
            .strip_prefix("http://")
            .ok_or(Error::Configuration)?;
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok::<_, Error>((binding, control, listener))
    }
    .await;
    let (binding, control, listener) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            setup.close().await?;
            return Err(error);
        }
    };
    let (manager, worker) = ainbox_telegram::manager::Manager::start(setup).await?;
    let outcome = async {
        let routes = control.with_manager(manager.clone())?.routes();
        output(serde_json::json!({"state":"serving","control":binding}))?;
        axum::serve(listener, routes)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|_| Error::Unavailable)
    }
    .await;
    let stopped = manager.shutdown().await;
    let joined = worker.await.map_err(|_| Error::Unavailable)?;
    outcome.and(stopped).and(joined)
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
