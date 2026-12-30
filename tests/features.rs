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
