//! Look of the frame of every window: rounder corners, thin light edge, deeper shadow, buttons, and
//! glass.
//!
//! Each function takes the place of one of `udwm.dll`, asks it for its answer, and adjusts it.
//! Whatever Windows or an application chose on purpose is kept: square corners, a colored border,
//! no shadow.

use std::arch::naked_asm;
use std::ffi::c_void;
use std::mem::transmute;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::buttons::{self, Kind, Pictures, Tools};
use crate::contract::{
    BUTTON_CODE, CHANGES, DATA_DPI, DATA_WINDOW, DWM_FUNCTIONS, WINDOW_BUTTONS, WINDOW_DATA,
    WINDOW_LIST,
};
use crate::glass;
use crate::hooks::RUNNING;

/// Windows rounds by 8 pixels, and small windows such as menus by 4.
const ROUNDING: f32 = 2.0;
/// White, mostly transparent.
const EDGE: [f32; 4] = [1.0, 1.0, 1.0, 0.24];

/// A shadow is made of two blurs, one wide and one tight.
const WIDE_BLUR: f32 = 1.5;
const TIGHT_BLUR: f32 = 0.6;
const WIDE_OPACITY: f32 = 1.6;
const TIGHT_OPACITY: f32 = 1.1;
/// Style of the menus, too small for a wide shadow.
const MENU_SHADOW: i32 = 1;

type Radius = unsafe extern "system" fn(*const c_void) -> f32;
type EdgeColor = unsafe extern "system" fn(*const c_void, *mut [f32; 4]) -> *mut [f32; 4];
type Shadow = unsafe extern "system" fn(i32, i32, *mut f32, *mut f32, *mut f32, *mut f32);
type Button =
    unsafe extern "system" fn(*const c_void, *const Pictures, *const Pictures, f32) -> i32;
type Place = unsafe extern "system" fn(*const c_void, i32, i32, i32, *mut i32) -> i32;
/// Any function that only takes its object.
type Plain = unsafe extern "system" fn(*const c_void) -> i32;
type State = unsafe extern "system" fn(*const c_void, i32, u8, u8) -> i32;
type Brush = unsafe extern "system" fn(*const c_void, u8, u8, u8, u8, u8) -> i32;
type Settings = unsafe extern "system" fn(*const c_void, u32);
type SettingsChange = unsafe extern "system" fn(*const c_void, *const [u32; 4]) -> i32;
type SetSize = unsafe extern "system" fn(*const c_void, i32, i32);

/// Address of the functions we stand in for, then of what the buttons use, in the order of
/// [`DWM_FUNCTIONS`].
static ORIGINALS: [AtomicUsize; DWM_FUNCTIONS.len()] = [const { AtomicUsize::new(0) }; _];

/// Pairs each function to replace with ours. Must come before the hooks are installed.
pub fn replacements(originals: [usize; DWM_FUNCTIONS.len()]) -> [(usize, usize); 12] {
    for (place, address) in ORIGINALS.iter().zip(originals) {
        place.store(address, Ordering::SeqCst);
    }
    glass::use_lock(originals[21]);
    // The others are only used by us.
    let [
        radius,
        edge_color,
        shadow,
        button,
        place,
        material,
        backdrop,
        brush,
        brushes,
        state,
        layout,
        _,
        _,
        _,
        _,
        _,
        settings,
        ..,
    ] = originals;
    [
        (radius, radius_entry as *const () as usize),
        (edge_color, edge_color_entry as *const () as usize),
        (shadow, shadow_entry as *const () as usize),
        (button, button_entry as *const () as usize),
        (place, place_entry as *const () as usize),
        (material, material_entry as *const () as usize),
        (backdrop, backdrop_entry as *const () as usize),
        (brush, brush_entry as *const () as usize),
        (brushes, brushes_entry as *const () as usize),
        (state, state_entry as *const () as usize),
        (layout, layout_entry as *const () as usize),
        (settings, settings_entry as *const () as usize),
    ]
}

