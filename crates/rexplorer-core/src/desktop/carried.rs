//! Window that the user is dragging, put into the pictures behind the glass where it really is.
//!
//! A picture of the screen comes two to four frames late: the window would run ahead of its own
//! reflection. Its look does not change while it moves, so one picture of it is enough.

use std::ffi::c_void;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GUI_INMOVESIZE, GUITHREADINFO, GetGUIThreadInfo, GetWindowRect, IsHungAppWindow, IsZoomed,
    PW_RENDERFULLCONTENT,
};

use crate::desktop::capture::{REDUCTION, ScreenImage, reduce};
use crate::desktop::surface::{self, ScreenRect};
use crate::dwm::WindowHandle;

/// Reach of the shadow of a window, in pixels of the screen.
const SHADOW: i32 = 36;
const SHADOW_DROP: i32 = 8;
const SHADOW_STRENGTH: f32 = 0.24;
const CORNER: f32 = 8.0;

/// The window that the user is moving or resizing right now.
#[must_use]
pub fn moving_window() -> Option<WindowHandle> {
    let mut info = GUITHREADINFO {
        cbSize: u32::try_from(size_of::<GUITHREADINFO>()).unwrap_or_default(),
        ..GUITHREADINFO::default()
    };
    // SAFETY: `info` is a valid, sized out-pointer. Thread 0 stands for the active window's.
    unsafe { GetGUIThreadInfo(0, &raw mut info) }.ok()?;
    if !info.flags.contains(GUI_INMOVESIZE) {
        return None;
    }
    WindowHandle::from_raw(info.hwndMoveSize.0 as isize)
}

#[derive(Debug)]
pub struct Carried {
    window: WindowHandle,
    /// Whole window, with the invisible borders that Windows adds around it.
    size: (i32, i32),
    /// What shows, from the corner of the whole window.
    visible: ScreenRect,
    look: ScreenImage,
    corner: f32,
}

impl Carried {
    /// Takes the picture of `window`. `None` when it does not give any.
    #[must_use]
    pub fn new(window: WindowHandle) -> Option<Self> {
        let hwnd = window.as_hwnd();
        // SAFETY: read-only queries. A frozen program would freeze the next call too.
        if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
            return None;
        }
        let whole = whole(window)?;
        let mut shown = RECT::default();
        // SAFETY: the pointer and the size describe the same value.
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut shown).cast(),
                u32::try_from(size_of::<RECT>()).unwrap_or_default(),
            )
        }
        .ok()?;
        let shown = ScreenRect::from_win32(shown);
        let visible = ScreenRect {
            x: shown.x - whole.x,
            y: shown.y - whole.y,
            ..shown
        };
        let area = ScreenRect {
            x: 0,
            y: 0,
            ..whole
        };
        let look = print(window, area)?.crop(visible)?;
        // SAFETY: read-only query.
        let is_square = unsafe { IsZoomed(hwnd) }.as_bool();
        #[allow(clippy::cast_precision_loss)] // 2.
        let corner = CORNER * surface::scale(window) / REDUCTION as f32;
        Some(Self {
            window,
            size: (whole.width, whole.height),
            visible,
            look,
            corner: if is_square { 0.0 } else { corner },
        })
    }

    #[must_use]
    pub const fn window(&self) -> WindowHandle {
        self.window
    }

    /// Where it shows right now. `None` once it is gone or has another size.
    #[must_use]
    pub fn place(&self) -> Option<ScreenRect> {
        let whole = whole(self.window)?;
        (self.size == (whole.width, whole.height)).then(|| ScreenRect {
            x: whole.x + self.visible.x,
            y: whole.y + self.visible.y,
            ..self.visible
        })
    }

    /// Whether the window at `place`, or its shadow, shows in `area`.
    #[must_use]
    pub const fn reaches(place: ScreenRect, area: ScreenRect) -> bool {
        ScreenRect {
            x: place.x - SHADOW,
            y: place.y - SHADOW,
            width: place.width + 2 * SHADOW,
            height: place.height + 2 * SHADOW + SHADOW_DROP,
        }
        .overlaps(area)
    }

    /// `background`, a picture without the window, with the window at `place` over it.
    #[must_use]
    pub fn over(&self, background: &ScreenImage, place: ScreenRect) -> ScreenImage {
        over(&self.look, self.corner, background, place)
    }
}

fn whole(window: WindowHandle) -> Option<ScreenRect> {
    let mut rect = RECT::default();
    // SAFETY: read-only query; `rect` is a valid out-pointer.
    unsafe { GetWindowRect(window.as_hwnd(), &raw mut rect) }.ok()?;
    let rect = ScreenRect::from_win32(rect);
    (rect.width > 0 && rect.height > 0).then_some(rect)
}

