use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::CompletionCandidate;
use clap_complete::env::EnvCompleter;

use crate::app;
use crate::config::{Config, State, Store, managed_keys_for_platform};
use crate::error::{Error, Result};
use crate::formats::{ExportArgs, ImportArgs};
use crate::platform;
use crate::secret::SecretCommand;
use crate::shell::{self, ShellKind, ShellSnapshot};

#[derive(Debug, Parser)]
#[command(
    name = "envup",
    version,
    about = "Manage local environments and credentials for people and agents",
    arg_required_else_help = true,
    after_help = "Typical workflow:\n  envup setup\n  envup set EDITOR nvim\n  envup status\n  envup list\n  envup sync"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Set an environment variable")]
    Set {
        #[command(flatten)]
        scope: crate::scope::Scope,
        #[arg(help = "Variable name")]
        key: String,
        #[arg(
            value_name = "VALUE",
            required_unless_present_any = ["stdin", "note"],
            allow_hyphen_values = true,
            help = "Literal value to set"
        )]
        value: Option<String>,
        #[arg(
            long,
            conflicts_with = "value",
            help = "Read plaintext until EOF; use `envup secret set` for passwords"
        )]
        stdin: bool,
        #[arg(
            long,
            value_name = "TEXT",
            help = "Set a note; an empty note clears it"
        )]
        note: Option<String>,
    },
    #[command(about = "Remove a managed environment variable")]
    Unset {
        #[command(flatten)]
        scope: crate::scope::Scope,
        #[arg(
            help = "Variable name",
            add = clap_complete::ArgValueCandidates::new(variable_candidates)
        )]
        key: String,
    },
    #[command(about = "Print one managed environment variable")]
    Get {
        #[command(flatten)]
        scope: crate::scope::Scope,
        #[arg(
            help = "Variable name",
            add = clap_complete::ArgValueCandidates::new(variable_candidates)
        )]
        key: String,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
        #[arg(
            long,
            help = "Print the exact value without masking or a trailing newline"
        )]
        reveal: bool,
    },
    #[command(about = "Show all resources, scopes and session status without values or writes")]
    Status {
        #[arg(
            value_name = "KEY",
            help = "Inspect this name across global, private and scoped definitions",
            add = clap_complete::ArgValueCandidates::new(resource_candidates)
        )]
        key: Option<String>,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
    },
    #[command(
        about = "Run one command with explicit credentials or project settings (advanced)",
        after_help = "Start applications normally to use session-shared variables.
exec filters registered credential names, including session-shared keys.
Select each credential explicitly. --clean and --env start with an empty environment.
--keep cannot inherit credential names. Agent selection requires matching project grants.

  envup exec --secret API_TOKEN -- program
  envup exec --env dev --project app --agent alice --use TOKEN --dry-run -- program"
    )]
    Exec(crate::exec::ExecArgs),
    #[command(
        about = "Manage private credentials and optional user session sharing",
        arg_required_else_help = true,
        after_help = "Secrets are private by default. Only explicitly shared values enter the user session.
Review with `envup secret share KEY --dry-run`. Use `envup secret unshare KEY` to withdraw.
Sharing lets other applications and agents read a value without grants. Windows persists a plaintext registry copy.
`get --reveal` only reads ordinary variables.

Save and check a credential:
  envup secret set API_TOKEN --confirm
  envup secret status API_TOKEN

After sharing, start applications normally. To select a key for one command:
  envup exec --secret API_TOKEN -- program

