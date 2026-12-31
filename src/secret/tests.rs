use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use super::*;
use crate::app::{execute, tests::FakePlatform};
use crate::cli::Command;
use crate::config::{Paths, Profile};

#[derive(Default)]
struct Vault {
    values: RefCell<BTreeMap<String, String>>,
    fail: Cell<&'static str>,
    reads: Cell<usize>,
}

impl Backend for Vault {
    fn put(&self, id: &str, value: &str) -> Result<()> {
        if self.fail.get() == "put" {
            return Err(Error::coded("credential_locked", "fixture-raw-error"));
        }
        self.values.borrow_mut().insert(id.into(), value.into());
        Ok(())
    }

    fn get(&self, id: &str) -> Result<Zeroizing<String>> {
        self.reads.set(self.reads.get() + 1);
        if self.fail.get() == "verify" {
            return Ok(Zeroizing::new("fixture-corrupted".into()));
        }
        self.values
            .borrow()
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or_else(|| Error::coded("credential_missing", "missing"))
    }

    fn remove(&self, id: &str) -> Result<()> {
        if self.fail.get() == "remove" {
            return Err(Error::coded("credential_denied", "fixture-raw-error"));
        }
        self.values.borrow_mut().remove(id);
        Ok(())
    }

    fn status(&self, id: &str) -> &'static str {
        if self.values.borrow().contains_key(id) {
            "available"
        } else {
            "missing"
        }
    }
}

fn migration() -> SecretCommand {
    SecretCommand::Migrate {
        key: "API_TOKEN".into(),
        dry_run: false,
        metadata: Metadata::default(),
    }
}

fn ordinary(store: &Store, platform: &dyn Platform) {
    let mut config = Config::default();
    config
        .variables
        .insert("API_TOKEN".into(), "fixture-plaintext".into());
    config
        .notes
        .insert("API_TOKEN".into(), "fixture-note".into());
    config.sensitive.insert("API_TOKEN".into(), false);
    store.save_config(&config).unwrap();
    platform.set("API_TOKEN", "fixture-plaintext").unwrap();
}

#[test]
fn migration_verifies_before_removing_plaintext_and_drops_display_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let platform = FakePlatform::default();
    let vault = Vault::default();
    ordinary(&store, &platform);
    let original = store.load_config().unwrap();
    for failure in ["put", "verify"] {
        vault.fail.set(failure);
        let err = run(&store, migration(), &platform, true, &vault).unwrap_err();
        assert!(!err.to_string().contains("fixture"));
        assert_eq!(store.load_config().unwrap(), original);
        assert!(platform.get("API_TOKEN").unwrap().is_some());
        run(&store, SecretCommand::Cleanup, &platform, false, &vault).unwrap();
        assert!(vault.values.borrow().is_empty());
        assert_eq!(store.load_state().unwrap(), Default::default());
    }
    vault.fail.set("");
    let result = run(&store, migration(), &platform, true, &vault).unwrap();
    assert!(result.shell.unwrap().unset.contains("API_TOKEN"));
    assert!(result.diagnostics.contains("running processes"));
    assert!(platform.get("API_TOKEN").unwrap().is_none());
    let config = store.load_config().unwrap();
    assert_eq!(config.portable(), Config::default());
    assert_eq!(
        resolve(&config, "API_TOKEN", &vault).unwrap().as_str(),
        "fixture-plaintext"
    );
    for path in [store.paths().config_file(), store.paths().state_file()] {
        assert!(!std::fs::read_to_string(path).unwrap().contains("fixture"));
    }
}

