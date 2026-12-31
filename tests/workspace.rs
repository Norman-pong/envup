#![cfg(unix)]

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;

fn cli(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::cargo_bin("envup").unwrap();
    command
        .env("ENVUP_CONFIG_DIR", root)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("APPDATA", root)
        .env("XDG_CONFIG_HOME", root)
        .env_remove("ENVUP_COMPLETE")
        .args(args);
    command
}

fn run(root: &Path, args: &[&str]) -> String {
    String::from_utf8(
        cli(root, args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
}

#[test]
fn declared_agents_receive_only_requested_resources_and_revocation_is_independent() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    let op = tmp.path().join("op");
    let calls = tmp.path().join("calls");
    fs::write(
        &op,
        r#"#!/bin/sh
echo x >> "$CALLS"
case "$3" in
  */shared/*) printf fiction-shared ;;
  */alice/*) printf fiction-token-a ;;
  */bob/*) printf fiction-token-b ;;
  *) exit 9 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&op, fs::Permissions::from_mode(0o755)).unwrap();
    run(&root, &["set", "LEVEL", "test", "--env", "dev"]);
    run(&root, &["env", "create", "prod/A"]);
    for (name, item) in [("SHARED", "shared"), ("A_KEY", "alice"), ("B_KEY", "bob")] {
        run(
            &root,
            &[
                "secret",
                "link",
                name,
                &format!("op://fiction/{item}/key"),
                "--env",
                "dev",
            ],
        );
    }
    run(
        &root,
        &[
            "secret",
            "link",
            "PROTECTED",
            "op://fiction/manual/key",
            "--manual",
        ],
    );
    run(&root, &["env", "bind", "dev", "COMMON", "SHARED"]);
    cli(
        &root,
        &["set", "COMMON", "fiction", "--env", "dev", "--project", "A"],
    )
    .assert()
    .failure();
    cli(&root, &["env", "bind", "dev/A", "LEVEL", "SHARED"])
        .assert()
        .failure();
    let context = |project: &str, agent: &str| {
        let mut cmd = cli(
            &root,
            &[
                "exec",
                "--env",
                "dev",
                "--project",
                project,
                "--agent",
                agent,
            ],
        );
        cmd.env("PATH", tmp.path())
            .env("CALLS", &calls)
            .env("OTHER", "fiction-ambient");
        cmd
    };
    for (project, agent, key) in [("A", "alice", "A_KEY"), ("B", "bob", "B_KEY")] {
        run(
            &root,
            &["env", "bind", &format!("dev/{project}"), "API_KEY", key],
        );
        for k in ["SHARED", key] {
            run(
                &root,
                &[
                    "grant",
                    k,
                    "--env",
                    "dev",
                    "--project",
                    project,
                    "--agent",
                    agent,
                ],
            );
        }
        context(project, agent)
            .args([
                "--",
                "/bin/sh",
                "-c",
                r#"test "$LEVEL" = test && test -z "$OTHER$API_KEY$SHARED""#,
            ])
            .assert()
            .success();
        context(project, agent)
            .args([
                "--use",
                "API_KEY",
                "--use",
                "SHARED",
                "--dry-run",
                "--json",
                "--",
                "never-run",
            ])
            .assert()
            .success();
    }
    for opts in [
        &["--secret", "B_KEY"][..],
        &["--use", "B_KEY"],
        &["--stdin-from", "B_KEY"],
        &["--use", "PROTECTED"],
    ] {
        context("A", "alice")
            .args(opts)
            .args(["--", "/bin/true"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("denied"));
    }
    context("B", "alice")
        .args(["--use", "API_KEY", "--", "/bin/true"])
        .assert()
        .failure();
    cli(
        &root,
        &[
            "exec",
            "--env",
            "prod",
            "--project",
            "A",
            "--use",
            "SHARED",
            "--",
            "/bin/true",
        ],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains("denied"));
    assert!(!calls.exists());
    let use_both = |project: &str, agent: &str, expected: &str| {
        context(project,agent).args(["--use","API_KEY","--use","SHARED","--","/bin/sh","-c",r#"test "$SHARED" = fiction-shared && test "$API_KEY" = "$1" && test -z "$OTHER$A_KEY$B_KEY""#,"sh",expected]).assert().success().stdout("");
    };
    use_both("A", "alice", "fiction-token-a");
    run(
        &root,
        &[
            "revoke",
            "SHARED",
            "--env",
            "dev",
            "--project",
            "A",
            "--agent",
            "alice",
        ],
    );
    context("A", "alice")
        .args(["--use", "SHARED", "--", "/bin/true"])
        .assert()
        .failure();
    use_both("B", "bob", "fiction-token-b");
    assert_eq!(fs::read_to_string(calls).unwrap().lines().count(), 4);
    let log = run(
        &root,
        &[
            "audit",
            "--agent",
            "alice",
            "--action",
            "exec",
            "--resource",
            "A_KEY",
            "--json",
        ],
    );
    assert!(log.contains("child_exited") && !log.contains("fiction") && !log.contains("bob"));
    let denies = run(
        &root,
        &[
            "audit",
            "--agent",
            "alice",
            "--resource",
            "SHARED",
            "--json",
        ],
    );
    assert!(denies.contains("access_denied"));
}
