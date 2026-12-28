//! Background threads feeding the interface, which never waits for Windows itself.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use iced::Task;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::widget::image;
use rexplorer_core::appearance;
use rexplorer_core::config::{self, RexplorerConfig};
use rexplorer_core::context_menu::{self, RightClickInterceptor};
use rexplorer_core::desktop::apps::{self, IconImage};
use rexplorer_core::desktop::capture::{Mirror, ScreenImage};
use rexplorer_core::desktop::carried::{Carried, moving_window};
use rexplorer_core::desktop::icon_cache;
use rexplorer_core::desktop::keyboard::{Shortcut, ShortcutListener, ShortcutSet};
use rexplorer_core::desktop::launchpad::{self, Entry};
use rexplorer_core::desktop::notices::{self, Change};
use rexplorer_core::desktop::status::{self, Battery, Clock, Network, Volume};
use rexplorer_core::desktop::surface::{self, ScreenRect};
use rexplorer_core::desktop::tray::{self, TrayIcon, TrayKey};
use rexplorer_core::desktop::windows::{
    OpenWindow, WindowTracker, active_place, is_fullscreen, reaches, switchable_windows,
};
use rexplorer_core::dwm::WindowHandle;
use rexplorer_core::i18n::Language;
use rexplorer_core::{CoreError, process};

use rexplorer_ui::{is_software, rasterize_svg_rgba};

use crate::app::Panel;
use crate::catalog::IconSource;

/// Pixels of the loaded icons: sharp up to 200 % scaling.
const ICON_SIZE: u32 = 96;
const APPS_SVG: &[u8] = include_bytes!("../assets/apps.svg");

#[derive(Debug, Clone)]
pub enum Event {
    Windows(Snapshot),
    Clock(Clock),
    Status(Status),
    /// The list is the one at the time of the key press, most recently used first.
    Shortcut(Shortcut, Vec<OpenWindow>),
    /// The settings, and whether Windows is dark, which some of them follow.
    Settings(Box<RexplorerConfig>, bool),
    /// Right-click on the empty desktop, in screen pixels.
    DesktopMenu(i32, i32),
    Tray(Vec<(TrayIcon, image::Handle)>),
    Notices(Change),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub windows: Vec<OpenWindow>,
    pub active: Option<WindowHandle>,
    pub fullscreen: bool,
    pub screen: ScreenRect,
    /// A window reaches the place of the dock, see [`watch_dock`].
    pub at_dock: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub battery: Option<Battery>,
    pub network: Network,
    pub volume: Option<Volume>,
}

/// Place of the dock, while it hides for windows.
static DOCK_AREA: Mutex<Option<ScreenRect>> = Mutex::new(None);

