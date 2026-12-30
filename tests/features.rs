use std::fs;
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;

fn envup(root: &Path) -> Command {
    let mut command = Command::cargo_bin("envup").unwrap();
    command.env("ENVUP_CONFIG_DIR", root);
    command
}

#[test]
fn missing_secret_blocks_launch_and_previews_never_create_a_store() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("absent");
    for args in [
        &["secret", "list", "--json"][..],
        &["audit", "--json"],
        &["exec", "--dry-run", "--prompt", "ONE_TIME", "--", "demo"],
    ] {
        envup(&root).args(args).assert().success();
    }
    envup(&root)
        .args(["exec", "--secret", "UNREGISTERED", "--", "never-run"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not registered"));
    assert!(!root.exists());
}

#[test]
fn profile_diff_and_preview_are_value_free() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for name in ["dev", "prod"] {
        envup(root)
            .args(["profile", "create", name])
            .assert()
            .success();
        envup(root)
            .args([
                "profile",
                "set",
                name,
                "APP_MODE",
                &format!("fixture-{name}"),
            ])
            .assert()
            .success();
    }
    envup(root)
        .args(["diff", "dev", "prod"])
        .assert()
        .success()
        .stdout(predicate::str::contains("different"))
        .stdout(predicate::str::contains("fixture-").not());
    envup(root)
        .args(["exec", "--profile", "dev", "--dry-run", "--", "never-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("APP_MODE"))
        .stdout(predicate::str::contains("fixture-").not());
    envup(root)
        .arg("export")
        .assert()
        .success()
        .stdout(predicate::str::contains("fixture-").not());
}

#[test]
fn imports_and_templates_preserve_local_bindings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("config");
    let input = tmp.path().join("values.env");
    fs::write(
        &input,
        "EDITOR=nvim\nEMPTY=\nAPI_TOKEN=\"fixture-secret\"\n",
    )
    .unwrap();
    envup(&root)
        .args(["import", "dotenv"])
        .arg(&input)
        .args(["--dry-run", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("fixture-secret").not());
    assert!(!root.exists());
    envup(&root)
        .args(["secret", "link", "LOCAL_ONLY", "op://vault/item/field"])
        .assert()
        .success();
    envup(&root)
        .args(["import", "dotenv"])
        .arg(&input)
        .assert()
        .success();
    envup(&root)
        .args(["secret", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("LOCAL_ONLY"))
        .stdout(predicate::str::contains("vault").not());
    for format in ["toml", "json", "dotenv"] {
        let output = envup(&root)
            .args(["export", "--format", format, "--redacted"])
            .assert()
            .success()
            .stdout(predicate::str::contains("fixture-secret").not())
            .stdout(predicate::str::contains("LOCAL_ONLY").not())
            .get_output()
            .stdout
            .clone();
        let file = tmp.path().join(format);
        fs::write(&file, output).unwrap();
        envup(&root)
            .args(["import", format])
            .arg(&file)
            .assert()
            .failure();
    }
}

#[test]
fn ordinary_checks_and_migration_preview_are_value_free_and_do_not_create_locks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = "version = 1\n[variables]\nAPI_TOKEN='fixture-plaintext'\nEMPTY=''\n[sensitive]\nAPI_TOKEN=false\n[notes]\nAPI_TOKEN='fixture-note'\n[secrets.OLD]\nsource='op://fixture/item/field'\nexpires='2000-01-01'\n";
    fs::write(root.join("config.toml"), config).unwrap();
    fs::write(
        root.join("state.toml"),
        "version = 1\nmanaged_keys = ['STALE']\n",
    )
    .unwrap();
    for (args, exit, expected) in [
        (&["sync", "--dry-run", "--json"][..], 0, "STALE"),
        (
            &["secret", "migrate", "API_TOKEN", "--dry-run"],
            0,
            "API_TOKEN",
        ),
        (
            &["audit", "--fail-on-issues", "--json"],
            3,
            "possible_plaintext_secret",
        ),
        (&["check", "EMPTY", "--json"], 0, "configured"),
        (&["check", "MISSING", "--json"], 3, "missing"),
        (&["check", "--secret", "OLD", "--json"], 3, "expired"),
        (&["secret", "list", "--json"], 0, "expired"),
    ] {
        envup(root)
            .args(args)
            .assert()
            .code(exit)
            .stdout(predicate::str::contains(expected))
            .stdout(predicate::str::contains("fixture").not())
            .stderr(predicate::str::contains("fixture").not());
    }
    for args in [
        &["get", "OLD", "--reveal"][..],
        &["exec", "--secret", "OLD", "--", "never-run"],
        &["exec", "--clean", "--keep", "OLD", "--", "never-run"],
        &["secret", "set", "KEY", "fixture-forbidden"],
        &["secret", "set", "KEY", "--stdin", "--confirm"],
        &[
            "exec",
            "--secret",
            "KEY=fixture-forbidden",
            "--",
            "never-run",
        ],
        &[
            "exec",
            "--secret",
            "KEY=FIXTURE_FORBIDDEN",
            "--",
            "never-run",
        ],
    ] {
        envup(root)
            .args(args)
            .assert()
            .failure()
            .stdout("")
            .stderr(predicate::str::contains("fixture").not())
            .stderr(predicate::str::contains("FIXTURE_FORBIDDEN").not());
    }
    assert_eq!(
        fs::read_to_string(root.join("config.toml")).unwrap(),
        config
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn external_credentials_are_read_once_only_after_preflight_for_the_requested_child() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("store");
    let op = tmp.path().join("op");
    let calls = tmp.path().join("calls");
    let started = tmp.path().join("child-started");
    fs::write(&op, "#!/bin/sh\nprintf x >> \"$CALLS\"\n[ \"$3\" = op://vault/item/field ] || exit 7\nprintf 'fixture-raw\\n'\n").unwrap();
    fs::set_permissions(&op, fs::Permissions::from_mode(0o700)).unwrap();
    let invoke = |args: &[&str]| {
        let mut cmd = envup(&root);
        cmd.env_clear()
            .env("ENVUP_CONFIG_DIR", &root)
            .env("PATH", tmp.path())
            .env("CALLS", &calls)
            .env("PRIVATE_SOURCE", "fixture-inherited")
            .env("UNRELATED", "fixture-unrelated")
            .args(args);
        cmd
    };
    for args in [
        &["secret", "link", "PRIVATE_SOURCE", "op://vault/item/field"][..],
        &["profile", "create", "dev"],
        &["profile", "set", "dev", "MODE", "dev"],
        &["profile", "bind", "dev", "TOKEN", "PRIVATE_SOURCE"],
        &[
            "exec",
            "/bin/sh",
            "-c",
            r#"test -z "${PRIVATE_SOURCE+x}${MODE+x}${TOKEN+x}""#,
        ],
        &[
            "exec",
            "--profile",
            "dev",
            "--dry-run",
            "--json",
            "--",
            "never-run",
            "fixture-arg",
        ],
        &["secret", "status", "PRIVATE_SOURCE", "--json"],
    ] {
        invoke(args)
            .assert()
            .success()
            .stdout(predicate::str::contains("fixture").not());
    }
    invoke(&["check", "--profile", "dev", "--json"])
        .assert()
        .code(3)
        .stdout(predicate::str::contains("unknown"));
    for opts in [
        &["--profile", "dev", "--require", "ABSENT"][..],
        &["--profile", "dev", "--env", "TOKEN=fixture-conflict"],
        &["--secret", "UNRELATED=PRIVATE_SOURCE"],
        &[
            "--secret",
            "TOKEN=PRIVATE_SOURCE",
            "--stdin-from",
            "MISSING",
        ],
    ] {
        invoke(&["exec"])
            .args(opts)
            .args(["--", "/bin/sh", "-c", ": > \"$1\"", "sh"])
            .arg(&started)
            .assert()
            .failure()
            .stderr(predicate::str::contains("fixture").not());
    }
    assert!(!calls.exists());
    let script = r#"test "$MODE:$PLAIN" = dev:ok || exit 1
test -z "${PRIVATE_SOURCE+x}${UNRELATED+x}" || exit 2
test "$TOKEN" = 'fixture-raw
' || exit 3
IFS= read -r line && test "$line" = fixture-raw || exit 4
exit 17"#;
    invoke(&[
        "exec",
        "--clean",
        "--profile",
        "dev",
        "--env",
        "PLAIN=ok",
        "--require",
        "TOKEN,PLAIN",
        "--stdin-from",
        "PRIVATE_SOURCE",
        "--",
        "/bin/sh",
        "-c",
        script,
    ])
    .assert()
    .code(17)
    .stdout("")
    .stderr("");
    assert_eq!(fs::read_to_string(&calls).unwrap(), "x");
    invoke(&["secret", "link", "BAD", "op://vault/other/field"])
        .assert()
        .success();
    invoke(&["exec", "--secret", "BAD", "--", "/bin/sh", "-c", "exit 42"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("status 7"));
    assert_eq!(fs::read_to_string(&calls).unwrap(), "xx");
    assert!(!started.exists());
}
