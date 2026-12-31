use super::transaction::Transaction;
use crate::app::Outcome;
use crate::config::{Config, ShareTarget, State, lookup};
use crate::credential::Backend;
use crate::error::{Error, Result};
use crate::platform::Platform;
use crate::shell::ShellSnapshot;
use std::io::IsTerminal;
use zeroize::Zeroizing;

pub(super) struct Delivery<'a> {
    pub platform: &'a dyn Platform,
    pub shell: bool,
}

fn warning(key: &str, target: ShareTarget) -> String {
    let risk = match target {
        ShareTarget::Launchd => "launchctl setenv briefly includes the value in its arguments.",
        ShareTarget::Systemd => {
            "The systemd user manager exposes the value to environment queries."
        }
        ShareTarget::WindowsPlaintextRegistry => {
            "Windows persists a plaintext copy in HKCU\\Environment, including across sign-outs."
        }
    };
    format!(
        "Share {key} with the user session? Other applications and agents can read it without grants. {risk} Unsharing cannot revoke copies in running processes."
    )
}

fn consent(key: &str, target: ShareTarget) -> Result<()> {
    eprintln!("{}", warning(key, target));
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err(Error::coded(
            "terminal_required",
            "confirm sharing in an interactive terminal",
        ));
    }
    confirm(key, target, &mut |text: &str| {
        rpassword::prompt_password(text)
            .map_err(|_| Error::coded("confirmation_failed", "sharing canceled"))
    })
}

fn confirm(
    key: &str,
    target: ShareTarget,
    ask: &mut impl FnMut(&str) -> Result<String>,
) -> Result<()> {
    if ask(&format!("Retype {key} to confirm (hidden): "))? != key
        || (target == ShareTarget::WindowsPlaintextRegistry
            && ask("Allow the persistent plaintext registry copy? Type REGISTRY (hidden): ")?
                != "REGISTRY")
    {
        return Err(Error::coded("confirmation_failed", "sharing canceled"));
    }
    Ok(())
}

pub(crate) fn project(
    config: &Config,
    key: &str,
    backend: &dyn Backend,
    platform: &dyn Platform,
) -> Result<Zeroizing<String>> {
    let result = super::resolve(config, key, backend).and_then(|value| {
        platform.share(key, &value)?;
        if platform.get(key)?.as_deref() != Some(value.as_str()) {
            return Err(Error::coded(
                "verification_failed",
                "session did not retain the shared value",
            ));
        }
        Ok(value)
    });
    result.map_err(|e| {
        let cleanup = if platform.unset(key).is_err() {
            "old session copy may remain"
        } else {
            "session copy cleared"
        };
        Error::coded(
            "partial_failure",
            format!(
                "cannot share {key} ({}); {cleanup}. Check the credential store and run envup sync",
                e.code()
            ),
        )
    })
}

impl Transaction<'_> {
    pub(super) fn sharing(&self, key: &str, enable: bool, dry_run: bool) -> Result<Outcome> {
        self.sharing_with(key, enable, dry_run, consent)
    }

    pub(super) fn sharing_with(
        &self,
        key: &str,
        enable: bool,
        dry_run: bool,
        consent: impl FnOnce(&str, ShareTarget) -> Result<()>,
    ) -> Result<Outcome> {
        super::validate_alias(key)?;
        let (snapshot, _, guard) = self.store.read_snapshot()?;
        drop(guard);
        let name = lookup(&snapshot.secrets, key).ok_or_else(|| {
            Error::coded("secret_not_found", "private variable is not registered")
        })?;
        let target = ShareTarget::local();
        let mut config = snapshot.clone();
        if enable {
            config.shares.insert(name.to_owned(), target);
        } else if config.shares.remove(name).is_none() {
            return Ok(Outcome::plain(format!(
                "{name} already private. Run envup sync if cleanup is pending.\n"
            )));
        }
        config.validate()?;
        if dry_run {
            let plan = if enable {
                warning(name, target)
            } else {
                format!("Remove {name} from this session and keep the credential.")
            };
            return Ok(Outcome::plain(format!(
                "{plan}\nDry run: no changes made.\n"
            )));
        }
        if enable {
            consent(name, target)?;
        }
        let _lock = self.store.lock()?;
        if self.store.load_config()? != snapshot {
            return Err(Error::coded(
                "binding_changed",
                "binding changed during confirmation; review and retry",
            ));
        }
        let mut state = self.store.load_state()?;
        if enable {
            self.delivery.platform.preflight(self.store.paths())?;
            super::resolve(&config, name, self.backend)?;
        }
        let outcome = self.save_projection(&config, &mut state, name)?;
        self.store.save_state(&state).map_err(|_| {
            Error::coded(
                "partial_failure",
                "cannot checkpoint session update; run envup sync",
            )
        })?;
        Ok(outcome)
    }

    pub(super) fn save_projection(
        &self,
        config: &Config,
        state: &mut State,
        key: &str,
    ) -> Result<Outcome> {
        let platform = self.delivery.platform;
        let recovering = state.dirty;
        state.managed_keys.insert(key.into());
        state.dirty = true;
        self.store.save_state(state)?;
        self.store.save_config(config).map_err(|_| {
            Error::coded(
                "partial_failure",
                "check saved sharing policy and run envup sync; check secret cleanup",
            )
        })?;
        let shared = config.shares.contains_key(key);
        let mut snapshot = ShellSnapshot {
            values: Default::default(),
            unset: Default::default(),
        };
        if shared {
            let value = project(config, key, self.backend, platform)?;
            if self.delivery.shell {
                snapshot.values.insert(key.into(), value.to_string());
            }
        } else {
            if platform.unset(key).is_err() || !matches!(platform.get(key), Ok(None)) {
                return Err(Error::coded(
                    "partial_failure",
                    "sharing revoked but session cleanup unconfirmed; run envup sync and check secret cleanup",
                ));
            }
            snapshot.unset.insert(key.into());
        }
        let executable = std::env::current_exe()
            .map_err(|_| Error::coded("partial_failure", "cannot locate envup; run envup sync"))?;
        platform.install(config,self.store.paths(),&executable,recovering).map_err(|_| {
            Error::coded(
                "partial_failure",
                "session changed but integration repair failed; run envup sync and check secret cleanup",
            )
        })?;
        if self.delivery.shell && !shared {
            state.managed_keys.remove(key);
        }
        state.dirty = recovering;
        let action = if shared {
            "shared with this user session"
        } else if config.secrets.contains_key(key) {
            "no longer shared; credential retained"
        } else {
            "removed from this session"
        };
        let current = if self.delivery.shell {
            ""
        } else {
            " Current shell not updated."
        };
        let mut outcome = Outcome::plain(format!(
            "{key} {action}.{current} Restart existing consumers, including background services.\n"
        ));
        outcome.shell = self.delivery.shell.then_some(snapshot);
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_requires_an_independent_plaintext_confirmation() {
        for (answers, expected) in [
            (vec!["wrong"], false),
            (vec!["TEST", "NO"], false),
            (vec!["TEST", "REGISTRY"], true),
        ] {
            let mut answers = answers.into_iter();
            let result = confirm("TEST", ShareTarget::WindowsPlaintextRegistry, &mut |_| {
                Ok(answers.next().unwrap().into())
            });
            assert_eq!(result.is_ok(), expected);
            assert_eq!(answers.next(), None);
        }
        assert!(warning("TEST", ShareTarget::WindowsPlaintextRegistry).contains("plaintext"));
    }
}
