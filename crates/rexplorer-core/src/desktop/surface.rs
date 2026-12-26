//! Placement of the desktop's own windows, and screen space reserved along an edge.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
    DefSubclassProc, SHAppBarMessage, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetSystemMetrics, GetWindowLongPtrW, HWND_TOPMOST, PostMessageW,
    SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_HIDE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, SystemParametersInfoW, WM_APP, WM_NCACTIVATE, WM_PAINT, WS_CAPTION,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::BOOL;

use crate::desktop::windows::allow_foreground_change;
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};

/// Rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    const fn from_win32(rect: RECT) -> Self {
        Self {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        }
    }

    /// Moves the rectangle by the smallest distance that keeps it inside `area`.
    #[must_use]
    pub fn kept_inside(self, area: Self) -> Self {
        Self {
            x: self.x.min(area.x + area.width - self.width).max(area.x),
            y: self.y.min(area.y + area.height - self.height).max(area.y),
            ..self
        }
    }
}

/// Whole primary screen.
#[must_use]
pub fn screen() -> ScreenRect {
    // SAFETY: Reads two global metrics.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    ScreenRect {
        x: 0,
        y: 0,
        width,
        height,
    }
}

/// Primary screen without the task bar and other reserved edges.
#[must_use]
pub fn work_area() -> ScreenRect {
    let mut rect = RECT::default();
    // SAFETY: `SPI_GETWORKAREA` writes one `RECT`.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut rect).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if read.is_ok() {
        ScreenRect::from_win32(rect)
    } else {
        screen()
    }
}

