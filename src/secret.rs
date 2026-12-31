use std::io::IsTerminal;

use clap::{Args, Subcommand};
use time::{Date, Duration, OffsetDateTime};
use zeroize::Zeroizing;

use crate::app::{Outcome, render_table};
use crate::cli::{secret_candidates, variable_candidates};
use crate::config::{
    Config, Secret, Store, lookup, read_prefix, validate_key, validate_note, validate_value,
};
use crate::credential::{self, Backend};
use crate::error::{Error, Result};
use crate::platform::Platform;

pub(crate) mod session;
#[cfg(test)]
mod tests;
pub(crate) mod transaction;

#[derive(Debug, Default, Args)]
pub struct Metadata {
    #[arg(long = "env", help = "Restrict injection to this environment")]
    pub(crate) environment: Option<String>,
    #[arg(long, help = "Block automatic injection of this credential")]
    manual: bool,
    #[arg(skip)]
    login: bool,
    #[arg(long, help = "Non-secret local note; never shown by secret commands")]
    note: Option<String>,
    #[arg(
        long,
        value_name = "YYYY-MM-DD",
        help = "Block use starting on this UTC date"
    )]
    expires: Option<String>,
    #[arg(long, value_name = "DAYS", value_parser = clap::value_parser!(u32).range(1..=36500), help = "Remind after this many days")]
    rotate_after: Option<u32>,
}

#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    #[command(about = "Save or rotate a private value using a hidden prompt")]
    Set {
        key: String,
        #[arg(
            long,
            help = "Pair this username with the password in one native login record"
        )]
        username: Option<String>,
        #[arg(long, conflicts_with_all=["stdin","confirm"],help="Generate and save a random 24-character value without displaying it")]
        generate: bool,
        #[arg(long, help = "Read from a protected pipe instead of the terminal")]
        stdin: bool,
        #[arg(
            long,
            conflicts_with = "stdin",
            help = "Prompt twice and require an exact match"
        )]
        confirm: bool,
        #[command(flatten)]
        metadata: Metadata,
    },
    #[command(about = "Show a private value on an interactive terminal after confirmation")]
    Get(ReadArgs),
    #[command(about = "Copy a private value after confirmation (clipboard may retain it)")]
    Copy(ReadArgs),
    #[command(about = "Write an encrypted local backup without overwriting an existing file")]
    Export(crate::transfer::BackupArgs),
    #[command(about = "Inspect or restore an encrypted local backup")]
    Import(crate::transfer::RestoreArgs),
    #[command(about = "Register a read-only op:// or bw:// reference")]
    Link {
        key: String,
        reference: String,
        #[command(flatten)]
        metadata: Metadata,
    },
    #[command(
        about = "List secrets offline; use `envup secret status` to check availability",
        after_help = "STATUS is unchecked because listing skips provider checks.\nREMINDER is ok when no expiration or rotation reminder is due."
    )]
    List {
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
    },
    #[command(about = "Inspect credential metadata without requesting private values")]
    Status {
        #[arg(add = clap_complete::ArgValueCandidates::new(secret_candidates))]
        key: Option<String>,
        #[arg(long, help = "Print a structured JSON result")]
        json: bool,
    },
    #[command(about = "Remove a local credential or unlink an external reference")]
    Unset {
        #[arg(add = clap_complete::ArgValueCandidates::new(secret_candidates))]
        key: String,
    },
    #[command(
        about = "Move a plaintext variable to the system store and clear the managed session"
    )]
    Migrate {
        #[arg(add = clap_complete::ArgValueCandidates::new(variable_candidates))]
        key: String,
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        metadata: Metadata,
    },
    #[command(about = "Confirm sharing one native credential with the entire user session")]
    Share {
        #[arg(add = clap_complete::ArgValueCandidates::new(secret_candidates))]
        key: String,
        #[arg(long)]
        dry_run: bool,
    },
    #[command(about = "Withdraw session sharing without deleting the credential")]
    Unshare {
        #[arg(add = clap_complete::ArgValueCandidates::new(secret_candidates))]
        key: String,
        #[arg(long)]
        dry_run: bool,
    },
    #[command(about = "Retry pending credential deletions after an interrupted operation")]
    Cleanup,
}

impl SecretCommand {
    pub(crate) fn json_output(&self) -> bool {
        matches!(
            self,
            Self::List { json: true }
                | Self::Status { json: true, .. }
                | Self::Import(crate::transfer::RestoreArgs { json: true, .. })
        )
    }
}

