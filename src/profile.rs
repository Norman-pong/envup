use std::collections::{BTreeMap, BTreeSet};

use clap::Subcommand;
use serde_json::json;

use crate::app::Outcome;
use crate::config::{
    Config, Profile, Store, lookup, normalized, read_prefix, validate_key, validate_value,
};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    #[command(about = "Create an environment or project")]
    Create {
        #[arg(help = "ENV or ENV/PROJECT")]
        name: String,
    },
    #[command(about = "List environments and projects")]
    List {
        #[arg(long, help = "Print a structured JSON result without values")]
        json: bool,
    },
    #[command(about = "Show an environment or project without values")]
    Show {
        #[arg(help = "ENV or ENV/PROJECT")]
        name: String,
        #[arg(long, help = "Print a structured JSON result without values")]
        json: bool,
    },
    #[command(about = "Set a scoped variable value")]
    Set {
        #[arg(help = "ENV or ENV/PROJECT")]
        name: String,
        #[arg(help = "Variable name")]
        key: String,
        #[arg(
            value_name = "VALUE",
            required_unless_present_any = ["stdin"],
            allow_hyphen_values = true,
            help = "Literal value to set in the selected scope"
        )]
        value: Option<String>,
        #[arg(
            long,
            conflicts_with = "value",
            help = "Read one value from standard input"
        )]
        stdin: bool,
    },
    #[command(about = "Bind a scoped target variable to a registered secret")]
    Bind {
        #[arg(help = "ENV or ENV/PROJECT")]
        name: String,
        #[arg(help = "Target variable name")]
        target: String,
        #[arg(help = "Registered secret name")]
        source: String,
    },
    #[command(about = "Remove a variable or secret binding from a scope")]
    Unset {
        #[arg(help = "ENV or ENV/PROJECT")]
        name: String,
        #[arg(help = "Variable or secret target name")]
        key: String,
    },
    #[command(about = "Delete an environment or project")]
    Delete {
        #[arg(help = "ENV or ENV/PROJECT")]
        name: String,
    },
}

impl ProfileCommand {
    pub(crate) fn json_output(&self) -> bool {
        match self {
            Self::List { json } | Self::Show { json, .. } => *json,
            _ => false,
        }
    }
}

pub(crate) fn run(store: &Store, command: ProfileCommand) -> Result<Outcome> {
    match command {
        ProfileCommand::Create { name } => create(store, &name),
        ProfileCommand::List { json } => list(store, json),
        ProfileCommand::Show { name, json } => show(store, &name, json),
        ProfileCommand::Set {
            name,
            key,
            value,
            stdin,
        } => {
            let value = match (value, stdin) {
                (Some(_), true) => {
                    return Err(Error::Message(
                        "VALUE and --stdin cannot be used together".to_owned(),
                    ));
                }
                (Some(value), false) => value,
                (None, true) => read_prefix(std::io::stdin().lock())?,
                (None, false) => {
                    return Err(Error::Message(
                        "env set requires VALUE or --stdin".to_owned(),
                    ));
                }
            };
            validate_profile_name(&name)?;
            crate::scope::update(store, &name, &key, Some(value))
        }
        ProfileCommand::Bind {
            name,
            target,
            source,
        } => bind(store, &name, &target, &source),
        ProfileCommand::Unset { name, key } => unset(store, &name, &key),
        ProfileCommand::Delete { name } => delete(store, &name),
    }
}

