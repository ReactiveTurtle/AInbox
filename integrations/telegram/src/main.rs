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
  hub-connect <https://hub/> --key-stdin  Connect a NEW device profile (not a Bot token)
  hub-enroll <device-label>     Local hub owner: issue one device key (shown ONCE)
  hub-devices                  Local hub owner: list device identities (no keys)
  hub-revoke <device-id>        Local hub owner: revoke one device key
  hub-serve <http://127.0.0.1:port/> --polling-ownership-confirmed  Sole Bot ingress
  register                     Self-register Consumer once; initial grants empty
  pair --polling-ownership-confirmed  Issue one-use /start command (no getUpdates yet)
  poll-pair                    One long-poll attempt for the current challenge
  confirm <pairing-id> <user-id> <chat-id>  Confirm the displayed private candidate
  enable                       Explicitly enable NEW notifications (requires grants)
  pause                        Cancel not-started delivery parts
  run-once                     One explicit snapshot/delivery/cleanup tick
  run                          Continuous worker; Ctrl+C drains the current I/O and stops

This CLI does not install autostart. Managed replies require separate owner consent and grants.
No permission actions or core admin access. Stop run before changing setup/pause.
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
        "status" | "register" | "poll-pair" | "enable" | "pause" | "run-once" | "run" | "serve"
        | "hub-devices" => rest.is_empty(),
        "bot" => rest == ["--token-stdin"],
        "hub-connect" => rest.len() == 2 && rest[1] == "--key-stdin",
        "hub-enroll" | "hub-revoke" => rest.len() == 1,
        "hub-serve" => rest.len() == 2 && rest[1] == "--polling-ownership-confirmed",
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
        return ainbox_telegram::server::serve(
            setup,
            |binding| output(serde_json::json!({"state":"serving","control":binding})),
            async {
                let _ = tokio::signal::ctrl_c().await;
            },
        )
        .await;
    }
    let result=async {
        match command {
            "init"=>{},
            "hub-connect"=>{
                if std::io::stdin().is_terminal() {return Err(Error::Configuration);}
                let mut bytes=Vec::new();std::io::stdin().take(81).read_to_end(&mut bytes).map_err(|_|Error::Configuration)?;
                if bytes.len()>80 {return Err(Error::Configuration);}
                let key=String::from_utf8(bytes).map_err(|_|Error::Configuration)?;
                return output(setup.connect_hub(&rest[0],key.trim_end_matches(['\r','\n']).to_owned()).await?);
            },
            "hub-enroll"|"hub-revoke"|"hub-serve"|"hub-devices"=>{
                let hub=setup.hub().await?;
                if command=="hub-serve" {
                    return ainbox_telegram::hub::serve(hub,&rest[0],async{let _=tokio::signal::ctrl_c().await;}).await;
                }
                let result=async {
                    match command {
                        "hub-enroll"=>output(hub.enroll(&rest[0]).await?),
                        "hub-devices"=>output(hub.devices().await?),
                        _=>{hub.revoke(&rest[0]).await?;output(serde_json::json!({"revoked":true}))},
                    }
                }.await;
                hub.close().await?;
                return result;
            },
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
