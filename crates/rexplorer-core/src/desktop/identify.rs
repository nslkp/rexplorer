//! Number of each screen, shown on it for a moment.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, CreateFontIndirectW, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject, HBRUSH, LOGFONTW, PAINTSTRUCT,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetWindowTextW, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SetLayeredWindowAttributes, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use super::screens::Screen;
use crate::desktop::to_wide_null;
use crate::error::{CoreError, Result};

const CLASS: PCWSTR = w!("RexplorerScreenNumber");
const SHOWN: Duration = Duration::from_millis(2500);

/// Shows the number of each of these screens in its corner. Returns once they are gone.
///
/// # Errors
/// Returns [`CoreError::Win32`] if a window cannot be made.
pub fn identify(screens: &[Screen]) -> Result<()> {
    let failed = |err| CoreError::from_windows("screen numbers", &err);
    // SAFETY: the windows belong to this thread, that serves them until it destroys them, and
    // every pointer outlives its call.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(failed)?.into();
        // Fails when it is already known, which is as good.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(paint),
            hInstance: instance,
            lpszClassName: CLASS,
            ..WNDCLASSW::default()
        });
        let mut windows = Vec::new();
        let mut result = Ok(());
        for screen in screens {
            let area = screen.area;
            let size = area.height.min(area.width) / 6;
            let number = to_wide_null(&screen.number.to_string());
            let window = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                CLASS,
                PCWSTR(number.as_ptr()),
                WS_POPUP | WS_VISIBLE,
                area.x + size / 3,
                area.y + area.height - size - size / 2,
                size,
                size,
                None,
                None,
                Some(instance),
                None,
            );
            match window {
                Ok(window) => {
                    let _ = SetLayeredWindowAttributes(window, COLORREF(0), 215, LWA_ALPHA);
                    let round = DWMWCP_ROUND;
                    let _ = DwmSetWindowAttribute(
                        window,
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        (&raw const round).cast(),
                        4,
                    );
                    windows.push(window);
                }
                Err(err) => result = Err(failed(err)),
            }
        }
        let start = Instant::now();
        while start.elapsed() < SHOWN && !windows.is_empty() {
            let mut message = MSG::default();
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&raw const message);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        for window in windows {
            let _ = DestroyWindow(window);
        }
        result
    }
}

/// White number on black.
unsafe extern "system" fn paint(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Windows calls this for a window of ours; what is made here is freed here.
    unsafe {
        if message != WM_PAINT {
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let mut number = [0_u16; 8];
        let length = usize::try_from(GetWindowTextW(window, &mut number)).unwrap_or_default();
        let mut area = RECT::default();
        let _ = GetClientRect(window, &raw mut area);
        let mut painting = PAINTSTRUCT::default();
        let canvas = BeginPaint(window, &raw mut painting);
        FillRect(
            canvas,
            &raw const area,
            HBRUSH(GetStockObject(BLACK_BRUSH).0),
        );
        let mut face = LOGFONTW {
            lfHeight: -area.bottom * 6 / 10,
            lfWeight: 600,
            ..LOGFONTW::default()
        };
        for (place, unit) in face.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
            *place = unit;
        }
        let font = CreateFontIndirectW(&raw const face);
        let former = SelectObject(canvas, font.into());
        SetBkMode(canvas, TRANSPARENT);
        SetTextColor(canvas, COLORREF(0x00FF_FFFF));
        DrawTextW(
            canvas,
            &mut number[..length],
            &raw mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(canvas, former);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(window, &raw const painting);
        LRESULT(0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "shows numbers on the screens"]
    fn shows_the_numbers() {
        super::identify(&crate::desktop::screens::list()).unwrap();
    }
}
