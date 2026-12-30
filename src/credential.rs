use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use wait_timeout::ChildExt;
use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, Result};

const NATIVE_SERVICE: &str = "envup";
const MAX_EXTERNAL_LENGTH: usize = 2048;
const EXTERNAL_TIMEOUT: Duration = Duration::from_secs(10);
const EXTERNAL_OUTPUT_LIMIT: usize = 1024 * 1024;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExternalTarget<'a> {
    OnePassword(&'a str),
    Bitwarden(&'a str),
}

impl ExternalTarget<'_> {
    fn program(self) -> &'static str {
        match self {
            Self::OnePassword(_) => "op",
            Self::Bitwarden(_) => "bw",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::OnePassword(_) => "1Password CLI",
            Self::Bitwarden(_) => "Bitwarden CLI",
        }
    }

    fn arguments(self) -> Vec<OsString> {
        match self {
            Self::OnePassword(source) => vec![
                OsString::from("read"),
                OsString::from("--no-newline"),
                OsString::from(source),
            ],
            Self::Bitwarden(id) => vec![
                OsString::from("get"),
                OsString::from("password"),
                OsString::from("--raw"),
                OsString::from(id),
            ],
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

pub(crate) fn validate_external(source: &str) -> Result<()> {
    parse_external(source).map(|_| ())
}

pub(crate) fn external(source: &str) -> Result<Zeroizing<String>> {
    let target = parse_external(source)?;
    let program = resolve_external_program(target.program())
        .ok_or_else(|| external_unavailable(target.label()))?;
    execute_external(target, &program, EXTERNAL_TIMEOUT, EXTERNAL_OUTPUT_LIMIT)
}

pub(crate) fn external_status(source: &str) -> &'static str {
    let Ok(target) = parse_external(source) else {
        return State::Unsupported.as_str();
    };
    if resolve_external_program(target.program()).is_some() {
        State::Unknown.as_str()
    } else {
        State::Unsupported.as_str()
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

fn parse_external(source: &str) -> Result<ExternalTarget<'_>> {
    if source.is_empty()
        || source.len() > MAX_EXTERNAL_LENGTH
        || source
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(invalid_external());
    }
    if let Some(rest) = source.strip_prefix("op://") {
        let mut parts = rest.split('/');
        let (Some(vault), Some(item), Some(field), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid_external());
        };
        if [vault, item, field].into_iter().all(valid_op_segment) {
            return Ok(ExternalTarget::OnePassword(source));
        }
        return Err(invalid_external());
    }
    if let Some(uuid) = source.strip_prefix("bw://")
        && valid_uuid(uuid)
    {
        return Ok(ExternalTarget::Bitwarden(uuid));
    }
    Err(invalid_external())
}

fn invalid_external() -> Error {
    Error::coded(
        "invalid_external_source",
        "external credential source must be op://vault/item/field or bw://UUID",
    )
}

fn valid_op_segment(segment: &str) -> bool {
    if segment.is_empty() || segment == "." || segment == ".." {
        return false;
    }
    let mut characters = segment.chars();
    while let Some(character) = characters.next() {
        if character == '%' {
            let Some(high) = characters.next() else {
                return false;
            };
            let Some(low) = characters.next() else {
                return false;
            };
            if !high.is_ascii_hexdigit() || !low.is_ascii_hexdigit() {
                return false;
            }
        } else if character.is_ascii() {
            if !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '~')) {
                return false;
            }
        } else if character.is_control() || character.is_whitespace() {
            return false;
        }
    }
    true
}

fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn execute_external(
    target: ExternalTarget<'_>,
    program: &Path,
    timeout: Duration,
    output_limit: usize,
) -> Result<Zeroizing<String>> {
    let arguments = target.arguments();
    let output = run_command(program, &arguments, target.label(), timeout, output_limit)?;
    decode_external_output(output)
}