#[test]
fn direct_migration_retains_shell_cleanup_across_login_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let platform = FakePlatform::default();
    let vault = Vault::default();
    ordinary(&store, &platform);
    let result = run(&store, migration(), &platform, false, &vault).unwrap();
    assert!(result.shell.is_none());
    assert!(result.diagnostics.contains("envup sync"));
    crate::app::restore(&store, &platform).unwrap();
    assert!(
        store
            .load_state()
            .unwrap()
            .managed_keys
            .contains("API_TOKEN")
    );
    let error = execute(
        Command::Unset {
            scope: Default::default(),
            key: "API_TOKEN".into(),
        },
        &store,
        &platform,
        true,
    )
    .unwrap_err();
    assert_eq!(error.code(), "secret_conflict");
    let sync = Command::Sync {
        dry_run: false,
        json: false,
    };
    let outcome = execute(sync, &store, &platform, true).unwrap();
    assert!(outcome.shell.unwrap().unset.contains("API_TOKEN"));
    assert!(store.load_state().unwrap().managed_keys.is_empty());
    assert_eq!(vault.reads.get(), 1);
}

#[test]
fn session_failure_is_recoverable_without_opening_the_vault() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let platform = FakePlatform::default();
    let vault = Vault::default();
    ordinary(&store, &platform);
    platform.fail("unset");
    let error = run(&store, migration(), &platform, true, &vault).unwrap_err();
    assert_eq!(error.code(), "partial_failure");
    assert!(error.to_string().contains("envup sync"));
    assert!(!error.to_string().contains("fixture"));
    assert!(store.load_config().unwrap().variables.is_empty());
    let pending = store.load_state().unwrap();
    assert!(pending.dirty && pending.managed_keys.contains("API_TOKEN"));
    let repaired = FakePlatform::default();
    repaired.set("API_TOKEN", "fixture-stale").unwrap();
    for _ in 0..2 {
        let sync = Command::Sync {
            dry_run: false,
            json: false,
        };
        let outcome = execute(sync, &store, &repaired, true).unwrap();
        assert!(outcome.shell.unwrap().values.is_empty());
        assert!(repaired.get("API_TOKEN").unwrap().is_none());
        assert_eq!(store.load_state().unwrap(), Default::default());
    }
    assert_eq!(vault.reads.get(), 1);
    assert_eq!(vault.values.borrow().len(), 1);
}

#[test]
fn audit_tracks_session_and_credential_cleanup_independently_after_rotation() {
    for cleanup_first in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(tmp.path()));
        let platform = FakePlatform::default();
        let vault = Vault::default();
        let tx = transaction::Transaction {
            store: &store,
            backend: &vault,
            delivery: session::Delivery {
                platform: &FakePlatform::default(),
                shell: true,
            },
        };
        ordinary(&store, &platform);
        run(&store, migration(), &platform, false, &vault).unwrap();
        vault.fail.set("remove");
        let error = tx
            .set("API_TOKEN", Metadata::default(), "fixture-rotated")
            .unwrap_err();
        assert_eq!(error.code(), "cleanup_pending");
        vault.fail.set("");
        crate::app::restore(&store, &platform).unwrap();

        let inspect_pending = |session: bool, credential: bool| {
            let report = crate::inspection::audit(&store, true, true).unwrap();
            assert!(!report.message.contains("fixture"));
            assert!(!report.message.contains("native:"));
            let json: serde_json::Value = serde_json::from_str(&report.message).unwrap();
            let issues = json["issues"].as_array().unwrap();
            assert_eq!(issues.len(), session as usize + credential as usize);
            assert_eq!(
                report.exit_code,
                Some(if session || credential { 3 } else { 0 })
            );
            for (issue, expected) in [
                ("session_cleanup_pending", session),
                ("credential_cleanup_pending", credential),
            ] {
                assert_eq!(issues.iter().any(|entry| entry["issue"] == issue), expected);
            }
        };
        inspect_pending(true, true);
        for cleanup in [cleanup_first, !cleanup_first] {
            if cleanup {
                tx.cleanup().unwrap();
            } else {
                let sync = Command::Sync {
                    dry_run: false,
                    json: false,
                };
                let outcome = execute(sync, &store, &platform, true).unwrap();
                assert!(outcome.shell.unwrap().unset.contains("API_TOKEN"));
            }
            if cleanup == cleanup_first {
                inspect_pending(cleanup, !cleanup);
            }
        }
        inspect_pending(false, false);
        assert_eq!(vault.reads.get(), 2);
        assert_eq!(vault.values.borrow().len(), 1);
        let config = store.load_config().unwrap();
        assert_eq!(
            resolve(&config, "API_TOKEN", &vault).unwrap().as_str(),
            "fixture-rotated"
        );
    }
}

