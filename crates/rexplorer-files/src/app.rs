//! State of the window and everything that changes it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::{operation, scrollable};
use iced::window::{self, Direction};
use iced::{Color, Event, Point, Size, Subscription, Task, Theme, event, mouse};
use rexplorer_core::config::{self, RexplorerConfig};
use rexplorer_core::context_menu::{self, ActionId, ContextMenuMode, ContextTarget, MenuItem};
use rexplorer_core::desktop::apps;
use rexplorer_core::dwm::WindowHandle;
use rexplorer_core::files::{self, ClipboardFiles, MenuSubject};
use rexplorer_core::i18n::{FilesStrings, Language};
use rexplorer_core::progress::Progress;
use rexplorer_core::{media, pdf, recycle_bin};
use rexplorer_ui::{
    BackdropTexture, DesignTokens, SEARCH_INPUT_ID, Spring, Typography, rasterize_logo_rgba,
    to_iced_theme, window_effects,
};

use crate::archive::{self, Failure, Format};
use crate::dialogs::{self, Compress, Unlock};
use crate::drives::{self, Drive};
use crate::folder::{self, Entry, Location, Problem, SortKey};
use crate::icons::{self, Icons};
use crate::jobs::Jobs;
use crate::menu::{self, Subject};
use crate::motion::Motion;
use crate::preview::{self, Preview};
use crate::quick_look::{self, Made, QuickLook, Sound, Wanted};
use crate::search;
use crate::tab::Tab;
use crate::view::{self, Geometry};
use crate::watch;
use rexplorer_ui::behind::{self, Behind};

const WINDOW_SIZE: Size = Size::new(1040.0, 660.0);
const MIN_SIZE: Size = Size::new(720.0, 460.0);

pub const LIST_ID: &str = "files-list";
pub const RENAME_ID: &str = "files-rename";
pub const ADDRESS_ID: &str = "files-address";

/// A second letter typed within this delay completes the first one.
const TYPE_AHEAD: Duration = Duration::from_millis(900);
/// Details of the shape of a sound.
const WAVE_PARTS: usize = 160;
const NOTICE: Duration = Duration::from_secs(7);
/// Pause between two pictures while a sound plays.
const SOUND_REFRESH: Duration = Duration::from_millis(33);
const DRIVES_REFRESH: Duration = Duration::from_secs(5);

/// Opens the window on `start`, and runs it until it is closed.
pub fn run(settings: RexplorerConfig, start: Option<PathBuf>) -> iced::Result {
    let icon = rasterize_logo_rgba(64)
        .and_then(|(rgba, width, height)| window::icon::from_rgba(rgba, width, height).ok());
    iced::application(
        move || App::boot(&settings, start.clone()),
        App::update,
        view::view,
    )
    .title(|app: &App| app.name_of(&app.tab().location))
    .theme(|app: &App| to_iced_theme(&app.tokens))
    .style(|app: &App, _theme: &Theme| iced::theme::Style {
        // The view draws the window itself, with its own corners.
        background_color: Color::TRANSPARENT,
        text_color: app.tokens.palette.text_primary,
    })
    .subscription(App::subscription)
    .default_font(Typography::FONT)
    .window(window::Settings {
        size: WINDOW_SIZE,
        min_size: Some(MIN_SIZE),
        position: window::Position::Centered,
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        icon,
        ..window::Settings::default()
    })
    .run()
}

/// Usual folder shown in the sidebar.
pub struct Place {
    pub location: Location,
    pub icon: rexplorer_ui::Icon,
    pub label: &'static str,
}

/// Something in front of the files, that appears and disappears smoothly.
pub struct Overlay {
    pub kind: OverlayKind,
    pub open: Spring,
}

pub enum OverlayKind {
    Menu {
        at: Point,
        items: Vec<MenuItem>,
        subject: Subject,
    },
    QuickLook(Box<QuickLook>),
    Confirm(Confirm),
    Unlock(Unlock),
    Compress(Compress),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    DeleteForever,
    EmptyTrash,
}

/// End of an operation on files.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// What to tell when it failed.
    error: Option<String>,
    /// Item to select, and whether to rename it.
    reveal: Option<(PathBuf, bool)>,
    /// Archive that needs a password, and whether one was refused.
    locked: Option<(PathBuf, bool)>,
}