fn date(input: &str) -> Result<Date> {
    let invalid = || Error::coded("invalid_date", "expected a valid UTC date (YYYY-MM-DD)");
    if input.len() != 10
        || !input.is_ascii()
        || input.as_bytes()[4] != b'-'
        || input.as_bytes()[7] != b'-'
    {
        return Err(invalid());
    }
    let year = input[..4].parse().map_err(|_| invalid())?;
    let month = input[5..7]
        .parse::<u8>()
        .ok()
        .and_then(|m| m.try_into().ok())
        .ok_or_else(invalid)?;
    let day = input[8..].parse().map_err(|_| invalid())?;
    let parsed = Date::from_calendar_date(year, month, day).map_err(|_| invalid())?;
    if parsed.to_string() != input {
        return Err(invalid());
    }
    Ok(parsed)
}

fn today() -> Date {
    OffsetDateTime::now_utc().date()
}

impl Metadata {
    fn binding(self, source: String) -> Result<Secret> {
        let binding = Secret {
            source,
            manual: self.manual,
            login: self.login,
            environment: self.environment,
            note: self.note.filter(|s| !s.is_empty()),
            expires: self.expires,
            rotate_on: self
                .rotate_after
                .map(|days| (today() + Duration::days(days.into())).to_string()),
        };
        validate(&binding)?;
        Ok(binding)
    }
}

pub(crate) fn validate_alias(key: &str) -> Result<()> {
    validate_key(key).map_err(|_| Error::coded("invalid_key", "invalid private variable name"))
}

pub(crate) fn validate(secret: &Secret) -> Result<()> {
    if let Some(env) = &secret.environment {
        crate::profile::validate_label(env)?;
    }
    if secret.login && !secret.source.starts_with("native:") {
        return Err(Error::coded(
            "invalid_login",
            "login requires a local credential",
        ));
    }
    match secret.source.strip_prefix("native:") {
        Some(id) => credential::validate_id(id)?,
        None => credential::validate_external(&secret.source)?,
    }
    if let Some(note) = &secret.note {
        validate_note(note)?;
    }
    for input in [&secret.expires, &secret.rotate_on].into_iter().flatten() {
        date(input)?;
    }
    Ok(())
}

pub(crate) fn reminder(secret: &Secret) -> Result<&'static str> {
    let now = today();
    let expires = secret.expires.as_deref().map(date).transpose()?;
    let rotate_on = secret.rotate_on.as_deref().map(date).transpose()?;
    Ok(if expires.is_some_and(|d| d <= now) {
        "expired"
    } else if rotate_on.is_some_and(|d| d <= now) {
        "rotation_due"
    } else if expires.is_some_and(|d| d <= now + Duration::days(7)) {
        "expiring"
    } else {
        "ok"
    })
}

pub(crate) fn require<'a>(config: &'a Config, key: &str) -> Result<&'a Secret> {
    validate_alias(key)?;
    let name = lookup(&config.secrets, key)
        .ok_or_else(|| Error::coded("secret_not_found", "private variable is not registered"))?;
    let secret = &config.secrets[name];
    if reminder(secret)? == "expired" {
        return Err(Error::coded(
            "secret_expired",
            format!("{key} has expired; rotate it before use"),
        ));
    }
    Ok(secret)
}

pub(crate) fn resolve(
    config: &Config,
    key: &str,
    backend: &dyn Backend,
) -> Result<Zeroizing<String>> {
    let secret = require(config, key)?;
    let value = match secret.source.strip_prefix("native:") {
        Some(id) => backend.get(id)?,
        None => credential::external(&secret.source)?,
    };
    validate_record(secret, &value)?;
    Ok(value)
}

pub(crate) fn validate_record(secret: &Secret, value: &str) -> Result<()> {
    validate_private(value)?;
    if secret.login {
        split_login(value)?;
    }
    Ok(())
}

pub(crate) fn split_login(value: &str) -> Result<(&str, &str)> {
    value
        .split_once('\n')
        .filter(|(user, password)| {
            !user.is_empty() && !user.chars().any(char::is_control) && !password.is_empty()
        })
        .ok_or_else(|| {
            Error::coded(
                "invalid_login",
                "expected a username and non-empty password",
            )
        })
}

pub(crate) fn availability(secret: &Secret, backend: &dyn Backend) -> &'static str {
    match secret.source.strip_prefix("native:") {
        Some(id) => backend.status(id),
        None => credential::external_status(&secret.source),
    }
}

fn validate_private(value: &str) -> Result<()> {
    if value.is_empty() || validate_value(value).is_err() {
        return Err(Error::coded(
            "invalid_secret",
            "expected a nonempty private value without NUL",
        ));
    }
    Ok(())
}

