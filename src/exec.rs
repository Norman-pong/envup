use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::Write;
use std::process::{Child, Command, ExitStatus, Stdio};

use zeroize::Zeroizing;

use crate::app::{Outcome, exit_status_code};
use crate::config::{Config, State, Store, validate_key, validate_value};
use crate::error::{Error, Result};

#[derive(Debug, clap::Args, Default)]
pub struct ExecArgs {
    #[arg(
        long = "set",
        value_name = "KEY=VALUE",
        help = "Set a plain environment variable for the child; may be repeated"
    )]
    pub env: Vec<String>,
    #[arg(
        long = "secret",
        value_name = "[TARGET=]SOURCE",
        add = clap_complete::ArgValueCandidates::new(crate::cli::secret_candidates),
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
        add = clap_complete::ArgValueCandidates::new(crate::cli::secret_candidates),
        help = "Pipe a registered secret to the child standard input"
    )]
    pub stdin_from: Option<String>,
    #[arg(
        long = "only",
        value_name = "KEYS",
        help = "Select global variables by name, before scoped and explicit overrides"
    )]
    pub only: Option<String>,
    #[arg(long = "clean", help = "Start from an empty environment")]
    pub clean: bool,
    #[arg(
        long = "keep",
        value_name = "KEYS",
        required = false,
        help = "Inherit only these comma-separated variables with --clean or --env"
    )]
    pub keep: Option<String>,
    #[arg(
        long = "env",
        value_name = "NAME",
        help = "Select ordinary environment values, with a clean parent environment"
    )]
    pub profile: Option<String>,
    #[arg(long, requires = "profile", help = "Select a project within --env")]
    pub project: Option<String>,
    #[arg(
        long,
        requires = "project",
        help = "Declare an agent label and require matching grants"
    )]
    pub agent: Option<String>,
    #[arg(
        long = "use",
        value_name = "NAME",
        help = "Use one mapped credential or login from the selected scope"
    )]
    pub uses: Vec<String>,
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
    agent: Option<String>,
    uses: Vec<String>,
    require: Vec<String>,
    dry_run: bool,
    json: bool,
    command: Vec<OsString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Config,
    Profile,
    EnvFlag,
}

#[derive(Debug)]
struct OrdinaryEntry {
    key: String,
    value: Zeroizing<String>,
    origin: Origin,
}

#[derive(Debug)]
enum PrivateKind {
    ProfileSecret { credential: String },
    LoginUser { credential: String },
    Secret { credential: String },
    Prompt,
}

impl PrivateKind {
    fn credential(&self) -> Option<&str> {
        match self {
            Self::LoginUser { credential }
            | Self::ProfileSecret { credential }
            | Self::Secret { credential } => Some(credential.as_str()),
            Self::Prompt => None,
        }
    }
}

#[derive(Debug)]
struct PrivateEntry {
    key: String,
    kind: PrivateKind,
}

#[derive(Debug)]
struct Plan {
    command: Vec<OsString>,
    clean: bool,
    profile: Option<String>,
    agent: Option<String>,
    ordinary: BTreeMap<String, OrdinaryEntry>,
    private: BTreeMap<String, PrivateEntry>,
    keep: BTreeMap<String, String>,
    removals: BTreeMap<String, String>,
    secret_aliases: BTreeSet<String>,
    filtered_shared: Vec<String>,
    parent: BTreeMap<String, OsString>,
    stdin_from: Option<String>,
    required: Vec<String>,
}

pub(crate) fn run(store: &Store, args: ExecArgs, case_insensitive: bool) -> Result<Outcome> {
    run_with(store, args, case_insensitive, &crate::credential::Native)
}

pub(crate) fn run_with(
    store: &Store,
    args: ExecArgs,
    case_insensitive: bool,
    backend: &dyn crate::credential::Backend,
) -> Result<Outcome> {
    let (config, state, lock) = store.read_snapshot()?;
    drop(lock);
    let event = crate::audit::execution(&args, &config);
    crate::audit::record(store, event, || {
        let parsed = parse_args(args)?;
        let parent = selected_parent(&parsed, case_insensitive);
        let plan = build_plan(&config, &state, parent, &parsed, case_insensitive)?;
        preflight_secrets(&config, &plan)?;
        if parsed.dry_run {
            return Ok(Outcome::plain(render_dry_run(&plan, parsed.json)));
        }
        execute_plan(store, &config, &plan, backend)
    })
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
        project,
        agent,
        uses,
        require,
        dry_run,
        json,
        command,
    } = args;
    let profile = profile
        .as_deref()
        .map(|env| crate::scope::path(env, project.as_deref()))
        .transpose()?;
    let clean = clean || profile.is_some();
    for name in &uses {
        crate::secret::validate_alias(name)?;
    }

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
                "--set requires KEY=VALUE",
            ));
        };
        validate_key(key).map_err(|_| Error::coded("invalid_key", "invalid --set target"))?;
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
        agent,
        uses,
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

