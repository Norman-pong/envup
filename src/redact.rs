use crate::config::Config;

pub fn display_value(config: &Config, key: &str) -> String {
    let Some(value) = config.variables.get(key) else {
        return "<removed>".to_owned();
    };
    if value.is_empty() {
        return "<empty>".to_owned();
    }
    if is_sensitive(config, key, value) {
        return "********".to_owned();
    }
    let mut output = String::new();
    for character in value.chars().take(32) {
        if character.is_control() {
            output.extend(character.escape_default());
        } else {
            output.push(character);
        }
    }
    if value.chars().count() > 32 {
        output.push('…');
    }
    output
}

pub fn is_sensitive(config: &Config, key: &str, value: &str) -> bool {
    if let Some(sensitive) = config.sensitive.get(key) {
        return *sensitive;
    }
    let upper = key.to_ascii_uppercase();
    let sensitive_key = [
        "_KEY",
        "_TOKEN",
        "_SECRET",
        "_PASSWORD",
        "_PASS",
        "_SESSION",
        "_CREDENTIAL",
        "_CREDENTIALS",
        "_AUTH",
    ]
    .iter()
    .any(|suffix| upper.ends_with(suffix))
        || upper.starts_with("PASS")
        || upper == "KEY"
        || upper == "TOKEN"
        || upper == "SECRET"
        || upper == "PASSWORD";
    sensitive_key
        || [
            "sk-",
            "eyJ",
            "ARK-",
            "xoxb-",
            "Bearer ",
            "nap_",
            "ghp_",
            "github_pat_",
        ]
        .iter()
        .any(|marker| value.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_values_do_not_leak_length_or_affixes() {
        let mut config = Config::default();
        config
            .variables
            .insert("API_TOKEN".to_owned(), "abcdefghijklmnop".to_owned());
        assert_eq!(display_value(&config, "API_TOKEN"), "********");
    }

    #[test]
    fn explicit_override_can_show_non_secret_example() {
        let mut config = Config::default();
        config
            .variables
            .insert("API_TOKEN".to_owned(), "documentation-example".to_owned());
        config.sensitive.insert("API_TOKEN".to_owned(), false);
        assert_eq!(display_value(&config, "API_TOKEN"), "documentation-example");
    }

    #[test]
    fn controls_and_long_values_are_safe_to_display() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "a\nb\tc".to_owned());
        assert_eq!(display_value(&config, "EDITOR"), "a\\nb\\tc");
    }
}
