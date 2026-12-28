//! State of the desktop and placement of its windows.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::mouse::{self, ScrollDelta};
use iced::widget::{image, operation};
use iced::{Color, Event as IcedEvent, Point, Size, Subscription, Task, event, theme, window};
use rexplorer_core::config::{self, RexplorerConfig, ShellConfig};
use rexplorer_core::context_menu::{
    self, ActionId, ActionOutcome, ContextMenuMode, ContextTarget, MenuAction, MenuItem,
};
use rexplorer_core::desktop::apps::{self, App, SettingsPage};
use rexplorer_core::desktop::capture::ScreenImage;
use rexplorer_core::desktop::icons;
use rexplorer_core::desktop::keyboard::Shortcut;
use rexplorer_core::desktop::launchpad::Entry;
use rexplorer_core::desktop::notices::{self, Change, Notice};
use rexplorer_core::desktop::status::{self, Clock, Volume};
use rexplorer_core::desktop::surface::{self, Edge, ReservedEdge, ScreenRect};
use rexplorer_core::desktop::tray::{self, TrayClick, TrayIcon, TrayKey};
use rexplorer_core::desktop::windows::{self, OpenWindow};
use rexplorer_core::dwm::{BackdropType, CornerPreference, WindowHandle};
use rexplorer_core::i18n::{Language, ShellStrings};
use rexplorer_core::session;
use rexplorer_ui::{
    BackdropTexture, DesignTokens, SEARCH_INPUT_ID, Spring, Typography, context_menu_size,
    draw_all, draw_once, draw_only, is_software, to_iced_theme, window_effects,
};

use crate::Component;
use crate::catalog::{ALL_APPS, Catalog, DockEntry, IconSource, just_opened, moved};
use crate::dock::Dock;
use crate::launchpad::{self, Action, Launchpad};
use crate::services::{self, Event, Level, Pictures, Snapshot, Status, Watch};
use crate::view;

/// How long the slider wins over the volume read from Windows.
const SLIDER_PRIORITY: Duration = Duration::from_millis(2500);

/// Longest time between pressing and releasing the button in one click.
const SAME_CLICK: Duration = Duration::from_millis(500);

/// A popup opens without its picture after that.
const PICTURE_LIMIT: Duration = Duration::from_millis(150);
/// Time for an emptied window to reach the screen before being hidden. Otherwise it would show its
/// old content for an instant the next time.
const LAST_FRAME: Duration = Duration::from_millis(40);
const WARM_UP: u8 = 3;
/// How many times the picture behind the applications is blurred.
const FROST: usize = 14;

/// How long a new notification stays on the screen.
const TOAST_TIME: Duration = Duration::from_secs(6);
const MAX_TOASTS: usize = 3;

/// How far an icon of the dock is pulled before it moves.
const DRAG_START: f32 = 6.0;
/// Room on each side of the dock for the icons that grow, in logical pixels.
const DOCK_ROOM: f32 = 90.0;

/// Window of the desktop. All are created at start, then shown and hidden, to appear instantly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    Bar,
    Dock,
    /// Name of the dock icon under the pointer.
    Hint,
    Control,
    Search,
    /// Every installed application.
    Apps,
    Switcher,
    Menu,
    /// Every notification.
    Notices,
    /// The new ones, for a moment.
    Toast,
}

impl Panel {
    const fn takes_focus(self) -> bool {
        matches!(
            self,
            Self::Control | Self::Search | Self::Apps | Self::Menu | Self::Notices
        )
    }

    /// Opened on demand, above the other windows.
    const fn is_popup(self) -> bool {
        matches!(
            self,
            Self::Control
                | Self::Search
                | Self::Apps
                | Self::Switcher
                | Self::Menu
                | Self::Notices
                | Self::Toast
        )
    }

    /// Opacity of the tint over the refracted picture: denser where there is text to read.
    const fn tint(self) -> f32 {
        match self {
            Self::Bar | Self::Dock => 0.42,
            Self::Hint => 0.62,
            // Over a picture that is already dark and blurred.
            Self::Apps => 0.3,
            Self::Control
            | Self::Search
            | Self::Switcher
            | Self::Menu
            | Self::Notices
            | Self::Toast => 0.56,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Ready(Panel, u64),
    Service(Event),
    Catalog(Vec<App>),
    Icons(Vec<(IconSource, image::Handle)>),
    Frame(Instant),
    Key(Named),
    Unfocused(window::Id),
    Resized(window::Id),
    ToggleSystemMenu,
    ToggleWindowMenu,
    ToggleControl,
    ToggleSearch,
    Pictures(Pictures),
    /// The picture behind the popup of this number is late.
    OpenAnyway(Panel, u64),
    DockEnter,
    DockLeave,
    DockPress,
    DockMenu,
    /// The left button is up, wherever the pointer went.
    Released,
    MenuAction(ActionId),
    Query(String),
    LaunchResult(usize),
    AppsPress,
    AppsRelease,
    AppsScroll(ScrollDelta),
    /// What is typed as the name of the open folder.
    FolderName(String),
    FolderNamed,
    SwitchTo(usize),
    SetVolume(f32),
    ToggleMute,
    SetBrightness(f32),
    Brightness(Option<f32>),
    OpenSettings(SettingsPage),
    Tray(TrayKey, TrayClick),
    ToggleNotices,
    ToggleQuiet,
    OpenNotice(u32),
    RemoveNotice(u32),
    ClearNotices,
    ToastExpired(u32),
    /// The pointer is over the new notifications, or left them.
    HoldToasts(bool),
}

/// Measures how smooth the animations are, for the debug log.
#[derive(Debug, Default)]
struct Pace {
    started: Option<Instant>,
    last: Option<Instant>,
    frames: u32,
    longest: Duration,
}

impl Pace {
    fn frame(&mut self, now: Instant) {
        let gap = self
            .last
            .replace(now)
            .map(|last| now.saturating_duration_since(last));
        let (Some(started), Some(gap)) = (self.started, gap) else {
            self.started = Some(now);
            return;
        };
        // A long gap is the rest between two animations.
        if gap < Duration::from_millis(500) {
            self.frames += 1;
            self.longest = self.longest.max(gap);
            return;
        }
        let elapsed = now.saturating_duration_since(started).saturating_sub(gap);
        if elapsed > Duration::from_secs(1) {
            tracing::info!(
                per_second = f64::from(self.frames) / elapsed.as_secs_f64(),
                longest_ms = self.longest.as_secs_f64() * 1000.0,
                "Animation pace"
            );
        }
        *self = Self {
            started: Some(now),
            last: Some(now),
            ..Self::default()
        };
    }
}

#[derive(Debug)]
struct PanelWindow {
    id: window::Id,
    /// Set once the window exists.
    native: Option<(WindowHandle, u64)>,
    /// Shared tokens, plus the picture this panel refracts.
    tokens: DesignTokens,
    /// Picture the panel is cut from.
    source: Option<ScreenImage>,
    /// Part of the screen being filmed for this panel.
    filmed: Option<ScreenRect>,
    /// Popup waiting for the picture of what it will cover.
    waiting: bool,
    /// Part of the screen last cut from `source`.
    cut: Option<ScreenRect>,
    /// Popups: 0 closed, 1 open.
    reveal: Spring,
    visible: bool,
    emptied: Option<Instant>,
    /// Its picture is much more blurred than the others.
    is_frosted: bool,
    /// Frames to draw before the opening starts: the first ones of a window are slow.
    warm_up: u8,
}

/// What the open menu acts on.
#[derive(Debug)]
enum MenuOrigin {
    System,
    /// The active window, from its name in the top bar.
    Window(DockEntry),
    Desktop {
        x: i32,
        y: i32,
    },
    Dock(DockEntry),
}

/// Button held down on an icon of the dock, or application brought there from the grid.
#[derive(Debug)]
struct DockDrag {
    icon: IconSource,
    /// Where the button went down.
    from: f32,
    /// From the pointer to the middle of the icon.
    grip: f32,
    /// Not a mere click.
    is_moving: bool,
    is_from_apps: bool,
    /// What was kept in the dock.
    before: Vec<String>,
    /// The pointer left the dock meanwhile.
    is_out: bool,
}

#[allow(clippy::struct_excessive_bools)] // Independent facts.
pub struct Shell {
    pub tokens: DesignTokens,
    pub language: Language,
    pub settings: ShellConfig,
    components: Vec<Component>,
    /// `explorer.exe` is hidden: its shortcuts are ours.
    replaces: bool,
    desktop_menu: bool,
    panels: HashMap<Panel, PanelWindow>,

    bar_edge: Option<ReservedEdge>,
    dock_edge: Option<ReservedEdge>,
    dock_rect: ScreenRect,
    /// Logical width of the window of the dock.
    pub dock_width: f32,
    screen: ScreenRect,
    fullscreen: bool,

    pub clock: Clock,
    pub status: Status,
    pub brightness: Option<f32>,
    levels: mpsc::Sender<Level>,
    glass: mpsc::Sender<Watch>,
    volume_set_at: Option<Instant>,

    pub snapshot: Snapshot,
    pub catalog: Catalog,
    catalog_ready: bool,
    icons: HashMap<IconSource, image::Handle>,
    icons_requested: HashSet<IconSource>,
    pinned: Vec<String>,
    pub dock: Vec<DockEntry>,
    dock_motion: Dock,
    /// The pointer is over the dock, or at the edge of the screen it hides behind.
    dock_called: bool,
    /// Part of the window of the dock that takes the pointer.
    dock_touch: Option<ScreenRect>,
    dock_drag: Option<DockDrag>,
    hovered: Option<usize>,

    pace: Pace,
    popup: Option<Panel>,
    /// Panel closed by a click elsewhere, maybe on the very button that toggles it.
    dismissed: Option<(Panel, Instant)>,
    /// Number of the last opening.
    opening: u64,
    pub query: String,
    pub results: Vec<App>,
    pub selected: usize,
    pub launchpad: Launchpad,
    /// Small icons for the tiles of the folders.
    previews: HashMap<String, image::Handle>,
    apps_background: Option<image::Handle>,
    pub switcher: Vec<OpenWindow>,
    pub menu_items: Vec<MenuItem>,
    menu_origin: MenuOrigin,
    pub menu_generation: u64,

    pub tray: Vec<(TrayIcon, image::Handle)>,
    /// Newest first.
    pub notices: Vec<Notice>,
    /// New ones on the screen, oldest first. Kept while they fade.
    pub toasts: Vec<Notice>,
    toasts_open: bool,
    toasts_held: bool,
}

/// Opens the desktop and runs it until the user quits.
pub fn run(settings: RexplorerConfig, components: Vec<Component>, replaces: bool) -> iced::Result {
    iced::daemon(
        move || Shell::boot(&settings, components.clone(), replaces),
        Shell::update,
        view::panel,
    )
    .title("Rexplorer")
    .theme(|shell: &Shell, _| to_iced_theme(&shell.tokens))
    // Each panel paints its own veil, so that menus can keep transparent corners.
    .style(|shell: &Shell, _| theme::Style {
        background_color: Color::TRANSPARENT,
        text_color: shell.tokens.palette.text_primary,
    })
    .subscription(Shell::subscription)
    // `services::frames` sets the pace. Otherwise each window would wait for the screen in turn.
    .settings(iced::Settings {
        vsync: false,
        ..iced::Settings::default()
    })
    .default_font(Typography::FONT)
    .run()
}

impl Shell {
    #[allow(clippy::too_many_lines)] // Plain list, one short entry per case.
    fn boot(
        settings: &RexplorerConfig,
        components: Vec<Component>,
        replaces: bool,
    ) -> (Self, Task<Message>) {
        let has = |component| components.contains(&component);
        let wanted = [
            (Panel::Bar, has(Component::Bar)),
            (Panel::Dock, has(Component::Dock)),
            (Panel::Hint, has(Component::Dock)),
            (Panel::Control, has(Component::Control)),
            (Panel::Search, has(Component::Search)),
            (Panel::Apps, has(Component::Apps)),
            (Panel::Switcher, has(Component::Switcher)),
            (Panel::Notices, has(Component::Notices)),
            (Panel::Toast, has(Component::Notices)),
            (
                Panel::Menu,
                has(Component::Menu) || has(Component::Bar) || has(Component::Dock),
            ),
        ];
        let tokens = DesignTokens::from_core_config(settings);
        let mut panels = HashMap::new();
        let mut tasks = vec![list_apps()];
        for (panel, _) in wanted.into_iter().filter(|(_, wanted)| *wanted) {
            let (id, opened) = window::open(window::Settings {
                size: Size::new(320.0, 200.0),
                visible: false,
                resizable: false,
                decorations: false,
                transparent: true,
                level: window::Level::AlwaysOnTop,
                exit_on_close_request: false,
                platform_specific: window::settings::PlatformSpecific {
                    skip_taskbar: true,
                    ..window::settings::PlatformSpecific::default()
                },
                ..window::Settings::default()
            });
            panels.insert(
                panel,
                PanelWindow {
                    id,
                    native: None,
                    tokens: panel_tokens(&tokens),
                    source: None,
                    filmed: None,
                    waiting: false,
                    cut: None,
                    reveal: Spring::smooth(0.0),
                    visible: false,
                    emptied: None,
                    is_frosted: panel == Panel::Apps,
                    warm_up: 0,
                },
            );
            tasks.push(
                opened
                    .then(window::raw_id::<Message>)
                    .map(move |raw| Message::Ready(panel, raw)),
            );
        }

        let (glass, pictures) = services::glass();
        tasks.push(Task::run(pictures, Message::Pictures));

        if has(Component::Control) {
            // Known before the first opening, or its row would appear in the middle of it.
            tasks.push(services::ask(status::brightness, Message::Brightness));
        }

        let shell = Self {
            tokens,
            language: settings.interface_language(),
            settings: settings.shell.clone(),
            desktop_menu: follows_right_clicks(&components, settings),
            components,
            replaces,
            panels,
            bar_edge: None,
            dock_edge: None,
            dock_rect: ScreenRect::default(),
            dock_width: 0.0,
            screen: surface::screen(),
            fullscreen: false,
            clock: Clock::default(),
            status: Status::default(),
            brightness: None,
            levels: services::level_worker(),
            glass,
            volume_set_at: None,
            snapshot: Snapshot::default(),
            catalog: Catalog::default(),
            catalog_ready: false,
            icons: HashMap::new(),
            icons_requested: HashSet::new(),
            pinned: Vec::new(),
            dock: Vec::new(),
            dock_motion: Dock::default(),
            dock_called: false,
            dock_touch: None,
            dock_drag: None,
            hovered: None,
            pace: Pace::default(),
            popup: None,
            dismissed: None,
            opening: 0,
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            launchpad: Launchpad::new(),
            previews: HashMap::new(),
            apps_background: None,
            switcher: Vec::new(),
            menu_items: Vec::new(),
            menu_origin: MenuOrigin::System,
            menu_generation: 0,
            tray: Vec::new(),
            notices: Vec::new(),
            toasts: Vec::new(),
            toasts_open: false,
            toasts_held: false,
        };
        (shell, Task::batch(tasks))
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            event::listen_with(on_window_event),
            Subscription::run_with(
                (self.language, self.settings.show_clock_seconds),
                services::watch,
            )
            .map(Message::Service),
        ];
        let shortcuts = (
            self.has(Component::Switcher),
            self.has(Component::Search),
            self.replaces,
        );
        if shortcuts.0 || shortcuts.1 || shortcuts.2 {
            all.push(Subscription::run_with(shortcuts, services::shortcuts).map(Message::Service));
        }
        if self.desktop_menu {
            all.push(Subscription::run(services::desktop_clicks).map(Message::Service));
        }
        if self.has(Component::Tray) {
            all.push(Subscription::run(services::tray_icons).map(Message::Service));
        }
        if self.has(Component::Notices) {
            all.push(Subscription::run(services::notices).map(Message::Service));
        }
        let popup_moving = self
            .panels
            .iter()
            .any(|(panel, window)| self.is_changing(*panel, window));
        if popup_moving || self.dock_motion.is_moving() {
            all.push(Subscription::run(services::frames).map(Message::Frame));
        } else if self.dock_called {
            all.push(Subscription::run(services::pointer_frames).map(Message::Frame));
        }
        Subscription::batch(all)
    }

    pub fn text(&self) -> &'static ShellStrings {
        &self.language.strings().shell
    }

