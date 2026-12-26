//! Background threads feeding the interface, which never waits for Windows itself.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use iced::Task;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::widget::image;
use rexplorer_core::context_menu::{self, RightClickInterceptor};
use rexplorer_core::desktop::apps;
use rexplorer_core::desktop::capture::{Mirror, ScreenImage};
use rexplorer_core::desktop::keyboard::{Shortcut, ShortcutListener, ShortcutSet};
use rexplorer_core::desktop::status::{self, Battery, Clock, Network, Volume};
use rexplorer_core::desktop::surface::{self, ScreenRect};
use rexplorer_core::desktop::windows::{
    OpenWindow, WindowTracker, is_fullscreen, is_moving_window,
};
use rexplorer_core::dwm::WindowHandle;
use rexplorer_core::i18n::Language;

use crate::app::Panel;
use crate::catalog::IconSource;

/// Pixels of the loaded icons: sharp up to 200 % scaling.
const ICON_SIZE: u32 = 96;

#[derive(Debug, Clone)]
pub enum Event {
    Windows(Snapshot),
    Clock(Clock),
    Status(Status),
    /// The list is the one at the time of the key press, most recently used first.
    Shortcut(Shortcut, Vec<OpenWindow>),
    /// Right-click on the empty desktop, in screen pixels.
    DesktopMenu(i32, i32),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub windows: Vec<OpenWindow>,
    pub active: Option<WindowHandle>,
    pub fullscreen: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub battery: Option<Battery>,
    pub network: Network,
    pub volume: Option<Volume>,
}

/// Follows the open windows, the clock and the system status.
#[allow(clippy::trivially_copy_pass_by_ref)] // Signature required by `Subscription::run_with`.
pub fn watch(&(language, seconds): &(Language, bool)) -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    let status_sender = sender.clone();
    thread::spawn(move || {
        poll(&status_sender, Duration::from_secs(2), || {
            Event::Status(Status {
                battery: status::battery(),
                network: status::network().unwrap_or_default(),
                volume: status::volume().ok(),
            })
        });
    });
    let clock_sender = sender.clone();
    thread::spawn(move || {
        poll(&clock_sender, Duration::from_millis(250), || {
            Event::Clock(Clock::now(language, seconds))
        });
    });
    thread::spawn(move || {
        let mut tracker = WindowTracker::default();
        poll(&sender, Duration::from_millis(200), || {
            let windows = tracker.list().unwrap_or_default();
            let active = tracker.active(&windows);
            Event::Windows(Snapshot {
                windows,
                active,
                fullscreen: active.is_some_and(is_fullscreen),
            })
        });
    });
    receiver
}

/// A frame was announced and the interface has not drawn it yet.
static FRAME_PENDING: AtomicBool = AtomicBool::new(false);

/// Ticks once per frame of the screen, for as long as something moves.
///
/// One clock for all the windows: waiting for the screen in each of them would divide the frame
/// rate by their number.
pub fn frames() -> UnboundedReceiver<Instant> {
    let (sender, receiver) = unbounded();
    FRAME_PENDING.store(false, Ordering::Release);
    thread::spawn(move || {
        let mut skipped = 0;
        while !sender.is_closed() {
            surface::wait_for_frame();
            // A late interface skips frames instead of piling them up. The limit covers a frame
            // lost with a previous clock.
            if FRAME_PENDING.swap(true, Ordering::AcqRel) && skipped < 15 {
                skipped += 1;
                continue;
            }
            skipped = 0;
            if sender.unbounded_send(Instant::now()).is_err() {
                return;
            }
        }
    });
    receiver
}

/// Lets [`frames`] announce the next one.
pub fn frame_received() {
    FRAME_PENDING.store(false, Ordering::Release);
}

/// What the pictures behind the panels must show.
#[derive(Debug, Clone, Copy)]
pub enum Watch {
    /// Leaves one more window out of every picture.
    Hide(WindowHandle),
    Start(Panel, ScreenRect),
    Stop(Panel),
}

