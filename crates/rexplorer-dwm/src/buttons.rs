//! Caption buttons: colored dots whose symbol appears under the pointer, gray in the background.
//!
//! `udwm.dll` cuts every part of a window frame out of one large picture, the sheet of the theme,
//! and draws a whole group of parts from a single sheet. Our dots are therefore added below the
//! original drawings, which keep their place.

use std::ffi::c_void;
use std::mem::{ManuallyDrop, transmute};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource,
};
use windows::core::Interface;

/// Diameter of a dot at 96 dpi.
const DIAMETER: f32 = 14.0;
/// Width of a button at 96 dpi, which leaves 8 pixels between two dots.
const PITCH: u32 = 22;
/// Space between the close button and the edge of the window.
const MARGIN: u32 = 6;
/// Narrowest button of an ordinary window. Those of the small tool windows, already close
/// together, are left as they are.
const ORDINARY: u32 = 30;
/// Samples per pixel, in each direction.
const SAMPLES: u16 = 4;

/// In the background: light enough for a dark glass, with a dark edge for a light one.
const GRAY: Paint = Paint([198.0, 198.0, 202.0], 0.85);
const GRAY_EDGE: Paint = Paint([105.0, 105.0, 110.0], 0.75);
const SYMBOL: Paint = Paint([0.0, 0.0, 0.0], 0.55);
/// How dark a dot gets when pressed, and along its edge.
const PRESSED: f32 = 0.78;
const RIM: f32 = 0.88;

/// Free space around each dot, so that its neighbors never show.
const GAP: u32 = 2;
/// Side of the empty picture used as a background.
const EMPTY_SIDE: u32 = 8;
/// No theme comes close to this size.
const MAX_SIDE: u32 = 8192;

/// Fields of a `CBitmapSource`, checked by the service in the version of Windows in use.
const SURFACE: usize = 0x10;
const WIDTH: usize = 0x18;
const HEIGHT: usize = 0x1C;
const BITMAP: usize = 0x60;

type Picture = *mut c_void;

/// `CBitmapSource::Create(width, height, final width, final height, pixels, out)`.
type FromPixels = unsafe extern "system" fn(u32, u32, u32, u32, *const u8, *mut Picture) -> i32;
/// `CBitmapSource::Create(sheet, part, margins, out)`.
type FromSheet =
    unsafe extern "system" fn(Picture, *const RECT, *const c_void, *mut Picture) -> i32;
/// `CBitmapSource::Update(bitmap)`.
type Replace = unsafe extern "system" fn(Picture, *mut c_void) -> i32;

/// What the buttons need from `udwm.dll`.
#[derive(Clone, Copy, Default)]
pub struct Tools {
    pub from_pixels: usize,
    pub from_sheet: usize,
    pub replace: usize,
    /// Address of the variable that points to the sheet of the theme.
    pub sheet: usize,
}

/// The start of a `CBitmapSourceArray`, which is all that Windows reads to copy one.
#[repr(C)]
pub struct Pictures {
    items: *const Picture,
    unused: [usize; 2],
    count: u32,
}

impl Pictures {
    /// First picture of a list made by Windows, or null.
    ///
    /// # Safety
    /// `list` must be null or a valid `CBitmapSourceArray`.
    unsafe fn first(list: *const Self) -> Picture {
        // SAFETY: The caller vouches for the list.
        unsafe {
            match list.as_ref() {
                Some(list) if list.count > 0 => *list.items,
                _ => std::ptr::null_mut(),
            }
        }
    }
}

/// # Safety
/// `picture` must be a `CBitmapSource`, and `offset` one of its fields, of type `T`.
unsafe fn field<T: Copy>(picture: Picture, offset: usize) -> T {
    // SAFETY: Guaranteed by the caller.
    unsafe { picture.byte_add(offset).cast::<T>().read() }
}

/// Red, green, blue up to 255, then opacity up to 1.
#[derive(Clone, Copy)]
struct Paint([f32; 3], f32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Close,
    Minimize,
    Maximize,
}

