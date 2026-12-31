use std::ffi::OsString;
use std::path::Path;

use super::command::{ensure_success, run_command, run_output, utf8_stdout};
use super::session_unit::Unit;
use crate::config::{Config, Paths, write_derived};
use crate::error::{Error, Result};
use crate::platform::Platform;

pub struct Linux;

impl Platform for Linux {
    fn name(&self) -> &'static str {
        "systemd"
    }

    fn preflight(&self, paths: &Paths) -> Result<()> {
        Unit::new(paths)?.validate()?;
        let output = run_output(
            "systemctl",
            ["--user", "show-environment"],
            "check user manager",
        )?;
        ensure_success(&output, "systemctl", "check user manager")
    }

    fn get(&self, key: &str) -> Result<Option<String>> {
        let output = run_output(
            "systemctl",
            ["--user", "show-environment"],
            "read environment",
        )?;
        ensure_success(&output, "systemctl", "read environment")?;
        let output = utf8_stdout(output, "systemctl", "read environment")?;
        for line in output.lines() {
            if let Some((name, value)) = line.split_once('=')
                && name == key
            {
                return parse_environment_value(value).map(Some);
            }
        }
        Ok(None)
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let assignment = OsString::from(format!("{key}={value}"));
        let args = vec![
            OsString::from("--user"),
            OsString::from("set-environment"),
            assignment,
        ];
        let output = run_output("systemctl", args, "set environment")?;
        ensure_success(&output, "systemctl", "set environment")
    }

    fn share(&self, key: &str, value: &str) -> Result<()> {
        let mut command = std::process::Command::new("/usr/bin/systemctl");
        command
            .args(["--user", "import-environment", key])
            .env(key, value);
        let output = run_command(&mut command, "systemctl", "import shared value")?;
        ensure_success(&output, "systemctl", "import shared value")
    }

    fn unset(&self, key: &str) -> Result<()> {
        let output = run_output(
            "systemctl",
            ["--user", "unset-environment", key],
            "unset environment",
        )?;
        if output.status.success() || output.status.code() == Some(1) {
            Ok(())
        } else {
            ensure_success(&output, "systemctl", "unset environment")
        }
    }

    fn validate_uninstall(&self, paths: &Paths) -> Result<()> {
        Unit::new(paths)?.validate()
    }

    fn uninstall(&self, paths: &Paths) -> Result<()> {
        Unit::new(paths)?.apply(None)?;
        let path = paths.environment_file();
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Message(format!(
                    "cannot remove environment.d integration {}: {error}",
                    path.display()
                )));
            }
        }
        let output = run_output("systemctl", ["--user", "daemon-reload"], "reload generator")?;
        ensure_success(&output, "systemctl", "reload generator")
    }

    fn install(
        &self,
        config: &Config,
        paths: &Paths,
        executable: &Path,
        recovering: bool,
    ) -> Result<()> {
        let changed = write_derived(
            &paths.environment_file(),
            render_environment(config).as_bytes(),
            0o600,
        )?;
        let service_changed =
            Unit::new(paths)?.apply((!config.shares.is_empty()).then_some(executable))?;
        if changed || service_changed || recovering {
            let output = run_output("systemctl", ["--user", "daemon-reload"], "reload generator")?;
            ensure_success(&output, "systemctl", "reload generator")?;
        }
        Ok(())
    }

    fn integration_status(
        &self,
        config: &Config,
        paths: &Paths,
        executable: &Path,
    ) -> Result<Option<String>> {
        if !Unit::new(paths)?.matches((!config.shares.is_empty()).then_some(executable))? {
            return Ok(Some(
                "systemd user session service differs from config".into(),
            ));
        }
        let expected = render_environment(config);
        match std::fs::read_to_string(paths.environment_file()) {
            Ok(actual) if actual == expected => Ok(None),
            Ok(_) => Ok(Some("environment.d content differs from config".to_owned())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Some("environment.d file is missing".to_owned()))
            }
            Err(error) => Err(Error::Message(format!(
                "cannot inspect environment.d integration: {error}"
            ))),
        }
    }
}

fn render_environment(config: &Config) -> String {
    let mut contents = String::new();
    for (key, value) in &config.variables {
        contents.push_str(key);
        contents.push_str("=\"");
        contents.push_str(&encode_value(value));
        contents.push_str("\"\n");
    }
    contents
}

fn encode_value(value: &str) -> String {
    let mut output = String::new();
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '$' => output.push_str("$$"),
            character => output.push(character),
        }
    }
    output
}

fn parse_environment_value(value: &str) -> Result<String> {
    if value.starts_with("$'") {
        let Some(inner) = value
            .strip_prefix("$'")
            .and_then(|value| value.strip_suffix('\''))
        else {
            return Err(Error::Message(
                "systemd returned an incomplete ANSI-C environment escape".to_owned(),
            ));
        };
        decode_ansi_c(inner)
    } else if value.starts_with('"') && value.ends_with('"') {
        decode_double_quoted(value)
    } else {
        Ok(value.to_owned())
    }
}

fn decode_double_quoted(value: &str) -> Result<String> {
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value);
    decode_ansi_c(value)
}