pub(crate) fn prompt(key: &str) -> Result<Zeroizing<String>> {
    validate_alias(key)?;
    let value = Zeroizing::new(
        rpassword::prompt_password(format!("{key}: "))
            .map_err(|_| Error::coded("prompt_failed", "hidden input canceled or unavailable"))?,
    );
    validate_private(&value)?;
    Ok(value)
}

fn generate_value() -> Result<Zeroizing<String>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut random = Zeroizing::new([0u8; 24]);
    getrandom::fill(random.as_mut())
        .map_err(|_| Error::coded("random_failed", "cannot generate a private value"))?;
    let mut value = Zeroizing::new(String::with_capacity(random.len()));
    for byte in random.iter() {
        value.push(ALPHABET[usize::from(*byte & 63)] as char);
    }
    Ok(value)
}

fn input(key: &str, stdin: bool, confirm: bool) -> Result<Zeroizing<String>> {
    validate_alias(key)?;
    if stdin {
        if std::io::stdin().is_terminal() {
            return Err(Error::coded(
                "unsafe_input",
                "use the hidden prompt for terminal input",
            ));
        }
        let value = Zeroizing::new(
            read_prefix(std::io::stdin().lock())
                .map_err(|_| Error::coded("input_failed", "cannot read private value"))?,
        );
        validate_private(&value)?;
        return Ok(value);
    }
    let value = prompt(key)?;
    if confirm && value != prompt(key)? {
        return Err(Error::coded(
            "confirmation_failed",
            "private inputs did not match",
        ));
    }
    Ok(value)
}

pub(crate) fn storage(secret: &Secret) -> &'static str {
    if secret.source.starts_with("native:") {
        "native"
    } else if secret.source.starts_with("op://") {
        "1password"
    } else {
        "bitwarden"
    }
}

