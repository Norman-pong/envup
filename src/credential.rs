use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, Result};

const NATIVE_SERVICE: &str = "envup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Available,
    Missing,
    Locked,
    Denied,
    Unsupported,
    Unknown,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Missing => "missing",
            Self::Locked => "locked",
            Self::Denied => "denied",
            Self::Unsupported => "unsupported",
            Self::Unknown => "unknown",
        }
    }

    fn error_code(self) -> &'static str {
        match self {
            Self::Missing => "credential_missing",
            Self::Locked => "credential_locked",
            Self::Denied => "credential_denied",
            Self::Unsupported => "credential_unsupported",
            Self::Available | Self::Unknown => "credential_unknown",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Available => "credential is available",
            Self::Missing => "credential not found",
            Self::Locked => "credential store is locked",
            Self::Denied => "access to credential store was denied",
            Self::Unsupported => "credential store is unsupported or unavailable",
            Self::Unknown => "credential store operation failed",
        }
    }
}

pub(crate) trait Backend {
    fn put(&self, id: &str, value: &str) -> Result<()>;
    fn get(&self, id: &str) -> Result<Zeroizing<String>>;
    fn remove(&self, id: &str) -> Result<()>;
    fn status(&self, id: &str) -> &'static str;
}

pub(crate) struct Native;

pub(crate) fn native_name() -> &'static str {
    NATIVE_SERVICE
}

pub(crate) fn validate_id(id: &str) -> Result<()> {
    if id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(Error::coded(
            "invalid_credential_id",
            "credential id must be 32 lowercase hexadecimal characters",
        ))
    }
}

impl Backend for Native {
    fn put(&self, id: &str, value: &str) -> Result<()> {
        validate_id(id)?;
        let entry = native_entry("store", id)?;
        entry
            .set_password(value)
            .map_err(|err| native_error("store", err))
    }

    fn get(&self, id: &str) -> Result<Zeroizing<String>> {
        validate_id(id)?;
        let entry = native_entry("read", id)?;
        let value = entry
            .get_password()
            .map_err(|err| native_error("read", err))?;
        Ok(Zeroizing::new(value))
    }

    fn remove(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        let entry = native_entry("delete", id)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(native_error("delete", err)),
        }
    }

    fn status(&self, id: &str) -> &'static str {
        if validate_id(id).is_err() {
            return State::Unknown.as_str();
        }
        native_status(id).as_str()
    }
}

fn native_entry(action: &'static str, id: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(native_name(), id).map_err(|err| native_error(action, err))
}

fn native_error(action: &'static str, err: keyring::Error) -> Error {
    match err {
        keyring::Error::Invalid(_, _) => Error::coded(
            "credential_invalid",
            format!("{action} native credential: credential request is invalid"),
        ),
        keyring::Error::TooLong(_, _) => Error::coded(
            "credential_too_long",
            format!("{action} native credential: credential exceeds store size limit"),
        ),
        keyring::Error::BadEncoding(mut data) => {
            data.zeroize();
            Error::coded(
                "credential_encoding",
                format!("{action} native credential: stored credential cannot be decoded"),
            )
        }
        keyring::Error::BadDataFormat(mut data, _) => {
            data.zeroize();
            Error::coded(
                "credential_encoding",
                format!("{action} native credential: stored credential cannot be decoded"),
            )
        }
        keyring::Error::Ambiguous(_) => Error::coded(
            "credential_ambiguous",
            format!("{action} native credential: multiple entries matched"),
        ),
        keyring::Error::BadStoreFormat(_) => Error::coded(
            "credential_unknown",
            format!("{action} native credential: credential store data is malformed"),
        ),
        other => {
            let state = keyring_state(&other);
            Error::coded(
                state.error_code(),
                format!("{action} native credential: {}", state.description()),
            )
        }
    }
}

fn keyring_state(err: &keyring::Error) -> State {
    match err {
        keyring::Error::NoDefaultStore => store_state(),
        other => keyring_state_direct(other),
    }
}

fn store_state() -> State {
    match keyring::Entry::store_status() {
        Ok(()) => State::Unknown,
        Err(err) => keyring_state_direct(err),
    }
}

