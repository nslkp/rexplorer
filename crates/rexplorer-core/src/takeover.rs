//! Makes Rexplorer the desktop of the current user, in place of `explorer.exe`.
//!
//! Only the choice of this account changes. The one of the whole PC still says `explorer.exe`,
//! which is also what `explorer.exe` checks before it agrees to be a desktop, hidden or not.

use std::path::Path;
use std::process::Command;

use crate::backup::{RegistryTarget, WINLOGON_SHELL_VALUE, WINLOGON_SUBKEY};
use crate::error::{CoreError, Result};
use crate::registry::{self, Hive, RegistryValue};

/// Argument that starts Rexplorer as the desktop of the session.
pub const SESSION_ARGUMENT: &str = "--session";

/// Value to save before [`register`] and to put back afterwards.
#[must_use]
pub fn tracked_registry_target() -> RegistryTarget {
    RegistryTarget::new(Hive::Hkcu, WINLOGON_SUBKEY, WINLOGON_SHELL_VALUE)
}

/// Starts `shell_exe` instead of `explorer.exe` from the next sign-in of this user.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if the program is missing or does not start, as the
/// user would face a black screen, or [`CoreError::Win32`] if Windows refuses.
pub fn register(shell_exe: &Path) -> Result<()> {
    if !shell_exe.is_absolute() || !shell_exe.is_file() {
        return Err(CoreError::InvalidArgument("the desktop is not installed"));
    }
    // Nothing could bring `explorer.exe` back if Windows itself cannot load the program.
    if !Command::new(shell_exe).arg("--version").status()?.success() {
        return Err(CoreError::InvalidArgument("the desktop does not start"));
    }
    registry::write_value(
        Hive::Hkcu,
        WINLOGON_SUBKEY,
        WINLOGON_SHELL_VALUE,
        &RegistryValue::Sz(command(shell_exe)),
    )
}

/// Gives the desktop back to `explorer.exe` from the next sign-in.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses.
pub fn unregister() -> Result<()> {
    registry::delete_value(Hive::Hkcu, WINLOGON_SUBKEY, WINLOGON_SHELL_VALUE)
}

fn command(shell_exe: &Path) -> String {
    format!("\"{}\" {SESSION_ARGUMENT}", shell_exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_program_is_never_registered() {
        assert!(register(Path::new(r"C:\nowhere\rexplorer-shell.exe")).is_err());
        assert!(register(Path::new("rexplorer-shell.exe")).is_err());
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        assert_eq!(
            command(Path::new(r"C:\Program Files\Rexplorer\rexplorer-shell.exe")),
            r#""C:\Program Files\Rexplorer\rexplorer-shell.exe" --session"#
        );
    }
}
