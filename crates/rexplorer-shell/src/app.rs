//! State of the desktop and placement of its windows.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::widget::{image, operation};
use iced::{Color, Event as IcedEvent, Size, Subscription, Task, event, theme, window};
use rexplorer_core::config::{self, RexplorerConfig, ShellConfig};
use rexplorer_core::context_menu::{
    self, ActionId, ActionOutcome, ContextMenuMode, ContextTarget, MenuAction, MenuItem,
};
use rexplorer_core::desktop::apps::{self, App};
use rexplorer_core::desktop::keyboard::Shortcut;
use rexplorer_core::desktop::status::{self, Clock, Volume};
use rexplorer_core::desktop::surface::{self, Edge, ReservedEdge, ScreenRect};
use rexplorer_core::desktop::windows::{self, OpenWindow};
use rexplorer_core::dwm::{BackdropType, CornerPreference, WindowHandle};
use rexplorer_core::i18n::{Language, ShellStrings};
use rexplorer_core::session;
use rexplorer_ui::{
    DesignTokens, SEARCH_INPUT_ID, Spring, Typography, context_menu_size, text_width,
    to_iced_theme, window_effects,
};

use crate::Component;
use crate::catalog::{Catalog, DockEntry, IconSource};
use crate::services::{self, Event, Level, Snapshot, Status};
use crate::view;

/// How long the slider wins over the volume read from Windows.
const SLIDER_PRIORITY: Duration = Duration::from_millis(2500);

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
    ToggleControl,
    ToggleSearch,
    DockEnter(usize),
    DockLeave(usize),
    DockPress(usize),
    DockMenu(usize),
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

#[derive(Debug)]
struct PanelWindow {
    id: window::Id,
    /// Set once the window exists.
    native: Option<(WindowHandle, u64)>,
}

/// What the open menu acts on.
#[derive(Debug)]
enum MenuOrigin {
    System,
    Desktop { x: i32, y: i32 },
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
    screen: ScreenRect,
    fullscreen: bool,

    pub clock: Clock,
    pub status: Status,
    pub brightness: Option<f32>,
    levels: mpsc::Sender<Level>,
    volume_set_at: Option<Instant>,

    pub snapshot: Snapshot,
    pub catalog: Catalog,
    catalog_ready: bool,
    icons: HashMap<IconSource, image::Handle>,
    icons_requested: HashSet<IconSource>,
    pinned: Vec<String>,
    pub dock: Vec<DockEntry>,
    /// Size of each dock icon: 0 at rest, 1 under the pointer.
    lifts: HashMap<IconSource, Spring>,
    hovered: Option<usize>,

    popup: Option<Panel>,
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
    .default_font(Typography::FONT)
    .run()
}

