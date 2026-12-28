//! DWM window frame, border, corner, accent color, and shadow customization.
//!
//! Prioritizes official Win32 APIs (`DwmSetWindowAttribute`, `SystemParametersInfoW`, and HKCU
//! DWM registry keys) behind a modular [`WindowFrameBackend`] trait so advanced third-party
//! frame customization layers can be added cleanly later.

use std::ffi::c_void;
use std::mem::size_of;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE,
    DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, HWND_BROADCAST, IsWindowVisible,
    SMTO_ABORTIFHUNG, SPI_GETDROPSHADOW, SPI_SETDROPSHADOW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SystemParametersInfoW,
    WM_SETTINGCHANGE, WS_CAPTION, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, w};

use crate::appearance;
use crate::backup::RegistryTarget;
use crate::dwm::{self, BackdropType, CornerPreference, WindowHandle};
use crate::error::{CoreError, Result};
use crate::registry::{self, Hive, RegistryValue};

/// Per-user Windows DWM theme registry subkey.
pub const DWM_REG_SUBKEY: &str = r"Software\Microsoft\Windows\DWM";

/// Per-user Windows personalization registry subkey.
pub const PERSONALIZE_REG_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// sRGB color used for DWM window borders, captions, text, and system accentuation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RgbColor {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
}

impl RgbColor {
    /// Constructs an [`RgbColor`] from individual channels.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Constructs an [`RgbColor`] from a packed `0x00RR_GGBB` literal.
    #[must_use]
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
        }
    }

    /// Encodes as a Win32 `COLORREF` (`0x00BB_GGRR`).
    #[must_use]
    pub const fn to_colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    /// Encodes as a Windows DWM ABGR `DWORD` (`0xFFBB_GGRR`, fully opaque).
    #[must_use]
    pub const fn to_dwm_abgr(self) -> u32 {
        0xFF00_0000 | self.to_colorref()
    }

    /// Decodes from a Win32 `COLORREF` (`0x00BB_GGRR`).
    #[must_use]
    pub const fn from_colorref(colorref: u32) -> Self {
        Self {
            r: (colorref & 0xFF) as u8,
            g: ((colorref >> 8) & 0xFF) as u8,
            b: ((colorref >> 16) & 0xFF) as u8,
        }
    }
}

/// DWM window attribute color choice (`DWMWA_BORDER_COLOR`, `DWMWA_CAPTION_COLOR`, `DWMWA_TEXT_COLOR`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "rgb", rename_all = "snake_case")]
pub enum FrameColor {
    /// Use the default Windows color (`DWMWA_COLOR_DEFAULT`).
    #[default]
    Default,
    /// Hide the border completely (`DWMWA_COLOR_NONE`).
    None,
    /// Explicit RGB color.
    Color(RgbColor),
}

impl FrameColor {
    const fn to_dwm_u32(self) -> u32 {
        match self {
            Self::Default => DWMWA_COLOR_DEFAULT,
            Self::None => DWMWA_COLOR_NONE,
            Self::Color(rgb) => rgb.to_colorref(),
        }
    }
}

/// Visual configuration applied to Windows desktop frames (native and third-party windows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowFrameTheme {
    /// Enables Rexplorer window frame harmonization across desktop windows.
    pub enabled: bool,
    /// Window corner rounding preference.
    pub corners: CornerPreference,
    /// Outer window border color (`DWMWA_BORDER_COLOR`).
    pub border_color: FrameColor,
    /// Titlebar background color (`DWMWA_CAPTION_COLOR`).
    pub caption_color: FrameColor,
    /// Titlebar text color (`DWMWA_TEXT_COLOR`).
    pub text_color: FrameColor,
    /// Optional system DWM accent color written to `HKCU\Software\Microsoft\Windows\DWM`.
    pub accent_color: Option<RgbColor>,
    /// Whether Windows applies the accent color on titlebars and borders (`ColorPrevalence`).
    pub accent_on_titlebars: Option<bool>,
    /// Optional immersive dark titlebar override.
    pub dark_mode: Option<bool>,
    /// Optional system backdrop override applied to compatible windows.
    pub backdrop: Option<BackdropType>,
    /// Controls Windows window/menu drop shadows (`SPI_SETDROPSHADOW`).
    pub drop_shadows: Option<bool>,
}

