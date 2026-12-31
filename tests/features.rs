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
fn secret_help_and_empty_tables_explain_the_next_step_without_creating_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("absent");
    envup(&root)
        .arg("secret")
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "envup secret set API_TOKEN --confirm",
        ))
        .stderr(predicate::str::contains(
            "envup exec --secret API_TOKEN -- program",
        ));
    for command in ["list", "status"] {
        envup(&root)
            .args(["secret", command])
            .assert()
            .success()
            .stdout(predicate::str::contains("No secrets registered"))
            .stdout(predicate::str::contains("envup secret set"));
    }
    assert!(!root.exists());
}

#[test]
fn secret_tables_label_columns_and_keep_cleanup_notices_out_of_json() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = "version = 1
[secrets.DEMO]
source='op://fixture/item/field'
note='fixture-note'
[secrets.LONGER_PRIVATE_KEY]
source='op://fixture/other/field'
expires='2000-01-01'
rotate_on='1999-12-01'
";
    fs::write(root.join("config.toml"), config).unwrap();
    fs::write(
        root.join("state.toml"),
        "version = 1\ncredential_cleanup = ['0123456789abcdef0123456789abcdef']\n",
    )
    .unwrap();
    for (args, status) in [
        (&["secret", "list"][..], "unchecked"),
        (&["secret", "status", "DEMO"], "unsupported"),
    ] {
        let mut command = envup(root);
        command.env("PATH", root).args(args);
        let output = command.assert().success().stderr("");
        let text = std::str::from_utf8(&output.get_output().stdout).unwrap();
        assert!(!text.contains("fixture") && !text.contains("0123456789abcdef"));
        let mut lines = text.lines();
        let header = lines.next().unwrap();
        let columns = "KEY TYPE ENV POLICY PROVIDER STATUS REMINDER EXPIRES ROTATE_ON";
        assert!(header.split_whitespace().eq(columns.split_whitespace()));
        assert!(lines.next().unwrap().starts_with("---"));
        let first = lines.next().unwrap();
        let cells = [
            "DEMO",
            "value",
            "*",
            "explicit",
            "1password",
            status,
            "ok",
            "-",
            "-",
        ];
        assert!(first.split_whitespace().eq(cells));
        for (column, cell) in columns.split_whitespace().zip(cells) {
            assert!(
                first[header.find(column).unwrap()..].starts_with(cell),
                "{text}"
            );
        }
        if args[1] == "list" {
            let second = "LONGER_PRIVATE_KEY value * explicit 1password unchecked expired 2000-01-01 1999-12-01";
            assert!(
                lines
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .eq(second.split_whitespace())
            );
        }
        assert!(lines.next().unwrap().contains("envup secret cleanup"));
        assert!(lines.next().is_none());
        let output = command.arg("--json").assert().success().stderr("");
        let json: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        assert_eq!(json["schema"], 1);
        assert_eq!(json["cleanup_pending"], true);
        assert_eq!(
            json["secrets"][0],
            serde_json::json!({
                "key":"DEMO","kind":"value","shared":null,"environment":null,"manual":false,"provider": "1password", "status": status,
                "reminder": "ok", "expires": null, "rotate_on": null
            })
        );
    }
    assert!(!root.join(".lock").exists());
}

#[test]
fn previews_are_read_only_and_actual_denials_are_audited() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("absent");
    for args in [
        &["secret", "list", "--json"][..],
        &["audit", "--json"],
        &["exec", "--dry-run", "--prompt", "ONE_TIME", "--", "demo"],
    ] {
        envup(&root).args(args).assert().success();
    }
    assert!(!root.exists());
    envup(&root)
        .args(["exec", "--secret", "UNREGISTERED", "--", "never-run"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not registered"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert!(
        fs::read_to_string(root.join("audit.jsonl"))
            .unwrap()
            .contains("secret_not_found")
    );
}