impl Kind {
    /// `code` is the part of the window the button stands for, as in `WM_NCHITTEST`.
    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            8 => Some(Self::Minimize),
            9 => Some(Self::Maximize),
            20 => Some(Self::Close),
            _ => None,
        }
    }

    const fn paint(self) -> Paint {
        match self {
            Self::Close => Paint([255.0, 95.0, 87.0], 1.0),
            Self::Minimize => Paint([254.0, 188.0, 46.0], 1.0),
            Self::Maximize => Paint([40.0, 200.0, 64.0], 1.0),
        }
    }
}

/// Look of a button in one of its states.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    Hovered,
    Pressed,
    Faded,
}

const KINDS: [Kind; 3] = [Kind::Close, Kind::Minimize, Kind::Maximize];
const LOOKS: [Look; 4] = [Look::Plain, Look::Hovered, Look::Pressed, Look::Faded];
/// Zooms of the screen that Windows has buttons for, in percent.
const SCALES: [u16; 4] = [100, 125, 150, 200];

/// The four states of a button, in the order of Windows: normal, hovered, pressed, disabled.
type States = [usize; 4];

struct Dot {
    kind: Kind,
    look: Look,
    scale: u16,
    picture: usize,
}

/// A sheet that holds our dots. Its parts belong to `dwm.exe` and stay there when the DLL leaves,
/// since buttons may still show them: a few kilobytes.
struct Sheet {
    address: usize,
    /// Height once the dots are added, which tells it from a new one at the same address.
    height: u32,
    empty: usize,
    dots: Vec<Dot>,
}

/// `Err` holds the address of a sheet that could not be used.
static SHEET: Mutex<Option<Result<Sheet, usize>>> = Mutex::new(None);

/// Calls `give` with the backgrounds and the symbols to show on a button, given those that Windows
/// chose. Returns `None` when they must be kept.
///
/// # Safety
/// `tools` must hold the right addresses, the lists must be valid, and this must run on the thread
/// that draws the windows.
pub unsafe fn with_pictures<T>(
    tools: Tools,
    kind: Kind,
    backgrounds: *const Pictures,
    symbols: *const Pictures,
    active: bool,
    give: impl FnOnce(*const Pictures, *const Pictures) -> T,
) -> Option<T> {
    // SAFETY: Guaranteed by the caller.
    let (address, background, symbol) = unsafe {
        (
            *(tools.sheet as *const Picture),
            Pictures::first(backgrounds),
            Pictures::first(symbols),
        )
    };
    if address.is_null() || background.is_null() || symbol.is_null() {
        return None;
    }
    // SAFETY: These are `CBitmapSource` objects.
    let (same_sheet, height, symbol_height) = unsafe {
        (
            field::<usize>(address, SURFACE) == field::<usize>(background, SURFACE),
            field::<u32>(address, HEIGHT),
            field::<u32>(symbol, HEIGHT),
        )
    };
    if !same_sheet {
        return None;
    }

    let (empty, dots) = {
        let mut known = SHEET.lock().unwrap_or_else(PoisonError::into_inner);
        let current = match &*known {
            Some(Ok(sheet)) => sheet.address == address as usize && sheet.height == height,
            Some(Err(refused)) => *refused == address as usize,
            None => false,
        };
        if !current {
            // SAFETY: Guaranteed by the caller.
            let sheet = unsafe { extend(tools, address) };
            *known = Some(sheet.ok_or(address as usize));
        }
        let Some(Ok(sheet)) = &*known else {
            return None;
        };
        let normal = if active { Look::Plain } else { Look::Faded };
        let scale = scale(symbol_height);
        let mut dots: States = [0; 4];
        let looks = [normal, Look::Hovered, Look::Pressed, Look::Faded];
        for (place, look) in dots.iter_mut().zip(looks) {
            *place = sheet
                .dots
                .iter()
                .find(|dot| dot.kind == kind && dot.look == look && dot.scale == scale)?
                .picture;
        }
        ([sheet.empty; 4], dots)
    };
    Some(give(&list(&empty), &list(&dots)))
}

const fn list(states: &States) -> Pictures {
    Pictures {
        items: states.as_ptr().cast(),
        unused: [0; 2],
        count: 4,
    }
}

