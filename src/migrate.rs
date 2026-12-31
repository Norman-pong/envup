use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::config::{Config, Store, validate_key, validate_value};
use crate::error::{Error, Result, io};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportShell {
    Fish,
    Bash,
    Zsh,
}

impl ImportShell {
    pub fn id(self) -> &'static str {
        match self {
            Self::Fish => "fish",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Fish => "Fish",
            Self::Bash => "Bash",
            Self::Zsh => "Zsh",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub count: usize,
    pub skipped_path_lines: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreview {
    pub report: ImportReport,
    pub added: usize,
    pub unchanged: usize,
    pub conflicts: Vec<String>,
}

#[derive(Debug)]
struct Parsed {
    variables: BTreeMap<String, String>,
    skipped_path_lines: Vec<usize>,
}

#[derive(Default)]
struct ImportPlan {
    added: Vec<String>,
    unchanged: usize,
    conflicts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigImportMode {
    Replace,
    Merge,
    MergeForce,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ConfigImportPreview {
    pub scopes_added: usize,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub conflicts: Vec<String>,
}

pub fn export_config(config: &Config) -> Result<String> {
    config.validate()?;
    let portable = config.portable();
    toml::to_string_pretty(&portable)
        .map_err(|error| Error::Message(format!("cannot serialize config: {error}")))
}

pub fn import(path: &Path, store: &Store) -> Result<usize> {
    import_with_skip_path(path, store, false).map(|report| report.count)
}

pub fn import_with_skip_path(path: &Path, store: &Store, skip_path: bool) -> Result<ImportReport> {
    import_shell(ImportShell::Fish, path, store, skip_path)
}

pub fn import_shell(
    shell: ImportShell,
    path: &Path,
    store: &Store,
    skip_path: bool,
) -> Result<ImportReport> {
    let parsed = parse_file(shell, path, skip_path)?;
    let _lock = store.lock()?;
    let mut config = store.load_config()?;
    let plan = import_plan(&config, &parsed.variables, cfg!(windows));
    if let Some(key) = plan.conflicts.first() {
        return Err(Error::coded(
            "import_conflict",
            format!("import conflict for {key}; resolve it in config.toml before importing again"),
        ));
    }

    for key in plan.added {
        let value = parsed.variables[&key].clone();
        config.variables.insert(key, value);
    }
    store.save_config(&config)?;
    Ok(ImportReport {
        count: parsed.variables.len(),
        skipped_path_lines: parsed.skipped_path_lines,
    })
}

pub fn preview_import_shell(
    shell: ImportShell,
    path: &Path,
    store: &Store,
    skip_path: bool,
) -> Result<ImportPreview> {
    let parsed = parse_file(shell, path, skip_path)?;
    let config = store.load_config()?;
    let plan = import_plan(&config, &parsed.variables, cfg!(windows));
    Ok(ImportPreview {
        report: ImportReport {
            count: parsed.variables.len(),
            skipped_path_lines: parsed.skipped_path_lines,
        },
        added: plan.added.len(),
        unchanged: plan.unchanged,
        conflicts: plan.conflicts,
    })
}

pub fn preview_import_config(
    path: &Path,
    store: &Store,
    mode: ConfigImportMode,
) -> Result<ConfigImportPreview> {
    transfer(path, store, mode, crate::formats::Format::Toml, true)
}

pub fn import_config(
    path: &Path,
    store: &Store,
    mode: ConfigImportMode,
) -> Result<ConfigImportPreview> {
    transfer(path, store, mode, crate::formats::Format::Toml, false)
}

pub(crate) fn transfer(
    path: &Path,
    store: &Store,
    mode: ConfigImportMode,
    format: crate::formats::Format,
    dry_run: bool,
) -> Result<ConfigImportPreview> {
    let imported = match format {
        crate::formats::Format::Toml => parse_config_file(path)?,
        crate::formats::Format::Json => crate::formats::parse_json_file(path)?,
        crate::formats::Format::Dotenv => crate::formats::parse_dotenv_file(path)?,
    };
    let _lock = (!dry_run).then(|| store.lock()).transpose()?;
    let current = store.load_config()?;
    let mut preview = config_import_plan(&current, &imported, mode, cfg!(windows));
    let mut updated = apply_import_config(&current, &imported, mode, cfg!(windows));
    for (scope, input) in &imported.profiles {
        let name = crate::config::lookup(&current.profiles, scope).unwrap_or(scope);
        let layer = updated.profiles.entry(name.to_owned()).or_default();
        if !current.profiles.contains_key(name) {
            preview.scopes_added += 1;
        }
        for (key, value) in &input.variables {
            let existing = crate::config::lookup(&layer.variables, key)
                .unwrap_or(key)
                .to_owned();
            if crate::config::lookup(&current.secrets, key).is_some()
                || crate::config::lookup(&layer.secrets, key).is_some()
            {
                preview.conflicts.push(format!("{name}/{key}"));
                continue;
            }
            match layer.variables.get(&existing) {
                None => preview.added += 1,
                Some(old) if old == value => preview.unchanged += 1,
                Some(_) if mode == ConfigImportMode::MergeForce => preview.changed += 1,
                Some(_) => {
                    preview.conflicts.push(format!("{name}/{key}"));
                    continue;
                }
            }
            layer.variables.insert(existing, value.clone());
        }
    }
    if preview.conflicts.is_empty() {
        updated.validate()?;
    }
    if dry_run {
        return Ok(preview);
    }
    if let Some(key) = preview.conflicts.first() {
        return Err(import_conflict_error(&current, key, cfg!(windows)));
    }
    store.save_config(&updated)?;
    Ok(preview)
}

fn import_conflict_error(current: &Config, key: &str, case_insensitive: bool) -> Error {
    if secret_alias_exists(
        current,
        key.rsplit('/').next().unwrap_or(key),
        case_insensitive,
    ) {
        return Error::coded(
            "import_conflict",
            format!(
                "import conflict for {key}; it conflicts with a local secret alias and cannot be overwritten"
            ),
        );
    }
    Error::coded(
        "import_conflict",
        format!("import conflict for {key}; use --merge --force to overwrite it"),
    )
}

fn parse_config_file(path: &Path) -> Result<Config> {
    let contents = std::fs::read_to_string(path)
        .map_err(|error| io("cannot read TOML config", path, error))?;
    if crate::formats::has_template_marker(&contents) {
        return Err(Error::coded(
            "invalid_import_config",
            format!(
                "invalid TOML config {}: templates are not restorable; export without --redacted or --keys-only to restore",
                path.display()
            ),
        ));
    }
    let config: Config = toml::from_str(&contents).map_err(|error| {
        let location = error
            .span()
            .map(|span| format!(" at byte {}", span.start))
            .unwrap_or_default();
        Error::coded(
            "invalid_import_config",
            format!(
                "invalid TOML config {}{location}; check the document syntax and schema",
                path.display()
            ),
        )
    })?;
    if !config.shares.is_empty()
        || !config.secrets.is_empty()
        || !config.grants.is_empty()
        || config.profiles.values().any(|p| !p.secrets.is_empty())
    {
        return Err(Error::coded(
            "invalid_import_config",
            format!(
                "invalid TOML config {}: imports cannot include credentials, bindings or grants",
                path.display()
            ),
        ));
    }
    config.validate_portable().map_err(|error| {
        Error::coded(
            "invalid_import_config",
            format!("invalid TOML config {}: {error}", path.display()),
        )
    })?;
    Ok(config)
}

fn config_import_plan(
    current: &Config,
    imported: &Config,
    mode: ConfigImportMode,
    case_insensitive: bool,
) -> ConfigImportPreview {
    let mut preview = ConfigImportPreview::default();
    for (key, value) in &imported.variables {
        if secret_alias_exists(current, key, case_insensitive) {
            preview.conflicts.push(key.clone());
            continue;
        }
        let Some(current_key) = existing_config_key(current, key, case_insensitive) else {
            preview.added += 1;
            continue;
        };
        let value_changed = current.variables[current_key] != *value;
        let sensitive_changed = metadata_changed(
            current.sensitive.get(current_key),
            imported.sensitive.get(key),
            mode == ConfigImportMode::Replace,
        );
        let note_changed = metadata_changed(
            current.notes.get(current_key),
            imported.notes.get(key),
            mode == ConfigImportMode::Replace,
        );
        let metadata_conflict = |current: Option<&bool>, imported: Option<&bool>| {
            mode == ConfigImportMode::Merge
                && current.is_some()
                && imported.is_some()
                && current != imported
        };
        let sensitive_conflict = metadata_conflict(
            current.sensitive.get(current_key),
            imported.sensitive.get(key),
        );
        let note_conflict = mode == ConfigImportMode::Merge
            && current.notes.contains_key(current_key)
            && imported.notes.contains_key(key)
            && current.notes.get(current_key) != imported.notes.get(key);
        if (mode == ConfigImportMode::Merge && value_changed) || sensitive_conflict || note_conflict
        {
            preview.conflicts.push(key.clone());
        } else if value_changed || sensitive_changed || note_changed {
            preview.changed += 1;
        } else {
            preview.unchanged += 1;
        }
    }
    if mode == ConfigImportMode::Replace {
        preview.removed = current
            .variables
            .keys()
            .filter(|key| existing_config_key(imported, key, case_insensitive).is_none())
            .count();
    }
    preview
}

fn metadata_changed<T: PartialEq>(
    current: Option<&T>,
    imported: Option<&T>,
    compare_absent: bool,
) -> bool {
    if compare_absent {
        current != imported
    } else {
        imported.is_some() && current != imported
    }
}

fn merge_config(current: &Config, imported: &Config, case_insensitive: bool) -> Config {
    let mut merged = current.clone();
    for (key, value) in &imported.variables {
        let target = existing_config_key(current, key, case_insensitive).unwrap_or(key);
        merged.variables.insert(target.to_owned(), value.clone());
        if let Some(sensitive) = imported.sensitive.get(key) {
            merged.sensitive.insert(target.to_owned(), *sensitive);
        }
        if let Some(note) = imported.notes.get(key) {
            merged.notes.insert(target.to_owned(), note.clone());
        }
    }
    merged
}

fn apply_import_config(
    current: &Config,
    imported: &Config,
    mode: ConfigImportMode,
    case_insensitive: bool,
) -> Config {
    if mode != ConfigImportMode::Replace {
        return merge_config(current, imported, case_insensitive);
    }
    Config {
        secrets: current.secrets.clone(),
        profiles: current.profiles.clone(),
        grants: current.grants.clone(),
        shares: current.shares.clone(),
        ..imported.clone()
    }
}

fn existing_config_key<'a>(
    config: &'a Config,
    key: &str,
    case_insensitive: bool,
) -> Option<&'a str> {
    crate::config::lookup_for_platform(&config.variables, key, case_insensitive)
}

fn secret_alias_exists(config: &Config, key: &str, case_insensitive: bool) -> bool {
    crate::config::lookup_for_platform(&config.secrets, key, case_insensitive).is_some()
        || config.profiles.values().any(|profile| {
            crate::config::lookup_for_platform(&profile.secrets, key, case_insensitive).is_some()
        })
}

fn import_plan(
    config: &Config,
    variables: &BTreeMap<String, String>,
    case_insensitive: bool,
) -> ImportPlan {
    let mut plan = ImportPlan::default();
    let mut added_case_keys = BTreeSet::new();
    for (key, value) in variables {
        if secret_alias_exists(config, key, case_insensitive) {
            plan.conflicts.push(key.clone());
            continue;
        }
        if let Some(existing) = existing_config_key(config, key, case_insensitive) {
            if &config.variables[existing] == value {
                plan.unchanged += 1;
            } else {
                plan.conflicts.push(key.clone());
            }
            continue;
        }
        if case_insensitive && !added_case_keys.insert(key.to_ascii_lowercase()) {
            plan.conflicts.push(key.clone());
            continue;
        }
        plan.added.push(key.clone());
    }
    plan
}

fn parse_file(shell: ImportShell, path: &Path, skip_path: bool) -> Result<Parsed> {
    let action = match shell {
        ImportShell::Fish => "cannot read Fish environment file",
        ImportShell::Bash => "cannot read Bash environment file",
        ImportShell::Zsh => "cannot read Zsh environment file",
    };
    let contents = std::fs::read_to_string(path).map_err(|error| io(action, path, error))?;
    let parsed = match shell {
        ImportShell::Fish => parse_fish_with_skip_path(&contents, skip_path),
        ImportShell::Bash | ImportShell::Zsh => parse_posix(&contents, shell),
    }
    .map_err(|error| match error {
        Error::Message(message) => {
            let code = if message.contains("variable or command expansion") {
                "dynamic_expansion"
            } else {
                "unsupported_import_line"
            };
            Error::coded(code, message)
        }
        other => other,
    })?;
    Ok(parsed)
}

pub fn parse(contents: &str) -> Result<BTreeMap<String, String>> {
    parse_fish_with_skip_path(contents, false).map(|parsed| parsed.variables)
}

fn parse_fish_with_skip_path(contents: &str, skip_path: bool) -> Result<Parsed> {
    let mut variables = BTreeMap::new();
    let mut skipped_path_lines = Vec::new();
    for (index, line) in contents.lines().enumerate() {
        let line_number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if is_fish_add_path(line) {
            if !skip_path {
                return Err(Error::Message(format!(
                    "unsupported Fish import line {line_number}: fish_add_path requires --skip-path; PATH must be migrated separately"
                )));
            }
            if line.bytes().any(|byte| matches!(byte, b';' | b'|' | b'&')) {
                return Err(Error::Message(format!(
                    "unsupported Fish import line {line_number}: compound fish_add_path commands are not supported"
                )));
            }
            skipped_path_lines.push(line_number);
            continue;
        }
        let remainder = line.strip_prefix("set -gx ").ok_or_else(|| {
            Error::Message(format!(
                "unsupported Fish import line {line_number}; expected set -gx KEY VALUE"
            ))
        })?;
        let key_end = remainder.find(char::is_whitespace).ok_or_else(|| {
            Error::Message(format!("missing value on Fish import line {line_number}"))
        })?;
        let (key, remainder) = remainder.split_at(key_end);
        validate_key(key).map_err(|_| {
            Error::Message(format!(
                "invalid variable name on Fish import line {line_number}"
            ))
        })?;
        let value = parse_value(remainder.trim_start()).map_err(|message| {
            Error::Message(format!(
                "unsupported value on Fish import line {line_number}: {message}"
            ))
        })?;
        validate_value(&value)?;
        variables.insert(key.to_owned(), value);
    }
    Ok(Parsed {
        variables,
        skipped_path_lines,
    })
}

fn parse_posix(contents: &str, shell: ImportShell) -> Result<Parsed> {
    let shell_name = shell.name();
    let mut variables = BTreeMap::new();
    for (index, line) in contents.lines().enumerate() {
        let line_number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let remainder = line
            .strip_prefix("export")
            .filter(|remainder| remainder.chars().next().is_some_and(char::is_whitespace))
            .map(str::trim_start)
            .ok_or_else(|| {
                Error::Message(format!(
                    "unsupported {shell_name} import line {line_number}; expected export KEY=VALUE"
                ))
            })?;
        let (key, value) = remainder.split_once('=').ok_or_else(|| {
            Error::Message(format!(
                "missing value on {shell_name} import line {line_number}; expected export KEY=VALUE"
            ))
        })?;
        validate_key(key).map_err(|_| {
            Error::Message(format!(
                "invalid variable name on {shell_name} import line {line_number}"
            ))
        })?;
        let value = parse_posix_value(value, shell).map_err(|message| {
            Error::Message(format!(
                "unsupported value on {shell_name} import line {line_number}: {message}"
            ))
        })?;
        validate_value(&value)?;
        variables.insert(key.to_owned(), value);
    }
    Ok(Parsed {
        variables,
        skipped_path_lines: Vec::new(),
    })
}

fn parse_posix_value(input: &str, shell: ImportShell) -> std::result::Result<String, String> {
    if shell == ImportShell::Zsh && input.starts_with('=') {
        return Err(
            "unescaped variable or command expansion is not supported; use single quotes or escape the character"
                .to_owned(),
        );
    }
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    let mut single_quoted = false;
    let mut double_quoted = false;

    while let Some(character) = chars.next() {
        if single_quoted {
            if character == '\'' {
                single_quoted = false;
            } else {
                output.push(character);
            }
            continue;
        }

        if double_quoted {
            match character {
                '"' => double_quoted = false,
                '$' | '`' => {
                    return Err(
                        "unescaped variable or command expansion is not supported; use single quotes or escape the character"
                            .to_owned(),
                    );
                }
                '\\' => {
                    let escaped = chars.next().ok_or_else(|| "incomplete escape".to_owned())?;
                    match escaped {
                        '"' | '\\' | '$' | '`' => output.push(escaped),
                        '\n' => return Err("line continuations are not supported".to_owned()),
                        other => {
                            output.push('\\');
                            output.push(other);
                        }
                    }
                }
                character => output.push(character),
            }
            continue;
        }

        match character {
            '\'' => single_quoted = true,
            '"' => double_quoted = true,
            character if character.is_whitespace() => {
                let trailing = chars.clone().collect::<String>();
                let trailing = trailing.trim_start();
                if !trailing.is_empty() && !trailing.starts_with('#') {
                    return Err("unescaped whitespace or multiple assignments".to_owned());
                }
                break;
            }
            '\\' => {
                let escaped = chars.next().ok_or_else(|| "incomplete escape".to_owned())?;
                if escaped == '\n' {
                    return Err("line continuations are not supported".to_owned());
                }
                output.push(escaped);
            }
            '$' | '`' => {
                return Err(
                    "unescaped variable or command expansion is not supported; use single quotes or escape the character"
                        .to_owned(),
                );
            }
            ';' | '|' | '&' | '<' | '>' | '(' | ')' => {
                return Err("shell operators and redirections are not supported".to_owned());
            }
            '*' | '?' | '[' | ']' | '{' | '}' | '~' | '^' | '#' => {
                return Err(
                    "unquoted expansion or pattern syntax is not supported; use single quotes for literal values"
                        .to_owned(),
                );
            }
            character => output.push(character),
        }
    }

    if single_quoted {
        return Err("unterminated single quote".to_owned());
    }
    if double_quoted {
        return Err("unterminated double quote".to_owned());
    }
    Ok(output)
}

fn is_fish_add_path(line: &str) -> bool {
    line.strip_prefix("fish_add_path").is_some_and(|remainder| {
        remainder.is_empty() || remainder.chars().next().is_some_and(char::is_whitespace)
    })
}

fn parse_value(input: &str) -> std::result::Result<String, String> {
    if input.is_empty() {
        return Err("value is missing".to_owned());
    }
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    let mut single_quoted = false;
    let mut double_quoted = false;

    while let Some(character) = chars.next() {
        if single_quoted {
            match character {
                '\'' => single_quoted = false,
                '\\' => {
                    let escaped = chars.next().ok_or_else(|| "incomplete escape".to_owned())?;
                    if escaped == '\'' || escaped == '\\' {
                        output.push(escaped);
                    } else {
                        output.push('\\');
                        output.push(escaped);
                    }
                }
                character => output.push(character),
            }
            continue;
        }

        if double_quoted {
            match character {
                '"' => double_quoted = false,
                '$' => {
                    return Err(
                        "unescaped variable or command expansion is not supported; use a literal or escape $ as \\$"
                            .to_owned(),
                    );
                }
                '\\' => {
                    let escaped = chars.next().ok_or_else(|| "incomplete escape".to_owned())?;
                    match escaped {
                        '"' | '\\' | '$' => output.push(escaped),
                        '\n' => return Err("line continuations are not supported".to_owned()),
                        other => {
                            output.push('\\');
                            output.push(other);
                        }
                    }
                }
                character => output.push(character),
            }
            continue;
        }

        match character {
            '\'' => single_quoted = true,
            '"' => double_quoted = true,
            character if character.is_whitespace() => {
                if chars.clone().any(|character| !character.is_whitespace()) {
                    return Err("unescaped whitespace or multiple values".to_owned());
                }
                break;
            }
            '\\' => {
                let escaped = chars.next().ok_or_else(|| "incomplete escape".to_owned())?;
                match escaped {
                    'n' => output.push('\n'),
                    'r' => output.push('\r'),
                    't' => output.push('\t'),
                    'e' => output.push('\u{1b}'),
                    'x' => output.push(read_hex(&mut chars, 2)?),
                    'u' => output.push(read_hex(&mut chars, 4)?),
                    'U' => output.push(read_hex(&mut chars, 8)?),
                    'c' => output.push(read_control(&mut chars)?),
                    '\n' => return Err("line continuations are not supported".to_owned()),
                    other => output.push(other),
                }
            }
            character => output.push(character),
        }
    }

    if single_quoted {
        return Err("unterminated single quote".to_owned());
    }
    if double_quoted {
        return Err("unterminated double quote".to_owned());
    }
    Ok(output)
}

fn read_hex<I>(
    chars: &mut std::iter::Peekable<I>,
    count: usize,
) -> std::result::Result<char, String>
where
    I: Iterator<Item = char>,
{
    let mut digits = String::new();
    for _ in 0..count {
        digits.push(
            chars
                .next()
                .ok_or_else(|| "incomplete hexadecimal escape".to_owned())?,
        );
    }
    let value =
        u32::from_str_radix(&digits, 16).map_err(|_| "invalid hexadecimal escape".to_owned())?;
    char::from_u32(value).ok_or_else(|| "invalid Unicode escape".to_owned())
}

fn read_control<I>(chars: &mut std::iter::Peekable<I>) -> std::result::Result<char, String>
where
    I: Iterator<Item = char>,
{
    let character = chars
        .next()
        .ok_or_else(|| "incomplete control escape".to_owned())?;
    let value = match character {
        '@' => 0,
        'A'..='Z' => character as u32 - 'A' as u32 + 1,
        'a'..='z' => character as u32 - 'a' as u32 + 1,
        '[' => 27,
        '\\' => 28,
        ']' => 29,
        '^' => 30,
        '_' => 31,
        '?' => 127,
        _ => return Err("invalid control escape".to_owned()),
    };
    char::from_u32(value).ok_or_else(|| "invalid control escape".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Paths as StorePaths;

    #[test]
    fn parses_generated_fish_assignments_without_executing_them() {
        let variables = parse(
            "set -gx EDITOR nvim\nset -gx EMPTY ''\nset -gx SPACED hello\\ world\nset -gx QUOTED 'a b'\nset -gx HEX \\x41\nset -gx SUB '$(touch nope)'\n",
        )
        .unwrap();
        assert_eq!(variables["EDITOR"], "nvim");
        assert_eq!(variables["EMPTY"], "");
        assert_eq!(variables["SPACED"], "hello world");
        assert_eq!(variables["QUOTED"], "a b");
        assert_eq!(variables["HEX"], "A");
        assert_eq!(variables["SUB"], "$(touch nope)");
    }

    #[test]
    fn decodes_fish_control_escapes() {
        let variables = parse("set -gx CONTROL a\\cab\n").unwrap();
        assert_eq!(variables["CONTROL"], "a\u{1}b");
    }

    #[test]
    fn parses_literal_double_quoted_fish_values() {
        let variables = parse(
            r#"set -gx DOUBLE "hello world"
set -gx EMPTY_DOUBLE ""
set -gx ESCAPED "a\$HOME\"b\\c"
set -gx BACKSLASH "a\nb"
set -gx CONCAT pre"hello world"'!'
"#,
        )
        .unwrap();
        assert_eq!(variables["DOUBLE"], "hello world");
        assert_eq!(variables["EMPTY_DOUBLE"], "");
        assert_eq!(variables["ESCAPED"], "a$HOME\"b\\c");
        assert_eq!(variables["BACKSLASH"], "a\\nb");
        assert_eq!(variables["CONCAT"], "prehello world!");
    }

    #[test]
    fn rejects_dynamic_double_quoted_expansions() {
        for source in [
            r#"set -gx HOME_COPY "$HOME""#,
            r#"set -gx SUB "$(touch nope)""#,
        ] {
            let error = parse(source).unwrap_err().to_string();
            assert!(error.contains("line 1"));
            assert!(error.contains("expansion"));
        }
        assert!(parse(r#"set -gx BROKEN "value"#).is_err());
    }

    #[test]
    fn skips_only_standalone_fish_add_path_lines_when_requested() {
        let source =
            "fish_add_path /example\nset -gx EDITOR nvim\nfish_add_path --prepend '/other path'\n";
        let error = parse(source).unwrap_err().to_string();
        assert!(error.contains("line 1"));
        assert!(error.contains("--skip-path"));

        let parsed = parse_fish_with_skip_path(source, true).unwrap();
        assert_eq!(parsed.variables["EDITOR"], "nvim");
        assert_eq!(parsed.skipped_path_lines, vec![1, 3]);

        for source in [
            "fish_add_path /example; set -gx OTHER value\n",
            "fish_add_path /example && set -gx OTHER value\n",
            "fish_add_path /example || set -gx OTHER value\n",
            "fish_add_path /example | cat\n",
            "fish_add_path /example &\n",
        ] {
            let error = parse_fish_with_skip_path(source, true)
                .unwrap_err()
                .to_string();
            assert!(error.contains("line 1"));
            assert!(error.contains("compound"));
        }
        assert!(parse_fish_with_skip_path("fish_add_pathology /example\n", true).is_err());
    }

    #[test]
    fn parses_literal_bash_and_zsh_exports() {
        let source = r#"export EDITOR=nvim
export EMPTY=
export EMPTY_DOUBLE=""
export SPACED='hello world'
export DOUBLE="hello world"
export ESCAPED="a\$HOME\"b\\c\`d"
export CONCAT=pre"hello world"'!'
export SINGLE_QUOTE='a'\''b'
export COMMENTED=value # example comment
export BACKSLASH="a\nb"
export LITERAL='$HOME $(touch nope) `touch nope`'
"#;
        for shell in [ImportShell::Bash, ImportShell::Zsh] {
            let variables = parse_posix(source, shell).unwrap().variables;
            assert_eq!(variables["EDITOR"], "nvim");
            assert_eq!(variables["EMPTY"], "");
            assert_eq!(variables["EMPTY_DOUBLE"], "");
            assert_eq!(variables["SPACED"], "hello world");
            assert_eq!(variables["DOUBLE"], "hello world");
            assert_eq!(variables["ESCAPED"], "a$HOME\"b\\c`d");
            assert_eq!(variables["CONCAT"], "prehello world!");
            assert_eq!(variables["SINGLE_QUOTE"], "a'b");
            assert_eq!(variables["COMMENTED"], "value");
            assert_eq!(variables["BACKSLASH"], "a\\nb");
            assert_eq!(variables["LITERAL"], "$HOME $(touch nope) `touch nope`");
        }
    }

    #[test]
    fn rejects_dynamic_bash_and_zsh_exports() {
        for shell in [ImportShell::Bash, ImportShell::Zsh] {
            for source in [
                "export HOME_COPY=$HOME",
                r#"export HOME_COPY="$HOME""#,
                "export SUB=$(touch nope)",
                r#"export SUB="$(touch nope)""#,
                "export SUB=`touch nope`",
                r#"export SUB="`touch nope`""#,
                "export VALUE=one; export OTHER=two",
                "export VALUE=one && export OTHER=two",
                "export VALUE=one | cat",
                "export VALUE=~/somewhere",
                "export VALUE=foo*",
            ] {
                let error = parse_posix(source, shell).unwrap_err().to_string();
                assert!(error.contains(shell.name()), "{error}");
                assert!(error.contains("line 1"), "{error}");
                assert!(!error.contains("nope"), "{error}");
            }
        }
    }

    #[test]
    fn case_insensitive_import_plan_handles_existing_and_internal_keys() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "vi".to_owned());

        let variables = BTreeMap::from([("editor".to_owned(), "vim".to_owned())]);
        let plan = import_plan(&config, &variables, true);
        assert!(plan.added.is_empty());
        assert_eq!(plan.conflicts, vec!["editor"]);

        let variables = BTreeMap::from([("editor".to_owned(), "vi".to_owned())]);
        let plan = import_plan(&config, &variables, true);
        assert!(plan.added.is_empty());
        assert_eq!(plan.unchanged, 1);
        assert!(plan.conflicts.is_empty());

        let variables = BTreeMap::from([
            ("EDITOR".to_owned(), "one".to_owned()),
            ("editor".to_owned(), "two".to_owned()),
        ]);
        let plan = import_plan(&Config::default(), &variables, true);
        assert_eq!(plan.added, vec!["EDITOR"]);
        assert_eq!(plan.conflicts, vec!["editor"]);
        let plan = import_plan(&Config::default(), &variables, false);
        assert_eq!(plan.added.len(), 2);
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn zsh_rejects_unquoted_equals_expansion() {
        let error = parse_posix("export V==ls", ImportShell::Zsh)
            .unwrap_err()
            .to_string();
        assert!(error.contains("expansion"));
        let variables = parse_posix("export V==ls", ImportShell::Bash)
            .unwrap()
            .variables;
        assert_eq!(variables["V"], "=ls");

        let variables = parse_posix(
            "export V=one=two\nexport W=''=ls\nexport E=\\=ls",
            ImportShell::Zsh,
        )
        .unwrap()
        .variables;
        assert_eq!(variables["V"], "one=two");
        assert_eq!(variables["W"], "=ls");
        assert_eq!(variables["E"], "=ls");
    }

    #[test]
    fn rejects_unsupported_bash_and_zsh_assignment_forms() {
        for shell in [ImportShell::Bash, ImportShell::Zsh] {
            for source in [
                "EDITOR=nvim",
                "typeset -gx EDITOR=nvim",
                "export EDITOR",
                "export EDITOR =nvim",
                "export EDITOR=one TWO=three",
                "export BROKEN='value",
            ] {
                assert!(parse_posix(source, shell).is_err(), "{shell:?}: {source}");
            }
        }
    }

    #[test]
    fn rejects_unsupported_lines_without_returning_values() {
        let error = parse("set -gx API_TOKEN actual-secret\nrm -rf somewhere\n").unwrap_err();
        assert!(error.to_string().contains("line 2"));
        assert!(!error.to_string().contains("actual-secret"));
    }

    #[test]
    fn toml_export_and_replace_preserve_config_without_touching_state() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(StorePaths::from_root(directory.path().join("config")));
        let mut current = Config::default();
        current
            .variables
            .insert("OLD".to_owned(), "remove-me".to_owned());
        current
            .variables
            .insert("EDITOR".to_owned(), "vi".to_owned());
        current
            .notes
            .insert("EDITOR".to_owned(), "local note".to_owned());
        store.save_config(&current).unwrap();
        let state = crate::config::State {
            managed_keys: BTreeSet::from(["OLD".to_owned()]),
            ..crate::config::State::default()
        };
        store.save_state(&state).unwrap();

        let mut imported = Config::default();
        imported
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        imported
            .variables
            .insert("MULTILINE".to_owned(), "first\nsecond 世界".to_owned());
        imported.sensitive.insert("EDITOR".to_owned(), false);
        imported
            .notes
            .insert("EDITOR".to_owned(), "Default editor".to_owned());
        let exported = export_config(&imported).unwrap();
        let decoded: Config = toml::from_str(&exported).unwrap();
        assert_eq!(decoded, imported);
        assert!(exported.contains("Default editor"));
        let source = directory.path().join("import.toml");
        std::fs::write(&source, exported).unwrap();

        let preview = preview_import_config(&source, &store, ConfigImportMode::Replace).unwrap();
        assert_eq!(preview.added, 1);
        assert_eq!(preview.changed, 1);
        assert_eq!(preview.removed, 1);
        assert_eq!(store.load_config().unwrap(), current);
        assert!(!store.paths().lock_file().exists());

        import_config(&source, &store, ConfigImportMode::Replace).unwrap();
        assert_eq!(store.load_config().unwrap(), imported);
        assert_eq!(store.load_state().unwrap(), state);
    }

    #[test]
    fn toml_merge_rejects_conflicts_and_force_preserves_local_only_entries() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(StorePaths::from_root(directory.path()));
        let mut current = Config::default();
        current
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        current
            .variables
            .insert("LOCAL".to_owned(), "keep".to_owned());
        current.sensitive.insert("EDITOR".to_owned(), false);
        current
            .notes
            .insert("EDITOR".to_owned(), "local note".to_owned());
        current
            .notes
            .insert("LOCAL".to_owned(), "keep this note".to_owned());
        store.save_config(&current).unwrap();

        let mut imported = Config::default();
        imported
            .variables
            .insert("EDITOR".to_owned(), "zed".to_owned());
        imported
            .variables
            .insert("NEW".to_owned(), "added".to_owned());
        imported.sensitive.insert("EDITOR".to_owned(), true);
        imported
            .notes
            .insert("EDITOR".to_owned(), "imported note".to_owned());
        imported
            .notes
            .insert("NEW".to_owned(), "new note".to_owned());
        let source = directory.path().join("import.toml");
        std::fs::write(&source, export_config(&imported).unwrap()).unwrap();

        let preview = preview_import_config(&source, &store, ConfigImportMode::Merge).unwrap();
        assert_eq!(preview.conflicts, vec!["EDITOR"]);
        assert!(import_config(&source, &store, ConfigImportMode::Merge).is_err());
        assert_eq!(store.load_config().unwrap(), current);

        let preview = preview_import_config(&source, &store, ConfigImportMode::MergeForce).unwrap();
        assert_eq!(preview.added, 1);
        assert_eq!(preview.changed, 1);
        assert_eq!(preview.removed, 0);
        assert!(preview.conflicts.is_empty());
        import_config(&source, &store, ConfigImportMode::MergeForce).unwrap();
        let merged = store.load_config().unwrap();
        assert_eq!(merged.variables["EDITOR"], "zed");
        assert_eq!(merged.variables["LOCAL"], "keep");
        assert_eq!(merged.variables["NEW"], "added");
        assert_eq!(merged.notes["EDITOR"], "imported note");
        assert_eq!(merged.notes["LOCAL"], "keep this note");
        assert!(merged.sensitive["EDITOR"]);
    }

    #[test]
    fn toml_merge_uses_existing_case_insensitive_key_spelling() {
        let mut current = Config::default();
        current
            .variables
            .insert("Path".to_owned(), "old".to_owned());
        current.notes.insert("Path".to_owned(), "local".to_owned());
        let mut imported = Config::default();
        imported
            .variables
            .insert("PATH".to_owned(), "new".to_owned());
        imported
            .notes
            .insert("PATH".to_owned(), "imported".to_owned());

        let preview = config_import_plan(&current, &imported, ConfigImportMode::MergeForce, true);
        assert_eq!(preview.changed, 1);
        assert!(preview.conflicts.is_empty());
        let merged = merge_config(&current, &imported, true);
        assert_eq!(merged.variables.len(), 1);
        assert_eq!(merged.variables["Path"], "new");
        assert_eq!(merged.notes["Path"], "imported");
        assert!(!merged.variables.contains_key("PATH"));
    }

    fn config_with_local_bindings() -> Config {
        toml::from_str(
            "version = 1\n\n[variables]\nLOCAL = \"keep\"\n\n[secrets.LOCAL_SOURCE]\nsource = \"op://vault/item/field\"\n\n[profiles.dev.secrets]\nPROFILE_TARGET = \"LOCAL_SOURCE\"\n",
        )
        .unwrap()
    }

    #[test]
    fn config_import_plan_rejects_secret_and_profile_alias_conflicts() {
        let current = config_with_local_bindings();
        let mut imported = Config::default();
        imported
            .variables
            .insert("LOCAL_SOURCE".to_owned(), "new-secret-value".to_owned());
        imported
            .variables
            .insert("PROFILE_TARGET".to_owned(), "new-secret-value".to_owned());
        for mode in [
            ConfigImportMode::Replace,
            ConfigImportMode::Merge,
            ConfigImportMode::MergeForce,
        ] {
            let preview = config_import_plan(&current, &imported, mode, false);
            assert_eq!(preview.conflicts, vec!["LOCAL_SOURCE", "PROFILE_TARGET"]);
        }

        let mut aliased = Config::default();
        aliased
            .variables
            .insert("local_source".to_owned(), "new".to_owned());
        let preview = config_import_plan(&current, &aliased, ConfigImportMode::MergeForce, true);
        assert_eq!(preview.conflicts, vec!["local_source"]);
        let preview = config_import_plan(&current, &aliased, ConfigImportMode::MergeForce, false);
        assert_eq!(preview.added, 1);
        assert!(preview.conflicts.is_empty());
    }

    #[test]
    fn transfer_preserves_local_secrets_and_profiles_across_formats() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(StorePaths::from_root(directory.path().join("config")));
        let current = config_with_local_bindings();
        store.save_config(&current).unwrap();
        let formats = [
            crate::formats::Format::Toml,
            crate::formats::Format::Json,
            crate::formats::Format::Dotenv,
        ];
        for (index, format) in formats.into_iter().enumerate() {
            let key = format!("VALUE_{index}");
            let contents = match format {
                crate::formats::Format::Toml => {
                    format!("version = 1\n\n[variables]\n{key} = \"nvim\"\n")
                }
                crate::formats::Format::Json => format!("{{\"{key}\":\"nvim\"}}"),
                crate::formats::Format::Dotenv => format!("{key}=nvim\n"),
            };
            let source = directory.path().join(format!("input-{index}"));
            std::fs::write(&source, contents).unwrap();
            let preview =
                transfer(&source, &store, ConfigImportMode::Replace, format, true).unwrap();
            assert_eq!(preview.added, 1);
            transfer(&source, &store, ConfigImportMode::Replace, format, false).unwrap();
            let loaded = store.load_config().unwrap();
            assert_eq!(loaded.variables.len(), 1);
            assert_eq!(loaded.variables[key.as_str()], "nvim");
            assert_eq!(loaded.secrets, current.secrets);
            assert_eq!(loaded.profiles, current.profiles);
        }
    }

    #[test]
    fn transfer_rejects_secret_alias_conflicts_without_writes_or_value_echo() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(StorePaths::from_root(directory.path().join("config")));
        let current = config_with_local_bindings();
        store.save_config(&current).unwrap();
        let cases = [
            ("LOCAL_SOURCE", "fixture-new-secret-a"),
            ("PROFILE_TARGET", "fixture-new-secret-b"),
        ];
        let sources = cases
            .iter()
            .enumerate()
            .map(|(index, (key, secret))| {
                let source = directory.path().join(format!("conflict-{index}.env"));
                std::fs::write(&source, format!("{key}={secret}\n")).unwrap();
                (source, *secret)
            })
            .collect::<Vec<_>>();
        for (source, _) in &sources {
            for mode in [
                ConfigImportMode::Replace,
                ConfigImportMode::Merge,
                ConfigImportMode::MergeForce,
            ] {
                let preview =
                    transfer(source, &store, mode, crate::formats::Format::Dotenv, true).unwrap();
                assert_eq!(preview.conflicts.len(), 1);
                assert_eq!(store.load_config().unwrap(), current);
            }
        }
        assert!(!store.paths().lock_file().exists());
        for (source, secret) in &sources {
            for mode in [
                ConfigImportMode::Replace,
                ConfigImportMode::Merge,
                ConfigImportMode::MergeForce,
            ] {
                let error = transfer(source, &store, mode, crate::formats::Format::Dotenv, false)
                    .unwrap_err();
                assert_eq!(error.code(), "import_conflict");
                let message = error.to_string();
                assert!(message.contains("cannot be overwritten"), "{message}");
                assert!(!message.contains(*secret), "{message}");
                assert_eq!(store.load_config().unwrap(), current);
            }
        }
    }