fn decode_ansi_c(value: &str) -> Result<String> {
    let mut output = Vec::new();
    let mut chars = value.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\\' {
            push_utf8(&mut output, character);
            continue;
        }
        let escaped = chars.next().ok_or_else(|| {
            Error::Message("systemd returned an incomplete environment escape".to_owned())
        })?;
        match escaped {
            'a' => output.push(0x07),
            'b' => output.push(0x08),
            'e' | 'E' => output.push(0x1b),
            'f' => output.push(0x0c),
            'n' => output.push(b'\n'),
            'r' => output.push(b'\r'),
            't' => output.push(b'\t'),
            'v' => output.push(0x0b),
            '\\' => output.push(b'\\'),
            '\'' => output.push(b'\''),
            '"' => output.push(b'"'),
            '?' => output.push(b'?'),
            'x' => read_radix_byte(&mut chars, 16, 2, &mut output)?,
            '0'..='7' => read_octal_byte(&mut chars, escaped, &mut output)?,
            'u' => read_unicode(&mut chars, 4, &mut output)?,
            'U' => read_unicode(&mut chars, 8, &mut output)?,
            'c' => {
                let control = chars.next().ok_or_else(|| {
                    Error::Message("systemd returned an incomplete control escape".to_owned())
                })?;
                output.push(control_value(control)?);
            }
            other => push_utf8(&mut output, other),
        }
    }
    String::from_utf8(output)
        .map_err(|_| Error::Message("systemd returned non-UTF-8 environment data".to_owned()))
}

fn read_radix_byte<I>(
    chars: &mut std::iter::Peekable<I>,
    radix: u32,
    maximum_digits: usize,
    output: &mut Vec<u8>,
) -> Result<()>
where
    I: Iterator<Item = char>,
{
    let mut digits = String::new();
    while digits.len() < maximum_digits
        && chars
            .peek()
            .is_some_and(|character| character.is_digit(radix))
    {
        digits.push(chars.next().unwrap());
    }
    if digits.is_empty() {
        return Err(Error::Message(
            "systemd returned an empty numeric environment escape".to_owned(),
        ));
    }
    let value = u32::from_str_radix(&digits, radix)
        .map_err(|_| Error::Message("systemd returned an invalid numeric escape".to_owned()))?;
    let value = u8::try_from(value).map_err(|_| {
        Error::Message("systemd returned an environment escape above 255".to_owned())
    })?;
    output.push(value);
    Ok(())
}

fn read_octal_byte<I>(
    chars: &mut std::iter::Peekable<I>,
    first: char,
    output: &mut Vec<u8>,
) -> Result<()>
where
    I: Iterator<Item = char>,
{
    let mut digits = first.to_string();
    while digits.len() < 3
        && chars
            .peek()
            .is_some_and(|character| matches!(character, '0'..='7'))
    {
        digits.push(chars.next().unwrap());
    }
    let value = u32::from_str_radix(&digits, 8)
        .map_err(|_| Error::Message("systemd returned an invalid octal escape".to_owned()))?;
    output.push(value as u8);
    Ok(())
}

fn read_unicode<I>(
    chars: &mut std::iter::Peekable<I>,
    digits: usize,
    output: &mut Vec<u8>,
) -> Result<()>
where
    I: Iterator<Item = char>,
{
    let mut value = String::new();
    for _ in 0..digits {
        value.push(chars.next().ok_or_else(|| {
            Error::Message("systemd returned an incomplete Unicode escape".to_owned())
        })?);
    }
    let value = u32::from_str_radix(&value, 16)
        .map_err(|_| Error::Message("systemd returned an invalid Unicode escape".to_owned()))?;
    let character = char::from_u32(value)
        .ok_or_else(|| Error::Message("systemd returned an invalid Unicode scalar".to_owned()))?;
    push_utf8(output, character);
    Ok(())
}

fn control_value(character: char) -> Result<u8> {
    match character {
        '@' => Ok(0),
        'A'..='Z' => Ok(character as u8 - b'A' + 1),
        'a'..='z' => Ok(character as u8 - b'a' + 1),
        '[' => Ok(27),
        '\\' => Ok(28),
        ']' => Ok(29),
        '^' => Ok(30),
        '_' => Ok(31),
        '?' => Ok(127),
        _ => Err(Error::Message(
            "unsupported control character escape".to_owned(),
        )),
    }
}

fn push_utf8(output: &mut Vec<u8>, character: char) {
    let mut buffer = [0_u8; 4];
    output.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_file_encoding_preserves_literal_values() {
        let mut config = Config::default();
        config.variables.insert(
            "COMPLEX".to_owned(),
            "$HOME ${PATH} $$ a\\b\"c\nd\re\tf".to_owned(),
        );
        assert_eq!(
            render_environment(&config),
            "COMPLEX=\"$$HOME $${PATH} $$$$ a\\\\b\\\"c\nd\re\tf\"\n"
        );
    }

    #[test]
    fn systemctl_ansi_c_output_is_decoded() {
        assert_eq!(
            parse_environment_value("$'Visual Studio Code'").unwrap(),
            "Visual Studio Code"
        );
        assert_eq!(parse_environment_value("$'a\\nb'").unwrap(), "a\nb");
        assert_eq!(parse_environment_value("$'a\\'b'").unwrap(), "a'b");
        assert_eq!(parse_environment_value("$'\\x41\\101'").unwrap(), "AA");
        assert_eq!(parse_environment_value("C:\\tools").unwrap(), "C:\\tools");
    }

    #[test]
    fn malformed_ansi_c_output_is_rejected() {
        assert!(parse_environment_value("$'unterminated").is_err());
        assert!(parse_environment_value("$'bad\\x'").is_err());
    }
}
