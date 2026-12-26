//! Safe Desktop Window Manager (DWM) abstractions for liquid glass backdrops and window corners.

use std::ffi::c_void;
use std::mem::size_of;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_AUTO, DWMSBT_MAINWINDOW,
    DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT,
    DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;

use crate::error::{CoreError, Result};

/// Opaque wrapper around a non-null native Win32 `HWND`.
///
/// Keeps raw Win32 handle types confined to `rexplorer-core`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowHandle(isize);

impl WindowHandle {
    /// Creates a [`WindowHandle`] from a raw `HWND` value (`isize`).
    ///
    /// Returns `None` if `raw == 0`.
    #[must_use]
    pub const fn from_raw(raw: isize) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    /// Returns the raw integer value of the underlying `HWND`.
    #[must_use]
    pub const fn as_raw(self) -> isize {
        self.0
    }

    const fn as_hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }
}

/// Windows 11 DWM system backdrop material (`DWM_SYSTEMBACKDROP_TYPE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropType {
    /// Let DWM choose the default backdrop.
    #[default]
    Auto,
    /// Disable system backdrop effects.
    None,
    /// Mica (`DWMSBT_MAINWINDOW`).
    Mica,
    /// Acrylic / translucent blur (`DWMSBT_TRANSIENTWINDOW`).
    Acrylic,
    /// Mica Alt / Tabbed (`DWMSBT_TABBEDWINDOW`).
    Tabbed,
}

impl BackdropType {
    const fn to_dwm(self) -> DWM_SYSTEMBACKDROP_TYPE {
        match self {
            Self::Auto => DWMSBT_AUTO,
            Self::None => DWMSBT_NONE,
            Self::Mica => DWMSBT_MAINWINDOW,
            Self::Acrylic => DWMSBT_TRANSIENTWINDOW,
            Self::Tabbed => DWMSBT_TABBEDWINDOW,
        }
    }
}

/// Windows 11 DWM window corner rounding preference (`DWM_WINDOW_CORNER_PREFERENCE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CornerPreference {
    /// Let DWM decide.
    #[default]
    Default,
    /// Sharp 90-degree corners.
    DoNotRound,
    /// Standard rounded corners.
    Round,
    /// Subtle small-radius rounded corners.
    RoundSmall,
}

impl CornerPreference {
    const fn to_dwm(self) -> DWM_WINDOW_CORNER_PREFERENCE {
        match self {
            Self::Default => DWMWCP_DEFAULT,
            Self::DoNotRound => DWMWCP_DONOTROUND,
            Self::Round => DWMWCP_ROUND,
            Self::RoundSmall => DWMWCP_ROUNDSMALL,
        }
    }
}

/// Combined native DWM surface styling applied to a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowStyle {
    /// System backdrop material.
    pub backdrop: BackdropType,
    /// Corner rounding preference.
    pub corners: CornerPreference,
    /// Optional immersive dark mode override (`DWMWA_USE_IMMERSIVE_DARK_MODE`).
    pub dark_mode: Option<bool>,
    /// Extends the DWM glass sheet across the full client area (`MARGINS = -1`).
    pub extend_frame: bool,
}

impl Default for WindowStyle {
    fn default() -> Self {
        Self {
            backdrop: BackdropType::Acrylic,
            corners: CornerPreference::Round,
            dark_mode: None,
            extend_frame: true,
        }
    }
}

/// Sets the DWM system backdrop type (`DWMWA_SYSTEMBACKDROP_TYPE`) on `hwnd`.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `DwmSetWindowAttribute` fails (for example on unsupported
/// Windows builds prior to Windows 11 22H2).
pub fn set_backdrop(hwnd: WindowHandle, backdrop: BackdropType) -> Result<()> {
    let value = backdrop.to_dwm();
    let size = u32::try_from(size_of::<DWM_SYSTEMBACKDROP_TYPE>())
        .map_err(|_| CoreError::InvalidArgument("DWM_SYSTEMBACKDROP_TYPE size overflow"))?;

    // SAFETY: `value` is a valid `DWM_SYSTEMBACKDROP_TYPE` of size `size`.
    unsafe {
        DwmSetWindowAttribute(
            hwnd.as_hwnd(),
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const value).cast(),
            size,
        )
    }
    .map_err(|err| CoreError::from_windows("DwmSetWindowAttribute(SYSTEMBACKDROP_TYPE)", &err))
}