    pub fn has(&self, component: Component) -> bool {
        self.components.contains(&component)
    }

    pub fn panel_of(&self, id: window::Id) -> Option<Panel> {
        self.panels
            .iter()
            .find(|(_, window)| window.id == id)
            .map(|(panel, _)| *panel)
    }

    pub fn is_open(&self, panel: Panel) -> bool {
        self.popup == Some(panel) || (panel == Panel::Toast && self.toasts_open)
    }

    pub fn icon(&self, source: &IconSource) -> Option<&image::Handle> {
        self.icons.get(source)
    }

    pub fn dock_layout(&self) -> crate::dock::Layout {
        self.dock_motion.layout(&self.dock)
    }

    /// Tokens of the glass of `panel`.
    pub fn glass(&self, panel: Panel) -> &DesignTokens {
        self.panels
            .get(&panel)
            .map_or(&self.tokens, |window| &window.tokens)
    }

    /// How far `panel` is open: 0 when there is nothing to draw.
    pub fn reveal(&self, panel: Panel) -> f32 {
        self.panels
            .get(&panel)
            .filter(|window| window.visible)
            .map_or(0.0, |window| window.reveal.value)
    }

    fn is_changing(&self, panel: Panel, window: &PanelWindow) -> bool {
        window.visible
            && panel.is_popup()
            && (window.reveal.is_animating()
                || !self.is_open(panel)
                || (panel == Panel::Apps && self.launchpad.is_moving()))
    }

    pub fn hint(&self) -> &str {
        self.hovered
            .and_then(|index| self.dock.get(index))
            .map_or("", |entry| &entry.label)
    }

