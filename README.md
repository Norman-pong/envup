# envup

Manage local environment variables and credentials from one CLI, for people and trusted agents. Use `envup set EDITOR nvim` without creating a project, or select a shared environment and pass specific credentials to one command. No envup server or cloud account is required.

envup applies global ordinary variables from `config.toml` to:

| Platform | Immediate user session | Login persistence |
| --- | --- | --- |
| macOS | `launchctl setenv` / `unsetenv` | User LaunchAgent |
| Linux | `systemctl --user set-environment` / `unset-environment` | `environment.d` |
| Windows | `HKCU\Environment` and a settings-change broadcast | Windows user registry |

Fish, Bash, Zsh, and PowerShell integrations update the current shell after successful changes. Ordinary processes that are already running do not automatically pick up new values; start a new process from an updated shell or user session.

## Installation

Install from Homebrew:

```sh
brew install norman-pong/tap/envup
```

Install from crates.io:

```sh
cargo install envup
```

From this source repository:

```sh
cargo install --path .
```

Rust `1.100.1` or a newer stable release is required.

This source tree targets **1.0.0 (release candidate, unpublished)**. Verify `envup --version` before using these examples. Package managers and the public skill may still target an earlier release. Use a matching binary and restart integrated shells after upgrading. The `profile` command becomes `env`, `exec --env` selects an environment, and one-command overrides use `--set KEY=VALUE`. Review imports and take a backup before switching versions. Avoid mixing binaries against the same directory.

## Agent Skill

External agents can install the envup skill through the open Agent Skills ecosystem. The Skills CLI requires Node.js 22.20 or newer.

```sh
npx skills add Norman-pong/envup --list
npx skills add Norman-pong/envup --skill envup
```

The agent or user chooses the installation target and scope. Installing the skill writes instructions only. It does not install the binary or run setup.

## Setup

For persistent shell and user-session synchronization, run:

```sh
envup setup
```

The setup command detects your shell from `$SHELL`, installs the shell integration, and performs the first platform synchronization. On Windows without `$SHELL`, it defaults to PowerShell. To select a shell explicitly:

```sh
envup setup --shell fish
envup setup --shell bash
envup setup --shell zsh
envup setup --shell powershell
```

Use `envup setup --dry-run` to inspect the selected startup file and platform action without creating or modifying anything. Private storage and one-off `exec` commands work without setup.

| Shell | Startup integration |
| --- | --- |
| Fish | `$XDG_CONFIG_HOME/fish/conf.d/envup.fish`, or `~/.config/fish/conf.d/envup.fish` |
| Bash | `~/.bashrc` and the available login startup file: `.bash_profile`, `.bash_login`, or `.profile` |
| Zsh | `$ZDOTDIR/.zshrc`, or `~/.zshrc` |
| PowerShell | The current-user PowerShell profile |

Setup preserves existing startup contents, does not duplicate an existing integration, and uses atomic file replacement. Existing symbolic links are preserved. Unrecognized Fish integration files or damaged envup marker blocks are left unchanged and reported as errors.

The shell integration registers dynamic Tab completion powered by `clap_complete`. Candidates come from the same Clap command definition used for parsing. Hidden `init` and internal protocol commands are not offered as candidates.

- `status` completes global, scoped and credential names, including binding targets.
- `get`, `unset`, and `secret migrate` complete ordinary variable names.
- `secret status`, `secret unset`, `exec --secret`, and `exec --stdin-from` complete registered secret names.

Completion reads names from `config.toml` without fetching credentials or displaying values, notes, or references. In Windows PowerShell 5.1, press Tab directly after a subcommand to list its options; an already-typed `-` is handled by PowerShell's own parameter-name completion before the custom completer runs.

Restart your terminal after setup. A child process cannot update the environment of an already-running parent shell. Setup checks whether the current executable directory is present in `PATH` and prints a warning if it needs to be added.

### Advanced shell initialization

`envup init SHELL` remains available for custom startup layouts, temporary shells, and users who prefer to manage startup files themselves. It only prints integration code and does not modify files. It is hidden from the main command help because it is not part of the normal installation flow.

Fish:

```fish
envup init fish | source
```

Bash:

```bash
eval "$(envup init bash)"
```

Zsh:

```zsh
eval "$(envup init zsh)"
```

PowerShell:

```powershell
Invoke-Expression (envup init powershell | Out-String)
```

