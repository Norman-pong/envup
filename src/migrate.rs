use std::collections::BTreeMap;
use std::path::Path;

use crate::config::{Store, validate_key, validate_value};
use crate::error::{Error, Result, io};

pub fn import(path: &Path, store: &Store) -> Result<usize> {
    let contents = std::fs::read_to_string(path)
        .map_err(|error| io("cannot read Fish environment file", path, error))?;
    let imported = parse(&contents)?;
    let _lock = store.lock()?;
    let mut config = store.load_config()?;

    for (key, value) in &imported {
        if let Some(existing) = config.variables.get(key)
            && existing != value
        {
            return Err(Error::Message(format!(
                "import conflict for {key}; resolve it in config.toml before importing again"
            )));
        }
    }

    let count = imported.len();
    config.variables.extend(imported);
    store.save_config(&config)?;
    Ok(count)
}

pub fn parse(contents: &str) -> Result<BTreeMap<String, String>> {
    let mut variables = BTreeMap::new();
    for (index, line) in contents.lines().enumerate() {
        let line_number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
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
    Ok(variables)
}

fn parse_value(input: &str) -> std::result::Result<String, String> {
    if input.is_empty() {
        return Err("value is missing".to_owned());
    }
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    let mut single_quoted = false;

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

        match character {
            '\'' => single_quoted = true,
            '"' => return Err("double-quoted values are not supported".to_owned()),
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
    fn rejects_unsupported_lines_without_returning_values() {
        let error = parse("set -gx API_TOKEN actual-secret\nrm -rf somewhere\n").unwrap_err();
        assert!(error.to_string().contains("line 2"));
        assert!(!error.to_string().contains("actual-secret"));
    }
}
