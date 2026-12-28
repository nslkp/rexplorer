//! What lies behind the window, for its glass to bend and blur.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use rexplorer_core::desktop::capture::{Mirror, ScreenImage};
use rexplorer_core::desktop::surface;
use rexplorer_core::dwm::WindowHandle;

use crate::backdrop::BackdropTexture;
use crate::{is_copied, is_software};

/// Pause between two looks at the screen while something moves behind the window.
const LIVELY: Duration = Duration::from_millis(50);
/// Pause once nothing moves any more.
const CALM: Duration = Duration::from_millis(400);
/// The only pause without a graphics card, where each picture slows everything down.
const SLOW: Duration = Duration::from_secs(2);
/// The shortest pause with a modest graphics card, that of a virtual machine for instance.
const MODEST: Duration = Duration::from_millis(200);

/// A picture was sent and the interface has not used it yet.
static PENDING: AtomicBool = AtomicBool::new(false);

/// Screen behind the window.
#[derive(Debug, Clone)]
pub struct Behind {
    /// For the panels and buttons, that bend it.
    pub sharp: BackdropTexture,
    /// For the window itself: only its colors are left.
    pub soft: BackdropTexture,
}

/// Lets the next picture come.
pub fn received() {
    PENDING.store(false, Ordering::Release);
}

/// Films what lies behind the window of this raw handle, until the receiver is dropped.
#[allow(clippy::trivially_copy_pass_by_ref)] // Signature expected by `Subscription::run_with`.
pub fn behind(raw: &u64) -> UnboundedReceiver<Behind> {
    let (sender, receiver) = unbounded();
    let window = isize::try_from(raw.cast_signed())
        .ok()
        .and_then(WindowHandle::from_raw);
    if let Some(window) = window {
        thread::spawn(move || {
            received();
            if let Err(err) = film(window, &sender) {
                tracing::warn!(%err, "No picture for the glass");
            }
        });
    }
    receiver
}

fn film(window: WindowHandle, sender: &UnboundedSender<Behind>) -> rexplorer_core::Result<()> {
    let mut mirror = Mirror::new(&[window])?;
    let mut screen: Option<ScreenImage> = None;
    let mut shown: Option<ScreenImage> = None;
    let mut looked: Option<Instant> = None;
    let mut pause = LIVELY;
    while !sender.is_closed() {
        let Some(rect) = surface::bounds(window) else {
            thread::sleep(CALM);
            continue;
        };
        let moved = shown.as_ref().is_none_or(|image| image.area != rect);
        if is_software() {
            pause = SLOW;
        } else if is_copied() {
            pause = pause.max(MODEST);
        }
        let due = looked.is_none_or(|at| at.elapsed() >= pause);
        // The interface sets the pace: a late one gets fewer pictures, not a queue.
        if PENDING.load(Ordering::Acquire) || !(moved || due) {
            surface::wait_for_frame();
            continue;
        }
        if due {
            // Windows lying over this one are not behind it.
            mirror.hide(&surface::with_those_above(window));
            screen = mirror.look(surface::screen_of(window)).or(screen);
            looked = Some(Instant::now());
        }
        let Some(image) = screen.as_ref().and_then(|screen| screen.crop(rect)) else {
            surface::wait_for_frame();
            continue;
        };
        if shown.as_ref() == Some(&image) {
            pause = (pause * 2).min(CALM);
            continue;
        }
        pause = LIVELY;
        PENDING.store(true, Ordering::Release);
        let texture = |image: &ScreenImage| {
            BackdropTexture::from_pixels(image.width, image.height, image.rgba.clone())
        };
        let behind = Behind {
            sharp: texture(&image.softened(3)),
            soft: texture(&image.softened(16)),
        };
        shown = Some(image);
        if sender.unbounded_send(behind).is_err() {
            break;
        }
    }
    Ok(())
}