The integration delegates changes to the binary, checks its exit status, safely applies quoted variable operations, and propagates shell evaluation failures. Directly invoking the binary still updates the persistent config and operating-system session, but a child process cannot update its parent shell without this integration.

## Commands

```bash
envup setup
envup set EDITOR nvim
envup set EDITOR --note "Default editor"
envup set EMPTY ""
envup get EDITOR
envup status
envup status EDITOR --json
envup list
envup list --issues --fail-on-issues
envup version
envup unset EMPTY
envup sync --dry-run --json
envup sync
```

### Inspect resources without values

Run `envup status` for an overview, or `envup status API_TOKEN --json` to find a name across scopes. Each row describes a definition. A configured credential can be private, with no copy in the current process or user session. Use `secret status KEY` to check its availability separately.

| Scope | Expected observation |
| --- | --- |
| Global variable | `ok` when the observed value matches configuration |
| Private credential | `cleared` when no same-name copy is present. A leftover copy is `stale` |
| Shared credential | `present` records presence only. A process copy differing from the session shows `different` |
| Environment or project | `n/a` for process and session. Values and bindings apply on demand |

In schema 1, match rows in `variables` by `key` and `scope` together. A null scope identifies the unscoped entry. Each scoped row names its defining environment or project and any mapped credential alias in `binding`. Inherited definitions are listed once at their source. `storage` identifies config, native storage or an external provider. `delivery` is `global`, `private`, `shared`, `scoped` or `unmanaged`. Check `pending` for outstanding session management, `recovery_pending` for interrupted synchronization and `credential_cleanup_pending` for credential cleanup. An observed mismatch alone does not prove a write was interrupted.

### Private credentials

`set`, `set --stdin`, and `set --env dev` store **plaintext**. `[sensitive]` controls display only. Store a reusable private credential with the following commands.

```sh
envup secret set API_TOKEN --confirm --rotate-after 90
envup secret list
envup secret status API_TOKEN
```

`secret set` hides terminal input. `envup secret set API_TOKEN --generate` stores a random 24-character value without printing it. This also works for a login with `--username`. `--confirm` asks twice. For a protected pipe use `secret set API_TOKEN --stdin` alone; it removes one final LF or CRLF. Never put the value in an argument, a note, a reference, or shell history. Private values must be nonempty UTF-8 without NUL.

New credentials stay private by default. Rotating an explicitly shared credential also updates the session. `get --reveal` only works for ordinary variables.

Read `STATUS` and `REMINDER` separately:

- `secret list` works offline, so `STATUS` is `unchecked`. `secret status API_TOKEN` checks metadata for that name. For a local credential, `available` means the system store found the entry without reading the password.
- `REMINDER` tracks expiration and rotation. `ok` means no reminder is due. A dash in `EXPIRES` or `ROTATE_ON` means that date is unset.

Both commands support `--json` for scripts and omit values, notes, and reference paths.

envup writes and verifies a new entry in macOS Keychain, Linux Secret Service, or Windows Credential Manager before saving its reference. An unavailable store stops the operation. The config stores references, policy, dates and optional non-secret notes. To rotate, repeat `secret set` with the desired metadata. `--expires YYYY-MM-DD` blocks use from that UTC date; `--rotate-after DAYS` sets a reminder.

For a credential already managed elsewhere, link a **read-only** `op://vault/item/field` (1Password) or `bw://UUID` (Bitwarden item password). For example:

```sh
envup secret link BUILD_TOKEN op://work/build/token
envup exec --secret BUILD_TOKEN -- program
envup secret unset BUILD_TOKEN
```

Linking does not verify access. Keep a trusted, authenticated `op` or `bw` executable on an absolute `PATH` entry. Explicit use, display or copy can run the provider. Its raw output is preserved, including newlines. `secret unset` removes a local credential or unlinks an external one, leaving the provider's item intact. Remove any mappings with `envup env unset ENV/PROJECT TARGET` first.

For an existing ordinary key, review `envup secret migrate API_TOKEN --dry-run`, then run `envup secret migrate API_TOKEN` in an integrated shell. It verifies storage before removing the ordinary value, note and display policy and clearing the managed session. Run `envup sync` in the integrated shell if session cleanup is pending. Rotate the original credential: history, backups and running processes can retain the old value. If credential deletion was interrupted, restore store access, run `envup secret cleanup` and check `envup secret list --json` for `cleanup_pending: false`. Uninstall preserves live bindings and requires pending credential cleanup to finish first.