fn inspect(
    store: &Store,
    key: Option<String>,
    json: bool,
    backend: Option<&dyn Backend>,
) -> Result<Outcome> {
    if let Some(key) = &key {
        validate_alias(key)?;
    }
    let (config, state, _lock) = store.read_snapshot()?;
    let selected = key
        .as_deref()
        .map(|key| {
            lookup(&config.secrets, key)
                .ok_or_else(|| Error::coded("secret_not_found", format!("{key} is not registered")))
        })
        .transpose()?;
    let mut entries = Vec::new();
    let mut rows = Vec::new();
    for (key, binding) in &config.secrets {
        if selected.is_some_and(|name| name != key) {
            continue;
        }
        let provider = match storage(binding) {
            "native" => credential::native_name(),
            other => other,
        };
        let status = backend.map_or("unchecked", |b| availability(binding, b));
        let reminder = reminder(binding)?;
        let shared = config.shares.get(key);
        let kind = if binding.login { "login" } else { "value" };
        if json {
            entries.push(serde_json::json!({
                "key": key, "kind":kind, "shared":shared, "environment":binding.environment,"manual":binding.manual,"provider": provider, "status": status, "reminder": reminder,
                "expires": binding.expires, "rotate_on": binding.rotate_on,
            }));
        } else {
            rows.push(vec![
                key.clone(),
                kind.to_owned(),
                binding.environment.as_deref().unwrap_or("*").to_owned(),
                if shared.is_some() {
                    "shared"
                } else if binding.manual {
                    "manual"
                } else {
                    "explicit"
                }
                .to_owned(),
                provider.to_owned(),
                status.to_owned(),
                reminder.to_owned(),
                binding.expires.as_deref().unwrap_or("-").to_owned(),
                binding.rotate_on.as_deref().unwrap_or("-").to_owned(),
            ]);
        }
    }
    let pending = !state.credential_cleanup.is_empty();
    if json {
        let output =
            serde_json::json!({"schema": 1, "secrets": entries, "cleanup_pending": pending});
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    let mut text = if rows.is_empty() {
        "No secrets registered. Run `envup secret set KEY --confirm` to add one.\n".to_owned()
    } else {
        let headers = [
            "KEY",
            "TYPE",
            "ENV",
            "POLICY",
            "PROVIDER",
            "STATUS",
            "REMINDER",
            "EXPIRES",
            "ROTATE_ON",
        ];
        render_table(&rows, &headers)
    };
    if pending {
        text.push_str("Credential cleanup pending; run `envup secret cleanup`.\n");
    }
    Ok(Outcome::plain(text))
}

pub(crate) fn run(
    store: &Store,
    command: SecretCommand,
    platform: &dyn Platform,
    shell_assisted: bool,
    backend: &dyn Backend,
) -> Result<Outcome> {
    use SecretCommand::*;
    let transaction = transaction::Transaction {
        store,
        backend,
        delivery: session::Delivery {
            platform,
            shell: shell_assisted,
        },
    };
    match command {
        List { json } => inspect(store, None, json, None),
        Status { key, json } => inspect(store, key, json, Some(backend)),
        Get(args) => read(store, backend, args, false),
        Copy(args) => read(store, backend, args, true),
        Export(args) => crate::transfer::export(store, backend, args),
        Import(args) => crate::transfer::import(store, backend, args),
        Set {
            key,
            username,
            generate,
            stdin,
            confirm,
            mut metadata,
        } => {
            let mut value = if generate {
                validate_alias(&key)?;
                generate_value()?
            } else {
                input(&key, stdin, confirm)?
            };
            if let Some(user) = username {
                if user.is_empty() || user.chars().any(char::is_control) {
                    return Err(Error::coded("invalid_login", "invalid username"));
                }
                value = Zeroizing::new(format!("{user}\n{}", value.as_str()));
                metadata.login = true;
            }
            transaction.set(&key, metadata, &value)
        }
        Link {
            key,
            reference,
            metadata,
        } => {
            validate_alias(&key)?;
            credential::validate_external(&reference)?;
            transaction.link(&key, metadata.binding(reference)?)
        }
        Share { key, dry_run } => transaction.sharing(&key, true, dry_run),
        Unshare { key, dry_run } => transaction.sharing(&key, false, dry_run),
        Unset { key } => transaction.unset(&key),
        Cleanup => transaction.cleanup(),
        Migrate {
            key,
            dry_run,
            metadata,
        } => transaction.migrate(&key, metadata, dry_run, platform, shell_assisted),
    }
}

#[derive(Debug, Args)]
pub struct ReadArgs {
    #[arg(add = clap_complete::ArgValueCandidates::new(secret_candidates))]
    pub key: String,
    #[arg(long, help = "Select the username instead of the password for a login")]
    pub username: bool,
}

fn read(store: &Store, backend: &dyn Backend, args: ReadArgs, copy: bool) -> Result<Outcome> {
    use std::io::Write;
    if !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
        || !std::io::stderr().is_terminal()
    {
        return Err(Error::coded(
            "terminal_required",
            "use a private interactive terminal",
        ));
    }
    validate_alias(&args.key)?;
    let config = store.load_config()?;
    let binding = require(&config, &args.key)?;
    if args.username && !binding.login {
        return Err(Error::coded("invalid_login", "not a login record"));
    }
    let action = if copy {
        "copy to clipboard (may persist)"
    } else {
        "show on screen"
    };
    let reply = rpassword::prompt_password(format!("Type {} to {action}: ", args.key))
        .map_err(|_| Error::coded("input_failed", "cancelled"))?;
    if reply != args.key {
        return Err(Error::coded("confirmation_failed", "cancelled"));
    }
    let (latest, _, guard) = store.read_snapshot()?;
    if require(&latest, &args.key)? != binding {
        return Err(Error::coded(
            "secret_conflict",
            "binding changed; try again",
        ));
    }
    let value = resolve(&latest, &args.key, backend)?;
    drop(guard);
    let field = if binding.login {
        let (user, password) = split_login(&value)?;
        if args.username { user } else { password }
    } else {
        &value
    };
    if copy {
        clipboard(field)?;
        Ok(Outcome::plain(
            "Copied. Clear clipboard history when finished.\n".into(),
        ))
    } else {
        if field.chars().any(char::is_control) {
            return Err(Error::coded(
                "unsafe_display",
                "value contains control characters; use secret copy",
            ));
        }
        writeln!(std::io::stdout().lock(), "{field}")
            .map_err(|_| Error::coded("output_failed", "cannot display credential"))?;
        Ok(Outcome::plain(String::new()))
    }
}

fn clipboard(value: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use wait_timeout::ChildExt;
    let failed = || Error::coded("clipboard_failed", "clipboard unavailable or write failed");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/pbcopy");
    #[cfg(windows)]
    let mut cmd = {
        let root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(failed)?;
        let mut command =
            Command::new(root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        command.args(["-NoProfile","-NonInteractive","-Command","[Console]::InputEncoding = [Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())"]);
        command
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut cmd = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("/usr/bin/wl-copy")
    } else {
        let mut command = Command::new("/usr/bin/xclip");
        command.args(["-selection", "clipboard"]);
        command
    };
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    let mut pipe = child.stdin.take().expect("piped clipboard");
    let bytes = Zeroizing::new(value.as_bytes().to_vec());
    let writer = std::thread::spawn(move || pipe.write_all(&bytes));
    match child.wait_timeout(std::time::Duration::from_secs(5)) {
        Ok(Some(status)) if status.success() && matches!(writer.join(), Ok(Ok(()))) => Ok(()),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            Err(failed())
        }
    }
}