impl Outcome {
    fn failed(error: impl Into<String>) -> Self {
        Self {
            error: Some(error.into()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    WindowReady(window::Id, u64),
    Behind(Behind),
    Resized(Size),
    Maximized(bool),
    Drag,
    Resize(Direction),
    Minimize,
    Zoom,
    Close,
    Frame(Instant),
    Key(Key, Modifiers),
    Modifiers(Modifiers),

    Go(Location),
    Back,
    Forward,
    Up,
    OpenTab(Location),
    SelectTab(usize),
    CloseTab(usize),
    Loaded(u64, u64, Result<Vec<Entry>, Problem>),
    Changed(PathBuf),
    CheckDrives,
    Drives(Vec<Drive>),
    Icons(Vec<icons::Loaded>),

    Press(usize),
    Open(usize),
    Background,
    ItemMenu(usize),
    BackgroundMenu,
    PlaceMenu(Location),
    Scrolled(f32),
    SortBy(SortKey),
    /// Large icons, or the list.
    ShowIcons(bool),
    Hover(usize),
    Unhover(usize),
    OpenSearch,
    SortMenu,
    MoreMenu,
    Search(String),
    Found(u64, search::Results),

    EditAddress,
    AddressInput(String),
    AddressSubmit,
    RenameInput(String),
    RenameSubmit,

    MenuAction(ActionId),
    /// Menu entry that also has a button.
    MenuShortcut(&'static str),
    CloseOverlay,
    ConfirmYes,
    Previewed(PathBuf, Preview),
    Look(quick_look::Action),
    Made(PathBuf, Made),
    Extract(PathBuf),
    Ask(dialogs::Action),
    Opened(Result<Option<Location>, String>),
    Done(Outcome),
    JobDone(u64, Outcome),
    CancelJob(u64),
    NoticeExpired(u64),
}

#[allow(clippy::struct_excessive_bools)] // Independent switches, not a state.
pub struct App {
    pub tokens: DesignTokens,
    /// Glass of the panels and buttons, that bends what lies behind the window.
    pub glass: DesignTokens,
    /// Glass of the window itself, that only keeps its colors.
    pub paper: DesignTokens,
    /// Denser glass, for a panel with text to read.
    pub reading_glass: DesignTokens,
    /// Fields and buttons of such a panel: they bend its color, not what lies behind the window,
    /// that would hide their text.
    pub on_panel: DesignTokens,
    pub language: Language,
    menu_mode: ContextMenuMode,
    window: Option<(window::Id, u64)>,
    size: Size,
    pub maximized: bool,
    modifiers: Modifiers,

    pub places: Vec<Place>,
    /// Folders the user added to the sidebar.
    pub pinned: Vec<PathBuf>,
    pub drives: Vec<Drive>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
    pub icon_view: bool,
    show_hidden: bool,
    pub icons: Icons,
    pub motion: Motion,
    /// Item under the pointer.
    hovered: Option<usize>,
    /// The search field was opened, even if nothing is typed yet.
    search_open: bool,

    pub overlay: Option<Overlay>,
    /// Loudness of the previews.
    pub sound: Sound,
    /// Last format chosen for an archive.
    format: Format,
    pub renaming: Option<(PathBuf, String)>,
    pub address: Option<String>,
    /// Files cut here, shown faded until they are pasted.
    pub cut: HashSet<PathBuf>,
    pub notice: Option<String>,
    notice_id: u64,
    typed: Option<(String, Instant)>,

    /// Operations shown with their progress.
    pub jobs: Jobs,
    /// Since when something is awaited, and the angle of the wheel that says so.
    waiting: Option<Instant>,
    pub wheel: f32,

    /// Operations still using this process.
    running: usize,
    /// Closed by the user, but waiting for them to end.
    closing: bool,
}

impl App {
    fn boot(settings: &RexplorerConfig, start: Option<PathBuf>) -> (Self, Task<Message>) {
        let language = settings.interface_language();
        let home = dirs::home_dir().map_or(Location::Computer, Location::Folder);
        let (location, reveal) = match start.map(|path| std::path::absolute(&path).unwrap_or(path))
        {
            Some(path) if path.is_dir() => (Location::Folder(path), None),
            Some(path) if path.exists() => (
                path.parent()
                    .map_or(home, |folder| Location::Folder(folder.to_path_buf())),
                Some((path, false)),
            ),
            _ => (home, None),
        };
        let menu_mode = if settings.context_menu.intercept_files {
            settings.context_menu.mode
        } else {
            ContextMenuMode::ClassicWindows
        };
        let tokens = DesignTokens::from_core_config(settings);
        let mut reading_glass = tokens.clone();
        reading_glass.glass.elevated_opacity = 0.985;
        let shade = if tokens.is_dark() { 44 } else { 232 };
        let panel: Arc<[u8]> = [shade, shade, shade + 2, 255].repeat(16).into();
        let on_panel = tokens
            .clone()
            .with_backdrop(BackdropTexture::from_pixels(4, 4, panel));
        let mut glass = tokens.clone();
        glass.glass.blur_strength = 0.8;
        // Fields and rows of tabs stay readable over anything.
        glass.palette.surface_recessed = if glass.is_dark() {
            Color::from_rgba(0.07, 0.07, 0.08, 0.66)
        } else {
            Color::from_rgba(0.90, 0.90, 0.92, 0.72)
        };
        let mut app = Self {
            paper: tokens.clone(),
            tokens,
            glass,
            reading_glass,
            on_panel,
            language,
            menu_mode,
            window: None,
            size: WINDOW_SIZE,
            maximized: false,
            modifiers: Modifiers::default(),
            places: places(&language.strings().files),
            pinned: settings.files.pinned.clone(),
            drives: Vec::new(),
            tabs: vec![Tab::new(0, location)],
            active: 0,
            next_id: 1,
            icon_view: settings.files.icon_view,
            show_hidden: settings.files.show_hidden,
            icons: Icons::default(),
            motion: Motion::new(settings.files.icon_view),
            hovered: None,
            search_open: false,
            overlay: None,
            sound: Sound {
                volume: 0.8,
                is_muted: false,
            },
            format: Format::Zip,
            renaming: None,
            address: None,
            cut: HashSet::new(),
            notice: None,
            notice_id: 0,
            typed: None,
            jobs: Jobs::default(),
            waiting: None,
            wheel: 0.0,
            running: 0,
            closing: false,
        };
        app.tab_mut().reveal = reveal;
        let window = window::oldest().and_then(|id| {
            window::raw_id::<Message>(id).map(move |raw| Message::WindowReady(id, raw))
        });
        let load = app.reload();
        app.motion.leave(0.0);
        app.follow(true);
        (app, Task::batch([window, load, check_drives()]))
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            event::listen_with(on_event),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
            window::close_requests().map(|_| Message::Close),
            iced::time::every(DRIVES_REFRESH).map(|_| Message::CheckDrives),
        ];
        if let Some((_, raw)) = self.window.filter(|_| self.tokens.glass.enabled) {
            all.push(Subscription::run_with(raw, behind::behind).map(Message::Behind));
        }
        if let Location::Folder(folder) = &self.tab().location {
            all.push(Subscription::run_with(folder.clone(), watch::changes).map(Message::Changed));
        }
        if self
            .overlay
            .as_ref()
            .is_some_and(|overlay| overlay.open.is_animating())
            || self.motion.is_animating()
            || self.waiting.is_some()
            || !self.jobs.is_empty()
            || self.look().is_some_and(QuickLook::is_moving)
        {
            all.push(window::frames().map(Message::Frame));
        } else if self.look().is_some_and(QuickLook::is_heard) {
            let ticks = iced::time::every(SOUND_REFRESH);
            all.push(ticks.map(|_| Message::Look(quick_look::Action::Tick)));
        }
        Subscription::batch(all)
    }

    pub fn text(&self) -> &'static FilesStrings {
        &self.language.strings().files
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn window_size(&self) -> Size {
        self.size
    }

    /// Corners of the window. Its panels follow them at a distance, on a smaller circle.
    pub fn window_radius(&self) -> f32 {
        let card = self.tokens.radius.card;
        if self.maximized || card == 0.0 {
            0.0
        } else {
            card + 10.0
        }
    }

    pub fn geometry(&self) -> Geometry {
        Geometry::new(
            self.size,
            view::tab_bar_height(self),
            self.tab().shows_drives(),
            self.icon_view,
        )
    }

    /// Name shown for a place: translated for the usual ones.
    pub fn name_of(&self, location: &Location) -> String {
        if let Some(place) = self.places.iter().find(|place| place.location == *location) {
            return place.label.to_owned();
        }
        match location {
            Location::Computer => self.text().computer.to_owned(),
            Location::Trash => self.text().trash.to_owned(),
            Location::Folder(path) => match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => self
                    .drives
                    .iter()
                    .find(|drive| drive.root == *path)
                    .map_or_else(
                        || path.to_string_lossy().into_owned(),
                        |drive| drive.label(self.text().local_disk),
                    ),
            },
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let is_frame = matches!(message, Message::Frame(_) | Message::Behind(_));
        // What scrolls into view is already lit.
        let at_once = matches!(
            message,
            Message::Scrolled(_) | Message::Loaded(..) | Message::Found(..) | Message::ShowIcons(_)
        );
        let task = self.handle(message);
        if is_frame {
            return task;
        }
        self.follow(at_once);
        // Whatever happened may have brought new files on screen.
        let visible = self.geometry().visible(self.tab());
        let entries = self.tabs[self.active]
            .entries
            .get(visible)
            .unwrap_or_default();
        match self.icons.next(entries.iter(), self.icon_view) {
            Some(request) => Task::batch([task, blocking(|| request.load(), Message::Icons)]),
            None => task,
        }
    }

    /// A folder, a search or a preview that takes time.
    pub fn is_waiting(&self) -> bool {
        /// Something fast never shows the wheel.
        const PATIENCE: Duration = Duration::from_millis(250);
        self.waiting
            .is_some_and(|since| since.elapsed() >= PATIENCE)
    }

    #[allow(clippy::unused_self)] // Read next to what it moves.
    fn wheel_angle(&self, now: Instant) -> f32 {
        /// Seconds per turn.
        const TURN: f32 = 0.85;
        static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        let elapsed = now.saturating_duration_since(*START).as_secs_f32();
        (elapsed / TURN).fract() * std::f32::consts::TAU
    }

    /// Sends everything that moves to its new place.
    fn follow(&mut self, at_once: bool) {
        let is_reading = matches!(
            &self.overlay,
            Some(Overlay {
                kind: OverlayKind::QuickLook(look),
                ..
            }) if look.content.is_none()
        );
        if self.tab().loading || is_reading {
            self.waiting.get_or_insert_with(Instant::now);
        } else {
            self.waiting = None;
        }
        let tabs: Vec<(u64, String)> = self
            .tabs
            .iter()
            .map(|tab| (tab.id, self.name_of(&tab.location)))
            .collect();
        self.motion.set_tabs(&tabs, self.tab().id);

        match view::place_offset(self) {
            Some(offset) => {
                if self.motion.place_shown.value < 0.02 {
                    self.motion.place.snap_to(offset);
                } else {
                    self.motion.place.set_target(offset);
                }
                self.motion.place_shown.set_target(1.0);
            }
            None => {
                self.motion.place_shown.set_target(0.0);
            }
        }
        let in_trash = self.tab().location == Location::Trash;
        self.motion.trash_shown.set_target(f32::from(in_trash));

        let search = (self.search_open || self.tab().is_searching()) && !in_trash;
        self.motion.search.set_target(f32::from(search));
        self.motion.view.set_target(f32::from(!self.icon_view));

        let visible = self.geometry().visible(self.tab());
        let tab = &self.tabs[self.active];
        if !tab.loading || !tab.entries.is_empty() {
            self.motion.arrive();
        }
        let hovered = self
            .hovered
            .and_then(|index| tab.entries.get(index))
            .map(|entry| &entry.path);
        let items: Vec<_> = tab
            .entries
            .get(visible)
            .unwrap_or_default()
            .iter()
            .map(|entry| (&entry.path, tab.selected.contains(&entry.path)))
            .collect();
        self.motion.light(&items, hovered, at_once);
    }

    #[allow(clippy::too_many_lines)] // One arm per message.
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowReady(id, raw) => {
                self.window = Some((id, raw));
                if let Err(err) = window_effects::hide_caption_buttons(raw).and_then(|()| {
                    window_effects::draw_own_shape(raw, &self.tokens, self.window_radius())
                }) {
                    tracing::warn!(%err, "Could not apply the window material");
                }
            }
            Message::Behind(behind) => {
                behind::received();
                // Dark text needs a light ground, even over a dark wallpaper.
                let is_dark = self.tokens.is_dark();
                self.glass.glass.elevated_opacity = if is_dark { 0.60 } else { 0.82 };
                self.reading_glass.glass.elevated_opacity = 0.84;
                self.glass.backdrop = Some(behind.sharp.clone());
                self.reading_glass.backdrop = Some(behind.sharp);
                self.paper.backdrop = Some(behind.soft);
                // These pictures are blurred already: the processor has enough to draw.
                if rexplorer_ui::is_software() {
                    for tokens in [&mut self.glass, &mut self.reading_glass, &mut self.paper] {
                        tokens.glass.blur_strength = 0.0;
                    }
                }
                self.motion.glass.set_target(1.0);
            }
            Message::Resized(size) => {
                self.size = size;
                if let Some((id, raw)) = self.window {
                    window_effects::refresh_transparency(raw);
                    let _ = window_effects::hide_caption_buttons(raw);
                    return window::is_maximized(id).map(Message::Maximized);
                }
            }
            Message::Maximized(maximized) => self.maximized = maximized,
            Message::Drag => return self.with_window(window::drag),
            Message::Resize(direction) => {
                return self.with_window(|id| window::drag_resize(id, direction));
            }
            Message::Minimize => return self.with_window(|id| window::minimize(id, true)),
            Message::Zoom => return self.with_window(window::toggle_maximize),
            Message::Close => return self.close(),
            Message::Frame(now) => {
                self.motion.tick(now);
                self.jobs.tick(now);
                self.wheel = self.wheel_angle(now);
                if let Some(overlay) = &mut self.overlay {
                    overlay.open.tick(now);
                    if let OverlayKind::QuickLook(look) = &mut overlay.kind {
                        look.tick(now);
                    }
                    if overlay.open.target == 0.0 && !overlay.open.is_animating() {
                        self.overlay = None;
                    }
                }
            }
            Message::JobDone(id, outcome) => {
                self.jobs.finish(id);
                return self.done(outcome);
            }
            Message::CancelJob(id) => self.jobs.cancel(id),
            Message::Key(key, modifiers) => return self.on_key(&key, modifiers),
            Message::Modifiers(modifiers) => self.modifiers = modifiers,

            Message::Go(location) | Message::Opened(Ok(Some(location))) => {
                return self.go(location);
            }
            Message::Back => {
                if let Some(location) = self.tab_mut().back.pop() {
                    let tab = self.tab_mut();
                    let former = tab.location.clone();
                    tab.forward.push(former);
                    return self.show(location, -1.0);
                }
            }
            Message::Forward => {
                if let Some(location) = self.tab_mut().forward.pop() {
                    let tab = self.tab_mut();
                    let former = tab.location.clone();
                    tab.back.push(former);
                    return self.show(location, 1.0);
                }
            }
            Message::Up => {
                let former = self.tab().location.clone();
                if let Some(parent) = former.parent() {
                    let task = self.go(parent);
                    self.motion.leave(-1.0);
                    // The place just left stays selected.
                    if let Location::Folder(path) = former {
                        let tab = self.tab_mut();
                        if let Some(index) = tab.index_of(&path) {
                            tab.select_only(index);
                        } else {
                            tab.reveal = Some((path, false));
                        }
                    }
                    return task;
                }
            }
            Message::OpenTab(location) => return self.open_tab(location, true),
            Message::SelectTab(index) => return self.select_tab(index),
            Message::CloseTab(index) => return self.close_tab(index),
            Message::Loaded(id, reading, result) => return self.loaded(id, reading, result),
            Message::Changed(folder) => {
                let tab = self.tab();
                if tab.location.folder() == Some(&folder) && !tab.is_searching() {
                    return self.reload();
                }
            }
            Message::CheckDrives => return check_drives(),
            Message::Drives(drives) => {
                if drives != self.drives {
                    self.drives = drives;
                    let unnamed = self.text().local_disk;
                    for tab in &mut self.tabs {
                        if tab.shows_drives() {
                            tab.loading = false;
                            tab.fill(drive_entries(&self.drives, unnamed));
                        }
                    }
                }
            }
            Message::Icons(loaded) => {
                self.icons.store(loaded);
                self.motion.pictures_appear();
            }

            Message::Press(index) => {
                let rename = self.commit_rename();
                self.address = None;
                let (shift, command) = (self.modifiers.shift(), self.modifiers.command());
                let tab = self.tab_mut();
                match (shift, command) {
                    (true, _) => tab.extend_to(index),
                    (false, true) => tab.toggle(index),
                    (false, false) => tab.select_only(index),
                }
                return rename;
            }
            Message::Open(index) => {
                if !self.modifiers.shift() && !self.modifiers.command() {
                    self.tab_mut().select_only(index);
                    return self.open_selection();
                }
            }
            Message::Background => {
                self.address = None;
                self.search_open = false;
                self.tab_mut().clear_selection();
                return self.commit_rename();
            }
            Message::ItemMenu(index) => {
                let rename = self.commit_rename();
                let tab = self.tab_mut();
                let selected = tab
                    .entries
                    .get(index)
                    .is_some_and(|entry| tab.selected.contains(&entry.path));
                if !selected {
                    tab.select_only(index);
                }
                return Task::batch([rename, self.open_menu(Subject::Selection)]);
            }
            Message::BackgroundMenu => {
                self.tab_mut().clear_selection();
                let rename = self.commit_rename();
                return Task::batch([rename, self.open_menu(Subject::Background)]);
            }
            Message::PlaceMenu(location) => return self.open_menu(Subject::Place(location)),
            Message::Scrolled(offset) => {
                self.tab_mut().scroll = offset;
                self.hovered = None;
            }
            Message::Hover(index) => self.hovered = Some(index),
            Message::Unhover(index) => {
                // The next item may already have the pointer.
                if self.hovered == Some(index) {
                    self.hovered = None;
                }
            }
            Message::SortBy(key) => self.sort_by(key),
            Message::SortMenu => {
                let items = menu::for_sort(self.tab(), self.text());
                self.show_menu(items, Subject::Background);
            }
            Message::MoreMenu => {
                let subject = if self.tab().selected.is_empty() {
                    Subject::Background
                } else {
                    Subject::Selection
                };
                return self.open_menu(subject);
            }
            Message::OpenSearch => return self.open_search(),
            Message::ShowIcons(icon_view) => {
                if icon_view == self.icon_view {
                    return Task::none();
                }
                self.icon_view = icon_view;
                self.motion.leave(0.0);
                self.save_preferences();
                return self.keep_cursor_visible();
            }
            Message::Search(query) => return self.search(query),
            Message::Found(reading, results) => {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.reading == reading) {
                    tab.loading = !results.done;
                    tab.more = results.more;
                    tab.fill(results.entries);
                }
            }

            Message::EditAddress => {
                let path = self
                    .tab()
                    .location
                    .folder()
                    .map_or_else(String::new, |path| path.to_string_lossy().into_owned());
                self.address = Some(path);
                return operation::focus(ADDRESS_ID).chain(operation::select_all(ADDRESS_ID));
            }
            Message::AddressInput(value) => self.address = Some(value),
            Message::AddressSubmit => return self.submit_address(),
            Message::RenameInput(value) => {
                if let Some((_, name)) = &mut self.renaming {
                    *name = value;
                }
            }
            Message::RenameSubmit => return self.commit_rename(),

            Message::MenuAction(action) => {
                if let Some(Overlay {
                    kind: OverlayKind::Menu { subject, .. },
                    open,
                }) = &self.overlay
                    // A second click while it closes must not count.
                    && open.target > 0.0
                {
                    let subject = subject.clone();
                    self.close_overlay();
                    return self.act(&action, &subject);
                }
            }
            Message::MenuShortcut(name) => {
                return self.act(&ActionId::Custom(name.to_owned()), &Subject::Background);
            }
            Message::CloseOverlay => self.close_overlay(),
            Message::ConfirmYes => return self.confirmed(),
            Message::Previewed(path, preview) => {
                let (sound, room) = (self.sound, self.look_room());
                if let Some(look) = self.open_look()
                    && look.entry.path == path
                {
                    let wanted = look.show(preview, sound, room);
                    let top = scrollable::AbsoluteOffset { x: 0.0, y: 0.0 };
                    return Task::batch([
                        operation::scroll_to(quick_look::SCROLL_ID, top),
                        make(wanted),
                    ]);
                }
            }
            Message::Look(action) => return self.look_at(action),
            Message::Made(path, made) => {
                let room = self.look_room();
                if let Some(look) = self.open_look()
                    && look.entry.path == path
                {
                    return make(look.made(made, room));
                }
            }
            Message::Extract(path) => {
                self.close_overlay();
                return self.extract(path, None);
            }
            Message::Ask(action) => return self.answer(action),
            Message::Opened(Ok(None)) => {}
            Message::Opened(Err(error)) => return self.tell(error),
            Message::Done(outcome) => return self.done(outcome),
            Message::NoticeExpired(id) => {
                if id == self.notice_id {
                    self.notice = None;
                }
            }
        }
        Task::none()
    }

