# envup

Synchronize ordinary environment variables across shells and user sessions. Keep credentials in the system store and pass them only to a chosen command.

envup applies ordinary variables from `config.toml` to:

| Platform | Immediate user session | Login persistence |
| --- | --- | --- |
| macOS | `launchctl setenv` / `unsetenv` | One user LaunchAgent |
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

Check `envup --version`. The private credential, profile, audit, preview, and multi-format examples below require 0.6.0 or newer. While package managers still offer 0.5.0, use the source installation for these features. Existing version 1 configurations work without conversion. After adding secrets or profiles, use a compatible binary for all commands and restart shells with the updated integration.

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

The shell integration registers dynamic Tab completion powered by `clap_complete`. Candidates come from the same Clap command definition used for parsing, so new commands and options do not require separate shell-specific completion tables. Hidden `init` and internal protocol commands are not offered as candidates. The `get` argument also completes managed variable names from `config.toml` without exposing values or notes. In Windows PowerShell 5.1, press Tab directly after a subcommand to list its options; an already-typed `-` is handled by PowerShell's own parameter-name completion before the custom completer runs.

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
envup status EDITOR --json
envup exec -- python script.py
envup list
envup list --issues --fail-on-issues
envup version
envup unset EMPTY
envup sync --dry-run --json
envup sync
```

### Private credentials

`set`, `set --stdin`, and `profile set` store **plaintext**. `[sensitive]` controls display only. Use the following commands for a reusable credential, replacing `program` with a trusted executable:

```sh
envup secret set API_TOKEN --confirm --rotate-after 90
envup secret list --json
envup secret status API_TOKEN --json
envup exec --secret API_TOKEN -- program
envup exec --secret TOKEN=API_TOKEN -- program
envup exec --stdin-from API_TOKEN -- program
envup exec --prompt ONE_TIME_TOKEN -- program
```

`secret set` hides terminal input. `--confirm` asks twice. For a protected pipe use `secret set API_TOKEN --stdin` alone; it removes one final LF or CRLF. Never put the value in an argument, a note, a reference, or shell history. Private values must be nonempty UTF-8 without NUL.

envup writes and verifies a new entry in macOS Keychain, Linux Secret Service, or Windows Credential Manager before saving its reference. An unavailable store stops the operation. Only references, dates and optional non-secret notes go in `config.toml`. To rotate, repeat `secret set` with the desired metadata. `--expires YYYY-MM-DD` blocks use from that UTC date; `--rotate-after DAYS` sets a reminder. `secret list` shows reminders offline. `secret status` checks availability without displaying values, notes or reference paths.

For a credential already managed elsewhere, link a **read-only** `op://vault/item/field` (1Password) or `bw://UUID` (Bitwarden item password). For example:

```sh
envup secret link BUILD_TOKEN op://work/build/token
envup exec --secret BUILD_TOKEN -- program
envup secret unset BUILD_TOKEN
```

Linking does not verify access. Keep a trusted, authenticated `op` or `bw` executable on an absolute `PATH` entry. Only an explicit execution request runs the provider. Its raw output is preserved, including newlines. `secret unset` removes a local credential or unlinks an external one, leaving the provider's item intact. Remove any profile bindings first.

For an existing ordinary key, review `envup secret migrate API_TOKEN --dry-run`, then run `envup secret migrate API_TOKEN` in an integrated shell. It verifies storage before removing the ordinary value, note and display policy and clearing the managed session. Run `envup sync` in the integrated shell if session cleanup is pending. Rotate the original credential: history, backups and running processes can retain the old value. If credential deletion was interrupted, restore store access, run `envup secret cleanup` and check `envup secret list --json` for `cleanup_pending: false`. Uninstall preserves live bindings and requires pending credential cleanup to finish first.

### One command and profiles

Plain `exec` inherits the parent environment, applies ordinary variables and removes stale managed keys and registered private names. It never fetches credentials. `--secret TARGET=SOURCE` uses a registered name, `--stdin-from SOURCE` writes the stored bytes without appending a newline, and `--prompt TARGET` reads a one-time value without saving it. The program and its descendants can log or forward received values. Use a trusted executable and limit inheritance, especially when provider authentication is present in the parent.