/// Sets the DWM corner rounding preference (`DWMWA_WINDOW_CORNER_PREFERENCE`) on `hwnd`.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `DwmSetWindowAttribute` fails.
pub fn set_corner_preference(hwnd: WindowHandle, preference: CornerPreference) -> Result<()> {
    let value = preference.to_dwm();
    let size = u32::try_from(size_of::<DWM_WINDOW_CORNER_PREFERENCE>())
        .map_err(|_| CoreError::InvalidArgument("DWM_WINDOW_CORNER_PREFERENCE size overflow"))?;

    // SAFETY: `value` is a valid `DWM_WINDOW_CORNER_PREFERENCE` of size `size`.
    unsafe {
        DwmSetWindowAttribute(
            hwnd.as_hwnd(),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const value).cast(),
            size,
        )
    }
    .map_err(|err| CoreError::from_windows("DwmSetWindowAttribute(WINDOW_CORNER_PREFERENCE)", &err))
}

/// Enables or disables Windows immersive dark mode (`DWMWA_USE_IMMERSIVE_DARK_MODE`) on `hwnd`.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `DwmSetWindowAttribute` fails.
pub fn set_dark_mode(hwnd: WindowHandle, enabled: bool) -> Result<()> {
    let value: i32 = i32::from(enabled);
    let size = u32::try_from(size_of::<i32>())
        .map_err(|_| CoreError::InvalidArgument("BOOL size overflow"))?;

    // SAFETY: `value` is a 4-byte Win32 `BOOL` representation.
    unsafe {
        DwmSetWindowAttribute(
            hwnd.as_hwnd(),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const value).cast(),
            size,
        )
    }
    .map_err(|err| CoreError::from_windows("DwmSetWindowAttribute(USE_IMMERSIVE_DARK_MODE)", &err))
}

/// Extends the DWM glass frame across the entire client area (`MARGINS = -1`).
///
/// Required for transparent GPU-rendered surfaces (such as Iced / `wgpu`) to reveal the
/// underlying DWM Mica or Acrylic backdrop.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `DwmExtendFrameIntoClientArea` fails.
pub fn extend_frame_into_client_area(hwnd: WindowHandle) -> Result<()> {
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };

    // SAFETY: `margins` is a valid `MARGINS` struct passed by const pointer.
    unsafe { DwmExtendFrameIntoClientArea(hwnd.as_hwnd(), &raw const margins) }
        .map_err(|err| CoreError::from_windows("DwmExtendFrameIntoClientArea", &err))
}

/// Applies a complete [`WindowStyle`] (frame extension, dark mode, backdrop, corners) to `hwnd`.
///
/// # Errors
/// Returns the first [`CoreError::Win32`] encountered while applying DWM attributes.
pub fn apply_window_style(hwnd: WindowHandle, style: &WindowStyle) -> Result<()> {
    if style.extend_frame {
        extend_frame_into_client_area(hwnd)?;
    }
    if let Some(dark) = style.dark_mode {
        set_dark_mode(hwnd, dark)?;
    }
    set_backdrop(hwnd, style.backdrop)?;
    set_corner_preference(hwnd, style.corners)?;

    tracing::debug!(
        hwnd = hwnd.as_raw(),
        backdrop = ?style.backdrop,
        corners = ?style.corners,
        dark_mode = ?style.dark_mode,
        "Applied DWM window style"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_null_window_handle() {
        assert!(WindowHandle::from_raw(0).is_none());
        let handle = WindowHandle::from_raw(42).expect("non-zero handle");
        assert_eq!(handle.as_raw(), 42);
    }
}