impl Shell {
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
            panels.insert(panel, PanelWindow { id, native: None });
            tasks.push(
                opened
                    .then(window::raw_id::<Message>)
                    .map(move |raw| Message::Ready(panel, raw)),
            );
        }

        let menu = &settings.context_menu;
        let shell = Self {
            tokens: DesignTokens::from_core_config(settings),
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
            screen: surface::screen(),
            fullscreen: false,
            clock: Clock::default(),
            status: Status::default(),
            brightness: None,
            levels: services::level_worker(),
            volume_set_at: None,
            snapshot: Snapshot::default(),
            catalog: Catalog::default(),
            catalog_ready: false,
            icons: HashMap::new(),
            icons_requested: HashSet::new(),
            pinned: Vec::new(),
            dock: Vec::new(),
            lifts: HashMap::new(),
            hovered: None,
            popup: None,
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
        if self.lifts.values().any(Spring::is_animating) {
            all.push(window::frames().map(Message::Frame));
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

    pub fn lift(&self, entry: &DockEntry) -> f32 {
        self.lifts
            .get(&entry.icon)
            .map_or(0.0, |lift| lift.value.clamp(0.0, 1.6))
    }

    pub fn hint(&self) -> &str {
        self.hovered
            .and_then(|index| self.dock.get(index))
            .map_or("", |entry| &entry.label)
    }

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
                for lift in self.lifts.values_mut() {
                    lift.tick(now);
                }
            }
            Message::Key(key) => return self.on_key(key),
            // The switcher never has the keyboard; the other popups close with it.
            Message::Unfocused(id) => {
                if self.panel_of(id).is_some_and(|panel| self.is_open(panel)) {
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
                self.open_system_menu();
            }
            Message::ToggleControl => return self.toggle(Panel::Control),
            Message::ToggleSearch => return self.toggle(Panel::Search),
            Message::DockEnter(index) => self.hover_dock(index),
            Message::DockLeave(index) => {
                if self.hovered == Some(index) {
                    self.leave_dock();
                }
            }
            Message::DockPress(index) => return self.press_dock(index),
            Message::DockMenu(index) => self.open_dock_menu(index),
            Message::MenuAction(action) => return self.on_menu(&action),
            Message::Query(query) => {
                self.query = query;
                return self.refresh_results();
            }
            Message::LaunchResult(index) => return self.launch_result(index),
            Message::SwitchTo(index) => {
                self.selected = index;
                return self.confirm_switch();
            }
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
        let mut tokens = self.tokens.clone();
        if panel == Panel::Menu {
            tokens.glass.backdrop = BackdropType::None;
        }
        if matches!(panel, Panel::Menu | Panel::Bar) {
            tokens.glass.corners = CornerPreference::DoNotRound;
        }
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
            Event::DesktopMenu(x, y) => self.open_desktop_menu(x, y),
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
        let scale = surface::scale(handle);
        let px = |logical: f32| to_pixels(logical, scale);
        let area = surface::work_area();
        let sized = |size: Size| ScreenRect {
            width: px(size.width),
            height: px(size.height),
            ..ScreenRect::default()
        };
        let centered = |outer: ScreenRect, width: i32| outer.x + (outer.width - width) / 2;

        let rect = match panel {
            Panel::Bar | Panel::Dock if self.fullscreen => return surface::hide(handle),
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
                    return surface::hide(handle);
                }
                let size = sized(view::dock_size(self.dock.len()));
                let gap = px(view::DOCK_GAP);
                let strip = self
                    .dock_edge
                    .as_ref()
                    .map_or(area, |edge| edge.resize(size.height + 2 * gap));
                self.dock_rect = ScreenRect {
                    x: centered(strip, size.width),
                    y: strip.y + strip.height - gap - size.height,
                    ..size
                };
                self.dock_rect
            }
            Panel::Hint => {
                let Some(index) = self.hovered else {
                    return surface::hide(handle);
                };
                let width = text_width(self.hint(), Typography::CAPTION).ceil();
                let size = sized(Size::new(width + 24.0, 28.0));
                let slot = self.dock_slot(index, scale);
                ScreenRect {
                    x: centered(slot, size.width),
                    y: slot.y - size.height - px(8.0),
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
        };

        // The windowing layer may have put its own style back.
        surface::make_shell_window(handle, panel.takes_focus());
        if let Err(err) = surface::show_at(handle, rect) {
            tracing::warn!(%err, ?panel, "Could not place the window");
        }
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
        // Mirrored in right-to-left languages, like the icons.
        let index = if self.language.is_right_to_left() {
            self.dock.len().saturating_sub(index + 1)
        } else {
            index
        };
        ScreenRect {
            x: self.dock_rect.x + to_pixels(view::dock_slot_x(index), scale),
            width: to_pixels(view::DOCK_SLOT, scale),
            ..self.dock_rect
        }
    }

    fn open(&mut self, panel: Panel) {
        if self.popup != Some(panel) {
            self.hide(self.popup);
        }
        self.leave_dock();
        self.popup = Some(panel);
        self.place(panel);
        if panel.takes_focus()
            && let Some((handle, _)) = self.panels.get(&panel).and_then(|window| window.native)
        {
            surface::focus(handle);
        }
    }

    fn hide(&self, panel: Option<Panel>) {
        if let Some((handle, _)) = panel
            .and_then(|panel| self.panels.get(&panel))
            .and_then(|window| window.native)
        {
            surface::hide(handle);
        }
    }

    fn close_popup(&mut self) -> Task<Message> {
        let closed = self.popup.take();
        self.hide(closed);
        // Tested alone, the control center has no button to come back.
        if closed == Some(Panel::Control) && self.components == [Component::Control] {
            return self.quit();
        }
        Task::none()
    }

    fn toggle(&mut self, panel: Panel) -> Task<Message> {
        if self.is_open(panel) {
            return self.close_popup();
        }
        if !self.panels.contains_key(&panel) {
            return Task::none();
        }
        match panel {
            Panel::Search => {
                self.query.clear();
                self.results.clear();
                self.selected = 0;
                self.open(panel);
                operation::focus(SEARCH_INPUT_ID)
            }
            Panel::Control => {
                self.open(panel);
                services::ask(status::brightness, Message::Brightness)
            }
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
        if dock == self.dock {
            return Task::none();
        }
        let same_icons = dock.len() == self.dock.len()
            && dock.iter().zip(&self.dock).all(|(a, b)| a.icon == b.icon);
        self.dock = dock;
        if !same_icons {
            self.leave_dock();
            self.lifts
                .retain(|icon, _| self.dock.iter().any(|entry| entry.icon == *icon));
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

    fn lift_mut(&mut self, index: usize) -> Option<&mut Spring> {
        let icon = self.dock.get(index)?.icon.clone();
        Some(
            self.lifts
                .entry(icon)
                .or_insert_with(|| Spring::bouncy(0.0)),
        )
    }

    fn hover_dock(&mut self, index: usize) {
        self.leave_dock();
        if let Some(lift) = self.lift_mut(index) {
            lift.set_target(1.0);
        }
        self.hovered = Some(index);
        if !self.is_open(Panel::Menu) {
            self.place(Panel::Hint);
        }
    }

    fn leave_dock(&mut self) {
        self.hovered = None;
        for lift in self.lifts.values_mut() {
            lift.set_target(0.0);
        }
        self.hide(Some(Panel::Hint));
    }

    fn press_dock(&mut self, index: usize) -> Task<Message> {
        let closed = if self.popup.is_some() {
            self.close_popup()
        } else {
            Task::none()
        };
        let Some(entry) = self.dock.get(index) else {
            return closed;
        };
        let active = self.snapshot.active;
        match entry.windows.as_slice() {
            [] => {
                if let IconSource::App(id) = entry.icon.clone() {
                    services::run("launch", move || apps::launch(&id));
                }
                if let Some(lift) = self.lift_mut(index) {
                    lift.impulse(14.0);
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

    fn open_menu(&mut self, origin: MenuOrigin, items: Vec<MenuItem>) {
        self.menu_origin = origin;
        self.menu_items = items;
        self.menu_generation += 1;
        self.open(Panel::Menu);
    }

    fn open_system_menu(&mut self) {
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
        );
    }

    fn open_desktop_menu(&mut self, x: i32, y: i32) {
        let text = &self.language.strings().menu;
        self.open_menu(
            MenuOrigin::Desktop { x, y },
            context_menu::default_items_for_target(&ContextTarget::Desktop, text),
        );
    }

    fn open_dock_menu(&mut self, index: usize) {
        let text = self.text();
        let Some(entry) = self.dock.get(index).cloned() else {
            return;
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
        self.open_menu(MenuOrigin::Dock(entry), items);
    }

    fn on_menu(&mut self, action: &ActionId) -> Task<Message> {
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
            ("close", MenuOrigin::Dock(entry)) => {
                for window in &entry.windows {
                    windows::close(*window);
                }
            }
            ("pin" | "unpin", MenuOrigin::Dock(entry)) => {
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
        let Some(app) = self.results.get(index) else {
            return Task::none();
        };
        let id = app.id.clone();
        services::run("launch", move || apps::launch(&id));
        self.close_popup()
    }

    // ---- Alt+Tab ----

    fn switch(&mut self, forward: bool, open: Vec<OpenWindow>) -> Task<Message> {
        let mut icons = Task::none();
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
            icons = self.request_icons(sources);
            self.open(Panel::Switcher);
        }
        let count = self.switcher.len();
        self.selected = (self.selected + if forward { 1 } else { count - 1 }) % count;
        icons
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
