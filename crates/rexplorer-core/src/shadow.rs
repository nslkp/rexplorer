//! Shadow of a window that draws its own corners. Windows only knows how to follow its own ones.
//!
//! It is a second window, right below the first, that lets every click through.

use std::ffi::c_void;

use windows::Win32::Foundation::{
    COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetPropW, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
    RemovePropW, SW_HIDE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SetPropW, SetWindowPos,
    ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_NCACTIVATE, WM_NCDESTROY, WM_SHOWWINDOW,
    WM_WINDOWPOSCHANGED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::desktop::surface;
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};

/// Property of a window that holds its shadow.
const PROPERTY: PCWSTR = w!("RexplorerShadow");
/// How far it spreads, and how much lower than the window it is, in logical pixels.
const REACH: f32 = 34.0;
const DROP: f32 = 7.0;
/// Darkness against the window, out of 255.
const DEPTH: f32 = 135.0;
/// Strength of the whole shadow while another window is active, out of 255.
const INACTIVE: u8 = 150;

struct Shadow {
    window: HWND,
    /// Corners of the window, in logical pixels.
    radius: f32,
    /// Size and scale it was last drawn for.
    drawn: Option<(i32, i32, u32)>,
    strength: u8,
}

/// Gives `window` a shadow that follows corners of `radius` logical pixels, until it closes. Does
/// nothing when it already has one. Call it from the thread of the window.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses the second window.
pub fn attach(window: WindowHandle, radius: f32) -> Result<()> {
    if of(window).is_some() {
        return Ok(());
    }
    let hwnd = window.as_hwnd();
    // SAFETY: System class and static strings. The window is destroyed with the one it follows.
    let shadow = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("Static"),
            w!("Rexplorer shadow"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(|err| CoreError::from_windows("CreateWindowEx(shadow)", &err))?;
    let state = Box::into_raw(Box::new(Shadow {
        window: shadow,
        radius,
        drawn: None,
        strength: u8::MAX,
    }));
    // SAFETY: `state` stays valid until `watch` frees it, with the window.
    unsafe {
        let _ = SetPropW(hwnd, PROPERTY, Some(HANDLE(shadow.0)));
        if !SetWindowSubclass(hwnd, Some(watch), 2, state as usize).as_bool() {
            let _ = RemovePropW(hwnd, PROPERTY);
            drop(Box::from_raw(state));
            let _ = DestroyWindow(shadow);
            return Err(CoreError::InvalidArgument("window of another thread"));
        }
        (*state).follow(hwnd);
    }
    Ok(())
}

/// Shadow attached to `window`, if any.
#[must_use]
pub fn of(window: WindowHandle) -> Option<WindowHandle> {
    // SAFETY: Only reads a property of the window.
    let shadow = unsafe { GetPropW(window.as_hwnd(), PROPERTY) };
    WindowHandle::from_raw(shadow.0 as isize)
}

unsafe extern "system" fn watch(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: Forwards the message to the original window procedure. It may send others, handled
    // here too: nothing is borrowed meanwhile.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    let state = data as *mut Shadow;
    match message {
        WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => {
            // SAFETY: Set by `attach`, freed below only, always on this thread.
            unsafe { (*state).follow(hwnd) };
        }
        WM_NCACTIVATE => {
            // SAFETY: Same as above.
            let shadow = unsafe { &mut *state };
            shadow.strength = if wparam.0 == 0 { INACTIVE } else { u8::MAX };
            shadow.drawn = None;
            shadow.follow(hwnd);
        }
        WM_NCDESTROY => {
            // SAFETY: Last message of the window: the state is never used again.
            unsafe {
                let _ = RemovePropW(hwnd, PROPERTY);
                let shadow = Box::from_raw(state);
                let _ = DestroyWindow(shadow.window);
            }
        }
        _ => {}
    }
    result
}

impl Shadow {
    /// Goes right below `owner`, or away when it is hidden, minimized or fills the screen.
    fn follow(&mut self, owner: HWND) {
        let mut rect = RECT::default();
        // SAFETY: Reads the state of a window of this thread.
        let is_shown = unsafe {
            IsWindowVisible(owner).as_bool()
                && !IsIconic(owner).as_bool()
                && !IsZoomed(owner).as_bool()
                && GetWindowRect(owner, &raw mut rect).is_ok()
        };
        if !is_shown {
            // SAFETY: Hides a window of this thread.
            let _ = unsafe { ShowWindow(self.window, SW_HIDE) };
            return;
        }
        let scale = WindowHandle::from_raw(owner.0 as isize).map_or(1.0, surface::scale);
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        let shape = Shape::new(size, self.radius * scale, scale);
        let at = POINT {
            x: rect.left - shape.reach,
            y: rect.top - shape.reach,
        };
        let key = (size.0, size.1, scale.to_bits());
        if self.drawn != Some(key) {
            self.draw(&shape, at);
            self.drawn = Some(key);
        }
        // SAFETY: Places a window of this thread below another one.
        let _ = unsafe {
            SetWindowPos(
                self.window,
                Some(owner),
                at.x,
                at.y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
        };
    }

    fn draw(&self, shape: &Shape, at: POINT) {
        let (width, height) = (shape.width, shape.height);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or_default(),
                biWidth: width,
                // Negative: the first row is on top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let index = |value: i32| usize::try_from(value).unwrap_or_default();
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: The bitmap holds `width * height` pixels of 4 bytes, and `bits` points to them
        // until it is deleted. Every object is released before returning.
        unsafe {
            let context = CreateCompatibleDC(None);
            if let Ok(bitmap) = CreateDIBSection(
                None,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            ) {
                shape.fill(std::slice::from_raw_parts_mut(
                    bits.cast::<u32>(),
                    index(width) * index(height),
                ));
                let former = SelectObject(context, bitmap.into());
                let blend = BLENDFUNCTION {
                    BlendOp: u8::try_from(AC_SRC_OVER).unwrap_or_default(),
                    BlendFlags: 0,
                    SourceConstantAlpha: self.strength,
                    AlphaFormat: u8::try_from(AC_SRC_ALPHA).unwrap_or_default(),
                };
                let size = SIZE {
                    cx: width,
                    cy: height,
                };
                let origin = POINT::default();
                if let Err(err) = UpdateLayeredWindow(
                    self.window,
                    None,
                    Some(&raw const at),
                    Some(&raw const size),
                    Some(context),
                    Some(&raw const origin),
                    COLORREF(0),
                    Some(&raw const blend),
                    ULW_ALPHA,
                ) {
                    tracing::debug!(%err, "Shadow not drawn");
                }
                SelectObject(context, former);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(context);
        }
    }
}

/// Picture of the shadow, in physical pixels.
struct Shape {
    width: i32,
    height: i32,
    /// Margin around the window.
    reach: i32,
    window: (i32, i32),
    radius: f32,
    drop: f32,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // Sizes of a screen, and positive shares of 255.
impl Shape {
    fn new(window: (i32, i32), radius: f32, scale: f32) -> Self {
        let reach = ((REACH + DROP) * scale).ceil() as i32;
        Self {
            width: window.0 + reach * 2,
            height: window.1 + reach * 2,
            reach,
            window,
            radius,
            drop: DROP * scale,
        }
    }

    /// Darkness of a pixel, from 0 to 255.
    fn depth(&self, x: i32, y: i32) -> u32 {
        let half = (self.window.0 as f32 * 0.5, self.window.1 as f32 * 0.5);
        // Nothing below the window: it would show if the window was late.
        let inside = distance(x, y, self.reach as f32, half, self.radius, 0.0);
        if inside < -2.0 {
            return 0;
        }
        let far = distance(x, y, self.reach as f32, half, self.radius, self.drop);
        // Darkest right below the window, where the lowered shape ends `drop` pixels further.
        let left = 1.0 - ((far + self.drop) / self.reach as f32).clamp(0.0, 1.0);
        (DEPTH * left * left * left) as u32
    }

    /// Black pixels, already multiplied by their opacity.
    fn fill(&self, pixels: &mut [u32]) {
        let size = |value: i32| usize::try_from(value).unwrap_or_default();
        let width = size(self.width);
        // Between two corners, a row or a column only repeats itself: this keeps up with resizing.
        let corner = self.reach + self.radius.ceil() as i32 + self.drop.ceil() as i32 + 1;
        let straight = |at: i32, length: i32| at >= corner && at < length - corner;
        for y in 0..self.height {
            let start = size(y) * width;
            if straight(y - 1, self.height) && straight(y, self.height) {
                pixels.copy_within(start - width..start, start);
                continue;
            }
            for x in 0..self.width {
                let at = start + size(x);
                pixels[at] = if straight(x - 1, self.width) && straight(x, self.width) {
                    pixels[at - 1]
                } else {
                    self.depth(x, y) << 24
                };
            }
        }
    }
}

/// Distance from the center of a pixel to a rounded rectangle starting at `margin`, lowered by
/// `drop`. Negative inside.
#[allow(clippy::cast_precision_loss)] // Sizes of a screen.
fn distance(x: i32, y: i32, margin: f32, half: (f32, f32), radius: f32, drop: f32) -> f32 {
    let dx = (x as f32 + 0.5 - margin - half.0).abs() - half.0 + radius;
    let dy = (y as f32 + 0.5 - margin - half.1 - drop).abs() - half.1 + radius;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_follows_the_corners() {
        let shape = Shape::new((400, 300), 26.0, 1.0);
        let mut pixels = vec![0; usize::try_from(shape.width * shape.height).unwrap()];
        shape.fill(&mut pixels);
        let at = |x: i32, y: i32| {
            let (x, y) = (x + shape.reach, y + shape.reach);
            pixels[usize::try_from(y * shape.width + x).unwrap()] >> 24
        };
        // As dark in the hollow of a rounded corner as along the edge.
        let (hollow, side, bottom) = (at(3, 296), at(-1, 150), at(200, 300));
        assert!(side > 60 && hollow.abs_diff(side) < 10 && bottom > side);
        // Nothing below the window, nor at the edge of the picture.
        assert_eq!((at(200, 150), at(20, 280)), (0, 0));
        assert_eq!((at(-shape.reach, 150), at(200, 299 + shape.reach)), (0, 0));
        // The shortcut for straight parts draws the same thing.
        for y in 0..shape.height {
            for x in 0..shape.width {
                let index = usize::try_from(y * shape.width + x).unwrap();
                assert_eq!(pixels[index] >> 24, shape.depth(x, y), "{x} {y}");
            }
        }
    }
}