/// Tells our visit from the changes Windows announces, which it numbers from the lowest bit.
const VISIT: u32 = 0x4000_0000;
/// The colors of the system changed: the whole frame of a window must be made again.
const COLORS: u32 = 8;

/// Set when every window must get the look of Windows again. Our functions then change nothing.
static LEAVING: AtomicBool = AtomicBool::new(false);

fn is_leaving() -> bool {
    LEAVING.load(Ordering::SeqCst)
}

/// Has the frame of every open window made again, by walking through them as Windows does when a
/// setting changes. `dwm.exe` holds its lock meanwhile, and draws nothing. The frames are only
/// marked: they change the next time it draws.
pub fn refresh() {
    glass::visit();
    let [change, instance] = [17, 20].map(|index: usize| ORIGINALS[index].load(Ordering::SeqCst));
    // SAFETY: The service has checked these places. The desktop manager lives as long as
    // `dwm.exe`, and is null before it starts.
    unsafe {
        let manager = (instance as *const *const c_void).read();
        if manager.is_null() {
            return;
        }
        let windows = manager
            .byte_add(WINDOW_LIST as usize)
            .cast::<*const c_void>()
            .read();
        if windows.is_null() {
            return;
        }
        let mut message = [0; 4];
        message[CHANGES as usize / 4] = VISIT;
        transmute::<usize, SettingsChange>(change)(windows, &raw const message);
    }
    glass::end_visit();
}

/// Gives every window the look of Windows again. Must come before the hooks are removed.
pub fn leave() {
    LEAVING.store(true, Ordering::SeqCst);
    glass::restore();
    refresh();
}

/// Declares `$entry`, which calls `$inner` and leaves every other register as it was.
///
/// The compiler of Windows knows which registers its own functions really use, and may keep a
/// value in one that any function is normally free to change.
macro_rules! entry {
    ($entry:ident, $inner:ident) => {
        #[unsafe(naked)]
        extern "system" fn $entry() {
            naked_asm!(
                "sub rsp, 0xB8",
                "mov [rsp + 0x30], rcx",
                "mov [rsp + 0x38], rdx",
                "mov [rsp + 0x40], r8",
                "mov [rsp + 0x48], r9",
                "mov [rsp + 0x50], r10",
                "mov [rsp + 0x58], r11",
                "movups [rsp + 0x60], xmm1",
                "movups [rsp + 0x70], xmm2",
                "movups [rsp + 0x80], xmm3",
                "movups [rsp + 0x90], xmm4",
                "movups [rsp + 0xA0], xmm5",
                // Fifth and sixth arguments, for the functions that have them.
                "mov rax, [rsp + 0xE0]",
                "mov [rsp + 0x20], rax",
                "mov rax, [rsp + 0xE8]",
                "mov [rsp + 0x28], rax",
                "call {inner}",
                "mov rcx, [rsp + 0x30]",
                "mov rdx, [rsp + 0x38]",
                "mov r8, [rsp + 0x40]",
                "mov r9, [rsp + 0x48]",
                "mov r10, [rsp + 0x50]",
                "mov r11, [rsp + 0x58]",
                "movups xmm1, [rsp + 0x60]",
                "movups xmm2, [rsp + 0x70]",
                "movups xmm3, [rsp + 0x80]",
                "movups xmm4, [rsp + 0x90]",
                "movups xmm5, [rsp + 0xA0]",
                "add rsp, 0xB8",
                "ret",
                inner = sym $inner,
            )
        }
    };
}

entry!(radius_entry, radius);
entry!(edge_color_entry, edge_color);
entry!(shadow_entry, shadow);
entry!(button_entry, button);
entry!(place_entry, place);
entry!(material_entry, material);
entry!(backdrop_entry, backdrop);
entry!(brush_entry, brush);
entry!(brushes_entry, brushes);
entry!(state_entry, state);
entry!(layout_entry, layout);
entry!(settings_entry, settings);

struct Running;

