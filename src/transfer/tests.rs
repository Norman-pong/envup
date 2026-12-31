use super::*;
use crate::app::tests::FakePlatform;
use crate::config::Paths;
use crate::secret::SecretCommand;
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Vault {
    values: RefCell<BTreeMap<String, String>>,
    writes: Cell<usize>,
    reads: Cell<usize>,
    corrupt: Cell<usize>,
    block_delete: Cell<bool>,
    on_read: Cell<Option<Box<dyn FnOnce()>>>,
}

impl Backend for Vault {
    fn put(&self, id: &str, value: &str) -> Result<()> {
        self.writes.set(self.writes.get() + 1);
        self.values.borrow_mut().insert(id.into(), value.into());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Zeroizing<String>> {
        self.reads.set(self.reads.get() + 1);
        if let Some(callback) = self.on_read.take() {
            callback();
        }
        if self.corrupt.get() == self.writes.get() && self.corrupt.get() > 0 {
            return Ok(Zeroizing::new("fiction-corrupt".into()));
        }
        Ok(Zeroizing::new(
            self.values
                .borrow()
                .get(id)
                .expect("only native entries")
                .clone(),
        ))
    }
    fn remove(&self, id: &str) -> Result<()> {
        if self.block_delete.get() {
            return Err(Error::coded("denied", "fiction-error"));
        }
        self.values.borrow_mut().remove(id);
        Ok(())
    }
    fn status(&self, _: &str) -> &'static str {
        "unknown"
    }
}

fn source() -> (Config, Vault) {
    let cfg: Config = toml::from_str(
        r#"
version=1
[secrets.TEST_ACCOUNT]
source="native:11111111111111111111111111111111"
login=true
environment="dev"
[secrets.A_TOKEN]
source="native:22222222222222222222222222222222"
environment="dev"
[secrets.REFERENCE]
source="op://fiction-vault/entry/field"
manual=true
[environments."dev/A".secrets]
ACCOUNT="TEST_ACCOUNT"
TOKEN="A_TOKEN"
[[grants]]
resource="TEST_ACCOUNT"
agent="a"
env="dev"
project="A"
"#,
    )
    .unwrap();
    cfg.validate().unwrap();
    let vault = Vault::default();
    vault.values.borrow_mut().extend([
        (
            "1".repeat(32),
            "fiction-user\nfiction-line-1\nfiction-line-2".into(),
        ),
        ("2".repeat(32), "fiction-token".into()),
    ]);
    (cfg, vault)
}

fn options() -> RestoreArgs {
    RestoreArgs {
        path: PathBuf::new(),
        dry_run: false,
        replace: false,
        passphrase_stdin: false,
        json: true,
    }
}

fn cleanup(store: &Store, vault: &Vault) {
    secret::run(
        store,
        SecretCommand::Cleanup,
        &FakePlatform::default(),
        false,
        vault,
    )
    .unwrap();
}

