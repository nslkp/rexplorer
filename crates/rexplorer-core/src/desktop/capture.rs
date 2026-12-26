//! Live pictures of what lies behind the shell, which the glass bends and blurs.
//!
//! They come from the Magnification API, able to leave chosen windows out. Hiding the shell from
//! every capture instead would also remove it from the user's own screenshots.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::HRGN;
use windows::Win32::UI::Magnification::{
    MAGIMAGEHEADER, MW_FILTERMODE_EXCLUDE, MagInitialize, MagSetImageScalingCallback,
    MagSetWindowFilterList, MagSetWindowSource, MagUninitialize, WC_MAGNIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, WINDOW_EX_STYLE, WS_CHILD, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, w};

use crate::desktop::surface::ScreenRect;
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};

/// Pictures are kept at half size: they only ever show through frosted glass.
const REDUCTION: i32 = 2;

/// Part of the screen, at reduced size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenImage {
    /// Pixels of the screen it covers.
    pub area: ScreenRect,
    pub width: u32,
    pub height: u32,
    /// Opaque RGBA, first row on top.
    pub rgba: Arc<[u8]>,
}

impl ScreenImage {
    /// Cuts out the part covering `rect`, or `None` when they do not overlap.
    #[must_use]
    pub fn crop(&self, rect: ScreenRect) -> Option<Self> {
        if rect == self.area {
            return Some(self.clone());
        }
        let (width, height) = (
            i32::try_from(self.width).ok()?,
            i32::try_from(self.height).ok()?,
        );
        let x0 = ((rect.x - self.area.x) / REDUCTION).clamp(0, width);
        let y0 = ((rect.y - self.area.y) / REDUCTION).clamp(0, height);
        let x1 = ((rect.x + rect.width - self.area.x) / REDUCTION).clamp(0, width);
        let y1 = ((rect.y + rect.height - self.area.y) / REDUCTION).clamp(0, height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let index = |value: i32| usize::try_from(value).unwrap_or_default();
        let mut rgba = Vec::with_capacity(index(x1 - x0) * index(y1 - y0) * 4);
        for line in self
            .rgba
            .chunks_exact(index(width) * 4)
            .take(index(y1))
            .skip(index(y0))
        {
            rgba.extend_from_slice(&line[index(x0) * 4..index(x1) * 4]);
        }
        Some(Self {
            area: rect,
            width: u32::try_from(x1 - x0).ok()?,
            height: u32::try_from(y1 - y0).ok()?,
            rgba: rgba.into(),
        })
    }
}

/// Pixels handed over by Windows: width, height, bytes per row, BGRX.
type RawPicture = (usize, usize, usize, Vec<u8>);

thread_local! {
    /// Windows answers through a callback, on the calling thread, before `MagSetWindowSource`
    /// returns.
    static RECEIVED: RefCell<Option<RawPicture>> = const { RefCell::new(None) };
}

/// Sees through chosen windows. Stays on the thread that created it.
#[derive(Debug)]
pub struct Mirror {
    host: HWND,
    lens: HWND,
    size: (i32, i32),
    hidden: Vec<HWND>,
}

impl Mirror {
    /// Prepares pictures of the screen without the `hidden` windows.
    ///
    /// # Errors
    /// Returns [`CoreError::Win32`] when Windows refuses the lens.
    pub fn new(hidden: &[WindowHandle]) -> Result<Self> {
        // SAFETY: Balanced by `MagUninitialize` on drop, or right below on failure.
        unsafe { MagInitialize() }
            .ok()
            .map_err(|err| CoreError::from_windows("MagInitialize", &err))?;
        // SAFETY: System classes, no pointer kept. The host is never shown.
        let host = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                w!("Static"),
                w!("Rexplorer glass"),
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
        .map_err(|err| {
            // SAFETY: Balances the call above.
            let _ = unsafe { MagUninitialize() };
            CoreError::from_windows("CreateWindowEx(glass host)", &err)
        })?;
        let mut mirror = Self {
            host,
            lens: HWND::default(),
            size: (1, 1),
            hidden: Vec::new(),
        };
        // SAFETY: Child of the window above, destroyed with it.
        mirror.lens = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WC_MAGNIFIER,
                w!(""),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                1,
                1,
                Some(host),
                None,
                None,
                None,
            )
        }
        .map_err(|err| CoreError::from_windows("CreateWindowEx(lens)", &err))?;
        // SAFETY: `receive` is a static function of the expected signature.
        unsafe { MagSetImageScalingCallback(mirror.lens, Some(receive)) }
            .ok()
            .map_err(|err| CoreError::from_windows("MagSetImageScalingCallback", &err))?;
        mirror.hide(hidden);
        mirror.apply_hidden()?;
        Ok(mirror)
    }

    /// Replaces the windows left out of the pictures.
    pub fn hide(&mut self, windows: &[WindowHandle]) {
        self.hidden = windows.iter().map(|window| window.as_hwnd()).collect();
    }

    /// Windows forgets the windows that were not on screen when it got the list, so it needs the
    /// list again before each picture. This takes a few microseconds.
    fn apply_hidden(&mut self) -> Result<()> {
        // SAFETY: The pointer and the count describe the same list, copied by the call.
        unsafe {
            MagSetWindowFilterList(
                self.lens,
                MW_FILTERMODE_EXCLUDE,
                i32::try_from(self.hidden.len()).unwrap_or_default(),
                self.hidden.as_mut_ptr(),
            )
        }
        .ok()
        .map_err(|err| CoreError::from_windows("MagSetWindowFilterList", &err))
    }

    /// What `area` of the screen shows right now. Waits for the screen: up to one frame or two.
    pub fn look(&mut self, area: ScreenRect) -> Option<ScreenImage> {
        answer_messages();
        if self.size != (area.width, area.height) {
            // The lens magnifies unless it is as large as its source.
            for window in [self.host, self.lens] {
                // SAFETY: Resizes windows owned by this thread.
                unsafe {
                    SetWindowPos(
                        window,
                        None,
                        0,
                        0,
                        area.width,
                        area.height,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
                    )
                }
                .ok()?;
            }
            self.size = (area.width, area.height);
        }
        // Better no picture than the panel inside its own glass.
        self.apply_hidden().ok()?;
        RECEIVED.take();
        let source = RECT {
            left: area.x,
            top: area.y,
            right: area.x + area.width,
            bottom: area.y + area.height,
        };
        // SAFETY: Calls `receive` on this thread before returning.
        if !unsafe { MagSetWindowSource(self.lens, source) }.as_bool() {
            return None;
        }
        let (width, height, stride, pixels) = RECEIVED.take()?;
        reduce(area, width, height, stride, &pixels)
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        // SAFETY: Window and initialization owned by this value, on the same thread.
        unsafe {
            let _ = DestroyWindow(self.host);
            let _ = MagUninitialize();
        }
    }
}