For human access, `envup secret get API_TOKEN` and `envup secret copy API_TOKEN` require an interactive terminal and retyping the name. This confirms intent without authenticating identity. For logins, add `--username` to select the username. Screen capture and clipboard history can retain data. Clear them yourself. Display rejects control characters. Use `secret set KEY --manual` for a credential that must never go through `exec`. Manual credentials are included in explicit encrypted backups.

### Optional sharing with an entire user session

Use this only when several trusted programs must start normally and read the same variable. For one command prefer `exec --secret`. Project grants cannot restrict what other programs read from the user session. Agents, child processes, debugging tools, shell tracing and environment dumps can expose a shared value. Never share a credential that needs isolation.

```sh
envup secret share API_TOKEN --dry-run
envup secret share API_TOKEN
envup status API_TOKEN
envup secret status API_TOKEN
```

In an integrated terminal, confirm by retyping **the key name**. Only unrestricted, non-expiring native values qualify. Logins, manual credentials, external references and environment-limited credentials stay private. The system credential store remains the source. Session sharing carries platform-specific risks.

| Platform | Exposure and recovery |
| --- | --- |
| macOS | The value appears briefly in `launchctl setenv` arguments and is readable from the user session. The LaunchAgent restores it at login. |
| Linux | The systemd user manager exposes shared values to environment queries. The user service restores them at manager startup. Shared values stay out of `environment.d` and the service file. |
| Windows | A second confirmation requires typing `REGISTRY`. This creates a **persistent plaintext copy** in `HKCU\Environment`, including across sign-outs. A broadcast cannot force applications to refresh. |

The integrated shell, sync and login restore may read expressly shared credentials. Unlock the system store and run `envup sync` if recovery fails. `present` in status means observed, without comparing against the credential store. Sync verifies the session by reading it back. Start applications normally after sharing. A new CLI or desktop application can inherit the value from an updated parent or session.

Rotate with `envup secret set API_TOKEN --confirm`. Withdraw sharing with `envup secret unshare API_TOKEN` to retain the credential, or delete it with `envup secret unset API_TOKEN`. Restart existing consumers, including background services. Closing a client window may leave its server running. Revoke old tokens at the provider if necessary. Sharing permissions stay local. Unshare before replacing a shared entry from a backup.

### Advanced use for a single command

Use `envup exec` for an explicit handoff to a trusted program or a project. Even when the parent has `API_TOKEN` through session sharing, `envup exec -- program` filters that registered name. Selecting it explicitly fetches the credential from its store. Other unregistered environment variables can still be inherited.

```sh
envup exec --dry-run --json -- program
envup exec --secret API_TOKEN -- program
envup exec --secret TOKEN=API_TOKEN -- program
envup exec --stdin-from API_TOKEN -- program
envup exec --prompt ONE_TIME_TOKEN -- program
```

The preview reports `inherit_registered_credentials: false`. In parent-inheriting mode, `filtered_shared` lists the shared names that would be removed if present. With a renamed target, the original name remains filtered. Clean and project previews omit unrelated credential names. `--keep` cannot bypass this rule. These guarantees apply to the initial child environment. A program can still read the user session independently.

### Shared environments and projects

```sh
envup set MODE development --env dev
envup set PORT 4100 --env dev --project A
envup get MODE --env dev --project A
envup list --env dev --project A
envup env show dev/A --json
envup exec --env dev --project A --keep PATH --set PORT=4200 -- ./start
envup unset PORT --env dev --project A
```

Scoped `set` creates the selected scope. Project values override the shared environment. Removing a local override exposes the inherited value again. Scoped changes never sync to your shell or user session. `env list` lists defined scopes, `env show` and `diff dev dev/A` inspect local definitions without values. Use `env create` for empty scopes and `env delete` to remove a single definition. Nothing switches automatically on directory changes.

Selecting `--env` starts the child with a clean environment. Use `--keep PATH,HOME` for specific inherited names, `--only EDITOR` to add selected global variables and `--set KEY=VALUE` for final ordinary overrides. Without a scope, `exec` inherits the parent and applies global variables unless you request `--clean`. `--require KEY,OTHER` checks final names. Use trusted programs and review their environment, including executable search paths.

### Shared logins and dedicated tokens

