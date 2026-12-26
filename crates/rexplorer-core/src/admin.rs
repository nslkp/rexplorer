//! Administrator privilege detection and UAC elevation relaunch.

use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;

use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

use crate::error::{CoreError, Result};

/// Outcome of [`ensure_elevated`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevationStatus {
    /// Current process already holds an elevated administrator token.
    AlreadyElevated,
    /// A new elevated instance was spawned via UAC; caller should exit cleanly.
    Relaunched,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle was returned by `OpenProcessToken` and is closed exactly once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Returns `true` if the current process is running with elevated administrator privileges.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the process token cannot be opened or queried.
pub fn is_elevated() -> Result<bool> {
    let mut raw_token = HANDLE::default();
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for the current process;
    // `raw_token` is a valid out-pointer.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut raw_token) }
        .map_err(|err| CoreError::from_windows("OpenProcessToken", &err))?;

    let token = OwnedHandle(raw_token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned_len: u32 = 0;

    let elevation_size = u32::try_from(size_of::<TOKEN_ELEVATION>())
        .map_err(|_| CoreError::InvalidArgument("TOKEN_ELEVATION size overflow"))?;

    // SAFETY: `token.0` is an open `TOKEN_QUERY` handle and `elevation` has size `elevation_size`.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            elevation_size,
            &raw mut returned_len,
        )
    }
    .map_err(|err| CoreError::from_windows("GetTokenInformation(TokenElevation)", &err))?;

    Ok(elevation.TokenIsElevated != 0)
}

/// Relaunches the current executable with UAC elevation (`runas` verb).
///
/// If `args_override` is `None`, the current process's CLI arguments (skipping `argv[0]`)
/// are forwarded verbatim.
///
/// # Errors
/// Returns an error if the current executable path cannot be determined or if `ShellExecuteW`
/// fails (including when the user cancels the UAC prompt).
pub fn relaunch_elevated(args_override: Option<&[&str]>) -> Result<()> {
    let exe_path = std::env::current_exe()?;
    let exe_wide = to_wide_null(exe_path.as_os_str());

    let params = if let Some(args) = args_override {
        join_windows_args(args.iter().copied())
    } else {
        let current: Vec<String> = std::env::args().skip(1).collect();
        join_windows_args(current.iter().map(String::as_str))
    };

    let params_wide = (!params.is_empty()).then(|| to_wide_null(OsStr::new(&params)));
    let params_ptr = params_wide
        .as_ref()
        .map_or(PCWSTR::null(), |buf| PCWSTR(buf.as_ptr()));

    tracing::info!(
        exe = %exe_path.display(),
        args = %params,
        "Requesting UAC elevation via ShellExecuteW"
    );

    // SAFETY: `exe_wide` and `params_wide` remain live for the duration of `ShellExecuteW`
    // and are NUL-terminated UTF-16 buffers.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe_wide.as_ptr()),
            params_ptr,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    // Per Win32 documentation, a return value > 32 indicates success.
    if (result.0 as usize) > 32 {
        Ok(())
    } else {
        // SAFETY: `GetLastError` is always safe to call after a failed Win32 API call.
        let code = unsafe { GetLastError() }.0;
        let effective = if code == 0 {
            u32::try_from(result.0 as usize).unwrap_or(1)
        } else {
            code
        };
        Err(CoreError::from_win32_code(
            "ShellExecuteW(runas)",
            effective,
        ))
    }
}

/// Checks for administrator privileges and triggers a UAC relaunch if not elevated.
///
/// # Errors
/// Returns an error if privilege inspection or UAC relaunch fails.
pub fn ensure_elevated(args_override: Option<&[&str]>) -> Result<ElevationStatus> {
    if is_elevated()? {
        return Ok(ElevationStatus::AlreadyElevated);
    }

    relaunch_elevated(args_override)?;
    Ok(ElevationStatus::Relaunched)
}

fn to_wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn join_windows_args<'a>(args: impl IntoIterator<Item = &'a str>) -> String {
    args.into_iter()
        .map(quote_windows_arg)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }

    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes: usize = 0;

    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..=(backslashes * 2) {
                    quoted.push('\\');
                }
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    quoted.push('\\');
                }
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }

    for _ in 0..(backslashes * 2) {
        quoted.push('\\');
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_arguments_safely() {
        assert_eq!(quote_windows_arg("--restore"), "--restore");
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\Rexplorer"),
            r#""C:\Program Files\Rexplorer""#
        );
        assert_eq!(
            quote_windows_arg(r#"hello "world""#),
            r#""hello \"world\"""#
        );
    }

    #[test]
    fn elevation_check_succeeds() {
        // Whether elevated or not in the test runner, querying the token must succeed.
        let result = is_elevated();
        assert!(result.is_ok(), "is_elevated failed: {result:?}");
    }
}
