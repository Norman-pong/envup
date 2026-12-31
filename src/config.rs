use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, io};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    pub fn discover() -> Result<Self> {
        if let Some(path) = std::env::var_os("ENVUP_CONFIG_DIR") {
            if path.is_empty() {
                return Err(Error::Message(
                    "ENVUP_CONFIG_DIR must not be empty".to_owned(),
                ));
            }
            return Ok(Self::from_root(path));
        }

        let base = BaseDirs::new()
            .ok_or_else(|| Error::Message("cannot determine the user home directory".to_owned()))?;

        #[cfg(windows)]
        let root = base.config_dir().join("envup");

        #[cfg(not(windows))]
        let root = {
            let xdg = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute());
            xdg.unwrap_or_else(|| base.home_dir().join(".config"))
                .join("envup")
        };

        Ok(Self::from_root(root))
    }

    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn state_file(&self) -> PathBuf {
        self.root.join("state.toml")
    }

    pub fn lock_file(&self) -> PathBuf {
        self.root.join(".lock")
    }

    pub fn launch_agent_file(&self) -> PathBuf {
        BaseDirs::new()
            .map(|base| {
                base.home_dir()
                    .join("Library/LaunchAgents/com.zhimingcool.envup.plist")
            })
            .unwrap_or_else(|| self.root.join("LaunchAgents/com.zhimingcool.envup.plist"))
    }

    pub fn environment_file(&self) -> PathBuf {
        self.root
            .parent()
            .unwrap_or(&self.root)
            .join("environment.d/60-envup.conf")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    pub sensitive: BTreeMap<String, bool>,
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, Secret>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[serde(rename = "environments", alias = "profiles")]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub grants: BTreeSet<crate::scope::Grant>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shares: BTreeMap<String, ShareTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareTarget {
    Launchd,
    Systemd,
    WindowsPlaintextRegistry,
}

impl ShareTarget {
    pub fn local() -> Self {
        if cfg!(windows) {
            Self::WindowsPlaintextRegistry
        } else if cfg!(target_os = "macos") {
            Self::Launchd
        } else {
            Self::Systemd
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub source: String,
    #[serde(default)]
    pub login: bool,
    #[serde(default)]
    pub manual: bool,
    pub environment: Option<String>,
    pub note: Option<String>,
    pub expires: Option<String>,
    pub rotate_on: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, String>,
}

pub(crate) fn lookup<'a, T>(map: &'a BTreeMap<String, T>, key: &str) -> Option<&'a str> {
    lookup_for_platform(map, key, cfg!(windows))
}

pub(crate) fn lookup_for_platform<'a, T>(
    map: &'a BTreeMap<String, T>,
    key: &str,
    case_insensitive: bool,
) -> Option<&'a str> {
    if case_insensitive {
        map.keys()
            .find(|k| k.eq_ignore_ascii_case(key))
            .map(String::as_str)
    } else {
        map.get_key_value(key).map(|(key, _)| key.as_str())
    }
}

pub(crate) fn normalized(key: &str) -> String {
    if cfg!(windows) {
        key.to_ascii_uppercase()
    } else {
        key.to_owned()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            variables: BTreeMap::new(),
            sensitive: BTreeMap::new(),
            notes: BTreeMap::new(),
            secrets: BTreeMap::new(),
            profiles: BTreeMap::new(),
            grants: BTreeSet::new(),
            shares: BTreeMap::new(),
        }
    }
}

impl Config {
    pub(crate) fn ensure_environment(&mut self, secret: &Secret) {
        if let Some(name) = &secret.environment
            && lookup(&self.profiles, name).is_none()
        {
            self.profiles.insert(name.clone(), Profile::default());
        }
    }