/// The content of `window`, that fills `area`.
fn print(window: WindowHandle, area: ScreenRect) -> Option<ScreenImage> {
    let size = |value: i32| usize::try_from(value).unwrap_or_default();
    let (width, height) = (size(area.width), size(area.height));
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or_default(),
            biWidth: area.width,
            // First row on top.
            biHeight: -area.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: the bitmap holds `height` rows of `width` pixels of 4 bytes, read before it is deleted.
    // Everything created here is released here.
    let image = unsafe {
        let canvas = CreateCompatibleDC(None);
        let bitmap = CreateDIBSection(
            Some(canvas),
            &raw const info,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        );
        let image = bitmap.ok().and_then(|bitmap| {
            let former = SelectObject(canvas, bitmap.into());
            let flags = PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT);
            let is_printed = PrintWindow(window.as_hwnd(), canvas, flags).as_bool();
            let _ = GdiFlush();
            let image = (is_printed && !bits.is_null())
                .then(|| std::slice::from_raw_parts(bits.cast::<u8>(), width * height * 4))
                .and_then(|pixels| reduce(area, width, height, width * 4, pixels));
            SelectObject(canvas, former);
            let _ = DeleteObject(bitmap.into());
            image
        });
        let _ = DeleteDC(canvas);
        image
    };
    image.filter(|image| !image.is_black())
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)] // Places on a screen, and colors that only get darker.
fn over(
    look: &ScreenImage,
    corner: f32,
    background: &ScreenImage,
    place: ScreenRect,
) -> ScreenImage {
    let index = |value: i32| usize::try_from(value).unwrap_or_default();
    let count = |value: u32| i32::try_from(value).unwrap_or_default();
    let (width, height) = (count(look.width), count(look.height));
    let left = (place.x - background.area.x).div_euclid(REDUCTION);
    let top = (place.y - background.area.y).div_euclid(REDUCTION);
    let reach = (SHADOW / REDUCTION) as f32;
    let drop = SHADOW_DROP / REDUCTION;
    let mut rgba = background.rgba.to_vec();
    let columns = background.width.max(1) as usize;
    for (row, line) in rgba.chunks_exact_mut(columns * 4).enumerate() {
        let y = row as i32 - top;
        if y < -SHADOW || y > height + SHADOW {
            continue;
        }
        // Distance to the rows of the window, or of its shadow, 0 inside.
        let below = (drop - y).max(y - drop - height + 1).max(0) as f32;
        for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = column as i32 - left;
            if (0..width).contains(&x) && (0..height).contains(&y) {
                let across = corner - x.min(width - 1 - x) as f32;
                let down = corner - y.min(height - 1 - y) as f32;
                if across <= 0.0 || down <= 0.0 || across.hypot(down) <= corner {
                    let at = index(y * width + x) * 4;
                    pixel.copy_from_slice(&look.rgba[at..at + 4]);
                    continue;
                }
            }
            let aside = (-x).max(x - width + 1).max(0) as f32;
            let near = 1.0 - aside.hypot(below) / reach;
            if near > 0.0 {
                let light = 1.0 - SHADOW_STRENGTH * near * near;
                for channel in &mut pixel[..3] {
                    *channel = (f32::from(*channel) * light) as u8;
                }
            }
        }
    }
    ScreenImage {
        rgba: rgba.into(),
        ..background.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(area: ScreenRect, color: u8) -> ScreenImage {
        let half = |value: i32| u32::try_from(value / REDUCTION).unwrap();
        let (width, height) = (half(area.width), half(area.height));
        ScreenImage {
            area,
            width,
            height,
            rgba: [color, color, color, 255]
                .repeat((width * height) as usize)
                .into(),
        }
    }

    #[test]
    fn the_window_goes_where_it_is() {
        let at = |x, y, width, height| ScreenRect {
            x,
            y,
            width,
            height,
        };
        let dock = plain(at(100, 900, 400, 100), 200);
        let look = plain(at(0, 0, 100, 60), 10);
        // Half out of the picture, on its top left corner.
        let image = over(&look, 0.0, &dock, at(50, 870, 100, 60));
        let red = |x: i32, y: i32| {
            let row = (y - dock.area.y) / 2 * 200 + (x - dock.area.x) / 2;
            image.rgba[usize::try_from(row * 4).unwrap()]
        };
        assert_eq!(red(100, 900), 10);
        assert_eq!(red(148, 928), 10);
        assert!((150..200).contains(&red(152, 910)), "shadow");
        assert_eq!(red(400, 990), 200);

        assert!(Carried::reaches(at(50, 840, 100, 40), dock.area));
        assert!(!Carried::reaches(at(50, 700, 100, 40), dock.area));
    }
}
