use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::error::ErrorKind;
use clap::{Parser, Subcommand};

use crate::app;
use crate::config::{Config, State, Store};
use crate::error::{Error, Result};
use crate::platform;
use crate::shell::{self, ShellKind, ShellSnapshot};

#[derive(Debug, Parser)]
#[command(
    name = "envup",
    version,
    about = "Synchronize environment variables across shells and user sessions",
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Set {
        key: String,
        #[arg(
            value_name = "VALUE",
            required_unless_present = "stdin",
            allow_hyphen_values = true
        )]
        value: Option<String>,
        #[arg(long, conflicts_with = "value")]
        stdin: bool,
    },
    Unset {
        key: String,
    },
    List {
        #[arg(long)]
        issues: bool,
    },
    #[command(about = "Install shell integration and synchronize platform integration")]
    Setup {
        #[arg(long, value_enum)]
        shell: Option<ShellKind>,
        #[arg(long)]
        dry_run: bool,
    },
    Sync,
    #[command(
        hide = true,
        about = "Print shell integration code without changing files (advanced)"
    )]
    Init {
        #[arg(value_enum)]
        shell: ShellKind,
    },
    ImportFish {
        path: PathBuf,
    },
}

pub fn main_entry() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let Some(first) = args.get(1).and_then(|arg| arg.to_str()) else {
        return run_normal(args);
    };
    match first {
        "__shell" => match run_shell(&args[2..], false) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_error(error),
        },
        "__shell-base64" => match run_shell(&args[2..], true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_error(error),
        },
        "__restore" => match run_restore() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_error(error),
        },
        _ => run_normal(args),
    }
}

fn run_normal(args: Vec<OsString>) -> ExitCode {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return ExitCode::from(code.clamp(0, 255) as u8);
        }
    };
    match run_command(cli, false) {
        Ok(outcome) => {
            print!("{}", outcome.message);
            ExitCode::SUCCESS
        }
        Err(error) => report_error(error),
    }
}

fn run_command(cli: Cli, shell_assisted: bool) -> Result<app::Outcome> {
    let store = Store::discover()?;
    let platform = platform::native();
    app::execute(cli.command, &store, platform.as_ref(), shell_assisted)
}

fn run_shell(args: &[OsString], base64_encoded: bool) -> Result<()> {
    let Some(kind) = args.first().and_then(|arg| arg.to_str()) else {
        return Err(Error::Message("__shell requires a shell name".to_owned()));
    };
    let kind = ShellKind::parse(kind)
        .ok_or_else(|| Error::Message(format!("unsupported shell: {kind}")))?;
    if base64_encoded && kind != ShellKind::Powershell {
        return Err(Error::Message(
            "Base64 shell payloads are only supported for PowerShell".to_owned(),
        ));
    }
    let store = Store::discover()?;

    if args.len() == 1 {
        let _lock = store.lock()?;
        let config = store.load_config()?;
        let state = store.load_state()?;
        let snapshot = startup_snapshot(&config, &state);
        write_shell_payload(kind, &snapshot, base64_encoded);
        return Ok(());
    }

    let mut command_args = vec![OsString::from("envup")];
    command_args.extend_from_slice(&args[1..]);
    let cli = match Cli::try_parse_from(command_args) {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            eprint!("{error}");
            return Ok(());
        }
        Err(_) => {
            return Err(Error::Message(
                "invalid command arguments; run `envup --help`".to_owned(),
            ));
        }
    };
    match cli.command {
        Command::Set { .. } | Command::Unset { .. } | Command::Sync => {}
        _ => {
            return Err(Error::Message(
                "the shell protocol only supports set, unset, and sync".to_owned(),
            ));
        }
    }

    let outcome = run_command(cli, true)?;
    eprint!("{}", outcome.message);
    if let Some(snapshot) = outcome.shell {
        write_shell_payload(kind, &snapshot, base64_encoded);
    }
    Ok(())
}

fn write_shell_payload(kind: ShellKind, snapshot: &ShellSnapshot, base64_encoded: bool) {
    let payload = shell::render(kind, snapshot);
    if base64_encoded {
        print!("{}", STANDARD.encode(payload));
    } else {
        print!("{payload}");
    }
}

fn startup_snapshot(config: &Config, state: &State) -> ShellSnapshot {
    let mut previous = state.managed_keys.clone();
    previous.extend(config.variables.keys().cloned());
    ShellSnapshot::new(config, &previous)
}

fn run_restore() -> Result<()> {
    let store = Store::discover()?;
    let platform = platform::native();
    app::restore(&store, platform.as_ref())
}

fn report_error(error: Error) -> ExitCode {
    eprintln!("error: {error}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_accepts_stdin_and_hyphenated_values() {
        let cli = Cli::try_parse_from(["envup", "set", "API_TOKEN", "--stdin"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Set {
                value: None,
                stdin: true,
                ..
            }
        ));

        let cli = Cli::try_parse_from(["envup", "set", "EDITOR", "--", "-nvim"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Set {
                value: Some(value),
                stdin: false,
                ..
            } if value == "-nvim"
        ));
    }

    #[test]
    fn set_rejects_missing_values_and_conflicting_input() {
        assert!(Cli::try_parse_from(["envup", "set", "EDITOR"]).is_err());
        assert!(Cli::try_parse_from(["envup", "set", "EDITOR", "nvim", "--stdin"]).is_err());
    }
}