    fn with_window(&self, work: impl Fn(window::Id) -> Task<Message>) -> Task<Message> {
        self.window.map_or_else(Task::none, |(id, _)| work(id))
    }

    fn handle_of_window(&self) -> Option<WindowHandle> {
        let (_, raw) = self.window?;
        WindowHandle::from_raw(isize::try_from(raw.cast_signed()).ok()?)
    }

    /// Closes the window, but lets a copy under way finish.
    fn close(&mut self) -> Task<Message> {
        if self.running == 0 {
            return iced::exit();
        }
        self.closing = true;
        self.with_window(|id| window::set_mode(id, window::Mode::Hidden))
    }

    /// Shows a short message at the bottom of the window for a while.
    fn tell(&mut self, notice: impl Into<String>) -> Task<Message> {
        self.notice = Some(notice.into());
        self.notice_id += 1;
        let id = self.notice_id;
        blocking(
            move || std::thread::sleep(NOTICE),
            move |()| Message::NoticeExpired(id),
        )
    }

    fn save_preferences(&self) {
        let (icon_view, show_hidden) = (self.icon_view, self.show_hidden);
        let pinned = self.pinned.clone();
        std::thread::spawn(move || {
            let result = config::load().and_then(|mut settings| {
                settings.files.icon_view = icon_view;
                settings.files.show_hidden = show_hidden;
                settings.files.pinned = pinned;
                config::save(&settings)
            });
            if let Err(err) = result {
                tracing::warn!(%err, "Could not save the preferences");
            }
        });
    }