Use a different variable name or pass the value on stdin:
  envup exec --secret TOKEN=API_TOKEN -- program
  envup exec --stdin-from API_TOKEN -- program"
    )]
    Secret {
        #[command(subcommand)]
        command: SecretCommand,
    },
    #[command(about = "Grant one declared agent use of a credential in one project")]
    Grant(crate::scope::Grant),
    #[command(about = "Revoke future credential use for one declared agent")]
    Revoke(crate::scope::Grant),
    #[command(about = "List local grants without credential values")]
    Grants {
        #[arg(long)]
        json: bool,
    },
    #[command(
        name = "env",
        about = "Manage environments and projects (ENV or ENV/PROJECT)"
    )]
    Profile {
        #[command(subcommand)]
        command: crate::profile::ProfileCommand,
    },
    #[command(about = "Compare two environments or projects without showing values")]
    Diff {
        left: String,
        right: String,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "View local activity or check for plaintext and rotation issues")]
    Audit {
        #[command(flatten)]
        filters: crate::audit::Filters,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        fail_on_issues: bool,
    },
    #[command(about = "Check required variable names and credential metadata")]
    Check(crate::inspection::CheckArgs),
    #[command(about = "Print a configuration template for ssh, postgres, openai, github or docker")]
    Template { name: String },
    #[command(about = "List global values and sync diagnostics. Use status for all resources")]
    List {
        #[command(flatten)]
        scope: crate::scope::Scope,
        #[arg(long, help = "Show only synchronization issues")]
        issues: bool,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
        #[arg(long, help = "Exit with status 3 when synchronization issues exist")]
        fail_on_issues: bool,
    },
    #[command(about = "Print version information")]
    Version,
    #[command(about = "Install shell integration and synchronize platform integration")]
    Setup {
        #[arg(
            long,
            value_enum,
            add = clap_complete::ArgValueCandidates::new(ShellKind::value_candidates),
            help = "Shell integration to install"
        )]
        shell: Option<ShellKind>,
        #[arg(long, help = "Preview changes without writing")]
        dry_run: bool,
    },
    #[command(about = "Apply persistent config to the platform session")]
    Sync {
        #[arg(long, help = "Preview changes without writing or revealing values")]
        dry_run: bool,
        #[arg(long, requires = "dry_run")]
        json: bool,
    },
    #[command(
        hide = true,
        about = "Print shell integration code without changing files (advanced)"
    )]
    Init {
        #[arg(
            value_enum,
            add = clap_complete::ArgValueCandidates::new(ShellKind::value_candidates)
        )]
        shell: ShellKind,
    },
    #[command(
        about = "Import environment variables from a shell file, TOML, JSON or dotenv",
        arg_required_else_help = true
    )]
    Import {
        #[command(subcommand)]
        command: ImportCommand,
    },
    #[command(about = "Export ordinary variables (plaintext by default)")]
    Export(ExportArgs),
    #[command(about = "Remove envup integration and managed session variables")]
    Uninstall {
        #[arg(
            long,
            value_enum,
            add = clap_complete::ArgValueCandidates::new(ShellKind::value_candidates),
            help = "Shell integration to remove"
        )]
        shell: Option<ShellKind>,
        #[arg(long, help = "Preview changes without writing")]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    #[command(about = "Import literal set -gx KEY VALUE assignments from a Fish file")]
    Fish {
        #[arg(value_hint = clap::ValueHint::FilePath, help = "Fish environment file")]
        path: PathBuf,
        #[arg(long, help = "Skip standalone fish_add_path lines with warnings")]
        skip_path: bool,
        #[arg(long, help = "Preview the import without writing")]
        dry_run: bool,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
    },
    #[command(about = "Import literal export KEY=VALUE assignments from a Bash file")]
    Bash {
        #[arg(value_hint = clap::ValueHint::FilePath, help = "Bash environment file")]
        path: PathBuf,
        #[arg(long, help = "Preview the import without writing")]
        dry_run: bool,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
    },
    #[command(about = "Import literal export KEY=VALUE assignments from a Zsh file")]
    Zsh {
        #[arg(value_hint = clap::ValueHint::FilePath, help = "Zsh environment file")]
        path: PathBuf,
        #[arg(long, help = "Preview the import without writing")]
        dry_run: bool,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
    },
    #[command(about = "Import an envup TOML config")]
    Toml(ImportArgs),
    #[command(about = "Import JSON")]
    Json(ImportArgs),
    #[command(about = "Import literal dotenv assignments")]
    Dotenv(ImportArgs),
}

