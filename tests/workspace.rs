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
fn scoped_variables_plain_migration_and_conflicts_are_isolated() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("source");
    for args in [
        &["set", "LOG_LEVEL", "debug", "--env", "dev"][..],
        &[
            "set",
            "LOG_LEVEL",
            "trace",
            "--env",
            "dev",
            "--project",
            "A",
        ],
        &[
            "set",
            "LABEL",
            "fiction-多行\nnext",
            "--env",
            "dev",
            "--project",
            "A",
        ],
        &["env", "create", "prod"],
        &[
            "secret",
            "link",
            "LOCAL_KEY",
            "op://fiction-vault/item/field",
            "--env",
            "dev",
        ],
        &["env", "bind", "dev/A", "API_KEY", "LOCAL_KEY"],
        &[
            "grant",
            "LOCAL_KEY",
            "--env",
            "dev",
            "--project",
            "A",
            "--agent",
            "agent-x",
        ],
    ] {
        run(&root, args);
    }
    let before = fs::read(root.join("config.toml")).unwrap();
    cli(&root, &["env", "bind", "prod/A", "KEY", "LOCAL_KEY"])
        .assert()
        .failure();
    assert_eq!(fs::read(root.join("config.toml")).unwrap(), before);
    cli(&root, &["check", "LOG_LEVEL", "--env", "dev/A"])
        .env("PATH", tmp.path())
        .assert()
        .code(3)
        .stdout(predicate::str::contains("LOG_LEVEL\tconfigured"))
        .stdout(predicate::str::contains("LOCAL_KEY\tunsupported"));
    let selected = ["get", "LOG_LEVEL", "--env", "dev", "--project", "A"];
    assert_eq!(run(&root, &selected), "trace\n");
    assert!(!root.join("state.toml").exists());
    for format in ["toml", "json"] {
        let doc = run(&root, &["export", "--format", format]);
        for excluded in [
            "op://",
            "LOCAL_KEY",
            "API_KEY",
            "agent-x",
            "grants",
            "audit",
            "native:",
        ] {
            assert!(!doc.contains(excluded));
        }
        let file = tmp.path().join(format!("portable.{format}"));
        let output = [
            "export",
            "--format",
            format,
            "--output",
            file.to_str().unwrap(),
        ];
        run(&root, &output);
        assert_eq!(fs::read_to_string(&file).unwrap(), doc);
        cli(&root, &output).arg("--keys-only").assert().failure();
        assert_eq!(fs::read_to_string(&file).unwrap(), doc);
        let target = tmp.path().join(format);
        let args = ["import", format, file.to_str().unwrap()];
        let preview = cli(&target, &args)
            .args(["--dry-run", "--json"])
            .assert()
            .success();
        let json: serde_json::Value = serde_json::from_slice(&preview.get_output().stdout).unwrap();
        assert_eq!(json["scopes_added"], 3);
        assert!(!target.exists());
        run(&target, &args);
        assert_eq!(run(&target, &selected), "trace\n");
        assert!(run(&target, &["env", "list"]).contains("prod"));
        assert_eq!(
            run(
                &target,
                &["get", "LABEL", "--env", "dev", "--project", "A", "--reveal"]
            ),
            "fiction-多行\nnext"
        );
        run(
            &target,
            &["unset", "LOG_LEVEL", "--env", "dev", "--project", "A"],
        );
        assert_eq!(run(&target, &selected), "debug\n");
        run(&target, &["check", "LOG_LEVEL", "--env", "dev/A"]);
        run(&target, &["set", "LOG_LEVEL", "local", "--env", "dev"]);
        let before = fs::read(target.join("config.toml")).unwrap();
        for dry in [true, false] {
            let mut cmd = cli(&target, &args);
            if dry {
                cmd.arg("--dry-run");
            }
            cmd.assert()
                .failure()
                .stderr(predicate::str::contains("dev/LOG_LEVEL"));
            assert_eq!(fs::read(target.join("config.toml")).unwrap(), before);
        }
        cli(&target, &args)
            .args(["--merge", "--force"])
            .assert()
            .success();
        assert_eq!(run(&target, &selected), "trace\n");
        assert!(!target.join("state.toml").exists());
        let log = fs::read_to_string(target.join("audit.jsonl")).unwrap();
        for expected in ["get", "set", "unset", "import_conflict"] {
            assert!(log.contains(expected));
        }
        assert!(!log.contains("fiction-") && !log.contains("trace"));
    }
}

#[test]
fn plaintext_import_cannot_install_grants_or_secret_mappings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("target");
    run(
        &root,
        &["secret", "link", "LOCAL", "op://fiction-vault/item/field"],
    );
    let file = tmp.path().join("import.toml");
    let before = fs::read(root.join("config.toml")).unwrap();
    for bad in [
        r#"[environments.dev.secrets]
KEY="LOCAL""#,
        r#"[[grants]]
env="dev"
project="A"
resource="LOCAL"
agent="a""#,
        r#"[environments.dev.variables]
LOCAL="fiction-plaintext""#,
    ] {
        fs::write(&file, format!("version=1\n{bad}\n")).unwrap();
        for dry in [true, false] {
            let mut cmd = cli(&root, &["import", "toml", "--merge", "--force"]);
            cmd.arg(&file);
            if dry {
                cmd.arg("--dry-run");
            }
            cmd.assert()
                .failure()
                .stderr(predicate::str::contains("fiction-plaintext").not());
            assert_eq!(fs::read(root.join("config.toml")).unwrap(), before);
        }
    }
}

#[cfg(unix)]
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
        let verify = r#"test "$SHARED" = fiction-shared && test "$API_KEY" = "$1" && test -z "$OTHER$A_KEY$B_KEY""#;
        context(project, agent)
            .args([
                "--use", "API_KEY", "--use", "SHARED", "--", "/bin/sh", "-c", verify, "sh",
                expected,
            ])
            .assert()
            .success()
            .stdout("");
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
