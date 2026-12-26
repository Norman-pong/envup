#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use assert_cmd::Command;
    use predicates::prelude::*;

    #[test]
    fn set_uses_isolated_systemctl_and_environment_file() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let config = directory.path().join("config");
        let bin = directory.path().join("bin");
        let log = directory.path().join("systemctl.log");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let systemctl = bin.join("systemctl");
        fs::write(
            &systemctl,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$ENVUP_TEST_LOG\"\nif [ \"$2\" = daemon-reload ] && [ \"$ENVUP_TEST_MODE\" = fail_reload ]; then\n    exit 1\nfi\nexit 0\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&systemctl).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&systemctl, permissions).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        let mut command = Command::cargo_bin("envup").unwrap();
        command
            .env("HOME", &home)
            .env("ENVUP_CONFIG_DIR", &config)
            .env("ENVUP_TEST_LOG", &log)
            .env("PATH", &path)
            .args(["set", "EDITOR", "nvim"])
            .assert()
            .success()
            .stdout(predicate::str::contains("EDITOR set"));

        let config_contents = fs::read_to_string(config.join("config.toml")).unwrap();
        assert!(config_contents.contains("EDITOR = \"nvim\""));
        let environment =
            fs::read_to_string(directory.path().join("environment.d/60-envup.conf")).unwrap();
        assert_eq!(environment, "EDITOR=\"nvim\"\n");
        let log = fs::read_to_string(log).unwrap();
        assert!(log.contains("--user set-environment EDITOR=nvim"));
        assert!(log.contains("--user daemon-reload"));
    }

    #[test]
    fn status_json_is_value_free_scoped_and_zero_write() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config");
        let bin = directory.path().join("bin");
        let log = directory.path().join("systemctl.log");
        let environment = directory.path().join("environment.d/60-envup.conf");
        let target = "ENVUP_STATUS_LINUX_TARGET_7F3A9";
        let other = "ENVUP_STATUS_LINUX_OTHER_7F3A9";
        let target_value = "linux-status-value-marker";
        let other_value = "linux-status-other-secret";
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(environment.parent().unwrap()).unwrap();
        let systemctl = bin.join("systemctl");
        fs::write(
            &systemctl,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$ENVUP_TEST_LOG\"\nif [ \"$2\" = show-environment ]; then\n    printf '%s\\n' \"$ENVUP_TEST_SESSION\"\n    exit 0\nfi\nexit 9\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&systemctl).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&systemctl, permissions).unwrap();
        fs::write(
            config.join("config.toml"),
            format!("version = 1\n[variables]\n{target} = \"{target_value}\"\n{other} = \"{other_value}\"\n[notes]\n{target} = \"linux-private-note\"\n"),
        )
        .unwrap();
        fs::write(
            config.join("state.toml"),
            format!("version = 1\nmanaged_keys = [\"{target}\", \"{other}\"]\ndirty = false\n"),
        )
        .unwrap();
        fs::write(
            &environment,
            format!("{other}=\"{other_value}\"\n{target}=\"{target_value}\"\n"),
        )
        .unwrap();
        let snapshots = [
            fs::read(config.join("config.toml")).unwrap(),
            fs::read(config.join("state.toml")).unwrap(),
            fs::read(&environment).unwrap(),
        ];
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let command = || {
            let mut command = Command::cargo_bin("envup").unwrap();
            command
                .env("ENVUP_CONFIG_DIR", &config)
                .env("ENVUP_TEST_LOG", &log)
                .env("ENVUP_TEST_SESSION", format!("{target}={target_value}"))
                .env("PATH", &path)
                .env(target, target_value)
                .env_remove(other);
            command
        };

        let output = command()
            .args(["status", target, "--json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["platform"], "systemd");
        assert_eq!(status["integration"]["ok"], true);
        assert_eq!(status["issues"], false);
        assert_eq!(status["variables"].as_array().unwrap().len(), 1);
        assert_eq!(status["variables"][0]["key"], target);
        assert_eq!(status["variables"][0]["process"], "ok");
        assert_eq!(status["variables"][0]["session"], "ok");
        assert_eq!(status["variables"][0]["pending"], false);
        let stdout = String::from_utf8(output.stdout).unwrap();
        for forbidden in [other, target_value, other_value, "linux-private-note"] {
            assert!(!stdout.contains(forbidden), "{stdout}");
        }

        let output = command().args(["status", "--json"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["issues"], true);
        assert_eq!(status["variables"].as_array().unwrap().len(), 2);
        let stdout = String::from_utf8(output.stdout).unwrap();
        for forbidden in [target_value, other_value, "linux-private-note"] {
            assert!(!stdout.contains(forbidden), "{stdout}");
        }
        assert_eq!(fs::read(config.join("config.toml")).unwrap(), snapshots[0]);
        assert_eq!(fs::read(config.join("state.toml")).unwrap(), snapshots[1]);
        assert_eq!(fs::read(&environment).unwrap(), snapshots[2]);
        assert!(!config.join(".lock").exists());
        assert_eq!(
            fs::read_to_string(log).unwrap(),
            "--user show-environment\n--user show-environment\n--user show-environment\n"
        );
    }

    #[test]
    fn failed_generator_reload_is_retried_when_file_is_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let config = directory.path().join("config");
        let bin = directory.path().join("bin");
        let log = directory.path().join("systemctl.log");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let systemctl = bin.join("systemctl");
        fs::write(
            &systemctl,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$ENVUP_TEST_LOG\"\nif [ \"$2\" = daemon-reload ] && [ \"$ENVUP_TEST_MODE\" = fail_reload ]; then\n    exit 1\nfi\nexit 0\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&systemctl).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&systemctl, permissions).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        let mut command = Command::cargo_bin("envup").unwrap();
        command
            .env("HOME", &home)
            .env("ENVUP_CONFIG_DIR", &config)
            .env("ENVUP_TEST_LOG", &log)
            .env("ENVUP_TEST_MODE", "fail_reload")
            .env("PATH", &path)
            .args(["set", "EDITOR", "nvim"])
            .assert()
            .failure();

        let mut command = Command::cargo_bin("envup").unwrap();
        command
            .env("HOME", &home)
            .env("ENVUP_CONFIG_DIR", &config)
            .env("ENVUP_TEST_LOG", &log)
            .env("PATH", &path)
            .arg("sync")
            .assert()
            .success();
        let log = fs::read_to_string(log).unwrap();
        assert_eq!(log.matches("daemon-reload").count(), 2);
    }

    #[test]
    fn uninstall_retries_reload_after_environment_file_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let config = directory.path().join("config");
        let bin = directory.path().join("bin");
        let log = directory.path().join("systemctl.log");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let systemctl = bin.join("systemctl");
        fs::write(
            &systemctl,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$ENVUP_TEST_LOG\"\nif [ \"$2\" = daemon-reload ] && [ \"$ENVUP_TEST_MODE\" = fail_reload ]; then\n    exit 1\nfi\nexit 0\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&systemctl).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&systemctl, permissions).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let command = || {
            let mut command = Command::cargo_bin("envup").unwrap();
            command
                .env("HOME", &home)
                .env("ENVUP_CONFIG_DIR", &config)
                .env("ENVUP_TEST_LOG", &log)
                .env("PATH", &path);
            command
        };

        command().args(["set", "EDITOR", "nvim"]).assert().success();
        let config_before = fs::read(config.join("config.toml")).unwrap();
        command()
            .env("ENVUP_TEST_MODE", "fail_reload")
            .args(["uninstall", "--shell", "bash"])
            .assert()
            .failure();
        assert!(
            !directory
                .path()
                .join("environment.d/60-envup.conf")
                .exists()
        );
        assert!(config.join("state.toml").is_file());

        command()
            .args(["uninstall", "--shell", "bash"])
            .assert()
            .success();
        assert!(!config.join("state.toml").exists());
        assert_eq!(fs::read(config.join("config.toml")).unwrap(), config_before);
        let log = fs::read_to_string(log).unwrap();
        assert!(log.contains("--user unset-environment EDITOR"));
        assert!(log.matches("daemon-reload").count() >= 3);
    }
}
