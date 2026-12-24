#[cfg(unix)]
mod unix {
    use std::path::Path;
    use std::process::Command;

    use envup::config::{Config, Paths, Store};
    use envup::shell::{self, ShellKind};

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
        let integration = shell::integration(shell);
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
        let mut paths = vec![std::path::PathBuf::from(
            std::path::Path::new(env!("CARGO_BIN_EXE_envup"))
                .parent()
                .unwrap(),
        )];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let path = std::env::join_paths(paths).unwrap();
        let output = Command::new(program)
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(script)
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .env("ENVUP_TEST_BINARY", env!("CARGO_BIN_EXE_envup"))
            .env("PATH", path)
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
