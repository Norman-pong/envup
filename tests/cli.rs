use std::fs;

use assert_cmd::Command;
use predicates::prelude::*;

fn envup() -> Command {
    Command::cargo_bin("envup").unwrap()
}

fn complete(config_dir: &std::path::Path, words: &[&str]) -> std::process::Output {
    envup()
        .env("ENVUP_CONFIG_DIR", config_dir)
        .env("ENVUP_COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .args(["--", "envup"])
        .args(words)
        .output()
        .unwrap()
}

#[test]
fn help_version_and_shell_init_are_available() {
    envup()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Manage local environments and credentials",
        ))
        .stdout(predicate::str::contains("\n  status"));
    envup()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "envup {}",
            env!("CARGO_PKG_VERSION")
        )));

    for shell in ["fish", "bash", "zsh", "powershell", "pwsh"] {
        envup()
            .args(["init", shell])
            .assert()
            .success()
            .stdout(predicate::str::contains("__shell"));
    }
}

#[test]
fn version_subcommand_matches_builtin_flags_without_config() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config");
    let expected = format!("envup {}\n", env!("CARGO_PKG_VERSION"));
    for argument in ["--version", "-V", "version"] {
        envup()
            .env("ENVUP_CONFIG_DIR", &config)
            .arg(argument)
            .assert()
            .success()
            .stdout(expected.clone())
            .stderr("");
    }
    assert!(!config.exists());

    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.toml"), "invalid = true\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config)
        .arg("version")
        .assert()
        .success()
        .stdout(expected)
        .stderr("");
    assert!(!config.join(".lock").exists());
}

#[test]
fn status_invalid_key_json_errors_without_store_writes() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config");
    let output = envup()
        .env("ENVUP_CONFIG_DIR", &config)
        .args(["status", "BAD-KEY", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["schema"], 1);
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"]["code"], "operation_failed");
    assert!(!config.exists());
}

#[test]
fn status_invalid_store_is_value_free_and_does_not_create_lock() {
    let directory = tempfile::tempdir().unwrap();
    let cases = [
        (
            "config.toml",
            "version = \"status-version-secret\"\n",
            "status-version-secret",
        ),
        (
            "config.toml",
            "version = 1\n[variables]\nAPI_TOKEN = 123456789\n",
            "123456789",
        ),
        (
            "config.toml",
            "version = 1\n[variables]\nAPI_TOKEN = [\"status-invalid-secret-marker\"]\n",
            "status-invalid-secret-marker",
        ),
        (
            "config.toml",
            "version = 1\n[variables]\nAPI_TOKEN = \"value\"\n[sensitive]\nAPI_TOKEN = \"status-sensitive-secret\"\n",
            "status-sensitive-secret",
        ),
        (
            "config.toml",
            "version = 1\n[variables]\nAPI_TOKEN = \"value\"\n[notes]\nAPI_TOKEN = 987654321\n",
            "987654321",
        ),
        (
            "state.toml",
            "version = \"status-state-version-secret\"\n",
            "status-state-version-secret",
        ),
        (
            "state.toml",
            "version = 1\ndirty = \"status-state-dirty-secret\"\n",
            "status-state-dirty-secret",
        ),
        (
            "state.toml",
            "version = 1\nmanaged_keys = \"status-state-keys-secret\"\n",
            "status-state-keys-secret",
        ),
    ];

    for (index, (file, contents, secret)) in cases.into_iter().enumerate() {
        let config = directory.path().join(format!("config-{index}"));
        fs::create_dir_all(&config).unwrap();
        let path = config.join(file);
        fs::write(&path, contents).unwrap();

        let output = envup()
            .env("ENVUP_CONFIG_DIR", &config)
            .args(["status", "--json"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["ok"], false);
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("at byte "), "{message}");
        assert!(
            message.contains("check the document syntax and schema"),
            "{message}"
        );
        let rendered = String::from_utf8_lossy(&output.stderr);
        assert!(!rendered.contains(secret), "{output:?}");
        assert!(!config.join(".lock").exists(), "{output:?}");
    }
}

