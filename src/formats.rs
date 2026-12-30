use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::app::Outcome;
use crate::config::{Config, FORMAT_VERSION, Store, validate_key, validate_value};
use crate::error::{Error, Result, io};

const TEMPLATE_FIELD: &str = "envup-template";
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

#[derive(Debug, Args)]
pub struct ImportArgs {
    #[arg(value_hint = clap::ValueHint::FilePath, help = "File to import")]
    pub path: PathBuf,
    #[arg(long, help = "Keep local entries absent from the imported file")]
    pub merge: bool,
    #[arg(long, requires = "merge", help = "Overwrite conflicts when merging")]
    pub force: bool,
    #[arg(long, help = "Preview the import without writing")]
    pub dry_run: bool,
    #[arg(long, help = "Print a structured JSON result")]
    pub json: bool,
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

fn parse_json_with(contents: &str, path: &Path, case_insensitive: bool) -> Result<Config> {
    let UniqueJson(value) = serde_json::from_str::<UniqueJson>(contents).map_err(|error| {
        let raw = error.to_string();
        let detail = if raw.contains("duplicate object key") {
            "duplicate object key".to_owned()
        } else {
            format!(
                "syntax error at line {} column {}",
                error.line(),
                error.column()
            )
        };
        invalid_json(path, &detail)
    })?;
    let Value::Object(mut object) = value else {
        return Err(invalid_json(path, "top-level value must be an object"));
    };
    if object.remove(TEMPLATE_FIELD).is_some() {
        return Err(invalid_json(
            path,
            "templates are not restorable; export without --redacted or --keys-only to restore",
        ));
    }
    let value = if object.values().all(Value::is_string) {
        let mut full = Map::new();
        full.insert("version".to_owned(), Value::from(FORMAT_VERSION));
        full.insert("variables".to_owned(), Value::Object(object));
        Value::Object(full)
    } else {
        if object.contains_key("secrets") || object.contains_key("profiles") {
            return Err(invalid_json(
                path,
                "imports cannot include local secrets or profiles",
            ));
        }
        Value::Object(object)
    };
    let config: Config = serde_json::from_value(value)
        .map_err(|_| invalid_json(path, "invalid field types or schema"))?;
    config
        .validate()
        .map_err(|_| invalid_json(path, "invalid config schema or values"))?;
    if case_insensitive {
        let mut seen = BTreeSet::new();
        for key in config.variables.keys() {
            if !seen.insert(key.to_ascii_lowercase()) {
                return Err(invalid_json(path, "duplicate variable name"));
            }
        }
    }
    Ok(config)
}

fn invalid_json(path: &Path, reason: &str) -> Error {
    Error::coded(
        "invalid_import_config",
        format!(
            "invalid JSON config {}: {reason}; check the document syntax and schema",
            path.display()
        ),
    )
}

pub(crate) fn parse_json_file(path: &Path) -> Result<Config> {
    let contents = std::fs::read_to_string(path)
        .map_err(|error| io("cannot read JSON config", path, error))?;
    parse_json_with(&contents, path, cfg!(windows))
}

struct UniqueJson(Value);

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer
            .deserialize_any(UniqueJsonVisitor)
            .map(UniqueJson)
    }
}

struct UniqueJsonVisitor;

impl<'de> Visitor<'de> for UniqueJsonVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, value: bool) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E>(self, value: f64) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| <E as de::Error>::custom("invalid JSON number"))
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Null)
    }

    fn visit_none<E>(self) -> std::result::Result<Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Null)
    }

    fn visit_seq<A>(self, mut sequence: A) -> std::result::Result<Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(UniqueJson(value)) = sequence.next_element::<UniqueJson>()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A>(self, mut map: A) -> std::result::Result<Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let UniqueJson(value) = map.next_value::<UniqueJson>()?;
            if object.insert(key, value).is_some() {
                return Err(<A::Error as de::Error>::custom("duplicate object key"));
            }
        }
        Ok(Value::Object(object))
    }
}

fn parse_dotenv_with(contents: &str, path: &Path, case_insensitive: bool) -> Result<Config> {
    if has_template_marker(contents) {
        return Err(Error::coded(
            "invalid_import_config",
            format!(
                "invalid dotenv config {}: templates are not restorable; export without --redacted or --keys-only to restore",
                path.display()
            ),
        ));
    }
    let mut variables = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (index, raw_line) in contents.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let remainder = line
            .strip_prefix("export")
            .filter(|rest| rest.chars().next().is_some_and(char::is_whitespace))
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((key_part, value_part)) = remainder.split_once('=') else {
            return Err(invalid_dotenv(path, line_number, "expected KEY=VALUE"));
        };
        let key = key_part.trim();
        validate_key(key)
            .map_err(|_| invalid_dotenv(path, line_number, "invalid variable name"))?;
        let normalized = if case_insensitive {
            key.to_ascii_lowercase()
        } else {
            key.to_owned()
        };
        if !seen.insert(normalized) {
            return Err(invalid_dotenv(path, line_number, "duplicate variable name"));
        }
        let value_part = value_part.trim_start();
        let value = if value_part.is_empty() {
            String::new()
        } else if value_part.starts_with('"') {
            parse_dotenv_double(value_part)
                .map_err(|reason| invalid_dotenv(path, line_number, &reason))?
        } else if value_part.starts_with('\'') {
            parse_dotenv_single(value_part)
                .map_err(|reason| invalid_dotenv(path, line_number, &reason))?
        } else {
            parse_dotenv_unquoted(value_part)
                .map_err(|reason| invalid_dotenv(path, line_number, &reason))?
        };
        validate_value(&value)
            .map_err(|_| invalid_dotenv(path, line_number, "values cannot contain NUL"))?;
        variables.insert(key.to_owned(), value);
    }
    let config = Config {
        version: FORMAT_VERSION,
        variables,
        ..Config::default()
    };
    config.validate().map_err(|_| {
        Error::coded(
            "invalid_import_config",
            format!(
                "invalid dotenv config {}: invalid config schema or values; check the document syntax and schema",
                path.display()
            ),
        )
    })?;
    Ok(config)
}

