//! Glass behind the title bars.
//!
//! Windows can put three materials behind a window. Two of them, the usual ones, only show a blurred
//! copy of the wallpaper; the third one looks at whatever is really behind. We ask for the third one
//! wherever Windows or an application wanted one of the others, and put our own glass in it.
//! Windows that have no material keep none, and so does the whole system when transparency is off.

use std::ffi::c_void;
use std::mem::transmute;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::UI::Composition::{CompositionBrush, SpriteVisual};
use windows::Win32::System::Threading::{CRITICAL_SECTION, GetCurrentThreadId};
use windows::core::Interface;

use crate::contract::{BACKDROP, CLEAR_BRUSHES, DATA_DPI, HIDDEN_SIDES, SPRITE, WINDOW_DATA};
use crate::liquid::{self, Frame};

/// Kinds of material, as numbered by `DWM_SYSTEMBACKDROP_TYPE`.
const WALLPAPER: i32 = 2;
const BEHIND: i32 = 3;
const TINTED_WALLPAPER: i32 = 4;

/// `CTopLevelWindow::OnSystemBackdropUpdated()`.
type Forget = unsafe extern "system" fn(*const c_void);

/// Material to use where Windows chose `kind`.
pub const fn material(kind: i32) -> i32 {
    match kind {
        WALLPAPER | TINTED_WALLPAPER => BEHIND,
        _ => kind,
    }
}

/// How a window gets its background, as numbered by `CTopLevelWindow`.
const WHOLE_WINDOW: i32 = 2;
const TITLE_BAR: i32 = 4;

/// Way to lay out the background where Windows chose `kind`.
///
/// When only the title bar has a material, Windows paints a plain color under it, and our glass
/// would see nothing else. Laid under the whole window, as an application can ask, the material has
/// nothing below, and the window still covers all of it but the title bar.
pub const fn layout(kind: i32) -> i32 {
    match kind {
        TITLE_BAR => WHOLE_WINDOW,
        _ => kind,
    }
}

/// Drops the material a window got before the hooks were there, so that Windows makes a new one.
///
/// # Safety
/// `window` must be a `CTopLevelWindow`, `forget` the function above, and `glass` the address of
/// the virtual table of the third material.
pub unsafe fn renew(window: *const c_void, kind: i32, forget: usize, glass: usize) {
    // SAFETY: Guaranteed by the caller. An object starts with the address of its virtual table.
    unsafe {
        let backdrop = window
            .byte_add(BACKDROP as usize)
            .cast::<*const usize>()
            .read();
        if material(kind) == BEHIND && !backdrop.is_null() && *backdrop != glass {
            transmute::<usize, Forget>(forget)(window);
        }
    }
}

/// Drops our material, so that Windows makes its own again.
///
/// # Safety
/// Same as [`renew`], with the lock of `dwm.exe` held.
pub unsafe fn remove(window: *const c_void, forget: usize, glass: usize) {
    // SAFETY: Guaranteed by the caller.
    unsafe {
        let backdrop = window
            .byte_add(BACKDROP as usize)
            .cast::<*const usize>()
            .read();
        if !backdrop.is_null() && *backdrop == glass {
            transmute::<usize, Forget>(forget)(window);
        }
    }
}

/// Shape of the window being drawn. A copy of a material, made for an animation, does not know its
/// window: it takes the last one.
static FRAME: Mutex<Frame> = Mutex::new(Frame {
    dpi: 96,
    hidden: [0; 3],
});

/// Remembers the shape of a window about to update its material.
///
/// # Safety
/// `window` must be a `CTopLevelWindow`.
pub unsafe fn measure(window: *const c_void) {
    // SAFETY: Guaranteed by the caller. The service has checked these places.
    unsafe {
        let data = window
            .byte_add(WINDOW_DATA as usize)
            .cast::<*const c_void>()
            .read();
        if data.is_null() {
            return;
        }
        let frame = Frame {
            dpi: data.byte_add(DATA_DPI as usize).cast::<u32>().read(),
            hidden: HIDDEN_SIDES.map(|side| window.byte_add(side as usize).cast::<i32>().read()),
        };
        if (96..=960).contains(&frame.dpi) {
            *FRAME.lock().unwrap_or_else(PoisonError::into_inner) = frame;
        }
    }
}

/// Our own thread, on which Windows may draw a few previews during [`crate::frame::refresh`].
static VISITOR: AtomicU32 = AtomicU32::new(0);

/// Declares that the current thread must not draw glass.
pub fn visit() {
    // SAFETY: No condition.
    VISITOR.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
}

/// Windows may give the number of our thread to one of its own afterwards.
pub fn end_visit() {
    VISITOR.store(0, Ordering::SeqCst);
}

/// Address of the lock that `dwm.exe` holds while it draws.
static LOCK: AtomicUsize = AtomicUsize::new(0);

pub fn use_lock(address: usize) {
    LOCK.store(address, Ordering::SeqCst);
}

/// See [`crate::contract::TROUBLE`].
const WRONG_THREAD: u32 = 1;

static TROUBLE: AtomicU32 = AtomicU32::new(0);

