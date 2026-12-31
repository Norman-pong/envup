use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;

use unicode_width::UnicodeWidthStr;

use crate::cli::{Command, ImportCommand};
use crate::config::{
    Config, State, Store, managed_keys_for_platform, read_prefix, validate_key, validate_note,
    validate_value,
};
use crate::error::{Error, Result};
use crate::formats::{Format, ImportArgs};
use crate::migrate::{ConfigImportMode, ImportShell};
use crate::platform::Platform;
use crate::redact::display_value;
use crate::setup::{self, Context};
use crate::shell::{self, ShellSnapshot};

#[derive(Debug, Clone)]
pub struct Outcome {
    pub message: String,
    pub diagnostics: String,
    pub shell: Option<ShellSnapshot>,
    pub exit_code: Option<i32>,
}

impl Outcome {
    pub(crate) fn plain(message: String) -> Self {
        Self {
            message,
            diagnostics: String::new(),
            shell: None,
            exit_code: None,
        }
    }

    pub(crate) fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = Some(exit_code);
        self
    }

    pub(crate) fn with_diagnostics(mut self, diagnostics: String) -> Self {
        self.diagnostics = diagnostics;
        self
    }
}

pub fn execute(
    command: Command,
    store: &Store,
    platform: &dyn Platform,
    shell_assisted: bool,
) -> Result<Outcome> {
    match command {
        Command::Set {
            scope,
            key,
            value,
            stdin,
            note,
        } => {
            let value = match (value, stdin) {
                (Some(_), true) => {
                    return Err(Error::Message(
                        "VALUE and --stdin cannot be used together".to_owned(),
                    ));
                }
                (Some(value), false) => Some(value),
                (None, true) => Some(read_prefix(std::io::stdin().lock())?),
                (None, false) => None,
            };
            if let Some(name) = scope.name()? {
                if note.is_some() {
                    return Err(Error::coded(
                        "invalid_arguments",
                        "--note is for global variables",
                    ));
                }
                let value = value
                    .ok_or_else(|| Error::coded("invalid_arguments", "missing ordinary value"))?;
                return crate::scope::update(store, &name, &key, Some(value));
            }
            match (value, note) {
                (Some(value), note) => set(
                    &key,
                    &value,
                    note.as_deref(),
                    store,
                    platform,
                    shell_assisted,
                ),
                (None, Some(note)) => set_note(&key, &note, store, platform),
                (None, None) => Err(Error::Message(
                    "set requires VALUE, --stdin, or --note".to_owned(),
                )),
            }
        }
        Command::Unset { key, scope } => match scope.name()? {
            Some(name) => crate::scope::update(store, &name, &key, None),
            None => unset(&key, store, platform, shell_assisted),
        },
        Command::Get {
            key,
            json,
            reveal,
            scope,
        } => match scope.name()? {
            Some(name) => crate::scope::inspect(store, &name, Some(&key), json, reveal),
            None => get(
                store,
                &key,
                json,
                reveal,
                platform.keys_are_case_insensitive(),
            ),
        },
        Command::Status { key, json } => status(store, platform, key, json),
        Command::Exec(args) => crate::exec::run(store, args, platform.keys_are_case_insensitive()),
        Command::Secret { command } => crate::secret::run(
            store,
            command,
            platform,
            shell_assisted,
            &crate::credential::Native,
        ),
        Command::Grant(g) => crate::scope::change(store, g, true),
        Command::Revoke(g) => crate::scope::change(store, g, false),
        Command::Grants { json } => crate::scope::grants(store, json),
        Command::Profile { command } => crate::profile::run(store, command),
        Command::Diff { left, right, json } => crate::profile::diff(store, &left, &right, json),
        Command::Audit {
            filters,
            json,
            fail_on_issues,
        } => {
            if filters.issues || fail_on_issues {
                crate::inspection::audit(store, json, fail_on_issues)
            } else {
                crate::audit::history(store, &filters, json)
            }
        }
        Command::Check(args) => crate::inspection::check(store, args, &crate::credential::Native),
        Command::Template { name } => crate::formats::template(&name),
        Command::List {
            scope,
            issues,
            json,
            fail_on_issues,
        } => match scope.name()? {
            Some(_) if issues || fail_on_issues => Err(Error::coded(
                "invalid_arguments",
                "session checks are for global variables",
            )),
            Some(name) => crate::scope::inspect(store, &name, None, json, false),
            None => list(store, platform, issues, json, fail_on_issues),
        },
        Command::Version => Ok(Outcome::plain(format!(
            "envup {}\n",
            env!("CARGO_PKG_VERSION")
        ))),
        Command::Setup { shell, dry_run } => setup(store, platform, shell, dry_run),
        Command::Sync {
            dry_run: true,
            json,
        } => crate::inspection::sync_preview(store, platform, json),
        Command::Sync { .. } => sync(store, platform, shell_assisted, true),
        Command::Init { shell: kind } => {
            let completions = crate::cli::completion(kind)?;
            Ok(Outcome::plain(shell::integration_with_completions(
                kind,
                &completions,
            )))
        }
        Command::Import { command } => match command {
            ImportCommand::Toml(args) => import_config(store, args, Format::Toml),
            ImportCommand::Json(args) => import_config(store, args, Format::Json),
            ImportCommand::Dotenv(args) => import_config(store, args, Format::Dotenv),
            ImportCommand::Fish {
                path,
                skip_path,
                dry_run,
                json,
            } => import_environment(ImportShell::Fish, &path, store, skip_path, dry_run, json),
            ImportCommand::Bash {
                path,
                dry_run,
                json,
            } => import_environment(ImportShell::Bash, &path, store, false, dry_run, json),
            ImportCommand::Zsh {
                path,
                dry_run,
                json,
            } => import_environment(ImportShell::Zsh, &path, store, false, dry_run, json),
        },
        Command::Export(args) => crate::formats::export(store, args),
        Command::Uninstall { shell, dry_run } => uninstall(store, platform, shell, dry_run),
    }
}