impl Default for WindowFrameTheme {
    fn default() -> Self {
        Self {
            enabled: true,
            corners: CornerPreference::Round,
            border_color: FrameColor::Color(RgbColor::from_hex(0x3A_424E)),
            caption_color: FrameColor::Default,
            text_color: FrameColor::Default,
            accent_color: None,
            accent_on_titlebars: None,
            dark_mode: None,
            backdrop: None,
            drop_shadows: Some(true),
        }
    }
}

impl WindowFrameTheme {
    /// Returns a reset theme that restores default Windows DWM attributes.
    #[must_use]
    pub const fn system_default() -> Self {
        Self {
            enabled: false,
            corners: CornerPreference::Default,
            border_color: FrameColor::Default,
            caption_color: FrameColor::Default,
            text_color: FrameColor::Default,
            accent_color: None,
            accent_on_titlebars: Some(false),
            dark_mode: None,
            backdrop: None,
            drop_shadows: Some(true),
        }
    }
}

/// Summary returned after styling or resetting visible top-level windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameApplyReport {
    /// Number of windows successfully updated.
    pub updated: usize,
    /// Number of windows skipped (e.g. protected/elevated windows returning access denied).
    pub skipped: usize,
}

/// Modular backend abstraction for applying and resetting window frame styling.
///
/// [`OfficialDwmBackend`] uses official Windows DWM APIs; future backends can extend this trait
/// without changing higher-level shell or settings code.
pub trait WindowFrameBackend: Send + Sync {
    /// Human-readable backend identifier for logs and diagnostics.
    fn name(&self) -> &'static str;

    /// Applies `theme` to a single window handle.
    ///
    /// # Errors
    /// Returns an error if the underlying window styling call fails.
    fn apply_to_window(&self, hwnd: WindowHandle, theme: &WindowFrameTheme) -> Result<()>;

    /// Resets a window handle back to default Windows DWM frame attributes.
    ///
    /// # Errors
    /// Returns an error if the underlying reset call fails.
    fn reset_window(&self, hwnd: WindowHandle) -> Result<()>;
}

/// Official Win32 DWM implementation backed solely by `DwmSetWindowAttribute`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OfficialDwmBackend;

impl WindowFrameBackend for OfficialDwmBackend {
    fn name(&self) -> &'static str {
        "official-dwm"
    }

    fn apply_to_window(&self, hwnd: WindowHandle, theme: &WindowFrameTheme) -> Result<()> {
        dwm::set_corner_preference(hwnd, theme.corners)?;
        set_dwm_u32_attr(
            hwnd,
            DWMWA_BORDER_COLOR,
            theme.border_color.to_dwm_u32(),
            "DwmSetWindowAttribute(BORDER_COLOR)",
        )?;
        set_dwm_u32_attr(
            hwnd,
            DWMWA_CAPTION_COLOR,
            theme.caption_color.to_dwm_u32(),
            "DwmSetWindowAttribute(CAPTION_COLOR)",
        )?;
        set_dwm_u32_attr(
            hwnd,
            DWMWA_TEXT_COLOR,
            theme.text_color.to_dwm_u32(),
            "DwmSetWindowAttribute(TEXT_COLOR)",
        )?;

        if let Some(dark) = theme.dark_mode {
            dwm::set_dark_mode(hwnd, dark)?;
        }
        if let Some(backdrop) = theme.backdrop {
            dwm::set_backdrop(hwnd, backdrop)?;
        }

        Ok(())
    }

    fn reset_window(&self, hwnd: WindowHandle) -> Result<()> {
        dwm::set_corner_preference(hwnd, CornerPreference::Default)?;
        set_dwm_u32_attr(
            hwnd,
            DWMWA_BORDER_COLOR,
            DWMWA_COLOR_DEFAULT,
            "DwmSetWindowAttribute(BORDER_COLOR)",
        )?;
        set_dwm_u32_attr(
            hwnd,
            DWMWA_CAPTION_COLOR,
            DWMWA_COLOR_DEFAULT,
            "DwmSetWindowAttribute(CAPTION_COLOR)",
        )?;
        set_dwm_u32_attr(
            hwnd,
            DWMWA_TEXT_COLOR,
            DWMWA_COLOR_DEFAULT,
            "DwmSetWindowAttribute(TEXT_COLOR)",
        )?;
        Ok(())
    }
}