#[test]
fn setup_is_the_public_installation_entrypoint() {
    envup()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("setup"))
        .stdout(predicate::str::contains("\n  init").not());

    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let config = directory.path().join("config");
    envup()
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("ENVUP_CONFIG_DIR", &config)
        .args(["setup", "--shell", "fish", "--dry-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Dry run: no changes made"))
        .stdout(predicate::str::contains("Would create fish integration"));
    assert!(!home.exists());
    assert!(!config.exists());
}

#[test]
fn completion_separates_ordinary_keys_and_secret_names_without_exposing_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    fs::create_dir_all(&config_dir).unwrap();
    let contents = "version = 1\n\n[variables]\nEDITOR = \"completion-editor-value\"\nAPI_TOKEN = \"completion-secret-token\"\nEMPTY = \"\"\n\n[sensitive]\nAPI_TOKEN = true\n\n[notes]\nEDITOR = \"completion-private-note\"\n\n[secrets.API_PRIVATE]\nsource = 'op://fixture/item/field'\nnote = 'fixture-note'\n";
    fs::write(config_dir.join("config.toml"), contents).unwrap();
    fs::write(
        config_dir.join("state.toml"),
        "version = 1\nmanaged_keys = [\"REMOVED\"]\ndirty = false\n",
    )
    .unwrap();

    for command in [&["get"][..], &["unset"], &["secret", "migrate"]] {
        let output = complete(&config_dir, &[command, &[""]].concat());
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            stdout
                .lines()
                .filter(|line| !line.starts_with('-'))
                .collect::<Vec<_>>(),
            ["API_TOKEN", "EDITOR", "EMPTY"],
            "{command:?}"
        );
        let output = complete(&config_dir, &[command, &["ED"]].concat());
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(output.stdout, b"EDITOR");
    }
    let contents = format!(
        "{contents}[environments.dev.variables]\nMODE='fiction-scoped-value'\n[environments.dev.secrets]\nTOKEN='API_PRIVATE'\n"
    );
    fs::write(config_dir.join("config.toml"), &contents).unwrap();
    let output = complete(&config_dir, &["status", ""]);
    assert!(output.status.success() && output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('-'))
            .collect::<Vec<_>>(),
        [
            "API_PRIVATE",
            "API_TOKEN",
            "EDITOR",
            "EMPTY",
            "MODE",
            "TOKEN"
        ]
    );
    for command in [
        ["secret", "unset"],
        ["secret", "status"],
        ["exec", "--secret"],
        ["exec", "--stdin-from"],
    ] {
        let output = complete(&config_dir, &[command[0], command[1], "API_"]);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(output.stdout, b"API_PRIVATE", "{command:?}");
    }
    assert_eq!(
        fs::read_to_string(config_dir.join("config.toml")).unwrap(),
        contents
    );
    assert!(!config_dir.join(".lock").exists());
}

#[test]
fn key_completion_is_quiet_and_side_effect_free_for_config_errors() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");

    let check_empty = || {
        for words in [
            &["get", "A"][..],
            &["unset", "A"],
            &["secret", "unset", "A"],
        ] {
            let output = complete(&config_dir, words);
            assert!(output.status.success(), "{output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
        }
    };
    check_empty();
    assert!(!config_dir.exists());

    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        "version = 1\n[variables]\nAPI_TOKEN = [\"invalid-completion-secret\"]\n",
    )
    .unwrap();
    check_empty();
    assert!(!config_dir.join(".lock").exists());

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "API_TOKEN"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid config"))
        .stderr(predicate::str::contains("invalid-completion-secret").not());
}