fn get(
    store: &Store,
    key: &str,
    json: bool,
    reveal: bool,
    case_insensitive: bool,
) -> Result<Outcome> {
    validate_key(key)?;
    let config = store.load_config()?;
    let key = config_key(&config, key, case_insensitive).ok_or_else(|| {
        if !json
            && let Some(name) = crate::config::lookup_for_platform(&config.secrets, key, case_insensitive)
        {
            if config.shares.contains_key(name) {
                return Error::coded(
                    "key_not_found",
                    format!("{name} is a session-shared credential. Check `envup status {name}`."),
                );
            }
            return Error::coded(
                "key_not_found",
                format!("{name} is private. Check `envup secret status {name}` or use `envup exec --secret {name} -- program`."),
            );
        }
        Error::coded(
            "key_not_found",
            format!("environment variable {key} is not managed"),
        )
    })?;
    let value = &config.variables[key];
    let sensitive = crate::redact::is_sensitive(&config, key, value);
    if json {
        let displayed = if reveal || !sensitive || value.is_empty() {
            value.clone()
        } else {
            crate::redact::display_single_value(&config, key, value)
        };
        let output = serde_json::json!({
            "schema": 1,
            "key": key,
            "value": displayed,
            "sensitive": sensitive,
            "empty": value.is_empty(),
            "revealed": reveal,
            "note": config.notes.get(key),
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    if reveal {
        return Ok(Outcome::plain(value.clone()));
    }
    Ok(Outcome::plain(format!(
        "{}\n",
        crate::redact::display_single_value(&config, key, value)
    )))
}

#[cfg(unix)]
pub(crate) fn exit_status_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;

    if let Some(signal) = status.signal() {
        return 128 + signal;
    }
    raw_exit_code(status.code())
}

#[cfg(not(unix))]
pub(crate) fn exit_status_code(status: std::process::ExitStatus) -> i32 {
    raw_exit_code(status.code())
}

fn raw_exit_code(code: Option<i32>) -> i32 {
    code.unwrap_or(1)
}

fn import_config(store: &Store, args: ImportArgs, format: Format) -> Result<Outcome> {
    let mode = match (!args.replace, args.force) {
        (false, false) => ConfigImportMode::Replace,
        (true, false) => ConfigImportMode::Merge,
        (true, true) => ConfigImportMode::MergeForce,
        (false, true) => return Err(Error::Message("--force requires --merge".to_owned())),
    };
    let path = &args.path;
    let preview = crate::migrate::transfer(path, store, mode, format, args.dry_run)?;
    let label = format.name().to_ascii_uppercase();
    let mode_name = match mode {
        ConfigImportMode::Replace => "replace",
        ConfigImportMode::Merge => "merge",
        ConfigImportMode::MergeForce => "merge --force",
    };
    if args.dry_run {
        let ok = preview.conflicts.is_empty();
        let conflicts = preview
            .conflicts
            .iter()
            .map(|key| serde_json::json!({"key": key, "code": "import_conflict"}))
            .collect::<Vec<_>>();
        if args.json {
            let output = serde_json::json!({
                "schema": 1,
                "format": format.name(),
                "path": path.display().to_string(),
                "mode": mode_name,
                "dry_run": true,
                "ok": ok,
                "added": preview.added,
                "scopes_added":preview.scopes_added,
                "changed": preview.changed,
                "removed": preview.removed,
                "unchanged": preview.unchanged,
                "conflicts": conflicts,
                "errors": if ok { serde_json::json!([]) } else { serde_json::json!(conflicts) },
            });
            let outcome = Outcome::plain(format!("{output}\n"));
            return Ok(if ok {
                outcome
            } else {
                outcome.with_exit_code(1)
            });
        }
        let mut diagnostics = String::new();
        for key in &preview.conflicts {
            diagnostics.push_str(&format!(
                "Conflict: {key}; resolve the local binding or value before importing.\n"
            ));
        }
        let message = format!(
            "Would import {label} config ({mode_name}): {} added, {} changed, {} removed, {} unchanged, {} scopes added; no files changed.\n",
            preview.added,
            preview.changed,
            preview.removed,
            preview.unchanged,
            preview.scopes_added
        );
        let outcome = Outcome::plain(message).with_diagnostics(diagnostics);
        return Ok(if ok {
            outcome
        } else {
            outcome.with_exit_code(1)
        });
    }

    if args.json {
        let output = serde_json::json!({
            "schema": 1,
            "format": format.name(),
            "path": path.display().to_string(),
            "mode": mode_name,
            "dry_run": false,
            "ok": true,
            "added": preview.added,
            "scopes_added":preview.scopes_added,
            "changed": preview.changed,
            "removed": preview.removed,
            "unchanged": preview.unchanged,
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    Ok(Outcome::plain(format!(
        "Imported {label} config ({mode_name}): {} added, {} changed, {} removed, {} unchanged, {} scopes added; run envup sync to apply it.\n",
        preview.added, preview.changed, preview.removed, preview.unchanged, preview.scopes_added
    )))
}

fn import_environment(
    shell: ImportShell,
    path: &Path,
    store: &Store,
    skip_path: bool,
    dry_run: bool,
    json: bool,
) -> Result<Outcome> {
    if dry_run {
        let preview = crate::migrate::preview_import_shell(shell, path, store, skip_path)?;
        let ok = preview.conflicts.is_empty();
        if json {
            let warnings = import_warnings(&preview.report.skipped_path_lines);
            let conflicts = preview
                .conflicts
                .iter()
                .map(|key| serde_json::json!({"key": key, "code": "import_conflict"}))
                .collect::<Vec<_>>();
            let output = serde_json::json!({
                "schema": 1,
                "shell": shell.id(),
                "path": path.display().to_string(),
                "dry_run": true,
                "ok": ok,
                "importable": preview.report.count - preview.conflicts.len(),
                "added": preview.added,
                "unchanged": preview.unchanged,
                "conflicts": conflicts,
                "skipped_path_lines": preview.report.skipped_path_lines,
                "warnings": warnings,
                "errors": if ok { serde_json::json!([]) } else { serde_json::json!(conflicts) },
            });
            let outcome = Outcome::plain(format!("{output}\n"));
            return Ok(if ok {
                outcome
            } else {
                outcome.with_exit_code(1)
            });
        }
        let mut diagnostics = skipped_path_diagnostics(&preview.report.skipped_path_lines);
        for key in &preview.conflicts {
            diagnostics.push_str(&format!(
                "Conflict: {key}; resolve it in config.toml before importing.\n"
            ));
        }
        let message = format!(
            "Would import {} {} ({} new, {} unchanged); no files changed.\n",
            preview.report.count,
            variable_noun(preview.report.count),
            preview.added,
            preview.unchanged
        );
        let outcome = Outcome::plain(message).with_diagnostics(diagnostics);
        return Ok(if ok {
            outcome
        } else {
            outcome.with_exit_code(1)
        });
    }

    let report = crate::migrate::import_shell(shell, path, store, skip_path)?;
    if json {
        let output = serde_json::json!({
            "schema": 1,
            "shell": shell.id(),
            "path": path.display().to_string(),
            "dry_run": false,
            "ok": true,
            "imported": report.count,
            "skipped_path_lines": report.skipped_path_lines,
            "warnings": import_warnings(&report.skipped_path_lines),
        });
        return Ok(Outcome::plain(format!("{output}\n")));
    }
    let diagnostics = skipped_path_diagnostics(&report.skipped_path_lines);
    let message = format!(
        "Imported {} {} into config; run envup sync to apply them.\n",
        report.count,
        variable_noun(report.count)
    );
    Ok(Outcome::plain(message).with_diagnostics(diagnostics))
}

fn variable_noun(count: usize) -> &'static str {
    if count == 1 { "variable" } else { "variables" }
}

fn skipped_path_diagnostics(lines: &[usize]) -> String {
    let mut diagnostics = String::new();
    for line in lines {
        diagnostics.push_str(&format!(
            "Warning: skipped fish_add_path on line {line}; migrate PATH separately.\n"
        ));
    }
    diagnostics
}

fn import_warnings(lines: &[usize]) -> Vec<serde_json::Value> {
    lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "code": "path_skipped",
                "line": line,
                "message": "standalone fish_add_path was skipped; migrate PATH separately",
            })
        })
        .collect()
}

fn uninstall(
    store: &Store,
    platform: &dyn Platform,
    requested_shell: Option<shell::ShellKind>,
    dry_run: bool,
) -> Result<Outcome> {
    let context = Context::discover()?;
    uninstall_with_context(&context, store, platform, requested_shell, dry_run)
}

fn uninstall_with_context(
    context: &Context,
    store: &Store,
    platform: &dyn Platform,
    requested_shell: Option<shell::ShellKind>,
    dry_run: bool,
) -> Result<Outcome> {
    let kind = context.shell_kind(requested_shell)?;
    let (config, state, _lock) = if dry_run {
        store.read_snapshot()?
    } else {
        let lock = store.lock()?;
        (store.load_config()?, store.load_state()?, Some(lock))
    };
    if !state.credential_cleanup.is_empty() {
        return Err(Error::coded(
            "cleanup_pending",
            "run `envup secret cleanup` before uninstalling",
        ));
    }
    let keys = managed_keys_for_platform(&config, &state, platform.keys_are_case_insensitive());
    if dry_run {
        platform.validate_uninstall(store.paths())?;
        let removal = setup::uninstall_shell(context, kind, true)?;
        let key_list = keys.into_iter().collect::<Vec<_>>().join(", ");
        return Ok(Outcome::plain(format!(
            "Dry run: no changes made.\n{}Would remove {} integration and clear these managed keys: {}\nConfiguration would be preserved at {}.\n",
            removal.preview(),
            platform.name(),
            if key_list.is_empty() {
                "<none>"
            } else {
                &key_list
            },
            store.paths().config_file().display()
        )));
    }

    platform.preflight(store.paths())?;
    platform.validate_uninstall(store.paths())?;
    let removal = setup::uninstall_shell(context, kind, false).map_err(|error| {
        Error::coded(
            "partial_failure",
            format!("uninstall is incomplete:\n{error}\nRun `envup uninstall` to finish removal."),
        )
    })?;

    let mut report = Report::default();
    report
        .successes
        .push(format!("{} shell integration", kind.name()));
    record_result(
        &mut report,
        platform.name(),
        "uninstall",
        "integration",
        platform.uninstall(store.paths()),
    );
    if !report.failures.is_empty() {
        return Err(uninstall_partial_error(
            report,
            Some("managed session variables"),
        ));
    }
    for key in &keys {
        record_result(
            &mut report,
            platform.name(),
            "unset environment",
            key,
            platform.unset(key),
        );
    }
    if !report.failures.is_empty() {
        return Err(uninstall_partial_error(report, None));
    }

    let state_path = store.paths().state_file();
    match std::fs::remove_file(&state_path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            report
                .failures
                .push(format!("remove state {}: {error}", state_path.display()));
            return Err(uninstall_partial_error(report, None));
        }
    }

    let mut message = removal.completed();
    message.push_str(&format!(
        "✓ Removed {} integration and cleared {} managed {}.\nConfiguration preserved at {}. Restart your terminal.\n",
        platform.name(),
        keys.len(),
        variable_noun(keys.len()),
        store.paths().config_file().display()
    ));
    Ok(Outcome::plain(message))
}

fn uninstall_partial_error(report: Report, skipped: Option<&str>) -> Error {
    let mut message = String::from("uninstall is incomplete:");
    if !report.successes.is_empty() {
        message.push_str("\n  succeeded:\n    - ");
        message.push_str(&report.successes.join("\n    - "));
    }
    message.push_str("\n  failed:\n    - ");
    message.push_str(&report.failures.join("\n    - "));
    if let Some(skipped) = skipped {
        message.push_str("\n  skipped:\n    - ");
        message.push_str(skipped);
    }
    message.push_str("\nRun `envup uninstall` to finish removal.");
    Error::coded("partial_failure", message)
}

pub fn restore(store: &Store, platform: &dyn Platform) -> Result<()> {
    sync(store, platform, false, false).map(|_| ())
}

fn setup(
    store: &Store,
    platform: &dyn Platform,
    requested_shell: Option<shell::ShellKind>,
    dry_run: bool,
) -> Result<Outcome> {
    let context = Context::discover()?;
    setup_with_context(&context, store, platform, requested_shell, dry_run)
}

fn setup_with_context(
    context: &Context,
    store: &Store,
    platform: &dyn Platform,
    requested_shell: Option<shell::ShellKind>,
    dry_run: bool,
) -> Result<Outcome> {
    let kind = context.shell_kind(requested_shell)?;
    let executable = executable()?;
    if dry_run {
        let installation = setup::install_shell(context, kind, true)?;
        return Ok(Outcome::plain(format!(
            "Dry run: no changes made.\n{}Would synchronize config and {} integration.\n",
            installation.preview(),
            platform.name()
        )));
    }

    let _lock = store.lock()?;
    let installation = setup::install_shell(context, kind, false)?;
    let integration = installation.summary();
    let outcome = match sync_locked(store, platform, false, true, &crate::credential::Native) {
        Ok(outcome) => outcome,
        Err(error) => {
            return Err(Error::Message(format!(
                "setup is incomplete:\n  succeeded:\n    - {integration}\n  failed:\n    - {error}\nRun `envup sync` to finish platform setup, then restart your terminal."
            )));
        }
    };
    let mut message = installation.completed();
    message.push_str(&outcome.message);
    let mut diagnostics = outcome.diagnostics;
    if !setup::executable_is_on_path(context, &executable) {
        let directory = executable
            .parent()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| executable.display().to_string());
        diagnostics.push_str(&format!(
            "Warning: envup is not available through PATH. Add {directory} to PATH before restarting your terminal.\n"
        ));
    }
    message.push_str("Restart your terminal to activate envup.\n");
    Ok(Outcome::plain(message).with_diagnostics(diagnostics))
}