    #[allow(clippy::too_many_lines)] // Plain list, one short entry per case.
    fn update(&mut self, message: Message) -> Task<Message> {
        if !matches!(message, Message::Frame(_)) {
            draw_all();
        }
        match message {
            Message::Ready(panel, raw) => return self.on_ready(panel, raw),
            Message::Service(event) => return self.on_service(event),
            // Read again each time the grid opens: most often nothing was installed since.
            Message::Catalog(apps) if self.catalog_ready && self.catalog.is_same(&apps) => {}
            Message::Catalog(apps) => {
                self.catalog = Catalog::new(apps);
                self.catalog_ready = true;
                self.pinned = self.catalog.pinned(self.settings.dock_apps.as_deref());
                return Task::batch([
                    self.arrange_apps(),
                    self.refresh_dock(),
                    self.refresh_results(),
                ]);
            }
            Message::Icons(icons) => {
                for (source, _) in &icons {
                    if let IconSource::App(id) = source {
                        self.previews.remove(id);
                    }
                }
                self.icons.extend(icons);
                self.refresh_previews();
            }
            Message::Frame(now) => {
                services::frame_received();
                self.pace.frame(now);
                let hovered = self.hovered;
                let arranged = self.drag_in_dock();
                self.follow_pointer();
                self.dock_motion.tick(now);
                // Over the dock, the pages have nothing to do with it.
                let pointer = self
                    .pointer_in_apps()
                    .filter(|_| self.dock_motion.held().is_none());
                self.launchpad.tick(now, pointer);
                self.animate_popups(now);
                self.limit_drawing(self.hovered != hovered);
                self.draw_moving_panels();
                self.shape_dock();
                return arranged;
            }
            Message::Key(key) => return self.on_key(key),
            // The switcher never has the keyboard; the other popups close with it.
            Message::Unfocused(id) => {
                if let Some(panel) = self.panel_of(id).filter(|panel| self.is_open(*panel)) {
                    tracing::info!(?panel, "Closed: the keyboard went elsewhere");
                    self.dismissed = Some((panel, Instant::now()));
                    return self.close_popup();
                }
            }
            Message::Resized(id) => {
                if let Some((_, raw)) = self
                    .panel_of(id)
                    .and_then(|panel| self.panels[&panel].native)
                {
                    window_effects::refresh_transparency(raw);
                }
            }
            Message::ToggleSystemMenu => {
                if self.is_open(Panel::Menu) {
                    return self.close_popup();
                }
                if matches!(self.menu_origin, MenuOrigin::System)
                    && self.was_just_dismissed(Panel::Menu)
                {
                    return Task::none();
                }
                return self.open_system_menu();
            }
            Message::ToggleWindowMenu => {
                if self.is_open(Panel::Menu) {
                    return self.close_popup();
                }
                if matches!(self.menu_origin, MenuOrigin::Window(_))
                    && self.was_just_dismissed(Panel::Menu)
                {
                    return Task::none();
                }
                return self.open_window_menu();
            }
            Message::ToggleControl => return self.toggle(Panel::Control),
            Message::ToggleSearch => return self.toggle(Panel::Search),
            Message::Pictures(pictures) => {
                services::pictures_received();
                return Task::batch(
                    pictures
                        .into_iter()
                        .map(|(panel, image)| self.on_picture(panel, image))
                        .collect::<Vec<_>>(),
                );
            }
            Message::OpenAnyway(panel, opening) => {
                if opening == self.opening || panel == Panel::Toast {
                    return self.show_popup(panel);
                }
            }
            Message::DockEnter => {
                self.dock_called = true;
                if let Some(drag) = &mut self.dock_drag {
                    drag.is_out = false;
                }
                self.follow_windows();
                self.follow_pointer();
            }
            Message::DockLeave => match &mut self.dock_drag {
                Some(drag) if !drag.is_from_apps => drag.is_out = true,
                _ => self.quit_dock(),
            },
            Message::Released => return self.release_dock(),
            Message::DockPress => return self.press_dock(),
            Message::DockMenu => {
                self.follow_pointer();
                return self.open_dock_menu();
            }
            Message::MenuAction(action) => return self.on_menu(&action),
            Message::Query(query) => {
                self.query = query;
                if self.is_open(Panel::Apps) {
                    let found = (!self.query.trim().is_empty())
                        .then(|| self.catalog.search(&self.query, usize::MAX));
                    self.launchpad.find(found);
                    return Task::none();
                }
                return self.refresh_results();
            }
            Message::LaunchResult(index) => return self.launch_result(index),
            Message::AppsPress => {
                if let Some(point) = self.pointer_in_apps().filter(|_| self.is_open(Panel::Apps)) {
                    self.launchpad.press(point);
                }
            }
            Message::AppsRelease if self.is_open(Panel::Apps) => {
                if self
                    .dock_drag
                    .as_ref()
                    .is_some_and(|drag| drag.is_from_apps)
                {
                    return self.release_dock();
                }
                let action = self.launchpad.release();
                self.refresh_previews();
                return self.on_apps(action);
            }
            Message::AppsScroll(delta) => {
                // Lines of a wheel, or pixels of a touchpad.
                let (x, y) = match delta {
                    ScrollDelta::Lines { x, y } => (x, y),
                    ScrollDelta::Pixels { x, y } => (x / 60.0, y / 60.0),
                };
                let amount = if x.abs() > y.abs() { x } else { y };
                self.launchpad.wheel(-amount, Instant::now());
            }
            Message::FolderName(name) => self.launchpad.name_folder(name),
            Message::FolderNamed => {
                self.launchpad.end_naming();
                return operation::focus(SEARCH_INPUT_ID);
            }
            Message::SwitchTo(index) if self.is_open(Panel::Switcher) => {
                self.selected = index;
                return self.confirm_switch();
            }
            Message::AppsRelease | Message::SwitchTo(_) => {}
            Message::SetVolume(level) => self.set_volume(Volume {
                level,
                muted: false,
            }),
            Message::ToggleMute => {
                if let Some(volume) = self.status.volume {
                    self.set_volume(Volume {
                        muted: !volume.muted,
                        ..volume
                    });
                }
            }
            Message::SetBrightness(level) => {
                self.brightness = Some(level);
                let _ = self.levels.send(Level::Brightness(level));
            }
            Message::Brightness(level) => {
                self.brightness = level;
                if self.is_open(Panel::Control) {
                    self.place(Panel::Control);
                }
            }
            Message::OpenSettings(page) => {
                services::run("open settings", move || apps::open_settings(page));
                return self.close_popup();
            }
            Message::Tray(key, click) => {
                if let Some((icon, _)) = self.tray.iter().find(|(icon, _)| icon.key == key) {
                    tray::click(icon, click);
                }
            }
            Message::ToggleNotices => return self.toggle(Panel::Notices),
            Message::ToggleQuiet => self.toggle_quiet(),
            Message::OpenNotice(id) => return self.open_notice(id),
            Message::RemoveNotice(id) => {
                self.notices.retain(|notice| notice.id != id);
                self.place(Panel::Notices);
                services::run("remove a notification", move || notices::remove(id));
            }
            Message::ClearNotices => {
                self.notices.clear();
                services::run("remove the notifications", notices::clear);
                return self.close_popup();
            }
            Message::ToastExpired(id) if self.toasts_held => return expire(id),
            Message::ToastExpired(id) => self.drop_toast(id),
            Message::HoldToasts(held) => self.toasts_held = held,
        }
        Task::none()
    }

    fn on_ready(&mut self, panel: Panel, raw: u64) -> Task<Message> {
        let Some(handle) = isize::try_from(raw).ok().and_then(WindowHandle::from_raw) else {
            return Task::none();
        };
        if let Some(window) = self.panels.get_mut(&panel) {
            window.native = Some((handle, raw));
        }
        surface::make_shell_window(handle, panel.takes_focus());
        let _ = self.glass.send(Watch::Hide(handle));
        let mut tokens = self.tokens.clone();
        // The glass draws its own shape and its own blur.
        tokens.glass.backdrop = BackdropType::None;
        tokens.glass.corners = CornerPreference::DoNotRound;
        if let Err(err) = window_effects::apply_to_raw_id(raw, &tokens) {
            tracing::warn!(%err, ?panel, "Could not apply the window material");
        }

        match panel {
            Panel::Bar => {
                self.bar_edge = reserve(handle, Edge::Top);
                self.place(Panel::Bar);
                self.uncover_icons();
            }
            Panel::Dock => {
                self.reserve_dock();
                self.place(Panel::Dock);
            }
            // Ahead of time, so that they open over their background.
            Panel::Apps if self.components != [Component::Apps] => {
                self.film(Panel::Apps, Some(self.screen));
            }
            // Alone, these have no button to open them.
            Panel::Control if !self.has(Component::Bar) => return self.toggle(Panel::Control),
            Panel::Notices if self.components == [Component::Notices] => {
                return self.toggle(Panel::Notices);
            }
            Panel::Search if self.components == [Component::Search] => {
                return self.toggle(Panel::Search);
            }
            Panel::Apps if self.components == [Component::Apps] => {
                return self.toggle(Panel::Apps);
            }
            _ => {}
        }
        Task::none()
    }

    /// Leaves none of the icons of the desktop under the bar or the dock.
    fn uncover_icons(&self) {
        // Next to `explorer.exe`, the desktop is not ours to arrange.
        if !self.replaces {
            return;
        }
        services::run("move the desktop icons", || {
            // Windows places them again a while after the session opens or the screen changes.
            for pause in [2, 6, 12] {
                std::thread::sleep(Duration::from_secs(pause));
                let moved = icons::uncover()?;
                if moved > 0 {
                    tracing::info!(moved, "Moved the desktop icons that were covered");
                }
            }
            Ok(())
        });
    }

    /// Takes up what was changed in the settings while the desktop runs.
    fn follow_settings(&mut self, settings: &RexplorerConfig) -> Task<Message> {
        let mut tokens = DesignTokens::from_core_config(settings);
        // Not part of the settings.
        tokens.backdrop = self.tokens.backdrop.take();
        for (panel, window) in &mut self.panels {
            let backdrop = window.tokens.backdrop.take();
            window.tokens = panel_tokens(&tokens);
            if tokens.glass.enabled && backdrop.is_some() {
                window.tokens.glass.elevated_opacity = panel.tint();
                window.tokens.backdrop = backdrop;
            }
        }
        self.tokens = tokens;
        self.language = settings.interface_language();
        self.desktop_menu = follows_right_clicks(&self.components, settings);
        let resized = self.settings.top_bar_height != settings.shell.top_bar_height;
        let pinned = self.settings.dock_apps != settings.shell.dock_apps;
        let hides = self.settings.dock_hides != settings.shell.dock_hides;
        self.settings = settings.shell.clone();
        if hides {
            self.leave_dock();
            self.follow_windows();
            self.reserve_dock();
            self.place(Panel::Dock);
        }
        if resized {
            self.place(Panel::Bar);
        }
        if pinned && self.catalog_ready {
            self.pinned = self.catalog.pinned(self.settings.dock_apps.as_deref());
            return self.refresh_dock();
        }
        Task::none()
    }