#[test]
fn interrupted_rotation_and_unset_never_delete_the_current_binding() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let vault = Vault::default();
    let tx = transaction::Transaction {
        store: &store,
        backend: &vault,
        delivery: session::Delivery {
            platform: &FakePlatform::default(),
            shell: true,
        },
    };
    tx.set("A", Metadata::default(), "fixture-initial").unwrap();
    vault.fail.set("verify");
    assert!(tx.set("A", Metadata::default(), "fixture-failed").is_err());
    vault.fail.set("");
    tx.cleanup().unwrap();
    let config = store.load_config().unwrap();
    assert_eq!(
        resolve(&config, "A", &vault).unwrap().as_str(),
        "fixture-initial"
    );
    vault.fail.set("remove");
    let err = tx.set("A", Metadata::default(), "fixture-new").unwrap_err();
    assert_eq!(err.code(), "cleanup_pending");
    assert!(!err.to_string().contains("fixture"));
    assert_eq!(vault.values.borrow().len(), 2);
    vault.fail.set("");
    tx.cleanup().unwrap();
    let mut config = store.load_config().unwrap();
    assert_eq!(
        resolve(&config, "A", &vault).unwrap().as_str(),
        "fixture-new"
    );
    assert_eq!(vault.values.borrow().len(), 1);
    let mut profile = Profile::default();
    profile.secrets.insert("TARGET".into(), "A".into());
    config.profiles.insert("dev".into(), profile);
    store.save_config(&config).unwrap();
    assert_eq!(tx.unset("A").unwrap_err().code(), "secret_in_use");
    config.profiles.clear();
    store.save_config(&config).unwrap();
    vault.fail.set("remove");
    assert!(tx.unset("A").is_err());
    assert!(tx.unset("A").is_err());
    assert!(store.load_config().unwrap().secrets.is_empty());
    assert!(tx.cleanup().is_err());
    vault.fail.set("");
    tx.cleanup().unwrap();
    tx.unset("A").unwrap();
    assert!(vault.values.borrow().is_empty());
    assert!(store.load_state().unwrap().credential_cleanup.is_empty());
}

#[test]
fn inspections_and_expiration_never_resolve_the_password() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let vault = Vault::default();
    let tx = transaction::Transaction {
        store: &store,
        backend: &vault,
        delivery: session::Delivery {
            platform: &FakePlatform::default(),
            shell: true,
        },
    };
    let metadata = Metadata {
        note: Some("fixture-note".into()),
        rotate_after: Some(1),
        expires: None,
        ..Default::default()
    };
    tx.set("A", metadata, "fixture-private").unwrap();
    let mut config = store.load_config().unwrap();
    let binding = config.secrets.get_mut("A").unwrap();
    binding.rotate_on = Some(today().to_string());
    assert_eq!(reminder(binding).unwrap(), "rotation_due");
    binding.expires = Some((today() + Duration::days(3)).to_string());
    binding.rotate_on = None;
    assert_eq!(reminder(binding).unwrap(), "expiring");
    let expires = today().to_string();
    binding.expires = Some(expires.clone());
    store.save_config(&config).unwrap();
    assert_eq!(
        resolve(&config, "A", &vault).unwrap_err().code(),
        "secret_expired"
    );
    for backend in [None, Some(&vault as &dyn Backend)] {
        let response = inspect(&store, None, true, backend).unwrap();
        assert!(response.message.contains("expired"));
        assert!(!response.message.contains("fixture"));
        assert!(!response.message.contains("native:"));
        let text = inspect(&store, None, false, backend).unwrap().message;
        let status = if backend.is_some() {
            "available"
        } else {
            "unchecked"
        };
        let row = text.lines().nth(2).unwrap();
        assert_eq!(
            row.split_whitespace().collect::<Vec<_>>(),
            [
                "A", "value", "*", "explicit", "envup", status, "expired", &expires, "-"
            ]
        );
        assert!(!text.contains("fixture"));
        assert!(!text.contains("native:"));
    }
    assert_eq!(vault.reads.get(), 1);
    for invalid in ["2026-02-29", "2026-1-01", "0030-01-+1", "无效日期"] {
        assert!(date(invalid).is_err());
    }
}