fn set(
    key: &str,
    value: &str,
    note: Option<&str>,
    store: &Store,
    platform: &dyn Platform,
    shell_assisted: bool,
) -> Result<Outcome> {
    validate_value(value)?;
    if let Some(note) = note {
        validate_note(note)?;
    }
    change_global(key, Some(value), note, store, platform, shell_assisted)
}

fn set_note(key: &str, note: &str, store: &Store, platform: &dyn Platform) -> Result<Outcome> {
    validate_key(key)?;
    validate_note(note)?;
    let _lock = store.lock()?;
    let mut config = store.load_config()?;
    let key = config_key(&config, key, platform.keys_are_case_insensitive())
        .ok_or_else(|| {
            Error::coded(
                "key_not_found",
                format!("environment variable {key} is not managed"),
            )
        })?
        .to_owned();
    update_note(&mut config, &key, note);
    store.save_config(&config)?;
    let action = if note.is_empty() {
        format!("{key} note cleared")
    } else {
        format!("{key} note updated")
    };
    Ok(Outcome::plain(format!("{action}\n")))
}

fn update_note(config: &mut Config, key: &str, note: &str) {
    if note.is_empty() {
        config.notes.remove(key);
    } else {
        config.notes.insert(key.to_owned(), note.to_owned());
    }
}

fn unset(
    key: &str,
    store: &Store,
    platform: &dyn Platform,
    shell_assisted: bool,
) -> Result<Outcome> {
    change_global(key, None, None, store, platform, shell_assisted)
}

fn change_global(
    key: &str,
    value: Option<&str>,
    note: Option<&str>,
    store: &Store,
    platform: &dyn Platform,
    shell_assisted: bool,
) -> Result<Outcome> {
    validate_key(key)?;
    let executable = executable()?;
    let _lock = store.lock()?;
    let mut config = store.load_config()?;
    if value.is_none() && crate::config::lookup(&config.secrets, key).is_some() {
        return Err(Error::coded(
            "secret_conflict",
            "private variable; use `envup secret unset` to remove it or `envup sync` to finish migration",
        ));
    }
    let mut state = store.load_state()?;
    platform.preflight(store.paths())?;
    let key = canonical_key(&config, &state, key, platform.keys_are_case_insensitive());
    let recovering = state.dirty;
    let mut previous =
        managed_keys_for_platform(&config, &state, platform.keys_are_case_insensitive());
    previous.insert(key.clone());
    let action = if let Some(value) = value {
        config.variables.insert(key.clone(), value.to_owned());
        if let Some(note) = note {
            update_note(&mut config, &key, note);
        }
        "set"
    } else {
        config.variables.remove(&key);
        config.sensitive.remove(&key);
        config.notes.remove(&key);
        "unset"
    };
    config.validate()?;
    if value.is_none() {
        checkpoint(store, &mut state, &previous)?;
    }
    store.save_config(&config)?;
    let mut report = Report::default();
    report
        .successes
        .push(format!("persistent config: {key} saved"));
    if value.is_some() {
        record_result(
            &mut report,
            "envup",
            "prepare recovery",
            &key,
            checkpoint(store, &mut state, &previous),
        );
        if !report.failures.is_empty() {
            return Err(partial_error(&key, report));
        }
    }
    let result = match value {
        Some(value) => platform.set(&key, value),
        None => platform.unset(&key),
    };
    record_result(&mut report, platform.name(), action, &key, result);
    record_result(
        &mut report,
        platform.name(),
        "install integration",
        &key,
        platform.install(&config, store.paths(), &executable, recovering),
    );
    if report.failures.is_empty() {
        state.dirty = recovering;
        if value.is_none() && shell_assisted {
            state.managed_keys.remove(&key);
        }
        record_result(
            &mut report,
            "envup",
            "save recovery state",
            &key,
            store.save_state(&state),
        );
    }
    if !report.failures.is_empty() {
        return Err(partial_error(&key, report));
    }
    Ok(mutation_outcome(
        format!("{key} {action}"),
        platform,
        shell_assisted,
        &config,
        &previous,
    ))
}

fn checkpoint(store: &Store, state: &mut State, keys: &BTreeSet<String>) -> Result<()> {
    state.managed_keys.clone_from(keys);
    state.dirty = true;
    store.save_state(state)
}

fn sync(
    store: &Store,
    platform: &dyn Platform,
    shell_assisted: bool,
    install: bool,
) -> Result<Outcome> {
    let _lock = store.lock()?;
    sync_locked(
        store,
        platform,
        shell_assisted,
        install,
        &crate::credential::Native,
    )
}

pub(crate) fn sync_locked(
    store: &Store,
    platform: &dyn Platform,
    shell_assisted: bool,
    install: bool,
    backend: &dyn crate::credential::Backend,
) -> Result<Outcome> {
    let executable = executable()?;
    let config = store.load_config()?;
    let mut state = store.load_state()?;
    platform.preflight(store.paths())?;
    let recovering = state.dirty;
    let previous = managed_keys_for_platform(&config, &state, platform.keys_are_case_insensitive());
    checkpoint(store, &mut state, &previous)?;
    let mut report = Report::default();

    let mut shared = std::collections::BTreeMap::new();
    for key in &previous {
        if config.shares.contains_key(key) {
            let result =
                crate::secret::session::project(&config, key, backend, platform).map(|value| {
                    if shell_assisted {
                        shared.insert(key.clone(), value.to_string());
                    }
                });
            record_result(&mut report, platform.name(), "share", key, result);
            continue;
        }
        match config.variables.get(key) {
            Some(value) => record_result(
                &mut report,
                platform.name(),
                "set",
                key,
                platform.set(key, value),
            ),
            None => record_result(
                &mut report,
                platform.name(),
                "unset",
                key,
                platform.unset(key),
            ),
        }
    }

    if install {
        record_result(
            &mut report,
            platform.name(),
            "install integration",
            "sync",
            platform.install(&config, store.paths(), &executable, recovering),
        );
    }

    if report.failures.is_empty() {
        state.dirty = recovering && !install;
        if shell_assisted {
            state.managed_keys = config
                .variables
                .keys()
                .chain(config.shares.keys())
                .cloned()
                .collect();
        }
        record_result(
            &mut report,
            "envup",
            "save recovery state",
            "sync",
            store.save_state(&state),
        );
    }
    if !report.failures.is_empty() {
        return Err(partial_error("sync", report));
    }
    let mut outcome = mutation_outcome(
        format!(
            "{} variables synchronized",
            config.variables.len() + config.shares.len()
        ),
        platform,
        shell_assisted,
        &config,
        &previous,
    );
    if let Some(shell) = &mut outcome.shell {
        shell.values.extend(shared);
    }
    Ok(outcome)
}

fn mutation_outcome(
    action: String,
    platform: &dyn Platform,
    shell_assisted: bool,
    config: &Config,
    previous: &BTreeSet<String>,
) -> Outcome {
    let message = if shell_assisted {
        format!("{action}\n")
    } else {
        format!(
            "✓ {action} in config and {}; current shell was not updated\n",
            platform.name()
        )
    };
    Outcome {
        message,
        diagnostics: String::new(),
        shell: shell_assisted.then(|| ShellSnapshot::new(config, previous)),
        exit_code: None,
    }
}

#[derive(Default)]
struct Report {
    successes: Vec<String>,
    failures: Vec<String>,
}

fn partial_error(key: &str, report: Report) -> Error {
    let mut message = format!("{key} synchronization is incomplete:");
    if !report.successes.is_empty() {
        message.push_str("\n  succeeded:\n    - ");
        message.push_str(&report.successes.join("\n    - "));
    }
    message.push_str("\n  failed:\n    - ");
    message.push_str(&report.failures.join("\n    - "));
    message.push_str("\n  skipped:\n    - current shell update");
    message.push_str("\nRun `envup sync` to recover.");
    Error::Message(message)
}

fn record_result(report: &mut Report, platform: &str, action: &str, key: &str, result: Result<()>) {
    let target = format!("{platform} {action} for {key}");
    match result {
        Ok(()) => report.successes.push(target),
        Err(error) => report.failures.push(format!("{target}: {error}")),
    }
}

fn config_key<'a>(config: &'a Config, key: &str, case_insensitive: bool) -> Option<&'a str> {
    crate::config::lookup_for_platform(&config.variables, key, case_insensitive)
}

fn canonical_key(config: &Config, state: &State, key: &str, case_insensitive: bool) -> String {
    if case_insensitive {
        return config
            .variables
            .keys()
            .chain(state.managed_keys.iter())
            .find(|candidate| candidate.eq_ignore_ascii_case(key))
            .cloned()
            .unwrap_or_else(|| key.to_owned());
    }
    key.to_owned()
}

fn executable() -> Result<std::path::PathBuf> {
    std::env::current_exe()
        .map_err(|error| Error::Message(format!("cannot locate envup executable: {error}")))
}

mod overview;

#[derive(serde::Serialize)]
struct StatusEntry {
    process: &'static str,
    session: &'static str,
    #[serde(skip)]
    session_error: Option<String>,
    pending: bool,
    issue: bool,
}

struct ListEntry {
    key: String,
    value: String,
    shell: String,
    session: String,
    note: String,
    diagnostics: String,
    sensitive: bool,
    empty: bool,
    issue: bool,
}

impl ListEntry {
    fn cells(&self, show_status: bool) -> Vec<String> {
        let mut cells = vec![self.key.clone(), self.value.clone()];
        if show_status {
            cells.push(self.shell.clone());
            cells.push(self.session.clone());
        }
        cells.push(self.note.clone());
        if show_status {
            cells.push(self.diagnostics.clone());
        }
        cells
    }
}