#[test]
fn get_supports_safe_json_and_exact_output() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        "version = 1\n\n[variables]\nEDITOR = \"nvim\"\nAPI_TOKEN = \"abcdefghijklmnop\"\nEMPTY = \"\"\nMULTILINE = \"a\\nb\"\n",
    )
    .unwrap();

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "EDITOR"])
        .assert()
        .success()
        .stdout("nvim\n");
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "API_TOKEN"])
        .assert()
        .success()
        .stdout("abcd****mnop\n");
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "EMPTY"])
        .assert()
        .success()
        .stdout("<empty>\n");
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "EMPTY", "--reveal"])
        .assert()
        .success()
        .stdout("");
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "MULTILINE", "--reveal"])
        .assert()
        .success()
        .stdout("a\nb");

    let output = envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "API_TOKEN", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["value"], "abcd****mnop");
    assert_eq!(json["sensitive"], true);
    assert_eq!(json["revealed"], false);

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["get", "MISSING", "--json"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("\"code\":\"key_not_found\""));
}

#[cfg(unix)]
#[test]
fn exec_uses_authoritative_environment_and_returns_child_status() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        "version = 1\n\n[variables]\nEDITOR = \"from-config\"\nEMPTY = \"\"\n",
    )
    .unwrap();
    fs::write(
        config_dir.join("state.toml"),
        "version = 1\nmanaged_keys = [\"OLD\"]\ndirty = false\n",
    )
    .unwrap();
    let script = r#"test "$EDITOR" = from-config && test "${EMPTY+x}" = x && test "$EMPTY" = '' && test "${OLD+x}" != x && test "$UNRELATED" = keep || exit 9
exit 23
"#;
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .env("EDITOR", "from-shell")
        .env("OLD", "stale")
        .env("UNRELATED", "keep")
        .args(["exec", "--", "/bin/sh", "-c", script])
        .assert()
        .code(23);
}

#[test]
fn import_dry_run_is_side_effect_free_and_reports_json() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory.path().join("env-vars.fish");
    fs::write(&source, "fish_add_path /example\nset -gx EDITOR nvim\n").unwrap();

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--skip-path", "--dry-run"])
        .arg(&source)
        .assert()
        .success()
        .stdout(predicate::str::contains("Would import 1 variable"))
        .stderr(predicate::str::contains("skipped fish_add_path"));
    assert!(!config_dir.exists());

    let output = envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--skip-path", "--dry-run", "--json"])
        .arg(&source)
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["added"], 1);
    assert_eq!(json["warnings"].as_array().unwrap().len(), 1);
    assert!(!config_dir.exists());

    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        "version = 1\n\n[variables]\nEDITOR = \"other\"\n",
    )
    .unwrap();
    let output = envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--skip-path", "--dry-run", "--json"])
        .arg(&source)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["conflicts"][0]["code"], "import_conflict");
    assert!(!config_dir.join(".lock").exists());
    assert!(
        fs::read_to_string(config_dir.join("config.toml"))
            .unwrap()
            .contains("other")
    );

    fs::write(&source, "set -gx HOME_COPY \"$HOME\"\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--dry-run", "--json"])
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("\"code\":\"dynamic_expansion\""));
    assert!(!config_dir.join(".lock").exists());

    fs::write(&source, "export V==ls\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "zsh", "--dry-run", "--json"])
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("\"code\":\"dynamic_expansion\""));
    assert!(!config_dir.join(".lock").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn import_json_accepts_non_utf8_paths() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory
        .path()
        .join(OsString::from_vec(vec![b'e', b'n', b'v', 0x80]));
    fs::write(&source, "set -gx EDITOR nvim\n").unwrap();

    let output = envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--dry-run", "--json"])
        .arg(&source)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(json["path"].is_string());
    assert!(!config_dir.exists());

    let output = envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--json"])
        .arg(&source)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(json["path"].is_string());
    assert!(
        fs::read_to_string(config_dir.join("config.toml"))
            .unwrap()
            .contains("EDITOR = \"nvim\"")
    );
}

#[test]
fn uninstall_dry_run_creates_no_files() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let config = directory.path().join("config");
    let mut command = envup();
    command
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("ENVUP_CONFIG_DIR", &config);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let bin = directory.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let launchctl = bin.join("launchctl");
        fs::write(&launchctl, "#!/bin/sh\nexit 1\n").unwrap();
        let mut permissions = fs::metadata(&launchctl).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&launchctl, permissions).unwrap();
        command.env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
    }
    command
        .args(["uninstall", "--shell", "fish", "--dry-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Dry run: no changes made"));
    assert!(!home.exists());
    assert!(!config.exists());
}

