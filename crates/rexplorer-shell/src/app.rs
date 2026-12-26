//! State of the desktop and placement of its windows.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::widget::{image, operation};
use iced::{Color, Event as IcedEvent, Point, Size, Subscription, Task, event, theme, window};
use rexplorer_core::config::{self, RexplorerConfig, ShellConfig};
use rexplorer_core::context_menu::{
    self, ActionId, ActionOutcome, ContextMenuMode, ContextTarget, MenuAction, MenuItem,
};
use rexplorer_core::desktop::apps::{self, App};
use rexplorer_core::desktop::capture::ScreenImage;
use rexplorer_core::desktop::keyboard::Shortcut;
use rexplorer_core::desktop::status::{self, Clock, Volume};
use rexplorer_core::desktop::surface::{self, Edge, ReservedEdge, ScreenRect};
use rexplorer_core::desktop::windows::{self, OpenWindow};
use rexplorer_core::dwm::{BackdropType, CornerPreference, WindowHandle};
use rexplorer_core::i18n::{Language, ShellStrings};
use rexplorer_core::session;
use rexplorer_ui::{
    BackdropTexture, DesignTokens, SEARCH_INPUT_ID, Spring, Typography, context_menu_size,
    to_iced_theme, window_effects,
};

use crate::Component;
use crate::catalog::{Catalog, DockEntry, IconSource};
use crate::dock::Dock;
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

/// Window of the desktop. All are created at start, then shown and hidden, to appear instantly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    Bar,
    Dock,
    /// Name of the dock icon under the pointer.
    Hint,
    Control,
    Search,
    Switcher,
    Menu,
}

impl Panel {
    const fn takes_focus(self) -> bool {
        matches!(self, Self::Control | Self::Search | Self::Menu)
    }

    /// Opened on demand, above the other windows.
    const fn is_popup(self) -> bool {
        matches!(
            self,
            Self::Control | Self::Search | Self::Switcher | Self::Menu
        )
    }

