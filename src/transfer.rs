use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;

use age::secrecy::SecretString;
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::{Zeroize, Zeroizing};

use crate::app::Outcome;
use crate::config::{Config, Secret, Store, lookup, normalized, read_prefix};
use crate::credential::{self, Backend};
use crate::error::{Error, Result};
use crate::secret;

const MAX_FILE: u64 = 32 * 1024 * 1024;

#[derive(Debug, Args)]
pub struct BackupArgs {
    #[arg(value_name = "NEW_FILE")]
    path: PathBuf,
    #[arg(
        long,
        help = "Read a backup passphrase from a protected non-terminal pipe"
    )]
    passphrase_stdin: bool,
}

#[derive(Debug, Args)]
pub struct RestoreArgs {
    pub path: PathBuf,
    #[arg(
        long,
        help = "Read a backup passphrase from a protected non-terminal pipe"
    )]
    pub passphrase_stdin: bool,
    #[arg(
        long,
        help = "Decrypt and validate without writing files or contacting a credential provider"
    )]
    pub dry_run: bool,
    #[arg(
        long,
        help = "Replace conflicting credentials and clear their local grants"
    )]
    pub replace: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    envup_backup: u32,
    records: Vec<Record>,
    bindings: Vec<Binding>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    scope: String,
    target: String,
    source: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    name: String,
    data: Data,
    login: bool,
    manual: bool,
    environment: Option<String>,
    note: Option<String>,
    expires: Option<String>,
    rotate_on: Option<String>,
}

#[derive(Serialize, Deserialize)]
enum Data {
    Native(String),
    External(String),
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Data::Native(v) = self {
            v.zeroize();
        }
    }
}

fn invalid() -> Error {
    Error::coded(
        "invalid_backup",
        "invalid, unsupported or damaged credential backup",
    )
}

fn passphrase(stdin: bool, confirm: bool) -> Result<SecretString> {
    let failed = || {
        Error::coded(
            "passphrase_required",
            "use a separate backup passphrase of at least 12 characters",
        )
    };
    let password = if stdin {
        if std::io::stdin().is_terminal() {
            return Err(failed());
        }
        Zeroizing::new(read_prefix(std::io::stdin().lock().take(4099)).map_err(|_| failed())?)
    } else {
        let p = Zeroizing::new(
            rpassword::prompt_password("Backup passphrase: ").map_err(|_| failed())?,
        );
        if confirm
            && p != Zeroizing::new(
                rpassword::prompt_password("Repeat backup passphrase: ").map_err(|_| failed())?,
            )
        {
            return Err(Error::coded(
                "confirmation_failed",
                "passphrases do not match",
            ));
        }
        p
    };
    if password.len() > 4096
        || password.trim().chars().count() < 12
        || password.chars().any(char::is_control)
    {
        return Err(failed());
    }
    Ok(SecretString::from(password.to_string()))
}

fn collect(config: &Config, backend: &dyn Backend) -> Result<Archive> {
    let mut records = Vec::new();
    for (name, s) in &config.secrets {
        let data = match s.source.strip_prefix("native:") {
            Some(id) => {
                let value = backend.get(id).map_err(|_| {
                    Error::coded(
                        "backup_failed",
                        "cannot read all native credentials; no backup written",
                    )
                })?;
                secret::validate_record(s, &value)?;
                Data::Native(value.to_string())
            }
            None => Data::External(s.source.clone()),
        };
        records.push(Record {
            name: name.clone(),
            data,
            login: s.login,
            manual: s.manual,
            environment: s.environment.clone(),
            note: s.note.clone(),
            expires: s.expires.clone(),
            rotate_on: s.rotate_on.clone(),
        });
    }
    let bindings = config
        .profiles
        .iter()
        .flat_map(|(name, p)| {
            p.secrets.iter().map(move |(target, source)| Binding {
                scope: name.clone(),
                target: target.clone(),
                source: source.clone(),
            })
        })
        .collect();
    Ok(Archive {
        envup_backup: 1,
        records,
        bindings,
    })
}