pub fn trouble() -> u32 {
    TROUBLE.load(Ordering::SeqCst)
}

/// Whether the current thread may touch the glass. Several threads of `dwm.exe` draw, in turn: the
/// brushes they share are only safe with the one that holds the lock.
fn may_draw() -> bool {
    let lock = LOCK.load(Ordering::SeqCst) as *const CRITICAL_SECTION;
    if lock.is_null() {
        return false;
    }
    // SAFETY: No condition for the first one. The lock lives as long as `dwm.exe`, and its owner
    // can only be the current thread if it is this very thread that wrote it.
    let (current, owner) = unsafe {
        let owner = (&raw const (*lock).OwningThread).read_volatile();
        (GetCurrentThreadId(), owner.0 as usize)
    };
    if current == VISITOR.load(Ordering::SeqCst) {
        return false;
    }
    let ours = owner == current as usize;
    if !ours {
        TROUBLE.store(WRONG_THREAD, Ordering::SeqCst);
    }
    ours
}

fn note(err: &windows::core::Error) {
    TROUBLE.store(err.code().0.cast_unsigned(), Ordering::SeqCst);
}

/// Puts our glass in a material, or takes it out when `wanted` is false. Returns false when Windows
/// must use a plain color instead.
///
/// # Safety
/// `backdrop` must be a `CSystemBackdropVisual`, `table` the address of the virtual table of the
/// third material, and `dwm.exe` must hold its lock.
pub unsafe fn dress(backdrop: *const c_void, table: usize, wanted: bool, dark: bool) -> bool {
    // SAFETY: Guaranteed by the caller. The service has checked where the sprite is.
    unsafe {
        if backdrop.cast::<usize>().read() != table {
            return wanted;
        }
        if !may_draw() {
            return false;
        }
        let sprite = backdrop
            .byte_add(SPRITE as usize)
            .cast::<*mut c_void>()
            .read();
        let Some(sprite) = SpriteVisual::from_raw_borrowed(&sprite) else {
            return false;
        };
        let frame = *FRAME.lock().unwrap_or_else(PoisonError::into_inner);
        if wanted {
            match liquid::dress(sprite, frame, dark) {
                Ok(()) => return true,
                Err(err) => note(&err),
            }
        }
        let _ = liquid::undress(sprite);
        false
    }
}

/// The two brushes that Windows shares between every window, dark then light, and ours.
///
/// A brush we no longer use is never released: a window may still show it.
struct Brushes {
    places: usize,
    windows: [usize; 2],
    ours: usize,
}

static BRUSHES: Mutex<Option<Brushes>> = Mutex::new(None);
/// Set once Windows has its brushes back for good.
static RESTORED: AtomicBool = AtomicBool::new(false);

/// Replaces the brushes of Windows, which would hide what our glass looks at, by one that shows
/// nothing. Windows makes new ones when the graphics card is reset, so this must be called each time
/// it is about to use them.
///
/// # Safety
/// `cache` must be a `CCompositionEffectCache` already filled.
pub unsafe fn clear(cache: *const c_void) {
    if !may_draw() {
        return;
    }
    // SAFETY: Guaranteed by the caller, along with the place of the two brushes.
    unsafe {
        let places = cache.byte_add(CLEAR_BRUSHES[0] as usize).cast_mut();
        let slots = &*places.cast::<[AtomicUsize; 2]>();
        let current = slots.each_ref().map(|slot| slot.load(Ordering::SeqCst));

        let mut known = BRUSHES.lock().unwrap_or_else(PoisonError::into_inner);
        if RESTORED.load(Ordering::SeqCst) {
            return;
        }
        if known
            .as_ref()
            .is_some_and(|known| known.places == places as usize && [known.ours; 2] == current)
        {
            return;
        }
        liquid::forget();
        let sample = current[1] as *mut c_void;
        let Some(sample) = CompositionBrush::from_raw_borrowed(&sample) else {
            return;
        };
        // On failure, those of Windows stay.
        let nothing = match liquid::nothing(sample) {
            Ok(nothing) => nothing,
            Err(err) => {
                note(&err);
                return;
            }
        };
        for slot in slots {
            // Windows releases what it finds here when it makes new ones.
            slot.store(nothing.clone().into_raw() as usize, Ordering::SeqCst);
        }
        *known = Some(Brushes {
            places: places as usize,
            windows: current,
            // Ours must outlive that, to be told apart from them.
            ours: nothing.into_raw() as usize,
        });
    }
}