fn selected_parent(args: &ParsedArgs, case_insensitive: bool) -> BTreeMap<String, OsString> {
    let expanded = args
        .uses
        .iter()
        .flat_map(|key| [format!("{key}_USERNAME"), format!("{key}_PASSWORD")])
        .collect::<Vec<_>>();
    let selected = args
        .keep
        .iter()
        .flatten()
        .chain(&args.require)
        .chain(&args.prompts)
        .chain(args.secrets.iter().map(|(key, _)| key))
        .chain(&args.uses)
        .chain(&expanded);
    selected
        .filter_map(|key| {
            let value = std::env::var_os(key)?;
            Some((key_id(key, case_insensitive), value))
        })
        .collect()
}

fn build_plan(
    config: &Config,
    state: &State,
    parent: BTreeMap<String, OsString>,
    parsed: &ParsedArgs,
    case_insensitive: bool,
) -> Result<Plan> {
    let merged = parsed
        .profile
        .as_deref()
        .map(|name| crate::scope::layer(config, name))
        .transpose()?;
    let profile = merged.as_ref();
    let only_ids = parsed.only.as_ref().map(|keys| {
        keys.iter()
            .map(|key| key_id(key, case_insensitive))
            .collect::<BTreeSet<_>>()
    });
    let secret_aliases = config
        .secrets
        .keys()
        .map(|key| key_id(key, case_insensitive))
        .collect::<BTreeSet<_>>();

    let mut ordinary = BTreeMap::new();
    for (key, value) in &config.variables {
        let id = key_id(key, case_insensitive);
        if only_ids
            .as_ref()
            .map_or(!parsed.clean, |only| only.contains(&id))
        {
            ordinary.insert(
                id,
                OrdinaryEntry {
                    key: key.clone(),
                    value: Zeroizing::new(value.clone()),
                    origin: Origin::Config,
                },
            );
        }
    }
    if let Some(profile) = profile {
        for (key, value) in &profile.variables {
            let id = key_id(key, case_insensitive);
            ordinary.insert(
                id,
                OrdinaryEntry {
                    key: key.clone(),
                    value: Zeroizing::new(value.clone()),
                    origin: Origin::Profile,
                },
            );
        }
    }

    if let Some(keys) = &parsed.only {
        for key in keys {
            if !ordinary.contains_key(&key_id(key, case_insensitive)) {
                return Err(Error::coded(
                    "missing_required",
                    format!("ordinary variable {key} is not configured"),
                ));
            }
        }
    }
    let mut env_seen = BTreeSet::new();
    for (key, value) in &parsed.env {
        let id = key_id(key, case_insensitive);
        if !env_seen.insert(id.clone()) {
            return Err(duplicate_target(key));
        }
        ordinary.insert(
            id,
            OrdinaryEntry {
                key: key.clone(),
                value: Zeroizing::new(value.clone()),
                origin: Origin::EnvFlag,
            },
        );
    }

    for (id, entry) in &ordinary {
        if secret_aliases.contains(id) {
            return Err(Error::coded(
                "secret_conflict",
                format!("{} conflicts with a configured private secret", entry.key),
            ));
        }
    }

    let mut private = BTreeMap::new();
    let mut bind = |target: &str, kind| -> Result<()> {
        let id = key_id(target, case_insensitive);
        if private
            .insert(
                id,
                PrivateEntry {
                    key: target.to_owned(),
                    kind,
                },
            )
            .is_some()
        {
            return Err(duplicate_target(target));
        }
        Ok(())
    };
    for target in &parsed.uses {
        let source = profile
            .and_then(|p| crate::config::lookup(&p.secrets, target).map(|k| p.secrets[k].as_str()))
            .unwrap_or(target);
        let credential = crate::config::lookup(&config.secrets, source).ok_or_else(|| {
            Error::coded("secret_not_found", "private variable is not registered")
        })?;
        let kind = PrivateKind::ProfileSecret {
            credential: credential.to_owned(),
        };
        if config.secrets[credential].login {
            bind(
                &format!("{target}_USERNAME"),
                PrivateKind::LoginUser {
                    credential: credential.to_owned(),
                },
            )?;
            bind(&format!("{target}_PASSWORD"), kind)?;
        } else {
            bind(target, kind)?;
        }
    }
    for (target, credential) in &parsed.secrets {
        bind(
            target,
            PrivateKind::Secret {
                credential: credential.clone(),
            },
        )?;
    }
    for target in &parsed.prompts {
        bind(target, PrivateKind::Prompt)?;
    }
    for (id, entry) in &private {
        if secret_aliases.contains(id)
            && entry
                .kind
                .credential()
                .is_some_and(|name| key_id(name, case_insensitive) != *id)
        {
            return Err(Error::coded(
                "secret_conflict",
                "target is registered to another private variable",
            ));
        }
        if let Some(ordinary_entry) = ordinary.get(id) {
            return Err(Error::coded(
                "secret_conflict",
                format!(
                    "private target {} conflicts with ordinary variable {}",
                    entry.key, ordinary_entry.key
                ),
            ));
        }
    }

    let mut keep = BTreeMap::new();
    if let Some(keys) = &parsed.keep {
        for key in keys {
            if secret_aliases.contains(&key_id(key, case_insensitive)) {
                return Err(Error::coded(
                    "secret_conflict",
                    "cannot inherit a registered private name with --keep",
                ));
            }
            keep.entry(key_id(key, case_insensitive))
                .or_insert_with(|| key.clone());
        }
    }

    let mut cleared_inherited = BTreeSet::new();
    let mut removals = BTreeMap::new();
    if !parsed.clean {
        let managed = crate::config::managed_keys_for_platform(config, state, case_insensitive);
        for key in managed.iter().chain(config.secrets.keys()) {
            let id = key_id(key, case_insensitive);
            if !ordinary.contains_key(&id) {
                cleared_inherited.insert(id.clone());
                if !private.contains_key(&id) {
                    removals.insert(id, key.clone());
                }
            }
        }
    }

    for (id, entry) in &private {
        let inherited = if parsed.clean {
            keep.contains_key(id) && parent.contains_key(id)
        } else {
            parent.contains_key(id) && !cleared_inherited.contains(id)
        };
        if inherited {
            return Err(Error::coded(
                "secret_conflict",
                format!(
                    "private target {} conflicts with an inherited environment variable",
                    entry.key
                ),
            ));
        }
    }

    let mut present = BTreeSet::new();
    if parsed.clean {
        for id in keep.keys() {
            if parent.contains_key(id) {
                present.insert(id.clone());
            }
        }
    } else {
        present.extend(parent.keys().cloned());
        for id in &cleared_inherited {
            present.remove(id);
        }
    }
    present.extend(ordinary.keys().cloned());
    present.extend(private.keys().cloned());
    for key in &parsed.require {
        let id = key_id(key, case_insensitive);
        if !present.contains(&id) {
            if !parsed.clean
                && crate::config::lookup_for_platform(&config.shares, key, case_insensitive)
                    .is_some()
            {
                return Err(Error::coded(
                    "missing_required",
                    format!("{key} is session-shared. For exec, select it with --secret {key}"),
                ));
            }
            return Err(Error::coded(
                "missing_required",
                format!("required environment variable {key} is missing"),
            ));
        }
    }

    let filtered_shared = config
        .shares
        .keys()
        .filter(|key| removals.contains_key(&key_id(key, case_insensitive)))
        .cloned()
        .collect();
    Ok(Plan {
        command: parsed.command.clone(),
        clean: parsed.clean,
        profile: parsed.profile.clone(),
        agent: parsed.agent.clone(),
        ordinary,
        private,
        keep,
        removals,
        secret_aliases,
        filtered_shared,
        parent,
        stdin_from: parsed.stdin_from.clone(),
        required: parsed.require.clone(),
    })
}

