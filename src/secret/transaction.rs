use std::collections::BTreeSet;

use super::{Metadata, validate_alias, validate_private};
use crate::app::Outcome;
use crate::config::{Config, Secret, State, Store, lookup};
use crate::credential::Backend;
use crate::error::{Error, Result};
pub(super) struct Transaction<'a> {
    pub(super) store: &'a Store,
    pub(super) backend: &'a dyn Backend,
}

fn fresh_id() -> Result<String> {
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
        "cannot confirm binding update. Check `envup secret list`, then run `envup secret cleanup`.",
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
                "already stored in plaintext",
            ));
        }
        let id = fresh_id()?;
        let binding = metadata.binding(format!("native:{id}"))?;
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
        self.store.save_config(&config).map_err(|_| unconfirmed())?;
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
        Ok(Outcome::plain(format!(
            "{key} saved to the system credential store.\n"
        )))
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
        let binding = config.secrets.remove(&name).expect("validated binding");
        if let Some(id) = binding.source.strip_prefix("native:") {
            state.credential_cleanup.insert(id.to_owned());
            self.store.save_state(&state)?;
            self.store.save_config(&config).map_err(|_| unconfirmed())?;
            self.backend.remove(id).map_err(|_| cleanup_pending())?;
            state.credential_cleanup.remove(id);
            self.store
                .save_state(&state)
                .map_err(|_| cleanup_pending())?;
        } else {
            self.store.save_config(&config)?;
        }
        Ok(Outcome::plain(format!("{name} removed.\n")))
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
}