/// Has [`Snapshot::at_dock`] tell whether windows reach `area`.
pub fn watch_dock(area: Option<ScreenRect>) {
    if let Ok(mut watched) = DOCK_AREA.lock() {
        *watched = area;
    }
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
    let settings_sender = sender.clone();
    thread::spawn(move || {
        let mut last = RexplorerConfig::default();
        poll(&settings_sender, Duration::from_secs(1), || {
            // A file being edited by hand may be wrong for a while.
            last = config::load().unwrap_or_else(|_| last.clone());
            Event::Settings(Box::new(last.clone()), appearance::is_dark())
        });
    });
    let memory_sender = sender.clone();
    thread::spawn(move || {
        // As soon as the desktop shows, once everything is ready, then from time to time.
        let pauses = [8, 22].into_iter().chain(std::iter::repeat(600));
        for pause in pauses.map(Duration::from_secs) {
            thread::sleep(pause);
            if memory_sender.is_closed() {
                return;
            }
            process::release_memory();
        }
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
            let area = DOCK_AREA.lock().ok().and_then(|area| *area);
            let at_dock =
                area.is_some_and(|area| windows.iter().any(|window| reaches(window.handle, area)));
            Event::Windows(Snapshot {
                at_dock,
                windows,
                active,
                fullscreen: active.is_some_and(is_fullscreen),
                screen: surface::screen(),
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
    tick_when(|| true)
}

/// Ticks once per frame during which the pointer moved.
///
/// A mouse may report a thousand moves per second. Drawing comes after them all, so following each
/// one would freeze the picture.
pub fn pointer_frames() -> UnboundedReceiver<Instant> {
    let mut last = None;
    tick_when(move || {
        let pointer = surface::pointer();
        std::mem::replace(&mut last, pointer) != pointer
    })
}

fn tick_when(mut is_needed: impl FnMut() -> bool + Send + 'static) -> UnboundedReceiver<Instant> {
    let (sender, receiver) = unbounded();
    FRAME_PENDING.store(false, Ordering::Release);
    thread::spawn(move || {
        let mut skipped = 0;
        let mut is_due = false;
        while !sender.is_closed() {
            surface::wait_for_frame();
            is_due |= is_needed();
            if !is_due {
                continue;
            }
            // A late interface skips frames instead of piling them up. The limit covers a frame
            // lost with a previous clock.
            if FRAME_PENDING.swap(true, Ordering::AcqRel) && skipped < 15 {
                skipped += 1;
                continue;
            }
            skipped = 0;
            is_due = false;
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

/// What a panel shows of the screen behind it.
#[derive(Debug)]
struct View {
    area: ScreenRect,
    last: Option<ScreenImage>,
    sent: bool,
    /// The last picture was black.
    was_black: bool,
    /// The same without the window that the user drags.
    still: Option<ScreenImage>,
    /// Where that window is in the picture.
    carried: Option<ScreenRect>,
    /// How many pictures in a row were the same.
    unchanged: u32,
    due: Instant,
}

impl View {
    fn new(area: ScreenRect) -> Self {
        Self {
            area,
            last: None,
            still: None,
            carried: None,
            sent: false,
            was_black: false,
            unchanged: 0,
            due: Instant::now(),
        }
    }

    /// Looks again without delay.
    fn wake(&mut self) {
        self.unchanged = 0;
        self.due = Instant::now();
    }

    /// Keeps `image` and returns `true` when it has something new to show.
    fn take(&mut self, image: Option<&ScreenImage>) -> bool {
        // Really black if it lasts. Otherwise the panel would flash.
        let is_black = image.is_some_and(ScreenImage::is_black);
        if is_black && !std::mem::replace(&mut self.was_black, true) {
            return false;
        }
        self.was_black = is_black;
        let is_new = !self.sent || (image.is_some() && image != self.last.as_ref());
        if is_new {
            self.sent = true;
            self.last = image.cloned();
            self.unchanged = 0;
        } else {
            self.unchanged += 1;
        }
        self.due = Instant::now() + pause(self.unchanged);
        is_new
    }
}

/// Window that the user drags, if any.
#[derive(Debug, Default)]
struct Drag {
    window: Option<WindowHandle>,
    /// `None` for a window that gives no picture, or changes its size: the lenses follow it then.
    carried: Option<Carried>,
    place: Option<ScreenRect>,
}

impl Drag {
    const fn is_going(&self) -> bool {
        self.window.is_some()
    }

    fn follow(
        &mut self,
        mirror: &mut Mirror,
        hidden: &[WindowHandle],
        views: &mut HashMap<Panel, View>,
    ) {
        let window = moving_window();
        if window != self.window {
            self.window = window;
            self.carried = window.and_then(Carried::new);
            if let Some(carried) = &self.carried {
                let mut hidden = hidden.to_vec();
                hidden.push(carried.window());
                mirror.hide(&hidden);
                for view in views.values_mut() {
                    view.still = mirror.look(view.area);
                }
            } else {
                Self::stop(mirror, hidden, views);
            }
        }
        self.place = self.carried.as_ref().and_then(Carried::place);
        if self.place.is_none() && self.carried.take().is_some() {
            Self::stop(mirror, hidden, views);
        }
    }

    /// Gives the window back to the lenses.
    fn stop(mirror: &mut Mirror, hidden: &[WindowHandle], views: &mut HashMap<Panel, View>) {
        mirror.hide(hidden);
        for view in views.values_mut() {
            view.carried = None;
            view.wake();
        }
    }

    fn is_shown(&self, views: &HashMap<Panel, View>) -> bool {
        self.place.is_some_and(|place| {
            views
                .values()
                .any(|view| Carried::reaches(place, view.area))
        })
    }

    /// The picture of `view` with the window in it, when it moved there.
    fn draw(&self, view: &mut View) -> Option<ScreenImage> {
        let (carried, place) = self.carried.as_ref().zip(self.place)?;
        // Once more after it left.
        let was_shown = view
            .carried
            .is_some_and(|former| Carried::reaches(former, view.area));
        if view.carried == Some(place) || !(was_shown || Carried::reaches(place, view.area)) {
            return None;
        }
        let image = carried.over(view.still.as_ref()?, place);
        view.carried = Some(place);
        view.sent = true;
        view.last = Some(image.clone());
        Some(image)
    }
}

/// Films what lies behind the panels, windows and animated wallpaper included.
pub fn glass() -> (mpsc::Sender<Watch>, UnboundedReceiver<Pictures>) {
    let (orders, inbox) = mpsc::channel();
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let mut hidden = Vec::new();
        let mut views: HashMap<Panel, View> = HashMap::new();
        let mut mirror: Option<Mirror> = None;
        let mut next = None;
        let mut place = None;
        let mut drag = Drag::default();
        loop {
            // Sleeps until the next order when there is nothing to film.
            let Ok(first) = next_order(next.take(), &inbox, views.is_empty()) else {
                return;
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
                        views.insert(panel, View::new(area));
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
            // Something moved: only the panels it passes behind are concerned.
            let now = active_place();
            let former = std::mem::replace(&mut place, now);
            if former != now {
                for (_, area) in former.into_iter().chain(now) {
                    let passed = views.values_mut().filter(|view| view.area.overlaps(area));
                    passed.for_each(View::wake);
                }
            }
            if let Some(mirror) = &mut mirror {
                drag.follow(mirror, &hidden, &mut views);
            }
            let start = Instant::now();
            let mut pictures = Vec::new();
            // A panel waiting to open does not wait for the pictures of the others.
            let urgent = views.values().any(|view| !view.sent);
            // Nor does the window that the user drags.
            let is_carrying = drag.is_shown(&views);
            for (panel, view) in &mut views {
                if let Some(image) = drag.draw(view) {
                    pictures.push((*panel, Some(image)));
                    continue;
                }
                let is_late = (urgent || is_carrying) && view.sent;
                if is_late || view.due > Instant::now() {
                    continue;
                }
                let image = mirror.as_mut().and_then(|mirror| {
                    if *panel == Panel::Apps {
                        look_at_desktop(mirror, &hidden, view.area)
                    } else {
                        mirror.look(view.area)
                    }
                });
                view.still.clone_from(&image);
                if view.take(image.as_ref()) {
                    pictures.push((*panel, image));
                }
            }
            if !pictures.is_empty() {
                PICTURES_PENDING.store(true, Ordering::Release);
                if sender.unbounded_send(pictures).is_err() {
                    return;
                }
            }
            let soon = Instant::now() + Duration::from_millis(5);
            if drag.is_going() {
                surface::wait_for_frame();
            } else if views.values().all(|view| view.due > soon) {
                next = inbox.recv_timeout(GLANCE).ok();
            } else if start.elapsed() < Duration::from_millis(3) {
                // Taking a picture already waits for the screen, most of the time.
                surface::wait_for_frame();
            }
        }
    });
    (orders, receiver)
}

/// The desktop without its windows: names of applications could not be read over a white one.
fn look_at_desktop(
    mirror: &mut Mirror,
    hidden: &[WindowHandle],
    area: ScreenRect,
) -> Option<ScreenImage> {
    let mut all = hidden.to_vec();
    all.extend(switchable_windows().unwrap_or_default());
    mirror.hide(&all);
    let image = mirror.look(area);
    mirror.hide(hidden);
    image
}

/// Time between two glances at the place of the active window, far cheaper than a picture.
const GLANCE: Duration = Duration::from_millis(25);

/// Time before the next picture, after some that were all the same. The glass follows every frame of
/// what moves. A still background gets few pictures, as each one makes Windows draw the screen.
fn pause(unchanged: u32) -> Duration {
    /// Pictures at full pace after a change: windows take a moment to slide and fade.
    const LIVELY: u32 = 20;
    const LONGEST: Duration = Duration::from_secs(1);
    /// Without a graphics card, each picture slows everything down.
    const SLOW: Duration = Duration::from_millis(100);

    let shortest = if is_software() { SLOW } else { Duration::ZERO };
    let Some(calm) = unchanged.checked_sub(LIVELY) else {
        return shortest;
    };
    (GLANCE * (2 << (calm / 4).min(6))).clamp(shortest, LONGEST)
}

/// The order already `received`, if any. Otherwise waits for one when `is_idle`.
fn next_order<T>(
    received: Option<T>,
    inbox: &mpsc::Receiver<T>,
    is_idle: bool,
) -> Result<Option<T>, mpsc::RecvError> {
    if received.is_none() && is_idle {
        inbox.recv().map(Some)
    } else {
        Ok(received)
    }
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
        (Event::Settings(a, dark_a), Event::Settings(b, dark_b)) => a == b && dark_a == dark_b,
        _ => false,
    }
}

/// Takes over Alt+Tab, Alt+Space and the Windows key.
#[allow(clippy::trivially_copy_pass_by_ref)] // Signature required by `Subscription::run_with`.
pub fn shortcuts(
    &(switcher, search, windows_key): &(bool, bool, bool),
) -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        // Dropping the listener gives the shortcuts back to Windows.
        let (_listener, pressed) = match ShortcutListener::start(ShortcutSet {
            switcher,
            search,
            windows_key,
        }) {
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

/// Follows the icons that applications put next to the clock.
pub fn tray_icons() -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let icons = match tray::follow() {
            Ok(icons) => icons,
            Err(err) => return tracing::error!(%err, "The icons next to the clock are unavailable"),
        };
        // A picture sent again under the same handle is not loaded twice.
        let mut pictures: HashMap<TrayKey, (Arc<IconImage>, image::Handle)> = HashMap::new();
        while let Ok(icons) = icons.recv() {
            pictures.retain(|key, _| icons.iter().any(|icon| icon.key == *key));
            let shown = icons
                .into_iter()
                .filter_map(|icon| {
                    let pixels = icon.image.clone()?;
                    let kept = pictures.get(&icon.key).filter(|(old, _)| *old == pixels);
                    let handle = if let Some((_, handle)) = kept {
                        handle.clone()
                    } else {
                        let (width, height) = (pixels.width, pixels.height);
                        let handle = image::Handle::from_rgba(width, height, pixels.rgba.clone());
                        pictures.insert(icon.key, (pixels, handle.clone()));
                        handle
                    };
                    Some((icon, handle))
                })
                .collect();
            if sender.unbounded_send(Event::Tray(shown)).is_err() {
                return;
            }
        }
    });
    receiver
}

/// Follows the notifications.
pub fn notices() -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let result =
            notices::follow(|change| sender.unbounded_send(Event::Notices(change)).is_ok());
        if let Err(err) = result {
            tracing::error!(%err, "Notifications are unavailable");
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

/// Loads the icons of all applications: those kept on the disk at once, then the others. The first
/// ones are checked a while later, as an update may have changed them.
pub fn load_app_icons<M: Send + 'static>(
    ids: Vec<String>,
    installed: HashSet<String>,
    done: impl Fn(Vec<(IconSource, image::Handle)>) -> M + Send + 'static,
) -> Task<M> {
    /// One change of the file at a time.
    static SAVING: Mutex<()> = Mutex::new(());
    /// Leaves the start of the session to the rest.
    const CHECK_AFTER: Duration = Duration::from_secs(20);

    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let mut kept: HashMap<String, IconImage> = icon_cache::load().into_iter().collect();
        let mut icons: HashMap<String, image::Handle> = HashMap::new();
        for id in &ids {
            if let Some(icon) = kept.remove(id).filter(|icon| icon.width == ICON_SIZE) {
                icons.insert(id.clone(), to_handle(icon));
            }
        }
        // Applications that are gone leave the file as well.
        let mut is_changed = kept.keys().any(|id| !installed.contains(id));
        drop(kept);
        let ready = icons
            .iter()
            .map(|(id, icon)| (IconSource::App(id.clone()), icon.clone()))
            .collect();
        if sender.unbounded_send(ready).is_err() {
            return;
        }
        let (known, new): (Vec<_>, Vec<_>) = ids.into_iter().partition(|id| icons.contains_key(id));
        let new = load_together(&new, &sender);
        is_changed |= !new.is_empty();
        icons.extend(new);
        if !known.is_empty() {
            thread::sleep(CHECK_AFTER);
        }
        for id in known {
            let Ok(icon) = apps::icon(&id, ICON_SIZE) else {
                continue;
            };
            let is_same = matches!(
                icons.get(&id),
                Some(image::Handle::Rgba { pixels, .. }) if pixels[..] == icon.rgba[..]
            );
            if !is_same {
                is_changed = true;
                let icon = to_handle(icon);
                icons.insert(id.clone(), icon.clone());
                if sender
                    .unbounded_send(vec![(IconSource::App(id), icon)])
                    .is_err()
                {
                    return;
                }
            }
        }
        if !is_changed {
            return;
        }
        let new = icons.iter().filter_map(|(id, icon)| match icon {
            image::Handle::Rgba {
                width,
                height,
                pixels,
                ..
            } => Some((id.as_str(), *width, *height, &pixels[..])),
            _ => None,
        });
        let _saving = SAVING.lock();
        // Only a new application was asked for, maybe: the others stay in the file.
        let mut others = icon_cache::load();
        others.retain(|(id, _)| installed.contains(id) && !icons.contains_key(id));
        let others = others
            .iter()
            .map(|(id, icon)| (id.as_str(), icon.width, icon.height, &icon.rgba[..]));
        if let Err(err) = icon_cache::save(new.chain(others)) {
            tracing::warn!(%err, "Could not keep the icons");
        }
    });
    Task::run(receiver, done)
}

fn to_handle(icon: IconImage) -> image::Handle {
    image::Handle::from_rgba(icon.width, icon.height, icon.rgba)
}

/// Asks Windows for the icons of `ids` on a few threads: most of the time goes in waiting.
fn load_together(
    ids: &[String],
    sender: &UnboundedSender<Vec<(IconSource, image::Handle)>>,
) -> Vec<(String, image::Handle)> {
    const THREADS: usize = 4;
    const AT_ONCE: usize = 6;

    let next = AtomicUsize::new(0);
    let loaded = Mutex::new(Vec::with_capacity(ids.len()));
    thread::scope(|scope| {
        for _ in 0..THREADS.min(ids.len()) {
            scope.spawn(|| {
                loop {
                    let start = next.fetch_add(AT_ONCE, Ordering::Relaxed);
                    let Some(ids) = ids.get(start..) else {
                        return;
                    };
                    let icons: Vec<_> = ids
                        .iter()
                        .take(AT_ONCE)
                        .filter_map(|id| {
                            apps::icon(id, ICON_SIZE)
                                .inspect_err(|err| tracing::debug!(%err, id, "No icon"))
                                .ok()
                                .map(|icon| (id.clone(), to_handle(icon)))
                        })
                        .collect();
                    let ready = icons
                        .iter()
                        .map(|(id, icon)| (IconSource::App(id.clone()), icon.clone()))
                        .collect();
                    if let Ok(mut loaded) = loaded.lock() {
                        loaded.extend(icons);
                    }
                    if sender.unbounded_send(ready).is_err() {
                        return;
                    }
                }
            });
        }
    });
    loaded.into_inner().unwrap_or_default()
}

/// Loads icons one after the other, and hands them over a few at a time: each delivery draws the
/// desktop again.
pub fn load_icons<M: Send + 'static>(
    sources: Vec<IconSource>,
    done: impl Fn(Vec<(IconSource, image::Handle)>) -> M + Send + 'static,
) -> Task<M> {
    const PACE: Duration = Duration::from_millis(60);

    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let mut loaded = Vec::new();
        let mut sent = Instant::now();
        for source in sources {
            let icon = match &source {
                IconSource::AllApps => rasterize_svg_rgba(APPS_SVG, ICON_SIZE)
                    .map(|(rgba, width, height)| IconImage {
                        width,
                        height,
                        rgba,
                    })
                    .ok_or(CoreError::InvalidArgument("icon")),
                IconSource::App(id) => apps::icon(id, ICON_SIZE),
                IconSource::File(path) => apps::file_icon(path, ICON_SIZE),
            };
            match icon {
                Ok(icon) => {
                    loaded.push((source, to_handle(icon)));
                }
                Err(err) => tracing::debug!(%err, ?source, "No icon"),
            }
            if sent.elapsed() >= PACE && !loaded.is_empty() {
                sent = Instant::now();
                if sender.unbounded_send(std::mem::take(&mut loaded)).is_err() {
                    return;
                }
            }
        }
        if !loaded.is_empty() {
            let _ = sender.unbounded_send(loaded);
        }
    });
    Task::run(receiver, done)
}

