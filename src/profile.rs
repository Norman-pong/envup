use crate::config::{Config, Profile, lookup, normalized, validate_key, validate_value};
use crate::error::{Error, Result};
use std::collections::BTreeSet;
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
    fn secret(source: &str) -> Secret {
        Secret {
            source: source.to_owned(),
            note: None,
            expires: None,
            rotate_on: None,
        }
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
