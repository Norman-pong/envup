use std::collections::BTreeSet;

use clap::Args;
use serde_json::json;

use crate::app::Outcome;
use crate::config::{Store, lookup, managed_keys_for_platform, normalized};
use crate::credential::Backend;
use crate::error::Result;
use crate::platform::Platform;
use crate::{redact, secret};

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("requirements").required(true).multiple(true).args(["keys", "secret", "profile"])))]
pub struct CheckArgs {
    #[arg(
        value_delimiter = ',',
        help = "Required ordinary keys or scoped targets"
    )]
    keys: Vec<String>,
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "KEY",
        help = "Check registered private names without reading values"
    )]
    secret: Vec<String>,
    #[arg(long = "env", help = "Check bindings in ENV or ENV/PROJECT")]
    profile: Option<String>,
    #[arg(long)]
    pub json: bool,
}

pub(crate) fn check(store: &Store, args: CheckArgs, backend: &dyn Backend) -> Result<Outcome> {
    let (config, _, _lock) = store.read_snapshot()?;
    let profile = args
        .profile
        .as_deref()
        .map(|name| crate::scope::layer(&config, name))
        .transpose()?;
    let profile = profile.as_ref();
    let mut checks = Vec::new();
    let mut seen = BTreeSet::new();
    let mut check_name = |name: &str, private: bool| -> Result<()> {
        secret::validate_alias(name)?;
        if !seen.insert((normalized(name), private)) {
            return Ok(());
        }
        let status = if private {
            match lookup(&config.secrets, name).map(|k| &config.secrets[k]) {
                None => "missing",
                Some(binding) if secret::reminder(binding)? == "expired" => "expired",
                Some(binding) => secret::availability(binding, backend),
            }
        } else if lookup(&config.variables, name).is_some()
            || profile.is_some_and(|p| {
                lookup(&p.variables, name).is_some() || lookup(&p.secrets, name).is_some()
            })
        {
            "configured"
        } else {
            "missing"
        };
        checks.push((name.to_owned(), private, status));
        Ok(())
    };
    for key in &args.keys {
        check_name(key, false)?;
    }
    for source in args
        .secret
        .iter()
        .chain(profile.into_iter().flat_map(|p| p.secrets.values()))
    {
        check_name(source, true)?;
    }
    let ok = checks
        .iter()
        .all(|(_, _, status)| matches!(*status, "available" | "configured"));
    let output = if args.json {
        let checks = checks
            .iter()
            .map(|(key, private, status)| {
                json!({
                    "key": key, "private": private, "status": status,
                })
            })
            .collect::<Vec<_>>();
        format!("{}\n", json!({"schema": 1, "ok": ok, "checks": checks}))
    } else {
        checks
            .iter()
            .map(|(key, private, status)| {
                let kind = if *private { "secret" } else { "variable" };
                format!("{kind}\t{key}\t{status}\n")
            })
            .collect()
    };
    Ok(Outcome::plain(output).with_exit_code(if ok { 0 } else { 3 }))
}

pub(crate) fn audit(store: &Store, json_output: bool, fail_on_issues: bool) -> Result<Outcome> {
    let (config, state, _lock) = store.read_snapshot()?;
    let mut issues = Vec::new();
    let mut text = String::new();
    let mut record = |profile: Option<&str>, key: Option<&str>, issue: &str| {
        issues.push(json!({"scope": profile, "key": key, "issue": issue}));
        text.push_str(&format!(
            "{}\t{}\t{issue}\n",
            profile.unwrap_or("global"),
            key.unwrap_or("-")
        ));
    };
    for (key, value) in &config.variables {
        if config.sensitive.get(key) == Some(&true) || redact::looks_sensitive(key, value) {
            record(None, Some(key), "possible_plaintext_secret");
        }
    }
    for (name, profile) in &config.profiles {
        for (key, value) in &profile.variables {
            if redact::looks_sensitive(key, value) {
                record(Some(name), Some(key), "possible_plaintext_secret");
            }
        }
    }
    for (key, binding) in &config.secrets {
        let reminder = secret::reminder(binding)?;
        if reminder != "ok" {
            record(None, Some(key), reminder);
        }
        if config.shares.contains_key(key) {
            record(None, Some(key), "shared_session");
        } else if state
            .managed_keys
            .iter()
            .any(|name| normalized(name) == normalized(key))
        {
            record(None, Some(key), "session_cleanup_pending");
        }
    }
    if !state.credential_cleanup.is_empty() {
        record(None, None, "credential_cleanup_pending");
    }
    let ok = issues.is_empty();
    if json_output {
        text = format!("{}\n", json!({"schema": 1, "ok": ok, "issues": issues}));
    } else if ok {
        text.push_str("No audit findings.\n");
    }
    Ok(Outcome::plain(text).with_exit_code(if !ok && fail_on_issues { 3 } else { 0 }))
}

pub(crate) fn sync_preview(
    store: &Store,
    platform: &dyn Platform,
    json_output: bool,
) -> Result<Outcome> {
    let (config, state, _lock) = store.read_snapshot()?;
    let keys = managed_keys_for_platform(&config, &state, platform.keys_are_case_insensitive());
    let (set, unset): (Vec<_>, Vec<_>) = keys
        .into_iter()
        .partition(|key| config.variables.contains_key(key) || config.shares.contains_key(key));
    let session = platform.name();
    let message = if json_output {
        format!(
            "{}\n",
            json!({
                "schema": 1, "dry_run": true, "session": session, "set": set, "unset": unset, "shares": config.shares,
                "install_integration": true, "recovery_pending": state.dirty
            })
        )
    } else {
        format!(
            "Would apply to {session} and the integrated shell:\n  set: {}\n  unset: {}\nWould install or repair platform integration. No changes made.\n",
            set.join(", "),
            unset.join(", ")
        )
    };
    Ok(Outcome::plain(message))
}