fn status_entry(config: &Config, state: &State, platform: &dyn Platform, key: &str) -> StatusEntry {
    let desired = config.variables.get(key);
    let process = std::env::var_os(key);
    let shared = config.shares.contains_key(key);
    let mut process_status = if shared {
        if process.is_some() {
            "present"
        } else {
            "missing"
        }
    } else {
        match_status(desired.map(String::as_str), process.as_deref())
    };
    let (session_status, session_error) = match platform.get(key) {
        Ok(actual) if shared => {
            if let (Some(p), Some(s)) = (process.as_deref(), actual.as_deref())
                && p != OsStr::new(s)
            {
                process_status = "different";
            }
            (
                if actual.is_some() {
                    "present"
                } else {
                    "missing"
                },
                None,
            )
        }
        Ok(actual) => (
            match_status(
                desired.map(String::as_str),
                actual.as_deref().map(OsStr::new),
            ),
            None,
        ),
        Err(error) => ("unknown", Some(error.to_string())),
    };
    let session_desired = desired.is_some() || shared;
    let state_managed = if platform.keys_are_case_insensitive() {
        state
            .managed_keys
            .iter()
            .any(|managed| managed.eq_ignore_ascii_case(key))
    } else {
        state.managed_keys.contains(key)
    };
    let pending = state_managed != session_desired;
    let issue = !matches!(process_status, "ok" | "cleared" | "present")
        || !matches!(session_status, "ok" | "cleared" | "present")
        || pending;
    StatusEntry {
        process: process_status,
        session: session_status,
        session_error,
        pending,
        issue,
    }
}

fn status(
    store: &Store,
    platform: &dyn Platform,
    key: Option<String>,
    json: bool,
) -> Result<Outcome> {
    if let Some(key) = key.as_deref() {
        validate_key(key)?;
    }
    let (mut config, mut state, mut lock) = store.read_snapshot()?;
    loop {
        let outcome = overview::snapshot(store, platform, key.as_deref(), json, &config, &state)?;
        if lock.is_some() || !store.lock_exists()? {
            return Ok(outcome);
        }
        (config, state, lock) = store.read_snapshot()?;
    }
}

fn list(
    store: &Store,
    platform: &dyn Platform,
    issues_only: bool,
    json: bool,
    fail_on_issues: bool,
) -> Result<Outcome> {
    let _lock = store.lock()?;
    let config = store.load_config()?;
    let state = store.load_state()?;
    let keys = managed_keys_for_platform(&config, &state, platform.keys_are_case_insensitive());
    let executable = executable()?;
    let integration_issue = match platform.integration_status(&config, store.paths(), &executable) {
        Ok(issue) => issue,
        Err(error) => Some(error.to_string()),
    };

    let mut entries = Vec::new();
    for key in &keys {
        let desired = config.variables.get(key);
        let status = status_entry(&config, &state, platform, key);
        let mut diagnostics = String::new();
        if status.pending {
            diagnostics.push_str("configuration changed; run sync");
        }
        if let Some(error) = &status.session_error {
            if !diagnostics.is_empty() {
                diagnostics.push_str("; ");
            }
            diagnostics.push_str(error);
        }
        entries.push(ListEntry {
            key: key.clone(),
            value: if config.shares.contains_key(key) {
                "<shared>".into()
            } else {
                display_value(&config, key)
            },
            shell: status.process.to_owned(),
            session: status.session.to_owned(),
            note: config.notes.get(key).cloned().unwrap_or_default(),
            diagnostics,
            sensitive: config.shares.contains_key(key)
                || crate::redact::is_sensitive(&config, key, desired.map_or("", String::as_str)),
            empty: desired.is_some_and(String::is_empty),
            issue: status.issue,
        });
    }

    let has_issues =
        state.dirty || integration_issue.is_some() || entries.iter().any(|entry| entry.issue);
    if issues_only {
        entries.retain(|entry| entry.issue);
    }

    if json {
        let variables = entries
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "key": entry.key,
                    "value": entry.value,
                    "sensitive": entry.sensitive,
                    "empty": entry.empty,
                    "shell": entry.shell,
                    "session": entry.session,
                    "note": entry.note,
                    "notes": if entry.diagnostics.is_empty() {
                        serde_json::json!([])
                    } else {
                        serde_json::json!([entry.diagnostics])
                    },
                })
            })
            .collect::<Vec<_>>();
        let output = serde_json::json!({
            "schema": 1,
            "issues": has_issues,
            "recovery_pending": state.dirty,
            "integration": {
                "ok": integration_issue.is_none(),
                "message": integration_issue,
            },
            "variables": variables,
        });
        let outcome = Outcome::plain(format!("{output}\n"));
        return Ok(if fail_on_issues && has_issues {
            outcome.with_exit_code(3)
        } else {
            outcome
        });
    }

    let mut output = String::new();
    if keys.is_empty() && !state.dirty && integration_issue.is_none() {
        output.push_str("No global variables to synchronize.\n");
    } else {
        if !entries.is_empty() {
            let show_status = issues_only || has_issues;
            let rows = entries
                .iter()
                .map(|entry| entry.cells(show_status))
                .collect::<Vec<_>>();
            let headers: &[&str] = if show_status {
                &["KEY", "VALUE", "SHELL", "SESSION", "NOTE", "DETAIL"]
            } else {
                &["KEY", "VALUE", "NOTE"]
            };
            output.push_str(&render_table(&rows, headers));
        }
        if state.dirty {
            output.push_str("Recovery pending; run `envup sync`.\n");
        }
        if let Some(issue) = &integration_issue {
            output.push_str(&format!("Integration: {issue}\n"));
            if store.paths().state_file().is_file() {
                output.push_str("Run `envup sync` to repair platform integration.\n");
            } else {
                output.push_str("Run `envup setup` to complete installation.\n");
            }
        }
        if issues_only && entries.is_empty() && !state.dirty && integration_issue.is_none() {
            output.push_str("No synchronization issues.\n");
        }
    }
    if !issues_only && (!config.secrets.is_empty() || !config.profiles.is_empty()) {
        output.push_str("Run `envup status` for all variables, credentials and scoped bindings without values.\n");
    }
    let outcome = Outcome::plain(output);
    Ok(if fail_on_issues && has_issues {
        outcome.with_exit_code(3)
    } else {
        outcome
    })
}

pub(crate) fn render_table(rows: &[Vec<String>], headers: &[&str]) -> String {
    let mut widths = headers
        .iter()
        .map(|header| UnicodeWidthStr::width(*header))
        .collect::<Vec<_>>();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(UnicodeWidthStr::width(cell.as_str()));
        }
    }

    let mut output = String::new();
    append_table_row(&mut output, headers, &widths);
    let separators = widths
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>();
    let separator_cells = separators.iter().map(String::as_str).collect::<Vec<_>>();
    append_table_row(&mut output, &separator_cells, &widths);
    for row in rows {
        let cells = row.iter().map(String::as_str).collect::<Vec<_>>();
        append_table_row(&mut output, &cells, &widths);
    }
    output
}

fn append_table_row(output: &mut String, cells: &[&str], widths: &[usize]) {
    let start = output.len();
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            output.push_str("  ");
        }
        output.push_str(cell);
        if index + 1 < cells.len() {
            let padding = widths[index].saturating_sub(UnicodeWidthStr::width(*cell));
            output.push_str(&" ".repeat(padding));
        }
    }
    let content_length = output[start..].trim_end_matches(' ').len();
    output.truncate(start + content_length);
    output.push('\n');
}

