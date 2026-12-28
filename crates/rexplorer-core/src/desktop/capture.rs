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

use crate::desktop::surface::{self, ScreenRect};
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};

/// Pictures are kept at half size: they only ever show through frosted glass.
pub(super) const REDUCTION: i32 = 2;

/// How many pictures may still show the former place after a move.
const LATE_PICTURES: usize = 4;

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
    /// Cuts out the part covering `rect`, or `None` when they do not overlap. Past the edges, the
    /// picture goes on with its last pixels, so that the cut always keeps the shape of `rect`.
    #[must_use]
    pub fn crop(&self, rect: ScreenRect) -> Option<Self> {
        if rect == self.area {
            return Some(self.clone());
        }
        let (width, height) = (
            i32::try_from(self.width).ok()?,
            i32::try_from(self.height).ok()?,
        );
        let x0 = (rect.x - self.area.x) / REDUCTION;
        let y0 = (rect.y - self.area.y) / REDUCTION;
        let x1 = (rect.x + rect.width - self.area.x) / REDUCTION;
        let y1 = (rect.y + rect.height - self.area.y) / REDUCTION;
        let (left, right) = (x0.clamp(0, width), x1.clamp(0, width));
        if right <= left || y1.min(height) <= y0.max(0) {
            return None;
        }
        let index = |value: i32| usize::try_from(value).unwrap_or_default();
        let mut rgba = Vec::with_capacity(index(x1 - x0) * index(y1 - y0) * 4);
        for row in y0..y1 {
            let start = index(row.clamp(0, height - 1)) * index(width) * 4;
            let line = &self.rgba[start..start + index(width) * 4];
            let part = &line[index(left) * 4..index(right) * 4];
            for _ in x0..left {
                rgba.extend_from_slice(&part[..4]);
            }
            rgba.extend_from_slice(part);
            for _ in right..x1 {
                rgba.extend_from_slice(&part[part.len() - 4..]);
            }
        }
        Some(Self {
            area: rect,
            width: u32::try_from(x1 - x0).ok()?,
            height: u32::try_from(y1 - y0).ok()?,
            rgba: rgba.into(),
        })
    }

    /// Whether nothing shows at all. Windows gives such pictures by mistake at times.
    #[must_use]
    pub fn is_black(&self) -> bool {
        self.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[..3] == [0, 0, 0])
    }

    /// The same picture blurred, on far fewer pixels: details smaller than `block` of them are gone.
    #[must_use]
    pub fn softened(&self, block: usize) -> Self {
        let step = block.max(1);
        let size = |value: u32| usize::try_from(value).unwrap_or_default();
        let (width, height) = (size(self.width), size(self.height));
        let (columns, rows) = (width.div_ceil(step), height.div_ceil(step));
        let mut blocks = vec![[0_u32; 4]; columns * rows];
        for (y, line) in self.rgba.chunks_exact(width.max(1) * 4).enumerate() {
            for (x, pixel) in line.as_chunks::<4>().0.iter().enumerate() {
                let block = &mut blocks[y / step * columns + x / step];
                for channel in 0..3 {
                    block[channel] += u32::from(pixel[channel]);
                }
                block[3] += 1;
            }
        }
        // Each block then melts into its neighbors.
        let mut rgba = Vec::with_capacity(blocks.len() * 4);
        for row in 0..rows {
            for column in 0..columns {
                let mut sum = [0_u32; 4];
                for y in row.saturating_sub(1)..(row + 2).min(rows) {
                    for x in column.saturating_sub(1)..(column + 2).min(columns) {
                        for (total, value) in sum.iter_mut().zip(blocks[y * columns + x]) {
                            *total += value;
                        }
                    }
                }
                let mean =
                    |channel: usize| u8::try_from(sum[channel] / sum[3].max(1)).unwrap_or(u8::MAX);
                rgba.extend_from_slice(&[mean(0), mean(1), mean(2), 255]);
            }
        }
        Self {
            area: self.area,
            width: u32::try_from(columns).unwrap_or_default(),
            height: u32::try_from(rows).unwrap_or_default(),
            rgba: rgba.into(),
        }
    }
}

/// Pixels handed over by Windows: width, height, bytes per row, BGRX.
type RawPicture = (usize, usize, usize, Vec<u8>);

thread_local! {
    /// Windows answers through a callback, on the calling thread, before `MagSetWindowSource`
    /// returns.
    static RECEIVED: RefCell<Option<RawPicture>> = const { RefCell::new(None) };
}

/// Sees through chosen windows. Stays on the thread that created it: Windows gives pictures to one
/// thread only.
#[derive(Debug)]
pub struct Mirror {
    /// One for the bar and one for the dock, that stay on their places. A popup borrows one: Windows
    /// takes some 70 MB for each when it opens.
    lenses: [Lens; 2],
    hidden: Vec<HWND>,
    uses: u64,
}

#[derive(Debug)]
struct Lens {
    host: HWND,
    glass: HWND,
    area: ScreenRect,
    /// Other windows are left out than in its last picture.
    is_outdated: bool,
    last: Vec<u8>,
    used: u64,
}