    // Navigation ---------------------------------------------------------------------------------

    fn go(&mut self, location: Location) -> Task<Message> {
        let tab = self.tab_mut();
        if tab.location != location {
            let former = std::mem::replace(&mut tab.location, location.clone());
            tab.back.push(former);
            tab.forward.clear();
        }
        self.show(location, 1.0)
    }

    /// Opens a place whose files come from `side`: 1 for the right, -1 for the left.
    fn show(&mut self, location: Location, side: f32) -> Task<Message> {
        self.forget_edits();
        self.search_open = false;
        self.motion.leave(side);
        self.tab_mut().show(location);
        Task::batch([scroll_to(0.0), self.reload()])
    }

    /// Leaves any field being edited without applying it.
    fn forget_edits(&mut self) {
        self.renaming = None;
        self.address = None;
        self.notice = None;
        self.close_overlay();
    }

    /// Reads the current place again.
    fn reload(&mut self) -> Task<Message> {
        self.next_id += 1;
        let reading = self.next_id;
        let (show_hidden, language) = (self.show_hidden, self.language);
        let drives = drive_entries(&self.drives, self.text().local_disk);
        let tab = self.tab_mut();
        tab.reading = reading;
        tab.search = None;
        tab.more = false;
        if tab.location == Location::Computer {
            tab.problem = None;
            tab.loading = drives.is_empty();
            tab.fill(drives);
            return check_drives();
        }
        tab.loading = true;
        let (id, location) = (tab.id, tab.location.clone());
        blocking(
            move || folder::read(&location, show_hidden, language),
            move |result| Message::Loaded(id, reading, result),
        )
    }

