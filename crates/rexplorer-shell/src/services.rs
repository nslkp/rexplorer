//! Background threads feeding the interface, which never waits for Windows itself.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use iced::Task;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::widget::image;
use rexplorer_core::context_menu::{self, RightClickInterceptor};
use rexplorer_core::desktop::apps;
use rexplorer_core::desktop::keyboard::{Shortcut, ShortcutListener, ShortcutSet};
use rexplorer_core::desktop::status::{self, Battery, Clock, Network, Volume};
use rexplorer_core::desktop::windows::{OpenWindow, WindowTracker, is_fullscreen};
use rexplorer_core::dwm::WindowHandle;
use rexplorer_core::i18n::Language;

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
