use std::collections::BTreeSet;

use clap::Subcommand;
use serde_json::json;

use crate::app::Outcome;
use crate::config::{
    Config, Profile, Store, lookup, normalized, read_prefix, validate_key, validate_value,
};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    #[command(about = "Create a profile")]
    Create {
        #[arg(help = "Profile name")]
        name: String,
    },
    #[command(about = "List profiles")]
    List {
        #[arg(long, help = "Print a structured JSON result without values")]
        json: bool,
    },
    #[command(about = "Show a profile without values")]
    Show {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(long, help = "Print a structured JSON result without values")]
        json: bool,
    },
    #[command(about = "Set a profile variable value")]
    Set {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(help = "Variable name")]
        key: String,
        #[arg(
            value_name = "VALUE",
            required_unless_present_any = ["stdin"],
            allow_hyphen_values = true,
            help = "Literal value to set in the profile"
        )]
        value: Option<String>,
        #[arg(
            long,
            conflicts_with = "value",
            help = "Read one value from standard input"
        )]
        stdin: bool,
    },
    #[command(about = "Bind a profile target variable to a registered secret")]
    Bind {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(help = "Target variable name")]
        target: String,
        #[arg(help = "Registered secret name")]
        source: String,
    },
    #[command(about = "Remove a variable or secret binding from a profile")]
    Unset {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(help = "Variable or secret target name")]
        key: String,
    },
    #[command(about = "Delete a profile")]
    Delete {
        #[arg(help = "Profile name")]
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
                        "profile set requires VALUE or --stdin".to_owned(),
                    ));
                }
            };
            set(store, &name, &key, &value)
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

pub(crate) fn validate(name: &str, profile: &Profile, config: &Config) -> Result<()> {
    validate_profile_name(name)?;

    let mut variable_names = BTreeSet::new();
    for (key, value) in &profile.variables {
        validate_key(key)?;
        validate_value(value)?;
        if !variable_names.insert(normalized(key)) {
            return Err(Error::Message(format!(
                "variable name {key} conflicts with another name in profile {name}"
            )));
        }
        if lookup(&config.secrets, key).is_some() {
            return Err(Error::coded(
                "secret_conflict",
                format!("profile {name} variable {key} conflicts with a secret alias"),
            ));
        }
    }

    let mut secret_targets = BTreeSet::new();
    for (target, source) in &profile.secrets {
        crate::secret::validate_alias(target)?;
        crate::secret::validate_alias(source)?;
        if !secret_targets.insert(normalized(target)) {
            return Err(Error::Message(format!(
                "secret target {target} conflicts with another name in profile {name}"
            )));
        }
        if lookup(&config.secrets, source).is_none() {
            return Err(Error::coded(
                "secret_not_found",
                format!("profile {name} binds {target} to an unregistered secret"),
            ));
        }
        if lookup(&config.secrets, target).is_some() && normalized(target) != normalized(source) {
            return Err(Error::coded(
                "secret_conflict",
                format!("profile {name} target {target} is registered to another secret"),
            ));
        }
        if variable_names.contains(&normalized(target)) {
            return Err(Error::coded(
                "secret_conflict",
                format!("profile {name} uses {target} as both a variable and a secret alias"),
            ));
        }
        if lookup(&config.variables, target).is_some() {
            return Err(Error::coded(
                "secret_conflict",
                format!("profile {name} secret target {target} conflicts with a global variable"),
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

fn create(store: &Store, name: &str) -> Result<Outcome> {
    mutate(store, name, |config, existing| {
        if existing.is_some() {
            return Err(Error::coded(
                "profile_exists",
                format!("profile {name} already exists"),
            ));
        }
        config.profiles.insert(name.to_owned(), Profile::default());
        Ok(Outcome::plain(format!("Profile {name} created.\n")))
    })
}

fn list(store: &Store, json: bool) -> Result<Outcome> {
    let config = store.load_config()?;
    if json {
        let profiles = config.profiles.keys().cloned().collect::<Vec<_>>();
        let output = json!({
            "schema": 1,
            "profiles": profiles,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    if config.profiles.is_empty() {
        return Ok(Outcome::plain("No profiles.\n".to_owned()));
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
            "profile": profile_name,
            "variables": variables,
            "secrets": secrets,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }

    let mut output = format!("Profile {profile_name}\n");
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

fn set(store: &Store, name: &str, key: &str, value: &str) -> Result<Outcome> {
    validate_key(key)?;
    validate_value(value)?;
    mutate(store, name, |config, profile_key| {
        let profile_key = profile_key.ok_or_else(|| profile_not_found(name))?;
        let profile = config
            .profiles
            .get_mut(profile_key)
            .ok_or_else(|| profile_not_found(name))?;
        let stored_key = lookup(&profile.variables, key)
            .map(str::to_owned)
            .unwrap_or_else(|| key.to_owned());
        profile
            .variables
            .insert(stored_key.clone(), value.to_owned());
        Ok(Outcome::plain(format!(
            "Profile {profile_key}: {stored_key} set.\n"
        )))
    })
}

fn bind(store: &Store, name: &str, target: &str, source: &str) -> Result<Outcome> {
    crate::secret::validate_alias(target)?;
    crate::secret::validate_alias(source)?;
    mutate(store, name, |config, profile_key| {
        let profile_key = profile_key.ok_or_else(|| profile_not_found(name))?;
        let canonical_source = lookup(&config.secrets, source)
            .map(str::to_owned)
            .ok_or_else(|| {
                Error::coded("secret_not_found", "private variable is not registered")
            })?;
        let profile = config
            .profiles
            .get_mut(profile_key)
            .ok_or_else(|| profile_not_found(name))?;
        let stored_target = lookup(&profile.secrets, target)
            .map(str::to_owned)
            .unwrap_or_else(|| target.to_owned());
        profile
            .secrets
            .insert(stored_target.clone(), canonical_source.clone());
        Ok(Outcome::plain(format!(
            "Profile {profile_key}: {stored_target} bound to {canonical_source}.\n"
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
                format!("profile {profile_key} has no variable or secret binding {key}"),
            ));
        };
        Ok(Outcome::plain(format!(
            "Profile {profile_key}: {removed} unset.\n"
        )))
    })
}

fn delete(store: &Store, name: &str) -> Result<Outcome> {
    mutate(store, name, |config, profile_key| {
        let profile_key = profile_key.ok_or_else(|| profile_not_found(name))?;
        config.profiles.remove(profile_key);
        Ok(Outcome::plain(format!("Profile {profile_key} deleted.\n")))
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
    Error::coded("profile_not_found", format!("profile {name} not found"))
}

fn validate_profile_name(name: &str) -> Result<()> {
    let mut characters = name.chars();
    let valid_first = characters
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric() || character == '_');
    if !valid_first
        || !characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Err(Error::Message("invalid profile name".to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Secret;
    use clap::Parser;

    #[derive(Parser)]
    struct ProfileCli {
        #[command(subcommand)]
        command: ProfileCommand,
    }

    fn secret(source: &str) -> Secret {
        Secret {
            source: source.to_owned(),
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
}