    #[test]
    fn transfer_rejects_import_documents_with_local_bindings_or_template_markers() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(StorePaths::from_root(directory.path().join("config")));
        let source = directory.path().join("import.toml");
        std::fs::write(
            &source,
            "version = 1\n\n[variables]\nEDITOR = \"vi\"\n\n[secrets.LOCAL_ONLY]\nsource = \"op://fixture-secret-value\"\n",
        )
        .unwrap();
        let error = transfer(
            &source,
            &store,
            ConfigImportMode::Replace,
            crate::formats::Format::Toml,
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_import_config");
        assert!(!error.to_string().contains("fixture-secret-value"));
        assert!(!store.paths().root().exists());

        std::fs::write(
            &source,
            "# envup-template: redacted; not restorable\nversion = 1\n\n[variables]\nEDITOR = \"<redacted>\"\n",
        )
        .unwrap();
        let error = transfer(
            &source,
            &store,
            ConfigImportMode::Replace,
            crate::formats::Format::Toml,
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_import_config");
        assert!(error.to_string().contains("not restorable"));
    }

    #[test]
    fn transfer_dry_run_success_does_not_create_store_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("config");
        let store = Store::new(StorePaths::from_root(&root));
        let samples = [
            (crate::formats::Format::Json, "{\"EDITOR\":\"nvim\"}"),
            (crate::formats::Format::Dotenv, "EDITOR=nvim\n"),
            (
                crate::formats::Format::Toml,
                "version = 1\n\n[variables]\nEDITOR = \"nvim\"\n",
            ),
        ];
        for (index, (format, contents)) in samples.into_iter().enumerate() {
            let source = directory.path().join(format!("sample-{index}"));
            std::fs::write(&source, contents).unwrap();
            let preview =
                transfer(&source, &store, ConfigImportMode::Replace, format, true).unwrap();
            assert_eq!(preview.added, 1);
            assert!(!root.exists());
        }
    }

    #[test]
    fn shell_import_preview_and_import_reject_secret_alias_conflicts() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(StorePaths::from_root(directory.path().join("config")));
        let current = config_with_local_bindings();
        store.save_config(&current).unwrap();
        let source = directory.path().join("vars.fish");
        std::fs::write(
            &source,
            "set -gx LOCAL_SOURCE new-secret-value\nset -gx PROFILE_TARGET other-secret-value\n",
        )
        .unwrap();
        let preview = preview_import_shell(ImportShell::Fish, &source, &store, false).unwrap();
        assert_eq!(preview.conflicts, vec!["LOCAL_SOURCE", "PROFILE_TARGET"]);
        assert_eq!(preview.added, 0);
        assert!(!store.paths().lock_file().exists());
        let error = import_shell(ImportShell::Fish, &source, &store, false).unwrap_err();
        assert_eq!(error.code(), "import_conflict");
        assert!(!error.to_string().contains("new-secret-value"));
        assert_eq!(store.load_config().unwrap(), current);
    }
}