```sh
envup profile create dev
envup profile set dev MODE development
envup profile bind dev TOKEN API_TOKEN
envup profile show dev --json
envup exec --profile dev --require MODE,TOKEN --dry-run --json -- program
envup exec --clean --keep PATH --only EDITOR --profile dev --env MODE=test -- program
envup profile create staging
envup diff dev staging --json
envup profile unset dev TOKEN
```

`--only` selects global ordinary names. `--clean` starts empty, including no global variables unless selected with `--only`; `--keep` restores named parent variables with `--clean`. Profiles apply only when selected and include **all** their bindings. Profile variables override selected globals; `--env KEY=VALUE` overrides ordinary values for this run. Private target conflicts and missing `--require` names block launch. A dry run checks names and expiration without prompting, reading credentials, or starting the child.

Use `profile list` and `profile delete NAME` to manage groups. `diff` compares profile entries by target and reports only `different`, `missing_left`, or `missing_right`. For credentials it compares registered names.

### Checks and synchronization

- `check EDITOR --secret API_TOKEN --profile dev --json` checks configured names and credential metadata. Exit 3 means a requirement is missing, expired or unconfirmed. External access remains `unknown` when the CLI is present; the check does not run it.
- `audit --json --fail-on-issues` reports possible plaintext credentials, expiration and rotation reminders, and pending cleanup. With this flag findings return 3. Heuristics can miss secrets.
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

A failed operation returns a nonzero status, reports incomplete targets, and preserves recovery information. Inspect synchronization failures with `envup list --issues`, recover with `envup sync`, and finish incomplete removal with `envup uninstall`.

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

```bash
envup export > backup.toml
envup import toml backup.toml --dry-run
envup export --format json > backup.json
envup import json backup.json --merge --dry-run --json
envup export --format dotenv > settings.env
envup import dotenv settings.env --dry-run
envup export --keys-only --format dotenv
envup export --redacted --format json
envup template postgres
```

Default exports contain **exact ordinary values**, including any sensitive plaintext. Protect redirected files. TOML and JSON retain display overrides and notes. JSON also accepts a flat string map on import. Dotenv transfers variable names and values only; envup parses literals without executing the file. All three exclude credentials, references, profiles and recovery state.

`--keys-only` leaves values blank. `--redacted` omits notes and masks flagged or suspected secrets even with `sensitive = false`; other values remain visible. Review before sharing. Both produce templates that import rejects. `template docker|github|openai|postgres|ssh` prints a built-in blank example without reading local values.

Remove `--dry-run` to apply an import. By default it replaces `variables`, `sensitive`, and `notes` together, preserving local `[secrets]`, `[profiles]` and recovery state. Use `--merge` to keep local-only entries and reject conflicts; `--merge --force` overwrites ordinary conflicts. Neither can replace a private binding. Review `envup sync --dry-run` and run `envup sync` to apply changes and clear removed keys from the shell and session.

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

Use `status [KEY] --json` for zero-write inspection without values, notes, or lock-file creation. For private names, use `secret list --json` or `secret status KEY --json`. Prefer `import ... --dry-run --json` to parsing tables. JSON schemas are versioned. Error codes include `key_not_found`, `secret_not_found`, `secret_expired`, `import_conflict`, `invalid_import_config`, `unsupported_import_line`, and `partial_failure`.

Have the user supply private input directly. Never use environment dumps, `list`, `get --reveal`, or `export` to diagnose credentials. `get --reveal` is limited to ordinary keys. Confirm the consumer and required access before using `exec --secret`, `--stdin-from`, or a profile with bindings.

## Platform notes

### macOS

`envup setup` or `envup sync` creates or updates `~/Library/LaunchAgents/com.zhimingcool.envup.plist`. The one-shot agent restores launchd variables at login. Existing applications may need to be restarted to inherit changed values.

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
