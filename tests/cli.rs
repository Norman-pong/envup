use std::fs;

use assert_cmd::Command;
use predicates::prelude::*;

fn envup() -> Command {
    Command::cargo_bin("envup").unwrap()
}

#[test]
fn help_version_and_shell_init_are_available() {
    envup()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Synchronize environment variables",
        ));
    envup()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("envup 0.2.0"));

    for shell in ["fish", "bash", "zsh", "powershell", "pwsh"] {
        envup()
            .args(["init", shell])
            .assert()
            .success()
            .stdout(predicate::str::contains("__shell"));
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
        .arg("import-fish")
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
        .arg("import-fish")
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("line 1"))
        .stderr(predicate::str::contains("--skip-path"));
    assert!(!config_dir.join("config.toml").exists());

    for _ in 0..2 {
        envup()
            .env("ENVUP_CONFIG_DIR", &config_dir)
            .args(["import-fish", "--skip-path"])
            .arg(&source)
            .assert()
            .success()
            .stdout(predicate::str::contains(
                "Warning: skipped fish_add_path on line 1",
            ))
            .stdout(predicate::str::contains(
                "Warning: skipped fish_add_path on line 3",
            ))
            .stdout(predicate::str::contains("Imported 1 variables"));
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
        .args(["import-fish", "--skip-path"])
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
        .arg("import-fish")
        .arg(&source)
        .assert()
        .success();

    fs::write(&source, "set -gx API_TOKEN replacement-secret\n").unwrap();
    envup()
        .env("ENVUP_CONFIG_DIR", &config_dir)
        .arg("import-fish")
        .arg(&source)
        .assert()
        .failure()
        .stderr(predicate::str::contains("import conflict for API_TOKEN"))
        .stderr(predicate::str::contains("replacement-secret").not());
    let config = fs::read_to_string(config_dir.join("config.toml")).unwrap();
    assert!(config.contains("first-example"));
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