    /// Opacity of the tint over the refracted picture: denser where there is text to read.
    const fn tint(self) -> f32 {
        match self {
            Self::Bar | Self::Dock => 0.42,
            Self::Hint => 0.62,
            Self::Control | Self::Search | Self::Switcher | Self::Menu => 0.56,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Ready(Panel, u64),
    Service(Event),
    Catalog(Vec<App>),
    Icon(IconSource, image::Handle),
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
    OpenAnyway(u64),
    DockMove(Point),
    DockLeave,
    DockPress,
    DockMenu,
    MenuAction(ActionId),
    Query(String),
    LaunchResult(usize),
    SwitchTo(usize),
    SetVolume(f32),
    ToggleMute,
    SetBrightness(f32),
    Brightness(Option<f32>),
    OpenSettings(&'static str),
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
        let elapsed = now.saturating_duration_since(started);
        // A long gap is the rest between two animations.
        if gap < Duration::from_millis(500) {
            self.frames += 1;
            self.longest = self.longest.max(gap);
            if elapsed < Duration::from_millis(400) {
                return;
            }
            tracing::debug!(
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

pub struct Shell {
    pub tokens: DesignTokens,
    pub language: Language,
    pub settings: ShellConfig,
    components: Vec<Component>,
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
    pub switcher: Vec<OpenWindow>,
    pub menu_items: Vec<MenuItem>,
    menu_origin: MenuOrigin,
    pub menu_generation: u64,
}

/// Opens the desktop and runs it until the user quits.
pub fn run(settings: RexplorerConfig, components: Vec<Component>) -> iced::Result {
    iced::daemon(
        move || Shell::boot(&settings, components.clone()),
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
    fn boot(settings: &RexplorerConfig, components: Vec<Component>) -> (Self, Task<Message>) {
        let has = |component| components.contains(&component);
        let wanted = [
            (Panel::Bar, has(Component::Bar)),
            (Panel::Dock, has(Component::Dock)),
            (Panel::Hint, has(Component::Dock)),
            (Panel::Control, has(Component::Control)),
            (Panel::Search, has(Component::Search)),
            (Panel::Switcher, has(Component::Switcher)),
            (
                Panel::Menu,
                has(Component::Menu) || has(Component::Bar) || has(Component::Dock),
            ),
        ];
        let tokens = DesignTokens::from_core_config(settings);
        let mut panels = HashMap::new();
        let mut tasks = vec![services::ask(
            || {
                apps::installed().unwrap_or_else(|err| {
                    tracing::error!(%err, "Could not list the applications");
                    Vec::new()
                })
            },
            Message::Catalog,
        )];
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

        let menu = &settings.context_menu;
        let shell = Self {
            tokens,
            language: settings.interface_language(),
            settings: settings.shell.clone(),
            desktop_menu: has(Component::Menu)
                && menu.mode == ContextMenuMode::Rexplorer
                && menu.intercept_desktop,
            components,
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
            hovered: None,
            pace: Pace::default(),
            popup: None,
            dismissed: None,
            opening: 0,
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            switcher: Vec::new(),
            menu_items: Vec::new(),
            menu_origin: MenuOrigin::System,
            menu_generation: 0,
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
        let shortcuts = (self.has(Component::Switcher), self.has(Component::Search));
        if shortcuts.0 || shortcuts.1 {
            all.push(Subscription::run_with(shortcuts, services::shortcuts).map(Message::Service));
        }
        if self.desktop_menu {
            all.push(Subscription::run(services::desktop_clicks).map(Message::Service));
        }
        let popup_moving = self
            .panels
            .iter()
            .any(|(panel, window)| self.is_changing(*panel, window));
        if popup_moving || self.dock_motion.is_moving() {
            all.push(Subscription::run(services::frames).map(Message::Frame));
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
        self.popup == Some(panel)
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
        window.visible && panel.is_popup() && (window.reveal.is_animating() || !self.is_open(panel))
    }

    pub fn hint(&self) -> &str {
        self.hovered
            .and_then(|index| self.dock.get(index))
            .map_or("", |entry| &entry.label)
    }

    #[allow(clippy::too_many_lines)] // Plain list, one short entry per case.
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Ready(panel, raw) => return self.on_ready(panel, raw),
            Message::Service(event) => return self.on_service(event),
            Message::Catalog(apps) => {
                self.catalog = Catalog::new(apps);
                self.catalog_ready = true;
                self.pinned = self.catalog.pinned(self.settings.dock_apps.as_deref());
                return Task::batch([self.refresh_dock(), self.refresh_results()]);
            }
            Message::Icon(source, handle) => {
                self.icons.insert(source, handle);
            }
            Message::Frame(now) => {
                services::frame_received();
                self.pace.frame(now);
                self.dock_motion.tick(now);
                self.animate_popups(now);
                self.draw_moving_panels();
            }
            Message::Key(key) => return self.on_key(key),
            // The switcher never has the keyboard; the other popups close with it.
            Message::Unfocused(id) => {
                if let Some(panel) = self.panel_of(id).filter(|panel| self.is_open(*panel)) {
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
            Message::OpenAnyway(opening) => {
                if opening == self.opening
                    && let Some(panel) = self.popup
                {
                    return self.show_popup(panel);
                }
            }
            Message::DockMove(position) => self.move_over_dock(position),
            Message::DockLeave => self.leave_dock(),
            Message::DockPress => return self.press_dock(),
            Message::DockMenu => return self.open_dock_menu(),
            Message::MenuAction(action) => return self.on_menu(&action),
            Message::Query(query) => {
                self.query = query;
                return self.refresh_results();
            }
            Message::LaunchResult(index) => return self.launch_result(index),
            Message::SwitchTo(index) if self.is_open(Panel::Switcher) => {
                self.selected = index;
                return self.confirm_switch();
            }
            Message::SwitchTo(_) => {}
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
                services::run("open settings", move || apps::open(page));
                return self.close_popup();
            }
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

        let reserve = |edge| {
            ReservedEdge::new(handle, edge)
                .inspect_err(|err| tracing::warn!(%err, "Could not reserve the screen edge"))
                .ok()
        };
        match panel {
            Panel::Bar => {
                self.bar_edge = reserve(Edge::Top);
                self.place(Panel::Bar);
            }
            Panel::Dock => {
                self.dock_edge = reserve(Edge::Bottom);
                self.place(Panel::Dock);
            }
            // Alone, these have no button to open them.
            Panel::Control if !self.has(Component::Bar) => return self.toggle(Panel::Control),
            Panel::Search if self.components == [Component::Search] => {
                return self.toggle(Panel::Search);
            }
            _ => {}
        }
        Task::none()
    }

    fn on_service(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Windows(snapshot) => {
                let fullscreen = snapshot.fullscreen;
                self.snapshot = snapshot;
                if fullscreen != self.fullscreen {
                    self.fullscreen = fullscreen;
                    self.leave_dock();
                    self.place(Panel::Bar);
                    self.place(Panel::Dock);
                }
                return self.refresh_dock();
            }
            Event::Clock(clock) => {
                self.clock = clock;
                let screen = surface::screen();
                if screen != self.screen {
                    self.screen = screen;
                    self.place(Panel::Bar);
                    self.place(Panel::Dock);
                }
            }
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
            Event::DesktopMenu(x, y) => return self.open_desktop_menu(x, y),
            Event::Shortcut(Shortcut::Search, _) => return self.toggle(Panel::Search),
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
                // The window takes the whole strip, which leaves room for the icons to grow.
                let height = px(view::DOCK_STRIP);
                self.dock_rect = self.dock_edge.as_ref().map_or(
                    ScreenRect {
                        y: area.y + area.height - height,
                        height,
                        ..area
                    },
                    |edge| edge.resize(height),
                );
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
            Panel::Search => {
                let size = sized(view::search_size(self));
                ScreenRect {
                    x: centered(area, size.width),
                    y: area.y + area.height / 5,
                    ..size
                }
            }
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

    /// Films `area` behind `panel`, or stops.
    fn film(&mut self, panel: Panel, area: Option<ScreenRect>) {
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
        let opening = self.opening;
        let Some((handle, _)) = self.panels.get(&panel).and_then(|window| window.native) else {
            return Task::none();
        };
        let Some(mut area) = self.rect_of(panel, handle) else {
            return Task::none();
        };
        if matches!(panel, Panel::Search | Panel::Control) {
            // These grow downwards while open.
            let largest = to_pixels(view::POPUP_MAX_HEIGHT, surface::scale(handle));
            area.height = area
                .height
                .max(largest)
                .min(self.screen.y + self.screen.height - area.y);
        }
        if let Some(window) = self.panels.get_mut(&panel) {
            window.waiting = true;
            window.source = None;
            window.filmed = None;
        }
        if !self.tokens.glass.enabled {
            return self.show_popup(panel);
        }
        self.film(panel, Some(area));
        services::ask(
            || std::thread::sleep(PICTURE_LIMIT),
            move |()| Message::OpenAnyway(opening),
        )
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
        let open = self.popup;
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
            if open == Some(*panel) || window.reveal.value > 0.02 {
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
        }
        // Tested alone, the control center has no button to come back.
        if closed == Some(Panel::Control) && self.components == [Component::Control] {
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
            Panel::Control => Task::batch([
                self.open(panel),
                services::ask(status::brightness, Message::Brightness),
            ]),
            _ => Task::none(),
        }
    }

    fn quit(&mut self) -> Task<Message> {
        self.bar_edge = None;
        self.dock_edge = None;
        iced::exit()
    }

    // ---- Dock ----

    fn refresh_dock(&mut self) -> Task<Message> {
        if !self.catalog_ready || !self.has(Component::Dock) {
            return Task::none();
        }
        let dock = self.catalog.dock(&self.pinned, &self.snapshot.windows);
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
        self.dock = dock;
        if !same_icons {
            self.leave_dock();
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
        services::load_icons(icons, |(source, handle)| Message::Icon(source, handle))
    }

    fn move_over_dock(&mut self, position: Point) {
        let x = position.x - self.dock_width / 2.0;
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
            .filter(|_| over && self.popup.is_none())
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
        }
    }

    fn leave_dock(&mut self) {
        self.hovered = None;
        self.dock_motion.leave();
        self.hide_hint();
    }

    fn press_dock(&mut self) -> Task<Message> {
        let closed = if self.popup.is_some() {
            self.close_popup()
        } else {
            Task::none()
        };
        let Some(entry) = self.hovered.and_then(|index| self.dock.get(index)) else {
            return closed;
        };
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
            ("settings", _) => services::run("settings", || apps::open("ms-settings:")),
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
        let Some(image) = self.source.as_ref().and_then(|source| source.crop(rect)) else {
            return;
        };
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

#[allow(clippy::needless_pass_by_value)] // Signature required by `event::listen_with`.
fn on_window_event(event: IcedEvent, _: event::Status, id: window::Id) -> Option<Message> {
    match event {
        IcedEvent::Keyboard(keyboard::Event::KeyPressed {
            key:
                Key::Named(key @ (Named::Escape | Named::Enter | Named::ArrowUp | Named::ArrowDown)),
            ..
        }) => Some(Message::Key(key)),
        IcedEvent::Window(window::Event::Unfocused) => Some(Message::Unfocused(id)),
        IcedEvent::Window(window::Event::Resized(_)) => Some(Message::Resized(id)),
        _ => None,
    }
}