#[test]
fn generated_login_keeps_the_pair_out_of_config_and_output() {
    use clap::Parser;
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let vault = Vault::default();
    let args = [
        "envup",
        "secret",
        "set",
        "TEST_ACCOUNT",
        "--username",
        "fixture-user",
        "--env",
        "dev",
        "--generate",
    ];
    for flag in ["--stdin", "--confirm"] {
        assert!(crate::cli::Cli::try_parse_from(args.into_iter().chain([flag])).is_err());
    }
    let Command::Secret { command } = crate::cli::Cli::try_parse_from(args).unwrap().command else {
        panic!()
    };
    let result = run(&store, command, &FakePlatform::default(), false, &vault).unwrap();
    let config = store.load_config().unwrap();
    let value = resolve(&config, "TEST_ACCOUNT", &vault).unwrap();
    let (username, password) = split_login(&value).unwrap();
    assert_eq!(username, "fixture-user");
    assert_eq!(password.len(), 24);
    assert!(
        password
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    );
    for output in [result.message, toml::to_string(&config).unwrap()] {
        assert!(!output.contains(username) && !output.contains(password));
    }
}

#[test]
fn shared_native_lifecycle_filters_reads_and_recovers_old_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let vault = Vault::default();
    let platform = FakePlatform::default();
    let new_tx = |shell| transaction::Transaction {
        store: &store,
        backend: &vault,
        delivery: session::Delivery {
            platform: &platform,
            shell,
        },
    };
    let tx = new_tx(true);
    let key = "ENVUP_FICTION_SHARED";
    tx.set(key, Metadata::default(), "fixture-first").unwrap();
    tx.set(
        "ENVUP_FICTION_PRIVATE",
        Metadata::default(),
        "fixture-other",
    )
    .unwrap();
    let reads = vault.reads.get();
    let preview = tx.sharing(key, true, true).unwrap();
    assert!(preview.message.contains("Other applications"));
    assert_eq!(vault.reads.get(), reads);
    assert!(store.load_config().unwrap().shares.is_empty());
    let result = tx.sharing_with(key, true, false, |_, _| Ok(())).unwrap();
    assert_eq!(result.shell.unwrap().values[key], "fixture-first");
    assert_eq!(platform.get(key).unwrap().unwrap(), "fixture-first");
    assert!(platform.get("ENVUP_FICTION_PRIVATE").unwrap().is_none());
    assert!(!result.message.contains("fixture"));
    let reads = vault.reads.get();
    let report = execute(
        Command::Status {
            key: Some(key.into()),
            json: true,
        },
        &store,
        &platform,
        false,
    )
    .unwrap()
    .message;
    assert!(report.contains("\"session\":\"present\""));
    let info: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(info["variables"][0]["storage"], "native");
    assert_eq!(info["variables"][0]["delivery"], "shared");
    assert_eq!(info["variables"][0]["pending"], false);
    assert!(!report.contains("fixture"));
    let audit = crate::inspection::audit(&store, true, false)
        .unwrap()
        .message;
    assert!(audit.contains("shared_session") && !audit.contains("session_cleanup_pending"));
    assert_eq!(vault.reads.get(), reads);
    let sync = |target: &dyn Platform, shell| {
        let _lock = store.lock().unwrap();
        crate::app::sync_locked(&store, target, shell, shell, &vault)
    };
    let failed = FakePlatform::default();
    failed.set(key, "fixture-first").unwrap();
    failed.fail("set");
    let error = sync(&failed, true).unwrap_err();
    assert!(!error.to_string().contains("fixture"));
    assert!(failed.get(key).unwrap().is_none());
    assert!(store.load_state().unwrap().dirty);
    let first = sync(&platform, true).unwrap().shell.unwrap();
    assert_eq!(first.values.len(), 1);
    assert_eq!(first.values[key], "fixture-first");
    assert_eq!(vault.reads.get(), reads + 2);
    assert!(!store.load_state().unwrap().dirty);
    let result = tx.set(key, Metadata::default(), "fixture-second").unwrap();
    assert_eq!(result.shell.unwrap().values[key], "fixture-second");
    assert_eq!(platform.get(key).unwrap().unwrap(), "fixture-second");
    let login = FakePlatform::default();
    sync(&login, false).unwrap();
    assert_eq!(login.get(key).unwrap().unwrap(), "fixture-second");
    let reads = vault.reads.get();
    new_tx(false).sharing(key, false, false).unwrap();
    assert!(platform.get(key).unwrap().is_none());
    assert!(store.load_state().unwrap().managed_keys.contains(key));
    sync(&login, false).unwrap();
    assert!(login.get(key).unwrap().is_none());
    assert!(
        sync(&platform, true)
            .unwrap()
            .shell
            .unwrap()
            .unset
            .contains(key)
    );
    assert_eq!(vault.reads.get(), reads);
    assert!(store.load_config().unwrap().secrets.contains_key(key));
    tx.sharing_with(key, true, false, |_, _| Ok(())).unwrap();
    vault.fail.set("remove");
    assert!(tx.unset(key).is_err());
    assert!(platform.get(key).unwrap().is_none());
    assert!(store.load_state().unwrap().managed_keys.contains(key));
    vault.fail.set("");
    tx.cleanup().unwrap();
    assert!(
        sync(&platform, true)
            .unwrap()
            .shell
            .unwrap()
            .unset
            .contains(key)
    );
    assert!(!store.load_config().unwrap().secrets.contains_key(key));
    for path in [store.paths().config_file(), store.paths().state_file()] {
        assert!(!std::fs::read_to_string(path).unwrap().contains("fixture"));
    }
}

