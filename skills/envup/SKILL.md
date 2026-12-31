---
name: envup
description: Use envup to manage persistent user environment variables, store private credentials, select a shared environment and project, run a trusted command with explicit grants, and diagnose or recover synchronization.
license: MIT
compatibility: Requires envup 1.0.0 or newer.
---

# envup

Use the project's own configuration for project-only `.env` files. Keep user-wide changes, credential access, and the program receiving a value within the user's authorization.

## Start with a read-only check

Locate envup with `command -v envup` or PowerShell `Get-Command envup`. Verify `envup --version` (1.0.0+). Offer `brew install norman-pong/tap/envup` or `cargo install envup` when available. Get authorization before installing or upgrading, then recheck the version.

Use `envup status --json` for an overview or `envup status KEY --json` across scopes. Match `key` and `scope` together. Check `storage` and `delivery`. A registered private credential normally shows `cleared` for process and session. Scoped definitions show `n/a`. Use `envup secret list --json` for offline policy or `envup secret status KEY --json` for availability. These omit values and notes and create no store files. `list` and `get` create local audit records. Use `status` for strict no-write checks.

## Choose the scope

Launch applications normally to inherit already authorized session shares. Use `exec` for explicit delivery. It filters unselected registered credential names, including shared ones. Preview `filtered_shared` in parent-inheriting mode. Clean and project runs start empty. Never pass a registered credential through `--keep`.

- **One command:** `envup exec --prompt API_TOKEN -- program` lets the user type a private value in a hidden terminal prompt. For plain overrides use `--set MODE=dev`. Use `--clean --keep PATH --only EDITOR` to limit inheritance and select ordinary keys. `--dry-run --json` previews targets without prompting or launching.
- **Reusable credential:** Have the user run `envup secret set API_TOKEN --confirm` interactively, or use `--stdin` with an authorized protected pipe. Never put the value in chat, arguments, notes, `--set`, or plaintext exports. If the system store is unavailable, stop. Ordinary `set --stdin` persists plaintext.
- **Trusted consumer:** For a local operator, `envup exec --secret TOKEN=API_TOKEN -- program` maps a registered name. In an agent context include the scope and agent flags below. `envup exec --stdin-from API_TOKEN -- program` supplies exact bytes. Plain `exec` reads no credentials. `--env dev` selects scoped ordinary values and starts with a clean environment. Select credentials individually. The child can log or forward what it receives.
- **User session sharing** exposes a key to other applications and agents without per-project grants. Never infer consent from a request to store, migrate or use a credential. Only on explicit request, preview `envup secret share API_TOKEN --dry-run`. The user must confirm in a private terminal. macOS passes the value in launchctl arguments. Windows needs a second confirmation for a persistent plaintext registry copy. `envup secret unshare API_TOKEN` withdraws future sharing. Restart existing consumers separately. `present` does not prove freshness.
- **Ordinary persistent key:** Preview initialization with `envup setup --dry-run`. Setting a key does not authorize setup. Only when needed and authorized, run `envup setup` and restart the terminal. Use `envup set EDITOR nvim`, `envup get EDITOR`, or `envup unset EDITOR`. A successful set needs no extra sync.

## Shared projects and access

- Store plain defaults with `envup set MODE development --env dev` and project overrides with `envup set PORT 4100 --env dev --project A`. They apply to future scoped commands only. Use `envup env show dev --json` and `envup env show dev/A --json` to inspect definitions without values.
- Use the agreed agent label. Preview `envup exec --env dev --project A --agent alice --use ACCOUNT --dry-run --json -- ./init-test-user`. A mapped login supplies `ACCOUNT_USERNAME` and `ACCOUNT_PASSWORD`. Run only the reviewed program and remove the preview flags for an authorized request. Account creation, collision handling and login verification belong to the project.
- `envup grants --json` lists local permissions. If denied, stop and report the missing grant. Never change grants, drop the agent label, request manual display, copy a password or read the store directly to work around denial. Labels are self-declared. Revocation cannot recall delivered values or sign out existing sessions.
- `envup audit --agent alice --since 7d --json` shows observed actions and outcomes. Distinguish the declared caller and the target of a grant. A child exit code alone cannot prove successful login.

## Local migration

Only migrate on explicit request. `envup export --output settings.toml` contains plaintext ordinary variables and environment/project definitions. Preview `envup import toml settings.toml --dry-run --json`. Stop on conflicts unless the user authorized the precise replacements. Run `sync` only for intended global changes.

Have the user run `envup secret export credentials.age` with a separate hidden passphrase. Preview `envup secret import credentials.age --dry-run --json` privately. A restore recreates local credentials and references. Replacing a resource removes its grants. Permissions must be reviewed on the destination. Keep passphrases and backup files out of chat and logs.

## Verify and recover

For ordinary keys, distinguish configuration, current shell, and user session. A direct binary cannot update its parent. Verify a non-secret in a fresh terminal with `printenv EDITOR` or `$env:EDITOR`. Existing applications may need restarting. A preview or one child cannot prove global synchronization.

For plaintext risk use `envup audit --issues --json`. Preview `envup secret migrate API_TOKEN --dry-run` before authorized migration. Old processes, history and backups may retain plaintext; recommend rotation. `get --reveal` cannot retrieve a private value.

Report partial failures by target. Keep the same user and configuration. For imports, drift or interrupted session updates, preview `envup sync --dry-run --json`, fix the cause, then run authorized `envup sync` in an integrated shell. Recheck status for `recovery_pending=false`, `integration.ok=true`, and expected session state. After authorized `envup secret cleanup`, verify `cleanup_pending=false` with `envup secret list --json`.

Never dump the environment, export for diagnosis, or quote raw diagnostics. `config.toml` is authoritative. `ENVUP_CONFIG_DIR` isolates files only; platform and credential writes are real. See [commands](https://github.com/Norman-pong/envup#commands).