fn match_status(desired: Option<&str>, actual: Option<&OsStr>) -> &'static str {
    match (desired, actual) {
        (Some(desired), Some(actual)) if actual == OsStr::new(desired) => "ok",
        (Some(_), Some(_)) => "different",
        (Some(_), None) => "missing",
        (None, Some(_)) => "stale",
        (None, None) => "cleared",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    const SYNC: Command = Command::Sync {
        dry_run: false,
        json: false,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::config::Paths;

    #[derive(Default)]
    pub(crate) struct FakePlatform {
        values: Mutex<BTreeMap<String, String>>,
        failures: Mutex<BTreeSet<String>>,
        get_pause: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
        installs: Mutex<usize>,
        recovery_attempts: Mutex<Vec<bool>>,
        uninstalls: Mutex<usize>,
        integration_issue: Mutex<Option<String>>,
        case_insensitive: bool,
    }

    impl FakePlatform {
        pub(crate) fn fail(&self, operation: &str) {
            self.failures.lock().unwrap().insert(operation.to_owned());
        }

        fn existing_key(&self, values: &BTreeMap<String, String>, key: &str) -> Option<String> {
            if self.case_insensitive {
                values
                    .keys()
                    .find(|candidate| candidate.eq_ignore_ascii_case(key))
                    .cloned()
            } else {
                values.get_key_value(key).map(|(key, _)| key.clone())
            }
        }
    }

    impl Platform for FakePlatform {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn keys_are_case_insensitive(&self) -> bool {
            self.case_insensitive
        }

        fn preflight(&self, _paths: &Paths) -> Result<()> {
            if self.failures.lock().unwrap().contains("preflight") {
                Err(Error::Message("injected preflight failure".to_owned()))
            } else {
                Ok(())
            }
        }

        fn get(&self, key: &str) -> Result<Option<String>> {
            let pause = self.get_pause.lock().unwrap().take();
            if let Some((started, resume)) = pause {
                started.send(()).unwrap();
                resume.recv().unwrap();
            }
            if self.failures.lock().unwrap().contains("get") {
                return Err(Error::Message("injected get failure".to_owned()));
            }
            let values = self.values.lock().unwrap();
            let key = self.existing_key(&values, key);
            Ok(key.and_then(|key| values.get(&key).cloned()))
        }

        fn set(&self, key: &str, value: &str) -> Result<()> {
            if self.failures.lock().unwrap().contains("set") {
                return Err(Error::Message("injected set failure".to_owned()));
            }
            let mut values = self.values.lock().unwrap();
            let key = self
                .existing_key(&values, key)
                .unwrap_or_else(|| key.to_owned());
            values.insert(key, value.to_owned());
            Ok(())
        }

        fn unset(&self, key: &str) -> Result<()> {
            if self.failures.lock().unwrap().contains("unset") {
                return Err(Error::Message("injected unset failure".to_owned()));
            }
            let mut values = self.values.lock().unwrap();
            if let Some(key) = self.existing_key(&values, key) {
                values.remove(&key);
            }
            Ok(())
        }

        fn validate_uninstall(&self, _paths: &Paths) -> Result<()> {
            if self.failures.lock().unwrap().contains("validate_uninstall") {
                Err(Error::Message(
                    "injected uninstall validation failure".to_owned(),
                ))
            } else {
                Ok(())
            }
        }

        fn uninstall(&self, _paths: &Paths) -> Result<()> {
            *self.uninstalls.lock().unwrap() += 1;
            if self.failures.lock().unwrap().contains("uninstall") {
                Err(Error::Message("injected uninstall failure".to_owned()))
            } else {
                Ok(())
            }
        }

        fn install(
            &self,
            _config: &Config,
            _paths: &Paths,
            _executable: &Path,
            recovering: bool,
        ) -> Result<()> {
            self.recovery_attempts.lock().unwrap().push(recovering);
            if self.failures.lock().unwrap().contains("install") {
                return Err(Error::Message("injected install failure".to_owned()));
            }
            *self.installs.lock().unwrap() += 1;
            Ok(())
        }

        fn integration_status(
            &self,
            _config: &Config,
            _paths: &Paths,
            _executable: &Path,
        ) -> Result<Option<String>> {
            Ok(self.integration_issue.lock().unwrap().clone())
        }
    }

    fn set_command(key: &str, value: &str) -> Command {
        Command::Set {
            scope: Default::default(),
            key: key.to_owned(),
            value: Some(value.to_owned()),
            stdin: false,
            note: None,
        }
    }

    #[test]
    fn raw_exit_codes_preserve_nonzero_and_wide_windows_values() {
        assert_eq!(raw_exit_code(Some(0)), 0);
        assert_eq!(raw_exit_code(Some(-1)), -1);
        assert_eq!(raw_exit_code(Some(256)), 256);
        assert_eq!(raw_exit_code(Some(i32::MIN)), i32::MIN);
        assert_eq!(raw_exit_code(None), 1);
    }

    #[test]
    fn get_uses_case_insensitive_platform_key() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let mut config = Config::default();
        config
            .variables
            .insert("Path".to_owned(), "value".to_owned());
        store.save_config(&config).unwrap();

        let outcome = get(&store, "PATH", false, false, true).unwrap();
        assert_eq!(outcome.message, "value\n");
    }

    #[test]
    fn status_separates_resource_presence_from_session_delivery() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(root.path()));
        let cfg = r#"version=1
