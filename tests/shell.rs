use clap::{CommandFactory, ValueEnum};
use envup::cli::Cli;
use envup::shell::ShellKind;

fn public_commands() -> Vec<String> {
    public_subcommands(&[])
}

fn import_commands() -> Vec<String> {
    public_subcommands(&["import"])
}

fn public_subcommands(path: &[&str]) -> Vec<String> {
    let mut command = Cli::command();
    command.build();
    for name in path {
        let subcommand = command
            .get_subcommands()
            .find(|subcommand| subcommand.get_name() == *name)
            .unwrap()
            .clone();
        command = subcommand;
    }
    command
        .get_subcommands()
        .filter(|subcommand| !subcommand.is_hide_set())
        .map(|subcommand| subcommand.get_name().to_owned())
        .collect()
}

fn shell_values() -> Vec<String> {
    ShellKind::value_variants()
        .iter()
        .filter_map(|kind| kind.to_possible_value())
        .flat_map(|value| {
            value
                .get_name_and_aliases()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

fn completion_fixture(config_dir: &std::path::Path) {
    use envup::config::{Config, Paths, Store};

    let store = Store::new(Paths::from_root(config_dir));
    let mut config = Config::default();
    config.variables.insert(
        "ENVUP_GET_EDITOR".to_owned(),
        "completion-editor-value".to_owned(),
    );
    config.variables.insert(
        "ENVUP_GET_OTHER".to_owned(),
        "completion-other-value".to_owned(),
    );
    config
        .variables
        .insert("ENVUP_UNSET_TARGET".into(), "fixture-only".into());
    config.notes.insert(
        "ENVUP_GET_EDITOR".to_owned(),
        "completion-private-note".to_owned(),
    );
    store.save_config(&config).unwrap();
}

#[cfg(unix)]
mod unix {
    use super::{completion_fixture, import_commands, public_commands, shell_values};
    use std::path::Path;
    use std::process::Command;

    use envup::config::{Config, Paths, Store};
    use envup::shell::ShellKind;

    fn payload(shell: &str, config_dir: &Path) -> String {
        let output = assert_cmd::Command::cargo_bin("envup")
            .unwrap()
            .env("ENVUP_CONFIG_DIR", config_dir)
            .args(["__shell", shell])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn integration(kind: ShellKind) -> String {
        let directory = tempfile::tempdir().unwrap();
        let output = assert_cmd::Command::cargo_bin("envup")
            .unwrap()
            .env("ENVUP_CONFIG_DIR", directory.path())
            .args(["init", kind.name()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn fixture(config_dir: &Path, marker: &Path) {
        let store = Store::new(Paths::from_root(config_dir));
        let mut config = Config::default();
        config.variables.insert(
            "EDITOR".to_owned(),
            format!(
                "a'b $HOME `touch {}` $(touch {})\n世界",
                marker.display(),
                marker.display()
            ),
        );
        store.save_config(&config).unwrap();
    }

    fn available(program: &str) -> bool {
        Command::new(program).arg("--version").output().is_ok()
    }

    fn isolated_path() -> String {
        let binary = Path::new(env!("CARGO_BIN_EXE_envup"));
        format!(
            "{}:{}",
            binary.parent().unwrap().display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }

    fn run_startup(
        program: &str,
        shell: ShellKind,
        key: &str,
        readonly: bool,
    ) -> Option<std::process::Output> {
        if !available(program) {
            return None;
        }
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        let store = Store::new(Paths::from_root(&config_dir));
        let mut config = Config::default();
        config
            .variables
            .insert(key.to_owned(), "changed".to_owned());
        store.save_config(&config).unwrap();
        let integration = integration(shell);
        let script = if readonly && program != "fish" {
            format!("readonly {key}=original\n{integration}")
        } else {
            integration.to_owned()
        };
        let mut args = match program {
            "bash" => vec![String::from("--noprofile"), String::from("--norc")],
            "fish" => vec![String::from("--no-config")],
            "zsh" => vec![String::from("-f")],
            _ => Vec::new(),
        };
        args.push(String::from("-c"));
        args.push(script);
        let output = Command::new(program)
            .args(args)
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .env("PATH", isolated_path())
            .output()
            .unwrap();
        Some(output)
    }

    fn assert_startup_failure(program: &str, shell: ShellKind, key: &str) {
        if let Some(output) = run_startup(program, shell, key, true) {
            assert!(!output.status.success(), "{output:?}");
        }
    }

    fn assert_startup_success(program: &str, shell: ShellKind) {
        if let Some(output) = run_startup(program, shell, "EDITOR", false) {
            assert!(output.status.success(), "{output:?}");
        }
    }

    fn evaluate(program: &str, args: &[String], config_dir: &Path) -> String {
        let output = Command::new(program)
            .args(args)
            .env("ENVUP_CONFIG_DIR", config_dir)
            .env_remove("EDITOR")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn assert_round_trip(program: &str, shell: &str, prefix: &str, suffix: &str) {
        if !available(program) {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        let marker = directory.path().join("injected");
        fixture(&config_dir, &marker);
        let script = format!("{}{prefix}\"$EDITOR\"{suffix}", payload(shell, &config_dir));
        let mut args = match program {
            "bash" => vec![String::from("--noprofile"), String::from("--norc")],
            "fish" => vec![String::from("--no-config")],
            "zsh" => vec![String::from("-f")],
            _ => Vec::new(),
        };
        args.push(String::from("-c"));
        args.push(script);
        let actual = evaluate(program, &args, &config_dir);
        let expected = format!(
            "a'b $HOME `touch {}` $(touch {})\n世界",
            marker.display(),
            marker.display()
        );
        assert_eq!(actual, expected);
        assert!(!marker.exists());
    }

    fn completion_output(program: &str, shell: ShellKind, script: &str) -> Option<String> {
        if !available(program) {
            return None;
        }
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        completion_fixture(&config_dir);
        let integration = integration(shell);
        let script = format!("{integration}\n{script}");
        let mut args = match program {
            "bash" => vec![String::from("--noprofile"), String::from("--norc")],
            "fish" => vec![String::from("--no-config")],
            "zsh" => vec![String::from("-f")],
            _ => Vec::new(),
        };
        args.push(String::from("-c"));
        args.push(script);
        let output = Command::new(program)
            .args(args)
            .env("HOME", directory.path())
            .env("ZDOTDIR", directory.path())
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .env("PATH", isolated_path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        Some(String::from_utf8(output.stdout).unwrap())
    }

    #[test]
    fn fish_tab_completion_lists_only_matching_candidates() {
        let script = format!(
            "{}\ncomplete -C 'envup '\ncomplete -C 'envup import '\ncomplete -C 'envup setup --shell '\ncomplete -C 'envup import fish --'\ncomplete -C 'envup get ENVUP_GET_E'\ncomplete -C 'envup unset ENVUP_UNS'\n",
            integration(ShellKind::Fish)
        );
        let Some(output) = completion_output("fish", ShellKind::Fish, &script) else {
            return;
        };
        let candidates = output
            .lines()
            .filter_map(|line| line.split('\t').next())
            .collect::<Vec<_>>();
        for candidate in public_commands() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        for candidate in import_commands() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        for candidate in shell_values() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        assert!(candidates.contains(&"--skip-path"), "{output}");
        assert!(candidates.contains(&"ENVUP_GET_EDITOR"), "{output}");
        assert!(candidates.contains(&"ENVUP_UNSET_TARGET"), "{output}");
        assert!(!candidates.contains(&"ENVUP_GET_OTHER"), "{output}");
        assert!(!output.contains("completion-editor-value"), "{output}");
        assert!(!output.contains("completion-private-note"), "{output}");
        assert!(!candidates.contains(&"init"), "{output}");
        assert!(!candidates.contains(&"__shell"), "{output}");
        assert!(!candidates.contains(&"import-fish"), "{output}");
        assert!(!candidates.contains(&"Cargo.toml"), "{output}");
        assert_eq!(
            candidates
                .iter()
                .filter(|candidate| **candidate == "set")
                .count(),
            1
        );
    }

    #[test]
    fn bash_tab_completion_lists_commands_shells_and_variables() {
        let Some(output) = completion_output(
            "bash",
            ShellKind::Bash,
            r#"complete -p envup
completion_function="$(complete -p envup | sed -n 's/.*-F \([^ ]*\).*/\1/p')"
COMP_WORDS=(envup '')
COMP_CWORD=1
"$completion_function"
printf '%s\n' "${COMPREPLY[@]}"
COMP_WORDS=(envup import '')
COMP_CWORD=2
"$completion_function"
printf '%s\n' "${COMPREPLY[@]}"
COMP_WORDS=(envup setup --shell '')
COMP_CWORD=3
"$completion_function"
printf '%s\n' "${COMPREPLY[@]}"
COMP_WORDS=(envup get ENVUP_GET_E)
COMP_CWORD=2
"$completion_function" envup ENVUP_GET_E get
printf '%s\n' "${COMPREPLY[@]}"
COMP_WORDS=(envup unset ENVUP_UNS)
COMP_CWORD=2
"$completion_function" envup ENVUP_UNS unset
printf '%s\n' "${COMPREPLY[@]}"
"#,
        ) else {
            return;
        };
        assert!(output.contains("-F "), "{output}");
        let candidates = output.lines().collect::<Vec<_>>();
        for candidate in public_commands() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        for candidate in import_commands() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        for candidate in shell_values() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        assert!(candidates.contains(&"ENVUP_GET_EDITOR"), "{output}");
        assert!(candidates.contains(&"ENVUP_UNSET_TARGET"), "{output}");
        assert!(!candidates.contains(&"ENVUP_GET_OTHER"), "{output}");
        assert!(!output.contains("completion-editor-value"), "{output}");
        assert!(!output.contains("completion-private-note"), "{output}");
        assert!(!candidates.contains(&"init"), "{output}");
        assert!(!candidates.contains(&"__shell"), "{output}");
        assert!(!candidates.contains(&"import-fish"), "{output}");
    }

    #[test]
    fn zsh_tab_completion_is_registered_and_provides_arguments() {
        let Some(output) = completion_output(
            "zsh",
            ShellKind::Zsh,
            r#"print -r -- "REGISTERED=${_comps[envup]}"
_describe() {
    local array_name="${@[-1]}"
    print -rl -- "${(@P)array_name}"
}
words=(envup '')
CURRENT=2
"${_comps[envup]}"
words=(envup import '')
CURRENT=3
"${_comps[envup]}"
words=(envup setup --shell '')
CURRENT=4
"${_comps[envup]}"
words=(envup setup '')
CURRENT=3
"${_comps[envup]}"
words=(envup get ENVUP_GET_E)
CURRENT=3
"${_comps[envup]}"
words=(envup unset ENVUP_UNS)
CURRENT=3
"${_comps[envup]}"
"#,
        ) else {
            return;
        };
        assert!(output.contains("REGISTERED=_"), "{output}");
        assert!(
            output.contains("set:Set an environment variable"),
            "{output}"
        );
        assert!(
            output.contains("import:Import environment variables from a shell file"),
            "{output}"
        );
        for candidate in import_commands() {
            let described = format!("{candidate}:");
            assert!(
                output
                    .lines()
                    .any(|line| line == candidate || line.starts_with(&described)),
                "{output}"
            );
        }
        for candidate in shell_values() {
            assert!(output.lines().any(|line| line == candidate), "{output}");
        }
        assert!(
            output.lines().any(|line| line == "ENVUP_GET_EDITOR"),
            "{output}"
        );
        assert!(
            output.lines().any(|line| line == "ENVUP_UNSET_TARGET"),
            "{output}"
        );
        assert!(
            !output.lines().any(|line| line == "ENVUP_GET_OTHER"),
            "{output}"
        );
        assert!(!output.contains("completion-editor-value"), "{output}");
        assert!(!output.contains("completion-private-note"), "{output}");
        assert!(output.contains("--dry-run"), "{output}");
        assert!(
            !output.lines().any(|line| line.starts_with("init:")),
            "{output}"
        );
        assert!(
            !output.lines().any(|line| line.starts_with("import-fish:")),
            "{output}"
        );
    }

    #[test]
    fn bash_payload_survives_real_shell_evaluation() {
        assert_round_trip("bash", "bash", "printf '%s' ", "");
    }

    #[test]
    fn fish_payload_survives_real_shell_evaluation() {
        assert_round_trip("fish", "fish", "printf '%s' ", "");
    }

    #[test]
    fn zsh_payload_survives_real_shell_evaluation() {
        assert_round_trip("zsh", "zsh", "printf '%s' ", "");
    }

    #[test]
    fn bash_startup_returns_eval_failure() {
        assert_startup_failure("bash", ShellKind::Bash, "ENVUP_REVIEW_READONLY");
    }

    #[test]
    fn zsh_startup_returns_eval_failure() {
        assert_startup_failure("zsh", ShellKind::Zsh, "ENVUP_REVIEW_READONLY");
    }

    #[test]
    fn fish_startup_returns_source_failure() {
        assert_startup_failure("fish", ShellKind::Fish, "fish_pid");
    }

    #[test]
    fn startup_integrations_return_success_when_shell_update_succeeds() {
        for (program, shell) in [
            ("bash", ShellKind::Bash),
            ("zsh", ShellKind::Zsh),
            ("fish", ShellKind::Fish),
        ] {
            assert_startup_success(program, shell);
        }
    }

    #[test]
    fn previews_bypass_shell_evaluation_and_keep_stdout() {
        for (program, kind, flags) in [
            ("bash", ShellKind::Bash, &["--noprofile", "--norc"][..]),
            ("fish", ShellKind::Fish, &["--no-config"]),
            ("zsh", ShellKind::Zsh, &["-f"]),
        ] {
            if !available(program) {
                continue;
            }
            let directory = tempfile::tempdir().unwrap();
            let store = Store::new(Paths::from_root(directory.path().join("config")));
            let mut config = Config::default();
            config
                .variables
                .insert("ENVUP_PREVIEW_TOKEN".into(), "fixture-private".into());
            store.save_config(&config).unwrap();
            let script = format!(
                "{}\nenvup sync --dry-run --json\nenvup secret migrate ENVUP_PREVIEW_TOKEN --dry-run\nenvup secret list --json\n",
                integration(kind)
            );
            let output = Command::new(program)
                .args(flags)
                .arg("-c")
                .arg(script)
                .env("HOME", directory.path())
                .env("ENVUP_CONFIG_DIR", store.paths().root())
                .env("PATH", isolated_path())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let text = String::from_utf8(output.stdout).unwrap();
            let mut lines = text.lines();
            let sync: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
            assert_eq!(sync["set"][0], "ENVUP_PREVIEW_TOKEN");
            assert!(text.contains("Would store and verify ENVUP_PREVIEW_TOKEN"));
            assert!(text.contains("\"secrets\":[]"));
            assert!(!text.contains("fixture"));
            assert_eq!(store.load_config().unwrap(), config);
            assert!(!store.paths().state_file().exists());
        }
    }

    #[test]
    fn startup_payload_unsets_only_previously_managed_keys() {
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        let store = Store::new(Paths::from_root(&config_dir));
        let mut state = envup::config::State::default();
        state.managed_keys.insert("OLD_ENVUP_TEST".to_owned());
        store.save_state(&state).unwrap();
        let script = format!(
            "{}printf '%s' \"${{OLD_ENVUP_TEST-unset}}:${{UNRELATED_ENVUP_TEST-unset}}\"",
            payload("bash", &config_dir)
        );
        let actual = evaluate("bash", &[String::from("-c"), script], &config_dir);
        assert_eq!(actual, "unset:unset");
    }

    #[test]
    fn paths_do_not_write_launch_agents_for_snapshot_generation() {
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        fixture(&config_dir, &directory.path().join("marker"));
        let _ = payload("bash", &config_dir);
        assert!(!directory.path().join("Library").exists());
    }
}

mod powershell_payload {
    use super::{completion_fixture, import_commands, public_commands, shell_values};
    use std::fs;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use envup::config::{Config, Paths, Store};

    fn program() -> Option<&'static str> {
        let candidates: &[&str] = if cfg!(windows) {
            &["powershell", "pwsh"]
        } else {
            &["pwsh"]
        };
        candidates.iter().copied().find(|program| {
            Command::new(program)
                .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
    }

    fn isolated_path() -> std::ffi::OsString {
        let mut paths = vec![std::path::PathBuf::from(
            std::path::Path::new(env!("CARGO_BIN_EXE_envup"))
                .parent()
                .unwrap(),
        )];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        std::env::join_paths(paths).unwrap()
    }

    fn capture_command(directory: &Path) {
        #[cfg(windows)]
        fs::write(
            directory.join("envup.cmd"),
            "@echo off\r\n>>\"%ENVUP_CAPTURE_FILE%\" echo CALL %*\r\nfindstr /n \"^\" >>\"%ENVUP_CAPTURE_FILE%\" 2>nul\r\nexit /b 0\r\n",
        )
        .unwrap();

        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;

            let path = directory.join("envup");
            fs::write(
                &path,
                "#!/bin/sh\n{\n    printf 'CALL'\n    printf ' %s' \"$@\"\n    printf '\\n'\n    sed -n l\n} >> \"$ENVUP_CAPTURE_FILE\"\nexit 0\n",
            )
            .unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn powershell_wrapper_preserves_note_and_value_arguments() {
        let Some(program) = program() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        capture_command(directory.path());
        let capture = directory.path().join("capture.txt");
        fs::write(&capture, "").unwrap();
        let path = std::env::join_paths(
            std::iter::once(directory.path().to_path_buf())
                .chain(std::env::split_paths(&isolated_path())),
        )
        .unwrap();
        let script = String::from(
            r#"$ErrorActionPreference = 'Stop'
Invoke-Expression (& $env:ENVUP_TEST_BINARY init powershell | Out-String)
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Clear-Content $env:ENVUP_CAPTURE_FILE
envup set EDITOR --note=
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR --note ''
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR --note=Primary
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR --note Separate
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR '' --note EmptyValue
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR value --note=Inline
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR --note Before ''
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
envup set EDITOR --note
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
"#,
        );
        let output = Command::new(program)
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(script)
            .env("ENVUP_CONFIG_DIR", directory.path().join("config"))
            .env("ENVUP_TEST_BINARY", env!("CARGO_BIN_EXE_envup"))
            .env("ENVUP_CAPTURE_FILE", &capture)
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let capture = fs::read_to_string(capture).unwrap().replace("\r\n", "\n");
        let calls = capture.split("CALL").skip(1).collect::<Vec<_>>();
        assert_eq!(calls.len(), 8, "{capture}");
        for call in &calls[..4] {
            assert!(!call.contains("--stdin"), "{capture}");
        }
        assert!(calls[0].contains("set EDITOR --note="), "{capture}");
        assert!(calls[1].contains("set EDITOR --note="), "{capture}");
        assert!(calls[2].contains("set EDITOR --note=Primary"), "{capture}");
        assert!(calls[3].contains("set EDITOR --note Separate"), "{capture}");
        assert!(
            calls[4].contains("set EDITOR --stdin --note EmptyValue"),
            "{capture}"
        );
        assert!(
            calls[5].contains("set EDITOR --stdin --note=Inline"),
            "{capture}"
        );
        assert!(calls[5].contains("value"), "{capture}");
        assert!(
            calls[6].contains("set EDITOR --stdin --note Before"),
            "{capture}"
        );
        assert!(!calls[7].contains("--stdin"), "{capture}");
        assert!(calls[7].contains("set EDITOR --note"), "{capture}");

        #[cfg(windows)]
        {
            assert!(calls[4].contains("1:"), "{capture}");
            assert!(calls[6].contains("1:"), "{capture}");
        }
        #[cfg(not(windows))]
        {
            assert!(calls[4].contains("\n$"), "{capture}");
            assert!(calls[6].contains("\n$"), "{capture}");
        }
    }

    #[test]
    fn tab_expansion_lists_commands_shells_and_variables() {
        let Some(program) = program() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        completion_fixture(directory.path());
        let script = String::from(
            r#"$ErrorActionPreference = 'Stop'
Invoke-Expression (& $env:ENVUP_TEST_BINARY init powershell | Out-String)
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Invoke-Expression (& $env:ENVUP_TEST_BINARY init powershell | Out-String)
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
function Write-EnvupCompletion([string]$line) {
    $result = TabExpansion2 -inputScript $line -cursorColumn $line.Length
    foreach ($match in $result.CompletionMatches) {
        Write-Output $match.CompletionText
    }
}
Write-EnvupCompletion 'envup '
Write-EnvupCompletion 'envup import '
Write-EnvupCompletion 'envup setup --shell '
Write-EnvupCompletion 'envup import fish '
Write-EnvupCompletion 'envup get ENVUP_GET_E'
Write-EnvupCompletion 'envup unset ENVUP_UNS'
"#,
        );
        let output = Command::new(program)
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(script)
            .env("ENVUP_CONFIG_DIR", directory.path())
            .env("ENVUP_TEST_BINARY", env!("CARGO_BIN_EXE_envup"))
            .env("PATH", isolated_path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let output = String::from_utf8(output.stdout).unwrap();
        let candidates = output.lines().map(str::trim).collect::<Vec<_>>();
        for candidate in public_commands() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        for candidate in import_commands() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        for candidate in shell_values() {
            assert!(candidates.contains(&candidate.as_str()), "{output}");
        }
        assert!(candidates.contains(&"--skip-path"), "{output}");
        assert!(candidates.contains(&"ENVUP_GET_EDITOR"), "{output}");
        assert!(candidates.contains(&"ENVUP_UNSET_TARGET"), "{output}");
        assert!(!candidates.contains(&"ENVUP_GET_OTHER"), "{output}");
        assert!(!output.contains("completion-editor-value"), "{output}");
        assert!(!output.contains("completion-private-note"), "{output}");
        assert!(!candidates.contains(&"init"), "{output}");
        assert!(!candidates.contains(&"__shell"), "{output}");
        assert!(!candidates.contains(&"import-fish"), "{output}");
        assert_eq!(
            candidates
                .iter()
                .filter(|candidate| **candidate == "set")
                .count(),
            1
        );
    }

    #[test]
    fn base64_payload_preserves_multiline_unicode_and_empty_values() {
        let Some(program) = program() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        let marker = directory.path().join("injected");
        let expected = format!(
            "a'b $HOME `touch {}` $(touch {})\n世界",
            marker.display(),
            marker.display()
        );
        let store = Store::new(Paths::from_root(&config_dir));
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), expected.clone());
        config.variables.insert("EMPTY".to_owned(), String::new());
        store.save_config(&config).unwrap();
        let empty_check = if cfg!(windows) {
            "if ($null -eq $empty -or $empty.Length -ne 0) { exit 23 }\n"
        } else {
            ""
        };
        let script = String::from(
            r#"Invoke-Expression (& $env:ENVUP_TEST_BINARY init powershell | Out-String)
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$actual = [Environment]::GetEnvironmentVariable('EDITOR', 'Process')
$empty = [Environment]::GetEnvironmentVariable('EMPTY', 'Process')
if ($null -eq $actual) { exit 24 }
"#,
        ) + empty_check
            + "[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($actual))\n";
        let output = Command::new(program)
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(script)
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .env("ENVUP_TEST_BINARY", env!("CARGO_BIN_EXE_envup"))
            .env("PATH", isolated_path())
            .env_remove("EDITOR")
            .env_remove("EMPTY")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let actual = String::from_utf8(output.stdout).unwrap();
        assert_eq!(actual.trim(), STANDARD.encode(expected));
        assert!(!marker.exists());
    }
}