```sh
envup secret set TEST_ACCOUNT --username test-user --env dev --confirm
envup secret set A_TOKEN --env dev --confirm
envup secret set B_TOKEN --env dev --confirm
envup env bind dev/A API_KEY A_TOKEN
envup env bind dev/B API_KEY B_TOKEN
envup grant TEST_ACCOUNT --env dev --project A --agent alice
envup grant TEST_ACCOUNT --env dev --project B --agent bob
envup grant A_TOKEN --env dev --project A --agent alice
envup grant B_TOKEN --env dev --project B --agent bob
envup grants --json
envup exec --env dev --project A --agent alice --use TEST_ACCOUNT --dry-run --json -- ./init-test-user
envup exec --env dev --project A --agent alice --use API_KEY -- ./run-tests
envup revoke TEST_ACCOUNT --env dev --project A --agent alice
```

Resource names are unique within one store. A login keeps the supplied username and hidden password together in the system store. The username argument may appear in shell history. Choose a non-sensitive username. For a login, `--use TEST_ACCOUNT` supplies `TEST_ACCOUNT_USERNAME` and `TEST_ACCOUNT_PASSWORD`. Direct `--secret` and `--stdin-from` select the password. The project handles account creation and login. Remove `--dry-run --json` to run the reviewed command.

A binding maps a target name to a resource. Selecting a scope alone never fetches credentials. Repeat `--use` to request specific targets. It checks project mappings first, then environment mappings, then registered names. Direct `--secret` and `--stdin-from` use registered names. All three respect environment limits, manual policy, expiry and declared-agent grants. Revocation affects future requests. Restart or reauthenticate existing consumers separately.

`--agent` declares a local label and requires an explicit environment, project and a grant for each credential. It cannot prove who invoked the CLI. An invocation without the label uses the local operator path. Anyone with the same OS account may change config, omit the label or access the underlying store. Use this workflow to reduce mistakes between trusted projects. The child can retain or forward values.

For a staged password change, create a second resource such as `TEST_ACCOUNT_V2` and keep the first until both projects verify login. Use a neutral target such as `ACCOUNT` with `envup env bind dev/A ACCOUNT TEST_ACCOUNT_V2` and grant the new resource explicitly. Switch B separately. If B fails, check the project’s actual account state before retrying or rebinding to the first resource. Rebinding does not change the project’s password. Reusing the same resource name with `secret set` rotates it immediately for all future requests.

### Activity and checks

```sh
envup audit --since 7d --limit 40
envup audit --agent alice --resource A_TOKEN --action exec --json
envup audit --issues --json
```

`audit.jsonl` records local CLI requests and outcomes for ordinary set/get/unset/list, changes to definitions and grants, credential operations, actual imports/exports, synchronization and child execution. It omits values, command arguments, reference paths and passphrases. A grant's target and the caller's declared label are separate fields. A start without a result leaves the outcome unknown. Interrupted writes are preserved. Queries warn about unreadable records, report their count in `damaged_records` and return the remaining history. An emitted shell update does not prove the parent applied it. The log is editable locally and cannot observe outside reads or subsequent use. Previews and value-free diagnostics such as `status` and `secret list` do not append events.

### Global synchronization and diagnostics