[secrets.ENVUP_PRIVATE_FIXTURE]
source="native:11111111111111111111111111111111"
note="fiction-note"
environment="dev"
[secrets.ENVUP_EXTERNAL_FIXTURE]
source="op://fiction-vault/fixture/field"
[environments.dev.variables]
ENVUP_MODE_FIXTURE="fiction-dev"
[environments."dev/app".variables]
ENVUP_MODE_FIXTURE="fiction-project"
[environments."dev/app".secrets]
ENVUP_AUTH_FIXTURE="ENVUP_PRIVATE_FIXTURE"
"#;
        std::fs::write(store.paths().config_file(), cfg).unwrap();
        let platform = FakePlatform {
            case_insensitive: true,
            ..Default::default()
        };
        let query = |key: Option<&str>| {
            let output = status(&store, &platform, key.map(String::from), true)
                .unwrap()
                .message;
            for marker in ["fiction-", "11111111", "op://"] {
                assert!(!output.contains(marker));
            }
            serde_json::from_str::<serde_json::Value>(&output).unwrap()
        };
        let private = query(Some("envup_private_fixture"));
        let row = &private["variables"][0];
        assert_eq!(row["config"], "present");
        assert_eq!(row["key"], "ENVUP_PRIVATE_FIXTURE");
        assert_eq!(row["storage"], "native");
        assert_eq!(row["delivery"], "private");
        assert_eq!(row["environment"], "dev");
        assert_eq!(row["session"], "cleared");
        assert_eq!(row["pending"], false);
        assert_eq!(private["issues"], false);
        let all = query(None);
        assert_eq!(all["variables"].as_array().unwrap().len(), 5);
        assert_eq!(
            query(Some("ENVUP_EXTERNAL_FIXTURE"))["variables"][0]["storage"],
            "1password"
        );
        let scoped = query(Some("ENVUP_MODE_FIXTURE"));
        let rows = scoped["variables"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["scope"], "dev");
        assert_eq!(rows[1]["scope"], "dev/app");
        assert!(rows.iter().all(|r| r["config"] == "present"
            && r["storage"] == "config"
            && r["delivery"] == "scoped"
            && r["session"] == "n/a"
            && r["issue"] == false));
        let alias = query(Some("ENVUP_AUTH_FIXTURE"));
        assert_eq!(alias["variables"][0]["binding"], "ENVUP_PRIVATE_FIXTURE");
        assert_eq!(alias["variables"][0]["storage"], "native");
        let human = status(&store, &platform, None, false).unwrap().message;
        for name in [
            "STORAGE",
            "private",
            "native",
            "dev/app",
            "ENVUP_AUTH_FIXTURE",
        ] {
            assert!(human.contains(name), "{human}");
        }
        assert!(!human.contains("fiction-") && !human.contains("11111111"));
        platform
            .set("ENVUP_PRIVATE_FIXTURE", "fiction-stale")
            .unwrap();
        let drift = query(Some("ENVUP_PRIVATE_FIXTURE"));
        assert_eq!(drift["variables"][0]["session"], "stale");
        assert_eq!(drift["issues"], true);
        assert_eq!(query(Some("ENVUP_MODE_FIXTURE"))["issues"], false);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        let mut state = State::default();
        state.managed_keys.insert("envup_private_fixture".into());
        store.save_state(&state).unwrap();
        let pending = query(Some("ENVUP_PRIVATE_FIXTURE"));
        assert_eq!(pending["variables"].as_array().unwrap().len(), 1);
        assert_eq!(pending["variables"][0]["pending"], true);
        assert_eq!(pending["variables"][0]["config"], "present");
        let human = status(&store, &platform, None, false).unwrap().message;
        assert!(human.contains("Pending sync for ENVUP_PRIVATE_FIXTURE."));
        assert!(human.contains("ENVUP_AUTH_FIXTURE <- ENVUP_PRIVATE_FIXTURE"));
    }

    #[test]
    fn status_is_value_free_single_key_and_does_not_create_lock() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("config");
        let store = Store::new(Paths::from_root(&root));
        let target = "ENVUP_STATUS_TARGET_7F3A9";
        let other = "ENVUP_STATUS_OTHER_7F3A9";
        let mut config = Config::default();
        config
            .variables
            .insert(target.to_owned(), "stored-target-marker".to_owned());
        config
            .variables
            .insert(other.to_owned(), "other-secret-marker".to_owned());
        config
            .notes
            .insert(target.to_owned(), "private-note-marker".to_owned());
        let mut state = State::default();
        state
            .managed_keys
            .extend([target.to_owned(), other.to_owned()]);
        store.save_config(&config).unwrap();
        store.save_state(&state).unwrap();
        let platform = FakePlatform::default();
        platform.values.lock().unwrap().extend([
            (target.to_owned(), "stored-target-marker".to_owned()),
            (other.to_owned(), "other-secret-marker".to_owned()),
        ]);

        let outcome = status(&store, &platform, Some(target.to_owned()), true).unwrap();
        assert!(!root.join(".lock").exists());
        let output: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        let variables = output["variables"].as_array().unwrap();
        assert_eq!(variables.len(), 1);
        assert_eq!(variables[0]["key"], target);
        assert_eq!(variables[0]["config"], "present");
        assert_eq!(variables[0]["session"], "ok");
        assert_eq!(variables[0]["pending"], false);
        assert_eq!(output["integration"]["ok"], true);
        assert!(variables[0].get("value").is_none());
        assert!(variables[0].get("note").is_none());
        assert!(!outcome.message.contains("stored-target-marker"));
        assert!(!outcome.message.contains(other));
        assert!(!outcome.message.contains("private-note-marker"));
        assert_eq!(output["recovery_pending"], false);

        let all = status(&store, &platform, None, true).unwrap();
        assert!(all.message.contains(target));
        assert!(all.message.contains(other));
        assert!(!all.message.contains("stored-target-marker"));
        assert!(!all.message.contains("other-secret-marker"));
        assert!(!all.message.contains("private-note-marker"));
        assert!(!root.join(".lock").exists());

        let human = status(&store, &platform, Some(target.to_owned()), false).unwrap();
        assert!(human.message.contains("PROCESS"));
        assert!(human.message.contains("SESSION"));
        assert!(!human.message.contains("stored-target-marker"));
        assert!(!human.message.contains("private-note-marker"));
        assert!(!root.join(".lock").exists());
    }

    #[test]
    fn status_missing_store_and_key_are_zero_write_observations() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("missing");
        let store = Store::new(Paths::from_root(&root));
        let platform = FakePlatform::default();

        let outcome = status(
            &store,
            &platform,
            Some("ENVUP_STATUS_MISSING_7F3A9".to_owned()),
            true,
        )
        .unwrap();
        let output: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        assert_eq!(output["variables"][0]["config"], "absent");
        assert_eq!(output["variables"][0]["process"], "cleared");
        assert_eq!(output["variables"][0]["session"], "cleared");
        assert_eq!(output["issues"], false);
        assert!(!root.exists());
    }

    #[test]
    fn status_uses_platform_key_casing_and_hides_session_errors() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let mut config = Config::default();
        config
            .variables
            .insert("Path".to_owned(), "path-secret-marker".to_owned());
        let mut state = State::default();
        state.managed_keys.insert("PATH".to_owned());
        store.save_config(&config).unwrap();
        store.save_state(&state).unwrap();
        let platform = FakePlatform {
            case_insensitive: true,
            ..FakePlatform::default()
        };
        platform
            .values
            .lock()
            .unwrap()
            .insert("PATH".to_owned(), "path-secret-marker".to_owned());

        let outcome = status(&store, &platform, Some("PATH".to_owned()), true).unwrap();
        let output: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        assert_eq!(output["variables"].as_array().unwrap().len(), 1);
        assert_eq!(output["variables"][0]["key"], "Path");
        assert_eq!(output["variables"][0]["session"], "ok");
        assert_eq!(output["variables"][0]["pending"], false);
        assert!(!outcome.message.contains("path-secret-marker"));

        let listing = list(&store, &platform, false, true, false).unwrap();
        let listing: serde_json::Value = serde_json::from_str(&listing.message).unwrap();
        assert_eq!(listing["variables"][0]["key"], "Path");
        assert_eq!(listing["variables"][0]["notes"], serde_json::json!([]));

        platform.fail("get");
        let outcome = status(&store, &platform, Some("PATH".to_owned()), true).unwrap();
        let output: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        assert_eq!(output["variables"][0]["session"], "unknown");
        assert_eq!(output["issues"], true);
        assert!(!outcome.message.contains("injected get failure"));
    }

    #[cfg(unix)]
    #[test]
    fn status_waits_for_an_existing_lock_without_creating_one() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("config");
        let store = Arc::new(Store::new(Paths::from_root(&root)));
        let lock = store.lock().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let child_store = Arc::clone(&store);
        let child = std::thread::spawn(move || {
            let platform = FakePlatform::default();
            started_tx.send(()).unwrap();
            status(&child_store, &platform, None, true).unwrap();
            finished_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(
            finished_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        drop(lock);
        finished_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        child.join().unwrap();
        assert!(root.join(".lock").is_file());
    }

    #[test]
    fn status_retries_when_a_writer_appears_during_platform_reads() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(Paths::from_root(directory.path())));
        let platform = Arc::new(FakePlatform::default());
        let key = "ENVUP_STATUS_CONCURRENT_7F3A9";
        let mut config = Config::default();
        config.variables.insert(key.to_owned(), "before".to_owned());
        let mut state = State::default();
        state.managed_keys.insert(key.to_owned());
        store.save_config(&config).unwrap();
        store.save_state(&state).unwrap();
        platform
            .values
            .lock()
            .unwrap()
            .insert(key.to_owned(), "before".to_owned());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        *platform.get_pause.lock().unwrap() = Some((started_tx, resume_rx));

        let child_store = Arc::clone(&store);
        let child_platform = Arc::clone(&platform);
        let child = std::thread::spawn(move || {
            status(
                &child_store,
                child_platform.as_ref(),
                Some(key.to_owned()),
                true,
            )
            .unwrap()
        });
        started_rx.recv().unwrap();
        execute(
            Command::Unset {
                scope: Default::default(),
                key: key.to_owned(),
            },
            &store,
            platform.as_ref(),
            true,
        )
        .unwrap();
        resume_tx.send(()).unwrap();
        let outcome = child.join().unwrap();
        let output: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        assert_eq!(output["variables"][0]["config"], "absent");
        assert_eq!(output["variables"][0]["process"], "cleared");
        assert_eq!(output["variables"][0]["session"], "cleared");
        assert_eq!(output["issues"], false);
    }

    #[test]
    fn case_insensitive_managed_keys_prefer_config_casing() {
        let mut config = Config::default();
        config.variables.insert("PATH".to_owned(), "new".to_owned());
        let mut state = State::default();
        state.managed_keys.insert("Path".to_owned());
        state.managed_keys.insert("OLD".to_owned());

        let keys = managed_keys_for_platform(&config, &state, true);
        assert_eq!(keys, BTreeSet::from(["PATH".to_owned(), "OLD".to_owned()]));
    }

    #[cfg(unix)]
    #[test]
    fn exec_waits_for_the_config_snapshot_lock() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(Paths::from_root(directory.path())));
        let lock = store.lock().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let child_store = Arc::clone(&store);
        let child = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            crate::exec::run(
                &child_store,
                crate::exec::ExecArgs {
                    command: vec![
                        std::ffi::OsString::from("/bin/sh"),
                        std::ffi::OsString::from("-c"),
                        std::ffi::OsString::from("exit 0"),
                    ],
                    ..Default::default()
                },
                false,
            )
            .unwrap();
            finished_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(
            finished_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        drop(lock);
        finished_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        child.join().unwrap();
    }

    #[test]
    fn set_and_unset_update_config_platform_and_shell_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        let outcome = execute(set_command("EDITOR", "nvim"), &store, &platform, true).unwrap();
        assert_eq!(platform.values.lock().unwrap()["EDITOR"], "nvim");
        assert_eq!(outcome.shell.unwrap().values["EDITOR"], "nvim");

        let outcome = execute(
            Command::Unset {
                scope: Default::default(),
                key: "EDITOR".to_owned(),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        assert!(!platform.values.lock().unwrap().contains_key("EDITOR"));
        assert!(outcome.shell.unwrap().unset.contains("EDITOR"));
        assert!(
            !store
                .load_config()
                .unwrap()
                .variables
                .contains_key("EDITOR")
        );
    }

    #[test]
    fn direct_unset_and_login_restore_preserve_pending_shell_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(tmp.path()));
        let platform = FakePlatform::default();
        execute(
            set_command("LOCAL_ONLY", "fixture"),
            &store,
            &platform,
            true,
        )
        .unwrap();
        let removed = unset("LOCAL_ONLY", &store, &platform, false).unwrap();
        assert!(removed.shell.is_none());
        assert!(platform.get("LOCAL_ONLY").unwrap().is_none());
        restore(&store, &platform).unwrap();
        assert!(
            execute(SYNC, &store, &platform, false)
                .unwrap()
                .shell
                .is_none()
        );
        assert!(
            store
                .load_state()
                .unwrap()
                .managed_keys
                .contains("LOCAL_ONLY")
        );
        let result = execute(SYNC, &store, &platform, true).unwrap();
        assert!(result.shell.unwrap().unset.contains("LOCAL_ONLY"));
        assert!(
            !store
                .load_state()
                .unwrap()
                .managed_keys
                .contains("LOCAL_ONLY")
        );
    }

    #[test]
    fn explicitly_unsetting_a_session_only_key_recovers_after_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(tmp.path()));
        let platform = FakePlatform::default();
        platform.set("SESSION_ONLY", "fixture").unwrap();
        platform.fail("unset");
        assert!(unset("SESSION_ONLY", &store, &platform, true).is_err());
        platform.failures.lock().unwrap().clear();
        let result = execute(SYNC, &store, &platform, true).unwrap();
        assert!(platform.get("SESSION_ONLY").unwrap().is_none());
        assert!(result.shell.unwrap().unset.contains("SESSION_ONLY"));
    }

    #[test]
    fn restore_does_not_clear_a_failed_integration() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(tmp.path()));
        let platform = FakePlatform::default();
        platform.fail("install");
        assert!(execute(set_command("MODE", "fixture"), &store, &platform, true).is_err());
        platform.failures.lock().unwrap().clear();
        restore(&store, &platform).unwrap();
        assert!(store.load_state().unwrap().dirty);
        execute(SYNC, &store, &platform, true).unwrap();
        assert!(!store.load_state().unwrap().dirty);
        assert_eq!(
            platform.recovery_attempts.lock().unwrap().as_slice(),
            &[false, true]
        );
    }

    #[test]
    fn sync_after_toml_replace_clears_removed_platform_keys() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        execute(set_command("OLD", "stale"), &store, &platform, true).unwrap();
        let source = directory.path().join("import.toml");
        std::fs::write(&source, "version = 1\n\n[variables]\nNEW = \"fresh\"\n").unwrap();
        crate::migrate::import_config(&source, &store, crate::migrate::ConfigImportMode::Replace)
            .unwrap();
        execute(SYNC, &store, &platform, true).unwrap();
        let values = platform.values.lock().unwrap();
        assert!(!values.contains_key("OLD"));
        assert_eq!(values["NEW"], "fresh");
    }

    #[test]
    fn sync_after_toml_replace_preserves_case_insensitive_aliases() {
        for (old, new) in [("Path", "PATH"), ("PATH", "Path")] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::new(Paths::from_root(directory.path().join("config")));
            let platform = FakePlatform {
                case_insensitive: true,
                ..FakePlatform::default()
            };
            execute(set_command(old, "before"), &store, &platform, true).unwrap();
            let source = directory.path().join("import.toml");
            std::fs::write(
                &source,
                format!("version = 1\n\n[variables]\n{new} = \"after\"\n"),
            )
            .unwrap();
            crate::migrate::import_config(
                &source,
                &store,
                crate::migrate::ConfigImportMode::Replace,
            )
            .unwrap();

            let listing = execute(
                Command::List {
                    scope: Default::default(),
                    issues: false,
                    json: true,
                    fail_on_issues: false,
                },
                &store,
                &platform,
                false,
            )
            .unwrap();
            let listing: serde_json::Value = serde_json::from_str(&listing.message).unwrap();
            assert_eq!(listing["variables"].as_array().unwrap().len(), 1);
            assert_eq!(listing["variables"][0]["key"], new);

            let outcome = execute(SYNC, &store, &platform, true).unwrap();

            assert_eq!(
                platform.get(new).unwrap().as_deref(),
                Some("after"),
                "{old} -> {new}"
            );
            let snapshot = outcome.shell.unwrap();
            assert!(snapshot.unset.is_empty(), "{old} -> {new}");
            assert_eq!(snapshot.values[new], "after");
            assert_eq!(
                store.load_state().unwrap().managed_keys,
                BTreeSet::from([new.to_owned()])
            );
        }
    }

    #[test]
    fn sync_clears_keys_removed_directly_from_config() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        execute(set_command("OLD", "value"), &store, &platform, true).unwrap();
        let mut config = store.load_config().unwrap();
        config.variables.remove("OLD");
        store.save_config(&config).unwrap();

        execute(SYNC, &store, &platform, true).unwrap();
        assert!(!platform.values.lock().unwrap().contains_key("OLD"));
        assert!(!store.load_state().unwrap().managed_keys.contains("OLD"));
    }

    #[test]
    fn partial_failure_preserves_recovery_state_and_does_not_return_shell_payload() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        platform.fail("set");
        let error = execute(
            set_command("API_TOKEN", "actual-secret-value"),
            &store,
            &platform,
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("synchronization is incomplete"));
        assert!(error.contains("persistent config: API_TOKEN saved"));
        assert!(error.contains("current shell update"));
        assert!(!error.contains("actual-secret-value"));
        assert!(store.load_state().unwrap().dirty);
        assert!(
            store
                .load_config()
                .unwrap()
                .variables
                .contains_key("API_TOKEN")
        );
    }

    #[test]
    fn sync_is_idempotent_and_supports_empty_values() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        execute(set_command("EMPTY", ""), &store, &platform, true).unwrap();
        execute(SYNC, &store, &platform, true).unwrap();
        execute(SYNC, &store, &platform, true).unwrap();
        assert_eq!(platform.values.lock().unwrap()["EMPTY"], "");
        assert_eq!(store.load_config().unwrap().variables["EMPTY"], "");
        assert!(!store.load_state().unwrap().dirty);
    }

    #[test]
    fn successful_set_preserves_other_pending_deletions() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        execute(set_command("OLD", "value"), &store, &platform, true).unwrap();
        platform.fail("unset");
        assert!(
            execute(
                Command::Unset {
                    scope: Default::default(),
                    key: "OLD".to_owned(),
                },
                &store,
                &platform,
                true,
            )
            .is_err()
        );
        platform.failures.lock().unwrap().clear();

        execute(set_command("OTHER", "value"), &store, &platform, true).unwrap();
        assert!(store.load_state().unwrap().managed_keys.contains("OLD"));
        assert!(platform.values.lock().unwrap().contains_key("OLD"));

        execute(SYNC, &store, &platform, true).unwrap();
        assert!(!platform.values.lock().unwrap().contains_key("OLD"));
        assert!(!store.load_state().unwrap().dirty);
    }

    #[test]
    fn successful_sync_clears_previous_dirty_marker() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        platform.fail("install");
        assert!(execute(set_command("A", "1"), &store, &platform, true).is_err());
        platform.failures.lock().unwrap().clear();
        execute(SYNC, &store, &platform, true).unwrap();
        assert!(!store.load_state().unwrap().dirty);
    }

    #[test]
    fn case_insensitive_platform_unsets_the_existing_spelling() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform {
            case_insensitive: true,
            ..FakePlatform::default()
        };
        execute(set_command("Path", "value"), &store, &platform, true).unwrap();
        execute(set_command("PATH", "updated"), &store, &platform, true).unwrap();
        assert_eq!(store.load_config().unwrap().variables.len(), 1);
        assert_eq!(store.load_config().unwrap().variables["Path"], "updated");
        let outcome = execute(
            Command::Unset {
                scope: Default::default(),
                key: "path".to_owned(),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        assert!(!store.load_config().unwrap().variables.contains_key("Path"));
        assert!(!platform.values.lock().unwrap().contains_key("Path"));
        assert!(outcome.shell.unwrap().unset.contains("Path"));
        assert!(!store.load_state().unwrap().managed_keys.contains("Path"));
    }

    #[test]
    fn notes_can_be_set_independently_preserved_and_cleared() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        execute(
            Command::Set {
                scope: Default::default(),
                key: "EDITOR".to_owned(),
                value: Some("nvim".to_owned()),
                stdin: false,
                note: Some("Default editor".to_owned()),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        assert_eq!(
            store.load_config().unwrap().notes["EDITOR"],
            "Default editor"
        );

        execute(set_command("EDITOR", "zed"), &store, &platform, true).unwrap();
        assert_eq!(
            store.load_config().unwrap().notes["EDITOR"],
            "Default editor"
        );
        let installs_before_note = *platform.installs.lock().unwrap();
        let outcome = execute(
            Command::Set {
                scope: Default::default(),
                key: "EDITOR".to_owned(),
                value: None,
                stdin: false,
                note: Some("Primary editor".to_owned()),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        assert_eq!(*platform.installs.lock().unwrap(), installs_before_note);
        assert!(outcome.shell.is_none());
        let config = store.load_config().unwrap();
        assert_eq!(config.variables["EDITOR"], "zed");
        assert_eq!(config.notes["EDITOR"], "Primary editor");

        execute(
            Command::Set {
                scope: Default::default(),
                key: "EDITOR".to_owned(),
                value: None,
                stdin: false,
                note: Some(String::new()),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        assert!(store.load_config().unwrap().notes.is_empty());

        execute(
            Command::Set {
                scope: Default::default(),
                key: "EDITOR".to_owned(),
                value: None,
                stdin: false,
                note: Some("remove on unset".to_owned()),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        execute(
            Command::Unset {
                scope: Default::default(),
                key: "EDITOR".to_owned(),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        assert!(store.load_config().unwrap().notes.is_empty());

        let missing = execute(
            Command::Set {
                scope: Default::default(),
                key: "MISSING".to_owned(),
                value: None,
                stdin: false,
                note: Some("note".to_owned()),
            },
            &store,
            &platform,
            true,
        )
        .unwrap_err();
        assert_eq!(missing.code(), "key_not_found");
    }

    #[test]
    fn preflight_failure_does_not_write_config() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        platform.fail("preflight");
        assert!(execute(set_command("A", "value"), &store, &platform, true).is_err());
        assert!(!store.paths().config_file().exists());
        assert!(platform.values.lock().unwrap().is_empty());
    }

    #[test]
    fn integration_recovery_uses_the_dirty_marker() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        platform.fail("install");
        assert!(execute(set_command("A", "value"), &store, &platform, true).is_err());
        platform.failures.lock().unwrap().clear();
        execute(set_command("A", "value"), &store, &platform, true).unwrap();
        let attempts = platform.recovery_attempts.lock().unwrap();
        assert_eq!(attempts.as_slice(), &[false, true]);
    }

    #[test]
    fn list_table_aligns_display_columns_and_hides_healthy_status() {
        let rows = vec![
            vec![
                "A".to_owned(),
                "编辑器".to_owned(),
                "ok".to_owned(),
                "ok".to_owned(),
                "editor note".to_owned(),
                String::new(),
            ],
            vec![
                "LONG_KEY".to_owned(),
                "abcdefghijklmnopqrstuvwxyz123456…".to_owned(),
                "different".to_owned(),
                "unknown".to_owned(),
                "note".to_owned(),
                "detail".to_owned(),
            ],
            vec![
                "API_TOKEN".to_owned(),
                "abcd****mnop".to_owned(),
                "missing".to_owned(),
                "ok".to_owned(),
                String::new(),
                String::new(),
            ],
        ];
        let output = render_table(
            &rows,
            &["KEY", "VALUE", "SHELL", "SESSION", "NOTE", "DETAIL"],
        );
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 5);
        assert!(
            lines[1]
                .chars()
                .all(|character| character == '-' || character == ' ')
        );
        assert_eq!(lines[1].split("  ").count(), 6);
        assert!(!lines[2].ends_with(' '));

        let starts = |line: &str, cells: &[&str]| {
            let mut remainder = line;
            let mut offset = 0;
            cells
                .iter()
                .map(|cell| {
                    let relative = remainder.find(*cell).unwrap();
                    let start = offset + relative;
                    let display_start = UnicodeWidthStr::width(&line[..start]);
                    remainder = &remainder[relative + cell.len()..];
                    offset = start + cell.len();
                    display_start
                })
                .collect::<Vec<_>>()
        };
        let header_starts = starts(
            lines[0],
            &["KEY", "VALUE", "SHELL", "SESSION", "NOTE", "DETAIL"],
        );
        for (index, row) in rows.iter().enumerate() {
            let cells = row.iter().map(String::as_str).collect::<Vec<_>>();
            let count = if row[4].is_empty() {
                4
            } else if row[5].is_empty() {
                5
            } else {
                6
            };
            assert_eq!(
                starts(lines[index + 2], &cells[..count]),
                header_starts[..count]
            );
        }

        let concise = vec![vec![
            "EDITOR".to_owned(),
            "nvim".to_owned(),
            "Default editor".to_owned(),
        ]];
        let output = render_table(&concise, &["KEY", "VALUE", "NOTE"]);
        assert!(output.starts_with("KEY     VALUE  NOTE\n"));
        assert!(!output.contains("SHELL"));
        assert!(!output.contains("SESSION"));
    }

    #[test]
    fn list_hides_healthy_status_and_expands_drift() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        let path = std::env::var("PATH").unwrap();
        execute(set_command("PATH", &path), &store, &platform, true).unwrap();
        execute(
            Command::Set {
                scope: Default::default(),
                key: "PATH".to_owned(),
                value: None,
                stdin: false,
                note: Some("Executable lookup".to_owned()),
            },
            &store,
            &platform,
            true,
        )
        .unwrap();
        let outcome = execute(
            Command::List {
                scope: Default::default(),
                issues: false,
                json: false,
                fail_on_issues: false,
            },
            &store,
            &platform,
            false,
        )
        .unwrap();
        assert!(outcome.message.contains("Executable lookup"));
        assert!(!outcome.message.contains("SHELL"));
        assert!(!outcome.message.contains("SESSION"));

        let mut config = store.load_config().unwrap();
        config
            .variables
            .insert("PATH".to_owned(), format!("{path}:drift"));
        store.save_config(&config).unwrap();
        let outcome = execute(
            Command::List {
                scope: Default::default(),
                issues: false,
                json: false,
                fail_on_issues: false,
            },
            &store,
            &platform,
            false,
        )
        .unwrap();
        assert!(outcome.message.contains("SHELL"));
        assert!(outcome.message.contains("SESSION"));
        assert!(outcome.message.contains("DETAIL"));
        assert!(outcome.message.contains("different"));
    }

    #[test]
    fn list_issues_reports_integration_drift() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        *platform.integration_issue.lock().unwrap() = Some("test integration drift".to_owned());
        let outcome = execute(
            Command::List {
                scope: Default::default(),
                issues: true,
                json: false,
                fail_on_issues: false,
            },
            &store,
            &platform,
            false,
        )
        .unwrap();
        assert!(
            outcome
                .message
                .contains("Integration: test integration drift")
        );
    }

    #[test]
    fn list_json_reports_issues_and_supports_status_three() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let mut config = Config::default();
        config
            .variables
            .insert("ENVUP_LIST_JSON_TEST".to_owned(), "value".to_owned());
        store.save_config(&config).unwrap();
        let platform = FakePlatform::default();
        let outcome = execute(
            Command::List {
                scope: Default::default(),
                issues: false,
                json: true,
                fail_on_issues: true,
            },
            &store,
            &platform,
            false,
        )
        .unwrap();
        assert_eq!(outcome.exit_code, Some(3));
        let json: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        assert_eq!(json["schema"], 1);
        assert_eq!(json["issues"], true);
        assert_eq!(json["variables"][0]["key"], "ENVUP_LIST_JSON_TEST");
        assert_eq!(json["variables"][0]["session"], "missing");
    }

    #[test]
    fn uninstall_is_idempotent_and_preserves_authoritative_config() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let context = Context::at(&home);
        setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap();
        execute(set_command("EDITOR", "nvim"), &store, &platform, true).unwrap();
        let config_before = std::fs::read(store.paths().config_file()).unwrap();

        for _ in 0..2 {
            uninstall_with_context(
                &context,
                &store,
                &platform,
                Some(crate::shell::ShellKind::Fish),
                false,
            )
            .unwrap();
        }
        assert!(!home.join(".config/fish/conf.d/envup.fish").exists());
        assert!(platform.values.lock().unwrap().is_empty());
        assert_eq!(*platform.uninstalls.lock().unwrap(), 2);
        assert_eq!(
            std::fs::read(store.paths().config_file()).unwrap(),
            config_before
        );
        assert!(!store.paths().state_file().exists());
    }

    #[test]
    fn uninstall_dry_run_does_not_write_or_call_platform() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let context = Context::at(&home);
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        store.save_config(&config).unwrap();
        crate::setup::install_shell(&context, crate::shell::ShellKind::Fish, false).unwrap();
        let integration = home.join(".config/fish/conf.d/envup.fish");
        let before = std::fs::read(&integration).unwrap();

        uninstall_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            true,
        )
        .unwrap();
        assert_eq!(std::fs::read(&integration).unwrap(), before);
        assert!(!store.paths().lock_file().exists());
        assert_eq!(*platform.uninstalls.lock().unwrap(), 0);
        assert!(platform.values.lock().unwrap().is_empty());
    }

    #[test]
    fn uninstall_preserves_pending_credential_recovery_even_on_preview() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path().join("home"));
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let mut state = State::default();
        state.credential_cleanup.insert("a".repeat(32));
        store.save_state(&state).unwrap();
        for dry_run in [true, false] {
            let error = uninstall_with_context(
                &context,
                &store,
                &platform,
                Some(shell::ShellKind::Fish),
                dry_run,
            )
            .unwrap_err();
            assert_eq!(error.code(), "cleanup_pending");
            assert_eq!(store.load_state().unwrap(), state);
            assert_eq!(*platform.uninstalls.lock().unwrap(), 0);
            assert_eq!(store.lock_exists().unwrap(), !dry_run);
        }
    }

    #[test]
    fn uninstall_failure_preserves_recovery_and_retry_finishes() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let context = Context::at(&home);
        setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap();
        execute(set_command("EDITOR", "nvim"), &store, &platform, true).unwrap();
        let config_before = std::fs::read(store.paths().config_file()).unwrap();
        platform.fail("unset");

        let error = uninstall_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap_err();
        assert_eq!(error.code(), "partial_failure");
        assert!(error.to_string().contains("envup uninstall"));
        assert!(store.paths().state_file().exists());
        assert_eq!(
            std::fs::read(store.paths().config_file()).unwrap(),
            config_before
        );

        platform.failures.lock().unwrap().clear();
        uninstall_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap();
        assert!(platform.values.lock().unwrap().is_empty());
        assert!(!store.paths().state_file().exists());
    }

    #[test]
    fn uninstall_validation_failure_leaves_shell_integration_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let context = Context::at(&home);
        setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap();
        execute(set_command("EDITOR", "nvim"), &store, &platform, true).unwrap();
        let integration = home.join(".config/fish/conf.d/envup.fish");
        let before = std::fs::read(&integration).unwrap();
        platform.fail("validate_uninstall");

        let error = uninstall_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("validation"));
        assert_eq!(std::fs::read(&integration).unwrap(), before);
        assert_eq!(platform.values.lock().unwrap()["EDITOR"], "nvim");
        assert!(store.paths().state_file().exists());
    }

    #[test]
    fn concurrent_updates_do_not_lose_config_entries() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(Paths::from_root(directory.path())));
        let platform = Arc::new(FakePlatform::default());
        let mut threads = Vec::new();
        for index in 0..8 {
            let store = Arc::clone(&store);
            let platform = Arc::clone(&platform);
            threads.push(std::thread::spawn(move || {
                execute(
                    set_command(&format!("KEY_{index}"), &index.to_string()),
                    &store,
                    platform.as_ref(),
                    true,
                )
                .unwrap();
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(store.load_config().unwrap().variables.len(), 8);
        assert_eq!(platform.values.lock().unwrap().len(), 8);
    }

    #[test]
    fn setup_installs_shell_applies_existing_config_and_is_idempotent() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let context = Context::at(&home);
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        store.save_config(&config).unwrap();

        let outcome = setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap();
        assert!(outcome.message.contains("fish integration"));
        assert!(outcome.message.contains("Restart your terminal"));
        assert_eq!(platform.values.lock().unwrap()["EDITOR"], "nvim");
        let integration = home.join(".config/fish/conf.d/envup.fish");
        let contents = std::fs::read_to_string(&integration).unwrap();
        let state = std::fs::read_to_string(store.paths().state_file()).unwrap();

        let outcome = setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap();
        assert!(outcome.message.contains("already installed"));
        assert_eq!(std::fs::read_to_string(integration).unwrap(), contents);
        assert_eq!(
            std::fs::read_to_string(store.paths().state_file()).unwrap(),
            state
        );
    }

    #[test]
    fn setup_dry_run_creates_no_files_or_platform_changes() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        let context = Context::at(&home);

        let outcome = setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            true,
        )
        .unwrap();
        assert!(outcome.message.contains("no changes made"));
        assert!(!home.exists());
        assert!(!store.paths().root().exists());
        assert_eq!(*platform.installs.lock().unwrap(), 0);
        assert!(platform.values.lock().unwrap().is_empty());
    }

    #[test]
    fn setup_reports_shell_success_when_platform_installation_fails() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let store = Store::new(Paths::from_root(directory.path().join("config")));
        let platform = FakePlatform::default();
        platform.fail("install");
        let context = Context::at(&home);

        let error = setup_with_context(
            &context,
            &store,
            &platform,
            Some(crate::shell::ShellKind::Fish),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("setup is incomplete"));
        assert!(error.contains("fish integration"));
        assert!(error.contains("injected install failure"));
        assert!(error.contains("envup sync"));
        assert!(home.join(".config/fish/conf.d/envup.fish").is_file());
        assert!(store.load_state().unwrap().dirty);

        platform.failures.lock().unwrap().clear();
        execute(SYNC, &store, &platform, true).unwrap();
        assert!(!store.load_state().unwrap().dirty);
    }

    #[test]
    fn integration_guidance_distinguishes_setup_from_repair() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let platform = FakePlatform::default();
        *platform.integration_issue.lock().unwrap() = Some("test integration missing".to_owned());

        let outcome = execute(
            Command::List {
                scope: Default::default(),
                issues: true,
                json: false,
                fail_on_issues: false,
            },
            &store,
            &platform,
            false,
        )
        .unwrap();
        assert!(outcome.message.contains("envup setup"));
        store.save_state(&State::default()).unwrap();
        let outcome = execute(
            Command::List {
                scope: Default::default(),
                issues: true,
                json: false,
                fail_on_issues: false,
            },
            &store,
            &platform,
            false,
        )
        .unwrap();
        assert!(outcome.message.contains("envup sync"));
    }

    #[test]
    fn status_distinguishes_empty_from_missing() {
        assert_eq!(match_status(Some(""), Some(OsStr::new(""))), "ok");
        assert_eq!(match_status(Some(""), None), "missing");
        assert_eq!(match_status(None, Some(OsStr::new(""))), "stale");
        assert_eq!(match_status(None, None), "cleared");
    }
}
