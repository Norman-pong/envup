use crate::config::{validate_key, validate_value};
use crate::error::{Error, Result};
use std::ffi::OsString;
#[derive(Debug, clap::Args, Default)]
pub struct ExecArgs {
    #[arg(
        long = "env",
        value_name = "KEY=VALUE",
        help = "Set a plain environment variable for the child; may be repeated"
    )]
    pub env: Vec<String>,
    #[arg(
        long = "secret",
        value_name = "[TARGET=]SOURCE",
        help = "Inject a registered secret as TARGET or SOURCE; may be repeated"
    )]
    pub secret: Vec<String>,
    #[arg(
        long = "prompt",
        value_name = "TARGET",
        help = "Prompt for a private value for TARGET; may be repeated"
    )]
    pub prompt: Vec<String>,
    #[arg(
        long = "stdin-from",
        value_name = "SOURCE",
        help = "Pipe a registered secret to the child standard input"
    )]
    pub stdin_from: Option<String>,
    #[arg(
        long = "only",
        value_name = "KEYS",
        help = "Select global variables by name, before profile and explicit overrides"
    )]
    pub only: Option<String>,
    #[arg(long = "clean", help = "Start from an empty environment")]
    pub clean: bool,
    #[arg(
        long = "keep",
        value_name = "KEYS",
        requires = "clean",
        help = "Inherit only these comma-separated variables with --clean"
    )]
    pub keep: Option<String>,
    #[arg(
        long = "profile",
        value_name = "NAME",
        help = "Apply a named profile override"
    )]
    pub profile: Option<String>,
    #[arg(
        long = "require",
        value_name = "KEYS",
        help = "Reject execution when any comma-separated target is missing"
    )]
    pub require: Option<String>,
    #[arg(long = "dry-run", help = "Print a value-free execution plan")]
    pub dry_run: bool,
    #[arg(
        long = "json",
        requires = "dry_run",
        help = "Print the dry-run plan as JSON"
    )]
    pub json: bool,
    #[arg(
        value_name = "COMMAND",
        required = true,
        num_args = 1..,
        trailing_var_arg = true
    )]
    pub command: Vec<OsString>,
}

#[derive(Debug)]
struct ParsedArgs {
    env: Vec<(String, String)>,
    secrets: Vec<(String, String)>,
    prompts: Vec<String>,
    stdin_from: Option<String>,
    only: Option<Vec<String>>,
    clean: bool,
    keep: Option<Vec<String>>,
    profile: Option<String>,
    require: Vec<String>,
    dry_run: bool,
    json: bool,
    command: Vec<OsString>,
}

fn parse_args(args: ExecArgs) -> Result<ParsedArgs> {
    let ExecArgs {
        env,
        secret,
        prompt,
        stdin_from,
        only,
        clean,
        keep,
        profile,
        require,
        dry_run,
        json,
        command,
    } = args;

    let Some(program) = command.first() else {
        return Err(Error::coded(
            "invalid_arguments",
            "exec requires a command; use envup exec -- COMMAND [ARGS...]",
        ));
    };
    if program.is_empty() {
        return Err(Error::coded(
            "invalid_arguments",
            "exec requires a non-empty command",
        ));
    }
    if keep.is_some() && !clean {
        return Err(Error::coded("invalid_arguments", "--keep requires --clean"));
    }
    if json && !dry_run {
        return Err(Error::coded(
            "invalid_arguments",
            "--json requires --dry-run",
        ));
    }

    let mut env_pairs = Vec::with_capacity(env.len());
    for item in env {
        let Some((key, value)) = item.split_once('=') else {
            return Err(Error::coded(
                "invalid_arguments",
                "--env requires KEY=VALUE",
            ));
        };
        validate_key(key).map_err(|_| Error::coded("invalid_key", "invalid --env target"))?;
        validate_value(value)?;
        env_pairs.push((key.to_owned(), value.to_owned()));
    }

    let mut secret_pairs = Vec::with_capacity(secret.len());
    for item in secret {
        let (target, source) = match item.split_once('=') {
            Some((target, source)) => (target, source),
            None => (item.as_str(), item.as_str()),
        };
        if target.is_empty() || source.is_empty() {
            return Err(Error::coded(
                "invalid_arguments",
                "--secret requires [TARGET=]SOURCE",
            ));
        }
        crate::secret::validate_alias(target)?;
        crate::secret::validate_alias(source)?;
        secret_pairs.push((target.to_owned(), source.to_owned()));
    }

    let mut prompts = Vec::with_capacity(prompt.len());
    for target in prompt {
        crate::secret::validate_alias(&target)?;
        prompts.push(target);
    }

    if let Some(source) = &stdin_from {
        crate::secret::validate_alias(source)?;
    }

    let only = parse_key_list("--only", only)?;
    let keep = parse_key_list("--keep", keep)?;
    let require = parse_key_list("--require", require)?.unwrap_or_default();

    Ok(ParsedArgs {
        env: env_pairs,
        secrets: secret_pairs,
        prompts,
        stdin_from,
        only,
        clean,
        keep,
        profile,
        require,
        dry_run,
        json,
        command,
    })
}

