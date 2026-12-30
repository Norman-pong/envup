use std::io::IsTerminal;

use clap::{Args, Subcommand};
use time::{Date, Duration, OffsetDateTime};
use zeroize::Zeroizing;

use crate::app::Outcome;
use crate::config::{
    Config, Secret, Store, lookup, read_prefix, validate_key, validate_note, validate_value,
};
use crate::credential::{self, Backend};
use crate::error::{Error, Result};
use crate::platform::Platform;

#[cfg(test)]
mod tests;
mod transaction;

#[derive(Debug, Default, Args)]
pub struct Metadata {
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
    #[command(about = "Register a read-only op:// or bw:// reference")]
    Link {
        key: String,
        reference: String,
        #[command(flatten)]
        metadata: Metadata,
    },
    #[command(about = "List names and reminder dates without contacting providers")]
    List {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Inspect credential metadata without requesting private values")]
    Status {
        key: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Remove a local credential or unlink an external reference")]
    Unset { key: String },
    #[command(
        about = "Move a plaintext variable to the system store and clear the managed session"
    )]
    Migrate {
        key: String,
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        metadata: Metadata,
    },
    #[command(about = "Retry pending credential deletions after an interrupted operation")]
    Cleanup,
}

impl SecretCommand {
    pub(crate) fn json_output(&self) -> bool {
        matches!(
            self,
            Self::List { json: true } | Self::Status { json: true, .. }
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
    validate_private(&value)?;
    Ok(value)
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
    let mut text = String::new();
    for (key, binding) in &config.secrets {
        if selected.is_some_and(|name| name != key) {
            continue;
        }
        let provider = if binding.source.starts_with("native:") {
            credential::native_name()
        } else if binding.source.starts_with("op://") {
            "1password"
        } else {
            "bitwarden"
        };
        let status = backend.map_or("unchecked", |b| availability(binding, b));
        let reminder = reminder(binding)?;
        entries.push(serde_json::json!({
            "key": key, "provider": provider, "status": status, "reminder": reminder,
            "expires": binding.expires, "rotate_on": binding.rotate_on,
        }));
        text.push_str(&format!(
            "{key}\t{provider}\t{status}\t{reminder}\texpires={}\trotate_on={}\n",
            binding.expires.as_deref().unwrap_or("-"),
            binding.rotate_on.as_deref().unwrap_or("-")
        ));
    }
    let pending = !state.credential_cleanup.is_empty();
    if json {
        let output =
            serde_json::json!({"schema": 1, "secrets": entries, "cleanup_pending": pending});
        text = format!("{output}\n");
    } else if pending {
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
    let transaction = transaction::Transaction { store, backend };
    match command {
        List { json } => inspect(store, None, json, None),
        Status { key, json } => inspect(store, key, json, Some(backend)),
        Set {
            key,
            stdin,
            confirm,
            metadata,
        } => {
            let value = input(&key, stdin, confirm)?;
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
        Unset { key } => transaction.unset(&key),
        Cleanup => transaction.cleanup(),
        Migrate {
            key,
            dry_run,
            metadata,
        } => transaction.migrate(&key, metadata, dry_run, platform, shell_assisted),
    }
}