fn preflight_secrets(config: &Config, plan: &Plan) -> Result<()> {
    let sources = plan
        .private
        .values()
        .filter_map(|e| e.kind.credential().map(String::from))
        .chain(plan.stdin_from.iter().cloned())
        .collect();
    crate::scope::authorize(
        config,
        plan.profile.as_deref(),
        plan.agent.as_deref(),
        &sources,
    )?;
    for entry in plan.private.values() {
        if let Some(credential) = entry.kind.credential() {
            crate::secret::require(config, credential)?;
        }
    }
    if let Some(source) = &plan.stdin_from {
        crate::secret::require(config, source)?;
    }
    Ok(())
}

fn execute_plan(
    store: &Store,
    config: &Config,
    plan: &Plan,
    backend: &dyn crate::credential::Backend,
) -> Result<Outcome> {
    let mut command = Command::new(&plan.command[0]);
    command.args(&plan.command[1..]);
    if plan.clean {
        command.env_clear();
        for (id, key) in &plan.keep {
            if plan.ordinary.contains_key(id) || plan.private.contains_key(id) {
                continue;
            }
            if let Some(parent) = plan.parent.get(id) {
                command.env(key, parent);
            }
        }
    } else {
        for key in plan.removals.values() {
            command.env_remove(key);
        }
    }
    for entry in plan.ordinary.values() {
        command.env(&entry.key, entry.value.as_str());
    }
    let mut values = BTreeMap::new();
    for source in plan
        .private
        .values()
        .filter_map(|entry| entry.kind.credential())
        .chain(plan.stdin_from.as_deref())
    {
        if let std::collections::btree_map::Entry::Vacant(slot) =
            values.entry(crate::config::normalized(source))
        {
            slot.insert(crate::secret::resolve(config, source, backend)?);
        }
    }
    for entry in plan.private.values() {
        if let Some(source) = entry.kind.credential() {
            let value = &values[&crate::config::normalized(source)];
            let field = if crate::secret::require(config, source)?.login {
                let (user, password) = crate::secret::split_login(value)?;
                if matches!(entry.kind, PrivateKind::LoginUser { .. }) {
                    user
                } else {
                    password
                }
            } else {
                value.as_str()
            };
            command.env(&entry.key, field);
        } else {
            let value = crate::secret::prompt(&entry.key)?;
            command.env(&entry.key, value.as_str());
        }
    }
    let stdin = plan
        .stdin_from
        .as_deref()
        .map(|source| -> Result<_> {
            let value = values
                .remove(&crate::config::normalized(source))
                .expect("resolved stdin source");
            if crate::secret::require(config, source)?.login {
                Ok(Zeroizing::new(
                    crate::secret::split_login(&value)?.1.to_owned(),
                ))
            } else {
                Ok(value)
            }
        })
        .transpose()?;
    drop(values);
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    let guard = if !plan.private.is_empty() || plan.stdin_from.is_some() {
        let (latest, _, guard) = store.read_snapshot()?;
        preflight_secrets(&latest, plan)?;
        if &latest != config {
            return Err(Error::coded(
                "binding_changed",
                "configuration changed before launch; review and retry",
            ));
        }
        guard
    } else {
        None
    };
    let mut child = command.spawn().map_err(|error| {
        Error::coded("exec_failed", format!("cannot start exec command: {error}"))
    })?;
    drop(guard);
    drop(command);
    let status = run_child(&mut child, stdin)?;
    Ok(Outcome::plain(String::new()).with_exit_code(exit_status_code(status)))
}