impl Command {
    fn json_output(&self) -> bool {
        match self {
            Self::Get { json, .. }
            | Self::Status { json, .. }
            | Self::List { json, .. }
            | Self::Sync { json, .. }
            | Self::Diff { json, .. }
            | Self::Grants { json }
            | Self::Audit { json, .. } => *json,
            Self::Exec(args) => args.json,
            Self::Check(args) => args.json,
            Self::Secret { command } => command.json_output(),
            Self::Profile { command } => command.json_output(),
            Self::Import { command } => command.json_output(),
            _ => false,
        }
    }
}

impl ImportCommand {
    fn json_output(&self) -> bool {
        match self {
            Self::Fish { json, .. } | Self::Bash { json, .. } | Self::Zsh { json, .. } => *json,
            Self::Toml(args) | Self::Json(args) | Self::Dotenv(args) => args.json,
        }
    }
}

fn completion_config() -> Config {
    Store::discover()
        .and_then(|store| store.load_config())
        .unwrap_or_default()
}

pub(crate) fn variable_candidates() -> Vec<CompletionCandidate> {
    completion_config()
        .variables
        .into_keys()
        .map(CompletionCandidate::new)
        .collect()
}

fn resource_candidates() -> Vec<CompletionCandidate> {
    let config = completion_config();
    let keys = config.variables.keys().chain(config.secrets.keys()).chain(
        config
            .profiles
            .values()
            .flat_map(|profile| profile.variables.keys().chain(profile.secrets.keys())),
    );
    keys.collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(CompletionCandidate::new)
        .collect()
}

pub(crate) fn secret_candidates() -> Vec<CompletionCandidate> {
    completion_config()
        .secrets
        .into_keys()
        .map(CompletionCandidate::new)
        .collect()
}

pub fn completion(kind: ShellKind) -> Result<String> {
    let completer: &dyn EnvCompleter = match kind {
        ShellKind::Fish => &clap_complete::env::Fish,
        ShellKind::Bash => &clap_complete::env::Bash,
        ShellKind::Zsh => &clap_complete::env::Zsh,
        ShellKind::Powershell => &clap_complete::env::Powershell,
    };
    let executable = std::env::current_exe()
        .map_err(|error| Error::Message(format!("cannot locate envup for completion: {error}")))?;
    let executable = executable.to_str().ok_or_else(|| {
        Error::Message("the envup executable path must be valid UTF-8".to_owned())
    })?;
    let mut output = Vec::new();
    completer
        .write_registration("ENVUP_COMPLETE", "envup", "envup", executable, &mut output)
        .map_err(|error| Error::Message(format!("cannot generate shell completion: {error}")))?;
    let output = String::from_utf8(output).expect("clap completion output must be UTF-8");
    if kind != ShellKind::Powershell {
        return Ok(output);
    }
    let legacy = r#"        $args += " ''";"#;
    if output.matches(legacy).count() != 1 {
        return Err(Error::Message(
            "unexpected PowerShell completion registration".to_owned(),
        ));
    }
    Ok(output.replacen(
        legacy,
        r#"        if ($null -eq $PSNativeCommandArgumentPassing -or $PSNativeCommandArgumentPassing -eq 'Legacy') {
            $args += ' ''""''';
        } else {
            $args += " ''";
        }"#,
        1,
    ))
}