    pub fn portable(&self) -> Self {
        Self {
            version: self.version,
            variables: self.variables.clone(),
            notes: self.notes.clone(),
            sensitive: self.sensitive.clone(),
            profiles: self
                .profiles
                .iter()
                .map(|(name, p)| {
                    (
                        name.clone(),
                        Profile {
                            variables: p.variables.clone(),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    pub(crate) fn validate_portable(&self) -> Result<()> {
        if !self.shares.is_empty()
            || !self.grants.is_empty()
            || !self.secrets.is_empty()
            || self
                .profiles
                .values()
                .any(|profile| !profile.secrets.is_empty())
        {
            return Err(Error::coded(
                "invalid_import_config",
                "plain imports cannot carry credentials, bindings or grants",
            ));
        }
        self.validate()
            .map_err(|_| Error::coded("invalid_import_config", "invalid portable configuration"))
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != FORMAT_VERSION {
            return Err(Error::Message(format!(
                "unsupported config version {}; expected {}",
                self.version, FORMAT_VERSION
            )));
        }

        for (key, value) in &self.variables {
            validate_key(key)?;
            validate_value(value)?;
        }

        for key in self.sensitive.keys() {
            if !self.variables.contains_key(key) {
                return Err(Error::Message(format!(
                    "sensitive display override references unmanaged variable {key}"
                )));
            }
        }

        for (key, note) in &self.notes {
            if !self.variables.contains_key(key) {
                return Err(Error::Message(format!(
                    "note references unmanaged variable {key}"
                )));
            }
            validate_note(note).map_err(|_| {
                Error::Message(format!("note for {key} cannot contain control characters"))
            })?;
        }

        let mut ids = BTreeSet::new();
        for (key, secret) in &self.secrets {
            crate::secret::validate_alias(key)?;
            crate::secret::validate(secret)?;
            if lookup(&self.variables, key).is_some() {
                return Err(Error::coded(
                    "secret_conflict",
                    format!("{key} is also a private variable"),
                ));
            }
            if let Some(id) = secret.source.strip_prefix("native:")
                && !ids.insert(id)
            {
                return Err(Error::Message(
                    "duplicate native credential reference".into(),
                ));
            }
        }
        for (name, profile) in &self.profiles {
            crate::profile::validate(name, profile, self)?;
        }
        for (name, target) in &self.shares {
            if *target != ShareTarget::local()
                || !self.secrets.get(name).is_some_and(|s| {
                    s.source.starts_with("native:")
                        && !s.login
                        && !s.manual
                        && s.environment.is_none()
                        && s.expires.is_none()
                })
            {
                return Err(Error::coded(
                    "share_conflict",
                    "session sharing requires a local unrestricted, non-expiring native value and consent for this platform; unshare before changing policy",
                ));
            }
        }
        for grant in &self.grants {
            grant.validate(self)?;
        }
        if cfg!(windows) {
            let mut profiles = BTreeSet::new();
            if self
                .profiles
                .keys()
                .any(|name| !profiles.insert(normalized(name)))
            {
                return Err(Error::Message("duplicate scope name on Windows".into()));
            }
            let mut names = BTreeSet::new();
            for key in self.variables.keys().chain(self.secrets.keys()) {
                if !names.insert(key.to_lowercase()) {
                    return Err(Error::Message(format!(
                        "variable name {key} conflicts with another name on Windows"
                    )));
                }
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub version: u32,
    #[serde(default)]
    pub managed_keys: BTreeSet<String>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub credential_cleanup: BTreeSet<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            managed_keys: BTreeSet::new(),
            dirty: false,
            credential_cleanup: BTreeSet::new(),
        }
    }
}

impl State {
    pub fn validate(&self) -> Result<()> {
        if self.version != FORMAT_VERSION {
            return Err(Error::Message(format!(
                "unsupported state version {}; expected {}",
                self.version, FORMAT_VERSION
            )));
        }
        for key in &self.managed_keys {
            validate_key(key)?;
        }
        for id in &self.credential_cleanup {
            crate::credential::validate_id(id)?;
        }
        Ok(())
    }
}

fn managed_keys(config: &Config, state: &State) -> BTreeSet<String> {
    let mut keys = state.managed_keys.clone();
    keys.extend(config.variables.keys().chain(config.shares.keys()).cloned());
    keys
}

pub(crate) fn managed_keys_for_platform(
    config: &Config,
    state: &State,
    case_insensitive: bool,
) -> BTreeSet<String> {
    let keys = managed_keys(config, state);
    if !case_insensitive {
        return keys;
    }

    let mut canonical = BTreeMap::new();
    for key in keys {
        let normalized = key.to_ascii_lowercase();
        if config.variables.contains_key(&key) || config.shares.contains_key(&key) {
            canonical.insert(normalized, key);
        } else {
            canonical.entry(normalized).or_insert(key);
        }
    }
    canonical.into_values().collect()
}

fn invalid_toml(action: &str, path: &Path, error: toml::de::Error) -> Error {
    let location = error
        .span()
        .map(|span| format!(" at byte {}", span.start))
        .unwrap_or_default();
    Error::Message(format!(
        "{action} {}{location}; check the document syntax and schema",
        path.display()
    ))
}

#[derive(Debug, Clone)]
pub struct Store {
    paths: Paths,
}

impl Store {
    pub fn discover() -> Result<Self> {
        Ok(Self::new(Paths::discover()?))
    }

    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn lock(&self) -> Result<StoreLock> {
        ensure_private_root(self.paths.root())?;
        let path = self.paths.lock_file();
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| io("cannot open lock", &path, error))?;
        file.lock()
            .map_err(|error| io("cannot lock", &path, error))?;
        Ok(StoreLock { _file: file })
    }

    pub fn read_snapshot(&self) -> Result<(Config, State, Option<StoreLock>)> {
        if let Some(lock) = self.shared_lock()? {
            return Ok((self.load_config()?, self.load_state()?, Some(lock)));
        }

        let config = self.load_config()?;
        let state = self.load_state()?;
        if !self.lock_exists()? {
            return Ok((config, state, None));
        }

        let lock = self.shared_lock()?.ok_or_else(|| {
            Error::Message("envup lock disappeared while reading state".to_owned())
        })?;
        Ok((self.load_config()?, self.load_state()?, Some(lock)))
    }

    pub fn lock_exists(&self) -> Result<bool> {
        let path = self.paths.lock_file();
        path.try_exists()
            .map_err(|error| io("cannot inspect lock", path, error))
    }

    fn shared_lock(&self) -> Result<Option<StoreLock>> {
        let path = self.paths.lock_file();
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io("cannot open lock", path, error)),
        };
        file.lock_shared()
            .map_err(|error| io("cannot lock", &path, error))?;
        Ok(Some(StoreLock { _file: file }))
    }

    pub fn load_config(&self) -> Result<Config> {
        let path = self.paths.config_file();
        match std::fs::read_to_string(&path) {
            Ok(contents) => {
                let config: Config = toml::from_str(&contents)
                    .map_err(|error| invalid_toml("invalid config", &path, error))?;
                config.validate()?;
                Ok(config)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(error) => Err(io("cannot read config", path, error)),
        }
    }

    pub fn save_config(&self, config: &Config) -> Result<()> {
        config.validate()?;
        ensure_private_root(self.paths.root())?;
        let contents = toml::to_string_pretty(config)
            .map_err(|error| Error::Message(format!("cannot serialize config: {error}")))?;
        write_atomic(&self.paths.config_file(), contents.as_bytes(), 0o600)
    }

    pub fn load_state(&self) -> Result<State> {
        let path = self.paths.state_file();
        match std::fs::read_to_string(&path) {
            Ok(contents) => {
                let state: State = toml::from_str(&contents)
                    .map_err(|error| invalid_toml("invalid state", &path, error))?;
                state.validate()?;
                Ok(state)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(io("cannot read state", path, error)),
        }
    }

    pub fn save_state(&self, state: &State) -> Result<()> {
        state.validate()?;
        ensure_private_root(self.paths.root())?;
        let contents = toml::to_string_pretty(state)
            .map_err(|error| Error::Message(format!("cannot serialize state: {error}")))?;
        write_atomic(&self.paths.state_file(), contents.as_bytes(), 0o600)
    }
}

#[derive(Debug)]
pub struct StoreLock {
    _file: File,
}

pub fn validate_key(key: &str) -> Result<()> {
    let mut chars = key.chars();
    let valid_first = chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_');
    if !valid_first || !chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return Err(Error::Message(format!("invalid variable name: {key}")));
    }
    Ok(())
}

pub fn validate_value(value: &str) -> Result<()> {
    if value.contains('\0') {
        return Err(Error::Message(
            "environment values cannot contain NUL".to_owned(),
        ));
    }
    Ok(())
}

pub fn validate_note(note: &str) -> Result<()> {
    if note.chars().any(char::is_control) {
        return Err(Error::Message(
            "notes cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

pub fn write_derived(path: &Path, contents: &[u8], mode: u32) -> Result<bool> {
    match std::fs::read(path) {
        Ok(existing) if existing == contents => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io("cannot read derived file", path, error)),
    }
    write_atomic(path, contents, mode)?;
    Ok(true)
}

fn write_atomic(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Message(format!("path has no parent: {}", path.display())))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| io("cannot create directory", parent, error))?;

    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| io("cannot create temporary file", parent, error))?;
    set_mode(temporary.as_file(), mode)
        .map_err(|error| io("cannot set permissions", path, error))?;
    temporary
        .write_all(contents)
        .and_then(|()| temporary.as_file_mut().sync_all())
        .map_err(|error| io("cannot write temporary file", path, error))?;
    temporary
        .persist(path)
        .map_err(|error| io("cannot replace file", path, error.error))?;

    #[cfg(unix)]
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| io("cannot sync directory", parent, error))?;

    Ok(())
}

pub(crate) fn ensure_private_root(root: &Path) -> Result<()> {
    std::fs::create_dir_all(root)
        .map_err(|error| io("cannot create config directory", root, error))?;
    secure_root(root)
}

#[cfg(unix)]
fn secure_root(root: &Path) -> Result<()> {
    set_mode(
        &File::open(root).map_err(|error| io("cannot open config directory", root, error))?,
        0o700,
    )
    .map_err(|error| io("cannot secure config directory", root, error))
}

#[cfg(not(unix))]
fn secure_root(_root: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_mode(file: &File, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = file.metadata()?.permissions();
    permissions.set_mode(mode);
    file.set_permissions(permissions)
}

#[cfg(not(unix))]
fn set_mode(_file: &File, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

pub fn read_prefix(mut reader: impl Read) -> Result<String> {
    let mut value = String::new();
    reader
        .read_to_string(&mut value)
        .map_err(|error| Error::Message(format!("cannot read value from stdin: {error}")))?;
    if value.ends_with("\r\n") {
        value.truncate(value.len() - 2);
    } else if value.ends_with('\n') {
        value.truncate(value.len() - 1);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip_preserves_empty_and_unicode_values() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let mut config = Config::default();
        config.variables.insert("EMPTY".to_owned(), String::new());
        config
            .variables
            .insert("GREETING".to_owned(), "你好 🌍".to_owned());
        config.sensitive.insert("GREETING".to_owned(), false);
        config.notes.insert(
            "GREETING".to_owned(),
            "Greeting shown in examples".to_owned(),
        );
        store.save_config(&config).unwrap();
        assert_eq!(store.load_config().unwrap(), config);
    }

    #[test]
    fn config_parse_error_does_not_echo_contents() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("config.toml"),
            "API_TOKEN = \"actual-secret-value\"\ninvalid =",
        )
        .unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let error = store.load_config().unwrap_err().to_string();
        assert!(!error.contains("actual-secret-value"));
    }

    #[test]
    fn invalid_names_are_rejected() {
        for key in ["", "1KEY", "A-B", "A B", "A=B", "变量"] {
            assert!(validate_key(key).is_err(), "{key}");
        }
        for key in ["A", "_", "A_1", "_PRIVATE"] {
            assert!(validate_key(key).is_ok(), "{key}");
        }
    }

    #[test]
    fn duplicate_config_keys_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        std::fs::write(
            store.paths().config_file(),
            "version = 1\n[variables]\nA = \"first\"\nA = \"second\"\n",
        )
        .unwrap();
        assert!(store.load_config().is_err());
    }

    #[test]
    fn unknown_config_version_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let config = Config {
            version: FORMAT_VERSION + 1,
            ..Config::default()
        };
        assert!(store.save_config(&config).is_err());
        std::fs::write(store.paths().config_file(), "version = 99\n").unwrap();
        assert!(store.load_config().is_err());
    }

    #[test]
    fn replacement_failure_preserves_the_original_target() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let target = store.paths().config_file();
        std::fs::create_dir(&target).unwrap();
        let config = Config::default();
        assert!(store.save_config(&config).is_err());
        assert!(target.is_dir());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn writes_secure_config_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let config = Config::default();
        store.save_config(&config).unwrap();
        std::fs::set_permissions(
            store.paths().config_file(),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        store.save_config(&config).unwrap();
        let mode = std::fs::metadata(store.paths().config_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let root_mode = std::fs::metadata(directory.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(root_mode & 0o777, 0o700);
    }

    #[test]
    fn notes_require_managed_keys_and_single_line_text() {
        let mut config = Config::default();
        config
            .notes
            .insert("MISSING".to_owned(), "orphan".to_owned());
        assert!(config.validate().is_err());

        config
            .variables
            .insert("EDITOR".to_owned(), "nvim".to_owned());
        config.notes.remove("MISSING");
        config
            .notes
            .insert("EDITOR".to_owned(), "two\nlines".to_owned());
        assert!(config.validate().is_err());
    }

    #[test]
    fn state_round_trip_tracks_pending_deletions() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Paths::from_root(directory.path()));
        let mut state = State::default();
        state.managed_keys.insert("OLD_VALUE".to_owned());
        store.save_state(&state).unwrap();
        assert_eq!(store.load_state().unwrap(), state);
    }
}
