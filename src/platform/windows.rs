use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

use crate::config::{Config, Paths};
use crate::error::{Error, Result};
use crate::platform::Platform;

pub struct Windows;

struct RegistryKey(HKEY);

impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Platform for Windows {
    fn name(&self) -> &'static str {
        "Windows user environment"
    }

    fn keys_are_case_insensitive(&self) -> bool {
        true
    }

    fn preflight(&self, _paths: &Paths) -> Result<()> {
        let _ = open_key(KEY_READ)?;
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Option<String>> {
        let Some(key_handle) = open_key(KEY_READ)? else {
            return Ok(None);
        };
        let name = wide(key);
        let mut kind = REG_SZ;
        let mut bytes = 0_u32;
        let status = unsafe {
            RegQueryValueExW(
                key_handle.0,
                name.as_ptr(),
                null(),
                &mut kind,
                null_mut(),
                &mut bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check_registry(status, "read user environment")?;

        let mut buffer = vec![0_u16; (bytes as usize).div_ceil(2).max(1)];
        let status = unsafe {
            RegQueryValueExW(
                key_handle.0,
                name.as_ptr(),
                null(),
                &mut kind,
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        check_registry(status, "read user environment")?;
        let length = (bytes as usize) / 2;
        buffer.truncate(length);
        if buffer.last() == Some(&0) {
            buffer.pop();
        }
        String::from_utf16(&buffer)
            .map(Some)
            .map_err(|_| Error::Message("user environment contains invalid UTF-16".to_owned()))
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let key_handle = create_key()?;
        let name = wide(key);
        let value = wide(value);
        let bytes = u32::try_from(value.len().saturating_mul(2))
            .map_err(|_| Error::Message("environment value is too large".to_owned()))?;
        let status = unsafe {
            RegSetValueExW(
                key_handle.0,
                name.as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                bytes,
            )
        };
        check_registry(status, "write user environment")?;
        broadcast_change()
    }

    fn unset(&self, key: &str) -> Result<()> {
        let Some(key_handle) = open_key(KEY_WRITE)? else {
            return Ok(());
        };
        let name = wide(key);
        let status = unsafe { RegDeleteValueW(key_handle.0, name.as_ptr()) };
        if status != ERROR_FILE_NOT_FOUND {
            check_registry(status, "delete user environment")?;
        }
        broadcast_change()
    }

    fn validate_uninstall(&self, _paths: &Paths) -> Result<()> {
        Ok(())
    }

    fn uninstall(&self, _paths: &Paths) -> Result<()> {
        Ok(())
    }

    fn install(
        &self,
        _config: &Config,
        _paths: &Paths,
        _executable: &Path,
        _recovering: bool,
    ) -> Result<()> {
        Ok(())
    }

    fn integration_status(
        &self,
        _config: &Config,
        _paths: &Paths,
        _executable: &Path,
    ) -> Result<Option<String>> {
        Ok(None)
    }
}

fn open_key(access: u32) -> Result<Option<RegistryKey>> {
    let subkey = wide("Environment");
    let mut handle = null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut handle) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    check_registry(status, "open user environment")?;
    Ok(Some(RegistryKey(handle)))
}

fn create_key() -> Result<RegistryKey> {
    let subkey = wide("Environment");
    let mut handle = null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null(),
            &mut handle,
            null_mut(),
        )
    };
    check_registry(status, "create user environment key")?;
    Ok(RegistryKey(handle))
}

fn check_registry(status: u32, action: &str) -> Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(Error::Message(format!(
            "Windows registry {action} failed with error {status}"
        )))
    }
}

fn wide(value: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    value
        .as_ref()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn broadcast_change() -> Result<()> {
    let environment = wide("Environment");
    let mut result = 0_usize;
    let status = unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            environment.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5_000,
            &mut result,
        )
    };
    if status == 0 {
        Err(Error::Message(
            "Windows environment change broadcast failed or timed out".to_owned(),
        ))
    } else {
        Ok(())
    }
}