fn run_child(child: &mut Child, stdin: Option<Zeroizing<String>>) -> Result<ExitStatus> {
    let writer = if let Some(value) = stdin {
        let mut pipe = child.stdin.take().expect("piped stdin");
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .spawn(move || {
                let result = pipe.write_all(value.as_bytes());
                drop(pipe);
                let _ = sender.send(result);
            })
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::coded("exec_failed", "cannot start stdin writer"));
        }
        Some(receiver)
    } else {
        None
    };
    let status = child.wait().map_err(|error| {
        let _ = child.kill();
        let _ = child.wait();
        Error::coded(
            "exec_failed",
            format!("cannot wait for exec command: {error}"),
        )
    })?;
    if let Some(writer) = writer
        && let Err(error) = writer
            .recv_timeout(std::time::Duration::from_secs(1))
            .map_err(|_| Error::coded("exec_failed", "stdin delivery could not be confirmed"))?
        && (status.success() || error.kind() != std::io::ErrorKind::BrokenPipe)
    {
        return Err(Error::coded(
            "exec_failed",
            format!("cannot write exec standard input: {error}"),
        ));
    }
    Ok(status)
}

fn visible_removals(plan: &Plan) -> impl Iterator<Item = &String> {
    plan.removals
        .iter()
        .filter(|(id, _)| !plan.secret_aliases.contains(*id))
        .map(|(_, name)| name)
}

fn render_dry_run(plan: &Plan, json: bool) -> String {
    if json {
        return render_json(plan);
    }
    let mut output = String::from("Dry run: no changes made.\n");
    output.push_str(&format!("Program: {}\n", display_os(&plan.command[0])));
    if let Some(profile) = &plan.profile {
        output.push_str(&format!("Scope: {profile}\n"));
    }
    if plan.clean {
        output.push_str("Environment: clean\n");
    } else {
        output.push_str("Environment: inherit parent\n");
    }
    for (id, keep) in &plan.keep {
        if plan.ordinary.contains_key(id) || plan.private.contains_key(id) {
            continue;
        }
        if plan.parent.contains_key(id) {
            output.push_str(&format!("  inherit {keep}\n"));
        } else {
            output.push_str(&format!("  keep {keep} (not present)\n"));
        }
    }
    output.push_str("Registered credentials require explicit selection, including shared keys.\n");
    for key in &plan.filtered_shared {
        output.push_str(&format!("  filter {key} (session-shared, if inherited)\n"));
    }
    for key in visible_removals(plan) {
        output.push_str(&format!("  remove {key}\n"));
    }
    for entry in plan.ordinary.values() {
        let origin = match entry.origin {
            Origin::Config => "config",
            Origin::Profile => "scope",
            Origin::EnvFlag => "--set",
        };
        output.push_str(&format!("  set {} ({origin})\n", entry.key));
    }
    for entry in plan.private.values() {
        match &entry.kind {
            PrivateKind::LoginUser { .. } | PrivateKind::ProfileSecret { .. } => {
                output.push_str(&format!("  secret {} (use)\n", entry.key));
            }
            PrivateKind::Secret { .. } => {
                output.push_str(&format!("  secret {} (--secret)\n", entry.key));
            }
            PrivateKind::Prompt => {
                output.push_str(&format!("  prompt {} (--prompt)\n", entry.key));
            }
        }
    }
    if plan.stdin_from.is_some() {
        output.push_str("  stdin from secret\n");
    }
    for key in &plan.required {
        output.push_str(&format!("  require {key}\n"));
    }
    output
}