    fn loaded(
        &mut self,
        id: u64,
        reading: u64,
        result: Result<Vec<Entry>, Problem>,
    ) -> Task<Message> {
        let is_active = self.tab().id == id;
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return Task::none();
        };
        if tab.reading != reading {
            return Task::none();
        }
        tab.loading = false;
        tab.problem = result.as_ref().err().copied();
        tab.fill(result.unwrap_or_default());
        let Some((path, rename)) = tab.reveal.take() else {
            return Task::none();
        };
        let Some(index) = tab.index_of(&path) else {
            // Not there yet: the next change of the folder brings it.
            tab.reveal = Some((path, rename));
            return Task::none();
        };
        tab.select_only(index);
        if !is_active {
            return Task::none();
        }
        let scroll = self.keep_cursor_visible();
        if rename {
            return scroll.chain(self.start_rename());
        }
        scroll
    }

    fn open_tab(&mut self, location: Location, front: bool) -> Task<Message> {
        self.next_id += 1;
        let tab = Tab::new(self.next_id, location);
        let position = self.active + 1;
        self.tabs.insert(position, tab);
        if front {
            self.active = position;
            return self.show(self.tab().location.clone(), 1.0);
        }
        // Read now, so that it is ready when selected.
        let former = std::mem::replace(&mut self.active, position);
        let load = self.reload();
        self.active = former;
        load
    }

    fn select_tab(&mut self, index: usize) -> Task<Message> {
        if index >= self.tabs.len() || index == self.active {
            return Task::none();
        }
        self.forget_edits();
        self.search_open = false;
        self.motion
            .leave(if index > self.active { 1.0 } else { -1.0 });
        self.active = index;
        let scroll = scroll_to(self.tab().scroll);
        if self.tab().is_searching() {
            return scroll;
        }
        // Only the tab on screen is watched: catch up with the changes.
        Task::batch([scroll, self.reload()])
    }

    fn close_tab(&mut self, index: usize) -> Task<Message> {
        if self.tabs.len() == 1 {
            return self.close();
        }
        if index >= self.tabs.len() {
            return Task::none();
        }
        let was_active = index == self.active;
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active -= 1;
        }
        if !was_active {
            return Task::none();
        }
        self.forget_edits();
        self.motion
            .leave(if self.active >= index { 1.0 } else { -1.0 });
        Task::batch([scroll_to(self.tab().scroll), self.reload()])
    }

    fn search(&mut self, query: String) -> Task<Message> {
        if self.tab().location == Location::Trash {
            return Task::none();
        }
        let folder = self.tab().location.folder().map(Path::to_path_buf);
        let drives = self.drives.iter().map(|drive| drive.root.clone()).collect();
        self.next_id += 1;
        let reading = self.next_id;
        let (show_hidden, language) = (self.show_hidden, self.language);
        let tab = self.tab_mut();
        // The former results stay until the new ones come, a few milliseconds later.
        if !tab.is_searching() || query.trim().is_empty() {
            tab.entries.clear();
        }
        tab.query = query;
        tab.clear_selection();
        tab.scroll = 0.0;
        if !tab.is_searching() {
            return Task::batch([scroll_to(0.0), self.reload()]);
        }
        tab.reading = reading;
        tab.loading = true;
        tab.problem = None;
        let (task, handle) = Task::run(
            search::start(folder, drives, &tab.query, show_hidden, language),
            move |event| Message::Found(reading, event),
        )
        .abortable();
        tab.search = Some(handle.abort_on_drop());
        Task::batch([scroll_to(0.0), task])
    }

    fn open_search(&mut self) -> Task<Message> {
        if self.tab().location == Location::Trash {
            return Task::none();
        }
        self.search_open = true;
        operation::focus(SEARCH_INPUT_ID)
    }

    fn sort_by(&mut self, key: SortKey) {
        self.tab_mut().sort_by(key);
        self.motion.leave(0.0);
    }

    fn submit_address(&mut self) -> Task<Message> {
        let Some(typed) = self.address.take() else {
            return Task::none();
        };
        if typed.trim().is_empty() {
            return Task::none();
        }
        blocking(
            move || {
                let path = folder::parse_path(&typed);
                if path.is_dir() {
                    return Ok(Some(Location::Folder(path)));
                }
                // A file opens, like in Explorer.
                if path.is_file() {
                    return open_path(&path).map(|()| None).map_err(|()| typed);
                }
                Err(typed)
            },
            {
                let template = self.text().open_failed;
                move |result: Result<_, String>| {
                    Message::Opened(result.map_err(|name| fill(template, &name)))
                }
            },
        )
    }

    // Selection ----------------------------------------------------------------------------------

    fn keep_cursor_visible(&mut self) -> Task<Message> {
        let geometry = self.geometry();
        let tab = self.tab_mut();
        let Some(index) = tab.cursor_index() else {
            return Task::none();
        };
        let Some(scroll) = geometry.scroll_showing(index, tab.scroll) else {
            return Task::none();
        };
        tab.scroll = scroll;
        scroll_to(scroll)
    }

    fn move_cursor(&mut self, key: Named, extend: bool) -> Task<Message> {
        let geometry = self.geometry();
        let tab = self.tab_mut();
        let Some(last) = tab.entries.len().checked_sub(1) else {
            return Task::none();
        };
        let page = geometry.items_per_page();
        let columns = geometry.columns;
        let target = match (tab.cursor_index(), key) {
            (_, Named::End) => last,
            (None, _) | (_, Named::Home) => 0,
            (Some(at), Named::ArrowUp) => at.checked_sub(columns).unwrap_or(at),
            (Some(at), Named::ArrowDown) if at + columns <= last => at + columns,
            // From the row before last, down reaches the end of a shorter last row.
            (Some(at), Named::ArrowDown) if at / columns < last / columns => last,
            (Some(at), Named::ArrowLeft) if columns > 1 => at.saturating_sub(1),
            (Some(at), Named::ArrowRight) if columns > 1 => (at + 1).min(last),
            (Some(at), Named::PageUp) => at.saturating_sub(page),
            (Some(at), Named::PageDown) => (at + page).min(last),
            (Some(at), _) => at,
        };
        if extend {
            tab.extend_to(target);
        } else {
            tab.select_only(target);
        }
        Task::batch([self.keep_cursor_visible(), self.follow_with_quick_look()])
    }

    /// Goes to the next item starting with the letters typed.
    fn type_ahead(&mut self, letters: &str) -> Task<Message> {
        let now = Instant::now();
        let mut typed = match self.typed.take() {
            Some((typed, at)) if now.duration_since(at) < TYPE_AHEAD => typed,
            _ => String::new(),
        };
        typed.push_str(&letters.to_lowercase());
        let tab = self.tab_mut();
        let count = tab.entries.len();
        // A single letter moves on from the current item, more letters may still match it.
        let from = tab
            .cursor_index()
            .map_or(0, |at| at + usize::from(typed.chars().count() == 1));
        let found = (0..count)
            .map(|step| (from + step) % count)
            .find(|index| tab.entries[*index].name.to_lowercase().starts_with(&typed));
        self.typed = Some((typed, now));
        let Some(index) = found else {
            return Task::none();
        };
        self.tab_mut().select_only(index);
        self.keep_cursor_visible()
    }

    // Keyboard -----------------------------------------------------------------------------------

    #[allow(clippy::too_many_lines)] // One arm per shortcut.
    fn on_key(&mut self, key: &Key, modifiers: Modifiers) -> Task<Message> {
        if *key == Key::Named(Named::Escape) {
            return self.escape();
        }
        let open_overlay = self
            .overlay
            .as_ref()
            .filter(|overlay| overlay.open.target > 0.0)
            .map(|overlay| &overlay.kind);
        match open_overlay {
            Some(OverlayKind::Confirm(_)) => {
                return if *key == Key::Named(Named::Enter) {
                    self.confirmed()
                } else {
                    Task::none()
                };
            }
            Some(OverlayKind::Menu { .. }) => {
                self.close_overlay();
                return Task::none();
            }
            Some(OverlayKind::Unlock(_) | OverlayKind::Compress(_)) => {
                return if *key == Key::Named(Named::Enter) {
                    self.answer(dialogs::Action::Submit)
                } else {
                    Task::none()
                };
            }
            Some(OverlayKind::QuickLook(_)) | None => {}
        }

        let selection = Subject::Selection;
        let (command, shift, alt) = (modifiers.command(), modifiers.shift(), modifiers.alt());
        let custom = |name: &str| ActionId::Custom(name.to_owned());
        match key {
            Key::Named(named) => match named {
                Named::Enter if alt => {
                    let subject = if self.tab().selected.is_empty() {
                        Subject::Background
                    } else {
                        selection
                    };
                    self.act(&ActionId::ShowProperties, &subject)
                }
                Named::Enter if command => self.act(&ActionId::OpenInNewTab, &selection),
                Named::Enter => self.open_selection(),
                Named::Space => self.act(&custom("quick-look"), &selection),
                Named::Backspace | Named::BrowserBack => self.handle(Message::Back),
                Named::BrowserForward => self.handle(Message::Forward),
                Named::ArrowLeft if alt => self.handle(Message::Back),
                Named::ArrowRight if alt => self.handle(Message::Forward),
                Named::ArrowUp if alt => self.handle(Message::Up),
                Named::Delete if self.tab().location == Location::Trash => {
                    self.act(&custom("delete"), &selection)
                }
                Named::Delete => self.act(&ActionId::DeleteToTrash, &selection),
                Named::F2 => self.act(&ActionId::Rename, &selection),
                Named::F4 if alt => self.close(),
                Named::F5 => self.act(&ActionId::RefreshDesktop, &selection),
                Named::F10 if shift => {
                    let subject = if self.tab().selected.is_empty() {
                        Subject::Background
                    } else {
                        selection
                    };
                    self.act(&ActionId::OpenClassicMenu, &subject)
                }
                Named::Tab if command => {
                    let count = self.tabs.len();
                    let step = if shift { count - 1 } else { 1 };
                    self.select_tab((self.active + step) % count)
                }
                Named::ArrowUp
                | Named::ArrowDown
                | Named::ArrowLeft
                | Named::ArrowRight
                | Named::Home
                | Named::End
                | Named::PageUp
                | Named::PageDown => self.move_cursor(*named, shift),
                _ => Task::none(),
            },
            Key::Character(text) if command && !alt => {
                match (text.to_lowercase().as_str(), shift) {
                    ("a", false) => {
                        self.tab_mut().select_all();
                        Task::none()
                    }
                    ("c", false) => self.act(&custom("copy"), &selection),
                    ("x", false) => self.act(&custom("cut"), &selection),
                    ("v", false) => self.act(&custom("paste"), &Subject::Background),
                    ("c", true) => self.act(&ActionId::CopyPath, &selection),
                    ("n", true) => self.act(&custom("new-folder"), &Subject::Background),
                    ("t", false) => self.open_tab(self.tab().location.clone(), true),
                    ("w", false) => self.close_tab(self.active),
                    ("l", false) => self.handle(Message::EditAddress),
                    ("f", false) => self.open_search(),
                    // The keys of the French keyboard type `&` and `é`.
                    ("1" | "&", _) => self.handle(Message::ShowIcons(true)),
                    ("2" | "é", _) => self.handle(Message::ShowIcons(false)),
                    ("h", false) => self.act(&custom("hidden-files"), &Subject::Background),
                    _ => Task::none(),
                }
            }
            // `AltGr` reports Ctrl and Alt together, and types real characters.
            Key::Character(text) if command == alt => self.type_ahead(text),
            _ => Task::none(),
        }
    }

    /// Leaves the innermost thing open.
    fn escape(&mut self) -> Task<Message> {
        if self.renaming.take().is_some() || self.address.take().is_some() {
            return Task::none();
        }
        if self.overlay.is_some() {
            self.close_overlay();
        } else if self.search_open && self.tab().query.is_empty() {
            self.search_open = false;
        } else if self.tab().query.is_empty() {
            self.tab_mut().clear_selection();
            self.cut.clear();
        } else {
            return self.search(String::new());
        }
        Task::none()
    }

    // Overlays -----------------------------------------------------------------------------------

    fn close_overlay(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            overlay.open.set_target(0.0);
            if let OverlayKind::QuickLook(look) = &mut overlay.kind {
                look.stop();
            }
        }
    }

    fn open_overlay(&mut self, kind: OverlayKind) {
        let mut open = Spring::smooth(0.0);
        open.set_target(1.0);
        self.overlay = Some(Overlay { kind, open });
    }

    fn open_menu(&mut self, subject: Subject) -> Task<Message> {
        if self.menu_mode == ContextMenuMode::ClassicWindows
            && !matches!(subject, Subject::Place(_))
            && self.tab().location.folder().is_some()
        {
            return self.act(&ActionId::OpenClassicMenu, &subject);
        }
        let text = self.language.strings();
        let location = &self.tab().location;
        let context = menu::Context {
            can_paste: files::clipboard_has_files(),
            show_hidden: self.show_hidden,
            pinned: self
                .pinnable(&subject)
                .map(|path| self.pinned.contains(&path)),
        };
        let items = match &subject {
            Subject::Selection => {
                menu::for_selection(&self.tab().selection(), location, context, text)
            }
            Subject::Background => menu::for_background(location, context, text),
            Subject::Place(place) => menu::for_place(place, context, text),
        };
        self.show_menu(items, subject);
        Task::none()
    }

    fn show_menu(&mut self, items: Vec<MenuItem>, subject: Subject) {
        let at = view::menu_position(pointer(), &items, self.size);
        self.open_overlay(OverlayKind::Menu { at, items, subject });
    }

    fn quick_look(&mut self) -> Task<Message> {
        if matches!(&self.overlay, Some(overlay) if overlay.open.target > 0.0) {
            self.close_overlay();
            return Task::none();
        }
        let entry = self.tab().selection().first().copied().cloned();
        let Some(entry) = entry else {
            return Task::none();
        };
        let load = preview_of(&entry);
        self.open_overlay(OverlayKind::QuickLook(Box::new(QuickLook::new(entry))));
        load
    }

    /// Shows the item the keyboard moved to, when Quick Look is open.
    fn follow_with_quick_look(&mut self) -> Task<Message> {
        let next = self
            .tab()
            .cursor_index()
            .map(|index| self.tab().entries[index].clone());
        if let (
            Some(next),
            Some(Overlay {
                kind: OverlayKind::QuickLook(look),
                open,
            }),
        ) = (next, &mut self.overlay)
            && open.target > 0.0
            && look.entry.path != next.path
        {
            let load = preview_of(&next);
            **look = QuickLook::new(next);
            return load;
        }
        Task::none()
    }

    fn look(&self) -> Option<&QuickLook> {
        match &self.overlay {
            Some(Overlay {
                kind: OverlayKind::QuickLook(look),
                ..
            }) => Some(look),
            _ => None,
        }
    }

    /// Quick Look, unless it is leaving.
    fn open_look(&mut self) -> Option<&mut QuickLook> {
        match &mut self.overlay {
            Some(Overlay {
                kind: OverlayKind::QuickLook(look),
                open,
            }) if open.target > 0.0 => Some(look),
            _ => None,
        }
    }

    fn look_room(&self) -> Size {
        self.look().map_or(Size::ZERO, |look| {
            quick_look::room(look.size(self.window_size()))
        })
    }

    fn look_at(&mut self, action: quick_look::Action) -> Task<Message> {
        match &action {
            quick_look::Action::Volume(volume) => {
                self.sound = Sound {
                    volume: *volume,
                    is_muted: false,
                };
            }
            quick_look::Action::Mute => self.sound.is_muted = !self.sound.is_muted,
            // A document may hold any address: only those of the web are followed.
            quick_look::Action::Link(link) => {
                let link = link.clone();
                if link.starts_with("https://") || link.starts_with("http://") {
                    let failed = fill(self.text().open_failed, &link);
                    return blocking(
                        move || apps::open(&link).map(|()| None).map_err(|_| failed),
                        Message::Opened,
                    );
                }
            }
            _ => {}
        }
        let (sound, room) = (self.sound, self.look_room());
        make(
            self.open_look()
                .and_then(|look| look.act(action, sound, room)),
        )
    }

    // Archives -----------------------------------------------------------------------------------

    /// Extracts `archive` next to it.
    fn extract(&mut self, archive: PathBuf, password: Option<String>) -> Task<Message> {
        let text = self.text();
        let (failed, unreadable) = (text.operation_failed, text.archive_unreadable);
        self.start_long(text.extracting, false, move |progress| {
            match archive::extract(&archive, password.as_deref(), progress) {
                Ok(path) => Outcome {
                    reveal: Some((path, false)),
                    ..Outcome::default()
                },
                Err(Failure::Cancelled) => Outcome::default(),
                Err(Failure::Password) => Outcome {
                    locked: Some((archive, password.is_some())),
                    ..Outcome::default()
                },
                Err(Failure::Broken(reason)) => {
                    tracing::warn!(reason, "Archive not readable");
                    Outcome::failed(unreadable)
                }
                Err(Failure::Io(err)) => {
                    tracing::warn!(%err, "Could not extract");
                    // Windows gives a number to its own refusals: the others come from the archive.
                    Outcome::failed(if err.raw_os_error().is_some() {
                        failed
                    } else {
                        unreadable
                    })
                }
            }
        })
    }

    fn extract_selection(&mut self) -> Task<Message> {
        let archives: Vec<PathBuf> = self
            .tab()
            .selection()
            .iter()
            .filter(|entry| !entry.is_dir && archive::can_extract(&entry.name))
            .map(|entry| entry.path.clone())
            .collect();
        let tasks: Vec<_> = archives
            .into_iter()
            .map(|archive| self.extract(archive, None))
            .collect();
        Task::batch(tasks)
    }

    /// Asks how to compress the selected items.
    fn ask_compress(&mut self) -> Task<Message> {
        let sources = self.paths(&Subject::Selection);
        let name = match self.tab().selection().as_slice() {
            [] => return Task::none(),
            [entry] if entry.is_dir => entry.name.clone(),
            [entry] => Path::new(&entry.name)
                .file_stem()
                .map_or_else(|| entry.name.clone(), |stem| stem.to_string_lossy().into()),
            _ => self.name_of(&self.tab().location),
        };
        self.open_overlay(OverlayKind::Compress(Compress {
            sources,
            name,
            format: self.format,
            password: String::new(),
        }));
        operation::focus(dialogs::NAME_ID).chain(operation::select_all(dialogs::NAME_ID))
    }

    fn answer(&mut self, action: dialogs::Action) -> Task<Message> {
        use dialogs::Action;
        let Some(Overlay { kind, open }) = &mut self.overlay else {
            return Task::none();
        };
        if open.target == 0.0 {
            return Task::none();
        }
        match (kind, action) {
            (OverlayKind::Unlock(unlock), Action::Password(password)) => {
                unlock.password = password;
            }
            (OverlayKind::Unlock(unlock), Action::Submit) if !unlock.password.is_empty() => {
                let archive = unlock.archive.clone();
                let password = std::mem::take(&mut unlock.password);
                self.close_overlay();
                return self.extract(archive, Some(password));
            }
            (OverlayKind::Compress(compress), Action::Name(name)) => compress.name = name,
            (OverlayKind::Compress(compress), Action::Password(password)) => {
                compress.password = password;
            }
            (OverlayKind::Compress(compress), Action::Format(index)) => {
                compress.format = Format::ALL[index.min(Format::ALL.len() - 1)];
                self.format = compress.format;
            }
            (OverlayKind::Compress(compress), Action::Submit) => {
                let name = compress.name.trim().to_owned();
                if name.is_empty() {
                    return Task::none();
                }
                if !is_valid_name(&name) {
                    return self.tell(self.text().name_refused.to_owned());
                }
                let sources = std::mem::take(&mut compress.sources);
                let password = std::mem::take(&mut compress.password);
                let format = compress.format;
                self.close_overlay();
                return self.compress(sources, name, format, password);
            }
            _ => {}
        }
        Task::none()
    }

    fn compress(
        &mut self,
        sources: Vec<PathBuf>,
        name: String,
        format: Format,
        password: String,
    ) -> Task<Message> {
        let Some(folder) = sources
            .first()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
        else {
            return Task::none();
        };
        let failed = self.text().operation_failed;
        self.start_long(self.text().compressing, false, move |progress| {
            let password = (format.has_password() && !password.is_empty()).then_some(password);
            let password = password.as_deref();
            match archive::create(&sources, &folder, &name, format, password, progress) {
                Ok(path) => Outcome {
                    reveal: Some((path, false)),
                    ..Outcome::default()
                },
                Err(Failure::Cancelled) => Outcome::default(),
                Err(err) => {
                    tracing::warn!(?err, "Could not compress");
                    Outcome::failed(failed)
                }
            }
        })
    }

    fn confirmed(&mut self) -> Task<Message> {
        let Some(Overlay {
            kind: OverlayKind::Confirm(confirm),
            open,
        }) = &self.overlay
        else {
            return Task::none();
        };
        // A second click while it closes must not count.
        if open.target == 0.0 {
            return Task::none();
        }
        let confirm = *confirm;
        self.close_overlay();
        let failed = self.text().operation_failed;
        let items = match confirm {
            Confirm::DeleteForever => Some(self.paths(&Subject::Selection)),
            Confirm::EmptyTrash => None,
        };
        let label = if items.is_some() {
            self.text().deleting
        } else {
            self.text().emptying
        };
        self.start_long(label, true, move |progress| {
            let everything = || {
                let items = recycle_bin::list()?;
                Ok(items.into_iter().map(|item| item.path).collect())
            };
            let purged = items
                .map_or_else(everything, Ok)
                .and_then(|paths: Vec<PathBuf>| recycle_bin::purge(&paths, progress));
            purged.map_or_else(
                |err| {
                    tracing::warn!(%err, "Could not delete for good");
                    Outcome::failed(failed)
                },
                |()| Outcome::default(),
            )
        })
    }

    fn trashed_selection(&self) -> Vec<trash::TrashItem> {
        self.tab()
            .selection()
            .iter()
            .filter_map(|entry| entry.trashed.as_deref().cloned())
            .collect()
    }

    // Actions ------------------------------------------------------------------------------------

    /// Runs `work` on files in the background, then reports how it went.
    fn start(&mut self, work: impl FnOnce() -> Outcome + Send + 'static) -> Task<Message> {
        self.running += 1;
        blocking(work, Message::Done)
    }

    /// Same as [`Self::start`], with a card that shows the progress. An `important` operation shows
    /// it at once, the others only when they last.
    fn start_long(
        &mut self,
        label: &'static str,
        important: bool,
        work: impl FnOnce(&Arc<Progress>) -> Outcome + Send + 'static,
    ) -> Task<Message> {
        self.running += 1;
        let (id, progress) = self.jobs.add(label, important);
        blocking(
            move || work(&progress),
            move |outcome| Message::JobDone(id, outcome),
        )
    }

    fn done(&mut self, outcome: Outcome) -> Task<Message> {
        self.running = self.running.saturating_sub(1);
        if self.closing && self.running == 0 {
            return iced::exit();
        }
        if outcome.reveal.is_some() {
            self.tab_mut().reveal = outcome.reveal;
        }
        if let Some((archive, is_wrong)) = outcome.locked {
            self.open_overlay(OverlayKind::Unlock(Unlock {
                archive,
                password: String::new(),
                is_wrong,
            }));
            return Task::batch([operation::focus(dialogs::PASSWORD_ID), self.reload()]);
        }
        let notice = outcome
            .error
            .map_or_else(Task::none, |error| self.tell(error));
        // The search only looks at the disk now and then.
        if self.tab().is_searching() {
            let query = self.tab().query.clone();
            return Task::batch([notice, self.search(query)]);
        }
        Task::batch([notice, self.reload()])
    }

    /// Does what a menu entry or a shortcut asks.
    fn act(&mut self, action: &ActionId, subject: &Subject) -> Task<Message> {
        let in_trash = self.tab().location == Location::Trash;
        match action {
            ActionId::Open => match subject {
                Subject::Place(location) => self.go(location.clone()),
                Subject::Selection | Subject::Background => self.open_selection(),
            },
            ActionId::OpenInNewTab => {
                let locations: Vec<Location> = match subject {
                    Subject::Place(location) => vec![location.clone()],
                    _ if in_trash => Vec::new(),
                    _ => self
                        .tab()
                        .selection()
                        .iter()
                        .filter(|entry| entry.is_dir)
                        .map(|entry| Location::Folder(entry.path.clone()))
                        .collect(),
                };
                let front = locations.len() == 1;
                Task::batch(
                    locations
                        .into_iter()
                        .map(|location| self.open_tab(location, front))
                        .collect::<Vec<_>>(),
                )
            }
            ActionId::RunAsAdmin | ActionId::OpenTerminalHere | ActionId::ShowProperties => {
                self.system_action(action, subject)
            }
            ActionId::CopyPath => {
                let paths: Vec<String> = self
                    .paths(subject)
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                if paths.is_empty() {
                    return Task::none();
                }
                iced::clipboard::write(paths.join("\r\n"))
            }
            ActionId::Rename => self.start_rename(),
            ActionId::DeleteToTrash => self.move_to_trash(),
            ActionId::RefreshDesktop => {
                if self.tab().is_searching() {
                    let query = self.tab().query.clone();
                    return self.search(query);
                }
                self.reload()
            }
            ActionId::OpenClassicMenu => self.classic_menu(subject),
            ActionId::Custom(name) => match name.as_str() {
                "copy" => self.copy(false),
                "cut" => self.copy(true),
                "paste" => self.paste(),
                "new-folder" => self.new_folder(),
                "quick-look" => self.quick_look(),
                "restore" => self.restore(),
                "extract" => self.extract_selection(),
                "compress" => self.ask_compress(),
                "delete" if in_trash && !self.tab().selected.is_empty() => {
                    self.open_overlay(OverlayKind::Confirm(Confirm::DeleteForever));
                    Task::none()
                }
                "empty-trash" => {
                    self.open_overlay(OverlayKind::Confirm(Confirm::EmptyTrash));
                    Task::none()
                }
                "pin" | "unpin" => {
                    self.toggle_pin(subject);
                    Task::none()
                }
                "hidden-files" => {
                    self.show_hidden = !self.show_hidden;
                    self.save_preferences();
                    self.reload()
                }
                name => {
                    if let Some(key) = menu::sort_key(name) {
                        self.sort_by(key);
                    }
                    Task::none()
                }
            },
            ActionId::DisplaySettings | ActionId::Personalize => Task::none(),
        }
    }

    /// Folder of `subject` that can go to the sidebar: a single one, not there yet by itself.
    fn pinnable(&self, subject: &Subject) -> Option<PathBuf> {
        if *subject == Subject::Selection && !self.tab().selection().iter().all(|e| e.is_dir) {
            return None;
        }
        if self.tab().location == Location::Trash && !matches!(subject, Subject::Place(_)) {
            return None;
        }
        let paths = self.paths(subject);
        let [path] = paths.as_slice() else {
            return None;
        };
        let is_usual = self
            .places
            .iter()
            .any(|place| place.location.folder() == Some(path));
        (!is_usual && path.parent().is_some()).then(|| path.clone())
    }

    fn toggle_pin(&mut self, subject: &Subject) {
        let Some(path) = self.pinnable(subject) else {
            return;
        };
        if let Some(index) = self.pinned.iter().position(|pinned| *pinned == path) {
            self.pinned.remove(index);
        } else {
            self.pinned.push(path);
        }
        self.save_preferences();
    }

    fn paths(&self, subject: &Subject) -> Vec<PathBuf> {
        let folder = |location: &Location| location.folder().map(Path::to_path_buf);
        match subject {
            Subject::Selection => self
                .tab()
                .selection()
                .iter()
                .map(|entry| entry.path.clone())
                .collect(),
            Subject::Background => folder(&self.tab().location).into_iter().collect(),
            Subject::Place(location) => folder(location).into_iter().collect(),
        }
    }

    fn system_action(&mut self, action: &ActionId, subject: &Subject) -> Task<Message> {
        let targets: Vec<ContextTarget> = match subject {
            Subject::Selection => self
                .tab()
                .selection()
                .into_iter()
                .map(menu::target)
                .collect(),
            _ => self
                .paths(subject)
                .into_iter()
                .map(ContextTarget::Directory)
                .collect(),
        };
        // One window at a time: properties of fifty files would open fifty of them.
        let [target] = targets.as_slice() else {
            return Task::none();
        };
        let (action, target) = (action.clone(), target.clone());
        let failed = self.text().operation_failed;
        self.start(
            move || match context_menu::execute_action(&action, &target) {
                Ok(_) => Outcome::default(),
                // Refusing the administrator prompt is a choice, not a failure.
                Err(_) if action == ActionId::RunAsAdmin => Outcome::default(),
                Err(err) => {
                    tracing::warn!(%err, ?action, "Windows action failed");
                    Outcome::failed(failed)
                }
            },
        )
    }

    fn classic_menu(&mut self, subject: &Subject) -> Task<Message> {
        if self.tab().location == Location::Trash {
            return Task::none();
        }
        let paths = self.paths(subject);
        let subject = match (subject, paths.as_slice()) {
            (_, []) => return Task::none(),
            (Subject::Selection, _) => MenuSubject::Items(paths),
            (_, [folder, ..]) => MenuSubject::Background(folder.clone()),
        };
        let failed = self.text().operation_failed;
        self.start(move || match files::show_windows_menu(&subject) {
            Ok(()) => Outcome::default(),
            Err(err) => {
                tracing::warn!(%err, "Windows menu not available");
                Outcome::failed(failed)
            }
        })
    }

    fn open_selection(&mut self) -> Task<Message> {
        if self.tab().location == Location::Trash {
            // Nothing opens from inside the bin: only look at it.
            return self.quick_look();
        }
        // What opens takes over from its preview.
        if self.look().is_some() {
            self.close_overlay();
        }
        let selection: Vec<Entry> = self.tab().selection().into_iter().cloned().collect();
        if let [entry] = selection.as_slice()
            && entry.is_dir
        {
            return self.go(Location::Folder(entry.path.clone()));
        }
        let failed = self.text().open_failed;
        let tasks: Vec<_> = selection
            .into_iter()
            .map(|entry| {
                if entry.is_dir {
                    return self.open_tab(Location::Folder(entry.path), false);
                }
                if archive::is_archive(&entry.name) && !entry.online_only {
                    return self.extract(entry.path, None);
                }
                blocking(
                    move || {
                        if entry.extension() == "lnk"
                            && let Some(target) = files::shortcut_target(&entry.path)
                            && target.is_dir()
                        {
                            return Ok(Some(Location::Folder(target)));
                        }
                        open_path(&entry.path)
                            .map(|()| None)
                            .map_err(|()| fill(failed, &entry.name))
                    },
                    Message::Opened,
                )
            })
            .collect();
        Task::batch(tasks)
    }

    fn start_rename(&mut self) -> Task<Message> {
        if !self.tab().shows_files() {
            return Task::none();
        }
        let selection = self.tab().selection();
        let [entry] = selection.as_slice() else {
            return Task::none();
        };
        let name = entry.name.clone();
        // Only the name is selected, so that typing keeps the extension.
        let stem = if entry.is_dir {
            name.chars().count()
        } else {
            Path::new(&name)
                .file_stem()
                .map_or(0, |stem| stem.to_string_lossy().chars().count())
        };
        self.renaming = Some((entry.path.clone(), name));
        self.keep_cursor_visible()
            .chain(operation::focus(RENAME_ID))
            .chain(operation::select_range(RENAME_ID, 0, stem))
    }

    fn commit_rename(&mut self) -> Task<Message> {
        let Some((path, name)) = self.renaming.take() else {
            return Task::none();
        };
        let name = name.trim().to_owned();
        let former = path
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned());
        if name.is_empty() || name == former {
            return Task::none();
        }
        let text = self.text();
        if !is_valid_name(&name) {
            return self.tell(text.name_refused);
        }
        let target = path.with_file_name(&name);
        self.start(move || match files::rename(&path, &target) {
            Ok(()) => Outcome {
                reveal: Some((target, false)),
                ..Outcome::default()
            },
            Err(err) => {
                tracing::warn!(%err, "Could not rename");
                Outcome::failed(if target.exists() && path.exists() {
                    text.name_taken
                } else {
                    text.operation_failed
                })
            }
        })
    }

    fn move_to_trash(&mut self) -> Task<Message> {
        if !self.tab().shows_files() {
            return Task::none();
        }
        let paths = self.paths(&Subject::Selection);
        if paths.is_empty() {
            return Task::none();
        }
        let failed = self.text().trash_failed;
        self.start_long(self.text().trashing, false, move |progress| {
            let mut outcome = Outcome::default();
            // One that is refused does not keep the others.
            each(&paths, progress, |path| {
                if let Err(err) = trash::delete(path) {
                    tracing::warn!(%err, "Could not move to the Recycle Bin");
                    outcome = Outcome::failed(failed);
                }
                true
            });
            outcome
        })
    }

    fn restore(&mut self) -> Task<Message> {
        let items = self.trashed_selection();
        if items.is_empty() {
            return Task::none();
        }
        let text = self.text();
        self.start_long(text.restoring, false, move |progress| {
            // Known before anything moves.
            if items.iter().any(|item| item.original_path().exists()) {
                return Outcome::failed(text.restore_taken);
            }
            let mut outcome = Outcome::default();
            each(&items, progress, |item| {
                let result = trash::os_limited::restore_all([item.clone()]);
                if let Err(err) = &result {
                    tracing::warn!(%err, "Could not restore");
                    outcome = Outcome::failed(match err {
                        trash::Error::RestoreCollision { .. } => text.restore_taken,
                        _ => text.restore_failed,
                    });
                }
                result.is_ok()
            });
            outcome
        })
    }

    fn copy(&mut self, cut: bool) -> Task<Message> {
        if !self.tab().shows_files() {
            return Task::none();
        }
        let paths = self.paths(&Subject::Selection);
        let Some(owner) = self.handle_of_window().filter(|_| !paths.is_empty()) else {
            return Task::none();
        };
        self.cut = if cut {
            paths.iter().cloned().collect()
        } else {
            HashSet::new()
        };
        let failed = self.text().operation_failed;
        blocking(
            move || files::write_clipboard(owner, &ClipboardFiles { paths, cut }),
            move |result| match result {
                Ok(()) => Message::Opened(Ok(None)),
                Err(err) => {
                    tracing::warn!(%err, "Clipboard not available");
                    Message::Opened(Err(failed.to_owned()))
                }
            },
        )
    }

    fn paste(&mut self) -> Task<Message> {
        let (Some(folder), Some(owner)) = (
            self.tab().location.folder().map(Path::to_path_buf),
            self.handle_of_window(),
        ) else {
            return Task::none();
        };
        let text = self.text();
        // Cut elsewhere, the files look copied until they are there: only the label is wrong.
        let label = if self.cut.is_empty() {
            text.copying
        } else {
            text.moving
        };
        self.cut.clear();
        let failed = text.operation_failed;
        self.start_long(label, false, move |progress| {
            let Some(clipboard) = files::read_clipboard(owner) else {
                return Outcome::default();
            };
            if let Err(err) = files::transfer(&clipboard.paths, &folder, clipboard.cut, progress) {
                tracing::warn!(%err, "Could not paste");
                return Outcome::failed(failed);
            }
            if clipboard.cut && !progress.is_cancelled() {
                files::clear_clipboard(owner);
            }
            // A copy made next to its original has a name only Windows knows.
            let first = clipboard
                .paths
                .first()
                .filter(|path| path.parent() != Some(&folder))
                .and_then(|path| path.file_name());
            Outcome {
                reveal: first
                    .map(|name| folder.join(name))
                    .filter(|path| path.exists())
                    .map(|path| (path, false)),
                ..Outcome::default()
            }
        })
    }

    fn new_folder(&mut self) -> Task<Message> {
        let Some(folder) = self.tab().location.folder().map(Path::to_path_buf) else {
            return Task::none();
        };
        let text = self.text();
        self.start(move || {
            let path = folder::free_name(&folder, text.new_folder);
            match std::fs::create_dir(&path) {
                Ok(()) => Outcome {
                    reveal: Some((path, true)),
                    ..Outcome::default()
                },
                Err(err) => {
                    tracing::warn!(%err, "Could not create a folder");
                    Outcome::failed(text.operation_failed)
                }
            }
        })
    }
}