#[test]
fn fish_import_writes_only_the_selected_config_directory() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory.path().join("env-vars.fish");
    fs::write(
        &source,
        "set -gx EDITOR nvim\nset -gx EMPTY ''\nset -gx SPACED hello\\ world\nset -gx DOUBLE \"hello world\"\nset -gx LITERAL \"\\$HOME\"\n",
    )
    .unwrap();

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish"])
        .arg(&source)
        .assert()
        .success()
        .stdout(predicate::str::contains("Imported 5 variables"));

    let config = fs::read_to_string(config_dir.join("config.toml")).unwrap();
    assert!(config.contains("EDITOR = \"nvim\""));
    assert!(config.contains("EMPTY = \"\""));
    assert!(config.contains("SPACED = \"hello world\""));
    assert!(config.contains("DOUBLE = \"hello world\""));
    assert!(config.contains("LITERAL = \"$HOME\""));
    assert!(!directory.path().join("Library").exists());
}

#[test]
fn import_uses_shell_subcommands_and_rejects_legacy_entry() {
    envup()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("import-fish").not());
    envup()
        .args(["import", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("fish"))
        .stdout(predicate::str::contains("bash"))
        .stdout(predicate::str::contains("zsh"));

    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory.path().join("env-vars.fish");
    fs::write(&source, "set -gx EDITOR nvim\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .arg("import-fish")
        .arg(&source)
        .assert()
        .failure();
    assert!(!config_dir.exists());
}

#[test]
fn bash_and_zsh_imports_write_literal_values() {
    for shell in ["bash", "zsh"] {
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("config");
        let source = directory.path().join(format!("env-vars.{shell}"));
        fs::write(
            &source,
            "export EDITOR=nvim\nexport EMPTY=\nexport QUOTED=\"hello world\"\nexport LITERAL='$HOME'\n",
        )
        .unwrap();

        envup()
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .args(["import", shell])
            .arg(&source)
            .assert()
            .success()
            .stdout(predicate::str::contains("Imported 4 variables"));

        let config = fs::read_to_string(config_dir.join("config.toml")).unwrap();
        assert!(config.contains("EDITOR = \"nvim\""));
        assert!(config.contains("EMPTY = \"\""));
        assert!(config.contains("QUOTED = \"hello world\""));
        assert!(config.contains("LITERAL = \"$HOME\""));
    }
}

#[test]
fn fish_import_skip_path_is_explicit_idempotent_and_reported() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory.path().join("env-vars.fish");
    fs::write(
        &source,
        "fish_add_path /example\nset -gx EDITOR nvim\nfish_add_path --prepend '/other path'\n",
    )
    .unwrap();

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish"])
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("line 1"))
        .stderr(predicate::str::contains("--skip-path"));
    assert!(!config_dir.join("config.toml").exists());

    for _ in 0..2 {
        envup()
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .args(["import", "fish", "--skip-path"])
            .arg(&source)
            .assert()
            .success()
            .stderr(predicate::str::contains(
                "Warning: skipped fish_add_path on line 1",
            ))
            .stderr(predicate::str::contains(
                "Warning: skipped fish_add_path on line 3",
            ))
            .stdout(predicate::str::contains("Imported 1 variable into config"));
    }

    let config = fs::read_to_string(config_dir.join("config.toml")).unwrap();
    assert!(config.contains("EDITOR = \"nvim\""));
    assert!(!config.contains("PATH ="));
}

#[test]
fn fish_import_skip_path_rejects_compound_commands_without_writing() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory.path().join("env-vars.fish");
    fs::write(
        &source,
        "set -gx EDITOR nvim\nfish_add_path /example; set -gx OTHER value\n",
    )
    .unwrap();

    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish", "--skip-path"])
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("line 2"))
        .stderr(predicate::str::contains("compound"));
    assert!(!config_dir.join("config.toml").exists());
}