    fn on_service(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Windows(snapshot) => {
                let fullscreen = snapshot.fullscreen;
                let resized = snapshot.screen != self.screen;
                self.screen = snapshot.screen;
                self.snapshot = snapshot;
                self.follow_windows();
                if fullscreen != self.fullscreen || resized {
                    self.fullscreen = fullscreen;
                    self.leave_dock();
                    self.place(Panel::Bar);
                    self.place(Panel::Dock);
                    if self.is_open(Panel::Apps) {
                        self.raise_apps();
                    }
                }
                let mut tasks = vec![self.refresh_dock()];
                if resized {
                    self.uncover_icons();
                    // Its place no longer makes sense.
                    tasks.push(self.close_popup());
                }
                return Task::batch(tasks);
            }
            Event::Clock(clock) => self.clock = clock,
            Event::Status(mut status) => {
                let dragging = self
                    .volume_set_at
                    .is_some_and(|at| at.elapsed() < SLIDER_PRIORITY);
                if dragging {
                    status.volume = self.status.volume;
                }
                self.status = status;
                if self.is_open(Panel::Control) {
                    self.place(Panel::Control);
                }
            }
            Event::Settings(settings, _) => return self.follow_settings(&settings),
            Event::DesktopMenu(x, y) => return self.open_desktop_menu(x, y),
            Event::Shortcut(Shortcut::Search, _) => return self.toggle(Panel::Search),
            Event::Shortcut(Shortcut::Apps, _) => {
                let has_apps = self.has(Component::Apps);
                return self.toggle(if has_apps { Panel::Apps } else { Panel::Search });
            }
            Event::Shortcut(Shortcut::Control, _) => return self.toggle(Panel::Control),
            Event::Shortcut(Shortcut::Notices, _) => return self.toggle(Panel::Notices),
            Event::Shortcut(Shortcut::Settings, _) => {
                services::run("settings", || apps::open_settings(SettingsPage::Home));
            }
            Event::Shortcut(Shortcut::Files, _) => services::run("files", apps::open_files),
            Event::Tray(icons) => self.tray = icons,
            Event::Notices(Change::New(notice)) => return self.show_toast(notice),
            Event::Notices(Change::All(all)) => {
                self.notices = all;
                self.place(Panel::Notices);
                if self.is_open(Panel::Notices) {
                    return self.request_notice_icons();
                }
            }
            Event::Shortcut(Shortcut::ConfirmWindow, _) => {
                if self.is_open(Panel::Switcher) {
                    return self.confirm_switch();
                }
            }
            Event::Shortcut(Shortcut::CancelSwitch, _) => {
                if self.is_open(Panel::Switcher) {
                    return self.close_popup();
                }
            }
            Event::Shortcut(shortcut, open) => {
                return self.switch(shortcut == Shortcut::NextWindow, open);
            }
        }
        Task::none()
    }

    fn on_key(&mut self, key: Named) -> Task<Message> {
        match (self.popup, key) {
            (Some(Panel::Switcher) | None, _) => {}
            (Some(Panel::Apps), Named::Escape) if self.launchpad.is_searching() => {
                self.query.clear();
                self.launchpad.find(None);
                // Escape also takes the keyboard away from the field.
                return operation::focus(SEARCH_INPUT_ID);
            }
            (Some(Panel::Apps), key) => {
                let action = self.launchpad.key(key);
                if self.launchpad.is_naming() {
                    return Task::none();
                }
                return self.on_apps(action);
            }
            (Some(_), Named::Escape) => return self.close_popup(),
            (Some(Panel::Search), Named::Enter) => return self.launch_result(self.selected),
            (Some(Panel::Search), Named::ArrowDown) => {
                self.selected = (self.selected + 1).min(self.results.len().saturating_sub(1));
            }
            (Some(Panel::Search), Named::ArrowUp) => {
                self.selected = self.selected.saturating_sub(1);
            }
            _ => {}
        }
        Task::none()
    }

    // ---- Placement ----

    /// Moves `panel` to its place, showing it if needed.
    fn place(&mut self, panel: Panel) {
        let Some((handle, _)) = self.panels.get(&panel).and_then(|window| window.native) else {
            return;
        };
        // Still waiting for the picture behind it.
        if panel.is_popup()
            && self
                .panels
                .get(&panel)
                .is_none_or(|window| window.waiting || !window.visible)
        {
            return;
        }
        let Some(rect) = self.rect_of(panel, handle) else {
            self.film(panel, None);
            return surface::hide(handle);
        };
        match panel {
            Panel::Bar => self.film(panel, Some(rect)),
            Panel::Dock => {
                // The labels of the icons share this picture.
                let label = to_pixels(view::HINT_HEIGHT, surface::scale(handle));
                let above = label.min(rect.y - self.screen.y);
                self.film(
                    panel,
                    Some(ScreenRect {
                        y: rect.y - above,
                        height: rect.height + above,
                        ..rect
                    }),
                );
            }
            _ => {}
        }
        if let Some(window) = self.panels.get_mut(&panel) {
            if panel.is_popup() && window.cut == Some(rect) {
                // Already there. Placing it again would disturb its animation.
                return;
            }
            window.refract(panel, rect, panel == Panel::Hint);
        }

        // The windowing layer may have put its own style back.
        surface::make_shell_window(handle, panel.takes_focus());
        if let Err(err) = surface::show_at(handle, rect) {
            tracing::warn!(%err, ?panel, "Could not place the window");
        }
        if panel == Panel::Dock {
            self.shape_dock();
        }
    }

    /// Where `panel` goes, or `None` when it has nothing to show.
    #[allow(clippy::too_many_lines)] // One short case per panel.
    fn rect_of(&mut self, panel: Panel, handle: WindowHandle) -> Option<ScreenRect> {
        let scale = surface::scale(handle);
        let px = |logical: f32| to_pixels(logical, scale);
        let area = surface::work_area();
        let sized = |size: Size| ScreenRect {
            width: px(size.width),
            height: px(size.height),
            ..ScreenRect::default()
        };
        let centered = |outer: ScreenRect, width: i32| outer.x + (outer.width - width) / 2;

        Some(match panel {
            Panel::Bar | Panel::Dock if self.fullscreen => return None,
            Panel::Bar => {
                #[allow(clippy::cast_precision_loss)] // A few dozen pixels.
                let height = px(self.settings.top_bar_height.clamp(24, 96) as f32);
                self.bar_edge.as_ref().map_or(
                    ScreenRect {
                        height,
                        ..self.screen
                    },
                    |edge| edge.resize(height),
                )
            }
            Panel::Dock => {
                if self.dock.is_empty() {
                    return None;
                }
                // Maximized windows stop right above the dock, unless it hides for them.
                let strip = self.dock_edge.as_ref().map_or(area, |edge| {
                    edge.resize(px(view::DOCK_HEIGHT + view::DOCK_MARGIN))
                });
                // The window goes over them, which leaves room for the icons to grow.
                let height = px(view::DOCK_STRIP);
                let width = px(self.dock_motion.resting_width());
                // Drawing the whole width of the screen would be slower, and resizing the window
                // for each icon too.
                let step = strip.width / 4;
                let room = width + 2 * px(DOCK_ROOM);
                let outer = (room + step - 1) / step.max(1) * step;
                let outer = outer.min(strip.width);
                self.dock_rect = ScreenRect {
                    x: centered(strip, outer),
                    y: strip.y + strip.height - height,
                    width: outer,
                    height,
                };
                services::watch_dock(self.settings.dock_hides.then(|| ScreenRect {
                    x: centered(self.dock_rect, width),
                    y: self.dock_rect.y + px(view::DOCK_TOP),
                    width,
                    height: px(view::DOCK_HEIGHT),
                }));
                #[allow(clippy::cast_precision_loss)] // Screen widths are small numbers.
                {
                    self.dock_width = self.dock_rect.width as f32 / scale;
                }
                self.dock_rect
            }
            Panel::Hint => {
                let index = self.hovered?;
                // Same size for every label: resizing a window costs a few frames.
                let size = sized(Size::new(view::HINT_WIDTH, view::HINT_HEIGHT));
                let slot = self.dock_slot(index, scale);
                ScreenRect {
                    x: centered(slot, size.width),
                    y: slot.y - size.height,
                    ..size
                }
                .kept_inside(self.screen)
            }
            Panel::Control => {
                let size = sized(view::control_size(self));
                let x = if self.language.is_right_to_left() {
                    area.x + px(8.0)
                } else {
                    area.x + area.width - size.width - px(8.0)
                };
                ScreenRect {
                    x,
                    y: area.y + px(8.0),
                    ..size
                }
            }
            Panel::Notices | Panel::Toast => {
                let size = sized(if panel == Panel::Toast {
                    view::toast_size(self)
                } else {
                    view::notices_size(self)
                });
                let x = if self.language.is_right_to_left() {
                    area.x + px(8.0)
                } else {
                    area.x + area.width - size.width - px(8.0)
                };
                ScreenRect {
                    x,
                    y: area.y + px(8.0),
                    ..size
                }
            }
            Panel::Search => {
                let size = sized(view::search_size(self));
                ScreenRect {
                    x: centered(area, size.width),
                    y: area.y + area.height / 5,
                    ..size
                }
            }
            // Taller than the screen by a line nobody sees. Graphics drivers take a window of its
            // exact size for a game and give it the whole screen, which flashes each time another
            // window shows above.
            Panel::Apps => ScreenRect {
                height: self.screen.height + 1,
                ..self.screen
            },
            Panel::Switcher => {
                let size = sized(view::switcher_size(self.switcher.len()));
                ScreenRect {
                    x: centered(self.screen, size.width),
                    y: (self.screen.height - size.height) / 2,
                    ..size
                }
            }
            Panel::Menu => self.menu_rect(scale),
        })
    }

    fn menu_rect(&self, scale: f32) -> ScreenRect {
        let area = surface::work_area();
        let size = context_menu_size(&self.menu_items);
        let (width, height) = (to_pixels(size.width, scale), to_pixels(size.height, scale));
        let (x, y) = match &self.menu_origin {
            MenuOrigin::System if self.language.is_right_to_left() => {
                (area.x + area.width - width, area.y)
            }
            MenuOrigin::System => (area.x, area.y),
            // Under the name, next to the logo.
            MenuOrigin::Window(_) => {
                let start = to_pixels(view::BAR_NAME_X, scale);
                if self.language.is_right_to_left() {
                    (area.x + area.width - width - start, area.y)
                } else {
                    (area.x + start, area.y)
                }
            }
            MenuOrigin::Desktop { x, y } => (*x, *y),
            MenuOrigin::Dock(entry) => {
                let index = self.dock.iter().position(|other| other.icon == entry.icon);
                let slot = self.dock_slot(index.unwrap_or_default(), scale);
                (slot.x + (slot.width - width) / 2, slot.y - height)
            }
        };
        ScreenRect {
            x,
            y,
            width,
            height,
        }
        .kept_inside(self.screen)
    }

    fn dock_slot(&self, index: usize, scale: f32) -> ScreenRect {
        let center = self
            .dock
            .get(index)
            .map_or(0.0, |entry| self.dock_motion.resting_center(&entry.icon));
        ScreenRect {
            x: self.dock_rect.x + to_pixels(self.dock_width / 2.0 + center, scale),
            width: 0,
            ..self.dock_rect
        }
    }

    /// Takes the room of the dock on the screen, or leaves it to windows when the dock hides.
    fn reserve_dock(&mut self) {
        let native = self
            .panels
            .get(&Panel::Dock)
            .and_then(|window| window.native);
        self.dock_edge = native
            .filter(|_| !self.settings.dock_hides)
            .and_then(|(handle, _)| reserve(handle, Edge::Bottom));
    }

    pub fn dock_away(&self) -> f32 {
        self.dock_motion.away()
    }

    /// Hides the dock while a window reaches it, unless the user is using it.
    fn follow_windows(&mut self) {
        let has_menu = self.is_open(Panel::Menu) && matches!(self.menu_origin, MenuOrigin::Dock(_));
        let hidden =
            self.settings.dock_hides && self.snapshot.at_dock && !self.dock_called && !has_menu;
        // Always there under the applications.
        let hidden = hidden && !self.is_open(Panel::Apps);
        if hidden != self.dock_motion.is_hidden() {
            self.dock_motion.hide(hidden);
            self.shape_dock();
        }
    }

    /// Leaves the pointer to the windows around the dock.
    fn shape_dock(&mut self) {
        let Some((handle, _)) = self
            .panels
            .get(&Panel::Dock)
            .and_then(|window| window.native)
        else {
            return;
        };
        let is_busy = self.hovered.is_some() || self.dock_motion.is_moving();
        let scale = surface::scale(handle);
        let half = self.dock_motion.resting_width() / 2.0;
        // Nothing is drawn outside of it either, so it only gets smaller once all is still.
        let (half, top) = if is_busy {
            // Room for the icons that grow and bounce.
            (half + DOCK_ROOM, 0.0)
        } else if self.dock_motion.is_hidden() {
            // Only the edge of the screen, where the pointer calls it back.
            (half + view::EDGE, view::DOCK_STRIP - 2.0)
        } else {
            (half + view::EDGE, view::DOCK_TOP - view::EDGE)
        };
        let top = to_pixels(top, scale);
        let area = ScreenRect {
            x: to_pixels(self.dock_width / 2.0 - half, scale),
            y: top,
            width: to_pixels(2.0 * half, scale),
            // Down to the edge of the screen, where the pointer stops.
            height: self.dock_rect.height - top,
        };
        if self.dock_touch.replace(area) != Some(area) {
            surface::set_touch_area(handle, area);
        }
    }

    /// Films `area` behind `panel`, or stops.
    fn film(&mut self, panel: Panel, area: Option<ScreenRect>) {
        // Hidden by the applications, or over their still background.
        let is_covered = matches!(panel, Panel::Bar | Panel::Dock) && self.is_open(Panel::Apps);
        let area = area.filter(|_| !is_covered);
        let Some(window) = self.panels.get_mut(&panel) else {
            return;
        };
        if !self.tokens.glass.enabled || window.filmed == area {
            return;
        }
        window.filmed = area;
        let _ = self
            .glass
            .send(area.map_or(Watch::Stop(panel), |area| Watch::Start(panel, area)));
    }

    fn on_picture(&mut self, panel: Panel, image: Option<ScreenImage>) -> Task<Message> {
        let hovered = self.hovered.is_some();
        let Some(window) = self.panels.get_mut(&panel) else {
            return Task::none();
        };
        // Taken before the panel moved.
        if window.filmed.is_none()
            || image
                .as_ref()
                .is_some_and(|i| Some(i.area) != window.filmed)
        {
            return Task::none();
        }
        window.source.clone_from(&image);
        if panel == Panel::Apps {
            // A still background: filming the whole screen would slow the icons down.
            self.apps_background = image.as_ref().map(|image| {
                let image = frosted(image);
                image::Handle::from_rgba(image.width, image.height, image.rgba.to_vec())
            });
            self.film(panel, None);
            if !self.is_open(panel) {
                return Task::none();
            }
            if self.panels[&panel].waiting {
                return self.show_popup(panel);
            }
            if let Some(window) = self.panels.get_mut(&panel)
                && let Some(rect) = window.cut
            {
                window.refract(panel, rect, true);
            }
            self.blend_dock();
            return Task::none();
        }
        if window.waiting {
            return self.show_popup(panel);
        }
        if let Some(rect) = window.cut {
            window.refract(panel, rect, true);
        }
        if panel == Panel::Dock
            && let Some(hint) = self.panels.get_mut(&Panel::Hint)
        {
            hint.source = image;
            if let Some(rect) = hint.cut.filter(|_| hovered) {
                hint.refract(Panel::Hint, rect, true);
            }
        }
        Task::none()
    }

    /// Opens `panel` as soon as the picture of what it will cover is taken.
    fn open(&mut self, panel: Panel) -> Task<Message> {
        if let Some(previous) = self.popup.take() {
            self.fade(previous);
        }
        self.leave_dock();
        self.popup = Some(panel);
        self.opening += 1;
        // Both go to the same corner.
        if matches!(panel, Panel::Control | Panel::Notices) && self.toasts_open {
            self.close_toasts();
        }
        self.prepare(panel)
    }

    /// Takes the picture behind `panel`, that is already said to be open.
    fn prepare(&mut self, panel: Panel) -> Task<Message> {
        let opening = self.opening;
        let Some((handle, _)) = self.panels.get(&panel).and_then(|window| window.native) else {
            return Task::none();
        };
        let Some(mut area) = self.rect_of(panel, handle) else {
            return Task::none();
        };
        if matches!(
            panel,
            Panel::Search | Panel::Control | Panel::Notices | Panel::Toast
        ) {
            // These grow downwards while open.
            let largest = to_pixels(view::POPUP_MAX_HEIGHT, surface::scale(handle));
            area.height = area
                .height
                .max(largest)
                .min(self.screen.y + self.screen.height - area.y);
        }
        if let Some(window) = self.panels.get_mut(&panel) {
            window.waiting = true;
            window.filmed = None;
            if panel != Panel::Apps {
                window.source = None;
            }
        }
        let mut focused = Task::none();
        if panel == Panel::Apps {
            // Still empty, but it has the keyboard at once: what is typed right after the Windows
            // key is searched.
            surface::make_shell_window(handle, true);
            if let Err(err) = surface::show_at(handle, area) {
                tracing::warn!(%err, "Could not place the applications");
            }
            surface::focus(handle);
            focused = operation::focus(SEARCH_INPUT_ID);
            area = self.screen;
        }
        if !self.tokens.glass.enabled {
            return self.show_popup(panel);
        }
        self.film(panel, Some(area));
        // The background of the last time serves until the new one, most often the same.
        if panel == Panel::Apps && self.apps_background.is_some() {
            return Task::batch([focused, self.show_popup(panel)]);
        }
        let limit = services::ask(
            || std::thread::sleep(PICTURE_LIMIT),
            move |()| Message::OpenAnyway(panel, opening),
        );
        Task::batch([focused, limit])
    }

    fn show_popup(&mut self, panel: Panel) -> Task<Message> {
        let open = self.is_open(panel);
        let Some(window) = self
            .panels
            .get_mut(&panel)
            .filter(|window| open && window.waiting)
        else {
            return Task::none();
        };
        window.waiting = false;
        window.cut = None;
        window.emptied = None;
        if !window.visible {
            window.visible = true;
            window.warm_up = WARM_UP;
            window.reveal.snap_to(0.0);
        }
        // Reopened while closing, it goes on from where it is.
        window.reveal = Spring::new(window.reveal.value, 260.0, 31.0);
        window.reveal.set_target(1.0);
        let native = window.native;
        self.place(panel);
        if panel == Panel::Apps {
            self.blend_dock();
            return Task::none();
        }
        if panel.takes_focus()
            && let Some((handle, _)) = native
        {
            surface::focus(handle);
        }
        if panel == Panel::Search {
            return operation::focus(SEARCH_INPUT_ID);
        }
        Task::none()
    }

    /// Starts closing `panel`. [`Self::animate_popups`] hides it at the end.
    fn fade(&mut self, panel: Panel) {
        if self
            .panels
            .get(&panel)
            .is_some_and(|window| !window.visible)
        {
            self.film(panel, None);
            if panel == Panel::Apps
                && let Some((handle, _)) = self.panels[&panel].native
            {
                surface::hide(handle);
            }
        }
        if panel == Panel::Apps {
            self.save_apps();
            self.unblend_dock();
        }
        if let Some(window) = self.panels.get_mut(&panel) {
            window.waiting = false;
            let current = window.reveal.value;
            window.warm_up = 0;
            // Critically damped, and gone in about a third of a second.
            window.reveal = Spring::new(current, 300.0, 35.0);
            window.reveal.set_target(0.0);
        }
    }

    fn animate_popups(&mut self, now: Instant) {
        let (open, toasts_open) = (self.popup, self.toasts_open);
        let mut closed = Vec::new();
        for (panel, window) in &mut self.panels {
            if !panel.is_popup() || !window.visible {
                continue;
            }
            if window.warm_up > 0 {
                window.warm_up -= 1;
                // Starts the clock of the spring again.
                window.reveal = Spring::new(0.0, window.reveal.stiffness, window.reveal.damping);
                window.reveal.set_target(1.0);
                continue;
            }
            window.reveal.tick(now);
            let is_open = open == Some(*panel) || (*panel == Panel::Toast && toasts_open);
            if is_open || window.reveal.value > 0.02 {
                continue;
            }
            window.reveal.snap_to(0.0);
            let emptied = *window.emptied.get_or_insert(now);
            if now.saturating_duration_since(emptied) >= LAST_FRAME {
                window.visible = false;
                if let Some((handle, _)) = window.native {
                    surface::hide(handle);
                }
                closed.push(*panel);
            }
        }
        for panel in closed {
            self.film(panel, None);
        }
    }

    /// Leaves the other panels as they are while only the dock moves.
    fn limit_drawing(&self, has_new_label: bool) {
        let native = |panel| self.panels.get(&panel).and_then(|window| window.native);
        let is_changing = |panel| {
            self.panels
                .get(&panel)
                .is_some_and(|window| self.is_changing(panel, window))
        };
        // Pages that slide need the whole screen, and the others nothing.
        if is_changing(Panel::Apps)
            && !self.dock_motion.is_moving()
            && self.hovered.is_none()
            && !is_changing(Panel::Toast)
            && let Some((apps, _)) = native(Panel::Apps)
        {
            return draw_only(apps.as_raw());
        }
        let is_alone = (self.dock_motion.is_moving() || self.hovered.is_some())
            && !self
                .panels
                .iter()
                .any(|(panel, window)| self.is_changing(*panel, window));
        let Some((dock, _)) = native(Panel::Dock).filter(|_| is_alone) else {
            return draw_all();
        };
        if let Some((hint, _)) = native(Panel::Hint).filter(|_| has_new_label) {
            draw_once(hint.as_raw());
        }
        draw_only(dock.as_raw());
    }

    fn draw_moving_panels(&self) {
        for (panel, window) in &self.panels {
            let moving = self.is_changing(*panel, window)
                || (*panel == Panel::Dock && self.dock_motion.is_moving());
            if let Some((handle, _)) = window.native.filter(|_| moving) {
                surface::draw_first(handle);
            }
        }
    }

    fn hide_hint(&self) {
        if let Some((handle, _)) = self
            .panels
            .get(&Panel::Hint)
            .and_then(|window| window.native)
        {
            surface::hide(handle);
        }
    }

    fn close_popup(&mut self) -> Task<Message> {
        let closed = self.popup.take();
        if let Some(panel) = closed {
            self.fade(panel);
            self.follow_windows();
        }
        // Tested alone, these have no button to come back.
        if (closed == Some(Panel::Control) && self.components == [Component::Control])
            || (closed == Some(Panel::Notices) && self.components == [Component::Notices])
            || (closed == Some(Panel::Apps) && self.components == [Component::Apps])
        {
            return self.quit();
        }
        Task::none()
    }

    /// Whether the click being handled is the one that already closed `panel`, by taking the
    /// keyboard away from it. The button must not open it again.
    fn was_just_dismissed(&mut self, panel: Panel) -> bool {
        self.dismissed
            .take()
            .is_some_and(|(closed, at)| closed == panel && at.elapsed() < SAME_CLICK)
    }

    fn toggle(&mut self, panel: Panel) -> Task<Message> {
        if self.is_open(panel) {
            return self.close_popup();
        }
        if !self.panels.contains_key(&panel) || self.was_just_dismissed(panel) {
            return Task::none();
        }
        match panel {
            Panel::Search => {
                self.query.clear();
                self.results.clear();
                self.selected = 0;
                self.open(panel)
            }
            Panel::Apps => {
                self.query.clear();
                let opened = self.open(panel);
                let native = self.panels.get(&panel).and_then(|window| window.native);
                let scale = native.map_or(1.0, |(handle, _)| surface::scale(handle));
                let size = Size::new(
                    to_logical(self.screen.width, scale),
                    to_logical(self.screen.height, scale),
                );
                self.launchpad.open(size, self.language.is_right_to_left());
                self.follow_windows();
                Task::batch([opened, list_apps()])
            }
            Panel::Control => Task::batch([
                self.open(panel),
                services::ask(status::brightness, Message::Brightness),
            ]),
            Panel::Notices => Task::batch([self.open(panel), self.request_notice_icons()]),
            _ => Task::none(),
        }
    }

    fn quit(&mut self) -> Task<Message> {
        self.bar_edge = None;
        self.dock_edge = None;
        iced::exit()
    }

    // ---- Notifications ----

    fn request_notice_icons(&mut self) -> Task<Message> {
        let icons = self
            .notices
            .iter()
            .chain(&self.toasts)
            .map(|notice| IconSource::App(notice.app_id.clone()))
            .collect();
        self.request_icons(icons)
    }

    fn show_toast(&mut self, notice: Notice) -> Task<Message> {
        self.notices.retain(|other| other.id != notice.id);
        self.notices.insert(0, notice.clone());
        self.place(Panel::Notices);
        // Seen in the list already, or not to be seen for now.
        if self.is_open(Panel::Notices) || self.settings.do_not_disturb || self.fullscreen {
            return self.request_notice_icons();
        }
        if !self.toasts_open {
            self.toasts.clear();
        }
        if self.toasts.len() == MAX_TOASTS {
            self.toasts.remove(0);
        }
        let id = notice.id;
        self.toasts.push(notice);
        services::run("notification sound", || {
            notices::chime();
            Ok(())
        });
        let opened = if self.toasts_open {
            self.place(Panel::Toast);
            Task::none()
        } else {
            self.toasts_open = true;
            self.toasts_held = false;
            self.prepare(Panel::Toast)
        };
        Task::batch([opened, self.request_notice_icons(), expire(id)])
    }

    fn drop_toast(&mut self, id: u32) {
        if !self.toasts_open || !self.toasts.iter().any(|toast| toast.id == id) {
            return;
        }
        if self.toasts.len() > 1 {
            self.toasts.retain(|toast| toast.id != id);
            self.place(Panel::Toast);
        } else {
            self.close_toasts();
        }
    }

    fn close_toasts(&mut self) {
        self.toasts_open = false;
        self.toasts_held = false;
        self.fade(Panel::Toast);
    }

    fn open_notice(&mut self, id: u32) -> Task<Message> {
        let notice = self.notices.iter().chain(&self.toasts);
        let Some(app) = notice
            .into_iter()
            .find(|notice| notice.id == id)
            .map(|notice| notice.app_id.clone())
        else {
            return Task::none();
        };
        services::run("open a notification", move || {
            apps::launch(&app)?;
            notices::remove(id)
        });
        self.notices.retain(|notice| notice.id != id);
        self.drop_toast(id);
        if self.is_open(Panel::Notices) {
            return self.close_popup();
        }
        Task::none()
    }

    fn toggle_quiet(&mut self) {
        let quiet = !self.settings.do_not_disturb;
        self.settings.do_not_disturb = quiet;
        services::run("save do not disturb", move || {
            config::update(|settings| settings.shell.do_not_disturb = quiet).map(drop)
        });
    }

    // ---- Dock ----

    fn refresh_dock(&mut self) -> Task<Message> {
        if !self.catalog_ready || !self.has(Component::Dock) {
            return Task::none();
        }
        let all_apps = self.has(Component::Apps).then_some(self.text().apps);
        let dock = self
            .catalog
            .dock(&self.pinned, &self.snapshot.windows, all_apps);
        let active = self.snapshot.active;
        let active = dock
            .iter()
            .find(|entry| active.is_some_and(|window| entry.windows.contains(&window)));
        self.dock_motion.arrange(
            &dock,
            active.map(|entry| &entry.icon),
            self.language.is_right_to_left(),
        );
        if dock == self.dock {
            return Task::none();
        }
        let same_icons = dock.len() == self.dock.len()
            && dock.iter().zip(&self.dock).all(|(a, b)| a.icon == b.icon);
        // An update may have changed the icon of an application since it last opened.
        for icon in just_opened(&self.dock, &dock) {
            self.icons_requested.remove(icon);
        }
        self.dock = dock;
        if !same_icons {
            if self.dock_motion.held().is_none() {
                self.leave_dock();
            }
            self.place(Panel::Dock);
        }
        let icons = self.dock.iter().map(|entry| entry.icon.clone()).collect();
        self.request_icons(icons)
    }

    fn request_icons(&mut self, mut icons: Vec<IconSource>) -> Task<Message> {
        icons.retain(|icon| self.icons_requested.insert(icon.clone()));
        if icons.is_empty() {
            return Task::none();
        }
        services::load_icons(icons, Message::Icons)
    }

    /// Brings the dock up to date with the pointer over it.
    fn follow_pointer(&mut self) {
        if self.dock_called
            && self.dock_motion.held().is_none()
            && let Some(position) = self.pointer_in_dock()
        {
            self.move_over_dock(position);
        }
    }

    /// The pointer, from the middle of the dock and the top of its window.
    fn pointer_in_dock(&self) -> Option<Point> {
        let (handle, _) = self.panels.get(&Panel::Dock)?.native?;
        let (x, y) = surface::pointer()?;
        let scale = surface::scale(handle);
        Some(Point::new(
            to_logical(x - self.dock_rect.x, scale) - self.dock_width / 2.0,
            to_logical(y - self.dock_rect.y, scale),
        ))
    }

    /// Moves the icon that the user drags along the dock, or an application of the grid over it.
    fn drag_in_dock(&mut self) -> Task<Message> {
        if self.dock_drag.is_none() && self.launchpad.dragged_app().is_none() {
            return Task::none();
        }
        let Some(point) = self.pointer_in_dock() else {
            return Task::none();
        };
        let x = point.x;
        if let Some(id) = self.launchpad.dragged_app() {
            let is_over = self.has(Component::Dock)
                && point.y >= view::DOCK_TOP
                && x.abs() <= self.dock_motion.resting_width() / 2.0;
            if is_over && self.dock_drag.is_none() {
                self.dock_drag = Some(DockDrag {
                    icon: IconSource::App(id.to_owned()),
                    from: x,
                    grip: 0.0,
                    is_moving: true,
                    is_from_apps: true,
                    before: self.pinned.clone(),
                    is_out: false,
                });
            } else if !is_over {
                return self.give_back_app();
            }
        } else if self
            .dock_drag
            .as_ref()
            .is_some_and(|drag| drag.is_from_apps)
        {
            // The grid closed, or took its icon back.
            return self.give_back_app();
        }
        let Some(drag) = &mut self.dock_drag else {
            return Task::none();
        };
        let id = match &drag.icon {
            IconSource::App(id) => id.clone(),
            IconSource::AllApps => ALL_APPS.to_owned(),
            // Nothing to find it by next time.
            IconSource::File(_) => return Task::none(),
        };
        if !drag.is_moving && (x - drag.from).abs() < DRAG_START {
            return Task::none();
        }
        drag.is_moving = true;
        self.dock_motion.hold(&drag.icon, x + drag.grip);
        self.dock_motion.point_at(x);
        let is_there = self.dock.iter().any(|entry| entry.icon == drag.icon);
        let slot = Dock::slot_at(
            x,
            self.dock.len() + usize::from(!is_there),
            self.language.is_right_to_left(),
        );
        let has_apps = self.components.contains(&Component::Apps);
        let pinned = moved(&drag.before, &id, slot, drag.is_from_apps, |id| {
            (id == ALL_APPS && has_apps) || !self.catalog.name(id).is_empty()
        });
        if self.hovered.take().is_some() {
            self.hide_hint();
        }
        if pinned == self.pinned {
            return Task::none();
        }
        self.pinned = pinned;
        self.refresh_dock()
    }

    /// Takes the application of the grid out of the dock.
    fn give_back_app(&mut self) -> Task<Message> {
        let Some(drag) = self.dock_drag.take() else {
            return Task::none();
        };
        self.dock_motion.release();
        self.dock_motion.leave();
        self.pinned = drag.before;
        self.refresh_dock()
    }

    /// Ends a click or a move in the dock.
    fn release_dock(&mut self) -> Task<Message> {
        let Some(drag) = self.dock_drag.take() else {
            return Task::none();
        };
        self.dock_motion.release();
        if drag.is_from_apps {
            // It stays in the grid too.
            self.launchpad.cancel_drag();
        }
        if drag.is_out || drag.is_from_apps {
            self.quit_dock();
        }
        if !drag.is_moving {
            return self.click_dock();
        }
        if self.pinned != drag.before {
            self.save_pinned();
        }
        Task::none()
    }

    fn quit_dock(&mut self) {
        self.dock_called = false;
        self.leave_dock();
        self.follow_windows();
    }

    fn move_over_dock(&mut self, position: Point) {
        let x = position.x;
        // The window is larger than the dock itself. Grown icons stick out of its top.
        let top = if self.hovered.is_some() {
            0.0
        } else {
            view::DOCK_TOP
        };
        // Down to the edge of the screen, where the pointer stops.
        let over = position.y >= top;
        let Some(index) = self
            .dock_motion
            .entry_at(x, &self.dock)
            .filter(|_| over && matches!(self.popup, None | Some(Panel::Apps)))
        else {
            if self.hovered.is_some() {
                self.leave_dock();
            }
            return;
        };
        self.dock_motion.point_at(x);
        if self.hovered != Some(index) {
            self.hovered = Some(index);
            self.place(Panel::Hint);
            self.shape_dock();
        }
    }

    fn leave_dock(&mut self) {
        self.hovered = None;
        self.dock_motion.leave();
        self.hide_hint();
        self.shape_dock();
    }

    fn press_dock(&mut self) -> Task<Message> {
        self.follow_pointer();
        let entry = self.hovered.and_then(|index| self.dock.get(index));
        let Some((entry, point)) = entry.zip(self.pointer_in_dock()) else {
            return self.click_dock();
        };
        // A click only once the button is up: until then, it may be a move.
        self.dock_drag = Some(DockDrag {
            icon: entry.icon.clone(),
            from: point.x,
            grip: self.dock_motion.resting_center(&entry.icon) - point.x,
            is_moving: false,
            is_from_apps: false,
            before: self.pinned.clone(),
            is_out: false,
        });
        Task::none()
    }

    fn click_dock(&mut self) -> Task<Message> {
        self.follow_pointer();
        let had_apps = self.is_open(Panel::Apps);
        let closed = if self.popup.is_some() {
            self.close_popup()
        } else {
            Task::none()
        };
        let Some(entry) = self.hovered.and_then(|index| self.dock.get(index)) else {
            return closed;
        };
        if entry.icon == IconSource::AllApps {
            // The same button closes them.
            if had_apps {
                return closed;
            }
            return Task::batch([closed, self.toggle(Panel::Apps)]);
        }
        let active = self.snapshot.active;
        match entry.windows.as_slice() {
            [] => {
                self.dock_motion.bounce(&entry.icon);
                if let IconSource::App(id) = entry.icon.clone() {
                    services::run("launch", move || apps::launch(&id));
                }
            }
            [only] if active == Some(*only) => windows::minimize(*only),
            // Goes around the windows of the application, oldest first.
            [first, .., oldest] if active == Some(*first) => windows::activate(*oldest),
            [recent, ..] => windows::activate(*recent),
        }
        closed
    }

    // ---- Menus ----

    fn open_menu(&mut self, origin: MenuOrigin, items: Vec<MenuItem>) -> Task<Message> {
        self.menu_origin = origin;
        self.menu_items = items;
        self.menu_generation += 1;
        self.open(Panel::Menu)
    }

    fn open_system_menu(&mut self) -> Task<Message> {
        let text = self.text();
        self.open_menu(
            MenuOrigin::System,
            vec![
                action("settings", text.settings),
                action("task-manager", text.task_manager),
                MenuItem::Separator,
                action("lock", text.lock),
                action("sleep", text.sleep),
                action("power", text.shut_down),
                MenuItem::Separator,
                action("quit", text.quit),
            ],
        )
    }

    /// Dock entry of the active window, with that window first.
    fn active_entry(&self) -> Option<DockEntry> {
        let active = self.snapshot.active?;
        let window = self
            .snapshot
            .windows
            .iter()
            .find(|window| window.handle == active)?;
        let (label, icon) = self.catalog.describe(window);
        let mut windows: Vec<_> = self
            .snapshot
            .windows
            .iter()
            .filter(|window| self.catalog.describe(window).1 == icon)
            .map(|window| window.handle)
            .collect();
        windows.sort_by_key(|handle| *handle != active);
        let pinned = matches!(&icon, IconSource::App(id) if self.pinned.contains(id));
        Some(DockEntry {
            label,
            icon,
            pinned,
            windows,
        })
    }

    fn open_window_menu(&mut self) -> Task<Message> {
        // Nothing to act on when the desktop is active.
        let Some(entry) = self.active_entry() else {
            return Task::none();
        };
        let Some(&window) = entry.windows.first() else {
            return Task::none();
        };
        let text = self.text();
        let sizing = windows::sizing(window);
        let mut items = Vec::new();
        if sizing.can_minimize {
            items.push(action("minimize", text.minimize));
        }
        if sizing.can_maximize {
            let label = if sizing.maximized {
                text.restore
            } else {
                text.maximize
            };
            items.push(action("maximize", label));
        }
        if self.has(Component::Dock) && matches!(entry.icon, IconSource::App(_)) {
            items.push(if entry.pinned {
                action("unpin", text.remove_from_dock)
            } else {
                action("pin", text.keep_in_dock)
            });
        }
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        items.push(action("close", text.close_app));
        if entry.windows.len() > 1 {
            items.push(action("close-all", text.close_all));
        }
        self.open_menu(MenuOrigin::Window(entry), items)
    }

    fn open_desktop_menu(&mut self, x: i32, y: i32) -> Task<Message> {
        let text = &self.language.strings().menu;
        self.open_menu(
            MenuOrigin::Desktop { x, y },
            context_menu::default_items_for_target(&ContextTarget::Desktop, text),
        )
    }

    fn open_dock_menu(&mut self) -> Task<Message> {
        let text = self.text();
        let Some(entry) = self.hovered.and_then(|index| self.dock.get(index)).cloned() else {
            return Task::none();
        };
        // Always there.
        if entry.icon == IconSource::AllApps {
            return Task::none();
        }
        let mut items = Vec::new();
        if entry.pinned {
            items.push(action("unpin", text.remove_from_dock));
        } else if matches!(entry.icon, IconSource::App(_)) {
            items.push(action("pin", text.keep_in_dock));
        }
        if !entry.windows.is_empty() {
            items.push(action("close", text.close_app));
        }
        self.open_menu(MenuOrigin::Dock(entry), items)
    }

    fn on_menu(&mut self, action: &ActionId) -> Task<Message> {
        // Second click on a panel already closing.
        if self.popup.is_none() {
            return Task::none();
        }
        let closed = self.close_popup();
        let ActionId::Custom(name) = action else {
            self.on_desktop_action(action.clone());
            return closed;
        };
        match (name.as_str(), &self.menu_origin) {
            ("settings", _) => {
                services::run("settings", || apps::open_settings(SettingsPage::Home));
            }
            ("task-manager", _) => services::run("task manager", || apps::open("taskmgr.exe")),
            ("lock", _) => services::run("lock", session::lock),
            ("sleep", _) => services::run("sleep", session::sleep),
            ("power", _) => services::run("shut down", session::shut_down_dialog),
            ("quit", _) => return self.quit(),
            (name @ ("close" | "minimize" | "maximize"), MenuOrigin::Window(entry)) => {
                if let Some(&window) = entry.windows.first() {
                    match name {
                        "close" => windows::close(window),
                        "minimize" => windows::minimize(window),
                        _ => windows::toggle_maximized(window),
                    }
                }
            }
            ("close", MenuOrigin::Dock(entry)) | ("close-all", MenuOrigin::Window(entry)) => {
                for window in &entry.windows {
                    windows::close(*window);
                }
            }
            ("pin" | "unpin", MenuOrigin::Dock(entry) | MenuOrigin::Window(entry)) => {
                if let IconSource::App(id) = entry.icon.clone() {
                    self.pinned.retain(|other| *other != id);
                    if name == "pin" {
                        self.pinned.push(id);
                    }
                    self.save_pinned();
                    return Task::batch([closed, self.refresh_dock()]);
                }
            }
            _ => {}
        }
        closed
    }

    fn on_desktop_action(&self, action: ActionId) {
        let MenuOrigin::Desktop { x, y } = self.menu_origin else {
            return;
        };
        services::run("desktop menu", move || {
            match context_menu::execute_action(&action, &ContextTarget::Desktop)? {
                ActionOutcome::FallbackToClassicMenu => context_menu::show_classic_menu(x, y)?,
                ActionOutcome::DelegatedToUi(ActionId::RefreshDesktop) => {
                    context_menu::refresh_desktop();
                }
                _ => {}
            }
            Ok(())
        });
    }

    fn save_pinned(&mut self) {
        let pinned = self.pinned.clone();
        self.settings.dock_apps = Some(pinned.clone());
        services::run("save the dock", move || {
            let mut settings = config::load()?;
            settings.shell.dock_apps = Some(pinned);
            config::save(&settings).map(drop)
        });
    }

    // ---- Search ----

    fn refresh_results(&mut self) -> Task<Message> {
        self.selected = 0;
        self.results = self.catalog.search(&self.query, view::MAX_RESULTS);
        if self.is_open(Panel::Search) {
            self.place(Panel::Search);
        }
        let icons = self
            .results
            .iter()
            .map(|app| IconSource::App(app.id.clone()))
            .collect();
        self.request_icons(icons)
    }

    fn launch_result(&mut self, index: usize) -> Task<Message> {
        let Some(app) = self
            .results
            .get(index)
            .filter(|_| self.is_open(Panel::Search))
        else {
            return Task::none();
        };
        let id = app.id.clone();
        services::run("launch", move || apps::launch(&id));
        self.close_popup()
    }

    // ---- Every application ----

    fn arrange_apps(&mut self) -> Task<Message> {
        if !self.has(Component::Apps) {
            return Task::none();
        }
        let text = self.text();
        self.launchpad.close();
        // Nothing yet, or the list could not be read: the arrangement stays.
        if !self.catalog.apps().is_empty() {
            let current = if self.launchpad.entries().is_empty() {
                services::saved_arrangement()
            } else {
                Some(self.launchpad.entries().to_vec())
            };
            let entries = launchpad::arranged(current, self.catalog.apps(), text.utilities);
            self.launchpad.set_entries(entries, text.folder);
        }
        // All of them ahead of time, so that the screen opens with its icons. Those of the dock
        // come first.
        let mut icons = self.pinned.clone();
        icons.extend(self.launchpad.first_icons());
        icons.retain(|id| {
            !self.catalog.name(id).is_empty()
                && self.icons_requested.insert(IconSource::App(id.clone()))
        });
        if icons.is_empty() {
            return Task::none();
        }
        let installed = self.catalog.apps().iter().map(|app| app.id.clone());
        services::load_app_icons(icons, installed.collect(), Message::Icons)
    }

    /// Prepares the small icons of the folders.
    fn refresh_previews(&mut self) {
        for entry in self.launchpad.entries() {
            let Entry::Folder { apps, .. } = entry else {
                continue;
            };
            for id in apps.iter().take(launchpad::PREVIEW) {
                let source = IconSource::App(id.clone());
                if !self.previews.contains_key(id)
                    && let Some(icon) = self.icons.get(&source)
                    && let Some(small) = services::reduced(icon, 4)
                {
                    self.previews.insert(id.clone(), small);
                }
            }
        }
    }

    pub fn preview(&self, id: &str) -> Option<&image::Handle> {
        self.previews.get(id)
    }

    /// Icon of the dock that the user moves.
    pub const fn held_icon(&self) -> Option<&IconSource> {
        self.dock_motion.held()
    }

    /// Picture of the screen behind the applications.
    pub fn apps_background(&self) -> Option<&image::Handle> {
        self.apps_background.as_ref()
    }

    /// The pointer, from the corner of the screen of applications.
    fn pointer_in_apps(&self) -> Option<Point> {
        let window = self.panels.get(&Panel::Apps)?;
        let (rect, (handle, _)) = (window.cut?, window.native?);
        let (x, y) = surface::pointer()?;
        let scale = surface::scale(handle);
        Some(Point::new(
            to_logical(x - rect.x, scale),
            to_logical(y - rect.y, scale),
        ))
    }

    fn on_apps(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::None => operation::focus(SEARCH_INPUT_ID),
            Action::Close => self.close_popup(),
            Action::Rename => operation::focus(view::FOLDER_INPUT_ID),
            Action::Launch(id) => {
                services::run("launch", move || apps::launch(&id));
                self.close_popup()
            }
        }
    }

    fn save_apps(&mut self) {
        self.launchpad.close();
        if let Some(entries) = self.launchpad.take_changes() {
            services::run("save the applications", move || {
                rexplorer_core::desktop::launchpad::save(&entries)
            });
        }
    }

    /// Gives the dock the same background as the screen of applications under it.
    fn blend_dock(&mut self) {
        let Some(source) = self
            .panels
            .get(&Panel::Apps)
            .and_then(|window| window.source.clone())
        else {
            return;
        };
        if let Some(dock) = self.panels.get_mut(&Panel::Dock) {
            dock.is_frosted = true;
            dock.source = Some(source);
            if let Some(rect) = dock.cut {
                dock.refract(Panel::Dock, rect, true);
            }
        }
        for panel in [Panel::Bar, Panel::Dock] {
            self.film(panel, None);
        }
        // Windows puts the last one shown on top.
        let dock = self.panels.get(&Panel::Dock);
        if let Some(((handle, _), rect)) = dock
            .and_then(|dock| dock.native.zip(dock.cut))
            .filter(|_| !self.fullscreen)
            && let Err(err) = surface::show_at(handle, rect)
        {
            tracing::debug!(%err, "The dock stays under the applications");
        }
    }

    /// Puts the applications back over the bar.
    fn raise_apps(&mut self) {
        if let Some(((handle, _), rect)) = self
            .panels
            .get(&Panel::Apps)
            .and_then(|window| window.native.zip(window.cut))
            && surface::show_at(handle, rect).is_ok()
        {
            self.blend_dock();
        }
    }

    /// Shows the dock what is really behind it again.
    fn unblend_dock(&mut self) {
        if let Some(dock) = self.panels.get_mut(&Panel::Dock) {
            dock.is_frosted = false;
        }
        self.place(Panel::Bar);
        self.place(Panel::Dock);
    }

    // ---- Alt+Tab ----

    fn switch(&mut self, forward: bool, open: Vec<OpenWindow>) -> Task<Message> {
        let mut opened = Task::none();
        if !self.is_open(Panel::Switcher) {
            self.switcher = open;
            self.switcher
                .truncate(view::switcher_capacity(self.switcher_width()));
            if self.switcher.is_empty() {
                return Task::none();
            }
            self.selected = 0;
            let sources = self
                .switcher
                .iter()
                .map(|window| self.catalog.describe(window).1)
                .collect();
            opened = Task::batch([self.request_icons(sources), self.open(Panel::Switcher)]);
        }
        let count = self.switcher.len();
        self.selected = (self.selected + if forward { 1 } else { count - 1 }) % count;
        opened
    }

    /// Logical width of the screen.
    #[allow(clippy::cast_precision_loss)] // Screen widths are small numbers.
    fn switcher_width(&self) -> f32 {
        let scale = self
            .panels
            .get(&Panel::Switcher)
            .and_then(|window| window.native)
            .map_or(1.0, |(handle, _)| surface::scale(handle));
        self.screen.width as f32 / scale
    }

    fn confirm_switch(&mut self) -> Task<Message> {
        let target = self.switcher.get(self.selected).map(|window| window.handle);
        let closed = self.close_popup();
        if let Some(target) = target {
            windows::activate(target);
        }
        closed
    }

    fn set_volume(&mut self, volume: Volume) {
        self.status.volume = Some(volume);
        self.volume_set_at = Some(Instant::now());
        let _ = self.levels.send(Level::Volume(volume));
    }
}