/// Adds the dots below the drawings of the theme, then cuts out each of them.
///
/// # Safety
/// Same as [`with_pictures`], `address` being the sheet.
unsafe fn extend(tools: Tools, address: Picture) -> Option<Sheet> {
    // SAFETY: Guaranteed by the caller.
    let (width, height, bitmap) = unsafe {
        (
            field::<u32>(address, WIDTH),
            field::<u32>(address, HEIGHT),
            field::<*mut c_void>(address, BITMAP),
        )
    };
    if bitmap.is_null() || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    // SAFETY: The sheet keeps its bitmap alive; this reference is not released here.
    let source = ManuallyDrop::new(unsafe { IWICBitmapSource::from_raw(bitmap) });
    let mut pixels = read(&source, width, height)?;

    let mut shelf = Shelf::new(width, height);
    let empty = shelf.place(EMPTY_SIDE)?;
    let mut drawn = Vec::with_capacity(KINDS.len() * LOOKS.len() * SCALES.len());
    for scale in SCALES {
        for kind in KINDS {
            for look in LOOKS {
                let (side, dot) = draw(kind, look, f32::from(scale) / 100.0);
                drawn.push((kind, look, scale, shelf.place(side.into())?, dot));
            }
        }
    }
    let new_height = shelf.bottom + GAP;
    let row = usize::try_from(width).ok()? * 4;
    pixels.resize(row * usize::try_from(new_height).ok()?, 0);
    for (_, _, _, area, dot) in &drawn {
        copy(&mut pixels, row, area, dot)?;
    }

    // SAFETY: `pixels` holds `new_height` rows of `width` pixels, copied by the first call. The
    // second one takes its own reference to the bitmap, and leaves the sheet where it was.
    unsafe {
        let from_pixels = transmute::<usize, FromPixels>(tools.from_pixels);
        let replace = transmute::<usize, Replace>(tools.replace);
        let mut extended = std::ptr::null_mut();
        let result = from_pixels(
            width,
            new_height,
            width,
            new_height,
            pixels.as_ptr(),
            &raw mut extended,
        );
        if result < 0 || extended.is_null() || replace(address, field(extended, BITMAP)) < 0 {
            return None;
        }
    }

    // SAFETY: Guaranteed by the caller, and every area lies in the sheet.
    unsafe {
        let mut dots = Vec::with_capacity(drawn.len());
        for (kind, look, scale, area, _) in &drawn {
            dots.push(Dot {
                kind: *kind,
                look: *look,
                scale: *scale,
                picture: cut(tools, address, area)?,
            });
        }
        Some(Sheet {
            address: address as usize,
            height: new_height,
            empty: cut(tools, address, &empty)?,
            dots,
        })
    }
}

/// Copies the pixels of the theme, with colors multiplied by the opacity.
fn read(source: &IWICBitmapSource, width: u32, height: u32) -> Option<Vec<u8>> {
    let mut size = (0, 0);
    // SAFETY: Both sizes are valid out-pointers.
    unsafe { source.GetSize(&raw mut size.0, &raw mut size.1) }.ok()?;
    // SAFETY: No condition.
    let format = unsafe { source.GetPixelFormat() }.ok()?;
    let straight = format == GUID_WICPixelFormat32bppBGRA;
    if size != (width, height) || !(straight || format == GUID_WICPixelFormat32bppPBGRA) {
        return None;
    }
    let row = width * 4;
    let mut pixels = vec![0; usize::try_from(row).ok()? * usize::try_from(height).ok()?];
    // SAFETY: `pixels` holds `height` rows of `row` bytes.
    unsafe { source.CopyPixels(std::ptr::null(), row, &mut pixels) }.ok()?;
    if straight {
        for [blue, green, red, opacity] in pixels.as_chunks_mut::<4>().0 {
            for part in [blue, green, red] {
                let value = (u16::from(*part) * u16::from(*opacity) + 127) / 255;
                *part = u8::try_from(value).unwrap_or(u8::MAX);
            }
        }
    }
    Some(pixels)
}

/// Finds room for squares below a sheet, row after row.
struct Shelf {
    width: u32,
    left: u32,
    top: u32,
    bottom: u32,
}