/// Pictures that changed. `None` when Windows gives none.
pub type Pictures = Vec<(Panel, Option<ScreenImage>)>;

/// Pictures were sent and the interface has not used them yet.
static PICTURES_PENDING: AtomicBool = AtomicBool::new(false);

/// Lets the thread of [`glass`] send the next pictures.
pub fn pictures_received() {
    PICTURES_PENDING.store(false, Ordering::Release);
}

/// Films what lies behind the panels, windows and animated wallpaper included.
pub fn glass() -> (mpsc::Sender<Watch>, UnboundedReceiver<Pictures>) {
    /// Pause between two looks: enough for an animated wallpaper, without redrawing all the time.
    const CALM: Duration = Duration::from_millis(50);

    struct View {
        area: ScreenRect,
        last: Option<ScreenImage>,
        sent: bool,
    }

    let (orders, inbox) = mpsc::channel();
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let mut hidden = Vec::new();
        let mut views: HashMap<Panel, View> = HashMap::new();
        // One for all the panels: Windows does not reliably grant several.
        let mut mirror: Option<Mirror> = None;
        let mut next = None;
        loop {
            // Sleeps until the next order when there is nothing to film.
            let first = if views.is_empty() {
                match inbox.recv() {
                    Ok(order) => Some(order),
                    Err(_) => return,
                }
            } else {
                next.take()
            };
            for order in first.into_iter().chain(inbox.try_iter()) {
                match order {
                    Watch::Hide(window) => {
                        hidden.push(window);
                        if let Some(mirror) = &mut mirror {
                            mirror.hide(&hidden);
                        }
                    }
                    Watch::Start(panel, area) => {
                        if mirror.is_none() {
                            mirror = Mirror::new(&hidden)
                                .inspect_err(|err| tracing::warn!(%err, "No picture for the glass"))
                                .ok();
                        }
                        let view = View {
                            area,
                            last: None,
                            sent: false,
                        };
                        views.insert(panel, view);
                    }
                    Watch::Stop(panel) => {
                        views.remove(&panel);
                    }
                }
            }
            if sender.is_closed() {
                return;
            }
            // The interface sets the pace: a late one gets fewer pictures, not a queue.
            if PICTURES_PENDING.load(Ordering::Acquire) {
                surface::wait_for_frame();
                continue;
            }
            let mut pictures = Vec::new();
            // A panel waiting to open does not wait for the pictures of the others.
            let urgent = views.values().any(|view| !view.sent);
            for (panel, view) in &mut views {
                if urgent && view.sent {
                    continue;
                }
                let image = mirror.as_mut().and_then(|mirror| mirror.look(view.area));
                if !view.sent || (image.is_some() && image != view.last) {
                    view.sent = true;
                    view.last.clone_from(&image);
                    pictures.push((*panel, image));
                }
            }
            if !pictures.is_empty() {
                PICTURES_PENDING.store(true, Ordering::Release);
                if sender.unbounded_send(pictures).is_err() {
                    return;
                }
            }
            // A window dragged behind the glass must not lag in it.
            if is_moving_window() {
                surface::wait_for_frame();
            } else {
                next = inbox.recv_timeout(CALM).ok();
            }
        }
    });
    (orders, receiver)
}

/// Sends what `read` returns whenever it changes, until the interface closes.
fn poll(sender: &UnboundedSender<Event>, pause: Duration, mut read: impl FnMut() -> Event) {
    let mut last = None;
    while !sender.is_closed() {
        let event = read();
        if last.as_ref().is_none_or(|last| !same(last, &event)) {
            last = Some(event.clone());
            if sender.unbounded_send(event).is_err() {
                return;
            }
        }
        thread::sleep(pause);
    }
}

fn same(a: &Event, b: &Event) -> bool {
    match (a, b) {
        (Event::Windows(a), Event::Windows(b)) => a == b,
        (Event::Clock(a), Event::Clock(b)) => a == b,
        (Event::Status(a), Event::Status(b)) => a == b,
        _ => false,
    }
}

