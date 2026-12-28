//! Safe Desktop Window Manager (DWM) abstractions for liquid glass backdrops and window corners.

use std::ffi::c_void;
use std::mem::size_of;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE,
    DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_AUTO, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW,
    DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT,
    DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL, DwmEnableBlurBehindWindow,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BLACKNESS, CreateRectRgn, DeleteObject, GetDC, PatBlt, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_SYSMENU,
};
use windows::core::{s, w};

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

    pub(crate) const fn as_hwnd(self) -> HWND {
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

/// Removes the thin line Windows draws around `hwnd`, for a window that draws its own shape.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `DwmSetWindowAttribute` fails.
pub fn hide_border(hwnd: WindowHandle) -> Result<()> {
    let value = DWMWA_COLOR_NONE;
    // SAFETY: `value` is a 4-byte `COLORREF`.
    unsafe {
        DwmSetWindowAttribute(
            hwnd.as_hwnd(),
            DWMWA_BORDER_COLOR,
            (&raw const value).cast(),
            4,
        )
    }
    .map_err(|err| CoreError::from_windows("DwmSetWindowAttribute(BORDER_COLOR)", &err))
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

/// Enables DWM alpha composition with an empty blur region `(0, 0, -1, -1)`.
///
/// Required on Windows for Vulkan / DXGI `PreMultiplied` swapchains (`winit` `transparent: true`)
/// so cleared `alpha = 0` pixels composite as genuinely transparent instead of opaque `#FFFFFF`.
fn enable_transparent_composition(hwnd: WindowHandle) {
    // SAFETY: `CreateRectRgn` returns a valid GDI region handle (or null on failure), which we
    // pass to `DwmEnableBlurBehindWindow` and immediately release with `DeleteObject`.
    unsafe {
        let region = CreateRectRgn(0, 0, -1, -1);
        let bb = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: true.into(),
            hRgnBlur: region,
            fTransitionOnMaximized: false.into(),
        };
        let _ = DwmEnableBlurBehindWindow(hwnd.as_hwnd(), &raw const bb);
        if !region.is_invalid() {
            let _ = DeleteObject(region.into());
        }
    }
}

/// Clears the window's GDI redirection surface to zero alpha.
///
/// DWM composites that surface *underneath* the GPU swapchain. Some drivers (observed with
/// NVIDIA's Vulkan ICD) leave it filled with opaque white, which then shows through every
/// transparent pixel of the frame. GDI black is `0x0000_0000`, i.e. fully transparent once DWM
/// alpha composition is enabled.
///
/// Call it again after the window is shown or resized; it is a single cheap blit.
pub fn clear_redirection_surface(hwnd: WindowHandle) {
    let hwnd = hwnd.as_hwnd();
    // SAFETY: the device context is checked for validity and released before returning; `rect` is
    // a valid out-pointer for the duration of the call.
    unsafe {
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &raw mut rect).is_err() {
            return;
        }
        let dc = GetDC(Some(hwnd));
        if dc.is_invalid() {
            return;
        }
        let _ = PatBlt(dc, 0, 0, rect.right, rect.bottom, BLACKNESS);
        ReleaseDC(Some(hwnd), dc);
    }
}

/// Removes the caption buttons DWM draws over an undecorated window.
///
/// Mica and Tabbed need the DWM frame extended over the client area, which brings the system
/// minimize / maximize / close buttons back on top of a custom title bar. No-op when they are
/// already gone, so it is safe to call on every resize.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses to refresh the window frame.
pub fn hide_caption_buttons(hwnd: WindowHandle) -> Result<()> {
    let hwnd = hwnd.as_hwnd();
    let sysmenu = isize::try_from(WS_SYSMENU.0)
        .map_err(|_| CoreError::InvalidArgument("WS_SYSMENU out of range"))?;
    // SAFETY: only the style bits of a window owned by this process are read and written; no
    // pointer is involved.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if style & sysmenu == 0 {
            return Ok(());
        }
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !sysmenu);
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .map_err(|err| CoreError::from_windows("SetWindowPos(SWP_FRAMECHANGED)", &err))
}