impl Shelf {
    const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            left: GAP,
            top: height + GAP,
            bottom: height + GAP,
        }
    }

    fn place(&mut self, side: u32) -> Option<RECT> {
        if self.left + side + GAP > self.width {
            self.left = GAP;
            self.top = self.bottom + GAP;
        }
        if self.left + side + GAP > self.width {
            return None;
        }
        let (left, top) = (self.left, self.top);
        self.left += side + GAP;
        self.bottom = self.bottom.max(top + side);
        let at = |value: u32| i32::try_from(value).ok();
        Some(RECT {
            left: at(left)?,
            top: at(top)?,
            right: at(left + side)?,
            bottom: at(top + side)?,
        })
    }
}

/// Copies a dot to its place.
fn copy(pixels: &mut [u8], row: usize, area: &RECT, dot: &[u8]) -> Option<()> {
    let left = usize::try_from(area.left).ok()? * 4;
    let top = usize::try_from(area.top).ok()?;
    let len = usize::try_from(area.right - area.left).ok()? * 4;
    for (index, line) in dot.chunks_exact(len).enumerate() {
        let start = (top + index) * row + left;
        pixels.get_mut(start..start + len)?.copy_from_slice(line);
    }
    Some(())
}

unsafe fn cut(tools: Tools, sheet: Picture, area: &RECT) -> Option<usize> {
    let mut picture = std::ptr::null_mut();
    // SAFETY: Guaranteed by `extend`. Margins are optional.
    let result = unsafe {
        let from_sheet = transmute::<usize, FromSheet>(tools.from_sheet);
        from_sheet(sheet, area, std::ptr::null(), &raw mut picture)
    };
    (result >= 0 && !picture.is_null()).then_some(picture as usize)
}

/// New width of a button and space to leave on the right of the last one, given the `width` that
/// Windows chose. Returns `None` when the button must stay as it is.
pub fn tighten(width: i32, dpi: u32) -> Option<(i32, i32)> {
    if !(96..=960).contains(&dpi) {
        return None;
    }
    let at = |pixels: u32| i32::try_from((pixels * dpi + 48) / 96).ok();
    (width >= at(ORDINARY)?).then_some((at(PITCH)?, at(MARGIN)?))
}

/// Zoom of the screen in percent, told by the height of the symbol Windows would have used.
const fn scale(symbol_height: u32) -> u16 {
    match symbol_height {
        0..=13 => 100,
        14..=16 => 125,
        17..=18 => 150,
        _ => 200,
    }
}