/// How the user arranged the applications, if they did.
pub fn saved_arrangement() -> Option<Vec<Entry>> {
    launchpad::load().unwrap_or_else(|err| {
        tracing::warn!(%err, "Could not read the arrangement of the applications");
        None
    })
}

/// The icon on `by` times fewer pixels each way: drawn small, the full one would be rough.
pub fn reduced(icon: &image::Handle, by: u32) -> Option<image::Handle> {
    let image::Handle::Rgba {
        width,
        height,
        pixels,
        ..
    } = icon
    else {
        return None;
    };
    let (columns, rows) = (width / by, height / by);
    let mut rgba = Vec::new();
    for (row, column) in (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column))) {
        // Clear pixels have no say in the color.
        let mut sum = [0_u32; 4];
        for (y, x) in (0..by).flat_map(|y| (0..by).map(move |x| (y, x))) {
            let at = usize::try_from(((row * by + y) * width + column * by + x) * 4).ok()?;
            let pixel = pixels.get(at..at + 4)?;
            let alpha = u32::from(pixel[3]);
            for channel in 0..3 {
                sum[channel] += u32::from(pixel[channel]) * alpha;
            }
            sum[3] += alpha;
        }
        let mean = |channel: usize| u8::try_from(sum[channel] / sum[3].max(1)).unwrap_or(u8::MAX);
        let alpha = u8::try_from(sum[3] / (by * by)).unwrap_or(u8::MAX);
        rgba.extend([mean(0), mean(1), mean(2), alpha]);
    }
    Some(image::Handle::from_rgba(columns, rows, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_received_while_idle_is_not_lost() {
        let (orders, inbox) = mpsc::channel();
        orders.send(2).unwrap();
        assert_eq!(next_order(Some(1), &inbox, true), Ok(Some(1)));
        assert_eq!(next_order(None, &inbox, true), Ok(Some(2)));
        assert_eq!(next_order(None, &inbox, false), Ok(None));
    }

    #[test]
    fn a_reduced_icon_keeps_its_colors() {
        let icon = image::Handle::from_rgba(
            2,
            2,
            vec![200, 0, 0, 255, 200, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        let Some(image::Handle::Rgba { pixels, .. }) = reduced(&icon, 2) else {
            panic!("pixels expected");
        };
        assert_eq!(pixels[..], [200, 0, 0, 127]);
    }

    #[test]
    fn a_still_background_gets_fewer_pictures() {
        assert_eq!(pause(0), Duration::ZERO);
        assert!(pause(20) > pause(19));
        assert!(pause(30) > pause(20));
        assert_eq!(pause(400), Duration::from_secs(1));

        let mut view = View::new(ScreenRect::default());
        assert!(view.take(None), "the panel waits for an answer");
        assert!(!view.take(None));
        assert_eq!(view.unchanged, 1);
        view.wake();
        assert_eq!(view.unchanged, 0);
        assert!(view.due <= Instant::now());
    }
}
