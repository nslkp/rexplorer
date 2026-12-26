//! Read-only access to the current user's desktop wallpaper.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

const PATH_CAPACITY: u16 = 1024;

/// Returns the path of the current desktop wallpaper.
///
/// `None` when the desktop uses a solid color or Windows does not report an existing file.
#[must_use]
pub fn current_path() -> Option<PathBuf> {
    let mut buffer = [0_u16; PATH_CAPACITY as usize];
    // SAFETY: `buffer` holds exactly `PATH_CAPACITY` UTF-16 units and outlives the call.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            u32::from(PATH_CAPACITY),
            Some(buffer.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    let len = buffer.iter().position(|&unit| unit == 0)?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..len]));
    path.is_file().then_some(path)
}