/// Draws a dot. Returns the side of the picture and its pixels: blue, green, red, opacity, with
/// colors multiplied by the opacity.
fn draw(kind: Kind, look: Look, scale: f32) -> (u16, Vec<u8>) {
    // One spare pixel on each side.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let side = (DIAMETER * scale).round() as u16 + 2;
    let center = f32::from(side) / 2.0;
    let mut pixels = Vec::with_capacity(usize::from(side) * usize::from(side) * 4);
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0.0_f32; 4];
            for step in 0..SAMPLES * SAMPLES {
                let at = |pixel: u16, step: u16| {
                    (f32::from(pixel) + (f32::from(step) + 0.5) / f32::from(SAMPLES) - center)
                        / scale
                };
                let color = color_at(kind, look, at(x, step % SAMPLES), at(y, step / SAMPLES));
                for (sum, part) in sum.iter_mut().zip(color) {
                    *sum += part;
                }
            }
            for part in sum {
                let value = part / f32::from(SAMPLES * SAMPLES);
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                pixels.push(value.round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    (side, pixels)
}

/// Color at a point measured from the center, in pixels at 96 dpi.
fn color_at(kind: Kind, look: Look, x: f32, y: f32) -> [f32; 4] {
    let radius = DIAMETER / 2.0;
    let from_center = x.hypot(y);
    if from_center > radius {
        return [0.0; 4];
    }
    let (Paint(mut color, mut opacity), symbol) = match look {
        Look::Plain => (kind.paint(), false),
        Look::Hovered | Look::Pressed => (kind.paint(), true),
        Look::Faded if from_center > radius - 1.0 => return blend(GRAY_EDGE),
        Look::Faded => return blend(GRAY),
    };
    if matches!(look, Look::Pressed) {
        color = color.map(|part| part * PRESSED);
    }
    if from_center > radius - 0.8 {
        color = color.map(|part| part * RIM);
    }
    if symbol && on_symbol(kind, x, y) {
        let Paint(ink, strength) = SYMBOL;
        for (part, ink) in color.iter_mut().zip(ink) {
            *part += (ink - *part) * strength;
        }
        opacity += (1.0 - opacity) * strength;
    }
    blend(Paint(color, opacity))
}

/// Blue, green, red multiplied by the opacity, then the opacity, all up to 255.
fn blend(Paint(color, opacity): Paint) -> [f32; 4] {
    let [red, green, blue] = color.map(|part| part * opacity);
    [blue, green, red, opacity * 255.0]
}

fn on_symbol(kind: Kind, x: f32, y: f32) -> bool {
    const REACH: f32 = 3.4;
    const HALF_WIDTH: f32 = 0.7;

    let bar = |along: f32, across: f32| along.abs() <= REACH && across.abs() <= HALF_WIDTH;
    match kind {
        Kind::Minimize => bar(x, y),
        Kind::Maximize => bar(x, y) || bar(y, x),
        Kind::Close => {
            let turn = std::f32::consts::FRAC_1_SQRT_2;
            let (along, across) = ((x + y) * turn, (x - y) * turn);
            bar(along, across) || bar(across, along)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(picture: &(u16, Vec<u8>), x: u16, y: u16) -> [u8; 4] {
        let at = (usize::from(y) * usize::from(picture.0) + usize::from(x)) * 4;
        picture.1[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn dots_are_round_and_show_their_symbol_under_the_pointer() {
        for zoom in [1.0, 1.25, 1.5, 2.0] {
            let plain = draw(Kind::Close, Look::Plain, zoom);
            let hovered = draw(Kind::Close, Look::Hovered, zoom);
            let middle = plain.0 / 2;
            assert_eq!(plain.1.len(), usize::from(plain.0).pow(2) * 4);
            assert_eq!(pixel(&plain, 0, 0), [0; 4]);
            assert_eq!(pixel(&plain, middle, middle), [87, 95, 255, 255]);
            assert!(pixel(&hovered, middle, middle)[2] < 200);
        }
    }

    #[test]
    fn colors_never_exceed_their_opacity() {
        for look in [Look::Plain, Look::Hovered, Look::Pressed, Look::Faded] {
            let (_, pixels) = draw(Kind::Maximize, look, 1.25);
            for pixel in pixels.as_chunks::<4>().0 {
                assert!(pixel[..3].iter().all(|part| *part <= pixel[3]));
            }
        }
    }

    #[test]
    fn buttons_come_closer_at_every_zoom() {
        assert_eq!(tighten(46, 96), Some((22, 6)));
        assert_eq!(tighten(92, 192), Some((44, 12)));
        // A lone close button, a tool window, an absent button, a senseless zoom.
        assert_eq!(tighten(34, 96), Some((22, 6)));
        assert_eq!(tighten(20, 96), None);
        assert_eq!(tighten(0, 96), None);
        assert_eq!(tighten(46, 0), None);
    }

    #[test]
    fn the_help_button_is_left_alone() {
        assert!(Kind::from_code(21).is_none());
        assert!(Kind::from_code(20) == Some(Kind::Close));
    }

    /// Stand-ins for the functions of `udwm.dll`, on objects with the same fields.
    mod windows_side {
        use super::super::*;
        use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        };

        #[repr(C)]
        pub struct FakeBitmapSource {
            head: [usize; 2],
            pub surface: usize,
            pub width: u32,
            pub height: u32,
            middle: [u32; 12],
            pub part: RECT,
            pub bitmap: *mut c_void,
        }

        pub fn picture(width: u32, height: u32, pixels: &[u8]) -> *mut FakeBitmapSource {
            // SAFETY: Usual creation of the imaging factory, then a copy of `pixels`.
            let bitmap = unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let factory: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
                let format = &GUID_WICPixelFormat32bppPBGRA;
                factory
                    .CreateBitmapFromMemory(width, height, format, width * 4, pixels)
                    .unwrap()
            };
            Box::into_raw(Box::new(FakeBitmapSource {
                head: [0; 2],
                surface: 7,
                width,
                height,
                middle: [0; 12],
                part: RECT::default(),
                bitmap: bitmap.into_raw(),
            }))
        }

        pub unsafe extern "system" fn from_pixels(
            width: u32,
            height: u32,
            _: u32,
            _: u32,
            pixels: *const u8,
            out: *mut Picture,
        ) -> i32 {
            // SAFETY: Called with that many pixels.
            unsafe {
                let pixels = std::slice::from_raw_parts(pixels, (width * height * 4) as usize);
                *out = picture(width, height, pixels).cast();
            }
            0
        }

        pub unsafe extern "system" fn from_sheet(
            sheet: Picture,
            part: *const RECT,
            _: *const c_void,
            out: *mut Picture,
        ) -> i32 {
            // SAFETY: `sheet` was made by `picture`.
            unsafe {
                let sheet = &*sheet.cast::<FakeBitmapSource>();
                *out = Box::into_raw(Box::new(FakeBitmapSource {
                    part: *part,
                    ..std::ptr::read(sheet)
                }))
                .cast();
            }
            0
        }

        pub unsafe extern "system" fn replace(sheet: Picture, bitmap: *mut c_void) -> i32 {
            // SAFETY: Same as above.
            unsafe {
                let sheet = &mut *sheet.cast::<FakeBitmapSource>();
                let source = ManuallyDrop::new(IWICBitmapSource::from_raw(bitmap));
                source
                    .GetSize(&raw mut sheet.width, &raw mut sheet.height)
                    .unwrap();
                sheet.bitmap = bitmap;
            }
            0
        }
    }

    #[test]
    fn dots_join_the_sheet_without_moving_the_theme() {
        use windows_side::{FakeBitmapSource, from_pixels, from_sheet, picture, replace};

        let (width, height) = (200_u32, 40_u32);
        let theme: Vec<u8> = (0..width * height * 4)
            .map(|index| u8::try_from(index % 251).unwrap())
            .collect();
        let sheet = picture(width, height, &theme);
        let sheet_variable: Picture = sheet.cast();
        let tools = Tools {
            from_pixels: from_pixels as *const () as usize,
            from_sheet: from_sheet as *const () as usize,
            replace: replace as *const () as usize,
            sheet: &raw const sheet_variable as usize,
        };
        let windows: States = [sheet as usize; 4];
        // SAFETY: Every address is one of the stand-ins above.
        let shown = |active| unsafe {
            with_pictures(
                tools,
                Kind::Close,
                &list(&windows),
                &list(&windows),
                active,
                |backgrounds, symbols| {
                    [backgrounds, symbols].map(|list| {
                        let first = Pictures::first(list).cast::<FakeBitmapSource>();
                        ((*first).surface, (*first).part)
                    })
                },
            )
            .unwrap()
        };
        let [(_, empty), (surface, dot)] = shown(true);
        assert_eq!(surface, 7);

        // SAFETY: The sheet was made above, and `replace` keeps its fields right.
        let (pixels, new_height) = unsafe {
            let source = ManuallyDrop::new(IWICBitmapSource::from_raw((*sheet).bitmap));
            let new_height = (*sheet).height;
            (read(&source, width, new_height).unwrap(), new_height)
        };
        assert!(new_height > height);
        assert_eq!(pixels[..theme.len()], theme[..]);
        let at = |x: i32, y: i32| {
            let start = usize::try_from(y).unwrap() * 800 + usize::try_from(x).unwrap() * 4;
            <[u8; 4]>::try_from(&pixels[start..start + 4]).unwrap()
        };
        let middle = |area: RECT| {
            (
                area.left.midpoint(area.right),
                area.top.midpoint(area.bottom),
            )
        };
        assert_eq!(at(middle(dot).0, middle(dot).1), [87, 95, 255, 255]);
        assert_eq!(at(middle(empty).0, middle(empty).1), [0; 4]);
        assert!(dot.top >= 40 && dot.bottom <= i32::try_from(new_height).unwrap());

        // Asked again, the sheet stays as it is; in the background the dot is gray.
        let [_, (_, gray)] = shown(false);
        assert!(at(middle(gray).0, middle(gray).1)[3] < 255);
        // SAFETY: Same as above.
        assert_eq!(unsafe { (*sheet).height }, new_height);

        if let Ok(path) = std::env::var("REXPLORER_SHEET") {
            std::fs::write(path, &pixels).unwrap();
        }
    }
}
