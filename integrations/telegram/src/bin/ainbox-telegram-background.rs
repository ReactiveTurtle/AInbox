//! Native Windows login entry. No shell, process launcher or registry self-repair.
#![cfg_attr(windows, windows_subsystem = "windows")]

use ainbox_telegram::{Error, secrets::WindowsSecrets, setup::Setup};
use std::{path::PathBuf, process::ExitCode};

fn state_directory(args: &[String]) -> Result<PathBuf, Error> {
    if args.len() != 3 || args[0] != "--state-dir" || args[2] != "serve" {
        return Err(Error::Configuration);
    }
    let path = PathBuf::from(&args[1]);
    if !path.is_absolute() || !path.is_dir() {
        return Err(Error::Configuration);
    }
    Ok(path)
}

async fn run() -> Result<(), Error> {
    // Validate the entire command before opening state or reading OS credentials.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let directory = state_directory(&args)?;
    let setup = Setup::open(&directory, None, WindowsSecrets).await?;
    // A Windows-subsystem process has no console. Do not treat inability to
    // register a console Ctrl+C handler as an instruction to stop the host.
    ainbox_telegram::server::serve(setup, |_| Ok(()), std::future::pending()).await
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_commands_and_paths_before_any_state_or_credentials_are_opened() {
        for args in [
            vec![],
            vec!["--help"],
            vec!["--state-dir", ".", "serve"],
            vec!["--state-dir", ".", "init"],
            vec!["--state-dir", ".", "serve", "extra"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(matches!(state_directory(&args), Err(Error::Configuration)));
        }
        let path = std::env::temp_dir();
        let args = vec![
            "--state-dir".into(),
            path.to_str().unwrap().into(),
            "serve".into(),
        ];
        assert_eq!(state_directory(&args).unwrap(), path);
    }
}