/// Gives Windows its own brushes back.
pub fn restore() {
    let mut known = BRUSHES.lock().unwrap_or_else(PoisonError::into_inner);
    RESTORED.store(true, Ordering::SeqCst);
    let Some(known) = known.take() else {
        return;
    };
    // SAFETY: The cache lives as long as `dwm.exe`.
    let slots = unsafe { &*(known.places as *const [AtomicUsize; 2]) };
    for (slot, windows) in slots.iter().zip(known.windows) {
        let _ = slot.compare_exchange(known.ours, windows, Ordering::SeqCst, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::UI::Color;
    use windows::Win32::Foundation::HANDLE;

    use crate::liquid::tests::Stage;

    /// Makes the current thread the owner of a lock like the one of `dwm.exe`.
    fn hold_lock() {
        // SAFETY: No condition.
        let current = unsafe { GetCurrentThreadId() };
        let lock = CRITICAL_SECTION {
            OwningThread: HANDLE(current as usize as *mut c_void),
            ..CRITICAL_SECTION::default()
        };
        use_lock(std::ptr::from_ref(Box::leak(Box::new(lock))) as usize);
    }

    /// Any thread of `dwm.exe` may be the first to draw, and the others must still get their glass.
    #[test]
    fn threads_that_hold_the_lock_draw_in_turn() {
        const TABLE: usize = 7;
        let stage = Stage::new();
        let sprites = [(); 40].map(|()| stage.compositor.CreateSpriteVisual().unwrap());
        let glass = |sprite: &SpriteVisual| {
            let mut backdrop = [0_usize; 32];
            backdrop[0] = TABLE;
            backdrop[SPRITE as usize / 8] = sprite.as_raw() as usize;
            // SAFETY: The array stands for the material.
            unsafe { dress(backdrop.as_ptr().cast(), TABLE, true, false) }
        };
        std::thread::scope(|scope| {
            for pair in sprites.chunks(2) {
                let other = scope.spawn(|| {
                    hold_lock();
                    glass(&pair[0])
                });
                assert!(other.join().unwrap(), "error {:#x}", trouble());
                assert!(!glass(&pair[1]), "the lock belongs to another thread");
                hold_lock();
                assert!(glass(&pair[1]), "error {:#x}", trouble());
            }
        });
    }

    #[test]
    fn brushes_are_replaced_once_then_given_back() {
        let stage = Stage::new();
        hold_lock();
        let compositor = &stage.compositor;
        let brush = || {
            let color = Color::default();
            let brush = compositor.CreateColorBrushWithColor(color).unwrap();
            brush.cast::<CompositionBrush>().unwrap().into_raw() as usize
        };
        let place = CLEAR_BRUSHES[0] as usize / 8;
        let cache: [AtomicUsize; 10] = Default::default();
        let read = || [&cache[place], &cache[place + 1]].map(|slot| slot.load(Ordering::SeqCst));
        let fill = |brushes: [usize; 2]| {
            cache[place].store(brushes[0], Ordering::SeqCst);
            cache[place + 1].store(brushes[1], Ordering::SeqCst);
        };

        let first = [brush(), brush()];
        fill(first);
        // SAFETY: The array stands for the cache.
        unsafe { clear(cache.as_ptr().cast()) };
        let ours = read();
        assert!(ours[0] == ours[1] && !first.contains(&ours[0]));
        // SAFETY: Same as above.
        unsafe { clear(cache.as_ptr().cast()) };
        assert_eq!(read(), ours);

        // The graphics card is reset: Windows makes new brushes.
        let second = [brush(), brush()];
        fill(second);
        // SAFETY: Same as above.
        unsafe { clear(cache.as_ptr().cast()) };
        assert!(!read().contains(&second[0]) && read() != ours);

        restore();
        assert_eq!(read(), second);
        // SAFETY: Same as above.
        unsafe { clear(cache.as_ptr().cast()) };
        assert_eq!(read(), second, "nothing comes back after leaving");
    }

    #[test]
    fn windows_without_a_material_keep_none() {
        assert_eq!([0, 1, 2, 3, 4].map(material), [0, 1, 3, 3, 3]);
        assert_eq!([0, 1, 2, 3, 4].map(layout), [0, 1, 2, 3, 2]);
    }

    #[test]
    fn only_another_material_is_dropped() {
        static FORGOTTEN: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn forget(_: *const c_void) {
            FORGOTTEN.fetch_add(1, Ordering::SeqCst);
        }
        let forget = forget as *const () as usize;
        let count = |backdrop: *const usize, kind| {
            let mut window = [0_usize; 64];
            window[BACKDROP as usize / 8] = backdrop as usize;
            let before = FORGOTTEN.load(Ordering::SeqCst);
            // SAFETY: The array stands for the window.
            unsafe { renew(window.as_ptr().cast(), kind, forget, 7) };
            FORGOTTEN.load(Ordering::SeqCst) - before
        };
        let (glass, wallpaper) = (7_usize, 8_usize);
        assert_eq!(count(&raw const wallpaper, WALLPAPER), 1);
        assert_eq!(count(&raw const glass, WALLPAPER), 0);
        assert_eq!(count(&raw const wallpaper, 1), 0);
        assert_eq!(count(std::ptr::null(), WALLPAPER), 0);

        let removed = |backdrop: *const usize| {
            let mut window = [0_usize; 64];
            window[BACKDROP as usize / 8] = backdrop as usize;
            let before = FORGOTTEN.load(Ordering::SeqCst);
            // SAFETY: Same as above.
            unsafe { remove(window.as_ptr().cast(), forget, 7) };
            FORGOTTEN.load(Ordering::SeqCst) - before
        };
        assert_eq!(removed(&raw const glass), 1);
        assert_eq!(removed(&raw const wallpaper), 0);
        assert_eq!(removed(std::ptr::null()), 0);
    }
}