/// Physical pixels per logical pixel for `window`.
#[must_use]
#[allow(clippy::cast_precision_loss)] // DPI values are tiny.
pub fn scale(window: WindowHandle) -> f32 {
    // SAFETY: Only queries the window; returns 0 when it no longer exists.
    let dpi = unsafe { GetDpiForWindow(window.as_hwnd()) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

/// Blocks until the screen shows its next frame.
pub fn wait_for_frame() {
    // SAFETY: Takes no argument; only waits for the compositor.
    if unsafe { DwmFlush() }.is_err() {
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

/// Turns `window` into a bare surface, kept out of Alt+Tab and the task bar. Without
/// `takes_focus`, clicking it leaves the active window active.
pub fn make_shell_window(window: WindowHandle, takes_focus: bool) {
    let hwnd = window.as_hwnd();
    let bits = |style: u32| isize::try_from(style).unwrap_or_default();
    // SAFETY: Only changes style bits of a window owned by this process.
    unsafe {
        let mut style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        style |= bits(WS_EX_TOOLWINDOW.0);
        style &= !bits(WS_EX_APPWINDOW.0);
        if !takes_focus {
            style |= bits(WS_EX_NOACTIVATE.0);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);

        // Windows imposes a minimum size on framed windows, taller than the top bar.
        let frame = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !bits(frame.0) | bits(WS_POPUP.0));

        // Does nothing when it is already there. Windows removes it with the window.
        let _ = SetWindowSubclass(hwnd, Some(without_caption), 1, 0);
    }
}

/// Stops Windows from painting an old-style title bar over the window when it gains or loses the
/// focus, which it does even without a frame.
unsafe extern "system" fn without_caption(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let lparam = if message == WM_NCACTIVATE {
        // Documented value for "do not repaint the title bar".
        LPARAM(-1)
    } else {
        lparam
    };
    // SAFETY: Forwards the message to the original window procedure.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// Shows `window` above the others at `rect`, without giving it the keyboard.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses the placement.
pub fn show_at(window: WindowHandle, rect: ScreenRect) -> Result<()> {
    let hwnd = window.as_hwnd();
    // SAFETY: Places a window owned by this process.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        )
    }
    .map_err(|err| CoreError::from_windows("SetWindowPos(show)", &err))?;
    Ok(())
}

/// Gives the keyboard to `window`.
pub fn focus(window: WindowHandle) {
    allow_foreground_change();
    // SAFETY: Window of this process. A refusal only leaves the keyboard where it was.
    let _ = unsafe { SetForegroundWindow(window.as_hwnd()) };
}

/// Has `window` drawn before any other.
///
/// Windows hands out drawing turns last, and to one window at a time: one that keeps asking, like a
/// bar with the pointer over it, can leave the others without any.
pub fn draw_first(window: WindowHandle) {
    // SAFETY: Queues a message without parameters for a window of this process.
    let _ = unsafe { PostMessageW(Some(window.as_hwnd()), WM_PAINT, WPARAM(0), LPARAM(0)) };
}

/// Hides `window` without destroying it, so it reopens instantly.
pub fn hide(window: WindowHandle) {
    // SAFETY: Hides a window owned by this process.
    let _ = unsafe { ShowWindow(window.as_hwnd(), SW_HIDE) };
}

/// Screen edge a bar can reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

/// Raw handles of the active reservations, to release them even on Ctrl+C.
static RESERVED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// Strip of the screen kept free of maximized windows. Dropping it gives the space back.
#[derive(Debug)]
pub struct ReservedEdge {
    window: WindowHandle,
    edge: Edge,
}

impl ReservedEdge {
    /// Reserves space along `edge` on behalf of `window`. Call [`Self::resize`] to set how much.
    ///
    /// # Errors
    /// Returns an error if Windows refuses, for instance when `window` already holds an edge.
    pub fn new(window: WindowHandle, edge: Edge) -> Result<Self> {
        let mut data = appbar_data(window, edge);
        data.uCallbackMessage = WM_APP + 0x52;
        // SAFETY: `data` is a valid, sized `APPBARDATA`.
        if unsafe { SHAppBarMessage(ABM_NEW, &raw mut data) } == 0 {
            return Err(CoreError::InvalidArgument("screen edge refused by Windows"));
        }
        if let Ok(mut reserved) = RESERVED.lock() {
            if reserved.is_empty() {
                // SAFETY: Installs a handler that only uses process-wide state. Without a console
                // this fails, and there is no Ctrl+C to handle either.
                let _ = unsafe { SetConsoleCtrlHandler(Some(on_console_stop), true) };
            }
            reserved.push(window.as_raw());
        }
        Ok(Self { window, edge })
    }

    /// Reserves `thickness` physical pixels and returns the strip Windows granted, next to the
    /// task bar if there is one.
    #[must_use]
    pub fn resize(&self, thickness: i32) -> ScreenRect {
        let screen = screen();
        let mut data = appbar_data(self.window, self.edge);
        data.rc = RECT {
            left: 0,
            top: 0,
            right: screen.width,
            bottom: screen.height,
        };
        let fit = |rect: &mut RECT| match self.edge {
            Edge::Top => rect.bottom = rect.top + thickness,
            Edge::Bottom => rect.top = rect.bottom - thickness,
        };
        fit(&mut data.rc);
        // SAFETY: `data` is a valid, sized `APPBARDATA`; both calls only update `rc`.
        unsafe { SHAppBarMessage(ABM_QUERYPOS, &raw mut data) };
        fit(&mut data.rc);
        // SAFETY: Same as above.
        unsafe { SHAppBarMessage(ABM_SETPOS, &raw mut data) };
        ScreenRect::from_win32(data.rc)
    }
}

impl Drop for ReservedEdge {
    fn drop(&mut self) {
        if let Ok(mut reserved) = RESERVED.lock() {
            reserved.retain(|&raw| raw != self.window.as_raw());
        }
        release(self.window);
    }
}

/// Gives every reserved edge back. Safe to call when nothing is reserved.
pub fn release_all_edges() {
    let Ok(handles) = RESERVED
        .lock()
        .map(|mut reserved| std::mem::take(&mut *reserved))
    else {
        return;
    };
    for window in handles.into_iter().filter_map(WindowHandle::from_raw) {
        release(window);
    }
}

fn release(window: WindowHandle) {
    let mut data = appbar_data(window, Edge::Top);
    // SAFETY: `data` is a valid, sized `APPBARDATA`. Unknown windows are ignored.
    unsafe { SHAppBarMessage(ABM_REMOVE, &raw mut data) };
}

unsafe extern "system" fn on_console_stop(_event: u32) -> BOOL {
    release_all_edges();
    // Not handled: Windows goes on and ends the process.
    BOOL(0)
}

fn appbar_data(window: WindowHandle, edge: Edge) -> APPBARDATA {
    APPBARDATA {
        cbSize: u32::try_from(size_of::<APPBARDATA>()).unwrap_or_default(),
        hWnd: window.as_hwnd(),
        uEdge: match edge {
            Edge::Top => ABE_TOP,
            Edge::Bottom => ABE_BOTTOM,
        },
        ..APPBARDATA::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popups_stay_on_screen() {
        let area = ScreenRect {
            x: 0,
            y: 40,
            width: 1000,
            height: 700,
        };
        let popup = ScreenRect {
            x: 900,
            y: 720,
            width: 300,
            height: 200,
        };
        let placed = popup.kept_inside(area);
        assert_eq!((placed.x, placed.y), (700, 540));
    }
}
