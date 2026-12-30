use crate::app::Outcome;
use crate::config::{Config, Store};
use crate::error::{Error, Result};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::collections::BTreeMap;

const TEMPLATE_MARKER: &str = "envup-template:";
const TEMPLATE_HEADER: &str = "# envup-template:";
const REDACTED: &str = "<redacted>";

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Toml,
    Json,
    Dotenv,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Toml => "toml",
            Self::Json => "json",
            Self::Dotenv => "dotenv",
        }
    }
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    #[arg(long, value_enum, default_value = "toml", help = "Output format")]
    pub format: Format,
    #[arg(long, conflicts_with = "keys_only", help = "Mask sensitive values")]
    pub redacted: bool,
    #[arg(
        long,
        conflicts_with = "redacted",
        help = "Print only variable names without values"
    )]
    pub keys_only: bool,
}

enum ExportStyle {
    Full,
    Redacted,
    KeysOnly,
}

pub(crate) fn export(store: &Store, args: ExportArgs) -> Result<Outcome> {
    if args.redacted && args.keys_only {
        return Err(Error::Message(
            "--redacted and --keys-only cannot be used together".to_owned(),
        ));
    }
    let config = store.load_config()?;
    let style = if args.keys_only {
        ExportStyle::KeysOnly
    } else if args.redacted {
        ExportStyle::Redacted
    } else {
        ExportStyle::Full
    };
    Ok(Outcome::plain(encode(&config, args.format, style)?))
}

pub(crate) fn template(name: &str) -> Result<Outcome> {
    let trimmed = name.trim();
    let normalized = trimmed.to_ascii_lowercase();
    let Some(entry) = TEMPLATES
        .iter()
        .find(|(candidate, _)| *candidate == normalized.as_str())
    else {
        return Err(Error::coded(
            "unknown_template",
            format!(
                "unknown template {trimmed}; available templates: docker, github, openai, postgres, ssh"
            ),
        ));
    };
    let (canonical, keys) = *entry;
    let mut output = format!(
        "{TEMPLATE_HEADER} {canonical}; no values, not restorable, not for import; use envup set or envup secret to store values\n"
    );
    for key in keys.iter().copied() {
        output.push_str(key);
        output.push_str("=\n");
    }
    Ok(Outcome::plain(output))
}

const TEMPLATES: &[(&str, &[&str])] = &[
    ("ssh", &["SSH_AUTH_SOCK", "SSH_AGENT_PID", "SSH_ASKPASS"]),
    (
        "postgres",
        &[
            "PGHOST",
            "PGPORT",
            "PGDATABASE",
            "PGUSER",
            "PGPASSWORD",
            "PGSSLMODE",
        ],
    ),
    (
        "openai",
        &[
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "OPENAI_ORG_ID",
            "OPENAI_PROJECT_ID",
            "OPENAI_MODEL",
        ],
    ),
    ("github", &["GITHUB_TOKEN", "GH_TOKEN", "GH_HOST"]),
    (
        "docker",
        &[
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_TLS_VERIFY",
            "DOCKER_CERT_PATH",
            "DOCKER_CONFIG",
        ],
    ),
];

fn encode(config: &Config, format: Format, style: ExportStyle) -> Result<String> {
    match style {
        ExportStyle::Full => encode_full(config, format),
        ExportStyle::Redacted => {
            config.validate()?;
            let variables = config
                .variables
                .iter()
                .map(|(key, value)| {
                    let value = if config.sensitive.get(key) == Some(&true)
                        || crate::redact::looks_sensitive(key, value)
                    {
                        REDACTED.to_owned()
                    } else {
                        value.clone()
                    };
                    (key.clone(), value)
                })
                .collect();
            encode_template(
                config.version,
                &variables,
                format,
                "redacted; not restorable; not for import",
            )
        }
        ExportStyle::KeysOnly => {
            config.validate()?;
            let variables = config
                .variables
                .keys()
                .map(|key| (key.clone(), String::new()))
                .collect();
            encode_template(
                config.version,
                &variables,
                format,
                "keys-only; not restorable; not for import",
            )
        }
    }
}

fn encode_full(config: &Config, format: Format) -> Result<String> {
    match format {
        Format::Toml => Ok(with_trailing_newline(crate::migrate::export_config(
            config,
        )?)),
        Format::Json => {
            config.validate()?;
            let portable = config.portable();
            let output = serde_json::to_string_pretty(&portable)
                .map_err(|_| Error::Message("cannot serialize config as JSON".to_owned()))?;
            Ok(with_trailing_newline(output))
        }
        Format::Dotenv => {
            config.validate()?;
            Ok(encode_dotenv(&config.variables))
        }
    }
}

#[derive(Serialize)]
struct Template<'a> {
    version: u32,
    variables: &'a BTreeMap<String, String>,
    #[serde(rename = "envup-template", skip_serializing_if = "Option::is_none")]
    marker: Option<&'a str>,
}

fn encode_template(
    version: u32,
    variables: &BTreeMap<String, String>,
    format: Format,
    marker: &str,
) -> Result<String> {
    match format {
        Format::Toml => {
            let template = Template {
                version,
                variables,
                marker: None,
            };
            let mut output = format!("{TEMPLATE_HEADER} {marker}\n");
            let serialized = toml::to_string_pretty(&template)
                .map_err(|error| Error::Message(format!("cannot serialize config: {error}")))?;
            output.push_str(&serialized);
            Ok(with_trailing_newline(output))
        }
        Format::Json => {
            let template = Template {
                version,
                variables,
                marker: Some(marker),
            };
            let output = serde_json::to_string_pretty(&template)
                .map_err(|_| Error::Message("cannot serialize config as JSON".to_owned()))?;
            Ok(with_trailing_newline(output))
        }
        Format::Dotenv => {
            let mut output = format!("{TEMPLATE_HEADER} {marker}\n");
            append_dotenv(&mut output, variables);
            Ok(output)
        }
    }
}

fn with_trailing_newline(mut output: String) -> String {
    if !output.ends_with('\n') {
        output.push('\n');
    }
    output
}

fn encode_dotenv(variables: &BTreeMap<String, String>) -> String {
    let mut output = String::new();
    append_dotenv(&mut output, variables);
    output
}

fn append_dotenv(output: &mut String, variables: &BTreeMap<String, String>) {
    for (key, value) in variables {
        output.push_str(key);
        output.push('=');
        output.push_str(&encode_dotenv_value(value));
        output.push('\n');
    }
}

fn encode_dotenv_value(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    if value.bytes().all(is_unquoted_dotenv_byte) {
        return value.to_owned();
    }
    let mut output = String::from("\"");
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '$' => output.push_str("\\$"),
            '`' => output.push_str("\\`"),
            character if character.is_control() => {
                output.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

fn is_unquoted_dotenv_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'_' | b'-' | b'.' | b'/' | b':' | b'@' | b'+' | b',' | b'=' | b'%'
        )
}

pub(crate) fn has_template_marker(contents: &str) -> bool {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(comment) = trimmed.strip_prefix('#') else {
            return false;
        };
        if comment.trim_start().starts_with(TEMPLATE_MARKER) {
            return true;
        }
    }
    false
}