fn run_command(
    program: &Path,
    arguments: &[OsString],
    label: &'static str,
    timeout: Duration,
    output_limit: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| external_unavailable(label))?;
    let Some(stdout) = child.stdout.take() else {
        stop_child(&mut child);
        return Err(external_failed(label));
    };
    let (sender, receiver) = mpsc::sync_channel(1);
    let read_limit = (output_limit as u64).saturating_add(1);
    if thread::Builder::new()
        .name("envup-credential-reader".to_owned())
        .spawn(move || {
            let mut limited = stdout.take(read_limit);
            let mut data = Zeroizing::new(Vec::new());
            let result = limited.read_to_end(&mut data).map(|_| data);
            let _ = sender.send(result);
        })
        .is_err()
    {
        stop_child(&mut child);
        return Err(external_failed(label));
    }
    let started = Instant::now();
    let data = match receiver.recv_timeout(timeout) {
        Ok(Ok(data)) if data.len() <= output_limit => data,
        result => {
            stop_child(&mut child);
            return Err(match result {
                Ok(Ok(_)) => external_output_limit(label),
                Err(RecvTimeoutError::Timeout) => external_timeout(label),
                _ => external_failed(label),
            });
        }
    };
    let exit = match child.wait_timeout(timeout.saturating_sub(started.elapsed())) {
        Ok(Some(exit)) => exit,
        result => {
            stop_child(&mut child);
            return Err(if result.is_err() {
                external_failed(label)
            } else {
                external_timeout(label)
            });
        }
    };
    if !exit.success() {
        let detail = match exit.code() {
            Some(code) => format!("exited with status {code}"),
            None => "terminated by signal".to_owned(),
        };
        return Err(Error::coded(
            "credential_external_failed",
            format!("{label} {detail}"),
        ));
    }
    Ok(data)
}

fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn external_unavailable(label: &'static str) -> Error {
    Error::coded(
        "credential_external_unavailable",
        format!("{label} could not be started"),
    )
}

fn external_failed(label: &'static str) -> Error {
    Error::coded(
        "credential_external_failed",
        format!("execution of {label} failed"),
    )
}

fn external_timeout(label: &'static str) -> Error {
    Error::coded("credential_external_timeout", format!("{label} timed out"))
}

fn external_output_limit(label: &'static str) -> Error {
    Error::coded(
        "credential_external_output_limit",
        format!("{label} produced too much output"),
    )
}

fn decode_external_output(output: Zeroizing<Vec<u8>>) -> Result<Zeroizing<String>> {
    if output.contains(&0) {
        return Err(Error::coded(
            "credential_invalid_value",
            "external credential contains a NUL byte",
        ));
    }
    let text = std::str::from_utf8(&output).map_err(|_| {
        Error::coded(
            "credential_invalid_value",
            "external credential is not valid UTF-8",
        )
    })?;
    Ok(Zeroizing::new(text.to_owned()))
}

fn resolve_external_program(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    resolve_external_program_in(program, &path)
}

fn resolve_external_program_in(program: &str, path: &OsStr) -> Option<PathBuf> {
    let name = external_candidate_name(program);
    std::env::split_paths(path)
        .filter(|directory| directory.is_absolute() && !directory.as_os_str().is_empty())
        .map(|directory| directory.join(&name))
        .find(|candidate| candidate.is_absolute() && is_external_executable(candidate))
}

#[cfg(windows)]
fn external_candidate_name(program: &str) -> OsString {
    let mut name = OsString::from(program);
    name.push(".exe");
    name
}

#[cfg(not(windows))]
fn external_candidate_name(program: &str) -> OsString {
    OsString::from(program)
}