fn seal(archive: &Archive, password: SecretString) -> Result<Vec<u8>> {
    let plain = Zeroizing::new(serde_json::to_vec(archive).map_err(|_| invalid())?);
    let mut recipient = age::scrypt::Recipient::new(password);
    recipient.set_work_factor(18);
    let ciphertext = age::encrypt(&recipient, &plain)
        .map_err(|_| Error::coded("backup_failed", "cannot encrypt backup"))?;
    if ciphertext.len() as u64 > MAX_FILE {
        return Err(Error::coded("backup_too_large", "backup exceeds 32 MiB"));
    }
    Ok(ciphertext)
}

fn open(ciphertext: &[u8], password: SecretString) -> Result<Archive> {
    let mut identity = age::scrypt::Identity::new(password);
    identity.set_max_work_factor(18);
    let plain = Zeroizing::new(
        age::decrypt(&identity, ciphertext)
            .map_err(|_| Error::coded("decrypt_failed", "wrong passphrase or damaged backup"))?,
    );
    let archive: Archive = serde_json::from_slice(&plain).map_err(|_| invalid())?;
    if archive.envup_backup != 1 {
        return Err(invalid());
    }
    Ok(archive)
}

pub(crate) fn export(store: &Store, backend: &dyn Backend, args: BackupArgs) -> Result<Outcome> {
    if args.path.try_exists().unwrap_or(true) {
        return Err(Error::coded("backup_exists", "choose a new backup file"));
    }
    let password = passphrase(args.passphrase_stdin, true)?;
    let (config, _, guard) = store.read_snapshot()?;
    let archive = collect(&config, backend)?;
    drop(guard);
    let bytes = seal(&archive, password)?;
    crate::formats::write_new_file(&args.path, &bytes)?;
    Ok(Outcome::plain(format!(
        "Encrypted {} credentials and {} bindings. Local grants and sessions excluded.\n",
        archive.records.len(),
        archive.bindings.len()
    )))
}

pub(crate) fn import(store: &Store, backend: &dyn Backend, args: RestoreArgs) -> Result<Outcome> {
    let mut bytes = Vec::new();
    File::open(&args.path)
        .map_err(|_| invalid())?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid());
    }
    let archive = open(&bytes, passphrase(args.passphrase_stdin, false)?)?;
    restore(store, backend, &archive, &args)
}

struct RestorePlan<'a> {
    config: Config,
    writes: BTreeMap<String, &'a str>,
    stale: BTreeSet<String>,
    conflicts: Vec<String>,
    replacements: Vec<String>,
}

fn plan(mut config: Config, archive: &Archive, replace: bool) -> Result<RestorePlan<'_>> {
    let mut seen = BTreeSet::new();
    let mut writes = BTreeMap::new();
    let mut stale = BTreeSet::new();
    let mut conflicts = Vec::new();
    let mut replacements = Vec::new();
    for rec in &archive.records {
        secret::validate_alias(&rec.name).map_err(|_| invalid())?;
        if !seen.insert(normalized(&rec.name)) {
            return Err(invalid());
        }
        let name = lookup(&config.secrets, &rec.name)
            .unwrap_or(&rec.name)
            .to_owned();
        let source = match &rec.data {
            Data::Native(value) => {
                let id = secret::transaction::fresh_id()?;
                if writes.insert(id.clone(), value.as_str()).is_some() {
                    return Err(invalid());
                }
                format!("native:{id}")
            }
            Data::External(reference) => {
                credential::validate_external(reference).map_err(|_| invalid())?;
                reference.clone()
            }
        };
        let item = Secret {
            source,
            login: rec.login,
            manual: rec.manual,
            environment: rec.environment.clone(),
            note: rec.note.clone(),
            expires: rec.expires.clone(),
            rotate_on: rec.rotate_on.clone(),
        };
        secret::validate(&item).map_err(|_| invalid())?;
        if let Data::Native(value) = &rec.data {
            secret::validate_record(&item, value).map_err(|_| invalid())?;
        }
        config.ensure_environment(&item);
        if replace && config.shares.contains_key(&name) {
            return Err(Error::coded(
                "share_conflict",
                format!("unshare {name} locally before replacing its credential"),
            ));
        }
        if let Some(old) = config.secrets.insert(name.clone(), item) {
            if !replace {
                conflicts.push(name.clone());
            } else {
                replacements.push(name.clone());
            }
            config.grants.retain(|g| g.resource != name);
            if let Some(id) = old.source.strip_prefix("native:") {
                stale.insert(id.to_owned());
            }
        }
    }
    let mut targets = BTreeSet::new();
    for b in &archive.bindings {
        if !targets.insert((normalized(&b.scope), normalized(&b.target)))
            || !seen.contains(&normalized(&b.source))
        {
            return Err(invalid());
        }
        let source = lookup(&config.secrets, &b.source)
            .ok_or_else(invalid)?
            .to_owned();
        let scope = lookup(&config.profiles, &b.scope)
            .unwrap_or(&b.scope)
            .to_owned();
        let layer = config.profiles.entry(scope.clone()).or_default();
        if let Some(target) = lookup(&layer.secrets, &b.target) {
            if normalized(&layer.secrets[target]) != normalized(&source) {
                conflicts.push(format!("{scope}/{target}"));
            }
        } else {
            layer.secrets.insert(b.target.clone(), source);
        }
    }
    config.validate().map_err(|_| {
        Error::coded(
            "import_conflict",
            "backup conflicts with local variable names or scope definitions",
        )
    })?;
    Ok(RestorePlan {
        config,
        writes,
        stale,
        conflicts,
        replacements,
    })
}

