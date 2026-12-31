use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(unix)]
use std::fs::File;
use std::io::Write;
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
    #[arg(long, value_hint=clap::ValueHint::FilePath,help="Write to a new file instead of stdout")]
    pub output: Option<PathBuf>,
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
    #[arg(
        long,
        conflicts_with = "merge",
        help = "Replace global ordinary variables, removing any absent keys"
    )]
    pub replace: bool,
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

pub(crate) fn write_new_file(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let failed = || {
        Error::coded(
            "backup_failed",
            "cannot write backup; use a new file in an existing directory",
        )
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| failed())?;
    tmp.write_all(data)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|_| failed())?;
    tmp.persist_noclobber(path).map_err(|_| failed())?;
    #[cfg(unix)]
    File::open(dir).and_then(|d| d.sync_all()).map_err(|_| {
        Error::coded(
            "partial_failure",
            "backup created; directory sync failed, verify the file",
        )
    })?;
    Ok(())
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
    let data = encode(&config, args.format, style)?;
    if let Some(path) = args.output {
        write_new_file(&path, data.as_bytes())?;
        return Ok(Outcome::plain("Exported to a new file.\n".into()));
    }
    Ok(Outcome::plain(data))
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
                "imports cannot include credentials or legacy profiles",
            ));
        }
        Value::Object(object)
    };
    let config: Config = serde_json::from_value(value)
        .map_err(|_| invalid_json(path, "invalid field types or schema"))?;
    config
        .validate_portable()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Paths;

    fn parse_dotenv(contents: &str) -> Result<Config> {
        parse_dotenv_with(contents, Path::new("fixture.env"), false)
    }

    fn parse_json(contents: &str) -> Result<Config> {
        parse_json_with(contents, Path::new("fixture.json"), false)
    }

    fn sample_config() -> Config {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        config.variables.insert("EMPTY".to_owned(), String::new());
        config.variables.insert(
            "MULTILINE".to_owned(),
            "first line\nsecond line\t\"quoted\" \\ $5 `cmd` # 世界".to_owned(),
        );
        config
            .variables
            .insert("API_TOKEN".to_owned(), "fixture-secret-value".to_owned());
        config.sensitive.insert("API_TOKEN".to_owned(), true);
        config
            .notes
            .insert("EDITOR".to_owned(), "Default editor".to_owned());
        config
    }

    #[test]
    fn format_names_are_lowercase() {
        assert_eq!(Format::Toml.name(), "toml");
        assert_eq!(Format::Json.name(), "json");
        assert_eq!(Format::Dotenv.name(), "dotenv");
    }

    #[test]
    fn dotenv_parses_common_literals_without_evaluation() {
        let config = parse_dotenv(
            "EDITOR=nvim\nEMPTY=\nexport SPACED=\"hello world\"\nSINGLE='$HOME $(touch nope) `cmd`'\nESCAPED=\"a\\n\\t\\\"b\\\\c\\$HOME \\u0041\"\nINLINE=value # comment\nHASH=abc#def\nUNQUOTED=hello world\nUNICODE=\"你好 🌍\"\n",
        )
        .unwrap();
        assert_eq!(config.variables["EDITOR"], "nvim");
        assert_eq!(config.variables["EMPTY"], "");
        assert_eq!(config.variables["SPACED"], "hello world");
        assert_eq!(config.variables["SINGLE"], "$HOME $(touch nope) `cmd`");
        assert_eq!(config.variables["ESCAPED"], "a\n\t\"b\\c$HOME A");
        assert_eq!(config.variables["INLINE"], "value");
        assert_eq!(config.variables["HASH"], "abc#def");
        assert_eq!(config.variables["UNQUOTED"], "hello world");
        assert_eq!(config.variables["UNICODE"], "你好 🌍");
    }

    #[test]
    fn dotenv_rejects_expansion_duplicates_and_invalid_lines_without_echoing_values() {
        for contents in [
            "A=$HOME\n",
            "A=\"$(touch nope)\"\n",
            "A=`touch nope`\n",
            "A=\"unterminated\n",
            "A='unterminated\n",
            "A=\"a\\q\"\n",
            "A=hello \"quoted\"\n",
            "A=value\nA=second-fixture-secret\n",
            "1BAD=value\n",
            "MISSING\n",
            "A=\"value\" trailing-fixture-secret\n",
            "A=value\0fixture-secret\n",
        ] {
            let error = parse_dotenv(contents).unwrap_err();
            assert_eq!(error.code(), "invalid_import_config", "{contents:?}");
            let message = error.to_string();
            assert!(!message.contains("second-fixture-secret"), "{message}");
            assert!(!message.contains("fixture-secret"), "{message}");
            assert!(!message.contains("nope"), "{message}");
        }
    }

    #[test]
    fn dotenv_rejects_case_insensitive_duplicates_on_windows() {
        let error =
            parse_dotenv_with("Path=one\nPATH=two\n", Path::new("fixture.env"), true).unwrap_err();
        assert_eq!(error.code(), "invalid_import_config");
        let result = parse_dotenv("Path=one\nPATH=two\n");
        if cfg!(windows) {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap().variables.len(), 2);
        }
    }

    #[test]
    fn dotenv_round_trips_newlines_and_special_characters() {
        let mut config = sample_config();
        config
            .variables
            .insert("CONTROL".to_owned(), "before\u{1}\u{7f}after".to_owned());
        let encoded = encode_dotenv(&config.variables);
        let decoded = parse_dotenv(&encoded).unwrap();
        assert_eq!(decoded.variables, config.variables);
        assert_eq!(encoded.lines().count(), config.variables.len());
        assert!(encoded.contains("EDITOR=nvim\n"));
        assert!(encoded.contains("EMPTY=\n"));
        assert!(encoded.contains("\\n"));
    }

    #[test]
    fn json_parses_flat_map_and_full_config() {
        let flat =
            parse_json(r#"{"EDITOR":"nvim","EMPTY":"","MULTILINE":"a\nb","UNICODE":"世界"}"#)
                .unwrap();
        assert_eq!(flat.version, FORMAT_VERSION);
        assert_eq!(flat.variables["EDITOR"], "nvim");
        assert_eq!(flat.variables["EMPTY"], "");
        assert_eq!(flat.variables["MULTILINE"], "a\nb");
        assert_eq!(flat.variables["UNICODE"], "世界");
        assert!(flat.sensitive.is_empty());
        assert!(flat.notes.is_empty());

        let version_like = parse_json(r#"{"version":"1.2"}"#).unwrap();
        assert_eq!(version_like.variables["version"], "1.2");

        let full = parse_json(
            r#"{"version":1,"variables":{"EDITOR":"nvim","EMPTY":"","MULTILINE":"first line\nsecond line\t\"quoted\" \\ $5 `cmd` # 世界","API_TOKEN":"fixture-secret-value"},"sensitive":{"API_TOKEN":true},"notes":{"EDITOR":"Default editor"}}"#,
        )
        .unwrap();
        assert_eq!(full, sample_config());
    }

    #[test]
    fn json_round_trips_full_config() {
        let encoded = encode_full(&sample_config(), Format::Json).unwrap();
        let decoded = parse_json(&encoded).unwrap();
        assert_eq!(decoded, sample_config());
        assert!(encoded.ends_with('\n'));
        assert!(!encoded.contains("secrets"));
        assert!(!encoded.contains("profiles"));
    }

    #[test]
    fn json_rejects_duplicate_keys_and_invalid_input_without_echoing_scalars() {
        for contents in [
            r#"{"API_TOKEN":"first","API_TOKEN":"second-fixture-secret"}"#,
            r#"{"version":1,"variables":{"A":"one","A":"second-fixture-secret"}}"#,
            r#"{"version":1,"variables":{"A":"x"},"sensitive":{"A":true,"A":false}}"#,
            r#"{"version":1,"variables":{"A":"x"},"notes":{"A":"one","A":"second-fixture-secret"}}"#,
            r#"{"version":1,"variables":{"A":12345}}"#,
            r#"{"version":1,"variables":{"A":["fixture-array-secret"]}}"#,
            r#"{"version":1,"variables":{"A":"x"},"sensitive":{"A":"fixture-sensitive-secret"}}"#,
            r#"{"version":"fixture-version-secret","variables":{}}"#,
            r#"{"version":1,"secrets":{"A":{"source":"op://fixture-secret"}}}"#,
            r#"{"version":1,"secrets":{},"variables":{}}"#,
            r#"{"version":1,"profiles":{},"variables":{}}"#,
            r#"{"version":1,"profiles":{"dev":{}},"variables":{}}"#,
            r#"{"version":1,"variables":{"1BAD":"fixture-secret"}}"#,
            r#"{"EDITOR":12345}"#,
            r#"{"EDITOR":["fixture-array-secret"]}"#,
            r#"["fixture-array-secret"]"#,
            r#"{"EDITOR": "nvim",}"#,
        ] {
            let error = parse_json(contents).unwrap_err();
            assert_eq!(error.code(), "invalid_import_config", "{contents}");
            let message = error.to_string();
            assert!(!message.contains("fixture-secret"), "{message}");
            assert!(!message.contains("12345"), "{message}");
            assert!(!message.contains("fixture-array-secret"), "{message}");
            assert!(!message.contains("fixture-sensitive-secret"), "{message}");
            assert!(!message.contains("fixture-version-secret"), "{message}");
        }
    }

    #[test]
    fn json_rejects_case_insensitive_duplicate_variables_on_windows() {
        let error = parse_json_with(
            r#"{"Path":"one","PATH":"two"}"#,
            Path::new("fixture.json"),
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_import_config");
        let result = parse_json(r#"{"Path":"one","PATH":"two"}"#);
        if cfg!(windows) {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap().variables.len(), 2);
        }
        let error = parse_json_with(
            r#"{"version":1,"variables":{"Path":"one","PATH":"two"}}"#,
            Path::new("fixture.json"),
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_import_config");
    }

    #[test]
    fn full_documents_transfer_environments_without_secrets() {
        let config: Config = toml::from_str(
            "version = 1\n\n[variables]\nEDITOR = \"nvim\"\n\n[secrets.LOCAL_ONLY]\nsource = \"op://vault/item/field\"\n\n[profiles.dev]\n",
        )
        .unwrap();
        for format in [Format::Toml, Format::Json, Format::Dotenv] {
            let output = encode(&config, format, ExportStyle::Full).unwrap();
            assert!(!output.contains("LOCAL_ONLY"), "{output}");
            assert!(!output.contains("vault"), "{output}");
            assert!(!output.contains("profiles"), "{output}");
            assert_eq!(output.contains("dev"), format != Format::Dotenv, "{output}");
            assert!(output.contains("EDITOR"));
        }
    }

    #[test]
    fn export_formats_redact_values_and_mark_templates_unrestorable() {
        let config = sample_config();
        let toml = encode(&config, Format::Toml, ExportStyle::Redacted).unwrap();
        assert!(!toml.contains("fixture-secret-value"));
        assert!(!toml.contains("Default editor"));
        assert!(toml.contains("<redacted>"));
        assert!(toml.contains(TEMPLATE_HEADER));
        assert!(parse_dotenv(&toml).is_err());

        let json = encode(&config, Format::Json, ExportStyle::Redacted).unwrap();
        assert!(!json.contains("fixture-secret-value"));
        assert!(!json.contains("Default editor"));
        assert!(json.contains(TEMPLATE_FIELD));
        assert!(parse_json(&json).is_err());

        let dotenv = encode(&config, Format::Dotenv, ExportStyle::Redacted).unwrap();
        assert!(!dotenv.contains("fixture-secret-value"));
        assert!(!dotenv.contains("Default editor"));
        assert!(dotenv.starts_with(TEMPLATE_HEADER));
        assert!(parse_dotenv(&dotenv).is_err());

        let keys = encode(&config, Format::Json, ExportStyle::KeysOnly).unwrap();
        assert!(keys.contains("EDITOR"));
        assert!(!keys.contains("nvim"));
        assert!(!keys.contains("fixture-secret-value"));
        assert!(!keys.contains("Default editor"));
        assert!(keys.contains("keys-only; not restorable"));
        assert!(parse_json(&keys).is_err());

        let keys_toml = encode(&config, Format::Toml, ExportStyle::KeysOnly).unwrap();
        assert!(!keys_toml.contains("nvim"));
        assert!(!keys_toml.contains("Default editor"));
        assert!(keys_toml.contains(TEMPLATE_HEADER));
        let keys_dotenv = encode(&config, Format::Dotenv, ExportStyle::KeysOnly).unwrap();
        assert!(!keys_dotenv.contains("nvim"));
        assert!(!keys_dotenv.contains("Default editor"));
        assert!(parse_dotenv(&keys_dotenv).is_err());
    }

    #[test]
    fn redacted_ignores_false_override_and_keys_only_hides_all_values() {
        let mut config = sample_config();
        config.sensitive.insert("API_TOKEN".to_owned(), false);
        config.variables.insert(
            "PLAIN_OVERRIDE".to_owned(),
            "plain-fixture-value".to_owned(),
        );
        config.sensitive.insert("PLAIN_OVERRIDE".to_owned(), true);
        config
            .variables
            .insert("ORDINARY".to_owned(), "ordinary-fixture-value".to_owned());
        for format in [Format::Toml, Format::Json, Format::Dotenv] {
            let redacted = encode(&config, format, ExportStyle::Redacted).unwrap();
            assert!(!redacted.contains("fixture-secret-value"), "{redacted}");
            assert!(!redacted.contains("plain-fixture-value"), "{redacted}");
            assert!(!redacted.contains("Default editor"), "{redacted}");
            assert!(redacted.contains(REDACTED), "{redacted}");
            assert!(redacted.contains("ORDINARY"), "{redacted}");
            assert!(redacted.contains("ordinary-fixture-value"), "{redacted}");

            let keys = encode(&config, format, ExportStyle::KeysOnly).unwrap();
            assert!(keys.contains("API_TOKEN"), "{keys}");
            assert!(keys.contains("ORDINARY"), "{keys}");
            assert!(!keys.contains("fixture-secret-value"), "{keys}");
            assert!(!keys.contains("plain-fixture-value"), "{keys}");
            assert!(!keys.contains("ordinary-fixture-value"), "{keys}");
            assert!(!keys.contains("nvim"), "{keys}");
            assert!(!keys.contains("Default editor"), "{keys}");
        }
    }

    #[test]
    fn template_marker_is_limited_to_leading_comment_block() {
        let multiline = "version = 1\n\n[variables]\nMULTILINE = \"\"\"first\n# envup-template: redacted; not restorable\nsecond\"\"\"\n";
        assert!(!has_template_marker(multiline));
        assert!(toml::from_str::<Config>(multiline).is_ok());
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let source = directory.path().join("multiline.toml");
        std::fs::write(&source, multiline).unwrap();
        let preview = crate::migrate::preview_import_config(
            &source,
            &store,
            crate::migrate::ConfigImportMode::Replace,
        )
        .unwrap();
        assert_eq!(preview.added, 1);

        assert!(has_template_marker(
            "# envup-template: keys-only; not restorable\nEDITOR=nvim\n"
        ));
        assert!(has_template_marker(
            "# note\n\n# envup-template: redacted; not restorable\nversion = 1\n"
        ));
        assert!(!has_template_marker(
            "EDITOR=nvim\n# envup-template: later comment\n"
        ));
    }

    #[test]
    fn export_round_trips_full_formats_through_store() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        store.save_config(&sample_config()).unwrap();
        let args = |format| ExportArgs {
            output: None,
            format,
            redacted: false,
            keys_only: false,
        };
        let toml = export(&store, args(Format::Toml)).unwrap().message;
        let json = export(&store, args(Format::Json)).unwrap().message;
        let dotenv = export(&store, args(Format::Dotenv)).unwrap().message;
        let decoded_toml: Config = toml::from_str(&toml).unwrap();
        assert_eq!(decoded_toml, sample_config());
        assert_eq!(parse_json(&json).unwrap(), sample_config());
        let decoded_dotenv = parse_dotenv(&dotenv).unwrap();
        assert_eq!(decoded_dotenv.variables, sample_config().variables);
        assert!(!dotenv.contains("Default editor"));
    }

    #[test]
    fn templates_are_value_free_and_rejected_by_import() {
        for (name, expected) in [
            ("ssh", "SSH_AUTH_SOCK"),
            ("postgres", "PGPASSWORD"),
            ("openai", "OPENAI_API_KEY"),
            ("github", "GITHUB_TOKEN"),
            ("DOCKER", "DOCKER_HOST"),
        ] {
            let outcome = template(name).unwrap();
            assert!(outcome.message.contains(expected), "{name}");
            assert!(outcome.message.contains("not restorable"));
            assert!(outcome.message.contains("not for import"));
            assert!(outcome.message.contains("envup set"));
            assert!(outcome.message.contains("envup secret"));
            assert!(!outcome.message.to_ascii_lowercase().contains("fill"));
            assert!(
                outcome
                    .message
                    .lines()
                    .all(|line| { line.starts_with('#') || line.ends_with('=') })
            );
            assert_eq!(
                parse_dotenv(&outcome.message).unwrap_err().code(),
                "invalid_import_config"
            );
        }
        let error = template("unknown").unwrap_err();
        assert_eq!(error.code(), "unknown_template");
        assert!(error.to_string().contains("available templates"));
    }

    #[test]
    fn export_rejects_conflicting_template_flags() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let error = export(
            &store,
            ExportArgs {
                output: None,
                format: Format::Json,
                redacted: true,
                keys_only: true,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("cannot be used together"));
    }
}
