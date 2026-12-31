#[cfg(target_os = "macos")]
mod macos {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command as ProcessCommand;

    use assert_cmd::Command;
    use predicates::prelude::*;

    struct Fixture {
        _directory: tempfile::TempDir,
        home: PathBuf,
        config: PathBuf,
        log: PathBuf,
        state: PathBuf,
        path: String,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let home = directory.path().join("home");
            let config = home.join(".config/envup");
            let bin = directory.path().join("bin");
            let log = directory.path().join("launchctl.log");
            let state = directory.path().join("loaded");
            fs::create_dir_all(&home).unwrap();
            fs::create_dir_all(&bin).unwrap();
            let launchctl = bin.join("launchctl");
            fs::write(
                &launchctl,
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$ENVUP_TEST_LOG\"\nif [ \"$1\" = print ]; then\n    if [ -f \"$ENVUP_TEST_STATE\" ]; then\n        case \"$2\" in\n            */com.zhimingcool.envup)\n                printf 'arguments = {\\n/usr/local/bin/envup\\n__restore\\n}\\n'\n                ;;\n        esac\n        exit 0\n    fi\n    exit 1\nfi\nif [ \"$1\" = bootout ]; then\n    if [ \"$ENVUP_TEST_MODE\" = fail_bootout ]; then\n        exit 1\n    fi\n    rm -f \"$ENVUP_TEST_STATE\"\n    exit 0\nfi\nif [ \"$1\" = bootstrap ]; then\n    : > \"$ENVUP_TEST_STATE\"\nfi\nexit 0\n",
            )
            .unwrap();
            let mut permissions = fs::metadata(&launchctl).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&launchctl, permissions).unwrap();
            let path = format!(
                "{}:{}:{}",
                Path::new(env!("CARGO_BIN_EXE_envup"))
                    .parent()
                    .unwrap()
                    .display(),
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            );
            Self {
                _directory: directory,
                home,
                config,
                log,
                state,
                path,
            }
        }

        fn command(&self) -> Command {
            let mut command = Command::cargo_bin("envup").unwrap();
            command
                .env("HOME", &self.home)
                .env("ENVUP_CONFIG_DIR", &self.config)
                .env("ENVUP_TEST_LOG", &self.log)
                .env("ENVUP_TEST_STATE", &self.state)
                .env("PATH", &self.path)
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("ZDOTDIR");
            command
        }

        fn plist(&self) -> PathBuf {
            self.home
                .join("Library/LaunchAgents/com.zhimingcool.envup.plist")
        }
    }

    #[test]
    fn status_json_is_single_key_value_free_and_zero_write() {
        let fixture = Fixture::new();
        let target = "ENVUP_STATUS_CLI_TARGET_7F3A9";
        let other = "ENVUP_STATUS_CLI_OTHER_7F3A9";
        fs::create_dir_all(&fixture.config).unwrap();
        fs::write(
            fixture.config.join("config.toml"),
            format!("version = 1\n[variables]\n{target} = \"nvim\"\n{other} = \"cli-secret-marker\"\n[sensitive]\n{other} = true\n[notes]\n{target} = \"cli-private-note\"\n"),
        )
        .unwrap();
        fs::write(
            fixture.config.join("state.toml"),
            format!("version = 1\nmanaged_keys = [\"{target}\", \"{other}\"]\ndirty = false\n"),
        )
        .unwrap();

        let output = fixture
            .command()
            .env(target, "nvim")
            .args(["status", target, "--json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let variables = status["variables"].as_array().unwrap();
        assert_eq!(variables.len(), 1);
        assert_eq!(variables[0]["key"], target);
        assert_eq!(variables[0]["config"], "present");
        assert_eq!(variables[0]["process"], "ok");
        assert_eq!(variables[0]["session"], "unknown");
        assert_eq!(variables[0]["pending"], false);
        assert_eq!(status["integration"]["ok"], false);
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!stdout.contains("nvim"));
        assert!(!stdout.contains(other));
        assert!(!stdout.contains("cli-secret-marker"));
        assert!(!stdout.contains("cli-private-note"));
        assert!(!fixture.config.join(".lock").exists());
    }

    #[test]
    fn set_uses_isolated_launchctl_and_restores_missing_agent() {
        let fixture = Fixture::new();
        fixture
            .command()
            .args(["set", "EDITOR", "nvim"])
            .assert()
            .success()
            .stdout(predicate::str::contains("EDITOR set"));

        let config = fs::read_to_string(fixture.config.join("config.toml")).unwrap();
        assert!(config.contains("EDITOR = \"nvim\""));
        let agent = fs::read_to_string(fixture.plist()).unwrap();
        assert!(agent.contains("com.zhimingcool.envup"));
        assert!(agent.contains("__restore"));
        let log = fs::read_to_string(&fixture.log).unwrap();
        assert!(log.contains("setenv EDITOR nvim"));
        assert!(log.contains("bootstrap gui/"));

        fs::remove_file(fixture.plist()).unwrap();
        fixture
            .command()
            .args(["list", "--issues"])
            .assert()
            .success()
            .stdout(predicate::str::contains("LaunchAgent is missing"));

        fixture.command().arg("sync").assert().success();
        assert!(fixture.plist().is_file());
        let log = fs::read_to_string(&fixture.log).unwrap();
        assert_eq!(log.matches("bootout").count(), 1);
        assert_eq!(log.matches("bootstrap").count(), 2);
    }

    #[test]
    fn custom_store_restarts_with_its_own_root_without_touching_default_service() {
        let fixture = Fixture::new();
        let regular = fixture
            .home
            .join("Library/LaunchAgents/com.zhimingcool.envup.plist");
        let root = fixture.config.join("dev & test");
        fs::create_dir_all(regular.parent().unwrap()).unwrap();
        fs::write(&regular, "unrelated").unwrap();
        fixture
            .command()
            .env("ENVUP_CONFIG_DIR", &root)
            .arg("sync")
            .assert()
            .success();
        assert_eq!(fs::read_to_string(&regular).unwrap(), "unrelated");
        let file = regular.with_file_name("com.zhimingcool.envup.custom.plist");
        let plist = fs::read_to_string(&file).unwrap();
        assert!(plist.contains("<key>ENVUP_CONFIG_DIR</key>"));
        assert!(plist.contains("dev &amp; test"));
        assert!(
            !fs::read_to_string(&fixture.log)
                .unwrap()
                .lines()
                .any(|s| s.ends_with("/com.zhimingcool.envup"))
        );
        assert!(plist.contains("<key>ENVUP_CONFIG_DIR</key>\n<string>"));
        for args in [vec!["sync"], vec!["uninstall", "--shell", "fish"]] {
            fixture
                .command()
                .env("ENVUP_CONFIG_DIR", fixture.config.join("different"))
                .args(args)
                .assert()
                .failure()
                .stderr(predicate::str::contains("different config directory"));
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), plist);
    }

    #[test]
    fn setup_installs_fish_and_platform_integration_without_duplicate_writes() {
        let fixture = Fixture::new();
        fixture
            .command()
            .args(["setup", "--shell", "fish"])
            .assert()
            .success()
            .stdout(predicate::str::contains("fish integration"))
            .stdout(predicate::str::contains("Restart your terminal"));

        let integration = fixture.home.join(".config/fish/conf.d/envup.fish");
        let contents = fs::read_to_string(&integration).unwrap();
        assert!(contents.contains("envup init fish | source"));
        assert!(fixture.plist().is_file());
        assert!(fixture.config.join("state.toml").is_file());

        fixture
            .command()
            .args(["setup", "--shell", "fish"])
            .assert()
            .success()
            .stdout(predicate::str::contains("already installed"));
        assert_eq!(fs::read_to_string(integration).unwrap(), contents);
        let log = fs::read_to_string(&fixture.log).unwrap();
        assert_eq!(log.matches("bootstrap").count(), 1);
    }

    #[test]
    fn bash_setup_loads_in_a_clean_login_shell() {
        let fixture = Fixture::new();
        fixture
            .command()
            .args(["setup", "--shell", "bash"])
            .assert()
            .success();
        assert!(fixture.home.join(".bashrc").is_file());
        assert!(fixture.home.join(".bash_profile").is_file());

        let output = ProcessCommand::new("/bin/bash")
            .args(["-l", "-c", "type -t envup"])
            .env_clear()
            .env("HOME", &fixture.home)
            .env("PATH", &fixture.path)
            .env("ENVUP_CONFIG_DIR", &fixture.config)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "function");
    }

    #[test]
    fn failed_reload_is_retried_after_plist_stops_changing() {
        let fixture = Fixture::new();
        fixture
            .command()
            .args(["set", "EDITOR", "nvim"])
            .assert()
            .success();
        let mut contents = fs::read_to_string(fixture.plist()).unwrap();
        contents.push('\n');
        fs::write(fixture.plist(), contents).unwrap();

        fixture
            .command()
            .env("ENVUP_TEST_MODE", "fail_bootout")
            .arg("sync")
            .assert()
            .failure()
            .stderr(predicate::str::contains("unload LaunchAgent"));
        fixture.command().arg("sync").assert().success();

        let log = fs::read_to_string(&fixture.log).unwrap();
        assert_eq!(log.matches("bootout").count(), 2);
        assert!(fixture.state.exists());
    }

    #[test]
    fn uninstall_retries_bootout_and_preserves_config() {
        let fixture = Fixture::new();
        fixture
            .command()
            .args(["setup", "--shell", "fish"])
            .assert()
            .success();
        fixture
            .command()
            .args(["set", "EDITOR", "nvim"])
            .assert()
            .success();
        let config_before = fs::read(fixture.config.join("config.toml")).unwrap();

        fixture
            .command()
            .env("ENVUP_TEST_MODE", "fail_bootout")
            .args(["uninstall", "--shell", "fish"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("envup uninstall"));
        assert!(fixture.plist().is_file());
        assert!(fixture.config.join("state.toml").is_file());

        fixture
            .command()
            .args(["uninstall", "--shell", "fish"])
            .assert()
            .success();
        fixture
            .command()
            .args(["uninstall", "--shell", "fish"])
            .assert()
            .success();
        assert!(!fixture.plist().exists());
        assert!(!fixture.home.join(".config/fish/conf.d/envup.fish").exists());
        assert!(!fixture.config.join("state.toml").exists());
        assert_eq!(
            fs::read(fixture.config.join("config.toml")).unwrap(),
            config_before
        );
        let log = fs::read_to_string(&fixture.log).unwrap();
        assert!(log.contains("unsetenv EDITOR"));
        assert!(log.matches("bootout").count() >= 2);
    }

    #[test]
    fn unmanaged_plist_blocks_uninstall_before_shell_changes() {
        let fixture = Fixture::new();
        fixture
            .command()
            .args(["setup", "--shell", "fish"])
            .assert()
            .success();
        let integration = fixture.home.join(".config/fish/conf.d/envup.fish");
        let before = fs::read(&integration).unwrap();
        fs::write(fixture.plist(), "<plist></plist>").unwrap();

        for args in [
            &["uninstall", "--shell", "fish", "--dry-run"][..],
            &["uninstall", "--shell", "fish"][..],
        ] {
            fixture
                .command()
                .args(args)
                .assert()
                .failure()
                .stderr(predicate::str::contains("unmanaged LaunchAgent"));
            assert_eq!(fs::read(&integration).unwrap(), before);
            assert_eq!(
                fs::read_to_string(fixture.plist()).unwrap(),
                "<plist></plist>"
            );
        }
    }

    #[test]
    fn unmanaged_plist_is_not_overwritten() {
        let fixture = Fixture::new();
        let plist = fixture.plist();
        fs::create_dir_all(plist.parent().unwrap()).unwrap();
        fs::write(&plist, "<plist></plist>").unwrap();
        fixture
            .command()
            .args(["set", "EDITOR", "nvim"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("unmanaged LaunchAgent"));
        assert_eq!(fs::read_to_string(plist).unwrap(), "<plist></plist>");
    }
}
