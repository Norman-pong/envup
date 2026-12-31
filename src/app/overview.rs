use super::{Outcome, StatusEntry, executable, render_table, status_entry};
use crate::config::{Config, Secret, ShareTarget, State, Store, lookup_for_platform};
use crate::error::Result;
use crate::platform::Platform;
use std::collections::BTreeMap;

#[derive(serde::Serialize)]
struct Resource<'a> {
    key: &'a str,
    config: &'static str,
    kind: Option<&'static str>,
    storage: Option<&'static str>,
    delivery: &'static str,
    scope: Option<&'a str>,
    binding: Option<&'a str>,
    environment: Option<&'a str>,
    manual: bool,
    shared: Option<ShareTarget>,
    #[serde(flatten)]
    observation: StatusEntry,
}

impl<'a> Resource<'a> {
    fn new(
        key: &'a str,
        delivery: &'static str,
        secret: Option<&'a Secret>,
        observation: StatusEntry,
    ) -> Self {
        let configured = delivery != "unmanaged";
        let kind = match secret {
            Some(s) if s.login => "login",
            Some(_) => "secret",
            None => "variable",
        };
        Self {
            key,
            config: if configured { "present" } else { "absent" },
            kind: configured.then_some(kind),
            storage: configured.then(|| secret.map_or("config", crate::secret::storage)),
            delivery,
            scope: None,
            binding: None,
            environment: secret.and_then(|s| s.environment.as_deref()),
            manual: secret.is_some_and(|s| s.manual),
            shared: None,
            observation,
        }
    }

    fn cells(&self) -> Vec<String> {
        let mut scope = match self.scope {
            Some(name) if name.contains('/') => name.to_owned(),
            Some(name) => format!("env {name}"),
            None if self.manual => "private/manual".to_owned(),
            None => self.delivery.to_owned(),
        };
        if self.scope.is_none()
            && let Some(env) = self.environment
        {
            scope.push_str(&format!(" ({env})"));
        }
        let mut storage = self.storage.unwrap_or("-").to_owned();
        if self.kind == Some("login") {
            storage.push_str("/login");
        }
        vec![
            self.key.to_owned(),
            storage,
            scope,
            self.config.to_owned(),
            self.observation.process.to_owned(),
            self.observation.session.to_owned(),
        ]
    }
}

fn resources<'a>(
    config: &'a Config,
    state: &'a State,
    platform: &dyn Platform,
    filter: Option<&'a str>,
) -> Vec<Resource<'a>> {
    let insensitive = platform.keys_are_case_insensitive();
    let matches = |key: &str| {
        filter.is_none_or(|name| key == name || insensitive && key.eq_ignore_ascii_case(name))
    };
    let mut names = BTreeMap::new();
    for key in state
        .managed_keys
        .iter()
        .chain(config.variables.keys())
        .chain(config.secrets.keys())
    {
        if matches(key) {
            let id = if insensitive {
                key.to_ascii_uppercase()
            } else {
                key.clone()
            };
            names.insert(id, key.as_str());
        }
    }
    let mut rows = Vec::new();
    for key in names.into_values() {
        let secret = config.secrets.get(key);
        let shared = config.shares.get(key).copied();
        let delivery = if shared.is_some() {
            "shared"
        } else if secret.is_some() {
            "private"
        } else if config.variables.contains_key(key) {
            "global"
        } else {
            "unmanaged"
        };
        let mut row = Resource::new(
            key,
            delivery,
            secret,
            status_entry(config, state, platform, key),
        );
        row.shared = shared;
        rows.push(row);
    }

    for (scope, profile) in &config.profiles {
        for key in profile
            .variables
            .keys()
            .chain(profile.secrets.keys())
            .filter(|k| matches(k))
        {
            let binding = profile
                .secrets
                .get(key)
                .and_then(|source| lookup_for_platform(&config.secrets, source, insensitive));
            let mut row = Resource::new(
                key,
                "scoped",
                binding.map(|alias| &config.secrets[alias]),
                StatusEntry {
                    process: "n/a",
                    session: "n/a",
                    session_error: None,
                    pending: false,
                    issue: false,
                },
            );
            row.scope = Some(scope);
            row.binding = binding;
            rows.push(row);
        }
    }
    if rows.is_empty()
        && let Some(key) = filter
    {
        rows.push(Resource::new(
            key,
            "unmanaged",
            None,
            status_entry(config, state, platform, key),
        ));
    }
    rows
}

pub(super) fn snapshot(
    store: &Store,
    platform: &dyn Platform,
    key: Option<&str>,
    json: bool,
    config: &Config,
    state: &State,
) -> Result<Outcome> {
    let integration_ok = matches!(
        platform.integration_status(config, store.paths(), &executable()?),
        Ok(None)
    );
    let variables = resources(config, state, platform, key);
    let cleanup_pending = !state.credential_cleanup.is_empty();
    let issues = state.dirty
        || cleanup_pending
        || !integration_ok
        || variables.iter().any(|row| row.observation.issue);
    if json {
        let output = serde_json::json!({
            "schema": 1,
            "platform": platform.name(),
            "issues": issues,
            "recovery_pending": state.dirty,
            "credential_cleanup_pending": cleanup_pending,
            "integration": { "ok": integration_ok },
            "variables": variables,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    let mut output = format!(
        "Integration: {}\nRecovery pending: {}\n",
        if integration_ok { "ok" } else { "issue" },
        if state.dirty { "yes" } else { "no" },
    );
    if cleanup_pending {
        output.push_str("Credential cleanup pending. Check `envup secret list`.\n");
    }
    if variables.is_empty() {
        output.push_str("No managed resources.\n");
    } else {
        let rows = variables.iter().map(Resource::cells).collect::<Vec<_>>();
        output.push_str(&render_table(
            &rows,
            &["KEY", "STORAGE", "SCOPE", "CONFIG", "PROCESS", "SESSION"],
        ));
        for row in &variables {
            if let (Some(scope), Some(binding)) = (row.scope, row.binding) {
                output.push_str(&format!("  {scope}  {} <- {binding}\n", row.key));
            }
            if row.observation.pending {
                output.push_str(&format!("Pending sync for {}.\n", row.key));
            }
        }
        if variables.iter().any(|row| row.shared.is_some()) {
            output.push_str(
                "Shared values marked present were observed, without checking the store.\nStart apps normally. In `envup exec`, select credentials explicitly.\n",
            );
        }
        if variables.iter().any(|row| row.delivery == "private") {
            output.push_str(
                "Private keys normally show cleared. Check with `envup secret status KEY`.\n",
            );
        }
        if variables.iter().any(|row| row.scope.is_some()) {
            output.push_str("Scoped keys apply on demand. Their session columns show n/a.\n");
        }
    }
    Ok(Outcome::plain(output))
}
