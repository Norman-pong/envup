use std::collections::BTreeMap;
use std::path::Path;

use crate::config::{Store, validate_key, validate_value};
use crate::error::{Error, Result, io};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub count: usize,
    pub skipped_path_lines: Vec<usize>,
}

#[derive(Debug)]
struct Parsed {
    variables: BTreeMap<String, String>,
    skipped_path_lines: Vec<usize>,
}

pub fn import(path: &Path, store: &Store) -> Result<usize> {
    import_with_skip_path(path, store, false).map(|report| report.count)
}

pub fn import_with_skip_path(path: &Path, store: &Store, skip_path: bool) -> Result<ImportReport> {
    let contents = std::fs::read_to_string(path)
        .map_err(|error| io("cannot read Fish environment file", path, error))?;
    let parsed = parse_with_skip_path(&contents, skip_path)?;
    let _lock = store.lock()?;
    let mut config = store.load_config()?;

    for (key, value) in &parsed.variables {
        if let Some(existing) = config.variables.get(key)
            && existing != value
        {
            return Err(Error::Message(format!(
                "import conflict for {key}; resolve it in config.toml before importing again"
            )));
        }
    }

    let count = parsed.variables.len();
    config.variables.extend(parsed.variables);
    store.save_config(&config)?;
    Ok(ImportReport {
        count,
        skipped_path_lines: parsed.skipped_path_lines,
    })
}

pub fn parse(contents: &str) -> Result<BTreeMap<String, String>> {
    parse_with_skip_path(contents, false).map(|parsed| parsed.variables)
}

fn parse_with_skip_path(contents: &str, skip_path: bool) -> Result<Parsed> {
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

        let parsed = parse_with_skip_path(source, true).unwrap();
        assert_eq!(parsed.variables["EDITOR"], "nvim");
        assert_eq!(parsed.skipped_path_lines, vec![1, 3]);

        for source in [
            "fish_add_path /example; set -gx OTHER value\n",
            "fish_add_path /example && set -gx OTHER value\n",
            "fish_add_path /example || set -gx OTHER value\n",
            "fish_add_path /example | cat\n",
            "fish_add_path /example &\n",
        ] {
            let error = parse_with_skip_path(source, true).unwrap_err().to_string();
            assert!(error.contains("line 1"));
            assert!(error.contains("compound"));
        }
        assert!(parse_with_skip_path("fish_add_pathology /example\n", true).is_err());
    }

    #[test]
    fn rejects_unsupported_lines_without_returning_values() {
        let error = parse("set -gx API_TOKEN actual-secret\nrm -rf somewhere\n").unwrap_err();
        assert!(error.to_string().contains("line 2"));
        assert!(!error.to_string().contains("actual-secret"));
    }
}