#[test]
fn import_conflicts_do_not_replace_existing_values_or_echo_new_secrets() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("config");
    let source = directory.path().join("env-vars.fish");
    fs::write(&source, "set -gx API_TOKEN first-example\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish"])
        .arg(&source)
        .assert()
        .success();

    fs::write(&source, "set -gx API_TOKEN replacement-secret\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .args(["import", "fish"])
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("import conflict for API_TOKEN"))
        .stderr(predicate::str::contains("replacement-secret").not());
    let config = fs::read_to_string(config_dir.join("config.toml")).unwrap();
    assert!(config.contains("first-example"));
}

#[test]
fn toml_export_and_import_work_through_the_real_cli() {
    let directory = tempfile::tempdir().unwrap();
    let source_config = directory.path().join("source-config");
    let target_config = directory.path().join("target-config");
    fs::create_dir_all(&source_config).unwrap();
    fs::write(
        source_config.join("config.toml"),
        "version = 1\n\n[variables]\nEDITOR = \"nvim\"\nLOCAL = \"keep\"\nAPI_TOKEN = \"example-token-value\"\n\n[sensitive]\nAPI_TOKEN = true\n\n[notes]\nEDITOR = \"Default editor\"\n",
    )
    .unwrap();

    let output = envup()
        .env("ENVUP_CONFIG_DIR", &source_config)
        .arg("export")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let exported: envup::config::Config =
        toml::from_str(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    assert_eq!(exported.variables["API_TOKEN"], "example-token-value");
    assert_eq!(exported.notes["EDITOR"], "Default editor");
    let source = directory.path().join("backup.toml");
    fs::write(&source, &output.stdout).unwrap();

    let output = envup()
        .env("ENVUP_CONFIG_DIR", &target_config)
        .args(["import", "toml", "--dry-run", "--json"])
        .arg(&source)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["mode"], "merge");
    assert_eq!(json["added"], 3);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("example-token-value"));
    assert!(!target_config.exists());

    envup()
        .env("ENVUP_CONFIG_DIR", &target_config)
        .args(["import", "toml"])
        .arg(&source)
        .assert()
        .success()
        .stdout(predicate::str::contains("3 added"));
    let imported: envup::config::Config =
        toml::from_str(&fs::read_to_string(target_config.join("config.toml")).unwrap()).unwrap();
    assert_eq!(imported, exported);
    assert!(!target_config.join("state.toml").exists());

    fs::write(
        &source,
        "version = 1\n\n[variables]\nEDITOR = \"zed\"\n\n[notes]\nEDITOR = \"Imported editor\"\n",
    )
    .unwrap();
    let output = envup()
        .env("ENVUP_CONFIG_DIR", &target_config)
        .args(["import", "toml", "--merge", "--dry-run", "--json"])
        .arg(&source)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["conflicts"][0]["key"], "EDITOR");

    envup()
        .env("ENVUP_CONFIG_DIR", &target_config)
        .args(["import", "toml", "--merge", "--force"])
        .arg(&source)
        .assert()
        .success()
        .stdout(predicate::str::contains("1 changed"));
    let merged: envup::config::Config =
        toml::from_str(&fs::read_to_string(target_config.join("config.toml")).unwrap()).unwrap();
    assert_eq!(merged.variables["EDITOR"], "zed");
    assert_eq!(merged.variables["LOCAL"], "keep");
    assert_eq!(merged.notes["EDITOR"], "Imported editor");
}

#[test]
fn invalid_toml_import_does_not_echo_values_or_create_config() {
    let directory = tempfile::tempdir().unwrap();
    let target_config = directory.path().join("target-config");
    let source = directory.path().join("invalid.toml");
    fs::write(
        &source,
        "version = 1\n[variables]\nAPI_TOKEN = \"fiction-secret-do-not-echo\"\ninvalid =\n",
    )
    .unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &target_config)
        .args(["import", "toml", "--dry-run", "--json"])
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid_import_config"))
        .stderr(predicate::str::contains("fiction-secret-do-not-echo").not());
    assert!(!target_config.exists());
}