#[test]
fn restore_is_atomic_across_partial_write_retry_replacement_and_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("new");
    let store = Store::new(Paths::from_root(&dir));
    let (src, original) = source();
    let archive = collect(&src, &original).unwrap();
    assert_eq!(original.reads.get(), 2);
    let document = serde_json::to_string(&archive).unwrap();
    for forbidden in [
        "native:",
        "1111111111111111",
        "grants",
        "credential_cleanup",
    ] {
        assert!(!document.contains(forbidden));
    }
    let vault = Vault::default();
    let dry = RestoreArgs {
        dry_run: true,
        ..options()
    };
    let preview = restore(&store, &vault, &archive, &dry).unwrap();
    assert!(!preview.message.contains("fiction"));
    assert!(!dir.exists());
    assert_eq!((vault.writes.get(), vault.reads.get()), (0, 0));
    vault.corrupt.set(2);
    assert_eq!(
        restore(&store, &vault, &archive, &options())
            .unwrap_err()
            .code(),
        "restore_failed"
    );
    assert_eq!(store.load_config().unwrap(), Config::default());
    assert_eq!(store.load_state().unwrap().credential_cleanup.len(), 2);
    cleanup(&store, &vault);
    assert!(vault.values.borrow().is_empty());
    vault.corrupt.set(0);
    restore(&store, &vault, &archive, &options()).unwrap();
    let recovered = store.load_config().unwrap();
    assert!(recovered.grants.is_empty());
    assert_eq!(recovered.profiles["dev/A"], src.profiles["dev/A"]);
    assert_ne!(
        recovered.secrets["TEST_ACCOUNT"].source,
        src.secrets["TEST_ACCOUNT"].source
    );
    assert_eq!(recovered.secrets["REFERENCE"], src.secrets["REFERENCE"]);
    assert_eq!(
        secret::resolve(&recovered, "TEST_ACCOUNT", &vault)
            .unwrap()
            .as_str(),
        "fiction-user\nfiction-line-1\nfiction-line-2"
    );
    crate::scope::change(&store, src.grants.first().unwrap().clone(), true).unwrap();
    let saved = store.load_config().unwrap();
    let conflict = restore(&store, &vault, &archive, &dry).unwrap();
    assert_eq!(conflict.exit_code, Some(1));
    assert!(conflict.message.contains("TEST_ACCOUNT"));
    assert_eq!(
        restore(&store, &vault, &archive, &options())
            .unwrap_err()
            .code(),
        "import_conflict"
    );
    assert_eq!(vault.writes.get(), 4);
    let replace = RestoreArgs {
        replace: true,
        ..options()
    };
    let preview = restore(
        &store,
        &vault,
        &archive,
        &RestoreArgs {
            replace: true,
            dry_run: true,
            ..options()
        },
    )
    .unwrap();
    let report: serde_json::Value = serde_json::from_str(&preview.message).unwrap();
    assert_eq!(report["grants_removed"], 1);
    assert_eq!(report["grants_imported"], 0);
    assert_eq!(report["names"].as_array().unwrap().len(), 3);
    assert_eq!(report["targets"].as_array().unwrap().len(), 2);
    assert!(!preview.message.contains("fiction"));
    assert_eq!(store.load_config().unwrap(), saved);
    vault.corrupt.set(6);
    assert!(restore(&store, &vault, &archive, &replace).is_err());
    cleanup(&store, &vault);
    assert_eq!(store.load_config().unwrap(), saved);
    assert_eq!(vault.values.borrow().len(), 2);
    vault.corrupt.set(0);
    vault.block_delete.set(true);
    assert_eq!(
        restore(&store, &vault, &archive, &replace)
            .unwrap_err()
            .code(),
        "cleanup_pending"
    );
    assert!(store.load_config().unwrap().grants.is_empty());
    vault.block_delete.set(false);
    cleanup(&store, &vault);
    cleanup(&store, &vault);
    assert_eq!(vault.values.borrow().len(), 2);
    assert_eq!(store.load_state().unwrap(), Default::default());
    let current = store.load_config().unwrap();
    assert_eq!(
        secret::resolve(&current, "A_TOKEN", &vault)
            .unwrap()
            .as_str(),
        "fiction-token"
    );
    let cfg = std::fs::read_to_string(store.paths().config_file()).unwrap();
    for word in ["fiction-user", "fiction-line", "fiction-token"] {
        assert!(!cfg.contains(word));
    }
}

#[test]
fn encrypted_archive_detects_wrong_password_damage_and_refuses_file_replacement() {
    let (cfg, vault) = source();
    let password = || SecretString::from("fiction-long-archive-password".to_owned());
    let bytes = seal(&collect(&cfg, &vault).unwrap(), password()).unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1"));
    assert!(!String::from_utf8_lossy(&bytes).contains("fiction"));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("backup.age");
    crate::formats::write_new_file(&path, &bytes).unwrap();
    assert!(crate::formats::write_new_file(&path, b"replacement").is_err());
    let mut saved = std::fs::read(path).unwrap();
    let recovered = open(&saved, password()).unwrap();
    assert_eq!(recovered.records.len(), 3);
    assert!(recovered.records.iter().any(
        |r| matches!(&r.data,Data::Native(v) if v=="fiction-user\nfiction-line-1\nfiction-line-2")
    ));
    assert!(
        open(
            &saved,
            SecretString::from("fiction-wrong-password".to_owned())
        )
        .is_err()
    );
    *saved.last_mut().unwrap() ^= 1;
    assert!(open(&saved, password()).is_err());
}

#[test]
fn malformed_native_references_and_duplicate_bindings_are_rejected() {
    let (cfg, vault) = source();
    let mut archive = collect(&cfg, &vault).unwrap();
    archive.bindings.push(Binding {
        scope: "dev/A".into(),
        target: "TOKEN".into(),
        source: "TEST_ACCOUNT".into(),
    });
    assert!(plan(Config::default(), &archive, true).is_err());
    archive.bindings.pop();
    archive.records[0].data = Data::External("native:11111111111111111111111111111111".into());
    assert!(plan(Config::default(), &archive, true).is_err());
}

#[cfg(unix)]
#[test]
fn restored_login_reaches_only_authorized_child_as_a_pair() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let (cfg, original) = source();
    let vault = Vault::default();
    restore(
        &store,
        &vault,
        &collect(&cfg, &original).unwrap(),
        &options(),
    )
    .unwrap();
    let run = || {
        let verify = r#"test "$ACCOUNT_USERNAME" = fiction-user && test "$ACCOUNT_PASSWORD" = 'fiction-line-1
fiction-line-2' && test -z "$TOKEN$TEST_ACCOUNT""#;
        let args = crate::exec::ExecArgs {
            profile: Some("dev".into()),
            project: Some("A".into()),
            agent: Some("a".into()),
            uses: vec!["ACCOUNT".into()],
            command: vec!["/bin/sh".into(), "-c".into(), verify.into()],
            ..Default::default()
        };
        crate::exec::run_with(&store, args, false, &vault)
    };
    let reads = vault.reads.get();
    assert_eq!(run().unwrap_err().code(), "access_denied");
    assert_eq!(vault.reads.get(), reads);
    crate::scope::change(&store, cfg.grants.first().unwrap().clone(), true).unwrap();
    assert_eq!(run().unwrap().exit_code, Some(0));
    assert_eq!(vault.reads.get(), reads + 1);
    let concurrent = Store::new(Paths::from_root(tmp.path()));
    vault.on_read.set(Some(Box::new(move || {
        crate::scope::change(&concurrent, cfg.grants.first().unwrap().clone(), false).unwrap();
    })));
    assert_eq!(run().unwrap_err().code(), "access_denied");
    assert_eq!(vault.reads.get(), reads + 2);
    let history = std::fs::read_to_string(tmp.path().join("audit.jsonl")).unwrap();
    assert!(history.contains("TEST_ACCOUNT") && !history.contains("fiction"));
}

