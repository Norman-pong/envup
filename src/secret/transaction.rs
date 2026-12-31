use std::collections::BTreeSet;

use zeroize::Zeroizing;

use super::{Metadata, validate_alias, validate_private};
use crate::app::Outcome;
use crate::config::{Config, Secret, State, Store, lookup, normalized};
use crate::credential::Backend;
use crate::error::{Error, Result};
use crate::platform::Platform;
use crate::shell::ShellSnapshot;

const HISTORY: &str =
    "History, backups and running processes may retain the old plaintext; rotate it.\n";

pub(super) struct Transaction<'a> {
    pub(super) store: &'a Store,
    pub(super) backend: &'a dyn Backend,
    pub(super) delivery: super::session::Delivery<'a>,
}

pub(crate) fn fresh_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| Error::coded("random_failed", "cannot allocate a credential identifier"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn cleanup_pending() -> Error {
    Error::coded(
        "cleanup_pending",
        "binding saved; credential cleanup incomplete. Run `envup secret cleanup`.",
    )
}

fn unconfirmed() -> Error {
    Error::coded(
        "partial_failure",
        "cannot confirm binding update. Check `envup secret list`, then run `envup secret cleanup`; run `envup sync` if migration is pending.",
    )
}

impl Transaction<'_> {
    pub(super) fn link(&self, key: &str, binding: Secret) -> Result<Outcome> {
        let _lock = self.store.lock()?;
        let mut config = self.store.load_config()?;
        if lookup(&config.secrets, key).is_some() {
            return Err(Error::coded(
                "secret_conflict",
                "already registered; unset the existing binding before linking",
            ));
        }
        config.ensure_environment(&binding);
        config.secrets.insert(key.to_owned(), binding);
        self.store.save_config(&config)?;
        Ok(Outcome::plain(format!(
            "{key} linked; provider access unchecked.\n"
        )))
    }

    pub(super) fn set(&self, key: &str, metadata: Metadata, value: &str) -> Result<Outcome> {
        validate_private(value)?;
        let _lock = self.store.lock()?;
        let mut config = self.store.load_config()?;
        let mut state = self.store.load_state()?;
        let key = lookup(&config.secrets, key).unwrap_or(key).to_owned();
        if lookup(&config.variables, &key).is_some() {
            return Err(Error::coded(
                "secret_conflict",
                "already stored in plaintext; use `envup secret migrate`",
            ));
        }
        let id = fresh_id()?;
        let mut binding = metadata.binding(format!("native:{id}"))?;
        if let Some(old) = config.secrets.get(&key) {
            if old.login != binding.login
                || (old.environment.is_some()
                    && binding.environment.is_some()
                    && old.environment != binding.environment)
            {
                return Err(Error::coded(
                    "secret_conflict",
                    "cannot change credential kind or environment during rotation",
                ));
            }
            binding.environment = binding.environment.or_else(|| old.environment.clone());
            binding.manual |= old.manual;
        }
        if binding.manual {
            config.grants.retain(|g| g.resource != key);
        }
        super::validate_record(&binding, value)?;
        config.ensure_environment(&binding);
        let old = config.secrets.insert(key.clone(), binding);
        let previous = old
            .as_ref()
            .map(|binding| {
                binding.source.strip_prefix("native:").ok_or_else(|| {
                    Error::coded("secret_conflict", "unlink external reference first")
                })
            })
            .transpose()?;
        if let Some(previous) = previous {
            state.credential_cleanup.insert(previous.to_owned());
        }
        config.validate()?;
        self.store_verified(&mut state, &config, &key, value)?;
        let outcome = if config.shares.contains_key(&key) {
            self.save_projection(&config, &mut state, &key)?
        } else {
            self.store.save_config(&config).map_err(|_| unconfirmed())?;
            Outcome::plain(format!("{key} saved to the system credential store.\n"))
        };
        state.credential_cleanup.remove(&id);
        if let Some(previous) = previous {
            self.backend
                .remove(previous)
                .map_err(|_| cleanup_pending())?;
            state.credential_cleanup.remove(previous);
        }
        self.store
            .save_state(&state)
            .map_err(|_| cleanup_pending())?;
        Ok(outcome)
    }

    fn store_verified(
        &self,
        state: &mut State,
        config: &Config,
        key: &str,
        value: &str,
    ) -> Result<()> {
        let id = super::require(config, key)?
            .source
            .strip_prefix("native:")
            .ok_or_else(|| Error::coded("secret_conflict", "external references are read-only"))?;
        state.credential_cleanup.insert(id.to_owned());
        self.store.save_state(state)?;
        let verify = self
            .backend
            .put(id, value)
            .and_then(|()| super::resolve(config, key, self.backend));
        let failure = match verify {
            Ok(stored) if stored.as_str() == value => None,
            Ok(_) => Some("verification_failed"),
            Err(error) => Some(error.code()),
        };
        if let Some(code) = failure {
            return Err(Error::coded(
                code,
                "system credential write or verification failed; configuration unchanged. Run `envup secret cleanup` before retrying.",
            ));
        }
        Ok(())
    }

    pub(super) fn unset(&self, key: &str) -> Result<Outcome> {
        validate_alias(key)?;
        let _lock = self.store.lock()?;
        let mut config = self.store.load_config()?;
        let mut state = self.store.load_state()?;
        let Some(name) = lookup(&config.secrets, key).map(str::to_owned) else {
            if !state.credential_cleanup.is_empty() {
                return Err(Error::coded(
                    "cleanup_pending",
                    "binding absent; run `envup secret cleanup` to finish pending deletions",
                ));
            }
            return Ok(Outcome::plain(format!("{key} already absent.\n")));
        };
        if config.profiles.values().any(|p| {
            p.secrets
                .values()
                .any(|s| normalized(s) == normalized(&name))
        }) {
            return Err(Error::coded(
                "secret_in_use",
                format!("{name} is bound to an environment or project; remove the binding first"),
            ));
        }
        config.grants.retain(|g| g.resource != name);
        let mut outcome = Outcome::plain(format!("{name} removed.\n"));
        let shared = config.shares.remove(&name).is_some();
        let binding = config.secrets.remove(&name).expect("validated binding");
        if let Some(id) = binding.source.strip_prefix("native:") {
            state.credential_cleanup.insert(id.to_owned());
            if shared {
                outcome = self.save_projection(&config, &mut state, &name)?;
            } else {
                self.store.save_state(&state)?;
                self.store.save_config(&config).map_err(|_| unconfirmed())?;
            }
            self.backend.remove(id).map_err(|_| cleanup_pending())?;
            state.credential_cleanup.remove(id);
            self.store
                .save_state(&state)
                .map_err(|_| cleanup_pending())?;
        } else {
            self.store.save_config(&config)?;
        }
        Ok(outcome)
    }

    pub(super) fn cleanup(&self) -> Result<Outcome> {
        let _lock = self.store.lock()?;
        let config = self.store.load_config()?;
        let mut state = self.store.load_state()?;
        let live: BTreeSet<_> = config
            .secrets
            .values()
            .filter_map(|s| s.source.strip_prefix("native:"))
            .collect();
        state
            .credential_cleanup
            .retain(|id| !live.contains(id.as_str()) && self.backend.remove(id).is_err());
        self.store.save_state(&state)?;
        if !state.credential_cleanup.is_empty() {
            return Err(Error::coded(
                "cleanup_pending",
                "credential cleanup incomplete; restore system store access and retry",
            ));
        }
        Ok(Outcome::plain("Credential cleanup complete.\n".into()))
    }

    pub(super) fn migrate(
        &self,
        key: &str,
        metadata: Metadata,
        dry_run: bool,
        platform: &dyn Platform,
        shell_assisted: bool,
    ) -> Result<Outcome> {
        validate_alias(key)?;
        let (mut config, mut state, _lock) = if dry_run {
            self.store.read_snapshot()?
        } else {
            let lock = self.store.lock()?;
            (
                self.store.load_config()?,
                self.store.load_state()?,
                Some(lock),
            )
        };
        let name = lookup(&config.variables, key)
            .ok_or_else(|| {
                if lookup(&config.secrets, key).is_some() {
                    Error::coded(
                        "secret_conflict",
                        "already private; run `envup sync` to finish session cleanup",
                    )
                } else {
                    Error::coded(
                        "key_not_found",
                        format!("{key} is not a managed ordinary variable"),
                    )
                }
            })?
            .to_owned();
        let value = Zeroizing::new(config.variables.remove(&name).expect("validated variable"));
        validate_private(&value)?;
        config.notes.remove(&name);
        config.sensitive.remove(&name);
        let id = fresh_id()?;
        let binding = metadata.binding(format!("native:{id}"))?;
        config.ensure_environment(&binding);
        config.secrets.insert(name.clone(), binding);
        config.validate()?;
        super::require(&config, &name)?;
        if dry_run {
            return Ok(Outcome::plain(format!(
                "Would store and verify {name}, remove plaintext and its metadata, then clear {name} in {} and the integrated shell. No changes made.\n{HISTORY}",
                platform.name()
            )));
        }
        let executable = std::env::current_exe()
            .map_err(|_| Error::Message("cannot locate envup executable".into()))?;
        platform.preflight(self.store.paths()).map_err(|_| {
            Error::coded(
                "session_unavailable",
                "session unavailable; migration not started",
            )
        })?;
        self.store_verified(&mut state, &config, &name, &value)?;
        drop(value);
        let was_dirty = state.dirty;
        state.managed_keys.insert(name.clone());
        state.dirty = true;
        self.store.save_state(&state).map_err(|_| unconfirmed())?;
        self.store.save_config(&config).map_err(|_| unconfirmed())?;
        state.credential_cleanup.remove(&id);
        let cleared = platform.unset(&name).is_ok();
        let installed = platform
            .install(&config, self.store.paths(), &executable, true)
            .is_ok();
        if cleared && installed {
            state.dirty = was_dirty;
            if shell_assisted {
                state
                    .managed_keys
                    .retain(|key| normalized(key) != normalized(&name));
            }
        }
        let saved = self.store.save_state(&state).is_ok();
        if !(cleared && installed && saved) {
            return Err(Error::coded(
                "partial_failure",
                format!(
                    "{name} is private; session cleared={cleared}, integration updated={installed}, state saved={saved}; shell unchanged. Run `envup sync`{}. {HISTORY}",
                    if saved {
                        ""
                    } else {
                        " and `envup secret cleanup`"
                    }
                ),
            ));
        }
        let mut outcome = Outcome::plain(format!("{name} migrated; managed session cleared.\n"))
            .with_diagnostics(HISTORY.into());
        if shell_assisted {
            outcome.shell = Some(ShellSnapshot {
                values: Default::default(),
                unset: BTreeSet::from([name]),
            });
        } else {
            outcome.diagnostics.push_str(
                "Current shell was not updated; run `envup sync` in an integrated shell.\n",
            );
        }
        Ok(outcome)
    }
}
