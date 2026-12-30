use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use super::*;
use crate::config::Paths;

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

#[test]
fn interrupted_rotation_and_unset_never_delete_the_current_binding() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(Paths::from_root(tmp.path()));
    let vault = Vault::default();
    let tx = transaction::Transaction {
        store: &store,
        backend: &vault,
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
    let config = store.load_config().unwrap();
    assert_eq!(
        resolve(&config, "A", &vault).unwrap().as_str(),
        "fixture-new"
    );
    assert_eq!(vault.values.borrow().len(), 1);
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
    };
    let metadata = Metadata {
        note: Some("fixture-note".into()),
        rotate_after: Some(1),
        expires: None,
    };
    tx.set("A", metadata, "fixture-private").unwrap();
    let mut config = store.load_config().unwrap();
    let binding = config.secrets.get_mut("A").unwrap();
    binding.rotate_on = Some(today().to_string());
    assert_eq!(reminder(binding).unwrap(), "rotation_due");
    binding.expires = Some((today() + Duration::days(3)).to_string());
    binding.rotate_on = None;
    assert_eq!(reminder(binding).unwrap(), "expiring");
    binding.expires = Some(today().to_string());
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
    }
    assert_eq!(vault.reads.get(), 1);
    for invalid in ["2026-02-29", "2026-1-01", "0030-01-+1", "无效日期"] {
        assert!(date(invalid).is_err());
    }
}