/// Goes through `items` while telling how far it is, until `work` gives up or the user does.
fn each<T>(items: &[T], progress: &Progress, mut work: impl FnMut(&T) -> bool) {
    let total = u32::try_from(items.len()).unwrap_or(u32::MAX);
    for (done, item) in (0..).zip(items) {
        progress.set(done, total);
        if progress.is_cancelled() || !work(item) {
            return;
        }
    }
    progress.set(total, total);
}

fn places(text: &FilesStrings) -> Vec<Place> {
    use rexplorer_ui::Icon;
    [
        (dirs::home_dir(), Icon::Home, text.home),
        (dirs::desktop_dir(), Icon::Display, text.desktop),
        (dirs::document_dir(), Icon::Document, text.documents),
        (dirs::download_dir(), Icon::Download, text.downloads),
        (dirs::picture_dir(), Icon::Picture, text.pictures),
        (dirs::audio_dir(), Icon::Music, text.music),
        (dirs::video_dir(), Icon::Film, text.videos),
    ]
    .into_iter()
    .filter_map(|(path, icon, label)| {
        Some(Place {
            location: Location::Folder(path?),
            icon,
            label,
        })
    })
    .collect()
}

fn drive_entries(drives: &[Drive], unnamed: &str) -> Vec<Entry> {
    drives
        .iter()
        .map(|drive| Entry::drive(drive, unnamed))
        .collect()
}