#[test]
fn changed_consent_and_failed_unshare_never_reactivate() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let vault = Vault::default();
    let platform = FakePlatform::default();
    let tx = transaction::Transaction {
        store: &store,
        backend: &vault,
        delivery: session::Delivery {
            platform: &platform,
            shell: true,
        },
    };
    let key = "ENVUP_FICTION_CONFIRM";
    tx.set(key, Metadata::default(), "fixture-one").unwrap();
    let change = tx.sharing_with(key, true, false, |_, _| {
        tx.set(key, Metadata::default(), "fixture-two").map(|_| ())
    });
    assert_eq!(change.unwrap_err().code(), "binding_changed");
    assert!(store.load_config().unwrap().shares.is_empty());
    tx.sharing_with(key, true, false, |_, _| Ok(())).unwrap();
    platform.fail("unset");
    let reads = vault.reads.get();
    assert_eq!(
        tx.sharing(key, false, false).unwrap_err().code(),
        "partial_failure"
    );
    assert!(store.load_config().unwrap().shares.is_empty());
    assert!(store.load_state().unwrap().dirty);
    let repaired = FakePlatform::default();
    repaired.set(key, "fixture-two").unwrap();
    let outcome = execute(
        Command::Sync {
            dry_run: false,
            json: false,
        },
        &store,
        &repaired,
        true,
    )
    .unwrap();
    assert!(outcome.shell.unwrap().unset.contains(key));
    assert!(repaired.get(key).unwrap().is_none());
    assert_eq!(vault.reads.get(), reads);
}