#[cfg(unix)]
fn is_external_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_external_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
fn is_external_executable(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_ID: &str = "0123456789abcdef0123456789abcdef";
    const VALID_UUID: &str = "123e4567-e89b-12d3-a456-426614174000";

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
    fn validates_external_sources_strictly() {
        validate_external("op://vault/item/field").unwrap();
        validate_external("op://Vault%20Name/item-name/field.name").unwrap();
        validate_external(&format!("bw://{VALID_UUID}")).unwrap();
        validate_external(&format!("bw://{}", VALID_UUID.to_ascii_uppercase())).unwrap();
        for invalid in [
            "",
            "native:0123456789abcdef0123456789abcdef",
            "fixture://vault/item/field",
            "op://vault/item",
            "op://vault/item/field/extra",
            "op://vault//field",
            "op:///item/field",
            "op://vault/item/field?copy=true",
            "op://vault/item/field#fragment",
            "op://vault/item/$(fixture)",
            "op://vault/item/field;fixture",
            "op://vault/item/field&fixture",
            "op://vault/item/%2",
            "op://vault/item/%zz",
            "op://vault/../field",
            "op://vault/item /field",
            "op://vault/item/field\n",
            "op://vault/item/field\r\n",
            "BW://123e4567-e89b-12d3-a456-426614174000",
            "bw://not-a-uuid",
            "bw://123e4567-e89b-12d3-a456-42661417400",
            "bw://123e4567-e89b-12d3-a456-426614174000/extra",
            "bw://123e4567-e89b-12d3-a456-426614174000?x=1",
            "bw://123e4567-e89b-12d3-a456-42661417400g",
        ] {
            let err = validate_external(invalid).unwrap_err();
            assert_eq!(err.code(), "invalid_external_source");
        }
        let err = validate_external("op://fixture-vault/fixture-item/fixture-field?fixture-marker")
            .unwrap_err();
        assert!(!err.to_string().contains("fixture"));
        let long = format!("op://{}/item/field", "fixture".repeat(400));
        let err = validate_external(&long).unwrap_err();
        assert_eq!(err.code(), "invalid_external_source");
        assert!(!err.to_string().contains("fixture"));
    }

    #[test]
    fn external_status_rejects_malformed_sources_without_probing() {
        assert_eq!(
            external("fixture://bad").unwrap_err().code(),
            "invalid_external_source"
        );
        assert_eq!(external_status("fixture://bad"), "unsupported");
        assert_eq!(external_status("bw://not-a-uuid"), "unsupported");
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

    #[test]
    fn decodes_output_without_trimming() {
        assert_eq!(
            decode_external_output(Zeroizing::new(b"fixture-value\n".to_vec()))
                .unwrap()
                .as_str(),
            "fixture-value\n"
        );
        assert_eq!(
            decode_external_output(Zeroizing::new(b"fixture-value\r\n".to_vec()))
                .unwrap()
                .as_str(),
            "fixture-value\r\n"
        );
        assert_eq!(
            decode_external_output(Zeroizing::new(b"fixture-value\n\n".to_vec()))
                .unwrap()
                .as_str(),
            "fixture-value\n\n"
        );
        assert_eq!(
            decode_external_output(Zeroizing::new(
                b"fixture line one\nfixture line two\n".to_vec()
            ))
            .unwrap()
            .as_str(),
            "fixture line one\nfixture line two\n"
        );
        assert_eq!(
            decode_external_output(Zeroizing::new(b" fixture-value ".to_vec()))
                .unwrap()
                .as_str(),
            " fixture-value "
        );
        assert_eq!(
            decode_external_output(Zeroizing::new(Vec::new()))
                .unwrap()
                .as_str(),
            ""
        );
    }

    #[test]
    fn rejects_nul_and_non_utf8_output_without_echoing_data() {
        let err = decode_external_output(Zeroizing::new(b"fixture-value\0fixture-marker".to_vec()))
            .unwrap_err();
        assert_eq!(err.code(), "credential_invalid_value");
        assert!(!err.to_string().contains("fixture"));
        let err = decode_external_output(Zeroizing::new(vec![0xff, 0xfe, 0xfd])).unwrap_err();
        assert_eq!(err.code(), "credential_invalid_value");
        assert!(!err.to_string().contains("255"));
    }

    #[test]
    fn missing_external_program_fails_without_raw_diagnostics() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("fixture-missing-tool");
        let target = parse_external("op://vault/item/field").unwrap();
        let err = execute_external(target, &missing, Duration::from_secs(1), 1024).unwrap_err();
        assert_eq!(err.code(), "credential_external_unavailable");
        assert!(!err.to_string().contains("fixture-missing-tool"));
    }

    #[test]
    fn external_program_resolution_requires_absolute_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        let empty_path = std::env::join_paths([&empty]).unwrap();
        assert!(resolve_external_program_in("op", OsStr::new("")).is_none());
        assert!(resolve_external_program_in("op", OsStr::new("relative/bin")).is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let op = bin.join("op");
            std::fs::write(&op, b"#!/bin/sh\nexit 97\n").unwrap();
            std::fs::set_permissions(&op, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(resolve_external_program_in("op", &path), Some(op.clone()));
            assert!(resolve_external_program_in("bw", &path).is_none());
            assert!(resolve_external_program_in("op", &empty_path).is_none());
            let bw = bin.join("bw");
            std::fs::write(&bw, b"#!/bin/sh\nexit 97\n").unwrap();
            std::fs::set_permissions(&bw, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(resolve_external_program_in("bw", &path).is_none());
            let mixed = std::env::join_paths([Path::new("relative/bin"), bin.as_path()]).unwrap();
            assert_eq!(resolve_external_program_in("op", &mixed), Some(op));
        }
        #[cfg(windows)]
        {
            let op = bin.join("op.exe");
            std::fs::write(&op, b"fixture").unwrap();
            assert_eq!(resolve_external_program_in("op", &path), Some(op));
            assert!(resolve_external_program_in("bw", &path).is_none());
            assert!(resolve_external_program_in("op", &empty_path).is_none());
            for name in ["bw.bat", "bw.cmd", "bw"] {
                std::fs::write(bin.join(name), b"fixture").unwrap();
            }
            assert!(resolve_external_program_in("bw", &path).is_none());
            let mixed = std::env::join_paths([Path::new("relative/bin"), bin.as_path()]).unwrap();
            assert_eq!(
                resolve_external_program_in("op", &mixed),
                Some(bin.join("op.exe"))
            );
        }
        #[cfg(not(any(unix, windows)))]
        {
            assert!(resolve_external_program_in("op", &path).is_none());
            assert!(resolve_external_program_in("op", &empty_path).is_none());
        }
    }

    #[cfg(unix)]
    fn fake_tool(directory: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = directory.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn fake_op_receives_fixed_arguments_and_uses_noninteractive_stdin() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(
            tmp.path(),
            "fake-op",
            r#"if [ "$1" = "read" ] && [ "$2" = "--no-newline" ] && [ "$3" = "op://vault/item/field" ]; then
  if IFS= read -r _; then
    exit 65
  fi
  printf 'fixture-secret-value\n'
else
  exit 64
fi"#,
        );
        let target = parse_external("op://vault/item/field").unwrap();
        let value = execute_external(target, &script, Duration::from_secs(2), 1024).unwrap();
        assert_eq!(value.as_str(), "fixture-secret-value\n");
    }

    #[cfg(unix)]
    #[test]
    fn fake_bw_receives_fixed_arguments_with_uuid_only() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(
            tmp.path(),
            "fake-bw",
            r#"if [ "$1" = "get" ] && [ "$2" = "password" ] && [ "$3" = "--raw" ] && [ "$4" = "123e4567-e89b-12d3-a456-426614174000" ] && [ "$#" = "4" ]; then
  printf 'fixture-bw-value\r\n'
else
  exit 64
fi"#,
        );
        let source = format!("bw://{VALID_UUID}");
        let target = parse_external(&source).unwrap();
        let value = execute_external(target, &script, Duration::from_secs(2), 1024).unwrap();
        assert_eq!(value.as_str(), "fixture-bw-value\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn fake_tool_raw_line_endings_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(
            tmp.path(),
            "fake-crlf",
            r#"printf 'fixture-line-one\r\nfixture-line-two\r\n'"#,
        );
        let target = parse_external("op://vault/item/field").unwrap();
        let value = execute_external(target, &script, Duration::from_secs(2), 1024).unwrap();
        assert_eq!(value.as_str(), "fixture-line-one\r\nfixture-line-two\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn fake_tool_nonzero_exit_hides_stderr_and_stdout() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(
            tmp.path(),
            "fake-fail",
            r#"printf 'fixture-raw-diagnostic' >&2
printf 'fixture-secret-output'
exit 7"#,
        );
        let target = parse_external("op://vault/item/field").unwrap();
        let err = execute_external(target, &script, Duration::from_secs(2), 1024).unwrap_err();
        assert_eq!(err.code(), "credential_external_failed");
        let message = err.to_string();
        assert!(message.contains("1Password CLI"));
        assert!(message.contains("status 7"));
        assert!(!message.contains("fixture"));
    }

    #[cfg(unix)]
    #[test]
    fn fake_tool_timeout_kills_and_reclaims_child() {
        let tmp = tempfile::tempdir().unwrap();
        for body in ["exec sleep 5", "exec 1>&-\nexec sleep 5"] {
            let script = fake_tool(tmp.path(), "fake-slow", body);
            let target = parse_external("op://vault/item/field").unwrap();
            let started = Instant::now();
            let err =
                execute_external(target, &script, Duration::from_millis(100), 1024).unwrap_err();
            assert_eq!(err.code(), "credential_external_timeout");
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(!err.to_string().contains("fixture"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn fake_tool_short_lived_child_with_descendant_holding_pipe_does_not_block() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(
            tmp.path(),
            "fake-descendant",
            "printf 'fixture-value'\n( sleep 5 ) &\nexit 0",
        );
        let target = parse_external("op://vault/item/field").unwrap();
        let started = Instant::now();
        let err = execute_external(target, &script, Duration::from_millis(100), 1024).unwrap_err();
        assert_eq!(err.code(), "credential_external_timeout");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn fake_tool_overflow_is_limited_and_killed_early() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(
            tmp.path(),
            "fake-loud",
            "printf '0123456789abcdef0123456789abcdef'\nexec sleep 5",
        );
        let target = parse_external("op://vault/item/field").unwrap();
        let started = Instant::now();
        let err = execute_external(target, &script, Duration::from_secs(5), 16).unwrap_err();
        assert_eq!(err.code(), "credential_external_output_limit");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn fake_tool_exact_output_limit_is_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_tool(tmp.path(), "fake-exact", "printf '0123456789abcdef'");
        let target = parse_external("op://vault/item/field").unwrap();
        let value = execute_external(target, &script, Duration::from_secs(2), 16).unwrap();
        assert_eq!(value.as_str(), "0123456789abcdef");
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