fn check_drives() -> Task<Message> {
    blocking(drives::list, Message::Drives)
}

fn preview_of(entry: &Entry) -> Task<Message> {
    let entry = entry.clone();
    blocking(
        move || {
            let preview = preview::load(&entry.path, &entry.name, entry.is_dir, entry.online_only);
            (entry.path, preview)
        },
        |(path, preview)| Message::Previewed(path, preview),
    )
}

/// Makes in the background what Quick Look still wants.
fn make(wanted: Option<Wanted>) -> Task<Message> {
    match wanted {
        None => Task::none(),
        Some(Wanted::Page { path, index, width }) => blocking(
            move || {
                let page = pdf::page(&path, index, width);
                if let Err(err) = &page {
                    tracing::debug!(%err, index, "Page not drawn");
                }
                (path, Made::Page(index, page.ok()))
            },
            |(path, made)| Message::Made(path, made),
        ),
        Some(Wanted::Wave {
            path,
            duration,
            alive,
        }) => blocking(
            move || {
                let go_on = || alive.strong_count() > 0;
                let wave = media::waveform(&path, duration, WAVE_PARTS, go_on);
                (path, Made::Wave(wave.unwrap_or_default()))
            },
            |(path, made)| Message::Made(path, made),
        ),
    }
}

fn open_path(path: &Path) -> Result<(), ()> {
    context_menu::execute_action(&ActionId::Open, &ContextTarget::File(path.to_path_buf()))
        .map(|_| ())
        .map_err(|err| tracing::warn!(%err, "Could not open a file"))
}