fn keyring_state_direct(err: &keyring::Error) -> State {
    match err {
        keyring::Error::NoEntry => State::Missing,
        keyring::Error::NoStorageAccess(_) if cfg!(windows) => State::Locked,
        keyring::Error::NoStorageAccess(err) | keyring::Error::PlatformFailure(err) => {
            platform_error_state(err.as_ref())
        }
        keyring::Error::NotSupportedByStore(_) => State::Unsupported,
        keyring::Error::NoDefaultStore => State::Unsupported,
        keyring::Error::Invalid(parameter, _) if parameter == "platform" => State::Unsupported,
        _ => State::Unknown,
    }
}

#[cfg(windows)]
fn platform_error_state(err: &(dyn std::error::Error + Send + Sync + 'static)) -> State {
    if err.to_string() == "Windows error code 5" {
        State::Denied
    } else {
        State::Unknown
    }
}

#[cfg(target_os = "macos")]
fn platform_error_state(err: &(dyn std::error::Error + Send + Sync + 'static)) -> State {
    err.downcast_ref::<security_framework::base::Error>()
        .map_or(State::Unknown, |err| mac_state(err.code()))
}

#[cfg(target_os = "linux")]
fn platform_error_state(err: &(dyn std::error::Error + Send + Sync + 'static)) -> State {
    err.downcast_ref::<secret_service::Error>()
        .map_or(State::Unknown, linux_state)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn platform_error_state(_err: &(dyn std::error::Error + Send + Sync + 'static)) -> State {
    State::Unsupported
}

#[cfg(target_os = "macos")]
fn native_status(id: &str) -> State {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};

    let keychain = match SecKeychain::default_for_domain(SecPreferencesDomain::User) {
        Ok(keychain) => keychain,
        Err(err) => return mac_state(err.code()),
    };
    let keychains = [keychain];
    let mut options = ItemSearchOptions::new();
    options
        .keychains(&keychains)
        .class(ItemClass::generic_password())
        .service(native_name())
        .account(id)
        .load_attributes(true)
        .load_data(false)
        .load_refs(false)
        .limit(1);
    match options.search() {
        Ok(items) if !items.is_empty() => State::Available,
        Ok(_) => State::Missing,
        Err(err) => mac_state(err.code()),
    }
}

#[cfg(target_os = "macos")]
fn mac_state(code: i32) -> State {
    match code {
        -25300 => State::Missing,
        -25308 => State::Locked,
        -128 | -61 | -25244 | -25292 | -25293 | -34018 => State::Denied,
        -4 | -25291 | -25294 | -25295 => State::Unsupported,
        _ => State::Unknown,
    }
}

#[cfg(target_os = "linux")]
fn native_status(id: &str) -> State {
    use std::collections::HashMap;

    use secret_service::EncryptionType;
    use secret_service::blocking::SecretService;

    let service = match SecretService::connect(EncryptionType::Dh) {
        Ok(service) => service,
        Err(err) => return linux_state(&err),
    };
    let attributes = HashMap::from([("service", native_name()), ("username", id)]);
    match service.search_items(attributes) {
        Ok(found) if !found.unlocked.is_empty() => State::Available,
        Ok(found) if !found.locked.is_empty() => State::Locked,
        Ok(_) => State::Missing,
        Err(err) => linux_state(&err),
    }
}

#[cfg(target_os = "linux")]
fn linux_state(err: &secret_service::Error) -> State {
    match err {
        secret_service::Error::Locked => State::Locked,
        secret_service::Error::Prompt | secret_service::Error::PromptDisconnected => State::Denied,
        secret_service::Error::Unavailable => State::Unsupported,
        secret_service::Error::Zbus(inner) => linux_message_state(&inner.to_string()),
        secret_service::Error::ZbusFdo(inner) => linux_message_state(&format!("{inner:?}")),
        _ => State::Unknown,
    }
}

#[cfg(target_os = "linux")]
fn linux_message_state(message: &str) -> State {
    let lowered = message.to_ascii_lowercase();
    if ["locked", "interactiveauthorizationrequired"]
        .iter()
        .any(|marker| lowered.contains(*marker))
    {
        State::Locked
    } else if ["accessdenied", "authfailed", "permissiondenied"]
        .iter()
        .any(|marker| lowered.contains(*marker))
    {
        State::Denied
    } else if [
        "serviceunknown",
        "namehasnoowner",
        "notsupported",
        "unsupported",
        "unknowninterface",
        "unknownmethod",
        "unknownobject",
        "unknownproperty",
        "noserver",
        "filenotfound",
        "badaddress",
        "no such file",
        "connection refused",
    ]
    .iter()
    .any(|marker| lowered.contains(*marker))
    {
        State::Unsupported
    } else {
        State::Unknown
    }
}

#[cfg(target_os = "windows")]
fn native_status(id: &str) -> State {
    match keyring::Entry::new(native_name(), id).and_then(|entry| entry.inner.get_attributes()) {
        Ok(_) => State::Available,
        Err(err) => keyring_state(&err),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn native_status(_id: &str) -> State {
    State::Unsupported
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn states_have_stable_names() {
        assert_eq!(State::Available.as_str(), "available");
        assert_eq!(State::Missing.as_str(), "missing");
        assert_eq!(State::Locked.as_str(), "locked");
        assert_eq!(State::Denied.as_str(), "denied");
        assert_eq!(State::Unsupported.as_str(), "unsupported");
        assert_eq!(State::Unknown.as_str(), "unknown");
    }

    #[test]
    fn native_name_is_envup_service() {
        assert_eq!(native_name(), "envup");
    }

    #[test]
    fn validates_lowercase_hex_ids_without_echoing_input() {
        validate_id(VALID_ID).unwrap();
        for invalid in [
            "",
            "native:0123456789abcdef0123456789abcdef",
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef0123456789abcdeg",
            "fixture-injected",
            "0123456789abcdef0123456789abcde ",
        ] {
            let err = validate_id(invalid).unwrap_err();
            assert_eq!(err.code(), "invalid_credential_id");
        }
        let err = validate_id("fixture-injected-id").unwrap_err();
        assert!(!err.to_string().contains("fixture"));
    }

    #[test]
    fn native_rejects_invalid_ids_before_touching_store() {
        let native = Native;
        assert_eq!(native.status("native:fixture"), "unknown");
        assert_eq!(native.status("fixture-secret-id"), "unknown");
        let err = native
            .put("fixture-secret-id", "fixture-value")
            .unwrap_err();
        assert_eq!(err.code(), "invalid_credential_id");
        assert!(native.get("fixture-secret-id").is_err());
        assert!(native.remove("fixture-secret-id").is_err());
        assert!(
            native
                .put(&format!("native:{VALID_ID}"), "fixture-value")
                .is_err()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_status_codes_map_to_distinct_states() {
        assert_eq!(mac_state(-25300), State::Missing);
        assert_eq!(mac_state(-25308), State::Locked);
        assert_eq!(mac_state(-25293), State::Denied);
        assert_eq!(mac_state(-4), State::Unsupported);
        assert_eq!(mac_state(-1), State::Unknown);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_error_variants_map_to_distinct_states() {
        assert_eq!(linux_state(&secret_service::Error::Locked), State::Locked);
        assert_eq!(
            linux_state(&secret_service::Error::Unavailable),
            State::Unsupported
        );
        assert_eq!(linux_state(&secret_service::Error::Prompt), State::Denied);
        assert_eq!(
            linux_state(&secret_service::Error::NoResult),
            State::Unknown
        );
        assert_eq!(
            linux_message_state("org.freedesktop.Secret.Error.IsLocked"),
            State::Locked
        );
        assert_eq!(
            linux_message_state("InteractiveAuthorizationRequired"),
            State::Locked
        );
        assert_eq!(linux_message_state("AccessDenied"), State::Denied);
        assert_eq!(linux_message_state("ServiceUnknown"), State::Unsupported);
        assert_eq!(linux_message_state("unexpected"), State::Unknown);
    }

    #[cfg(windows)]
    #[test]
    fn windows_platform_failures_use_stable_variants_only() {
        let error = || std::io::Error::other("fixture");
        assert_eq!(
            keyring_state(&keyring::Error::NoStorageAccess(Box::new(error()))),
            State::Locked
        );
        assert_eq!(
            keyring_state(&keyring::Error::PlatformFailure(Box::new(error()))),
            State::Unknown
        );
    }
}