pub(crate) fn diff(store: &Store, left: &str, right: &str, json: bool) -> Result<Outcome> {
    let config = store.load_config()?;
    let (left_name, left_profile) = find_profile(&config, left)?;
    let (right_name, right_profile) = find_profile(&config, right)?;
    let differences = differences(&config, left_profile, right_profile);

    if json {
        let entries = differences
            .iter()
            .map(|difference| {
                json!({
                    "name": difference.name,
                    "status": difference.status,
                })
            })
            .collect::<Vec<_>>();
        let output = json!({
            "schema": 1,
            "left": left_name,
            "right": right_name,
            "differences": entries,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }

    if differences.is_empty() {
        return Ok(Outcome::plain("No differences.\n".to_owned()));
    }

    let mut output = String::new();
    for difference in differences {
        output.push_str(&difference.name);
        output.push_str("  ");
        output.push_str(difference.status);
        output.push('\n');
    }
    Ok(Outcome::plain(output))
}

pub(crate) fn validate(name: &str, profile: &Profile, config: &Config) -> Result<()> {
    validate_profile_name(name)?;

    if let Some((env, _)) = name.split_once('/')
        && let Some(parent) = lookup(&config.profiles, env)
    {
        let inherited = &config.profiles[parent];
        if profile
            .variables
            .keys()
            .any(|k| lookup(&inherited.secrets, k).is_some())
            || profile
                .secrets
                .keys()
                .any(|k| lookup(&inherited.variables, k).is_some())
        {
            return Err(Error::coded(
                "secret_conflict",
                "project cannot change an inherited target between ordinary and private",
            ));
        }
    }
    let mut variable_names = BTreeSet::new();
    for (key, value) in &profile.variables {
        validate_key(key)?;
        validate_value(value)?;
        if !variable_names.insert(normalized(key)) {
            return Err(Error::Message(format!(
                "variable name {key} conflicts with another name in scope {name}"
            )));
        }
        if lookup(&config.secrets, key).is_some() {
            return Err(Error::coded(
                "secret_conflict",
                format!("scope {name} variable {key} conflicts with a secret alias"),
            ));
        }
    }

    let mut secret_targets = BTreeSet::new();
    for (target, source) in &profile.secrets {
        crate::secret::validate_alias(target)?;
        crate::secret::validate_alias(source)?;
        if !secret_targets.insert(normalized(target)) {
            return Err(Error::Message(format!(
                "secret target {target} conflicts with another name in scope {name}"
            )));
        }
        let Some(alias) = lookup(&config.secrets, source) else {
            return Err(Error::coded(
                "secret_not_found",
                format!("scope {name} binds {target} to an unregistered secret"),
            ));
        };
        if config.secrets[alias]
            .environment
            .as_deref()
            .is_some_and(|env| {
                normalized(env) != normalized(name.split('/').next().unwrap_or(name))
            })
        {
            return Err(crate::scope::denied());
        }
        if lookup(&config.secrets, target).is_some() && normalized(target) != normalized(source) {
            return Err(Error::coded(
                "secret_conflict",
                format!("scope {name} target {target} is registered to another secret"),
            ));
        }
        if variable_names.contains(&normalized(target)) {
            return Err(Error::coded(
                "secret_conflict",
                format!("scope {name} uses {target} as both a variable and a secret alias"),
            ));
        }
        if lookup(&config.variables, target).is_some() {
            return Err(Error::coded(
                "secret_conflict",
                format!("scope {name} secret target {target} conflicts with a global variable"),
            ));
        }
    }

    Ok(())
}

fn mutate(
    store: &Store,
    name: &str,
    change: impl FnOnce(&mut Config, Option<&str>) -> Result<Outcome>,
) -> Result<Outcome> {
    validate_profile_name(name)?;
    let _lock = store.lock()?;
    let mut config = store.load_config()?;
    let profile_key = lookup(&config.profiles, name).map(str::to_owned);
    let outcome = change(&mut config, profile_key.as_deref())?;
    store.save_config(&config)?;
    Ok(outcome)
}

pub(crate) fn create(store: &Store, name: &str) -> Result<Outcome> {
    mutate(store, name, |config, existing| {
        if existing.is_some() {
            return Err(Error::coded(
                "profile_exists",
                format!("scope {name} already exists"),
            ));
        }
        config.profiles.insert(name.to_owned(), Profile::default());
        Ok(Outcome::plain(format!("Scope {name} created.\n")))
    })
}

fn list(store: &Store, json: bool) -> Result<Outcome> {
    let config = store.load_config()?;
    if json {
        let profiles = config.profiles.keys().cloned().collect::<Vec<_>>();
        let output = json!({
            "schema": 1,
            "scopes": profiles,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    if config.profiles.is_empty() {
        return Ok(Outcome::plain("No environments or projects.\n".to_owned()));
    }
    let mut output = String::new();
    for name in config.profiles.keys() {
        output.push_str(name);
        output.push('\n');
    }
    Ok(Outcome::plain(output))
}

fn show(store: &Store, name: &str, json: bool) -> Result<Outcome> {
    let config = store.load_config()?;
    let (profile_name, profile) = find_profile(&config, name)?;
    if json {
        let variables = profile.variables.keys().cloned().collect::<Vec<_>>();
        let secrets = profile
            .secrets
            .iter()
            .map(|(target, source)| {
                json!({
                    "target": target,
                    "source": source,
                })
            })
            .collect::<Vec<_>>();
        let output = json!({
            "schema": 1,
            "scope": profile_name,
            "variables": variables,
            "secrets": secrets,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }

    let mut output = format!("Scope {profile_name}\n");
    if profile.variables.is_empty() && profile.secrets.is_empty() {
        output.push_str("No variables or secret bindings.\n");
        return Ok(Outcome::plain(output));
    }
    if !profile.variables.is_empty() {
        output.push_str("Variables:\n");
        for key in profile.variables.keys() {
            output.push_str("  ");
            output.push_str(key);
            output.push('\n');
        }
    }
    if !profile.secrets.is_empty() {
        output.push_str("Secrets:\n");
        for (target, source) in &profile.secrets {
            output.push_str("  ");
            output.push_str(target);
            output.push_str(" -> ");
            output.push_str(source);
            output.push('\n');
        }
    }
    Ok(Outcome::plain(output))
}

fn bind(store: &Store, name: &str, target: &str, source: &str) -> Result<Outcome> {
    crate::secret::validate_alias(target)?;
    crate::secret::validate_alias(source)?;
    mutate(store, name, |config, profile_key| {
        let profile_key = profile_key.unwrap_or(name);
        let canonical_source = lookup(&config.secrets, source)
            .map(str::to_owned)
            .ok_or_else(|| {
                Error::coded("secret_not_found", "private variable is not registered")
            })?;
        let profile = config.profiles.entry(profile_key.to_owned()).or_default();
        let stored_target = lookup(&profile.secrets, target)
            .map(str::to_owned)
            .unwrap_or_else(|| target.to_owned());
        profile
            .secrets
            .insert(stored_target.clone(), canonical_source.clone());
        Ok(Outcome::plain(format!(
            "Scope {profile_key}: {stored_target} bound to {canonical_source}.\n"
        )))
    })
}

fn unset(store: &Store, name: &str, key: &str) -> Result<Outcome> {
    validate_key(key)?;
    mutate(store, name, |config, profile_key| {
        let profile_key = profile_key.ok_or_else(|| profile_not_found(name))?;
        let profile = config
            .profiles
            .get_mut(profile_key)
            .ok_or_else(|| profile_not_found(name))?;
        let removed = if let Some(existing) = lookup(&profile.variables, key).map(str::to_owned) {
            profile.variables.remove(&existing);
            existing
        } else if let Some(existing) = lookup(&profile.secrets, key).map(str::to_owned) {
            profile.secrets.remove(&existing);
            existing
        } else {
            return Err(Error::coded(
                "key_not_found",
                format!("scope {profile_key} has no variable or secret binding {key}"),
            ));
        };
        Ok(Outcome::plain(format!(
            "Scope {profile_key}: {removed} unset.\n"
        )))
    })
}

fn delete(store: &Store, name: &str) -> Result<Outcome> {
    mutate(store, name, |config, profile_key| {
        let profile_key = profile_key.ok_or_else(|| profile_not_found(name))?;
        config
            .grants
            .retain(|g| format!("{}/{}", g.env, g.project) != profile_key);
        config.profiles.remove(profile_key);
        Ok(Outcome::plain(format!("Scope {profile_key} deleted.\n")))
    })
}

fn find_profile<'a>(config: &'a Config, name: &str) -> Result<(&'a str, &'a Profile)> {
    validate_profile_name(name)?;
    let key = lookup(&config.profiles, name).ok_or_else(|| profile_not_found(name))?;
    let profile = config
        .profiles
        .get(key)
        .ok_or_else(|| profile_not_found(name))?;
    Ok((key, profile))
}

fn profile_not_found(name: &str) -> Error {
    Error::coded("profile_not_found", format!("scope {name} not found"))
}

fn validate_profile_name(name: &str) -> Result<()> {
    if let Some((env, project)) = name.split_once('/') {
        validate_label(env)?;
        return validate_label(project);
    }
    validate_label(name)
}

pub(crate) fn validate_label(name: &str) -> Result<()> {
    let mut characters = name.chars();
    let valid_first = characters
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric() || character == '_');
    if name.len() > 128
        || !valid_first
        || !characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Err(Error::Message(
            "invalid environment, project or agent name".to_owned(),
        ));
    }
    Ok(())
}

struct Difference {
    name: String,
    status: &'static str,
}

struct Binding<'a> {
    name: &'a str,
    is_secret: bool,
    value: String,
}

fn differences(config: &Config, left: &Profile, right: &Profile) -> Vec<Difference> {
    let left_bindings = profile_bindings(config, left);
    let right_bindings = profile_bindings(config, right);
    let names = left_bindings
        .keys()
        .chain(right_bindings.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut differences = Vec::new();
    for name in names {
        let left_binding = left_bindings.get(&name);
        let right_binding = right_bindings.get(&name);
        let status = match (left_binding, right_binding) {
            (Some(left_binding), Some(right_binding))
                if left_binding.is_secret == right_binding.is_secret
                    && left_binding.value == right_binding.value =>
            {
                continue;
            }
            (Some(_), Some(_)) => "different",
            (Some(_), None) => "missing_right",
            (None, Some(_)) => "missing_left",
            (None, None) => continue,
        };
        let display_name = left_binding
            .or(right_binding)
            .map(|binding| binding.name)
            .unwrap_or_default()
            .to_owned();
        differences.push(Difference {
            name: display_name,
            status,
        });
    }
    differences
}

fn profile_bindings<'a>(config: &Config, profile: &'a Profile) -> BTreeMap<String, Binding<'a>> {
    let mut bindings = BTreeMap::new();
    for (name, value) in &profile.variables {
        bindings.insert(
            normalized(name),
            Binding {
                name,
                is_secret: false,
                value: value.clone(),
            },
        );
    }
    for (target, source) in &profile.secrets {
        let source = lookup(&config.secrets, source).unwrap_or(source.as_str());
        bindings.insert(
            normalized(target),
            Binding {
                name: target,
                is_secret: true,
                value: normalized(source),
            },
        );
    }
    bindings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Paths, Secret};
    use clap::Parser;

    #[derive(Parser)]
    struct ProfileCli {
        #[command(subcommand)]
        command: ProfileCommand,
    }

    fn store(directory: &tempfile::TempDir) -> Store {
        Store::new(Paths::from_root(directory.path()))
    }

    fn secret(source: &str) -> Secret {
        Secret {
            source: source.to_owned(),
            login: false,
            manual: false,
            environment: None,
            note: None,
            expires: None,
            rotate_on: None,
        }
    }

    #[test]
    fn command_parses_values_stdin_and_json_flags() {
        let parsed = ProfileCli::try_parse_from(["envup", "create", "dev"]).unwrap();
        assert!(matches!(
            parsed.command,
            ProfileCommand::Create { name } if name == "dev"
        ));

        let parsed = ProfileCli::try_parse_from(["envup", "list", "--json"]).unwrap();
        assert!(parsed.command.json_output());
        assert!(matches!(
            parsed.command,
            ProfileCommand::List { json: true }
        ));

        let parsed = ProfileCli::try_parse_from(["envup", "show", "dev", "--json"]).unwrap();
        assert!(parsed.command.json_output());
        assert!(matches!(
            parsed.command,
            ProfileCommand::Show { name, json: true } if name == "dev"
        ));

        let parsed =
            ProfileCli::try_parse_from(["envup", "set", "dev", "APP_MODE", "value"]).unwrap();
        assert!(!parsed.command.json_output());
        assert!(matches!(
            parsed.command,
            ProfileCommand::Set {
                name,
                key,
                value: Some(value),
                stdin: false,
            } if name == "dev" && key == "APP_MODE" && value == "value"
        ));

        let parsed =
            ProfileCli::try_parse_from(["envup", "set", "dev", "APP_MODE", "--stdin"]).unwrap();
        assert!(matches!(
            parsed.command,
            ProfileCommand::Set {
                value: None,
                stdin: true,
                ..
            }
        ));

        assert!(ProfileCli::try_parse_from(["envup", "set", "dev", "APP_MODE"]).is_err());
        assert!(
            ProfileCli::try_parse_from(["envup", "set", "dev", "APP_MODE", "value", "--stdin"])
                .is_err()
        );

        let parsed =
            ProfileCli::try_parse_from(["envup", "bind", "dev", "TOKEN", "API_TOKEN"]).unwrap();
        assert!(matches!(
            parsed.command,
            ProfileCommand::Bind { name, target, source }
                if name == "dev" && target == "TOKEN" && source == "API_TOKEN"
        ));

        let parsed = ProfileCli::try_parse_from(["envup", "unset", "dev", "TOKEN"]).unwrap();
        assert!(matches!(
            parsed.command,
            ProfileCommand::Unset { name, key } if name == "dev" && key == "TOKEN"
        ));

        let parsed = ProfileCli::try_parse_from(["envup", "delete", "dev"]).unwrap();
        assert!(matches!(
            parsed.command,
            ProfileCommand::Delete { name } if name == "dev"
        ));

        assert!(!ProfileCommand::List { json: false }.json_output());
        assert!(
            !ProfileCommand::Show {
                name: "dev".to_owned(),
                json: false,
            }
            .json_output()
        );
    }

    #[test]
    fn validation_accepts_overrides_and_secret_bindings() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "vim".to_owned());
        config
            .secrets
            .insert("API_TOKEN".to_owned(), secret("op://vault/item/field"));

        let mut profile = Profile::default();
        profile
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        profile
            .secrets
            .insert("TOKEN".to_owned(), "API_TOKEN".to_owned());
        profile
            .secrets
            .insert("API_TOKEN".to_owned(), "API_TOKEN".to_owned());

        assert!(validate("dev", &profile, &config).is_ok());
        assert!(validate("dev-1.local", &profile, &config).is_ok());
    }

    #[test]
    fn validation_rejects_invalid_names_values_and_references() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "vim".to_owned());
        config
            .secrets
            .insert("API_TOKEN".to_owned(), secret("op://vault/item/field"));

        let profile = Profile::default();
        assert!(validate("", &profile, &config).is_err());
        assert!(validate("bad name", &profile, &config).is_err());
        assert!(validate("-bad", &profile, &config).is_err());
        assert!(validate("../bad", &profile, &config).is_err());

        let mut bad = Profile::default();
        bad.variables.insert("1BAD".to_owned(), "value".to_owned());
        assert!(validate("dev", &bad, &config).is_err());

        let mut bad = Profile::default();
        bad.variables
            .insert("GOOD".to_owned(), "bad\0value".to_owned());
        assert!(validate("dev", &bad, &config).is_err());

        let mut bad = Profile::default();
        bad.variables
            .insert("API_TOKEN".to_owned(), "plain".to_owned());
        let error = validate("dev", &bad, &config).unwrap_err();
        assert_eq!(error.code(), "secret_conflict");

        let mut bad = Profile::default();
        bad.secrets.insert("TOKEN".to_owned(), "MISSING".to_owned());
        let error = validate("dev", &bad, &config).unwrap_err();
        assert_eq!(error.code(), "secret_not_found");
        assert!(!error.to_string().contains("MISSING"));

        config
            .secrets
            .insert("OTHER".into(), secret("op://vault/other/field"));
        let mut bad = Profile::default();
        bad.secrets.insert("OTHER".into(), "API_TOKEN".into());
        assert_eq!(
            validate("dev", &bad, &config).unwrap_err().code(),
            "secret_conflict"
        );

        let mut bad = Profile::default();
        bad.variables.insert("TOKEN".to_owned(), "plain".to_owned());
        bad.secrets
            .insert("TOKEN".to_owned(), "API_TOKEN".to_owned());
        let error = validate("dev", &bad, &config).unwrap_err();
        assert_eq!(error.code(), "secret_conflict");

        let mut bad = Profile::default();
        bad.secrets
            .insert("EDITOR".to_owned(), "API_TOKEN".to_owned());
        let error = validate("dev", &bad, &config).unwrap_err();
        assert_eq!(error.code(), "secret_conflict");
    }

    #[cfg(not(windows))]
    #[test]
    fn validation_requires_exact_secret_source_case_off_windows() {
        let mut config = Config::default();
        config
            .secrets
            .insert("API_TOKEN".to_owned(), secret("op://vault/item/field"));
        let mut profile = Profile::default();
        profile
            .secrets
            .insert("TOKEN".to_owned(), "api_token".to_owned());
        assert_eq!(
            validate("dev", &profile, &config).unwrap_err().code(),
            "secret_not_found"
        );
    }

    #[cfg(windows)]
    #[test]
    fn validation_uses_windows_case_insensitive_names() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "vim".to_owned());
        config
            .secrets
            .insert("API_TOKEN".to_owned(), secret("op://vault/item/field"));

        let mut profile = Profile::default();
        profile
            .secrets
            .insert("TOKEN".to_owned(), "api_token".to_owned());
        assert!(validate("dev", &profile, &config).is_ok());

        profile
            .variables
            .insert("token".to_owned(), "plain".to_owned());
        assert_eq!(
            validate("dev", &profile, &config).unwrap_err().code(),
            "secret_conflict"
        );

        profile.variables.clear();
        profile
            .secrets
            .insert("editor".to_owned(), "API_TOKEN".to_owned());
        assert_eq!(
            validate("dev", &profile, &config).unwrap_err().code(),
            "secret_conflict"
        );

        profile.secrets.clear();
        profile.variables.insert("PATH".to_owned(), "a".to_owned());
        profile.variables.insert("Path".to_owned(), "b".to_owned());
        assert!(validate("dev", &profile, &config).is_err());
    }

    #[test]
    fn run_manages_profile_lifecycle_without_values_in_output() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(&directory);

        let created = run(
            &store,
            ProfileCommand::Create {
                name: "dev".to_owned(),
            },
        )
        .unwrap();
        assert!(created.message.contains("dev"));
        let error = run(
            &store,
            ProfileCommand::Create {
                name: "dev".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "profile_exists");

        let set = run(
            &store,
            ProfileCommand::Set {
                name: "dev".to_owned(),
                key: "APP_MODE".to_owned(),
                value: Some("fixture-dev-value".to_owned()),
                stdin: false,
            },
        )
        .unwrap();
        assert!(set.message.contains("APP_MODE"));
        assert!(!set.message.contains("fixture-dev-value"));

        let config = store.load_config().unwrap();
        assert_eq!(
            config.profiles["dev"].variables["APP_MODE"],
            "fixture-dev-value"
        );

        let show = run(
            &store,
            ProfileCommand::Show {
                name: "dev".to_owned(),
                json: false,
            },
        )
        .unwrap();
        assert!(show.message.contains("APP_MODE"));
        assert!(!show.message.contains("fixture-dev-value"));

        let show_json = run(
            &store,
            ProfileCommand::Show {
                name: "dev".to_owned(),
                json: true,
            },
        )
        .unwrap();
        let output: serde_json::Value = serde_json::from_str(&show_json.message).unwrap();
        assert_eq!(output["schema"], 1);
        assert_eq!(output["scope"], "dev");
        assert_eq!(output["variables"][0], "APP_MODE");
        assert!(output["secrets"].as_array().unwrap().is_empty());
        assert!(!show_json.message.contains("fixture-dev-value"));

        let listed = run(&store, ProfileCommand::List { json: false }).unwrap();
        assert!(listed.message.contains("dev"));
        assert!(!listed.message.contains("fixture-dev-value"));

        let listed_json = run(&store, ProfileCommand::List { json: true }).unwrap();
        let output: serde_json::Value = serde_json::from_str(&listed_json.message).unwrap();
        assert_eq!(output["schema"], 1);
        assert_eq!(output["scopes"][0], "dev");
        assert!(!listed_json.message.contains("fixture-dev-value"));

        let error = run(
            &store,
            ProfileCommand::Bind {
                name: "dev".to_owned(),
                target: "TOKEN".to_owned(),
                source: "MISSING".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "secret_not_found");

        let mut config = store.load_config().unwrap();
        config
            .secrets
            .insert("API_TOKEN".to_owned(), secret("op://vault/item/field"));
        store.save_config(&config).unwrap();

        let bound = run(
            &store,
            ProfileCommand::Bind {
                name: "dev".to_owned(),
                target: "TOKEN".to_owned(),
                source: "API_TOKEN".to_owned(),
            },
        )
        .unwrap();
        assert!(bound.message.contains("TOKEN"));

        let show_json = run(
            &store,
            ProfileCommand::Show {
                name: "dev".to_owned(),
                json: true,
            },
        )
        .unwrap();
        let output: serde_json::Value = serde_json::from_str(&show_json.message).unwrap();
        assert_eq!(output["secrets"][0]["target"], "TOKEN");
        assert_eq!(output["secrets"][0]["source"], "API_TOKEN");
        assert!(!show_json.message.contains("op://vault"));

        let error = run(
            &store,
            ProfileCommand::Set {
                name: "dev".to_owned(),
                key: "TOKEN".to_owned(),
                value: Some("plain".to_owned()),
                stdin: false,
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "secret_conflict");

        let error = run(
            &store,
            ProfileCommand::Bind {
                name: "dev".to_owned(),
                target: "APP_MODE".to_owned(),
                source: "API_TOKEN".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "secret_conflict");
        assert!(
            !store.load_config().unwrap().profiles["dev"]
                .secrets
                .contains_key("APP_MODE")
        );

        let mut config = store.load_config().unwrap();
        config
            .variables
            .insert("GLOBAL_VALUE".to_owned(), "plain".to_owned());
        store.save_config(&config).unwrap();
        let error = run(
            &store,
            ProfileCommand::Bind {
                name: "dev".to_owned(),
                target: "GLOBAL_VALUE".to_owned(),
                source: "API_TOKEN".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "secret_conflict");

        let unset = run(
            &store,
            ProfileCommand::Unset {
                name: "dev".to_owned(),
                key: "APP_MODE".to_owned(),
            },
        )
        .unwrap();
        assert!(unset.message.contains("APP_MODE"));
        let config = store.load_config().unwrap();
        assert!(!config.profiles["dev"].variables.contains_key("APP_MODE"));
        assert_eq!(config.profiles["dev"].secrets["TOKEN"], "API_TOKEN");

        run(
            &store,
            ProfileCommand::Unset {
                name: "dev".to_owned(),
                key: "TOKEN".to_owned(),
            },
        )
        .unwrap();
        let config = store.load_config().unwrap();
        assert!(config.profiles["dev"].secrets.is_empty());

        let error = run(
            &store,
            ProfileCommand::Unset {
                name: "dev".to_owned(),
                key: "TOKEN".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "key_not_found");

        let deleted = run(
            &store,
            ProfileCommand::Delete {
                name: "dev".to_owned(),
            },
        )
        .unwrap();
        assert!(deleted.message.contains("dev"));
        assert!(!store.load_config().unwrap().profiles.contains_key("dev"));
        let error = run(
            &store,
            ProfileCommand::Delete {
                name: "dev".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "profile_not_found");

        let error = run(
            &store,
            ProfileCommand::Show {
                name: "dev".to_owned(),
                json: false,
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "profile_not_found");
    }

    #[test]
    fn read_only_profile_commands_do_not_create_the_store() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("absent");
        let store = Store::new(Paths::from_root(&root));

        let listed = run(&store, ProfileCommand::List { json: true }).unwrap();
        let output: serde_json::Value = serde_json::from_str(&listed.message).unwrap();
        assert!(output["scopes"].as_array().unwrap().is_empty());
        assert!(!root.exists());

        let error = run(
            &store,
            ProfileCommand::Show {
                name: "dev".to_owned(),
                json: true,
            },
        )
        .unwrap_err();
        assert_eq!(error.code(), "profile_not_found");
        assert!(!root.exists());

        let error = diff(&store, "dev", "prod", false).unwrap_err();
        assert_eq!(error.code(), "profile_not_found");
        assert!(!root.exists());
    }

    #[test]
    fn invalid_profile_names_are_rejected_without_echoing_input() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("absent");
        let store = Store::new(Paths::from_root(&root));
        let config = Config::default();

        for name in ["bad name", "bad\nname", "\u{1b}[31mbad", "bad\0name"] {
            let error = validate(name, &Profile::default(), &config).unwrap_err();
            assert_eq!(
                error.to_string(),
                "invalid environment, project or agent name"
            );
            for command in [
                ProfileCommand::Create {
                    name: name.to_owned(),
                },
                ProfileCommand::Show {
                    name: name.to_owned(),
                    json: true,
                },
                ProfileCommand::Set {
                    name: name.to_owned(),
                    key: "KEY".to_owned(),
                    value: Some("value".to_owned()),
                    stdin: false,
                },
                ProfileCommand::Bind {
                    name: name.to_owned(),
                    target: "TOKEN".to_owned(),
                    source: "API_TOKEN".to_owned(),
                },
                ProfileCommand::Unset {
                    name: name.to_owned(),
                    key: "KEY".to_owned(),
                },
                ProfileCommand::Delete {
                    name: name.to_owned(),
                },
            ] {
                let error = run(&store, command).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "invalid environment, project or agent name"
                );
            }
            let error = diff(&store, name, "prod", true).unwrap_err();
            assert_eq!(
                error.to_string(),
                "invalid environment, project or agent name"
            );
        }
        assert!(!root.exists());

        let mut config = Config::default();
        config.profiles.insert("dev".to_owned(), Profile::default());
        store.save_config(&config).unwrap();
        for name in ["bad name", "bad\nname"] {
            let error = diff(&store, "dev", name, true).unwrap_err();
            assert_eq!(
                error.to_string(),
                "invalid environment, project or agent name"
            );
            let error = show(&store, name, false).unwrap_err();
            assert_eq!(
                error.to_string(),
                "invalid environment, project or agent name"
            );
        }
    }

    #[test]
    fn invalid_set_input_is_rejected_before_locking() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("absent");
        let store = Store::new(Paths::from_root(&root));

        let error = run(
            &store,
            ProfileCommand::Create {
                name: "bad name".to_owned(),
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("invalid environment, project or agent name")
        );
        assert!(!root.exists());

        let error = run(
            &store,
            ProfileCommand::Set {
                name: "dev".to_owned(),
                key: "KEY".to_owned(),
                value: Some("value".to_owned()),
                stdin: true,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("cannot be used together"));
        assert!(!root.exists());

        let error = run(
            &store,
            ProfileCommand::Set {
                name: "dev".to_owned(),
                key: "KEY".to_owned(),
                value: None,
                stdin: false,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("requires VALUE or --stdin"));
        assert!(!root.exists());

        let error = run(
            &store,
            ProfileCommand::Set {
                name: "dev".to_owned(),
                key: "KEY".to_owned(),
                value: Some("bad\0value".to_owned()),
                stdin: false,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("NUL"));
        assert!(!root.exists());
    }

    #[test]
    fn diff_reports_only_names_and_statuses_without_plaintext_or_notes() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(&directory);
        let mut config = Config::default();
        config
            .variables
            .insert("BASE".to_owned(), "global-plaintext-marker".to_owned());
        config
            .notes
            .insert("BASE".to_owned(), "private-note-marker".to_owned());
        config
            .secrets
            .insert("SECRET_A".to_owned(), secret("op://vault/item/a"));
        config
            .secrets
            .insert("SECRET_B".to_owned(), secret("op://vault/item/b"));

        let mut dev = Profile::default();
        dev.variables
            .insert("DIFFERENT".to_owned(), "left-plaintext-marker".to_owned());
        dev.variables
            .insert("SAME".to_owned(), "same-plaintext-marker".to_owned());
        dev.variables
            .insert("LEFT_ONLY".to_owned(), "left-only-marker".to_owned());
        dev.variables
            .insert("KIND".to_owned(), "left-kind-marker".to_owned());
        dev.secrets
            .insert("API_TOKEN".to_owned(), "SECRET_A".to_owned());
        dev.secrets
            .insert("SAME_SECRET".to_owned(), "SECRET_A".to_owned());

        let mut prod = Profile::default();
        prod.variables
            .insert("DIFFERENT".to_owned(), "right-plaintext-marker".to_owned());
        prod.variables
            .insert("SAME".to_owned(), "same-plaintext-marker".to_owned());
        prod.variables
            .insert("RIGHT_ONLY".to_owned(), "right-only-marker".to_owned());
        prod.secrets
            .insert("KIND".to_owned(), "SECRET_A".to_owned());
        prod.secrets
            .insert("API_TOKEN".to_owned(), "SECRET_B".to_owned());
        prod.secrets
            .insert("SAME_SECRET".to_owned(), "SECRET_A".to_owned());

        config.profiles.insert("dev".to_owned(), dev);
        config.profiles.insert("prod".to_owned(), prod);
        store.save_config(&config).unwrap();

        let human = diff(&store, "dev", "prod", false).unwrap();
        let rows = human
            .message
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            vec![
                vec!["API_TOKEN", "different"],
                vec!["DIFFERENT", "different"],
                vec!["KIND", "different"],
                vec!["LEFT_ONLY", "missing_right"],
                vec!["RIGHT_ONLY", "missing_left"],
            ]
        );
        assert!(human.message.contains("LEFT_ONLY  missing_right"));
        assert!(human.message.contains("RIGHT_ONLY  missing_left"));
        for forbidden in [
            "left-plaintext-marker",
            "right-plaintext-marker",
            "same-plaintext-marker",
            "left-only-marker",
            "right-only-marker",
            "left-kind-marker",
            "global-plaintext-marker",
            "private-note-marker",
            "SECRET_A",
            "SECRET_B",
            "op://vault",
        ] {
            assert!(!human.message.contains(forbidden), "{forbidden}");
        }
        assert!(!human.message.contains("SAME"));

        let json = diff(&store, "dev", "prod", true).unwrap();
        let output: serde_json::Value = serde_json::from_str(&json.message).unwrap();
        assert_eq!(output["schema"], 1);
        assert_eq!(output["left"], "dev");
        assert_eq!(output["right"], "prod");
        let entries = output["differences"].as_array().unwrap();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0]["name"], "API_TOKEN");
        assert_eq!(entries[0]["status"], "different");
        assert_eq!(entries[1]["name"], "DIFFERENT");
        assert_eq!(entries[1]["status"], "different");
        assert_eq!(entries[2]["name"], "KIND");
        assert_eq!(entries[2]["status"], "different");
        assert_eq!(entries[3]["name"], "LEFT_ONLY");
        assert_eq!(entries[3]["status"], "missing_right");
        assert_eq!(entries[4]["name"], "RIGHT_ONLY");
        assert_eq!(entries[4]["status"], "missing_left");
        for entry in entries {
            assert_eq!(entry.as_object().unwrap().len(), 2);
        }
        for forbidden in [
            "left-plaintext-marker",
            "right-plaintext-marker",
            "same-plaintext-marker",
            "left-only-marker",
            "right-only-marker",
            "left-kind-marker",
            "global-plaintext-marker",
            "private-note-marker",
            "SECRET_A",
            "SECRET_B",
            "op://vault",
        ] {
            assert!(!json.message.contains(forbidden), "{forbidden}");
        }

        let same = diff(&store, "dev", "dev", false).unwrap();
        assert_eq!(same.message, "No differences.\n");
        let same_json = diff(&store, "dev", "dev", true).unwrap();
        let output: serde_json::Value = serde_json::from_str(&same_json.message).unwrap();
        assert!(output["differences"].as_array().unwrap().is_empty());

        let error = diff(&store, "dev", "missing", false).unwrap_err();
        assert_eq!(error.code(), "profile_not_found");
    }
}