#[cfg(unix)]
#[test]
fn projects_can_switch_a_shared_login_independently_after_partial_rollout() {
    use crate::profile::{ProfileCommand, run};
    use crate::scope::{Grant, change};
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let (cfg, original) = source();
    let mut archive = collect(&cfg, &original).unwrap();
    archive.records.push(Record {
        name: "NEXT_ACCOUNT".into(),
        data: Data::Native("fiction-user\nfiction-next".into()),
        login: true,
        manual: false,
        environment: Some("dev".into()),
        note: None,
        expires: None,
        rotate_on: None,
    });
    let vault = Vault::default();
    restore(&store, &vault, &archive, &options()).unwrap();
    let bind = |project: &str, source: &str| {
        run(
            &store,
            ProfileCommand::Bind {
                name: format!("dev/{project}"),
                target: "ACCOUNT".into(),
                source: source.into(),
            },
        )
        .unwrap();
    };
    let use_login = |project: &str, script: &str| {
        let args = crate::exec::ExecArgs {
            profile: Some("dev".into()),
            project: Some(project.into()),
            agent: Some(format!("agent-{project}")),
            uses: vec!["ACCOUNT".into()],
            command: vec!["/bin/sh".into(), "-c".into(), script.into()],
            ..Default::default()
        };
        crate::exec::run_with(&store, args, false, &vault)
            .unwrap()
            .exit_code
            .unwrap()
    };
    let old = r#"test "$ACCOUNT_USERNAME" = fiction-user && test "$ACCOUNT_PASSWORD" = 'fiction-line-1
fiction-line-2'"#;
    let new =
        r#"test "$ACCOUNT_USERNAME" = fiction-user && test "$ACCOUNT_PASSWORD" = fiction-next"#;
    for project in ["A", "B"] {
        bind(project, "TEST_ACCOUNT");
        for resource in ["TEST_ACCOUNT", "NEXT_ACCOUNT"] {
            change(
                &store,
                Grant {
                    env: "dev".into(),
                    project: project.into(),
                    agent: format!("agent-{project}"),
                    resource: resource.into(),
                },
                true,
            )
            .unwrap();
        }
        assert_eq!(use_login(project, old), 0);
    }
    bind("A", "NEXT_ACCOUNT");
    assert_eq!(use_login("A", new), 0);
    bind("B", "NEXT_ACCOUNT");
    assert_eq!(use_login("B", &format!("{new} && exit 17")), 17);
    bind("B", "TEST_ACCOUNT");
    assert_eq!(use_login("B", old), 0);
    assert_eq!(use_login("A", new), 0);
    let history = std::fs::read_to_string(tmp.path().join("audit.jsonl")).unwrap();
    assert!(!history.contains("fiction"));
    let failed = history
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|e| e["exit_code"] == 17)
        .unwrap();
    assert_eq!(failed["request"]["scope"], "dev/B");
    assert_eq!(failed["request"]["resources"], json!(["NEXT_ACCOUNT"]));
    assert_eq!(failed["result"], "child_exited");
    bind("B", "NEXT_ACCOUNT");
    assert_eq!(use_login("B", new), 0);
}

#[test]
fn sharing_is_local_and_cannot_be_inherited_by_a_replacement() {
    let (mut cfg, vault) = source();
    cfg.secrets.get_mut("A_TOKEN").unwrap().environment = None;
    cfg.shares
        .insert("A_TOKEN".into(), crate::config::ShareTarget::local());
    cfg.validate().unwrap();
    assert!(cfg.portable().shares.is_empty());
    let archive = collect(&cfg, &vault).unwrap();
    assert!(
        plan(Config::default(), &archive, false)
            .unwrap()
            .config
            .shares
            .is_empty()
    );
    assert!(plan(cfg.clone(), &archive, true).is_err());
    for key in ["TEST_ACCOUNT", "REFERENCE", "MISSING"] {
        let mut invalid = cfg.clone();
        invalid
            .shares
            .insert(key.into(), crate::config::ShareTarget::local());
        assert!(invalid.validate().is_err());
    }
    for change in 0..3 {
        let mut invalid = cfg.clone();
        let item = invalid.secrets.get_mut("A_TOKEN").unwrap();
        match change {
            0 => item.manual = true,
            1 => item.expires = Some("2099-01-01".into()),
            _ => item.environment = Some("dev".into()),
        }
        assert!(invalid.validate().is_err());
    }
}
