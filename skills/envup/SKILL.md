---
name: envup
description: Use envup to manage persistent user environment variables, store private credentials, run a trusted command with selected variables or profiles, and diagnose or recover synchronization.
license: MIT
compatibility: Requires envup 0.6.0 or newer.
---

# envup

Use the project's own configuration for project-only `.env` files. Keep user-wide changes, credential access, and the program receiving a value within the user's authorization.

## Start with a read-only check

Locate envup with `command -v envup` or PowerShell `Get-Command envup`. Verify `envup --version` (0.6.0+). Offer `brew install norman-pong/tap/envup` or `cargo install envup` when available. Get authorization before installing or upgrading, then recheck the version.

Use `envup status KEY --json` for an ordinary key, `envup secret list --json` for private names, or `envup secret status KEY --json` for credential metadata. These omit values and notes and create no store files. Avoid `list` for strict no-write checks: it may create a lock.

## Choose the scope

- **One command:** `envup exec --prompt API_TOKEN -- program` lets the user type a private value in a hidden terminal prompt. For plain overrides use `--env MODE=dev`. Use `--clean --keep PATH --only EDITOR` to limit inheritance and select ordinary keys. `--dry-run --json` previews targets without prompting or launching.
- **Reusable credential:** Have the user run `envup secret set API_TOKEN --confirm` interactively, or use `--stdin` with an authorized protected pipe. Never put the value in chat, arguments, notes, `--env`, or an export. If the system store is unavailable, stop. Ordinary `set --stdin` persists plaintext.
- **Trusted consumer:** `envup exec --secret TOKEN=API_TOKEN -- program` maps a registered name. `envup exec --stdin-from API_TOKEN -- program` supplies exact bytes. Plain `exec` reads no credentials. `--profile dev` opts into all bindings; inspect targets with `envup profile show dev --json`. The child can log or forward what it receives.
- **Ordinary persistent key:** Preview initialization with `envup setup --dry-run`. Setting a key does not authorize setup. Only when needed and authorized, run `envup setup` and restart the terminal. Use `envup set EDITOR nvim`, `envup get EDITOR`, or `envup unset EDITOR`. A successful set needs no extra sync.

## Verify and recover

For ordinary keys, distinguish configuration, current shell, and user session. A direct binary cannot update its parent. Verify a non-secret in a fresh terminal with `printenv EDITOR` or `$env:EDITOR`. Existing applications may need restarting. A preview or one child cannot prove global synchronization.

For plaintext risk use `envup audit --json`. Preview `envup secret migrate API_TOKEN --dry-run` before authorized migration. Old processes, history and backups may retain plaintext; recommend rotation. `get --reveal` cannot retrieve a private value.

Report partial failures by target. Keep the same user and configuration. For imports, drift or interrupted session updates, preview `envup sync --dry-run --json`, fix the cause, then run authorized `envup sync` in an integrated shell. Recheck status for `recovery_pending=false`, `integration.ok=true`, and expected session state. After authorized `envup secret cleanup`, verify `cleanup_pending=false` with `envup secret list --json`.

Never dump the environment, export for diagnosis, or quote raw diagnostics. `config.toml` is authoritative. `ENVUP_CONFIG_DIR` isolates files only; platform and credential writes are real. See [commands](https://github.com/Norman-pong/envup#commands).
