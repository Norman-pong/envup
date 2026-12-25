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

fn import_plan(
    config: &Config,
    variables: &BTreeMap<String, String>,
    case_insensitive: bool,
) -> ImportPlan {
    let mut plan = ImportPlan::default();
    let mut added_case_keys = BTreeSet::new();
    for (key, value) in variables {
        let existing = if case_insensitive {
            config
                .variables
                .iter()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
        } else {
            config.variables.get_key_value(key)
        };
        if let Some((_, existing)) = existing {
            if existing == value {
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
}