fn scroll_to(y: f32) -> Task<Message> {
    operation::scroll_to(LIST_ID, scrollable::AbsoluteOffset { x: 0.0, y })
}

/// Puts `value` in place of the `{}` of a translated text.
pub fn fill(template: &str, value: &str) -> String {
    template.replace("{}", value)
}

/// What Windows accepts as a file name.
fn is_valid_name(name: &str) -> bool {
    !name.ends_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}

/// Last position of the pointer. Kept aside rather than sent as a message, which would redraw the
/// whole window each time the mouse moves.
static POINTER: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

fn pointer() -> Point {
    let [x, y] = &POINTER;
    Point::new(
        f32::from_bits(x.load(Ordering::Relaxed)),
        f32::from_bits(y.load(Ordering::Relaxed)),
    )
}

#[allow(clippy::needless_pass_by_value)] // Signature expected by `listen_with`.
fn on_event(event: Event, status: event::Status, _window: window::Id) -> Option<Message> {
    match event {
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            POINTER[0].store(position.x.to_bits(), Ordering::Relaxed);
            POINTER[1].store(position.y.to_bits(), Ordering::Relaxed);
            None
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Back)) => Some(Message::Back),
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Forward)) => Some(Message::Forward),
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::Modifiers(modifiers))
        }
        // Keys typed in a field belong to it, except the one that leaves it.
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if status == event::Status::Ignored || key == Key::Named(Named::Escape) =>
        {
            Some(Message::Key(key, modifiers))
        }
        Event::Window(window::Event::Unfocused) => Some(Message::Modifiers(Modifiers::default())),
        _ => None,
    }
}

/// Runs blocking system work on its own thread, away from the interface.
fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (sender, receiver) = iced::futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        let _ = sender.unbounded_send(work());
    });
    Task::run(receiver, done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_impossible_names() {
        assert!(is_valid_name("Été 2024 (1).txt"));
        for name in ["a/b", "a:b", "what?", "end.", "a\nb"] {
            assert!(!is_valid_name(name), "{name}");
        }
    }
}