/// Resets `DwmExtendFrameIntoClientArea` margins to zero so Windows 11 does not paint a solid or
/// milky system frame behind transparent / custom-accent windows.
fn reset_frame_margins(hwnd: WindowHandle) {
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: 0,
        cyBottomHeight: 0,
    };
    // SAFETY: `margins` is a valid `MARGINS` struct passed by const pointer.
    let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd.as_hwnd(), &raw const margins) };
}

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
const ACCENT_FLAG_DRAW_ALL_BORDERS: u32 = 2;

/// Calls `user32!SetWindowCompositionAttribute` (resolved dynamically) to apply true custom-tint
/// Acrylic blur without Windows 11's opaque milky-white default overlay.
fn set_window_accent(hwnd: WindowHandle, accent_state: u32, gradient_abgr: u32) -> bool {
    // SAFETY: `user32.dll` is already loaded in every Win32 GUI process; we check the returned
    // function pointer for null before transmuting and invoking it with valid stack pointers.
    unsafe {
        let Ok(module) = GetModuleHandleW(w!("user32.dll")) else {
            return false;
        };
        let Some(proc) = GetProcAddress(module, s!("SetWindowCompositionAttribute")) else {
            return false;
        };
        let func: SetWindowCompositionAttributeFn = std::mem::transmute(proc);
        let mut policy = AccentPolicy {
            accent_state,
            accent_flags: if accent_state == ACCENT_ENABLE_ACRYLICBLURBEHIND {
                ACCENT_FLAG_DRAW_ALL_BORDERS
            } else {
                0
            },
            gradient_color: gradient_abgr,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: (&raw mut policy).cast(),
            cb_data: size_of::<AccentPolicy>(),
        };
        func(hwnd.as_hwnd(), &raw mut data) != 0
    }
}

/// Applies a complete [`WindowStyle`] (frame extension, dark mode, backdrop, corners) to `hwnd`.
///
/// Preserves DWM transparent composition (required for Vulkan/DX12 `PreMultiplied` swapchains on
/// Windows) and uses `SetWindowCompositionAttribute` for [`BackdropType::Acrylic`] so dark mode
/// gets genuine dark translucent hardware blur instead of Windows 11's milky-white sheet.
///
/// # Errors
/// Returns the first [`CoreError::Win32`] encountered while applying DWM attributes.
pub fn apply_window_style(hwnd: WindowHandle, style: &WindowStyle) -> Result<()> {
    if let Some(dark) = style.dark_mode {
        set_dark_mode(hwnd, dark)?;
    }

    let is_dark = style.dark_mode.unwrap_or(true);
    match style.backdrop {
        BackdropType::Acrylic => {
            // Avoid Win11's milky default Acrylic frame; keep Vulkan/DX12 transparent composition
            // active and apply custom-tint hardware Acrylic blur via `SetWindowCompositionAttribute`.
            let _ = set_backdrop(hwnd, BackdropType::None);
            reset_frame_margins(hwnd);
            enable_transparent_composition(hwnd);

            let tint_abgr = if is_dark {
                0x4D_1E_1C_1C // R=28, G=28, B=30, A=77 (~30% neutral graphite)
            } else {
                0x4D_F7_F5_F5 // R=245, G=245, B=247, A=77 (~30% neutral white)
            };
            if !set_window_accent(hwnd, ACCENT_ENABLE_ACRYLICBLURBEHIND, tint_abgr) {
                extend_frame_into_client_area(hwnd)?;
                set_backdrop(hwnd, BackdropType::Acrylic)?;
            }
        }
        BackdropType::None => {
            // 100% pure crystal transparency: disable both custom blur and Win11 backdrop sheet
            // while keeping `DwmEnableBlurBehindWindow` empty-region alpha transparency active!
            let _ = set_window_accent(hwnd, ACCENT_DISABLED, 0);
            set_backdrop(hwnd, BackdropType::None)?;
            reset_frame_margins(hwnd);
            if style.extend_frame {
                enable_transparent_composition(hwnd);
            }
        }
        other => {
            let _ = set_window_accent(hwnd, ACCENT_DISABLED, 0);
            enable_transparent_composition(hwnd);
            if style.extend_frame {
                extend_frame_into_client_area(hwnd)?;
            }
            set_backdrop(hwnd, other)?;
        }
    }

    set_corner_preference(hwnd, style.corners)?;
    clear_redirection_surface(hwnd);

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
