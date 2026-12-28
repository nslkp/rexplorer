//! Light or dark, transparency and wallpaper of Windows itself.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
};
use windows::core::{PCWSTR, w};

use crate::desktop::{take_com_string, to_wide_null, with_com};
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};
use crate::registry::{self, Hive, RegistryValue};
use crate::window_frames::{PERSONALIZE_REG_SUBKEY, broadcast_theme_change};

pub(crate) const APPS_LIGHT: &str = "AppsUseLightTheme";
pub(crate) const SYSTEM_LIGHT: &str = "SystemUsesLightTheme";
const TRANSPARENCY: &str = "EnableTransparency";

/// Whether Windows and its applications are dark.
#[must_use]
pub fn is_dark() -> bool {
    !is_set(APPS_LIGHT)
}

/// Makes Windows and its applications dark, or light.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the registry write fails.
pub fn set_dark(dark: bool) -> Result<()> {
    set(APPS_LIGHT, !dark)?;
    set(SYSTEM_LIGHT, !dark)?;
    broadcast_theme_change();
    Ok(())
}

/// Whether Windows lets its own panels be seen through.
#[must_use]
pub fn is_transparent() -> bool {
    is_set(TRANSPARENCY)
}

/// Lets the panels of Windows be seen through, or not.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the registry write fails.
pub fn set_transparent(transparent: bool) -> Result<()> {
    set(TRANSPARENCY, transparent)?;
    broadcast_theme_change();
    Ok(())
}

/// Pictures that come with Windows.
#[must_use]
pub fn wallpapers() -> Vec<PathBuf> {
    let root =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let mut found = Vec::new();
    let folders = root.join(r"Web\Wallpaper").read_dir();
    for folder in folders.into_iter().flatten().flatten() {
        let files = folder.path().read_dir();
        found.extend(
            files
                .into_iter()
                .flatten()
                .flatten()
                .map(|file| file.path())
                .filter(|path| is_picture(path)),
        );
    }
    found.sort();
    found
}

/// Pictures that Windows accepts as a wallpaper and that Rexplorer can show.
#[must_use]
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["jpg", "jpeg", "png", "bmp"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Asks for a picture with the dialog of Windows. `None` when the user gives up.
///
/// Returns once the dialog is closed: call it away from the interface.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the dialog cannot be shown.
pub fn pick_picture(owner: Option<WindowHandle>, kind: &str) -> Result<Option<PathBuf>> {
    let failed = |err| CoreError::from_windows("IFileOpenDialog", &err);
    let kind = to_wide_null(kind);
    with_com(|| {
        // SAFETY: COM is initialized for the duration of this closure and the strings outlive it.
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).map_err(failed)?;
            let filter = [COMDLG_FILTERSPEC {
                pszName: PCWSTR(kind.as_ptr()),
                pszSpec: w!("*.jpg;*.jpeg;*.png;*.bmp"),
            }];
            dialog.SetFileTypes(&filter).map_err(failed)?;
            match dialog.Show(owner.map(WindowHandle::as_hwnd)) {
                Err(err) if err.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
                shown => shown.map_err(failed)?,
            }
            let path = dialog
                .GetResult()
                .and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH))
                .map_err(failed)?;
            Ok(Some(PathBuf::from(take_com_string(path))))
        }
    })
}

/// Changes the wallpaper, on every screen.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if `path` is no picture, or [`CoreError::Win32`] if
/// Windows refuses.
pub fn set_wallpaper(path: &Path) -> Result<()> {
    // Windows would answer yes and show a black screen.
    if !is_picture(path) || !path.is_file() {
        return Err(CoreError::InvalidArgument("not a picture"));
    }
    let mut path = to_wide_null(&path.to_string_lossy());
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(path.as_mut_ptr().cast()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|err| CoreError::from_windows("SystemParametersInfoW(wallpaper)", &err))
}

/// Windows considers a missing value as set.
fn is_set(name: &str) -> bool {
    !matches!(
        registry::read_value(Hive::Hkcu, PERSONALIZE_REG_SUBKEY, name),
        Ok(Some(RegistryValue::Dword(0)))
    )
}

fn set(name: &str, value: bool) -> Result<()> {
    registry::write_value(
        Hive::Hkcu,
        PERSONALIZE_REG_SUBKEY,
        name,
        &RegistryValue::Dword(u32::from(value)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_become_a_wallpaper() {
        assert!(is_picture(Path::new(r"C:\a\Photo.JPG")));
        assert!(!is_picture(Path::new(r"C:\a\notes.txt")));
        assert!(set_wallpaper(Path::new(r"C:\nowhere\photo.jpg")).is_err());
        assert!(wallpapers().iter().all(|path| path.is_file()));
    }
}
