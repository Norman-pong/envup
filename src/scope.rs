use std::collections::BTreeSet;

use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::Outcome;
use crate::config::{Config, Profile, Store, lookup, normalized, validate_key, validate_value};
use crate::error::{Error, Result};
use crate::profile::validate_label;

#[derive(Args, Debug, Default)]
pub struct Scope {
    #[arg(
        long,
        help = "Select an environment without changing the global session"
    )]
    pub env: Option<String>,
    #[arg(
        long,
        requires = "env",
        help = "Select a project within the environment"
    )]
    pub project: Option<String>,
}

pub fn path(env: &str, project: Option<&str>) -> Result<String> {
    validate_label(env)?;
    if let Some(project) = project {
        validate_label(project)?;
        Ok(format!("{env}/{project}"))
    } else {
        Ok(env.to_owned())
    }
}

impl Scope {
    pub fn name(&self) -> Result<Option<String>> {
        self.env
            .as_deref()
            .map(|e| path(e, self.project.as_deref()))
            .transpose()
    }
}

pub(crate) fn layer(config: &Config, name: &str) -> Result<Profile> {
    let find = |s: &str| lookup(&config.profiles, s).map(|key| &config.profiles[key]);
    let mut profile = find(name)
        .ok_or_else(|| {
            Error::coded(
                "profile_not_found",
                "environment or project is not configured",
            )
        })?
        .clone();
    if let Some((env, _)) = name.split_once('/')
        && let Some(parent) = find(env)
    {
        for (key, value) in &parent.variables {
            if lookup(&profile.variables, key).is_none() {
                profile.variables.insert(key.clone(), value.clone());
            }
        }
        for (key, value) in &parent.secrets {
            if lookup(&profile.secrets, key).is_none() {
                profile.secrets.insert(key.clone(), value.clone());
            }
        }
    }
    Ok(profile)
}

pub(crate) fn update(
    store: &Store,
    name: &str,
    key: &str,
    value: Option<String>,
) -> Result<Outcome> {
    validate_key(key)?;
    if let Some(value) = &value {
        validate_value(value)?;
    }
    let _lock = store.lock()?;
    let mut config = store.load_config()?;
    let name = lookup(&config.profiles, name).unwrap_or(name).to_owned();
    let action = if let Some(value) = value {
        let scope = config.profiles.entry(name.clone()).or_default();
        let target = lookup(&scope.variables, key).unwrap_or(key).to_owned();
        scope.variables.insert(target, value);
        "saved"
    } else {
        let scope = config
            .profiles
            .get_mut(&name)
            .ok_or_else(|| Error::coded("profile_not_found", "unknown scope"))?;
        let target = lookup(&scope.variables, key)
            .ok_or_else(|| Error::coded("key_not_found", "no local value in this scope"))?
            .to_owned();
        scope.variables.remove(&target);
        "removed"
    };
    store.save_config(&config)?;
    Ok(Outcome::plain(format!(
        "{name}: {key} {action}. Global session unchanged.\n"
    )))
}

pub(crate) fn inspect(
    store: &Store,
    name: &str,
    selected: Option<&str>,
    json_output: bool,
    reveal: bool,
) -> Result<Outcome> {
    let config = store.load_config()?;
    let profile = layer(&config, name)?;
    let selected = selected
        .map(|key| {
            lookup(&profile.variables, key)
                .map(str::to_owned)
                .ok_or_else(|| {
                    Error::coded(
                        "key_not_found",
                        "ordinary variable missing from selected scope",
                    )
                })
        })
        .transpose()?;
    let local = &config.profiles[lookup(&config.profiles, name).expect("validated scope")];
    let plain = Config {
        variables: profile.variables,
        ..Default::default()
    };
    let mut rows = Vec::new();
    let mut entries = Vec::new();
    for (key, value) in &plain.variables {
        if selected.as_deref().is_some_and(|k| k != key) {
            continue;
        }
        let scope = if lookup(&local.variables, key).is_some() {
            name
        } else {
            name.split('/').next().unwrap_or(name)
        };
        let sensitive = crate::redact::is_sensitive(&plain, key, value);
        let shown = crate::redact::display_single_value(&plain, key, value);
        if json_output {
            let item = json!({"schema":1,"scope":scope,"key":key,"value":if reveal || !sensitive{value}else{&shown},"sensitive":sensitive});
            if selected.is_some() {
                return Ok(Outcome::plain(format!("{item}\n")));
            }
            entries.push(item);
        } else if selected.is_some() {
            return Ok(Outcome::plain(if reveal {
                value.clone()
            } else {
                format!("{shown}\n")
            }));
        } else {
            rows.push(vec![scope.to_owned(), key.clone(), shown]);
        }
    }
    Ok(Outcome::plain(if json_output {
        format!("{}\n", json!({"schema":1,"variables":entries}))
    } else {
        crate::app::render_table(&rows, &["SCOPE", "KEY", "VALUE"])
    }))
}