- `check EDITOR --secret API_TOKEN --env dev --json` checks configured names and credential metadata. Exit 3 means a requirement is missing, expired or unconfirmed. External access remains `unknown` when the CLI is present; the check does not run it.
- `audit --issues --json --fail-on-issues` reports active session shares, possible plaintext credentials, expiration and rotation reminders, and pending cleanup. With this flag findings return 3. Heuristics can miss secrets.
- `sync --dry-run --json` lists the names to set or remove and the planned integration work. It makes no changes and cannot confirm that a platform operation will succeed.
- `setup` installs shell integration and performs the initial platform synchronization; `--dry-run` only previews the changes.
- `set` writes the desired value and applies it to the current platform session. `--note TEXT` attaches a user note without changing value masking. Updating a value without `--note` preserves its note. `set KEY --note TEXT` changes only the note of an existing managed key, and `--note=` clears it, including through Windows PowerShell 5.1 argument passing. Notes contain no control characters.
- `unset` is idempotent and removes the variable, its display override, and its note from the config, shell, and platform session.
- `get KEY` reads the authoritative config. Sensitive values remain masked, empty values display as `<empty>`, and missing keys fail. `--reveal` prints the exact value without escaping or a trailing newline; `--json` returns a versioned structured result and remains masked unless `--reveal` is also explicit.
- `status [KEY]` reports value-free configuration, current-process, platform-session, integration, pending, and recovery state. It never prints values or notes and does not create config, state, directories, or lock files. `--json` emits a versioned structured result; an unmanaged key is reported as absent rather than failing like `get`. When `KEY` is present, `issues` covers that key plus global integration and recovery state, without inspecting other variables. Use `list` for diagnostic details.
- `exec -- COMMAND [ARGS...]` runs a child process with authoritative managed values overlaid on its environment and stale managed keys removed. It does not modify the parent shell, config, state, or platform session, and returns the child's exit status.
- `list` compares the desired config with the current process environment and platform session. The default table shows only `KEY`, `VALUE`, and the user `NOTE`; synchronization columns and diagnostics appear when issues exist or `--issues` is requested. Sensitive values longer than eight characters show only the first and last four characters around a fixed `****` mask; shorter sensitive values remain fully masked. `--json` always includes full target statuses and emits versioned JSON, and `--fail-on-issues` returns status 3 when issues exist.
- `version` prints the same package version as `--version` and `-V` without reading the managed configuration.
- `sync` reapplies the ordinary variables, repairs platform integration, and retries incomplete session operations. Use it after editing `config.toml`, importing variables, or when `list --issues` reports drift.
- `init SHELL` is an advanced command that prints shell integration without modifying startup files.
- `import SHELL PATH` imports supported literal assignments for `fish`, `bash`, or `zsh` without sourcing or executing the file. `--dry-run` previews the same parse and conflict checks without creating config, state, directories, or lock files; `--json` emits a structured plan or result.
- `uninstall` removes envup-owned shell and platform integration and clears managed platform-session variables while preserving `config.toml`. Use `--dry-run` to preview. Restart the terminal afterward; running `sync` later reinstalls the preserved config.

Direct `unset` and login restoration retain pending shell removals until `sync` runs through an integrated shell. A failed operation returns a nonzero status, reports incomplete targets, and preserves recovery information. Inspect synchronization failures with `envup list --issues`, recover with `envup sync`, and finish incomplete removal with `envup uninstall`.

## Configuration

On macOS and Linux, an absolute `$XDG_CONFIG_HOME` takes precedence, with a fallback to `~/.config/envup/config.toml`. Windows uses `%APPDATA%\envup\config.toml`.

```toml
version = 1

[variables]
EDITOR = "nvim"
TEAM_ID = "demo"

[sensitive]
TEAM_ID = true

[notes]
EDITOR = "Default editor"
```

The config directory and files are private to the current user on Unix. `state.toml` tracks managed keys and recovery state, not variable values. `[notes]` stores optional user annotations and must reference managed keys; it is metadata, not another variable store. Shell and platform files are derived from `config.toml`; do not treat them as additional configuration sources.

Variable names must match `[A-Za-z_][A-Za-z0-9_]*`. Empty strings are valid values and differ from unset variables. NUL is rejected.

## Import, export and templates

Use two local files to move between machines. Review ordinary values for platform-specific paths, executable settings and accidental plaintext credentials first. `--output` and encrypted export both refuse existing files. Without `--output` ordinary export writes to stdout.

```sh
envup export --output settings.toml
envup secret export credentials.age
```

Move the files privately, then on the destination run each preview before applying its changes.

```sh
envup import toml settings.toml --dry-run --json
envup import toml settings.toml
envup secret import credentials.age --dry-run --json
envup secret import credentials.age
envup secret list --json
envup sync --dry-run --json
```

- **Ordinary data**. TOML and JSON contain exact global values, display overrides, notes and ordinary environment/project definitions, including empty scopes. Dotenv transfers only global names and values. `export --format json` pairs with `import json FILE`. JSON also accepts a flat string map. Ordinary exports exclude private bindings, references, grants, OS identifiers, audit history and runtime state.
- **Conflicts**. Ordinary imports merge by default, rejecting conflicts as a batch. `--merge --force` permits ordinary conflicts. `--replace` replaces the global ordinary set including metadata, removing absent keys. Scoped definitions still merge with conflict checks. Neither mode may replace private bindings. Review before applying. `sync` applies global changes and clears removed managed keys. Scoped variables only affect future selected commands.
- **Credentials**. `secret export` uses age passphrase encryption for all native values, login records, policy, mappings and external references. External provider values stay with the provider. Use a separate strong passphrase of at least 12 characters and keep it apart from the file. Hidden prompts are the default. `--passphrase-stdin` requires a protected non-terminal pipe. The encrypted file limit is 32 MiB.
- **Restore**. A credential preview decrypts and validates locally without calling the credential store. Existing credentials block import unless you explicitly add `--replace`. Replacing clears their local grants. A conflicting target mapping must be resolved separately. Review and grant access locally on the destination. External links require the corresponding provider there.
- **Recovery**. The two files are applied independently. Credential restore writes and verifies fresh system entries before switching configuration. Check `secret list --json` and use `secret cleanup` for interrupted writes or deletions. Repeat the preview before retrying. Never copy `state.toml` or native IDs as a migration strategy.