impl Running {
    fn enter() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

unsafe extern "system" fn radius(window: *const c_void) -> f32 {
    let _running = Running::enter();
    // SAFETY: Address of the function this one stands in for, with the same arguments.
    let radius = unsafe {
        let original = transmute::<usize, Radius>(ORIGINALS[0].load(Ordering::SeqCst));
        original(window)
    };
    if is_leaving() {
        return radius;
    }
    radius * ROUNDING
}

unsafe extern "system" fn edge_color(window: *const c_void, color: *mut [f32; 4]) -> *mut [f32; 4] {
    let _running = Running::enter();
    // SAFETY: Same as above. The answer is the address of the color, given by the caller.
    unsafe {
        let original = transmute::<usize, EdgeColor>(ORIGINALS[1].load(Ordering::SeqCst));
        let answer = original(window, color);
        if !is_leaving()
            && let Some(color) = answer.as_mut()
        {
            *color = edge_for(*color);
        }
        answer
    }
}

unsafe extern "system" fn shadow(
    style: i32,
    dpi: i32,
    wide: *mut f32,
    tight: *mut f32,
    wide_opacity: *mut f32,
    tight_opacity: *mut f32,
) {
    let _running = Running::enter();
    // SAFETY: Same as above. The original has just written these four numbers.
    unsafe {
        let original = transmute::<usize, Shadow>(ORIGINALS[2].load(Ordering::SeqCst));
        original(style, dpi, wide, tight, wide_opacity, tight_opacity);
        if style == MENU_SHADOW || is_leaving() {
            return;
        }
        *wide *= WIDE_BLUR;
        *tight *= TIGHT_BLUR;
        *wide_opacity = (*wide_opacity * WIDE_OPACITY).min(1.0);
        *tight_opacity = (*tight_opacity * TIGHT_OPACITY).min(1.0);
    }
}

unsafe extern "system" fn button(
    button: *const c_void,
    backgrounds: *const Pictures,
    symbols: *const Pictures,
    opacity: f32,
) -> i32 {
    let _running = Running::enter();
    // SAFETY: Same as above. The service has checked that `BUTTON_CODE` still leads to the code,
    // and Windows calls this from the thread that draws the windows.
    unsafe {
        let original = transmute::<usize, Button>(ORIGINALS[3].load(Ordering::SeqCst));
        if is_leaving() {
            return original(button, backgrounds, symbols, opacity);
        }
        let code = button.byte_add(BUTTON_CODE as usize).cast::<u32>().read();
        let ours = Kind::from_code(code).and_then(|kind| {
            // The buttons of a window in the background are given a lower opacity.
            let active = opacity > 0.9;
            let [from_pixels, from_sheet, replace, sheet] =
                [11, 12, 13, 18].map(|index: usize| ORIGINALS[index].load(Ordering::SeqCst));
            let tools = Tools {
                from_pixels,
                from_sheet,
                replace,
                sheet,
            };
            buttons::with_pictures(
                tools,
                kind,
                backgrounds,
                symbols,
                active,
                |backgrounds, symbols| original(button, backgrounds, symbols, 1.0),
            )
        });
        ours.unwrap_or_else(|| original(button, backgrounds, symbols, opacity))
    }
}

/// Puts one button of `window` in place, `right` being the space already taken on its right.
/// Windows goes from the close button to the left, and finds what is under the pointer from the
/// size of each button.
unsafe extern "system" fn place(
    window: *const c_void,
    kind: i32,
    height: i32,
    top: i32,
    right: *mut i32,
) -> i32 {
    const CLOSE: i32 = 3;

    let _running = Running::enter();
    // SAFETY: Same as above. The service has checked the places used, and Windows has just filled
    // the button when it reports some width.
    unsafe {
        let original = transmute::<usize, Place>(ORIGINALS[4].load(Ordering::SeqCst));
        if is_leaving() {
            return original(window, kind, height, top, right);
        }
        let start = *right;
        let result = original(window, kind, height, top, right);
        let data = window
            .byte_add(WINDOW_DATA as usize)
            .cast::<*const c_void>()
            .read();
        if result < 0 || !(0..=CLOSE).contains(&kind) || data.is_null() {
            return result;
        }
        let dpi = data.byte_add(DATA_DPI as usize).cast::<u32>().read();
        let Some((width, margin)) = buttons::tighten(*right - start, dpi) else {
            return result;
        };
        // The dots start away from the rounded corner.
        *right = start + if kind == CLOSE { margin } else { 0 };
        let result = original(window, kind, height, top, right);
        let button = window
            .byte_add(WINDOW_BUTTONS as usize)
            .cast::<*const c_void>()
            .offset(kind as isize)
            .read();
        if result >= 0 && !button.is_null() {
            let set_size = transmute::<usize, SetSize>(ORIGINALS[14].load(Ordering::SeqCst));
            set_size(button, width, height);
            *right = start + width + if kind == CLOSE { margin } else { 0 };
        }
        result
    }
}

unsafe extern "system" fn material(window: *const c_void) -> i32 {
    let _running = Running::enter();
    // SAFETY: Same as above.
    let kind = unsafe {
        let original = transmute::<usize, Plain>(ORIGINALS[5].load(Ordering::SeqCst));
        original(window)
    };
    if is_leaving() {
        return kind;
    }
    glass::material(kind)
}

unsafe extern "system" fn layout(window: *const c_void) -> i32 {
    let _running = Running::enter();
    // SAFETY: Same as above.
    let kind = unsafe {
        let original = transmute::<usize, Plain>(ORIGINALS[10].load(Ordering::SeqCst));
        original(window)
    };
    if is_leaving() {
        return kind;
    }
    glass::layout(kind)
}

unsafe extern "system" fn backdrop(window: *const c_void) -> i32 {
    let _running = Running::enter();
    let [kind, original, forget, table] =
        [5, 6, 15, 19].map(|index: usize| ORIGINALS[index].load(Ordering::SeqCst));
    // SAFETY: Same as above. The service has checked where the window keeps its material.
    unsafe {
        if !is_leaving() {
            let kind = transmute::<usize, Plain>(kind)(window);
            glass::measure(window);
            glass::renew(window, kind, forget, table);
        }
        transmute::<usize, Plain>(original)(window)
    }
}

/// Windows turns the material into a plain color as soon as another window is active.
unsafe extern "system" fn brush(
    backdrop: *const c_void,
    active: u8,
    transparency: u8,
    contrast: u8,
    dark: u8,
    animate: u8,
) -> i32 {
    let _running = Running::enter();
    // SAFETY: Same as above.
    unsafe {
        let original = transmute::<usize, Brush>(ORIGINALS[7].load(Ordering::SeqCst));
        if is_leaving() {
            return original(backdrop, active, transparency, contrast, dark, animate);
        }
        let table = ORIGINALS[19].load(Ordering::SeqCst);
        let wanted = transparency != 0 && contrast == 0;
        let glass = glass::dress(backdrop, table, wanted, dark != 0);
        // Fading from one brush to the next would bring back the one that hides our glass.
        original(backdrop, glass.into(), transparency, contrast, dark, 0)
    }
}

unsafe extern "system" fn brushes(cache: *const c_void) {
    let _running = Running::enter();
    // SAFETY: Same as above. The original has just filled the cache.
    unsafe {
        let original = transmute::<usize, Plain>(ORIGINALS[8].load(Ordering::SeqCst));
        original(cache);
        glass::clear(cache);
    }
}

/// Also reached by the copies that Windows makes of a material for its animations.
unsafe extern "system" fn state(backdrop: *const c_void, state: i32, dark: u8, animate: u8) -> i32 {
    const GLASS: i32 = 1;
    const PLAIN: i32 = 2;

    let _running = Running::enter();
    // SAFETY: Same as above.
    unsafe {
        let original = transmute::<usize, State>(ORIGINALS[9].load(Ordering::SeqCst));
        if is_leaving() {
            return original(backdrop, state, dark, animate);
        }
        let table = ORIGINALS[19].load(Ordering::SeqCst);
        let dressed = glass::dress(backdrop, table, state == GLASS, dark != 0);
        let state = if state == GLASS && !dressed {
            PLAIN
        } else {
            state
        };
        original(backdrop, state, dark, animate)
    }
}

/// Told about each window when a setting changes, or when we visit them all.
unsafe extern "system" fn settings(window: *const c_void, changes: u32) {
    let _running = Running::enter();
    let [forget, original, table] =
        [15, 16, 19].map(|index: usize| ORIGINALS[index].load(Ordering::SeqCst));
    // SAFETY: Same as above. During a visit, the lock of `dwm.exe` is held.
    unsafe {
        let original = transmute::<usize, Settings>(original);
        if changes != VISIT {
            return original(window, changes);
        }
        let data = window
            .byte_add(WINDOW_DATA as usize)
            .cast::<*const c_void>()
            .read();
        if data.is_null() {
            return;
        }
        // Windows draws a preview right after this call, on our thread, if it is marked.
        let main = data.byte_add(DATA_WINDOW as usize);
        if main.cast::<*const c_void>().read() != window {
            return;
        }
        if is_leaving() {
            glass::remove(window, forget, table);
        }
        original(window, COLORS);
    }
}

/// Windows draws its own gray translucent, and the colors it was asked for opaque.
fn edge_for(color: [f32; 4]) -> [f32; 4] {
    if color[3] > 0.0 && color[3] < 1.0 {
        EDGE
    } else {
        color
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_borders_are_kept() {
        let edge = |color| edge_for(color).map(f32::to_bits);
        let red = [1.0, 0.0, 0.0, 1.0];
        assert_eq!(edge(red), red.map(f32::to_bits));
        assert_eq!(edge([0.0; 4]), [0; 4]);
        assert_eq!(edge([0.46, 0.46, 0.46, 0.4]), EDGE.map(f32::to_bits));
    }

    /// Stands for `SettingsChange`: walks through the windows, a preview included.
    #[test]
    fn a_visit_marks_windows_and_leaving_drops_the_glass() {
        const TABLE: usize = 7;
        static WINDOWS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
        static MARKED: AtomicUsize = AtomicUsize::new(0);
        static DROPPED: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn change(_: *const c_void, message: *const [u32; 4]) -> i32 {
            for window in &WINDOWS {
                let window = window.load(Ordering::SeqCst) as *const c_void;
                // SAFETY: Both stand for windows, and live until the end of the test.
                unsafe { settings(window, (*message)[1]) };
            }
            0
        }
        unsafe extern "system" fn mark(_: *const c_void, changes: u32) {
            assert_eq!(changes, COLORS);
            MARKED.fetch_add(1, Ordering::SeqCst);
        }
        unsafe extern "system" fn forget(_: *const c_void) {
            DROPPED.fetch_add(1, Ordering::SeqCst);
        }

        let backdrop = TABLE;
        let mut data = [0_usize; 64];
        let mut window = [0_usize; 128];
        window[WINDOW_DATA as usize / 8] = data.as_ptr() as usize;
        window[crate::contract::BACKDROP as usize / 8] = &raw const backdrop as usize;
        let preview = window;
        data[DATA_WINDOW as usize / 8] = window.as_ptr() as usize;
        WINDOWS[0].store(window.as_ptr() as usize, Ordering::SeqCst);
        WINDOWS[1].store(preview.as_ptr() as usize, Ordering::SeqCst);

        let mut manager = [0_usize; 64];
        manager[WINDOW_LIST as usize / 8] = 1;
        let instance = manager.as_ptr();
        for (index, address) in [
            (15, forget as *const () as usize),
            (16, mark as *const () as usize),
            (17, change as *const () as usize),
            (19, TABLE),
            (20, &raw const instance as usize),
        ] {
            ORIGINALS[index].store(address, Ordering::SeqCst);
        }
        let counts = || [&MARKED, &DROPPED].map(|count| count.load(Ordering::SeqCst));

        refresh();
        assert_eq!(counts(), [1, 0], "the preview is left alone");
        LEAVING.store(true, Ordering::SeqCst);
        refresh();
        assert_eq!(counts(), [2, 1]);
        LEAVING.store(false, Ordering::SeqCst);
        std::hint::black_box((&data, &window, &preview, &manager));
    }
}