#[derive(Args, Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub resource: String,
    #[arg(long)]
    pub env: String,
    #[arg(long)]
    pub project: String,
    #[arg(
        long,
        help = "Declared local agent label, not an authenticated identity"
    )]
    pub agent: String,
}

pub(crate) fn denied() -> Error {
    Error::coded(
        "access_denied",
        "credential use denied for this environment, project or agent",
    )
}

impl Grant {
    pub(crate) fn validate(&self, config: &Config) -> Result<()> {
        validate_label(&self.agent)?;
        let name = path(&self.env, Some(&self.project))?;
        let secret = config.secrets.get(&self.resource).ok_or_else(denied)?;
        if secret.manual
            || !config.profiles.contains_key(&name)
            || secret
                .environment
                .as_ref()
                .is_some_and(|e| normalized(e) != normalized(&self.env))
        {
            return Err(denied());
        }
        Ok(())
    }
}

pub(crate) fn change(store: &Store, mut grant: Grant, allow: bool) -> Result<Outcome> {
    let _lock = store.lock()?;
    let mut config = store.load_config()?;
    grant.resource = lookup(&config.secrets, &grant.resource)
        .ok_or_else(denied)?
        .to_owned();
    let name = path(&grant.env, Some(&grant.project))?;
    if let Some(canonical) = lookup(&config.profiles, &name) {
        let (env, project) = canonical.split_once('/').expect("project scope");
        grant.env = env.to_owned();
        grant.project = project.to_owned();
    }
    if allow {
        config
            .profiles
            .entry(format!("{}/{}", grant.env, grant.project))
            .or_default();
        grant.validate(&config)?;
        config.grants.insert(grant);
    } else {
        config.grants.remove(&grant);
    }
    store.save_config(&config)?;
    Ok(Outcome::plain(
        if allow {
            "Use granted.\n"
        } else {
            "Use revoked for future requests. Delivered values and sessions are unchanged.\n"
        }
        .into(),
    ))
}

pub(crate) fn grants(store: &Store, json_output: bool) -> Result<Outcome> {
    let grants = store.load_config()?.grants;
    if json_output {
        return Ok(Outcome::plain(format!(
            "{}\n",
            json!({"schema":1,"grants":grants})
        )));
    }
    let rows = grants
        .into_iter()
        .map(|g| vec![g.env, g.project, g.agent, g.resource])
        .collect::<Vec<_>>();
    Ok(Outcome::plain(crate::app::render_table(
        &rows,
        &["ENV", "PROJECT", "AGENT", "RESOURCE"],
    )))
}

pub(crate) fn authorize(
    config: &Config,
    scope: Option<&str>,
    agent: Option<&str>,
    sources: &BTreeSet<String>,
) -> Result<()> {
    if let Some(a) = agent {
        validate_label(a)?;
        if !scope.is_some_and(|s| s.contains('/')) {
            return Err(denied());
        }
    }
    for source in sources {
        let name = lookup(&config.secrets, source).ok_or_else(|| {
            Error::coded("secret_not_found", "private variable is not registered")
        })?;
        let secret = &config.secrets[name];
        if secret.manual
            || secret.environment.as_ref().is_some_and(|env| {
                !scope.is_some_and(|s| {
                    normalized(s.split('/').next().unwrap_or(s)) == normalized(env)
                })
            })
        {
            return Err(denied());
        }
        if let Some(a) = agent
            && !config.grants.iter().any(|g| {
                g.resource == name
                    && g.agent == a
                    && scope.is_some_and(|s| {
                        normalized(&format!("{}/{}", g.env, g.project)) == normalized(s)
                    })
            })
        {
            return Err(denied());
        }
    }
    Ok(())
}