fn render_json(plan: &Plan) -> String {
    let mut environment = Vec::new();
    for (id, keep) in &plan.keep {
        if plan.ordinary.contains_key(id) || plan.private.contains_key(id) {
            continue;
        }
        let available = plan.parent.contains_key(id);
        environment.push(serde_json::json!({
            "action": if available { "inherit" } else { "keep" },
            "key": keep,
            "available": available,
        }));
    }
    for key in visible_removals(plan) {
        environment.push(serde_json::json!({
            "action": "remove",
            "key": key,
        }));
    }
    for entry in plan.ordinary.values() {
        let source = match entry.origin {
            Origin::Config => "config",
            Origin::Profile => "scope",
            Origin::EnvFlag => "--set",
        };
        environment.push(serde_json::json!({
            "action": "set",
            "key": entry.key,
            "source": source,
        }));
    }
    for entry in plan.private.values() {
        match &entry.kind {
            PrivateKind::LoginUser { .. } | PrivateKind::ProfileSecret { .. } => {
                environment.push(serde_json::json!({
                    "action": "secret",
                    "key": entry.key,
                    "source": "use",
                }))
            }
            PrivateKind::Secret { .. } => environment.push(serde_json::json!({
                "action": "secret",
                "key": entry.key,
                "source": "--secret",
            })),
            PrivateKind::Prompt => environment.push(serde_json::json!({
                "action": "prompt",
                "key": entry.key,
                "source": "--prompt",
            })),
        }
    }
    let output = serde_json::json!({
        "schema": 1,
        "dry_run": true,
        "ok": true,
        "clean": plan.clean,
        "inherit_registered_credentials": false,
        "filtered_shared": plan.filtered_shared,
        "scope": plan.profile, "declared_agent":plan.agent,
        "program": display_os(&plan.command[0]),
        "environment": environment,
        "stdin_from": plan.stdin_from.is_some(),
        "required": plan.required,
    });
    format!("{output}\n")
}

fn display_os(value: &OsString) -> String {
    let mut output = String::new();
    for character in value.to_string_lossy().chars() {
        if character.is_control() {
            output.extend(character.escape_default());
        } else {
            output.push(character);
        }
    }
    output
}

fn key_id(key: &str, case_insensitive: bool) -> String {
    if case_insensitive {
        key.to_ascii_uppercase()
    } else {
        key.to_owned()
    }
}

