use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::app::Outcome;
use crate::cli::{Command, ImportCommand};
use crate::config::{Store, validate_key};
use crate::error::{Error, Result};
use crate::profile::ProfileCommand;
use crate::secret::SecretCommand;

#[derive(Debug, clap::Args)]
pub struct Filters {
    #[arg(long,conflicts_with_all=["agent","resource","action","since"])]
    pub issues: bool,
    #[arg(long, conflicts_with = "fail_on_issues")]
    agent: Option<String>,
    #[arg(long, conflicts_with = "fail_on_issues")]
    resource: Option<String>,
    #[arg(long, conflicts_with = "fail_on_issues")]
    action: Option<String>,
    #[arg(long, value_name = "DAYS", conflicts_with = "fail_on_issues")]
    since: Option<String>,
    #[arg(long,default_value_t=100,value_parser=clap::value_parser!(u32).range(1..=10000))]
    limit: u32,
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Request {
    action: String,
    scope: Option<String>,
    declared_agent: Option<String>,
    target_agent: Option<String>,
    resources: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Event {
    time: i64,
    id: String,
    request: Request,
    result: String,
    exit_code: Option<i32>,
}

pub(crate) fn request(cmd: &Command) -> Option<Request> {
    let mut r = Request::default();
    let mut keys = Vec::new();
    let action = match cmd {
        Command::Set { scope, key, .. }
        | Command::Unset { scope, key }
        | Command::Get { scope, key, .. } => {
            r.scope = scope.name().ok()?;
            keys.push(key.as_str());
            match cmd {
                Command::Set { .. } => "set",
                Command::Unset { .. } => "unset",
                _ => "get",
            }
        }
        Command::List { scope, .. } => {
            r.scope = scope.name().ok()?;
            "list"
        }
        Command::Grant(g) | Command::Revoke(g) => {
            keys.push(g.resource.as_str());
            r.scope = Some(crate::scope::path(&g.env, Some(&g.project)).ok()?);
            crate::profile::validate_label(&g.agent).ok()?;
            r.target_agent = Some(g.agent.clone());
            if matches!(cmd, Command::Grant(_)) {
                "grant"
            } else {
                "revoke"
            }
        }
        Command::Grants { .. } => "grants",
        Command::Secret { command } => match command {
            SecretCommand::Set { key, metadata, .. } => {
                r.scope = metadata.environment.clone();
                keys.push(key.as_str());
                "secret.set"
            }
            SecretCommand::Link { key, metadata, .. } => {
                r.scope = metadata.environment.clone();
                keys.push(key.as_str());
                "secret.link"
            }
            SecretCommand::Get(args) => {
                keys.push(&args.key);
                "secret.get"
            }
            SecretCommand::Copy(args) => {
                keys.push(&args.key);
                "secret.copy"
            }
            SecretCommand::Unset { key } => {
                keys.push(key);
                "secret.unset"
            }
            SecretCommand::Migrate {
                key,
                dry_run: false,
                metadata,
            } => {
                r.scope = metadata.environment.clone();
                keys.push(key);
                "secret.migrate"
            }
            SecretCommand::Share {
                key,
                dry_run: false,
            } => {
                keys.push(key);
                "secret.share"
            }
            SecretCommand::Unshare {
                key,
                dry_run: false,
            } => {
                keys.push(key);
                "secret.unshare"
            }
            SecretCommand::Cleanup => "secret.cleanup",
            SecretCommand::Export(_) => "secret.export",
            SecretCommand::Import(args) if !args.dry_run => "secret.import",
            _ => return None,
        },
        Command::Profile { command } => {
            let (name, action) = match command {
                ProfileCommand::Create { name } => (name, "env.create"),
                ProfileCommand::Delete { name } => (name, "env.delete"),
                ProfileCommand::Set { name, key, .. } => {
                    keys.push(key);
                    (name, "set")
                }
                ProfileCommand::Unset { name, key } => {
                    keys.push(key);
                    (name, "env.unset")
                }
                ProfileCommand::Bind {
                    name,
                    target,
                    source,
                } => {
                    keys.extend([target.as_str(), source.as_str()]);
                    (name, "env.bind")
                }
                _ => return None,
            };
            r.scope = Some(name.clone());
            action
        }
        Command::Export(_) => "export",
        Command::Import { command } => {
            if match command {
                ImportCommand::Fish { dry_run, .. }
                | ImportCommand::Bash { dry_run, .. }
                | ImportCommand::Zsh { dry_run, .. } => *dry_run,
                ImportCommand::Toml(a) | ImportCommand::Dotenv(a) | ImportCommand::Json(a) => {
                    a.dry_run
                }
            } {
                return None;
            }
            "import"
        }
        Command::Setup { dry_run: false, .. } => "setup",
        Command::Sync { dry_run: false, .. } => "sync",
        Command::Uninstall { dry_run: false, .. } => "uninstall",
        _ => return None,
    };
    r.action = action.to_owned();
    r.resources = keys
        .into_iter()
        .filter(|v| validate_key(v).is_ok())
        .map(String::from)
        .collect();
    r.scope = r.scope.filter(|s| {
        s.split('/')
            .all(|v| crate::profile::validate_label(v).is_ok())
    });
    Some(r)
}

pub(crate) fn execution(
    args: &crate::exec::ExecArgs,
    config: &crate::config::Config,
) -> Option<Request> {
    if args.dry_run {
        return None;
    }
    let scope = args
        .profile
        .as_deref()
        .map(|env| crate::scope::path(env, args.project.as_deref()))
        .transpose()
        .ok()?;
    let layer = scope
        .as_deref()
        .and_then(|s| crate::scope::layer(config, s).ok());
    let resources = args
        .uses
        .iter()
        .map(|name| {
            layer
                .as_ref()
                .and_then(|p| {
                    crate::config::lookup(&p.secrets, name).map(|k| p.secrets[k].as_str())
                })
                .unwrap_or(name)
        })
        .chain(
            args.secret
                .iter()
                .map(|s| s.split_once('=').map_or(s.as_str(), |(_, v)| v)),
        )
        .chain(args.stdin_from.as_deref())
        .filter(|s| validate_key(s).is_ok())
        .map(|k| {
            crate::config::lookup(&config.secrets, k)
                .unwrap_or(k)
                .to_owned()
        })
        .collect();
    Some(Request {
        action: "exec".into(),
        scope,
        resources,
        declared_agent: args
            .agent
            .clone()
            .filter(|a| crate::profile::validate_label(a).is_ok()),
        ..Default::default()
    })
}

pub(crate) fn shell_shares(config: &crate::config::Config) -> Request {
    Request {
        action: "shell.share".into(),
        resources: config.shares.keys().cloned().collect(),
        ..Default::default()
    }
}

pub(crate) fn login_restore() -> Request {
    Request {
        action: "restore".into(),
        ..Default::default()
    }
}

fn unavailable() -> Error {
    Error::coded("audit_unavailable", "cannot access local audit log")
}

fn append(store: &Store, event: &Event) -> Result<()> {
    let root = store.paths().root();
    if !root.try_exists().map_err(|_| unavailable())? {
        crate::config::ensure_private_root(root)?;
    }
    let path = root.join("audit.jsonl");
    if path.is_symlink() {
        return Err(unavailable());
    }
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .create(true)
        .append(true)
        .read(true)
        .open(path)
        .map_err(|_| unavailable())?;
    file.lock().map_err(|_| unavailable())?;
    if file.metadata().map_err(|_| unavailable())?.len() > 0 {
        let mut end = [0];
        file.seek(SeekFrom::End(-1))
            .and_then(|_| file.read_exact(&mut end))
            .map_err(|_| unavailable())?;
        if end[0] != b'\n' {
            file.write_all(b"\n").map_err(|_| unavailable())?;
        }
    }
    let mut bytes = serde_json::to_vec(event).map_err(|_| unavailable())?;
    bytes.push(b'\n');
    file.write_all(&bytes)
        .and_then(|_| file.sync_data())
        .map_err(|_| unavailable())
}

pub(crate) fn record(
    store: &Store,
    request: Option<Request>,
    execute: impl FnOnce() -> Result<Outcome>,
) -> Result<Outcome> {
    let Some(request) = request else {
        return execute();
    };
    let mut event = Event {
        time: OffsetDateTime::now_utc().unix_timestamp(),
        id: crate::secret::transaction::fresh_id()?,
        request,
        result: "started".into(),
        exit_code: None,
    };
    append(store, &event)?;
    let result = execute();
    event.time = OffsetDateTime::now_utc().unix_timestamp();
    event.result = match &result {
        Ok(outcome) => {
            let code = outcome.exit_code.unwrap_or_default();
            event.exit_code = Some(code);
            if event.request.action == "exec" {
                "child_exited"
            } else if code != 0 {
                "failed"
            } else if outcome.shell.is_some() {
                "shell_update_emitted"
            } else {
                "ok"
            }
        }
        Err(error) => error.code(),
    }
    .into();
    if append(store, &event).is_err() {
        eprintln!("warning: audit result not saved; check actual state before retrying");
    }
    result
}

pub(crate) fn history(store: &Store, filters: &Filters, json: bool) -> Result<Outcome> {
    let since = filters
        .since
        .as_deref()
        .map(|s| {
            s.strip_suffix('d')
                .unwrap_or(s)
                .parse::<u32>()
                .map(|days| OffsetDateTime::now_utc().unix_timestamp() - i64::from(days) * 86400)
                .map_err(|_| {
                    Error::coded("invalid_arguments", "--since expects days, for example 7d")
                })
        })
        .transpose()?;
    let mut events = VecDeque::new();
    let mut damaged_records = 0usize;
    let path = store.paths().root().join("audit.jsonl");
    if path.is_symlink() {
        return Err(unavailable());
    }
    if path.try_exists().map_err(|_| unavailable())? {
        let file = File::open(path).map_err(|_| unavailable())?;
        file.lock_shared().map_err(|_| unavailable())?;
        for line in BufReader::new(file).split(b'\n') {
            let Ok(event) = serde_json::from_slice::<Event>(&line.map_err(|_| unavailable())?)
            else {
                damaged_records += 1;
                continue;
            };
            let r = &event.request;
            if filters.agent.as_ref().is_some_and(|a| {
                r.declared_agent.as_ref() != Some(a) && r.target_agent.as_ref() != Some(a)
            }) || filters
                .resource
                .as_ref()
                .is_some_and(|k| !r.resources.contains(k))
                || filters.action.as_ref().is_some_and(|a| a != &r.action)
                || since.is_some_and(|t| event.time < t)
            {
                continue;
            }
            if events.len() >= filters.limit as usize {
                events.pop_front();
            }
            events.push_back(event);
        }
    }
    if damaged_records != 0 {
        eprintln!("warning: audit history incomplete, {damaged_records} damaged record(s) skipped");
    }
    if json {
        return Ok(Outcome::plain(format!(
            "{}\n",
            serde_json::json!({"schema":1,"events":events,"damaged_records":damaged_records})
        )));
    }
    let rows = events
        .into_iter()
        .map(|e| {
            vec![
                e.time.to_string(),
                e.request.declared_agent.unwrap_or("-".into()),
                e.request.target_agent.unwrap_or("-".into()),
                e.request.action,
                e.request.scope.unwrap_or("-".into()),
                e.request.resources.join(","),
                e.result,
                e.exit_code.map_or("-".into(), |v| v.to_string()),
            ]
        })
        .collect::<Vec<_>>();
    Ok(Outcome::plain(crate::app::render_table(
        &rows,
        &[
            "UNIX_TIME",
            "DECLARED_AGENT",
            "TARGET_AGENT",
            "ACTION",
            "SCOPE",
            "RESOURCES",
            "RESULT",
            "EXIT",
        ],
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{execute, tests::FakePlatform};
    use crate::cli::Cli;
    use crate::config::Paths;
    use clap::Parser;

    #[test]
    fn interrupted_record_does_not_hide_later_actions_or_rewrite_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(tmp.path()));
        let log = tmp.path().join("audit.jsonl");
        let fragment = b"{\"partial\":\"fixture-\xe2";
        std::fs::write(&log, fragment).unwrap();
        record(&store, Some(login_restore()), || {
            Ok(Outcome::plain(String::new()))
        })
        .unwrap();
        let Command::Audit { filters, .. } =
            Cli::try_parse_from(["envup", "audit"]).unwrap().command
        else {
            panic!()
        };
        let report = history(&store, &filters, true).unwrap().message;
        assert!(!report.contains("fixture"));
        let json: serde_json::Value = serde_json::from_str(&report).unwrap();
        assert_eq!(json["damaged_records"], 1);
        assert_eq!(json["events"][0]["result"], "started");
        assert_eq!(json["events"][1]["result"], "ok");
        assert!(std::fs::read(&log).unwrap().starts_with(fragment));
    }

    #[test]
    fn local_commands_pair_requests_with_results_without_storing_values_or_notes() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(tmp.path()));
        let platform = FakePlatform::default();
        let invoke = |args: &[&str]| {
            let command = Cli::try_parse_from(["envup"].into_iter().chain(args.iter().copied()))
                .unwrap()
                .command;
            record(&store, request(&command), || {
                execute(command, &store, &platform, true)
            })
        };
        let set = invoke(&["set", "COLOR", "fixture-value", "--note", "fixture-note"]).unwrap();
        assert_eq!(set.shell.unwrap().values["COLOR"], "fixture-value");
        assert!(
            invoke(&["get", "COLOR"])
                .unwrap()
                .message
                .contains("fixture-value")
        );
        assert!(invoke(&["list"]).unwrap().message.contains("fixture-note"));
        invoke(&["sync", "--dry-run"]).unwrap();
        invoke(&["sync"]).unwrap();
        assert!(
            invoke(&["unset", "COLOR"])
                .unwrap()
                .shell
                .unwrap()
                .unset
                .contains("COLOR")
        );
        assert_eq!(
            invoke(&["get", "COLOR"]).unwrap_err().code(),
            "key_not_found"
        );
        let report = invoke(&["audit", "--json"]).unwrap().message;
        assert!(!report.contains("fixture-"));
        let json: serde_json::Value = serde_json::from_str(&report).unwrap();
        let events = json["events"].as_array().unwrap();
        let expected = [
            ("set", "shell_update_emitted"),
            ("get", "ok"),
            ("list", "ok"),
            ("sync", "shell_update_emitted"),
            ("unset", "shell_update_emitted"),
            ("get", "key_not_found"),
        ];
        assert_eq!(events.len(), expected.len() * 2);
        for (pair, (action, result)) in events.as_chunks::<2>().0.iter().zip(expected) {
            assert_eq!(pair[0]["id"], pair[1]["id"]);
            assert_eq!(pair[0]["result"], "started");
            assert_eq!(pair[1]["request"]["action"], action);
            assert_eq!(pair[1]["result"], result);
            assert!(pair[1]["request"]["declared_agent"].is_null());
        }
    }
}