pub fn main_entry() -> i32 {
    let args: Vec<OsString> = std::env::args_os().collect();
    if std::env::var_os("ENVUP_COMPLETE").is_some() {
        let current_dir = std::env::current_dir().ok();
        match clap_complete::CompleteEnv::with_factory(Cli::command)
            .var("ENVUP_COMPLETE")
            .try_complete(args.clone(), current_dir.as_deref())
        {
            Ok(true) => return 0,
            Ok(false) => {}
            Err(error) => return report_clap_error(error),
        }
    }
    let Some(first) = args.get(1).and_then(|arg| arg.to_str()) else {
        return run_normal(args);
    };
    match first {
        "__shell" => match run_shell(&args[2..], false) {
            Ok(()) => 0,
            Err(error) => report_error(error),
        },
        "__shell-base64" => match run_shell(&args[2..], true) {
            Ok(()) => 0,
            Err(error) => report_error(error),
        },
        "__restore" => match run_restore() {
            Ok(()) => 0,
            Err(error) => report_error(error),
        },
        _ => run_normal(args),
    }
}

fn run_normal(args: Vec<OsString>) -> i32 {
    let private = match args.get(1).and_then(|s| s.to_str()) {
        Some("secret") => args.len() > 2,
        Some("exec" | "check" | "env" | "grant" | "revoke") => true,
        _ => false,
    };
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) if private && error.use_stderr() => {
            eprintln!(
                "error: invalid arguments; see command help. Use a prompt or --stdin for private values."
            );
            return error.exit_code();
        }
        Err(error) => return report_clap_error(error),
    };
    let json = cli.command.json_output();
    match run_command(cli, false) {
        Ok(outcome) => {
            print!("{}", outcome.message);
            eprint!("{}", outcome.diagnostics);
            outcome.exit_code.unwrap_or_default()
        }
        Err(error) => report_error_with_json(error, json),
    }
}

