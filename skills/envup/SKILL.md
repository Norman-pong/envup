---
name: envup
description: Install and use envup for persistent user environment variables. Use for setup, set/get, exec, sync, and recovery; not for project-only .env files.
license: MIT
compatibility: Requires envup 0.5.0 or newer.
---

# envup

Manage persistent environment variables for the current user. Use the project's own configuration mechanism for project-only variables.

## Check the environment

1. Locate envup with `command -v envup` on Unix or `Get-Command envup` in PowerShell.
2. Run `envup --version` and require 0.5.0 or newer.
3. For a strict no-write check, run `envup status --json` or `envup status KEY --json`. It reports state without values or notes and does not create config, state, directories, or lock files. Do not substitute `envup list`: its store lock may create the configuration directory and `.lock`.
4. When initialization needs inspection, run `envup setup --dry-run`; it previews initialization without creating files or changing the platform.

If envup is missing, offer `brew install norman-pong/tap/envup` or `cargo install envup`. Do not install or upgrade without authorization. If the shell is unclear, ask rather than inspecting unrelated variables.

A request to set a variable does not by itself authorize setup. If the preview shows missing initialization, explain its effects and obtain setup authorization first.

## Set and get

When setup is authorized and required, run `envup setup`; add `--shell fish|bash|zsh|powershell` only when an explicit choice is needed. Restart the terminal after setup.

```sh
envup set EDITOR nvim
envup get EDITOR
envup unset EDITOR
envup exec -- command
```

A successful `set` writes the authoritative config and platform session; do not add a routine `sync`. Through shell integration it also updates the invoking shell, but direct binary invocation cannot update its parent. Restart affected applications that have not inherited or refreshed the new value.

`get` reads the config and masks sensitive values by default. It proves the stored value, not every process's view. `exec` supplies authoritative values to one child without changing persistent state; its success likewise does not prove every existing application was updated. For a non-secret like `EDITOR`, verify the user-facing result in a new terminal with `printenv EDITOR` on Unix or `$env:EDITOR` in PowerShell, without wrapping that check in `envup exec`.

For secrets, use `envup set API_TOKEN --stdin` and supply the value through a protected input channel. Do not echo a real secret into a command. Prefer `exec` for consumers and use `get --reveal` only when the user explicitly requires the exact value.

## Recover

Use `sync` after manual config edits, imports, drift, or incomplete operations, not after every `set`. It reapplies desired state and is idempotent. For `setup`, `set`, and `sync`, treat any nonzero exit as incomplete.

For a partial failure, report completed and uncompleted targets. Keep the same configuration and user context for diagnosis and recovery; separate authorization is required for additional setup, config, or permission changes. Start with `envup status KEY --json`. When detailed diagnostic access is authorized, use `envup list --issues --json`; read only the relevant status fields and do not copy raw JSON, values, user notes, or diagnostics into the response.

Fix the reported cause, run authorized `envup sync`, then repeat `envup status KEY --json`. Require `recovery_pending=false`, `integration.ok=true`, and the expected session states. Report any remaining shell/process issues rather than hiding them; the agent's own process may still need a restart.

## Safety

- Do not dump the environment or use `envup export` for diagnosis.
- Treat `config.toml` as authoritative; do not edit generated shell or platform files instead.
- `ENVUP_CONFIG_DIR` isolates configuration only, not platform writes.
- Do not describe dry-run output, a stored value, or one child process as proof of full synchronization.

For imports, exports, JSON output, and platform details, see the [envup documentation](https://github.com/Norman-pong/envup#commands).