/// Returns the DWM and personalization registry targets tracked for backup and rollback.
#[must_use]
pub fn tracked_registry_targets() -> Vec<RegistryTarget> {
    vec![
        RegistryTarget::new(Hive::Hkcu, DWM_REG_SUBKEY, "ColorPrevalence"),
        RegistryTarget::new(Hive::Hkcu, DWM_REG_SUBKEY, "AccentColor"),
        RegistryTarget::new(Hive::Hkcu, DWM_REG_SUBKEY, "AccentColorInactive"),
        RegistryTarget::new(Hive::Hkcu, DWM_REG_SUBKEY, "EnableWindowColorization"),
        RegistryTarget::new(Hive::Hkcu, PERSONALIZE_REG_SUBKEY, "EnableTransparency"),
        RegistryTarget::new(Hive::Hkcu, PERSONALIZE_REG_SUBKEY, appearance::APPS_LIGHT),
        RegistryTarget::new(Hive::Hkcu, PERSONALIZE_REG_SUBKEY, appearance::SYSTEM_LIGHT),
    ]
}

/// Queries whether Windows drop shadows (`SPI_GETDROPSHADOW`) are currently enabled.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `SystemParametersInfoW` fails.
pub fn get_drop_shadows_enabled() -> Result<bool> {
    let mut enabled: i32 = 0;
    // SAFETY: `enabled` is a valid `BOOL` out-pointer for `SPI_GETDROPSHADOW`.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDROPSHADOW,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    }
    .map_err(|err| CoreError::from_windows("SystemParametersInfoW(SPI_GETDROPSHADOW)", &err))?;

    Ok(enabled != 0)
}

/// Enables or disables Windows drop shadows (`SPI_SETDROPSHADOW`) and broadcasts the change.
///
/// # Errors
/// Returns [`CoreError::Win32`] if `SystemParametersInfoW` fails.
pub fn set_drop_shadows_enabled(enabled: bool) -> Result<()> {
    let pv_param = if enabled {
        std::ptr::dangling_mut::<c_void>()
    } else {
        std::ptr::null_mut()
    };

    // SAFETY: Per Win32 documentation, `SPI_SETDROPSHADOW` takes `pvParam` as a boolean value
    // cast to `PVOID` (non-null = TRUE, null = FALSE).
    unsafe {
        SystemParametersInfoW(
            SPI_SETDROPSHADOW,
            0,
            Some(pv_param),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|err| CoreError::from_windows("SystemParametersInfoW(SPI_SETDROPSHADOW)", &err))?;

    tracing::debug!(enabled, "Updated Windows drop shadow setting");
    Ok(())
}

/// Broadcasts `WM_SETTINGCHANGE` (`ImmersiveColorSet`) so Windows refreshes DWM colors.
pub fn broadcast_theme_change() {
    let param = w!("ImmersiveColorSet");
    let mut result: usize = 0;

    // SAFETY: `param` is a static NUL-terminated UTF-16 string and `SMTO_ABORTIFHUNG` prevents
    // hanging on unresponsive windows.
    let _ = unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(param.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            200,
            Some(&raw mut result),
        )
    };
}

/// Enumerates visible top-level application windows eligible for DWM frame styling.
///
/// Filters out invisible windows, tool windows (`WS_EX_TOOLWINDOW`), and borderless windows
/// without a caption (`WS_CAPTION`).
///
/// # Errors
/// Returns [`CoreError::Win32`] if `EnumWindows` fails.
pub fn enumerate_stylable_windows() -> Result<Vec<WindowHandle>> {
    unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the `Vec<WindowHandle>` created in `enumerate_stylable_windows`
        // for the synchronous duration of `EnumWindows`.
        let list = unsafe { &mut *(lparam.0 as *mut Vec<WindowHandle>) };

        // SAFETY: Querying visibility and window styles for an enumerated `HWND` is read-only.
        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !visible {
            return BOOL(1);
        }

        // SAFETY: `GWL_STYLE` and `GWL_EXSTYLE` are standard style queries on an existing `HWND`.
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) }.cast_unsigned();
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) }.cast_unsigned();

        let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
        let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;

        if has_caption
            && !is_tool_window
            && let Some(handle) = WindowHandle::from_raw(hwnd.0 as isize)
        {
            list.push(handle);
        }

        BOOL(1)
    }

    let mut handles: Vec<WindowHandle> = Vec::new();
    let ptr = (&raw mut handles) as isize;

    // SAFETY: `collect_window` only borrows `handles` synchronously during `EnumWindows`.
    unsafe { EnumWindows(Some(collect_window), LPARAM(ptr)) }
        .map_err(|err| CoreError::from_windows("EnumWindows", &err))?;

    Ok(handles)
}

