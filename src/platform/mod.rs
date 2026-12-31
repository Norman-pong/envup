use std::path::Path;

use crate::config::{Config, Paths};
use crate::error::Result;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
use crate::error::Error;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod command;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
mod session_unit;
#[cfg(windows)]
mod windows;

pub trait Platform {
    fn name(&self) -> &'static str;

    fn keys_are_case_insensitive(&self) -> bool {
        false
    }

    fn preflight(&self, paths: &Paths) -> Result<()>;
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn share(&self, key: &str, value: &str) -> Result<()> {
        self.set(key, value)
    }
    fn unset(&self, key: &str) -> Result<()>;
    fn validate_uninstall(&self, paths: &Paths) -> Result<()>;
    fn uninstall(&self, paths: &Paths) -> Result<()>;
    fn install(
        &self,
        config: &Config,
        paths: &Paths,
        executable: &Path,
        recovering: bool,
    ) -> Result<()>;
    fn integration_status(
        &self,
        config: &Config,
        paths: &Paths,
        executable: &Path,
    ) -> Result<Option<String>>;
}

pub fn native() -> Box<dyn Platform> {
    #[cfg(target_os = "macos")]
    return Box::new(macos::MacOS);
    #[cfg(target_os = "linux")]
    return Box::new(linux::Linux);
    #[cfg(windows)]
    return Box::new(windows::Windows);
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    return Box::new(Unsupported);
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
struct Unsupported;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
impl Platform for Unsupported {
    fn name(&self) -> &'static str {
        "unsupported"
    }

    fn preflight(&self, _paths: &Paths) -> Result<()> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn get(&self, _key: &str) -> Result<Option<String>> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn set(&self, _key: &str, _value: &str) -> Result<()> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn unset(&self, _key: &str) -> Result<()> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn validate_uninstall(&self, _paths: &Paths) -> Result<()> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn uninstall(&self, _paths: &Paths) -> Result<()> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn install(
        &self,
        _config: &Config,
        _paths: &Paths,
        _executable: &Path,
        _recovering: bool,
    ) -> Result<()> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }

    fn integration_status(
        &self,
        _config: &Config,
        _paths: &Paths,
        _executable: &Path,
    ) -> Result<Option<String>> {
        Err(Error::Message(
            "this operating system is not supported".to_owned(),
        ))
    }
}