fn duplicate_target(key: &str) -> Error {
    Error::coded("duplicate_target", format!("duplicate exec target: {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Profile, Secret};

    fn args(command: &[&str]) -> ExecArgs {
        ExecArgs {
            command: command.iter().copied().map(OsString::from).collect(),
            ..ExecArgs::default()
        }
    }

    fn parent(entries: &[(&str, &str)], case_insensitive: bool) -> BTreeMap<String, OsString> {
        entries
            .iter()
            .map(|&(key, value)| (key_id(key, case_insensitive), OsString::from(value)))
            .collect()
    }

    fn parsed(args: ExecArgs) -> ParsedArgs {
        parse_args(args).unwrap()
    }

    fn plan_for(
        config: &Config,
        state: &State,
        parent_env: BTreeMap<String, OsString>,
        args: ExecArgs,
        case_insensitive: bool,
    ) -> Result<Plan> {
        let parsed = parse_args(args)?;
        build_plan(config, state, parent_env, &parsed, case_insensitive)
    }

    fn secret(source: &str) -> Secret {
        Secret {
            source: source.to_owned(),
            login: false,
            manual: false,
            environment: None,
            note: None,
            expires: None,
            rotate_on: None,
        }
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

    #[test]
    fn default_plan_applies_ordinary_variables_and_removes_stale_and_aliases() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "fixture-editor".to_owned());
        config.secrets.insert(
            "SECRET_ALIAS".to_owned(),
            secret("op://fixture-vault/fixture-item/fixture-field"),
        );
        let mut state = State::default();
        state.managed_keys.insert("STALE".to_owned());

        let plan = plan_for(
            &config,
            &state,
            parent(
                &[
                    ("EDITOR", "old-editor"),
                    ("STALE", "old-stale"),
                    ("SECRET_ALIAS", "old-secret-alias"),
                    ("UNMANAGED", "keep-me"),
                ],
                false,
            ),
            args(&["echo"]),
            false,
        )
        .unwrap();

        assert_eq!(plan.ordinary.len(), 1);
        assert_eq!(plan.ordinary["EDITOR"].value.as_str(), "fixture-editor");
        assert_eq!(plan.removals["STALE"], "STALE");
        assert_eq!(plan.removals["SECRET_ALIAS"], "SECRET_ALIAS");
        assert!(!plan.removals.contains_key("EDITOR"));
        assert!(!plan.removals.contains_key("UNMANAGED"));
    }

    #[test]
    fn only_plan_filters_ordinary_variables_and_clears_unselected_managed_keys() {
        let mut config = Config::default();
        config.variables.insert("FIRST".to_owned(), "1".to_owned());
        config.variables.insert("SECOND".to_owned(), "2".to_owned());
        let mut state = State::default();
        state.managed_keys.insert("OLD".to_owned());

        let mut raw = args(&["echo"]);
        raw.only = Some("FIRST".to_owned());
        let plan = plan_for(
            &config,
            &state,
            parent(&[("SECOND", "inherited")], false),
            raw,
            false,
        )
        .unwrap();

        assert!(plan.ordinary.contains_key("FIRST"));
        assert!(!plan.ordinary.contains_key("SECOND"));
        assert_eq!(plan.removals["SECOND"], "SECOND");
        assert_eq!(plan.removals["OLD"], "OLD");
    }

    #[test]
    fn clean_plan_keeps_only_requested_inherited_selected_profile_and_explicit_values() {
        let mut config = Config::default();
        config
            .variables
            .insert("BASE".to_owned(), "base-value".to_owned());
        config
            .variables
            .insert("SELECTED".to_owned(), "selected-value".to_owned());
        let mut profile = Profile::default();
        profile
            .variables
            .insert("PROFILE_ONLY".to_owned(), "profile-value".to_owned());
        profile
            .variables
            .insert("SELECTED".to_owned(), "profile-override".to_owned());
        config.profiles.insert("dev".to_owned(), profile);

        let mut raw = args(&["echo"]);
        raw.clean = true;
        raw.only = Some("SELECTED".to_owned());
        raw.keep = Some("KEEP_ME".to_owned());
        raw.profile = Some("dev".to_owned());
        raw.env = vec!["EXPLICIT=explicit-value".to_owned()];
        let plan = plan_for(
            &config,
            &State::default(),
            parent(
                &[
                    ("KEEP_ME", "kept-value"),
                    ("OTHER", "dropped-value"),
                    ("SELECTED", "inherited"),
                ],
                false,
            ),
            raw,
            false,
        )
        .unwrap();

        assert_eq!(plan.ordinary.len(), 3);
        assert_eq!(plan.ordinary["SELECTED"].value.as_str(), "profile-override");
        assert_eq!(
            plan.ordinary["PROFILE_ONLY"].value.as_str(),
            "profile-value"
        );
        assert_eq!(plan.ordinary["EXPLICIT"].value.as_str(), "explicit-value");
        assert!(!plan.ordinary.contains_key("BASE"));
        assert!(plan.removals.is_empty());
        assert!(plan.keep.contains_key("KEEP_ME"));

        let text = render_dry_run(&plan, false);
        assert!(text.contains("SELECTED"));
        assert!(text.contains("PROFILE_ONLY"));
        assert!(text.contains("inherit KEEP_ME"));
        assert!(!text.contains("base-value"));
        assert!(!text.contains("selected-value"));
        assert!(!text.contains("profile-value"));
        assert!(!text.contains("profile-override"));
        assert!(!text.contains("explicit-value"));
        assert!(!text.contains("kept-value"));

        let json = render_dry_run(&plan, true);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["schema"], 1);
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["clean"], true);
        for forbidden in [
            "base-value",
            "selected-value",
            "profile-value",
            "profile-override",
            "explicit-value",
            "kept-value",
        ] {
            assert!(!json.contains(forbidden));
            assert!(!text.contains(forbidden));
        }
    }

    #[test]
    fn rejects_duplicate_private_and_ordinary_conflicts_case_insensitively() {
        let mut config = Config::default();
        config
            .variables
            .insert("API_TOKEN".to_owned(), "plain".to_owned());

        let mut raw = args(&["echo"]);
        raw.secret = vec!["API_TOKEN=CREDENTIAL".to_owned()];
        let error = plan_for(&config, &State::default(), parent(&[], true), raw, true).unwrap_err();
        assert_eq!(error.code(), "secret_conflict");

        let mut raw = args(&["echo"]);
        raw.secret = vec!["TOKEN=CREDENTIAL".to_owned()];
        raw.prompt = vec!["token".to_owned()];
        let error = plan_for(
            &Config::default(),
            &State::default(),
            parent(&[], true),
            raw,
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "duplicate_target");

        let mut raw = args(&["echo"]);
        raw.prompt = vec!["api_token".to_owned()];
        let error = plan_for(
            &Config::default(),
            &State::default(),
            parent(&[("API_TOKEN", "inherited")], true),
            raw,
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "secret_conflict");
    }

    #[test]
    fn private_binding_may_replace_cleared_private_alias_without_leaking_plain_conflict() {
        let mut config = Config::default();
        config.secrets.insert(
            "API_TOKEN".to_owned(),
            secret("op://fixture-vault/fixture-item/fixture-field"),
        );

        let mut raw = args(&["echo"]);
        raw.secret = vec!["API_TOKEN".to_owned()];
        let plan = plan_for(
            &config,
            &State::default(),
            parent(&[("API_TOKEN", "inherited")], false),
            raw,
            false,
        )
        .unwrap();
        assert!(plan.private.contains_key("API_TOKEN"));
        assert!(!plan.removals.contains_key("API_TOKEN"));

        let mut raw = args(&["echo"]);
        raw.env = vec!["API_TOKEN=plain".to_owned()];
        let error =
            plan_for(&config, &State::default(), parent(&[], false), raw, false).unwrap_err();
        assert_eq!(error.code(), "secret_conflict");
    }

    #[test]
    fn explicit_env_overrides_inherited_and_config_but_duplicate_env_is_rejected() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "config".to_owned());
        let mut raw = args(&["echo"]);
        raw.env = vec!["EDITOR=explicit".to_owned()];
        let plan = plan_for(
            &config,
            &State::default(),
            parent(&[("EDITOR", "inherited")], false),
            raw,
            false,
        )
        .unwrap();
        assert_eq!(plan.ordinary["EDITOR"].value.as_str(), "explicit");
        assert_eq!(plan.ordinary["EDITOR"].origin, Origin::EnvFlag);

        let mut raw = args(&["echo"]);
        raw.env = vec!["EDITOR=one".to_owned(), "EDITOR=two".to_owned()];
        let error = plan_for(
            &Config::default(),
            &State::default(),
            parent(&[], false),
            raw,
            false,
        )
        .unwrap_err();
        assert_eq!(error.code(), "duplicate_target");
    }

    #[test]
    fn profile_variables_override_ordinary_and_profile_secret_targets_are_checked() {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "vim".to_owned());
        config.secrets.insert(
            "PROD_TOKEN".to_owned(),
            secret("op://fixture-vault/fixture-item/fixture-field"),
        );
        let mut profile = Profile::default();
        profile
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        profile
            .secrets
            .insert("API_TOKEN".to_owned(), "PROD_TOKEN".to_owned());
        config.profiles.insert("dev".to_owned(), profile);

        let mut raw = args(&["echo"]);
        raw.profile = Some("dev".to_owned());
        raw.uses.push("API_TOKEN".to_owned());
        let plan = plan_for(&config, &State::default(), parent(&[], false), raw, false).unwrap();
        assert_eq!(plan.ordinary["EDITOR"].value.as_str(), "nvim");
        assert!(plan.private.contains_key("API_TOKEN"));
        assert_eq!(
            plan.private["API_TOKEN"].kind.credential(),
            Some("PROD_TOKEN")
        );

        for forbidden in ["vim", "nvim", "PROD_TOKEN", "op://fixture-vault"] {
            assert!(!render_dry_run(&plan, false).contains(forbidden));
        }

        let mut raw = args(&["echo"]);
        raw.profile = Some("dev".to_owned());
        raw.uses.push("API_TOKEN".to_owned());
        raw.secret = vec!["API_TOKEN=OTHER".to_owned()];
        let error =
            plan_for(&config, &State::default(), parent(&[], false), raw, false).unwrap_err();
        assert_eq!(error.code(), "duplicate_target");

        let mut raw = args(&["echo"]);
        raw.profile = Some("missing".to_owned());
        let error =
            plan_for(&config, &State::default(), parent(&[], false), raw, false).unwrap_err();
        assert_eq!(error.code(), "profile_not_found");
    }

    #[test]
    fn require_checks_effective_presence_including_empty_and_clean_modes() {
        let mut config = Config::default();
        config.variables.insert("EMPTY".to_owned(), String::new());

        let mut raw = args(&["echo"]);
        raw.require = Some("EMPTY".to_owned());
        plan_for(&config, &State::default(), parent(&[], false), raw, false).unwrap();

        let mut raw = args(&["echo"]);
        raw.require = Some("HOME,MISSING".to_owned());
        let error = plan_for(
            &Config::default(),
            &State::default(),
            parent(&[("HOME", "/home/fixture")], false),
            raw,
            false,
        )
        .unwrap_err();
        assert_eq!(error.code(), "missing_required");
        assert!(error.to_string().contains("MISSING"));

        let mut raw = args(&["echo"]);
        raw.clean = true;
        raw.require = Some("HOME".to_owned());
        let error = plan_for(
            &Config::default(),
            &State::default(),
            parent(&[("HOME", "/home/fixture")], false),
            raw,
            false,
        )
        .unwrap_err();
        assert_eq!(error.code(), "missing_required");

        let mut raw = args(&["echo"]);
        raw.clean = true;
        raw.keep = Some("HOME".to_owned());
        raw.require = Some("HOME".to_owned());
        plan_for(
            &Config::default(),
            &State::default(),
            parent(&[("HOME", "/home/fixture")], false),
            raw,
            false,
        )
        .unwrap();
    }

    #[test]
    fn preflight_reports_unregistered_secret_without_reading_credentials() {
        let mut raw = args(&["echo"]);
        raw.secret = vec!["UNREGISTERED".to_owned()];
        let parsed = parsed(raw);
        let plan = build_plan(
            &Config::default(),
            &State::default(),
            parent(&[], false),
            &parsed,
            false,
        )
        .unwrap();
        let error = preflight_secrets(&Config::default(), &plan).unwrap_err();
        assert!(error.to_string().contains("not registered"));
    }

    #[test]
    fn dry_run_never_starts_commands_or_creates_the_store_or_prompts() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("absent");
        let store = Store::new(crate::config::Paths::from_root(&root));
        let mut raw = args(&["never-run-fixture-command"]);
        raw.dry_run = true;
        raw.json = true;
        raw.env = vec!["PLAIN=plain-fixture-value".to_owned()];
        raw.prompt = vec!["ONE_TIME".to_owned()];
        let outcome = run(&store, raw, false).unwrap();
        assert!(!root.exists());
        let value: serde_json::Value = serde_json::from_str(&outcome.message).unwrap();
        assert_eq!(value["schema"], 1);
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["environment"][0]["key"], "PLAIN");
        assert!(!outcome.message.contains("plain-fixture-value"));
        assert!(outcome.message.contains("ONE_TIME"));
    }

    #[test]
    fn unregistered_secret_blocks_execution_and_records_denial() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("absent");
        let store = Store::new(crate::config::Paths::from_root(&root));
        let mut raw = args(&["never-run-fixture-command"]);
        raw.secret = vec!["UNREGISTERED".to_owned()];
        let error = run(&store, raw, false).unwrap_err();
        assert!(error.to_string().contains("not registered"));
        assert!(!root.join("config.toml").exists());
        assert!(
            std::fs::read_to_string(root.join("audit.jsonl"))
                .unwrap()
                .contains("secret_not_found")
        );
    }

    #[cfg(unix)]
    #[test]
    fn exec_applies_managed_values_and_preserves_exit_status() {
        let directory = tempfile::tempdir().unwrap();
        let output_path = directory.path().join("child-output");
        let store = Store::new(crate::config::Paths::from_root(
            directory.path().join("store"),
        ));
        let mut config = Config::default();
        config.variables.insert(
            "ENVUP_EXEC_UNIT_VALUE".to_owned(),
            "fixture-value".to_owned(),
        );
        store.save_config(&config).unwrap();

        let script = "printf '%s' \"$ENVUP_EXEC_UNIT_VALUE\" > \"$1\"; exit 7";
        let raw = args(&["/bin/sh", "-c", script, "sh", output_path.to_str().unwrap()]);
        let outcome = run(&store, raw, false).unwrap();
        assert_eq!(outcome.message, "");
        assert_eq!(outcome.exit_code, Some(7));
        assert_eq!(
            std::fs::read_to_string(output_path).unwrap(),
            "fixture-value"
        );
    }

    #[cfg(unix)]
    #[test]
    fn clean_exec_removes_inherited_variables_and_keeps_explicit_ones() {
        let directory = tempfile::tempdir().unwrap();
        let output_path = directory.path().join("clean-output");
        let store = Store::new(crate::config::Paths::from_root(
            directory.path().join("store"),
        ));
        store.save_config(&Config::default()).unwrap();

        let script = "printf '%s|%s' \"$ENVUP_CLEAN_UNIT\" \"${HOME-unset}\" > \"$1\"";
        let mut raw = args(&["/bin/sh", "-c", script, "sh", output_path.to_str().unwrap()]);
        raw.clean = true;
        raw.env = vec!["ENVUP_CLEAN_UNIT=clean-fixture".to_owned()];
        let outcome = run(&store, raw, false).unwrap();
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(
            std::fs::read_to_string(output_path).unwrap(),
            "clean-fixture|unset"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stdin_writer_streams_exact_bytes_and_reclaims_the_child() {
        let directory = tempfile::tempdir().unwrap();
        let output_path = directory.path().join("stdin-output");
        let script = "cat > \"$1\"";
        let mut child = Command::new("/bin/sh")
            .args(["-c", script, "sh", output_path.to_str().unwrap()])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let value = Zeroizing::new("first line\nsecond\tline".to_owned());
        let status = run_child(&mut child, Some(value)).unwrap();
        assert!(status.success());
        assert_eq!(
            std::fs::read(output_path).unwrap(),
            b"first line\nsecond\tline".to_vec()
        );
    }

    #[cfg(unix)]
    #[test]
    fn stdin_writer_handles_early_child_exit_without_hanging_or_failing() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 9"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let value = Zeroizing::new("fixture".repeat(200_000));
        let status = run_child(&mut child, Some(value)).unwrap();
        assert_eq!(status.code(), Some(9));
    }

    #[cfg(unix)]
    #[test]
    fn incomplete_stdin_is_reported_even_if_the_child_succeeds() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let value = Zeroizing::new("fixture".repeat(200_000));
        let error = run_child(&mut child, Some(value)).unwrap_err();
        assert_eq!(error.code(), "exec_failed");
        assert!(!error.to_string().contains("fixture"));
    }

    #[test]
    fn exit_status_code_is_reused_for_exec_outcome() {
        let status = if cfg!(windows) {
            Command::new("cmd").args(["/C", "exit 5"]).status().unwrap()
        } else {
            Command::new("/bin/sh")
                .args(["-c", "exit 5"])
                .status()
                .unwrap()
        };
        let outcome = Outcome::plain(String::new()).with_exit_code(exit_status_code(status));
        assert_eq!(outcome.exit_code, Some(5));
    }
}