/// Applies `theme` to all currently visible top-level application windows using `backend`.
///
/// Windows that reject cross-process DWM attributes (such as elevated or protected processes)
/// are counted as `skipped` rather than aborting the pass.
///
/// # Errors
/// Returns an error if enumerating windows fails.
pub fn apply_to_visible_windows(
    backend: &dyn WindowFrameBackend,
    theme: &WindowFrameTheme,
) -> Result<FrameApplyReport> {
    let windows = enumerate_stylable_windows()?;
    let mut report = FrameApplyReport::default();

    for hwnd in windows {
        if backend.apply_to_window(hwnd, theme).is_ok() {
            report.updated += 1;
        } else {
            report.skipped += 1;
        }
    }

    tracing::info!(
        backend = backend.name(),
        updated = report.updated,
        skipped = report.skipped,
        "Applied window frame theme to visible desktop windows"
    );
    Ok(report)
}

/// Resets DWM frame attributes on all visible top-level windows back to Windows defaults.
///
/// # Errors
/// Returns an error if enumerating windows fails.
pub fn reset_visible_windows(backend: &dyn WindowFrameBackend) -> Result<FrameApplyReport> {
    let windows = enumerate_stylable_windows()?;
    let mut report = FrameApplyReport::default();

    for hwnd in windows {
        if backend.reset_window(hwnd).is_ok() {
            report.updated += 1;
        } else {
            report.skipped += 1;
        }
    }

    tracing::info!(
        backend = backend.name(),
        updated = report.updated,
        skipped = report.skipped,
        "Reset visible desktop windows to default DWM frames"
    );
    Ok(report)
}

/// Applies system-level DWM registry preferences, drop shadows, and styles all visible windows.
///
/// Callers modifying system preferences should capture a backup first via
/// [`crate::backup::capture_system_backup`] or [`crate::backup::create_full_backup`].
///
/// # Errors
/// Returns an error if writing registry settings, updating shadows, or enumerating windows fails.
pub fn apply_system_dwm_theme(
    theme: &WindowFrameTheme,
    backend: &dyn WindowFrameBackend,
) -> Result<FrameApplyReport> {
    let mut registry_changed = false;

    if let Some(accent) = theme.accent_color {
        registry::write_value(
            Hive::Hkcu,
            DWM_REG_SUBKEY,
            "AccentColor",
            &RegistryValue::Dword(accent.to_dwm_abgr()),
        )?;
        registry_changed = true;
    }

    if let Some(prevalence) = theme.accent_on_titlebars {
        registry::write_value(
            Hive::Hkcu,
            DWM_REG_SUBKEY,
            "ColorPrevalence",
            &RegistryValue::Dword(u32::from(prevalence)),
        )?;
        registry_changed = true;
    }

    if let Some(shadows) = theme.drop_shadows {
        set_drop_shadows_enabled(shadows)?;
    }

    if registry_changed {
        broadcast_theme_change();
    }

    if theme.enabled {
        apply_to_visible_windows(backend, theme)
    } else {
        reset_visible_windows(backend)
    }
}

fn set_dwm_u32_attr(
    hwnd: WindowHandle,
    attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE,
    value: u32,
    context: &'static str,
) -> Result<()> {
    let size = u32::try_from(size_of::<u32>())
        .map_err(|_| CoreError::InvalidArgument("u32 size overflow"))?;

    // SAFETY: `value` is a 4-byte `u32` DWM attribute value.
    unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd.as_raw() as *mut c_void),
            attr,
            (&raw const value).cast(),
            size,
        )
    }
    .map_err(|err| CoreError::from_windows(context, &err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rgb_and_colorref_losslessly() {
        let color = RgbColor::from_hex(0x38_BDF8);
        assert_eq!(color, RgbColor::new(0x38, 0xBD, 0xF8));
        assert_eq!(color.to_colorref(), 0x00F8_BD38);
        assert_eq!(color.to_dwm_abgr(), 0xFFF8_BD38);
        assert_eq!(RgbColor::from_colorref(color.to_colorref()), color);
    }

    #[test]
    fn encodes_frame_color_sentinels() {
        assert_eq!(FrameColor::Default.to_dwm_u32(), DWMWA_COLOR_DEFAULT);
        assert_eq!(FrameColor::None.to_dwm_u32(), DWMWA_COLOR_NONE);
        assert_eq!(
            FrameColor::Color(RgbColor::new(0x10, 0x20, 0x30)).to_dwm_u32(),
            0x0030_2010
        );
    }

    #[test]
    fn reads_drop_shadow_state_and_enumerates_windows() {
        assert!(get_drop_shadows_enabled().is_ok());
        assert!(enumerate_stylable_windows().is_ok());
    }
}