/// Takes over Alt+Tab and Alt+Space.
#[allow(clippy::trivially_copy_pass_by_ref)] // Signature required by `Subscription::run_with`.
pub fn shortcuts(&(switcher, search): &(bool, bool)) -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        // Dropping the listener gives the shortcuts back to Windows.
        let (_listener, pressed) = match ShortcutListener::start(ShortcutSet { switcher, search }) {
            Ok(started) => started,
            Err(err) => {
                tracing::error!(%err, "Shortcuts are unavailable");
                return;
            }
        };
        let mut tracker = WindowTracker::default();
        while let Ok(shortcut) = pressed.recv() {
            let windows = match shortcut {
                Shortcut::NextWindow | Shortcut::PreviousWindow => {
                    tracker.list().unwrap_or_default()
                }
                _ => Vec::new(),
            };
            if sender
                .unbounded_send(Event::Shortcut(shortcut, windows))
                .is_err()
            {
                return;
            }
        }
    });
    receiver
}

/// Takes over right-clicks on the empty desktop. Icons keep the menu of Windows.
pub fn desktop_clicks() -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let (_interceptor, clicks) = match RightClickInterceptor::start(true) {
            Ok(started) => started,
            Err(err) => {
                tracing::error!(%err, "The desktop menu is unavailable");
                return;
            }
        };
        while let Ok(click) = clicks.recv() {
            if context_menu::is_desktop_icon_at(click.x, click.y) {
                if let Err(err) = context_menu::show_classic_menu(click.x, click.y) {
                    tracing::warn!(%err, "Could not open the Windows menu");
                }
            } else if sender
                .unbounded_send(Event::DesktopMenu(click.x, click.y))
                .is_err()
            {
                return;
            }
        }
    });
    receiver
}

/// Setting moved by a slider.
#[derive(Debug, Clone, Copy)]
pub enum Level {
    Volume(Volume),
    Brightness(f32),
}

/// Applies slider moves in order, skipping the ones already outdated.
pub fn level_worker() -> mpsc::Sender<Level> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(first) = receiver.recv() {
            let (mut volume, mut brightness) = (None, None);
            for level in std::iter::once(first).chain(receiver.try_iter()) {
                match level {
                    Level::Volume(level) => volume = Some(level),
                    Level::Brightness(level) => brightness = Some(level),
                }
            }
            if let Some(volume) = volume
                && let Err(err) = status::set_volume(volume)
            {
                tracing::warn!(%err, "Could not change the volume");
            }
            if let Some(level) = brightness {
                status::set_brightness(level);
            }
        }
    });
    sender
}

/// Runs `work` on its own thread and only logs a failure.
pub fn run(what: &'static str, work: impl FnOnce() -> rexplorer_core::Result<()> + Send + 'static) {
    thread::spawn(move || {
        if let Err(err) = work() {
            tracing::warn!(%err, what, "Action failed");
        }
    });
}

/// Runs `work` on its own thread and reports its result.
pub fn ask<T: Send + 'static, M: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl Fn(T) -> M + Send + 'static,
) -> Task<M> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let _ = sender.unbounded_send(work());
    });
    Task::run(receiver, done)
}

/// Loads icons one after the other.
pub fn load_icons<M: Send + 'static>(
    sources: Vec<IconSource>,
    done: impl Fn((IconSource, image::Handle)) -> M + Send + 'static,
) -> Task<M> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        for source in sources {
            let icon = match &source {
                IconSource::App(id) => apps::icon(id, ICON_SIZE),
                IconSource::File(path) => apps::file_icon(path, ICON_SIZE),
            };
            match icon {
                Ok(icon) => {
                    let handle = image::Handle::from_rgba(icon.width, icon.height, icon.rgba);
                    if sender.unbounded_send((source, handle)).is_err() {
                        return;
                    }
                }
                Err(err) => tracing::debug!(%err, ?source, "No icon"),
            }
        }
    });
    Task::run(receiver, done)
}
