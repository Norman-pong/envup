use crate::config::Config;

pub fn display_value(config: &Config, key: &str) -> String {
    let Some(value) = config.variables.get(key) else {
        return "<removed>".to_owned();
    };
    if value.is_empty() {
        return "<empty>".to_owned();
    }
    if is_sensitive(config, key, value) {
        return mask_sensitive(value);
    }
    let mut output = String::new();
    push_escaped(&mut output, value.chars().take(32));
    if value.chars().count() > 32 {
        output.push('…');
    }
    output
}

pub fn display_single_value(config: &Config, key: &str, value: &str) -> String {
    if value.is_empty() {
        return "<empty>".to_owned();
    }
    if is_sensitive(config, key, value) {
        return mask_sensitive(value);
    }
    let mut output = String::new();
    push_escaped(&mut output, value.chars());
    output
}

fn mask_sensitive(value: &str) -> String {
    let length = value.chars().count();
    if length <= 8 {
        return "********".to_owned();
    }
    let mut output = String::new();
    push_escaped(&mut output, value.chars().take(4));
    output.push_str("****");
    push_escaped(&mut output, value.chars().skip(length - 4));
    output
}

fn push_escaped(output: &mut String, characters: impl Iterator<Item = char>) {
    for character in characters {
        if character.is_control() {
            output.extend(character.escape_default());
        } else {
            output.push(character);
        }
    }
}

pub fn is_sensitive(config: &Config, key: &str, value: &str) -> bool {
    config
        .sensitive
        .get(key)
        .copied()
        .unwrap_or_else(|| looks_sensitive(key, value))
}

pub(crate) fn looks_sensitive(key: &str, value: &str) -> bool {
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
    fn sensitive_values_keep_four_characters_at_each_end() {
        let mut config = Config::default();
        config
            .variables
            .insert("API_TOKEN".to_owned(), "abcdefghijklmnop".to_owned());
        assert_eq!(display_value(&config, "API_TOKEN"), "abcd****mnop");

        for value in ["abcd1wxyz", "abcd12345wxyz"] {
            config
                .variables
                .insert("API_TOKEN".to_owned(), value.to_owned());
            assert_eq!(display_value(&config, "API_TOKEN"), "abcd****wxyz");
        }

        config
            .variables
            .insert("API_TOKEN".to_owned(), "甲乙丙丁12345戊己庚辛".to_owned());
        assert_eq!(display_value(&config, "API_TOKEN"), "甲乙丙丁****戊己庚辛");
    }

    #[test]
    fn short_sensitive_values_remain_fully_masked() {
        let mut config = Config::default();
        for value in ["12345678", "short", "甲乙丙丁"] {
            config
                .variables
                .insert("API_TOKEN".to_owned(), value.to_owned());
            assert_eq!(display_value(&config, "API_TOKEN"), "********");
        }
    }

    #[test]
    fn sensitive_affixes_escape_control_characters() {
        let mut config = Config::default();
        config
            .variables
            .insert("API_TOKEN".to_owned(), "ab\n\tcdefghijkl".to_owned());
        assert_eq!(display_value(&config, "API_TOKEN"), "ab\\n\\t****ijkl");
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
