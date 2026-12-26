# envup

Synchronize persistent environment variables across shells and operating-system user sessions.

envup keeps one TOML configuration as the source of truth and applies it to:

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

## Agent Skill

External agents can install the envup skill through the open Agent Skills ecosystem. The Skills CLI requires Node.js 22.20 or newer.

```sh
npx skills add Norman-pong/envup --list
npx skills add Norman-pong/envup --skill envup
```

The external agent or user chooses the installation target and scope. Installing the skill does not install envup or change the machine.

## Setup

After installing envup, run:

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

Use `envup setup --dry-run` to inspect the selected startup file and platform action without creating or modifying anything.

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
envup unset EDITOR
envup get EDITOR
envup get API_TOKEN
envup status EDITOR --json
envup exec -- python script.py
envup list
envup list --issues --fail-on-issues
envup version
envup export > backup.toml
envup import toml backup.toml --dry-run
envup sync
```

For secrets, pass values through standard input instead of putting them in shell history and process arguments:

```bash
printf '%s' "$NEW_TOKEN" | envup set API_TOKEN --stdin
envup get API_TOKEN --reveal | some-command --read-token-stdin
```

- `setup` installs shell integration and performs the initial platform synchronization; `--dry-run` only previews the changes.
- `set` writes the desired value and applies it to the current platform session. `--note TEXT` attaches a user note without changing value masking. Updating a value without `--note` preserves its note. `set KEY --note TEXT` changes only the note of an existing managed key, and `--note=` clears it, including through Windows PowerShell 5.1 argument passing. Notes contain no control characters.
- `unset` is idempotent and removes the variable, its display override, and its note from the config, shell, and platform session.
- `get KEY` reads the authoritative config. Sensitive values remain masked, empty values display as `<empty>`, and missing keys fail. `--reveal` prints the exact value without escaping or a trailing newline; `--json` returns a versioned structured result and remains masked unless `--reveal` is also explicit.
- `status [KEY]` reports value-free configuration, current-process, platform-session, integration, pending, and recovery state. It never prints values or notes and does not create config, state, directories, or lock files. `--json` emits a versioned structured result; an unmanaged key is reported as absent rather than failing like `get`. When `KEY` is present, `issues` covers that key plus global integration and recovery state, without inspecting other variables. Use `list` for diagnostic details.
- `exec -- COMMAND [ARGS...]` runs a child process with authoritative managed values overlaid on its environment and stale managed keys removed. It does not modify the parent shell, config, state, or platform session, and returns the child's exit status.
- `list` compares the desired config with the current process environment and platform session. The default table shows only `KEY`, `VALUE`, and the user `NOTE`; synchronization columns and diagnostics appear when issues exist or `--issues` is requested. Sensitive values longer than eight characters show only the first and last four characters around a fixed `****` mask; shorter sensitive values remain fully masked. `--json` always includes full target statuses and emits versioned JSON, and `--fail-on-issues` returns status 3 when issues exist.
- `version` prints the same package version as `--version` and `-V` without reading the managed configuration.
- `sync` reapplies the desired state, repairs platform integration, and retries incomplete operations. Use it after editing `config.toml`, importing TOML, or when `list --issues` reports drift.
- `init SHELL` is an advanced command that prints shell integration without modifying startup files.
- `export` writes the complete authoritative config as TOML to standard output. It includes exact values, sensitive-display overrides, and notes, but excludes `state.toml`.
- `import toml PATH` replaces the authoritative config by default. `--merge` preserves local-only entries and rejects conflicts; `--merge --force` overwrites conflicting entries while preserving local-only entries. `--dry-run` reports changes without writing, and `--json` emits a structured plan or result without variable values.
- `import SHELL PATH` imports supported literal assignments for `fish`, `bash`, or `zsh` without sourcing or executing the file. `--dry-run` previews the same parse and conflict checks without creating config, state, directories, or lock files; `--json` emits a structured plan or result.
- `uninstall` removes envup-owned shell and platform integration and clears managed platform-session variables while preserving `config.toml`. Use `--dry-run` to preview. Restart the terminal afterward; running `sync` later reinstalls the preserved config.

A failed operation returns a nonzero status, reports incomplete targets, and preserves recovery information. Inspect synchronization failures with `envup list --issues`, recover with `envup sync`, and finish incomplete removal with `envup uninstall`.

## Configuration

On macOS and Linux, an absolute `$XDG_CONFIG_HOME` takes precedence, with a fallback to `~/.config/envup/config.toml`. Windows uses `%APPDATA%\envup\config.toml`.

```toml
version = 1

[variables]
EDITOR = "nvim"
API_TOKEN = "replace-with-a-real-value"

[sensitive]
API_TOKEN = true

[notes]
EDITOR = "Default editor"
```

The config directory and files are private to the current user on Unix. `state.toml` tracks managed keys and recovery state, not variable values. `[notes]` stores optional user annotations and must reference managed keys; it is metadata, not another variable store. Shell and platform files are derived from `config.toml`; do not treat them as additional configuration sources.

Variable names must match `[A-Za-z_][A-Za-z0-9_]*`. Empty strings are valid values and differ from unset variables. NUL is rejected.

## Backing up and restoring TOML

```bash
envup export > backup.toml
envup import toml backup.toml --dry-run
envup import toml backup.toml
envup sync
```

Export contains exact variable values, including secrets. Protect the output and any redirected file as sensitive material; export intentionally does not mask values. TOML dry-run output and errors do not include variable values.

The default import mode replaces `variables`, `sensitive`, and `notes` as one config while preserving recovery state. The following `sync` removes managed keys absent from the imported config. To retain local-only entries, use `envup import toml --merge PATH`; conflicting values or explicitly provided metadata reject the whole import. Add `--force` to overwrite those conflicts with imported entries. Import changes only `config.toml`; it does not immediately modify the current shell or platform session.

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

Use `status [KEY] --json` for zero-write inspection without values, notes, or lock-file creation. Use `get --json` when the task needs a stored value, `list --json` for full diagnostics, and `import ... --dry-run --json` for import previews instead of parsing tables or human diagnostics. JSON schemas are versioned, sensitive values remain masked by default, and failures include stable codes such as `key_not_found`, `import_conflict`, `invalid_import_config`, `unsupported_import_line`, and `partial_failure`. `export` is the explicit exception to masking because it produces a complete restorable backup.

Prefer `envup exec -- program` when a program needs managed secrets through its environment. This avoids printing secrets into agent transcripts. Use `envup get KEY --reveal | program` only when the consumer requires the value through standard input. Do not use `echo` to inspect secrets, and do not request `--reveal` unless the task explicitly requires it.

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

`ENVUP_CONFIG_DIR` can point to an isolated config directory for local testing. It does not sandbox native `set`, `unset`, or `sync` platform operations.

## License

MIT