#[test]
fn invalid_toml_types_do_not_echo_scalar_values() {
    let directory = tempfile::tempdir().unwrap();
    let cases = [
        ("version = 1\n[variables]\nAPI_TOKEN = 12345\n", "12345"),
        (
            "version = 1\n[variables]\nAPI_TOKEN = [\"fiction-array-secret\"]\n",
            "fiction-array-secret",
        ),
        (
            "version = 1\n[variables]\nAPI_TOKEN = \"fiction-value\"\n[sensitive]\nAPI_TOKEN = \"fiction-sensitive-secret\"\n",
            "fiction-sensitive-secret",
        ),
        (
            "version = 1\n[variables]\nAPI_TOKEN = \"fiction-value\"\n[notes]\nAPI_TOKEN = 67890\n",
            "67890",
        ),
    ];

    for (index, (contents, secret)) in cases.into_iter().enumerate() {
        let source = directory.path().join(format!("invalid-{index}.toml"));
        fs::write(&source, contents).unwrap();
        for dry_run in [false, true] {
            let target_config = directory.path().join(format!("target-{index}-{dry_run}"));
            let mut command = envup();
            command
                .env("ENVUP_CONFIG_DIR", &target_config)
                .args(["import", "toml", "--json"])
                .arg(&source);
            if dry_run {
                command.arg("--dry-run");
            }
            let output = command.output().unwrap();
            assert!(!output.status.success(), "{output:?}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("invalid_import_config"), "{output:?}");
            assert!(!stdout.contains(secret), "{output:?}");
            assert!(!stderr.contains(secret), "{output:?}");
            if dry_run {
                assert!(!target_config.exists(), "{output:?}");
            } else {
                assert!(!target_config.join("config.toml").exists());
                let audit = fs::read_to_string(target_config.join("audit.jsonl")).unwrap();
                assert!(audit.contains("invalid_import_config") && !audit.contains(secret));
                assert_eq!(fs::read_dir(&target_config).unwrap().count(), 1);
            }
        }
    }
}

#[test]
fn shell_protocol_displays_help_without_mixing_it_into_payload() {
    let directory = tempfile::tempdir().unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", directory.path())
        .args(["__shell", "bash", "set", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("Usage:"));
}

#[test]
fn shell_protocol_invalid_arguments_do_not_echo_values() {
    let directory = tempfile::tempdir().unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", directory.path())
        .args([
            "__shell",
            "bash",
            "set",
            "API_TOKEN",
            "actual-secret-value",
            "extra",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("actual-secret-value").not());
}

#[test]
fn base64_shell_protocol_is_powershell_only() {
    let directory = tempfile::tempdir().unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", directory.path())
        .args(["__shell-base64", "bash"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("only supported for PowerShell"));
}

#[test]
fn share_preview_and_noninteractive_denial_leave_policy_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cfg =
        "version=1\n[secrets.FIXTURE_TOKEN]\nsource='native:11111111111111111111111111111111'\n";
    fs::write(root.join("config.toml"), cfg).unwrap();
    for mode in ["share", "unshare"] {
        envup()
            .env("ENVUP_CONFIG_DIR", root)
            .args(["secret", mode, "FIXTURE_TOKEN", "--dry-run"])
            .assert()
            .success()
            .stdout(predicate::str::contains("native:").not());
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    envup()
        .env("ENVUP_CONFIG_DIR", root)
        .args(["secret", "share", "FIXTURE_TOKEN"])
        .write_stdin("FIXTURE_TOKEN\nREGISTRY\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("interactive terminal"));
    assert_eq!(fs::read_to_string(root.join("config.toml")).unwrap(), cfg);
    assert!(!root.join("state.toml").exists());
    envup()
        .env("ENVUP_CONFIG_DIR", root)
        .args(["audit", "--resource", "FIXTURE_TOKEN", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("secret.share"))
        .stdout(predicate::str::contains("terminal_required"))
        .stdout(predicate::str::contains("native:").not());
}