/// Answers what Windows sends to the hidden host, so that it never counts as frozen.
fn answer_messages() {
    let mut message = MSG::default();
    // SAFETY: `message` is a valid out-pointer; only messages of this thread are handled.
    unsafe {
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&raw const message);
        }
    }
}

unsafe extern "system" fn receive(
    _lens: HWND,
    source: *mut c_void,
    header: MAGIMAGEHEADER,
    _destination: *mut c_void,
    _destination_header: MAGIMAGEHEADER,
    _unclipped: RECT,
    _clipped: RECT,
    _dirty: HRGN,
) -> BOOL {
    let size = |value: u32| usize::try_from(value).unwrap_or_default();
    let (width, height, stride) = (size(header.width), size(header.height), size(header.stride));
    if source.is_null() || stride < width * 4 {
        return BOOL(0);
    }
    // SAFETY: Windows describes a buffer of `height` rows of `stride` bytes at this offset, valid
    // during the call.
    let pixels = unsafe {
        std::slice::from_raw_parts(
            source.cast::<u8>().add(size(header.offset)),
            stride * height,
        )
    }
    .to_vec();
    RECEIVED.set(Some((width, height, stride, pixels)));
    BOOL(1)
}

/// Averages blocks of 2 by 2 pixels, and turns BGRX into opaque RGBA.
fn reduce(
    area: ScreenRect,
    width: usize,
    height: usize,
    stride: usize,
    pixels: &[u8],
) -> Option<ScreenImage> {
    let (columns, rows) = (width / 2, height / 2);
    if columns == 0 || rows == 0 {
        return None;
    }
    let mut rgba = Vec::with_capacity(columns * rows * 4);
    for lines in pixels.chunks_exact(stride * 2).take(rows) {
        let (top, bottom) = lines.split_at(stride);
        let blocks = top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0);
        for (a, b) in blocks.take(columns) {
            let mean = |c: usize| {
                let sum = u16::from(a[c]) + u16::from(a[c + 4]) + u16::from(b[c]);
                u8::try_from((sum + u16::from(b[c + 4])) / 4).unwrap_or(u8::MAX)
            };
            rgba.extend_from_slice(&[mean(2), mean(1), mean(0), 255]);
        }
    }
    Some(ScreenImage {
        area,
        width: u32::try_from(columns).ok()?,
        height: u32::try_from(rows).ok()?,
        rgba: rgba.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_reduced_then_cut() {
        let area = ScreenRect {
            x: 10,
            y: 20,
            width: 4,
            height: 2,
        };
        // One blue block, one red block, as BGRX.
        let row = [[200, 0, 0, 0], [100, 0, 0, 0], [0, 0, 80, 0], [0, 0, 80, 0]].concat();
        let image = reduce(area, 4, 2, 16, &[row.clone(), row].concat()).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(*image.rgba, [0, 0, 150, 255, 80, 0, 0, 255]);

        let right = ScreenRect {
            x: 12,
            width: 2,
            ..area
        };
        assert_eq!(*image.crop(right).unwrap().rgba, [80, 0, 0, 255]);
    }
}