fn parse_key_list(flag: &str, value: Option<String>) -> Result<Option<Vec<String>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut keys = Vec::new();
    for item in value.split(',') {
        let key = item.trim();
        if key.is_empty() {
            return Err(Error::coded(
                "invalid_arguments",
                format!("{flag} requires a comma-separated list of variable names"),
            ));
        }
        validate_key(key)?;
        keys.push(key.to_owned());
    }
    Ok(Some(keys))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(command: &[&str]) -> ExecArgs {
        ExecArgs {
            command: command.iter().copied().map(OsString::from).collect(),
            ..ExecArgs::default()
        }
    }

    fn parsed(args: ExecArgs) -> ParsedArgs {
        parse_args(args).unwrap()
    }

    #[test]
    fn parses_repeatable_bindings_and_comma_lists() {
        let mut raw = args(&["echo", "hello"]);
        raw.env = vec!["FIRST=one".to_owned(), "EMPTY=".to_owned()];
        raw.secret = vec!["TARGET=SOURCE".to_owned(), "SAME".to_owned()];
        raw.prompt = vec!["PROMPTED".to_owned()];
        raw.stdin_from = Some("STDIN_SECRET".to_owned());
        raw.only = Some("FIRST, EMPTY".to_owned());
        raw.clean = true;
        raw.keep = Some("HOME, PATH".to_owned());
        raw.profile = Some("dev".to_owned());
        raw.require = Some("FIRST,TARGET".to_owned());
        raw.dry_run = true;
        raw.json = true;

        let parsed = parsed(raw);
        assert_eq!(parsed.profile.as_deref(), Some("dev"));
        assert_eq!(parsed.stdin_from.as_deref(), Some("STDIN_SECRET"));
        assert_eq!(parsed.command, ["echo", "hello"]);
        assert_eq!(
            parsed.env,
            vec![
                ("FIRST".to_owned(), "one".to_owned()),
                ("EMPTY".to_owned(), String::new()),
            ]
        );
        assert_eq!(
            parsed.secrets,
            vec![
                ("TARGET".to_owned(), "SOURCE".to_owned()),
                ("SAME".to_owned(), "SAME".to_owned()),
            ]
        );
        assert_eq!(parsed.prompts, vec!["PROMPTED".to_owned()]);
        assert_eq!(
            parsed.only.unwrap(),
            vec!["FIRST".to_owned(), "EMPTY".to_owned()]
        );
        assert_eq!(
            parsed.keep.unwrap(),
            vec!["HOME".to_owned(), "PATH".to_owned()]
        );
        assert_eq!(
            parsed.require,
            vec!["FIRST".to_owned(), "TARGET".to_owned()]
        );
        assert!(parsed.clean && parsed.dry_run && parsed.json);
    }

    #[test]
    fn rejects_missing_command_and_illegal_flag_combinations() {
        let error = parse_args(ExecArgs::default()).unwrap_err();
        assert_eq!(error.code(), "invalid_arguments");
        let error = parse_args(ExecArgs {
            json: true,
            ..args(&["echo"])
        })
        .unwrap_err();
        assert!(error.to_string().contains("--dry-run"));
        let error = parse_args(ExecArgs {
            keep: Some("HOME".to_owned()),
            ..args(&["echo"])
        })
        .unwrap_err();
        assert!(error.to_string().contains("--clean"));
        let error = parse_args(ExecArgs {
            env: vec!["PRIVATE_MARKER_WITHOUT_EQUALS".to_owned()],
            ..args(&["echo"])
        })
        .unwrap_err();
        assert!(!error.to_string().contains("PRIVATE_MARKER"));
        let error = parse_args(ExecArgs {
            secret: vec!["=SOURCE".to_owned()],
            ..args(&["echo"])
        })
        .unwrap_err();
        assert!(error.to_string().contains("[TARGET=]SOURCE"));
        let error = parse_args(ExecArgs {
            require: Some("A,,B".to_owned()),
            ..args(&["echo"])
        })
        .unwrap_err();
        assert!(error.to_string().contains("comma-separated"));
    }
}