impl PanelWindow {
    /// Cuts the picture behind the panel at `rect`.
    fn refract(&mut self, panel: Panel, rect: ScreenRect, renewed: bool) {
        if !renewed && self.cut == Some(rect) {
            return;
        }
        self.cut = Some(rect);
        let Some(mut image) = self.source.as_ref().and_then(|source| {
            // See `rect_of`: they go past the edge of the screen.
            source.crop(if panel == Panel::Apps {
                source.area
            } else {
                rect
            })
        }) else {
            return;
        };
        if self.is_frosted {
            image = frosted(&image);
        } else if is_software() {
            // Blurred here once, instead of in every frame by the processor.
            image = image.softened(3);
            self.tokens.glass.blur_strength = 0.0;
        }
        let unchanged = self.tokens.backdrop.as_ref().is_some_and(|old| {
            (old.width, old.height) == (image.width, image.height) && old.rgba == image.rgba
        });
        if !unchanged {
            self.tokens.backdrop = Some(BackdropTexture::from_pixels(
                image.width,
                image.height,
                image.rgba,
            ));
        }
        self.tokens.glass.elevated_opacity = panel.tint();
    }
}

fn reserve(window: WindowHandle, edge: Edge) -> Option<ReservedEdge> {
    ReservedEdge::new(window, edge)
        .inspect_err(|err| tracing::warn!(%err, "Could not reserve the screen edge"))
        .ok()
}

