//! Safe Win32 Registry abstractions confined to `rexplorer-core`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
    ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE, REG_BINARY,
    REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_OPTION_NON_VOLATILE, REG_QWORD, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::error::{CoreError, Result};

/// Supported Windows registry root hives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Hive {
    /// `HKEY_LOCAL_MACHINE`
    Hklm,
    /// `HKEY_CURRENT_USER`
    Hkcu,
}

impl Hive {
    const fn to_hkey(self) -> HKEY {
        match self {
            Self::Hklm => HKEY_LOCAL_MACHINE,
            Self::Hkcu => HKEY_CURRENT_USER,
        }
    }
}

/// Typed representation of a Windows registry value suitable for JSON/TOML serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RegistryValue {
    /// `REG_SZ` UTF-16 string.
    Sz(String),
    /// `REG_EXPAND_SZ` expandable environment string.
    ExpandSz(String),
    /// `REG_DWORD` 32-bit unsigned integer.
    Dword(u32),
    /// `REG_QWORD` 64-bit unsigned integer.
    Qword(u64),
    /// `REG_MULTI_SZ` list of strings.
    MultiSz(Vec<String>),
    /// `REG_BINARY` or raw bytes fallback for uncommon value types.
    Binary(Vec<u8>),
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        // SAFETY: Handle was opened or created by `RegOpenKeyExW` / `RegCreateKeyExW`.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Reads a typed registry value from the 64-bit registry view (`KEY_WOW64_64KEY`).
///
/// Returns `Ok(None)` if either the key or the named value does not exist.
///
/// # Errors
/// Returns [`CoreError::Win32`] if reading fails for any reason other than missing key/value.
pub fn read_value(hive: Hive, subkey: &str, value_name: &str) -> Result<Option<RegistryValue>> {
    let subkey_wide = to_wide_null(subkey);
    let mut raw_key = HKEY::default();

    // SAFETY: `subkey_wide` is NUL-terminated UTF-16 and `raw_key` is a valid out-pointer.
    let open_status = unsafe {
        RegOpenKeyExW(
            hive.to_hkey(),
            PCWSTR(subkey_wide.as_ptr()),
            None,
            KEY_READ | KEY_WOW64_64KEY,
            &raw mut raw_key,
        )
    };

    if open_status == ERROR_FILE_NOT_FOUND || open_status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    check_status("RegOpenKeyExW", open_status)?;
    let key = OwnedRegKey(raw_key);

    let value_wide = to_wide_null(value_name);
    let mut reg_type = REG_VALUE_TYPE::default();
    let mut data_len: u32 = 0;

    // First query determines the value type and byte length.
    // SAFETY: `key.0` is an open registry key and `value_wide` is NUL-terminated UTF-16.
    let size_status = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(value_wide.as_ptr()),
            None,
            Some(&raw mut reg_type),
            None,
            Some(&raw mut data_len),
        )
    };

    if size_status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if size_status != ERROR_SUCCESS && size_status != ERROR_MORE_DATA {
        return Err(CoreError::from_win32_code(
            "RegQueryValueExW(size)",
            size_status.0,
        ));
    }

    let mut buffer = vec![0u8; usize::try_from(data_len).unwrap_or(0)];
    let mut actual_len = data_len;

    // SAFETY: `buffer` has length `actual_len` bytes.
    let read_status = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(value_wide.as_ptr()),
            None,
            Some(&raw mut reg_type),
            Some(buffer.as_mut_ptr()),
            Some(&raw mut actual_len),
        )
    };
    check_status("RegQueryValueExW(data)", read_status)?;
    buffer.truncate(usize::try_from(actual_len).unwrap_or(buffer.len()));

    decode_registry_value(reg_type, &buffer).map(Some)
}

/// Lists the names of the values of a key, or nothing when the key does not exist.
///
/// # Errors
/// Returns [`CoreError::Win32`] if reading fails for any other reason.
pub fn value_names(hive: Hive, subkey: &str) -> Result<Vec<String>> {
    names(hive, subkey, |key, index, name, length| {
        // SAFETY: `names` passes an open key, and a buffer with its length.
        unsafe { RegEnumValueW(key, index, Some(name), length, None, None, None, None) }
    })
}