`export --keys-only` and `export --redacted` generate non-restorable global templates. Redaction drops notes and masks suspected or flagged secrets. Other ordinary values may remain visible. Review before sharing. `template docker|github|openai|postgres|ssh` prints a built-in blank example.

## Migrating from shell files

```bash
envup import fish ~/.config/fish/functions/env-vars.fish --dry-run
envup import fish ~/.config/fish/functions/env-vars.fish
envup list --issues
envup sync
```

The Fish importer accepts blank lines, comments, and the `set -gx KEY VALUE` form generated by the prototype, including unquoted, single-quoted, and literal double-quoted values. Double-quoted values support Fish's `\"`, `\\`, and `\$` escapes. Unescaped `$` expansions such as `$HOME` or `$(...)` are rejected because importing them literally would change their meaning. The importer never sources the file or executes substitutions. It rejects unsupported lines and conflicting values instead of executing the file or silently dropping data. If the file contains standalone `fish_add_path` commands, `envup import fish --skip-path PATH` skips only those lines, warns with each line number, and leaves PATH migration separate; compound or piped commands are still rejected. Importing changes only `config.toml`; `sync` applies the imported values to other targets.

For Bash or Zsh, use `envup import bash PATH` or `envup import zsh PATH`. These importers accept literal `export KEY=VALUE` assignments with unquoted, single-quoted, or double-quoted values, including trailing comments. Variable and command expansion, shell operators, redirections, and unquoted pattern syntax are rejected; use single quotes for literal values containing those characters.

## Automation and AI agents

Use `status [KEY] --json` for zero-write inspection without values, notes, or lock-file creation. Use `secret list --json` for offline credential policies and `secret status KEY --json` for availability. Prefer `import ... --dry-run --json` to parsing tables. JSON schemas are versioned. Error codes include `key_not_found`, `secret_not_found`, `secret_expired`, `import_conflict`, `invalid_import_config`, `unsupported_import_line`, and `partial_failure`.

Have the user supply private input directly. Never use environment dumps, `list`, `get --reveal`, or `export` to diagnose credentials. `get --reveal` is limited to ordinary keys. Confirm the consumer and required access before using `exec --secret`, `--stdin-from`, or `--use`. Declare the agreed `--agent` label and request only the resources required for the task.

## Platform notes

### macOS

`envup setup` or `envup sync` creates or updates `~/Library/LaunchAgents/com.zhimingcool.envup.plist`. The one-shot agent restores launchd variables at login using the absolute configuration directory chosen at setup. A non-default directory uses a separate `com.zhimingcool.envup.custom.plist`. Only one custom directory can own that service at a time. Run `envup uninstall` with the original directory before switching. Both services share the same user session, so keep their global keys disjoint. Existing applications may need to be restarted to inherit changed values.

### Linux

envup requires a working systemd user manager for immediate session operations. It generates `~/.config/environment.d/60-envup.conf` for later logins and reloads the user manager when this file changes or recovery requires it. If no user manager is available, envup reports the session target as failed rather than silently claiming full synchronization.

### Windows

envup writes `REG_SZ` values directly to `HKCU\Environment`; it does not use `setx`. A five-second bounded `WM_SETTINGCHANGE` broadcast notifies interested applications. Applications that do not refresh their environment must be restarted.

Values are literal: envup does not expand `%VAR%` references.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

Unit and integration tests use temporary config and home directories, child shell processes, and fake platform backends. They do not modify real launchd, systemd, Windows registry, or shell startup state. Version 0.1.1 has also been checked through real Windows, Linux, and macOS user-session and new-process entry points. Version 0.2.0 setup was verified through real Bash on `dev:gerrit` and PowerShell 5.1 on `WindowsTest1787`, with original startup files restored and test state removed. Full logout/login cycles have not been separately exercised.

`ENVUP_CONFIG_DIR` isolates configuration files only. Platform writes and native credential operations still affect the current user. Automated tests use fake credential backends and provider executables.

## License

MIT