fn follows_right_clicks(components: &[Component], settings: &RexplorerConfig) -> bool {
    let menu = &settings.context_menu;
    components.contains(&Component::Menu)
        && menu.mode == ContextMenuMode::Rexplorer
        && menu.intercept_desktop
}

/// Tokens of a panel that has no picture to refract yet.
fn panel_tokens(shared: &DesignTokens) -> DesignTokens {
    let mut tokens = shared.clone();
    if tokens.glass.enabled {
        tokens.glass.blur_strength = 0.8;
    } else {
        tokens.glass.elevated_opacity = 1.0;
    }
    tokens
}

/// The whole screen, blurred enough to read over it.
fn frosted(image: &ScreenImage) -> ScreenImage {
    // Many light passes leave no trace of the blocks, unlike a strong one.
    (0..FROST).fold(image.softened(8), |image, _| image.softened(1))
}

fn list_apps() -> Task<Message> {
    services::ask(
        || {
            apps::installed().unwrap_or_else(|err| {
                tracing::error!(%err, "Could not list the applications");
                Vec::new()
            })
        },
        Message::Catalog,
    )
}

fn expire(id: u32) -> Task<Message> {
    services::ask(
        || std::thread::sleep(TOAST_TIME),
        move |()| Message::ToastExpired(id),
    )
}