fn restore(
    store: &Store,
    backend: &dyn Backend,
    archive: &Archive,
    args: &RestoreArgs,
) -> Result<Outcome> {
    let (config, mut state, _guard) = if args.dry_run {
        store.read_snapshot()?
    } else {
        let guard = store.lock()?;
        (store.load_config()?, store.load_state()?, Some(guard))
    };
    let grants_before = config.grants.len();
    let plan = plan(config, archive, args.replace)?;
    let names = archive
        .records
        .iter()
        .map(|rec| rec.name.as_str())
        .collect::<Vec<_>>();
    let targets = archive
        .bindings
        .iter()
        .map(|binding| format!("{}/{} -> {}", binding.scope, binding.target, binding.source))
        .collect::<Vec<_>>();
    let valid = plan.conflicts.is_empty();
    let grants_removed = if valid {
        grants_before - plan.config.grants.len()
    } else {
        0
    };
    let count = archive.records.len();
    let mapped = archive.bindings.len();
    if !args.dry_run {
        if !valid {
            return Err(Error::coded(
                "import_conflict",
                "credential or binding exists; inspect with --dry-run before explicitly replacing credentials",
            ));
        }
        state.credential_cleanup.extend(plan.writes.keys().cloned());
        state.credential_cleanup.extend(plan.stale.iter().cloned());
        store.save_state(&state)?;
        let failed = || {
            Error::coded(
                "restore_failed",
                "credential write or verification failed; original config kept. Run envup secret cleanup before retrying",
            )
        };
        for (id, value) in &plan.writes {
            backend.put(id, value).map_err(|_| failed())?;
            if backend.get(id).map_err(|_| failed())?.as_str() != *value {
                return Err(failed());
            }
        }
        store.save_config(&plan.config).map_err(|_| {
            Error::coded(
                "partial_failure",
                "configuration switch unconfirmed; inspect secret list, then run envup secret cleanup",
            )
        })?;
        for id in plan.writes.keys() {
            state.credential_cleanup.remove(id);
        }
        let mut failed = false;
        for id in &plan.stale {
            if backend.remove(id).is_ok() {
                state.credential_cleanup.remove(id);
            } else {
                failed = true;
            }
        }
        if store.save_state(&state).is_err() || failed {
            return Err(Error::coded(
                "cleanup_pending",
                "credentials restored; run envup secret cleanup",
            ));
        }
    }
    let report = if args.json {
        format!(
            "{}\n",
            json!({
                "schema": 1, "dry_run": args.dry_run, "ok": valid,
                "credentials": count, "bindings": mapped, "names": names, "targets": targets,
                "conflicts": plan.conflicts, "replacements": plan.replacements,
                "grants_imported": 0, "grants_removed": grants_removed
            })
        )
    } else {
        let action = if args.dry_run { "Preview" } else { "Restored" };
        format!(
            "{action}: {count} credentials {names:?}, {mapped} bindings {targets:?}. Replacements: {:?}. Conflicts: {:?}. Local grants to remove: {grants_removed}. Grant access locally.\n",
            plan.replacements, plan.conflicts
        )
    };
    Ok(Outcome::plain(report).with_exit_code(if valid { 0 } else { 1 }))
}
#[cfg(test)]
mod tests;