fn run_command(cli: Cli, shell_assisted: bool) -> Result<app::Outcome> {
    let store = Store::discover()?;
    let platform = platform::native();
    let event = crate::audit::request(&cli.command);
    crate::audit::record(&store, event, || {
        app::execute(cli.command, &store, platform.as_ref(), shell_assisted)
    })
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

    if std::io::stdout().is_terminal() {
        return Err(Error::coded(
            "shell_required",
            "use the installed shell integration",
        ));
    }
    if args.len() == 1 {
        let _lock = store.lock()?;
        let config = store.load_config()?;
        let state = store.load_state()?;
        let mut snapshot = startup_snapshot(
            &config,
            &state,
            platform::native().keys_are_case_insensitive(),
        );
        if !config.shares.is_empty() {
            let event = crate::audit::shell_shares(&config);
            let result = crate::audit::record(&store, Some(event), || {
                let mut unavailable = false;
                for key in config.shares.keys() {
                    match crate::secret::resolve(&config, key, &crate::credential::Native) {
                        Ok(value) => {
                            snapshot.values.insert(key.clone(), value.to_string());
                        }
                        Err(_) => {
                            snapshot.unset.insert(key.clone());
                            unavailable = true;
                        }
                    }
                }
                Ok(app::Outcome::plain(String::new()).with_exit_code(i32::from(unavailable)))
            })?;
            if result.exit_code == Some(1) {
                eprintln!(
                    "warning: unavailable shared credentials cleared from this shell; unlock the credential store and run envup sync"
                );
            }
        }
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
        Command::Set { .. }
        | Command::Unset { .. }
        | Command::Sync { .. }
        | Command::Secret {
            command:
                SecretCommand::Migrate { .. }
                | SecretCommand::Share { .. }
                | SecretCommand::Unshare { .. }
                | SecretCommand::Set { .. }
                | SecretCommand::Unset { .. },
        } => {}
        _ => {
            return Err(Error::Message(
                "the shell protocol only supports set, unset, sync and secret mutations".to_owned(),
            ));
        }
    }

    let outcome = run_command(cli, true)?;
    eprint!("{}", outcome.message);
    eprint!("{}", outcome.diagnostics);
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

fn startup_snapshot(config: &Config, state: &State, case_insensitive: bool) -> ShellSnapshot {
    let previous = managed_keys_for_platform(config, state, case_insensitive);
    ShellSnapshot::new(config, &previous)
}

fn run_restore() -> Result<()> {
    let store = Store::discover()?;
    let platform = platform::native();
    crate::audit::record(&store, Some(crate::audit::login_restore()), || {
        app::restore(&store, platform.as_ref())?;
        Ok(app::Outcome::plain(String::new()))
    })
    .map(|_| ())
}

fn report_clap_error(error: clap::Error) -> i32 {
    let code = error.exit_code();
    let _ = error.print();
    code
}

fn report_error_with_json(error: Error, json: bool) -> i32 {
    if !json {
        return report_error(error);
    }
    let output = serde_json::json!({
        "schema": 1,
        "ok": false,
        "error": {
            "code": error.code(),
            "message": error.to_string(),
        }
    });
    eprintln!("{output}");
    1
}

fn report_error(error: Error) -> i32 {
    eprintln!("error: {error}");
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_completion_bypasses_the_shell_wrapper() {
        let output = completion(ShellKind::Powershell).unwrap();
        let executable = std::env::current_exe().unwrap();
        let executable = executable.to_str().unwrap();
        let executable = executable.replace('\\', "\\\\");
        assert!(output.contains(&executable), "{output}");
    }

    #[test]
    fn powershell_completion_preserves_empty_words_for_legacy_windows() {
        let output = completion(ShellKind::Powershell).unwrap();
        assert!(output.contains("$args += ' ''\"\"''';"), "{output}");
        assert!(
            output.contains("$PSNativeCommandArgumentPassing"),
            "{output}"
        );
    }

    #[test]
    fn dynamic_completion_follows_command_metadata() {
        let mut command = clap::Command::new("envup")
            .subcommand(clap::Command::new("internal").hide(true))
            .subcommand(
                clap::Command::new("future-command").arg(
                    clap::Arg::new("future-option")
                        .long("future-option")
                        .action(clap::ArgAction::SetTrue),
                ),
            );
        let top = clap_complete::engine::complete(
            &mut command,
            vec![OsString::from("envup"), OsString::from("")],
            1,
            None,
        )
        .unwrap();
        assert!(
            top.iter()
                .any(|candidate| candidate.get_value() == "future-command")
        );
        assert!(
            !top.iter()
                .any(|candidate| candidate.get_value() == "internal")
        );

        let options = clap_complete::engine::complete(
            &mut command,
            vec![
                OsString::from("envup"),
                OsString::from("future-command"),
                OsString::from(""),
            ],
            2,
            None,
        )
        .unwrap();
        assert!(
            options
                .iter()
                .any(|candidate| candidate.get_value() == "--future-option")
        );
    }

    #[test]
    fn startup_snapshot_normalizes_platform_aliases() {
        for (old, new) in [("Path", "PATH"), ("PATH", "Path")] {
            let mut config = Config::default();
            config.variables.insert(new.to_owned(), "value".to_owned());
            let mut state = State::default();
            state.managed_keys.insert(old.to_owned());

            let snapshot = startup_snapshot(&config, &state, true);
            assert_eq!(snapshot.values[new], "value");
            assert!(snapshot.unset.is_empty(), "{old} -> {new}");

            let snapshot = startup_snapshot(&config, &state, false);
            assert!(snapshot.unset.contains(old));
        }
    }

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

        let cli =
            Cli::try_parse_from(["envup", "set", "EDITOR", "--note", "Default editor"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Set {
                value: None,
                stdin: false,
                note: Some(note),
                ..
            } if note == "Default editor"
        ));

        let cli = Cli::try_parse_from(["envup", "set", "EDITOR", "--note="]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Set {
                value: None,
                note: Some(note),
                ..
            } if note.is_empty()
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
        assert!(Cli::try_parse_from(["envup", "set", "EDITOR", "--note"]).is_err());
        assert!(Cli::try_parse_from(["envup", "set", "EDITOR", "nvim", "--stdin"]).is_err());
    }
}