#[test]
fn profile_diff_and_preview_are_value_free() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for name in ["dev", "prod"] {
        envup(root).args(["env", "create", name]).assert().success();
        envup(root)
            .args(["env", "set", name, "APP_MODE", &format!("fixture-{name}")])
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
        .args(["exec", "--env", "dev", "--dry-run", "--", "never-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("APP_MODE"))
        .stdout(predicate::str::contains("fixture-").not());
    envup(root)
        .arg("export")
        .assert()
        .success()
        .stdout(predicate::str::contains("fixture-dev"))
        .stdout(predicate::str::contains("fixture-prod"));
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
    envup(root)
        .args(["get", "OLD", "--reveal"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("envup secret status OLD"))
        .stderr(predicate::str::contains("envup exec --secret OLD"))
        .stderr(predicate::str::contains("fixture").not())
        .stderr(predicate::str::contains("FIXTURE_FORBIDDEN").not());
    for args in [
        &["exec", "--secret", "OLD", "--", "never-run"][..],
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
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    let audit = fs::read_to_string(root.join("audit.jsonl")).unwrap();
    assert!(!audit.contains("fixture-"));
    assert!(audit.contains("secret_expired"));
    assert!(!root.join(".lock").exists());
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
        &["env", "create", "dev"],
        &["env", "set", "dev", "MODE", "dev"],
        &["env", "bind", "dev", "TOKEN", "PRIVATE_SOURCE"],
        &[
            "exec",
            "/bin/sh",
            "-c",
            r#"test -z "${PRIVATE_SOURCE+x}${MODE+x}${TOKEN+x}""#,
        ],
        &[
            "exec",
            "--env",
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
    invoke(&["check", "--env", "dev", "--json"])
        .assert()
        .code(3)
        .stdout(predicate::str::contains("unknown"));
    for opts in [
        &["--env", "dev", "--require", "ABSENT"][..],
        &[
            "--env",
            "dev",
            "--use",
            "TOKEN",
            "--set",
            "TOKEN=fixture-conflict",
        ],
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
        "--env",
        "dev",
        "--use",
        "TOKEN",
        "--set",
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

#[test]
fn exec_filters_shared_names_even_when_a_project_or_agent_is_selected() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let text = r#"version=1
[secrets.ENVUP_SHARED_DEMO]
source='native:11111111111111111111111111111111'
[secrets.ENVUP_PRIVATE_DEMO]
source='native:22222222222222222222222222222222'
[environments.dev]
[environments."dev/app".secrets]
TOKEN='ENVUP_SHARED_DEMO'
"#;
    let mut config: envup::config::Config = toml::from_str(text).unwrap();
    config.shares.insert(
        "ENVUP_SHARED_DEMO".into(),
        envup::config::ShareTarget::local(),
    );
    fs::write(root.join("config.toml"), toml::to_string(&config).unwrap()).unwrap();
    let run = |flags: &[&str]| {
        let mut cmd = envup(root);
        cmd.env("ENVUP_SHARED_DEMO", "fiction-shared")
            .env("ENVUP_PRIVATE_DEMO", "fiction-private")
            .arg("exec")
            .args(flags);
        cmd
    };
    let preview = |flags: &[&str]| {
        let result = run(flags)
            .args(["--dry-run", "--json", "--", "demo"])
            .assert()
            .success()
            .stdout(predicate::str::contains("fiction-").not())
            .stdout(predicate::str::contains("ENVUP_PRIVATE_DEMO").not());
        serde_json::from_slice::<serde_json::Value>(&result.get_output().stdout).unwrap()
    };
    let project = ["--env", "dev", "--project", "app", "--agent", "alice"];
    let ordinary = preview(&[]);
    assert_eq!(ordinary["inherit_registered_credentials"], false);
    assert_eq!(
        ordinary["filtered_shared"],
        serde_json::json!(["ENVUP_SHARED_DEMO"])
    );
    assert_eq!(
        preview(&["--secret", "ENVUP_SHARED_DEMO"])["filtered_shared"],
        serde_json::json!([])
    );
    assert_eq!(
        preview(&["--secret", "TOKEN=ENVUP_SHARED_DEMO"])["filtered_shared"],
        ordinary["filtered_shared"]
    );
    let scoped = preview(&project);
    assert_eq!(scoped["clean"], true);
    assert_eq!(scoped["inherit_registered_credentials"], false);
    assert!(!scoped.to_string().contains("ENVUP_SHARED_DEMO"));
    run(&[])
        .args(["--dry-run", "--", "demo"])
        .assert()
        .success()
        .stdout(predicate::str::contains("filter ENVUP_SHARED_DEMO"))
        .stdout(predicate::str::contains("fiction-").not());
    run(&project)
        .args(["--use", "TOKEN", "--dry-run", "--", "demo"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("denied"));
    run(&["--clean", "--keep", "ENVUP_SHARED_DEMO"])
        .args(["--dry-run", "--", "demo"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot inherit"));
    run(&["--require", "ENVUP_SHARED_DEMO"])
        .args(["--dry-run", "--", "demo"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--secret"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    for flags in [&[][..], &["--clean"], &project] {
        let mut cmd = run(flags);
        #[cfg(unix)]
        cmd.args([
            "--",
            "/bin/sh",
            "-c",
            r#"test -z "${ENVUP_SHARED_DEMO+x}${ENVUP_PRIVATE_DEMO+x}""#,
        ]);
        #[cfg(windows)]
        cmd.arg("--")
            .arg(std::env::var_os("ComSpec").unwrap())
            .args([
                "/d",
                "/c",
                "if defined ENVUP_SHARED_DEMO exit /b 6 & if defined ENVUP_PRIVATE_DEMO exit /b 7",
            ]);
        cmd.assert().success().stdout("").stderr("");
    }
    envup(root)
        .args(["get", "ENVUP_SHARED_DEMO"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("session-shared"));
    assert!(
        !fs::read_to_string(root.join("audit.jsonl"))
            .unwrap()
            .contains("fiction-")
    );
}