fn action(id: &str, label: &str) -> MenuItem {
    MenuItem::Action(MenuAction::new(
        ActionId::Custom(id.to_owned()),
        label,
        None,
    ))
}

#[allow(clippy::cast_possible_truncation)] // Screen sizes are far below the limits of `i32`.
fn to_pixels(logical: f32, scale: f32) -> i32 {
    (logical * scale).round() as i32
}

#[allow(clippy::cast_precision_loss)] // Screen sizes are far below the limits of `f32`.
fn to_logical(pixels: i32, scale: f32) -> f32 {
    pixels as f32 / scale
}

#[allow(clippy::needless_pass_by_value)] // Signature required by `event::listen_with`.
fn on_window_event(event: IcedEvent, _: event::Status, id: window::Id) -> Option<Message> {
    match event {
        IcedEvent::Keyboard(keyboard::Event::KeyPressed {
            key:
                Key::Named(
                    key @ (Named::Escape
                    | Named::Enter
                    | Named::ArrowUp
                    | Named::ArrowDown
                    | Named::ArrowLeft
                    | Named::ArrowRight),
                ),
            ..
        }) => Some(Message::Key(key)),
        IcedEvent::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::Released)
        }
        IcedEvent::Window(window::Event::Unfocused) => Some(Message::Unfocused(id)),
        IcedEvent::Window(window::Event::Resized(_)) => Some(Message::Resized(id)),
        _ => None,
    }
}