fn invalid_dotenv(path: &Path, line: usize, reason: &str) -> Error {
    Error::coded(
        "invalid_import_config",
        format!(
            "invalid dotenv config {} at line {line}: {reason}; check the document syntax and schema",
            path.display()
        ),
    )
}

pub(crate) fn parse_dotenv_file(path: &Path) -> Result<Config> {
    let contents = std::fs::read_to_string(path)
        .map_err(|error| io("cannot read dotenv file", path, error))?;
    parse_dotenv_with(&contents, path, cfg!(windows))
}

fn parse_dotenv_double(input: &str) -> std::result::Result<String, String> {
    let mut chars = input.chars();
    if chars.next() != Some('"') {
        return Err("expected double quote".to_owned());
    }
    let mut output = String::new();
    let mut closed = false;
    while let Some(character) = chars.next() {
        match character {
            '"' => {
                closed = true;
                break;
            }
            '\\' => {
                let escaped = chars
                    .next()
                    .ok_or_else(|| "incomplete escape sequence".to_owned())?;
                match escaped {
                    'n' => output.push('\n'),
                    'r' => output.push('\r'),
                    't' => output.push('\t'),
                    'b' => output.push('\u{8}'),
                    'f' => output.push('\u{c}'),
                    '"' => output.push('"'),
                    '\'' => output.push('\''),
                    '\\' => output.push('\\'),
                    '$' => output.push('$'),
                    '`' => output.push('`'),
                    'u' => {
                        let mut digits = String::new();
                        for _ in 0..4 {
                            digits.push(
                                chars
                                    .next()
                                    .ok_or_else(|| "incomplete Unicode escape".to_owned())?,
                            );
                        }
                        let value = u32::from_str_radix(&digits, 16)
                            .map_err(|_| "invalid Unicode escape".to_owned())?;
                        let decoded = char::from_u32(value)
                            .ok_or_else(|| "invalid Unicode escape".to_owned())?;
                        output.push(decoded);
                    }
                    _ => return Err("unsupported escape sequence".to_owned()),
                }
            }
            '$' | '`' => {
                return Err(
                    "unescaped variable or command expansion is not supported; use single quotes or escape the character"
                        .to_owned(),
                );
            }
            character => output.push(character),
        }
    }
    if !closed {
        return Err("unterminated double quote".to_owned());
    }
    ensure_dotenv_trailing(chars)?;
    Ok(output)
}

fn parse_dotenv_single(input: &str) -> std::result::Result<String, String> {
    let mut chars = input.chars();
    if chars.next() != Some('\'') {
        return Err("expected single quote".to_owned());
    }
    let mut output = String::new();
    let mut closed = false;
    for character in chars.by_ref() {
        if character == '\'' {
            closed = true;
            break;
        }
        output.push(character);
    }
    if !closed {
        return Err("unterminated single quote".to_owned());
    }
    ensure_dotenv_trailing(chars)?;
    Ok(output)
}

fn ensure_dotenv_trailing(chars: std::str::Chars<'_>) -> std::result::Result<(), String> {
    let trailing: String = chars.collect();
    let trailing = trailing.trim();
    if trailing.is_empty() || trailing.starts_with('#') {
        Ok(())
    } else {
        Err("unexpected characters after quoted value".to_owned())
    }
}

fn parse_dotenv_unquoted(input: &str) -> std::result::Result<String, String> {
    let mut output = String::new();
    let mut after_whitespace = true;
    for character in input.chars() {
        if character == '#' && after_whitespace {
            break;
        }
        match character {
            '"' | '\'' => {
                return Err("unexpected quote in unquoted value; quote the entire value".to_owned());
            }
            '$' | '`' => {
                return Err(
                    "unescaped variable or command expansion is not supported; use single quotes or escape the character"
                        .to_owned(),
                );
            }
            character => {
                output.push(character);
                after_whitespace = character.is_whitespace();
            }
        }
    }
    while output
        .chars()
        .next_back()
        .is_some_and(|character| character.is_whitespace())
    {
        output.pop();
    }
    Ok(output)
}