/// Lists the names of the keys right under a key, or nothing when the key does not exist.
///
/// # Errors
/// Returns [`CoreError::Win32`] if reading fails for any other reason.
pub fn subkey_names(hive: Hive, subkey: &str) -> Result<Vec<String>> {
    names(hive, subkey, |key, index, name, length| {
        // SAFETY: `names` passes an open key, and a buffer with its length.
        unsafe { RegEnumKeyExW(key, index, Some(name), length, None, None, None, None) }
    })
}

/// Every name that `read` gives, until it has no more.
fn names(
    hive: Hive,
    subkey: &str,
    read: impl Fn(HKEY, u32, PWSTR, *mut u32) -> WIN32_ERROR,
) -> Result<Vec<String>> {
    /// Longest name Windows allows, with its final NUL.
    const LONGEST: usize = 16_384;
    let subkey_wide = to_wide_null(subkey);
    let mut raw_key = HKEY::default();
    // SAFETY: `subkey_wide` is NUL-terminated UTF-16 and `raw_key` is a valid out-pointer.
    let status = unsafe {
        RegOpenKeyExW(
            hive.to_hkey(),
            PCWSTR(subkey_wide.as_ptr()),
            None,
            KEY_READ | KEY_WOW64_64KEY,
            &raw mut raw_key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(Vec::new());
    }
    check_status("RegOpenKeyExW", status)?;
    let key = OwnedRegKey(raw_key);

    let mut names = Vec::new();
    let mut buffer = vec![0u16; LONGEST];
    for index in 0.. {
        let mut length = u32::try_from(LONGEST).unwrap_or_default();
        let status = read(key.0, index, PWSTR(buffer.as_mut_ptr()), &raw mut length);
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        check_status("RegEnum", status)?;
        let length = usize::try_from(length).unwrap_or_default();
        names.push(String::from_utf16_lossy(&buffer[..length]));
    }
    Ok(names)
}

/// Writes a typed registry value into the 64-bit registry view, creating intermediate keys if needed.
///
/// # Errors
/// Returns [`CoreError::Win32`] if creating/opening the key or writing the value fails.
pub fn write_value(
    hive: Hive,
    subkey: &str,
    value_name: &str,
    value: &RegistryValue,
) -> Result<()> {
    let subkey_wide = to_wide_null(subkey);
    let mut raw_key = HKEY::default();

    // SAFETY: `subkey_wide` is NUL-terminated UTF-16 and `raw_key` is a valid out-pointer.
    let create_status = unsafe {
        RegCreateKeyExW(
            hive.to_hkey(),
            PCWSTR(subkey_wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_WOW64_64KEY,
            None,
            &raw mut raw_key,
            None,
        )
    };
    check_status("RegCreateKeyExW", create_status)?;
    let key = OwnedRegKey(raw_key);

    let value_wide = to_wide_null(value_name);
    let (reg_type, bytes) = encode_registry_value(value);

    // SAFETY: `key.0` is an open writable handle and `value_wide` is NUL-terminated UTF-16.
    let set_status = unsafe {
        RegSetValueExW(
            key.0,
            PCWSTR(value_wide.as_ptr()),
            None,
            reg_type,
            Some(bytes.as_slice()),
        )
    };
    check_status("RegSetValueExW", set_status)
}

/// Deletes a named registry value if it exists. Missing keys or values succeed idempotently.
///
/// # Errors
/// Returns [`CoreError::Win32`] if opening the key or deleting the value fails for another reason.
pub fn delete_value(hive: Hive, subkey: &str, value_name: &str) -> Result<()> {
    let subkey_wide = to_wide_null(subkey);
    let mut raw_key = HKEY::default();

    // SAFETY: `subkey_wide` is NUL-terminated UTF-16 and `raw_key` is a valid out-pointer.
    let open_status = unsafe {
        RegOpenKeyExW(
            hive.to_hkey(),
            PCWSTR(subkey_wide.as_ptr()),
            None,
            KEY_WRITE | KEY_WOW64_64KEY,
            &raw mut raw_key,
        )
    };
    if open_status == ERROR_FILE_NOT_FOUND || open_status == ERROR_PATH_NOT_FOUND {
        return Ok(());
    }
    check_status("RegOpenKeyExW(delete)", open_status)?;
    let key = OwnedRegKey(raw_key);

    let value_wide = to_wide_null(value_name);
    // SAFETY: `key.0` is open with `KEY_WRITE` and `value_wide` is NUL-terminated UTF-16.
    let delete_status = unsafe { RegDeleteValueW(key.0, PCWSTR(value_wide.as_ptr())) };
    if delete_status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check_status("RegDeleteValueW", delete_status)
}

fn check_status(context: &'static str, status: WIN32_ERROR) -> Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(CoreError::from_win32_code(context, status.0))
    }
}

fn to_wide_null(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn bytes_to_utf16(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
        .collect()
}

fn utf16_to_bytes(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len() * 2);
    for &unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn decode_utf16_string(bytes: &[u8]) -> String {
    let mut units = bytes_to_utf16(bytes);
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

fn decode_registry_value(reg_type: REG_VALUE_TYPE, bytes: &[u8]) -> Result<RegistryValue> {
    match reg_type {
        REG_SZ => Ok(RegistryValue::Sz(decode_utf16_string(bytes))),
        REG_EXPAND_SZ => Ok(RegistryValue::ExpandSz(decode_utf16_string(bytes))),
        REG_DWORD => {
            let raw: [u8; 4] = bytes
                .try_into()
                .map_err(|_| CoreError::InvalidArgument("REG_DWORD must be 4 bytes"))?;
            Ok(RegistryValue::Dword(u32::from_le_bytes(raw)))
        }
        REG_QWORD => {
            let raw: [u8; 8] = bytes
                .try_into()
                .map_err(|_| CoreError::InvalidArgument("REG_QWORD must be 8 bytes"))?;
            Ok(RegistryValue::Qword(u64::from_le_bytes(raw)))
        }
        REG_MULTI_SZ => {
            let units = bytes_to_utf16(bytes);
            let strings = units
                .split(|&u| u == 0)
                .filter(|slice| !slice.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
            Ok(RegistryValue::MultiSz(strings))
        }
        _ => Ok(RegistryValue::Binary(bytes.to_vec())),
    }
}

fn encode_registry_value(value: &RegistryValue) -> (REG_VALUE_TYPE, Vec<u8>) {
    match value {
        RegistryValue::Sz(s) => (REG_SZ, utf16_to_bytes(&to_wide_null(s))),
        RegistryValue::ExpandSz(s) => (REG_EXPAND_SZ, utf16_to_bytes(&to_wide_null(s))),
        RegistryValue::Dword(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
        RegistryValue::Qword(n) => (REG_QWORD, n.to_le_bytes().to_vec()),
        RegistryValue::MultiSz(items) => {
            let mut units = Vec::new();
            for item in items {
                units.extend(OsStr::new(item).encode_wide());
                units.push(0);
            }
            units.push(0);
            (REG_MULTI_SZ, utf16_to_bytes(&units))
        }
        RegistryValue::Binary(raw) => (REG_BINARY, raw.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_encoded_registry_values() {
        let samples = [
            RegistryValue::Sz("explorer.exe".to_owned()),
            RegistryValue::ExpandSz(r"%SystemRoot%\explorer.exe".to_owned()),
            RegistryValue::Dword(1),
            RegistryValue::Qword(0xDEAD_BEEF_CAFE_BABE),
            RegistryValue::MultiSz(vec!["one".to_owned(), "two".to_owned()]),
            RegistryValue::Binary(vec![0x01, 0x02, 0xFF]),
        ];

        for sample in samples {
            let (ty, bytes) = encode_registry_value(&sample);
            let decoded = decode_registry_value(ty, &bytes).expect("decode value");
            assert_eq!(decoded, sample);
        }
    }
}