impl Mirror {
    /// Prepares pictures of the screen without the `hidden` windows.
    ///
    /// # Errors
    /// Returns [`CoreError::Win32`] when Windows refuses the lenses.
    pub fn new(hidden: &[WindowHandle]) -> Result<Self> {
        // SAFETY: Balanced by `MagUninitialize` on drop, or right below on failure.
        unsafe { MagInitialize() }
            .ok()
            .map_err(|err| CoreError::from_windows("MagInitialize", &err))?;
        let lenses = Lens::new().and_then(|first| Ok([first, Lens::new()?]));
        let lenses = lenses.inspect_err(|_| {
            // SAFETY: Balances the call above.
            let _ = unsafe { MagUninitialize() };
        })?;
        let mut mirror = Self {
            lenses,
            hidden: Vec::new(),
            uses: 0,
        };
        mirror.hide(hidden);
        Ok(mirror)
    }

    /// Replaces the windows left out of the pictures.
    pub fn hide(&mut self, windows: &[WindowHandle]) {
        self.hidden = windows.iter().map(|window| window.as_hwnd()).collect();
        for lens in &mut self.lenses {
            lens.is_outdated = true;
        }
    }

    /// What `area` of the screen shows right now. Waits for the screen: up to one frame or two.
    pub fn look(&mut self, area: ScreenRect) -> Option<ScreenImage> {
        self.uses += 1;
        // Otherwise the one that was left alone for the longest time.
        let lens = self
            .lenses
            .iter_mut()
            .max_by_key(|lens| (lens.area == area, u64::MAX - lens.used))?;
        lens.used = self.uses;
        lens.look(area, &mut self.hidden)
    }
}

impl Lens {
    fn new() -> Result<Self> {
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
        .map_err(|err| CoreError::from_windows("CreateWindowEx(glass host)", &err))?;
        let mut lens = Self {
            host,
            glass: HWND::default(),
            area: ScreenRect::default(),
            is_outdated: false,
            last: Vec::new(),
            used: 0,
        };
        // SAFETY: Child of the window above, destroyed with it.
        lens.glass = unsafe {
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
        unsafe { MagSetImageScalingCallback(lens.glass, Some(receive)) }
            .ok()
            .map_err(|err| CoreError::from_windows("MagSetImageScalingCallback", &err))?;
        Ok(lens)
    }

    fn look(&mut self, area: ScreenRect, hidden: &mut [HWND]) -> Option<ScreenImage> {
        answer_messages();
        let has_moved = self.area != area;
        if (self.area.width, self.area.height) != (area.width, area.height) {
            // The lens magnifies unless it is as large as its source.
            for window in [self.host, self.glass] {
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
        }
        self.area = area;
        let mut picture = self.take_picture(hidden)?;
        // Right after a change, Windows may still give the former picture.
        let late = match (has_moved, std::mem::take(&mut self.is_outdated)) {
            (true, _) => LATE_PICTURES,
            (false, true) => 1,
            (false, false) => 0,
        };
        for _ in 0..late {
            surface::wait_for_frame();
            answer_messages();
            picture = self.take_picture(hidden)?;
            if picture.3 != self.last {
                break;
            }
        }
        let (width, height, stride, pixels) = picture;
        let image = reduce(area, width, height, stride, &pixels);
        self.last = pixels;
        image
    }

    fn take_picture(&self, hidden: &mut [HWND]) -> Option<RawPicture> {
        let area = self.area;
        let source = RECT {
            left: area.x,
            top: area.y,
            right: area.x + area.width,
            bottom: area.y + area.height,
        };
        RECEIVED.take();
        // Windows forgets the windows that were not on screen when it got the list, so it needs the
        // list again before each picture. This takes a few microseconds.
        // SAFETY: The pointer and the count describe the same list, copied by the call. The second
        // call runs `receive` on this thread before returning.
        unsafe {
            // Better no picture than the panel inside its own glass.
            MagSetWindowFilterList(
                self.glass,
                MW_FILTERMODE_EXCLUDE,
                i32::try_from(hidden.len()).unwrap_or_default(),
                hidden.as_mut_ptr(),
            )
            .ok()
            .ok()?;
            MagSetWindowSource(self.glass, source).ok().ok()?;
        }
        RECEIVED.take()
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        // SAFETY: Window owned by this value, on the same thread.
        let _ = unsafe { DestroyWindow(self.host) };
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        // SAFETY: Initialized by `new`, on the same thread.
        let _ = unsafe { MagUninitialize() };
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
pub(super) fn reduce(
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

        // Half out of the screen: the red goes on.
        let outside = ScreenRect {
            width: 4,
            height: 4,
            ..right
        };
        let cut = image.crop(outside).unwrap();
        assert_eq!((cut.width, cut.height), (2, 2));
        assert_eq!(*cut.rgba, [80, 0, 0, 255].repeat(4));
        assert!(image.crop(ScreenRect { x: 900, ..area }).is_none());

        assert!(!image.is_black());
        assert!(
            reduce(area, 4, 2, 16, &[0; 32]).is_some_and(|image| image.is_black()),
            "opaque black"
        );

        let soft = image.softened(16);
        assert_eq!((soft.width, soft.height), (1, 1));
        assert_eq!(*soft.rgba, [40, 0, 75, 255]);
    }
}
