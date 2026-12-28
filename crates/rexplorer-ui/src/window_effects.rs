//! Safe bridge applying `rexplorer-core` DWM window effects to Iced windows.
//!
//! Keeps all Win32/DWM API calls strictly confined to `rexplorer-core`.

use rexplorer_core::dwm::{self, BackdropType, CornerPreference, WindowHandle, WindowStyle};
use rexplorer_core::shadow;

use crate::tokens::DesignTokens;

/// Applies native Windows DWM backdrop, corner rounding, and dark-mode attributes to the window
/// identified by Iced's `window::raw_id` (`HWND` on Windows).
///
/// # Errors
/// Returns an error if `raw_id` is invalid (`0`) or if Windows rejects the DWM attributes.
pub fn apply_to_raw_id(raw_id: u64, tokens: &DesignTokens) -> rexplorer_core::Result<()> {
    let hwnd = window_handle(raw_id)?;

    let style = WindowStyle {
        backdrop: tokens.glass.backdrop,
        corners: tokens.glass.corners,
        dark_mode: Some(tokens.is_dark()),
        // Keep DWM glass frame extended in transparent desktop mode even with `BackdropType::None`
        // so the window stays genuinely crystal-clear over live Windows apps/wallpaper.
        extend_frame: tokens.uses_transparent_backdrop() || tokens.backdrop.is_none(),
    };

    dwm::apply_window_style(hwnd, &style)
}

/// Leaves the shape of the window to what it draws, with corners of `radius` logical pixels. The
/// shadow follows them; the one of Windows cannot, and would leave a gap in each corner.
///
/// Call it from the thread of the window.
///
/// # Errors
/// Returns an error if `raw_id` is invalid (`0`) or if Windows rejects the DWM attributes.
pub fn draw_own_shape(
    raw_id: u64,
    tokens: &DesignTokens,
    radius: f32,
) -> rexplorer_core::Result<()> {
    let hwnd = window_handle(raw_id)?;
    dwm::apply_window_style(
        hwnd,
        &WindowStyle {
            backdrop: BackdropType::None,
            corners: CornerPreference::DoNotRound,
            dark_mode: Some(tokens.is_dark()),
            extend_frame: true,
        },
    )?;
    dwm::hide_border(hwnd)?;
    shadow::attach(hwnd, radius)
}

/// Re-clears the native surface under the GPU frame. Call it when the window is resized so stale
/// opaque pixels never show through the glass.
pub fn refresh_transparency(raw_id: u64) {
    if let Ok(hwnd) = window_handle(raw_id) {
        dwm::clear_redirection_surface(hwnd);
    }
}

/// Removes the system caption buttons from a window that draws its own (see
/// [`crate::widgets::window_controls`]). Call it once the window is ready and on every resize,
/// because the windowing layer restores them when the window is maximized or minimized.
///
/// # Errors
/// Returns an error if `raw_id` is invalid or Windows refuses the frame change.
pub fn hide_caption_buttons(raw_id: u64) -> rexplorer_core::Result<()> {
    dwm::hide_caption_buttons(window_handle(raw_id)?)
}

fn window_handle(raw_id: u64) -> rexplorer_core::Result<WindowHandle> {
    isize::try_from(raw_id.cast_signed())
        .ok()
        .and_then(WindowHandle::from_raw)
        .ok_or(rexplorer_core::CoreError::InvalidArgument(
            "invalid native window handle",
        ))
}
