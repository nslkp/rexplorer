//! State of the window and what changes it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::widget::image::Handle;
use iced::widget::{Row, operation};
use iced::{
    Alignment, Color, Element, Event, Point, Size, Subscription, Task, Theme, event, mouse, window,
};
use rexplorer_core::appearance;
use rexplorer_core::config::RexplorerConfig;
use rexplorer_core::desktop::screens::{self, Area, Mode, Screen};
use rexplorer_core::desktop::sound::Device;
use rexplorer_core::desktop::status::{self, Volume};
use rexplorer_core::desktop::wifi;
use rexplorer_core::dwm::WindowHandle;
use rexplorer_core::i18n::{Language, SettingsStrings, Strings};
use rexplorer_core::permissions::Asker;
use rexplorer_core::startup::StartupApp;
use rexplorer_core::windows_settings::{self, ActKind, Client, Event as Heard, Kind, Value};
use rexplorer_ui::behind::{self, Behind};
use rexplorer_ui::{
    BackdropTexture, DesignTokens, Spring, Typography, rasterize_svg_rgba, to_iced_theme,
    window_effects,
};

use crate::catalogue::CATALOGUE;
use crate::place::{self, Found, Own, Place};
use crate::system::{self, About, Action, Change, Connection, Look, Problem, Service, Setting};
use crate::view;
use crate::words::{self, Words, known};

/// Drawn for this application.
pub const LOGO: &[u8] = include_bytes!("../assets/icon.svg");
const WINDOW_SIZE: Size = Size::new(1040.0, 720.0);
const MIN_SIZE: Size = Size::new(720.0, 460.0);
pub const PASSWORD_ID: &str = "settings-password";
pub const CONTENT_ID: &str = "settings-content";

/// Time to keep a new display mode before the former one comes back.
const TRIAL: Duration = Duration::from_secs(15);
const NOTICE: Duration = Duration::from_secs(6);
/// Pause between two looks at what may change outside of this window.
const REFRESH: Duration = Duration::from_secs(2);
/// How long a slider wins over the level read from Windows.
const SLIDER_PRIORITY: Duration = Duration::from_millis(2500);
/// Windows looks for Wi-Fi networks once every so many refreshes.
const SCAN_EVERY: u32 = 5;

/// Opens the window on `place`, and runs it until it is closed.
pub fn run(settings: RexplorerConfig, place: Place) -> iced::Result {
    let icon = rasterize_svg_rgba(LOGO, 256)
        .and_then(|(rgba, width, height)| window::icon::from_rgba(rgba, width, height).ok());
    iced::application(
        move || App::boot(settings.clone(), place),
        App::update,
        view::view,
    )
    .title(|app: &App| app.strings().shell.settings.to_owned())
    .theme(|app: &App| to_iced_theme(&app.tokens))
    .style(|app: &App, _theme: &Theme| iced::theme::Style {
        // The view draws the window itself, with its own corners.
        background_color: Color::TRANSPARENT,
        text_color: app.tokens.palette.text_primary,
    })
    .subscription(App::subscription)
    .default_font(Typography::FONT)
    .font(settings_font())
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

/// Icons that only the settings of Windows use. Empty where Windows has no such file.
fn settings_font() -> Vec<u8> {
    const FONT: &str = r"SystemResources\Windows.UI.SettingsAppThreshold\SystemSettings\Assets\Fonts\SettingsIcons.ttf";
    std::env::var_os("SystemRoot")
        .and_then(|root| std::fs::read(PathBuf::from(root).join(FONT)).ok())
        .unwrap_or_default()
}

/// Something in front of the page.
pub struct Overlay {
    pub kind: OverlayKind,
    pub open: Spring,
}

pub enum OverlayKind {
    /// Choice in a list, opened at the pointer.
    List {
        at: Point,
        options: Vec<(String, Message)>,
        selected: Option<usize>,
    },
    /// A new display mode, kept only if the user can still read this.
    Trial {
        device: String,
        mode: Mode,
        end: Instant,
    },
    Password {
        network: wifi::Network,
        password: String,
    },
    Undo,
    /// Something that cannot be taken back.
    Confirm {
        title: String,
        button: String,
        handle: u64,
    },
}

/// What a picture is asked for.
#[derive(Debug, Clone, Copy)]
pub enum PictureOf {
    Desktop,
    Account,
}

/// What a list offers.
#[derive(Debug, Clone)]
pub enum Choice {
    /// Of the screen at this place.
    Resolution(usize),
    Rate(usize),
    Scale(usize),
    Turn(usize),
    Output,
    Input,
    Language,
    /// Of the setting of Windows with this handle.
    Windows(u64),
    /// What can be done with this device or application.
    Acts(u64),
}

/// State read from Windows.
#[derive(Debug, Clone)]
pub enum Loaded {
    Screens(Vec<Screen>),
    Brightness(Option<f32>),
    Sound(system::Sound),
    Network(Connection),
    Look(Look),
    FullMenu(bool),
    Startup(Vec<StartupApp>),
    Askers(Vec<Asker>),
    Avatar(Option<system::Picture>),
    Service(Service),
    About(About),
}

#[derive(Debug, Clone)]
pub enum Message {
    WindowReady(window::Id, u64),
    Behind(Behind),
    Resized(Size),
    Maximized(bool),
    Drag,
    Resize(window::Direction),
    Minimize,
    Zoom,
    Close,
    Frame(Instant),
    Key(Key),

    Go(Place),
    /// Opens the page of a line, that has the name of this line.
    Enter(usize, String),
    Back,
    Search(String),
    Filter(String),
    /// Shows or hides the content of a line.
    Unfold(u64),
    Words(Vec<(String, String)>),
    Heard(Heard),
    SetWindows(u64, Value),
    /// Sends the last position of a slider.
    Flush,
    Press(u64),
    AskPress(String, String, u64),
    Refresh,
    Loaded(Loaded),
    Wallpaper(system::Picture),
    Icon(system::Picture),

    Choose(Choice),
    CloseOverlay,
    Set(Setting),
    SetVolume(String, Volume),
    SetBrightness(f32),
    Do(Action),
    Done(Result<(), Problem>),
    Failed(Problem),
    NoticeExpired(u64),

    Try(String, Mode),
    /// The screen took the mode, or refused it.
    Tried(String, Mode, Result<(), Problem>),
    TrialTick,
    Keep,

    AskPassword(wifi::Network),
    Password(String),
    Join,
    PickPicture(PictureOf),
    Picked(PictureOf, Option<PathBuf>),
    /// Shows the settings of the screen at this place.
    PickScreen(usize),
    /// The user left the corner of a screen there.
    DropScreen(usize, Point),
    /// Moves the screens as on the map, or puts the map back.
    Arrange,
    ForgetPlaces,
    AskUndo,
    Undo,
}

pub struct App {
    pub tokens: DesignTokens,
    /// Glass of the panels and buttons, that bends what lies behind the window.
    pub glass: DesignTokens,
    /// Glass of the window itself, that only keeps its colors.
    pub paper: DesignTokens,
    /// Denser glass, for a panel with text to read.
    pub reading_glass: DesignTokens,
    /// Controls of such a panel: they bend its color, not what lies behind the window.
    pub on_panel: DesignTokens,
    /// Last picture of what lies behind the window.
    behind: Option<Behind>,
    pub settings: RexplorerConfig,
    pub language: Language,
    window: Option<(window::Id, u64)>,
    pub size: Size,
    pub maximized: bool,

    pub place: Place,
    /// Where the back button leads, and the name of the page being left.
    pub before: Vec<(Place, Option<String>)>,
    /// Name of the page, for the ones that take it from the line that opened them.
    pub entered: Option<String>,
    pub words: Words,
    pub query: String,
    pub filter: String,
    pub unfolded: HashSet<u64>,
    /// Settings of Windows on this page, by name. `None` until they are read.
    pub shown: Option<HashMap<String, windows_settings::Setting>>,
    /// Whether they are still about another screen, and no longer to be changed.
    is_behind: bool,
    /// Since when Windows has been preparing the page.
    pub loading: Option<Instant>,
    /// Number of the page, so that a late answer about another one is ignored.
    page: u64,
    client: Client,
    /// Changes of the user that the next reading may not know yet.
    recent: HashMap<u64, (Value, Instant)>,
    /// Position of a slider that Windows does not know yet.
    pending: Option<(u64, Value)>,
    /// Highlight of the sidebar, in lines.
    pub highlight: Spring,
    /// Arrival of the page, and of the glass, from 0 to 1.
    pub entrance: Spring,
    pub glass_shown: Spring,
    pub overlay: Option<Overlay>,
    pub notice: Option<&'static str>,
    notice_id: u64,

    pub screens: Vec<Screen>,
    /// Name of the screen whose settings are shown: the main one until another is picked.
    pub screen: Option<String>,
    /// Places of the screens on the map, when the user moved them. Same order as `screens`.
    pub arranged: Option<Vec<Area>>,
    pub avatar: Option<system::Picture>,
    pub brightness: Option<f32>,
    pub sound: Option<system::Sound>,
    volume_set_at: Option<Instant>,
    pub connection: Option<Connection>,
    /// Network being joined, and since when.
    pub joining: Option<(String, Instant)>,
    refreshes: u32,
    pub look: Look,
    pub wallpapers: Vec<system::Picture>,
    pub full_menu: bool,
    pub startup: Option<Vec<StartupApp>>,
    /// Applications with the permission of this page.
    pub askers: Vec<Asker>,
    pub icons: HashMap<PathBuf, Handle>,
    pub service: Option<Service>,
    pub about: Option<About>,
    /// Actions Windows has not answered yet.
    pub running: usize,

    changes: mpsc::Sender<Change>,
}

impl App {
    fn boot(settings: RexplorerConfig, place: Place) -> (Self, Task<Message>) {
        let (changes, problems) = system::worker();
        let language = settings.interface_language();
        let tokens = DesignTokens::from_core_config(&settings);
        let (client, heard) = follow_windows();
        let mut app = Self {
            glass: tokens.clone(),
            paper: tokens.clone(),
            reading_glass: tokens.clone(),
            on_panel: tokens.clone(),
            tokens,
            behind: None,
            settings,
            language,
            window: None,
            size: WINDOW_SIZE,
            maximized: false,
            place,
            before: Vec::new(),
            entered: None,
            words: Words::default(),
            query: String::new(),
            filter: String::new(),
            unfolded: HashSet::new(),
            shown: None,
            is_behind: false,
            loading: None,
            page: 0,
            client,
            recent: HashMap::new(),
            pending: None,
            highlight: glide(line_of(place)),
            entrance: glide(1.0),
            glass_shown: glide(0.0),
            overlay: None,
            notice: None,
            notice_id: 0,
            screens: Vec::new(),
            screen: None,
            arranged: None,
            avatar: None,
            brightness: None,
            sound: None,
            volume_set_at: None,
            connection: None,
            joining: None,
            refreshes: 0,
            look: system::read_look(),
            wallpapers: Vec::new(),
            full_menu: false,
            startup: None,
            askers: Vec::new(),
            icons: HashMap::new(),
            service: None,
            about: None,
            running: 0,
            changes,
        };
        app.follow_theme();
        let window = window::oldest().and_then(|id| {
            window::raw_id::<Message>(id).map(move |raw| Message::WindowReady(id, raw))
        });
        app.show_page();
        let load = app.load();
        let about = blocking(system::read_about, |about| {
            Message::Loaded(Loaded::About(about))
        });
        let screens = blocking(system::read_screens, |screens| {
            Message::Loaded(Loaded::Screens(screens))
        });
        let heard = Task::run(heard, Message::Heard);
        let words = Task::run(words::read(), Message::Words);
        let problems = Task::run(problems, Message::Failed);
        (
            app,
            Task::batch([
                window,
                load,
                problems,
                heard,
                words,
                about,
                read_avatar(),
                screens,
            ]),
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            event::listen_with(on_event),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
            window::close_requests().map(|_| Message::Close),
            iced::time::every(REFRESH).map(|_| Message::Refresh),
        ];
        if let Some((_, raw)) = self.window.filter(|_| self.tokens.glass.enabled) {
            all.push(Subscription::run_with(raw, behind::behind).map(Message::Behind));
        }
        if let Some(Overlay {
            kind: OverlayKind::Trial { .. },
            ..
        }) = &self.overlay
        {
            all.push(iced::time::every(Duration::from_millis(250)).map(|_| Message::TrialTick));
        }
        if self.pending.is_some() {
            all.push(iced::time::every(Duration::from_millis(110)).map(|_| Message::Flush));
        }
        let overlay = self.overlay.as_ref();
        if overlay.is_some_and(|overlay| overlay.open.is_animating())
            || [&self.highlight, &self.entrance, &self.glass_shown]
                .into_iter()
                .any(Spring::is_animating)
        {
            all.push(window::frames().map(Message::Frame));
        }
        Subscription::batch(all)
    }

    pub fn strings(&self) -> &'static Strings {
        self.language.strings()
    }

    pub fn text(&self) -> &'static SettingsStrings {
        &self.language.strings().settings
    }

    /// Children in reading order: from the right in Arabic.
    pub fn line<'a>(&self, mut children: Vec<Element<'a, Message>>) -> Row<'a, Message> {
        if self.language.is_right_to_left() {
            children.reverse();
        }
        Row::with_children(children).align_y(Alignment::Center)
    }

    /// Side where the text begins.
    pub fn leading(&self) -> Alignment {
        if self.language.is_right_to_left() {
            Alignment::End
        } else {
            Alignment::Start
        }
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

    /// Rebuilds every glass, for the settings and for what lies behind the window.
    fn follow_theme(&mut self) {
        let tokens = DesignTokens::from_core_config(&self.settings);
        let is_dark = tokens.is_dark();
        self.glass = tokens.clone();
        self.glass.glass.blur_strength = 0.8;
        // Fields stay readable over anything.
        self.glass.palette.surface_recessed = if is_dark {
            Color::from_rgba(0.07, 0.07, 0.08, 0.66)
        } else {
            Color::from_rgba(0.90, 0.90, 0.92, 0.72)
        };
        self.paper = tokens.clone();
        self.reading_glass = tokens.clone();
        self.reading_glass.glass.elevated_opacity = 0.985;
        let shade = if is_dark { 44 } else { 232 };
        let panel: Arc<[u8]> = [shade, shade, shade + 2, 255].repeat(16).into();
        self.on_panel = tokens
            .clone()
            .with_backdrop(BackdropTexture::from_pixels(4, 4, panel));
        if let Some(behind) = self.behind.clone().filter(|_| tokens.glass.enabled) {
            // Dark text needs a light ground, even over a dark wallpaper.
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
        }
        self.tokens = tokens;
    }

    /// Asks for the settings of Windows on this page.
    fn show_page(&mut self) {
        self.page += 1;
        self.is_behind = false;
        self.loading = Some(Instant::now());
        self.shown = None;
        self.recent.clear();
        self.pending = None;
        self.unfolded.clear();
        self.filter.clear();
        self.askers.clear();
        let settings = match self.place {
            Place::Home => HOME.map(ToOwned::to_owned).to_vec(),
            Place::Page(page) => {
                let page = &CATALOGUE.pages[page];
                let replaced = view::replaced(page.name);
                page.entries()
                    .filter(|entry| !entry.is_reserved() && !replaced.contains(&entry.id))
                    .map(|entry| entry.id.to_owned())
                    .collect()
            }
            _ => Vec::new(),
        };
        if settings.is_empty() {
            self.shown = Some(HashMap::new());
            self.loading = None;
        }
        self.arranged = None;
        self.client.show(self.page, settings, self.screen_place());
    }

    /// Reads what the page shows of its own.
    fn load(&mut self) -> Task<Message> {
        let read = |work: fn() -> Loaded| blocking(work, Message::Loaded);
        let look = || read(|| Loaded::Look(system::read_look()));
        match self.place {
            Place::Home => Task::batch([
                look(),
                self.thumbnails(),
                read(|| Loaded::Network(system::read_network(false))),
            ]),
            Place::Own(Own::Look) => look(),
            Place::Own(Own::Desktop) => read(|| Loaded::FullMenu(system::read_full_menu())),
            Place::Own(Own::Service) => read(|| Loaded::Service(system::read_service())),
            Place::Tab(_) | Place::Rexplorer | Place::Own(Own::About) => Task::none(),
            Place::Page(page) => match CATALOGUE.pages[page].name {
                "PCSystemDisplay" => Task::batch([
                    read(|| Loaded::Screens(system::read_screens())),
                    read(|| Loaded::Brightness(status::brightness())),
                ]),
                "Audio" => read(|| Loaded::Sound(system::read_sound())),
                "Wifi" => read(|| Loaded::Network(system::read_network(true))),
                "PersonalizeBackground" => Task::batch([look(), self.thumbnails()]),
                "AccountsPicture" => read_avatar(),
                "AppsStartup" => read(|| Loaded::Startup(system::read_startup())),
                _ => match CATALOGUE.pages[page].permission() {
                    Some(permission) => blocking(
                        move || system::read_askers(permission),
                        |askers| Message::Loaded(Loaded::Askers(askers)),
                    ),
                    None => Task::none(),
                },
            },
        }
    }

    fn thumbnails(&self) -> Task<Message> {
        if !self.wallpapers.is_empty() {
            return Task::none();
        }
        Task::run(
            system::thumbnails(appearance::wallpapers()),
            Message::Wallpaper,
        )
    }

    /// Reads again what can change outside of this window.
    fn refresh(&mut self) -> Task<Message> {
        self.refreshes = self.refreshes.wrapping_add(1);
        // A list on screen must not change under the pointer, nor a switch before its answer.
        if self.overlay.is_some() || self.running > 0 {
            return Task::none();
        }
        let is_wifi =
            matches!(self.place, Place::Page(page) if CATALOGUE.pages[page].name == "Wifi");
        if is_wifi && !self.refreshes.is_multiple_of(SCAN_EVERY) {
            return blocking(
                || system::read_network(false),
                |network| Message::Loaded(Loaded::Network(network)),
            );
        }
        // Slow to read, and nothing else changes them.
        if self.place == Place::Home {
            return Task::none();
        }
        self.load()
    }

    /// Setting of Windows with this handle, at any depth.
    pub fn find(&self, handle: u64) -> Option<&windows_settings::Setting> {
        find_in(self.shown.as_ref()?.values(), handle)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowReady(id, raw) => {
                self.window = Some((id, raw));
                self.shape_window();
            }
            Message::Behind(behind) => {
                behind::received();
                self.behind = Some(behind);
                self.follow_theme();
                self.glass_shown.set_target(1.0);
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
                for spring in [
                    &mut self.highlight,
                    &mut self.entrance,
                    &mut self.glass_shown,
                ] {
                    spring.tick(now);
                }
                if let Some(overlay) = &mut self.overlay {
                    overlay.open.tick(now);
                    if overlay.open.target == 0.0 && !overlay.open.is_animating() {
                        self.overlay = None;
                    }
                }
            }
            Message::Key(key) => return self.on_key(&key),
            _ => return self.on_page(message),
        }
        Task::none()
    }

    fn on_page(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Go(place) => return self.go(place, None),
            Message::Enter(page, name) => return self.go(Place::Page(page), Some(name)),
            Message::Back => {
                self.query.clear();
                if let Some((place, name)) = self.before.pop() {
                    return self.move_to(place, name);
                }
            }
            Message::Search(query) => self.query = query,
            Message::Filter(filter) => self.filter = filter,
            Message::Unfold(handle) => {
                if !self.unfolded.remove(&handle) {
                    self.unfolded.insert(handle);
                }
            }
            Message::Words(words) => self.words.add(words),
            Message::Heard(heard) => return self.heard(heard),
            Message::SetWindows(handle, value) => self.set_windows(handle, value),
            Message::Flush => {
                if let Some((handle, value)) = self.pending.take() {
                    self.client.set(handle, value);
                }
            }
            Message::Press(handle) => {
                self.dismiss();
                if self.is_behind {
                    return Task::none();
                }
                let window = self.window.map_or(0, |(_, raw)| raw);
                self.client.invoke(handle, window);
            }
            Message::AskPress(title, button, handle) => self.show(OverlayKind::Confirm {
                title,
                button,
                handle,
            }),
            Message::Refresh => return self.refresh(),
            Message::Loaded(loaded) => return self.loaded(loaded),
            Message::Wallpaper(picture) => {
                if self
                    .wallpapers
                    .iter()
                    .all(|known| known.path != picture.path)
                {
                    self.wallpapers.push(picture);
                }
            }
            Message::Icon(icon) => {
                self.icons.insert(icon.path, icon.handle);
            }
            Message::Choose(choice) => self.choose(&choice),
            Message::Set(setting) => self.set(setting),
            Message::SetVolume(id, volume) => {
                self.volume_set_at = Some(Instant::now());
                if let Some(device) = self.device(&id) {
                    device.volume = Some(volume);
                }
                let _ = self.changes.send(Change::Volume(id, volume));
            }
            Message::SetBrightness(level) => {
                self.brightness = Some(level);
                let _ = self.changes.send(Change::Brightness(level));
            }
            Message::Do(action) => {
                self.dismiss();
                self.expect(&action);
                return self.act(action);
            }
            Message::Done(result) => {
                self.running = self.running.saturating_sub(1);
                let reload = self.load();
                return match result {
                    Ok(()) => reload,
                    Err(problem) => Task::batch([reload, self.complain(problem)]),
                };
            }
            Message::Failed(problem) => return self.complain(problem),
            Message::NoticeExpired(id) => {
                if id == self.notice_id {
                    self.notice = None;
                }
            }
            _ => return self.on_overlay(message),
        }
        Task::none()
    }

    fn on_overlay(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::CloseOverlay => return self.leave_overlay(),
            Message::Try(device, mode) => {
                self.dismiss();
                let action = Action::TryMode(device.clone(), mode);
                return blocking(
                    move || system::act(action),
                    move |result| Message::Tried(device.clone(), mode, result),
                );
            }
            Message::Tried(device, mode, Ok(())) => {
                let end = Instant::now() + TRIAL;
                self.show(OverlayKind::Trial { device, mode, end });
                return self.load();
            }
            Message::Tried(_, _, Err(problem)) => return self.complain(problem),
            Message::TrialTick => {
                if let Some(OverlayKind::Trial { end, .. }) = self.overlay_kind()
                    && Instant::now() >= *end
                {
                    return self.leave_overlay();
                }
            }
            Message::Keep => {
                if let Some(OverlayKind::Trial { device, mode, .. }) = self.overlay_kind() {
                    let action = Action::KeepMode(device.clone(), *mode);
                    self.dismiss();
                    return self.act(action);
                }
            }
            Message::AskPassword(network) => {
                self.show(OverlayKind::Password {
                    network,
                    password: String::new(),
                });
                return operation::focus(PASSWORD_ID);
            }
            Message::Password(typed) => {
                if let Some(Overlay {
                    kind: OverlayKind::Password { password, .. },
                    ..
                }) = &mut self.overlay
                {
                    *password = typed;
                }
            }
            Message::Join => {
                if let Some(OverlayKind::Password { network, password }) = self.overlay_kind()
                    && is_password(password)
                {
                    let action = Action::Join(network.clone(), password.clone());
                    self.dismiss();
                    self.expect(&action);
                    return self.act(action);
                }
            }
            Message::PickScreen(index) => {
                self.screen = self.screens.get(index).map(|screen| screen.device.clone());
            }
            Message::DropScreen(index, at) => self.drop_screen(index, at),
            Message::ForgetPlaces => self.arranged = None,
            Message::Arrange => {
                if let Some(main) = self.screens.iter().find(|screen| screen.is_primary) {
                    let action = Action::Arrange(self.places(), main.device.clone());
                    return self.act(action);
                }
            }
            Message::PickPicture(of) => {
                let owner = self.window.and_then(|(_, raw)| {
                    WindowHandle::from_raw(isize::try_from(raw.cast_signed()).ok()?)
                });
                let kind = self.text().pictures;
                return blocking(
                    move || {
                        appearance::pick_picture(owner, kind).unwrap_or_else(|err| {
                            tracing::warn!(%err, "Could not ask for a picture");
                            None
                        })
                    },
                    move |path| Message::Picked(of, path),
                );
            }
            Message::Picked(of, Some(path)) => {
                return self.act(match of {
                    PictureOf::Desktop => Action::Wallpaper(path),
                    PictureOf::Account => Action::AccountPicture(path),
                });
            }
            Message::AskUndo => self.show(OverlayKind::Undo),
            Message::Undo => {
                self.dismiss();
                return self.act(Action::Undo);
            }
            _ => {}
        }
        Task::none()
    }

    fn overlay_kind(&self) -> Option<&OverlayKind> {
        // One that is closing no longer answers.
        self.overlay
            .as_ref()
            .filter(|overlay| overlay.open.target > 0.0)
            .map(|overlay| &overlay.kind)
    }

    fn show(&mut self, kind: OverlayKind) {
        let mut open = Spring::new(0.0, 620.0, 44.0);
        open.set_target(1.0);
        self.overlay = Some(Overlay { kind, open });
    }

    fn dismiss(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            overlay.open.set_target(0.0);
        }
    }

    /// Closes what is in front of the page. A display mode that was not kept goes away with it.
    fn leave_overlay(&mut self) -> Task<Message> {
        let forget = match self.overlay_kind() {
            Some(OverlayKind::Trial { device, .. }) => Some(Action::ForgetMode(device.clone())),
            _ => None,
        };
        self.dismiss();
        forget.map_or_else(Task::none, |action| self.act(action))
    }

    fn close(&mut self) -> Task<Message> {
        let end = self.with_window(window::close);
        match self.overlay_kind() {
            // Before the end of this process, or the mode would stay.
            Some(OverlayKind::Trial { device, .. }) => {
                let action = Action::ForgetMode(device.clone());
                blocking(move || system::act(action), Message::Done).chain(end)
            }
            _ => end,
        }
    }

    fn on_key(&mut self, key: &Key) -> Task<Message> {
        match key {
            Key::Named(Named::Escape) if self.overlay_kind().is_some() => self.leave_overlay(),
            Key::Named(Named::Escape) => {
                self.query.clear();
                Task::none()
            }
            Key::Named(Named::Enter)
                if matches!(self.overlay_kind(), Some(OverlayKind::Password { .. })) =>
            {
                self.update(Message::Join)
            }
            Key::Named(Named::Backspace | Named::BrowserBack)
                if self.overlay.is_none() && self.query.is_empty() =>
            {
                self.update(Message::Back)
            }
            Key::Named(direction @ (Named::ArrowDown | Named::ArrowUp))
                if self.overlay.is_none() && self.query.is_empty() =>
            {
                let at = self.place.line();
                let next = if *direction == Named::ArrowDown {
                    at + 1
                } else {
                    at.wrapping_sub(1)
                };
                match place::sidebar().nth(next) {
                    Some(place) => self.go(place, None),
                    None => Task::none(),
                }
            }
            _ => Task::none(),
        }
    }

    /// Opens `place`. A line of the side panel starts over, anything else can be left again.
    fn go(&mut self, place: Place, name: Option<String>) -> Task<Message> {
        self.query.clear();
        if place == self.place {
            return Task::none();
        }
        if name.is_none() && place::sidebar().any(|line| line == place) {
            self.before.clear();
        } else {
            self.before.push((self.place, self.entered.take()));
        }
        self.move_to(place.direct(), name)
    }

    fn move_to(&mut self, place: Place, name: Option<String>) -> Task<Message> {
        self.place = place;
        self.entered = name;
        self.highlight.set_target(line_of(place));
        self.entrance.snap_to(0.0);
        self.entrance.set_target(1.0);
        self.show_page();
        let top = operation::AbsoluteOffset { x: 0.0, y: 0.0 };
        Task::batch([self.load(), operation::scroll_to(CONTENT_ID, top)])
    }

    /// Name of the page on screen.
    pub fn title(&self) -> String {
        self.entered
            .clone()
            .or_else(|| self.place.title(&self.words, self.strings()))
            .unwrap_or_default()
    }

    pub fn found(&self) -> Vec<Found> {
        place::search(&self.query, &self.words, self.strings())
    }

    fn heard(&mut self, heard: Heard) -> Task<Message> {
        match heard {
            Heard::Page {
                page,
                settings,
                is_complete,
            } => {
                if page != self.page {
                    return Task::none();
                }
                self.recent
                    .retain(|_, (_, at)| at.elapsed() < SLIDER_PRIORITY);
                let mut shown: HashMap<_, _> = settings
                    .into_iter()
                    .map(|setting| (setting.id.clone(), setting))
                    .collect();
                for (handle, (value, _)) in &self.recent {
                    if let Some(setting) = find_in_mut(shown.values_mut(), *handle) {
                        expect(setting, value);
                    }
                }
                self.shown = Some(shown);
                self.is_behind = false;
                if is_complete {
                    self.loading = None;
                }
                Task::none()
            }
            Heard::Done { error: None } => Task::none(),
            Heard::Done { error: Some(error) } => {
                tracing::warn!(error, "Windows refused a setting");
                self.recent.clear();
                self.pending = None;
                self.complain(Problem::Refused)
            }
        }
    }

    /// Shows a change at once, and tells Windows about it.
    fn set_windows(&mut self, handle: u64, value: Value) {
        self.dismiss();
        if self.is_behind {
            return;
        }
        let settings = self.shown.iter_mut().flat_map(HashMap::values_mut);
        let Some(setting) = find_in_mut(settings, handle) else {
            return;
        };
        if setting.id.ends_with(TARGET)
            && let Value::Number(place) = value
        {
            let mut screens: Vec<_> = self.screens.iter().collect();
            screens.sort_by_key(|screen| screen.number);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // An index.
            if let Some(screen) = screens.get(place as usize) {
                self.screen = Some(screen.device.clone());
                expect(setting, &value);
                // Its module would first wait for the slowest of the page: opening the page again
                // is faster. Until then, what is on screen is about the former one.
                let shown = self.shown.take();
                self.show_page();
                self.shown = shown;
                self.is_behind = true;
                return;
            }
        }
        let is_slider = setting.kind == Kind::Range;
        expect(setting, &value);
        self.recent.insert(handle, (value.clone(), Instant::now()));
        if is_slider {
            // Not each pixel of the way.
            self.pending = Some((handle, value));
        } else {
            self.client.set(handle, value);
        }
    }

    fn loaded(&mut self, loaded: Loaded) -> Task<Message> {
        match loaded {
            Loaded::Screens(screens) => {
                let same = |one: &Screen, other: &Screen| {
                    (&one.device, one.area) == (&other.device, other.area)
                };
                let is_same = self.screens.len() == screens.len()
                    && self.screens.iter().zip(&screens).all(|(a, b)| same(a, b));
                if !is_same {
                    self.arranged = None;
                }
                let place = self.screen_place();
                self.screens = screens;
                // The page was opened before the main screen was known.
                let is_about_one = matches!(self.place, Place::Page(page)
                    if CATALOGUE.pages[page].entries().any(|entry| entry.id.ends_with(TARGET)));
                if is_about_one && self.screen_place() != place {
                    self.show_page();
                }
            }
            Loaded::Avatar(avatar) => {
                let path = |picture: &Option<system::Picture>| {
                    picture.as_ref().map(|picture| picture.path.clone())
                };
                if path(&self.avatar) != path(&avatar) {
                    self.avatar = avatar;
                }
            }
            Loaded::Brightness(level) => self.brightness = level,
            Loaded::Sound(sound) => {
                let dragging = self
                    .volume_set_at
                    .is_some_and(|at| at.elapsed() < SLIDER_PRIORITY);
                if !dragging || self.sound.is_none() {
                    self.sound = Some(sound);
                }
            }
            Loaded::Network(connection) => {
                /// Windows gives up by then.
                const PATIENCE: Duration = Duration::from_secs(15);
                if let Some((name, since)) = &self.joining {
                    let arrived = matches!(&connection.wifi, wifi::Wifi::On(networks)
                        if networks.iter().any(|one| one.is_connected && one.name == *name));
                    if arrived {
                        self.joining = None;
                    } else if since.elapsed() > PATIENCE {
                        self.joining = None;
                        self.connection = Some(connection);
                        return self.complain(Problem::JoinFailed);
                    }
                }
                self.connection = Some(connection);
            }
            Loaded::Look(look) => {
                let changed = self.look.is_dark != look.is_dark;
                self.look = look;
                if changed {
                    self.follow_theme();
                }
            }
            Loaded::FullMenu(full) => self.full_menu = full,
            Loaded::Askers(askers) => self.askers = askers,
            Loaded::Startup(apps) => {
                let missing: Vec<PathBuf> = apps
                    .iter()
                    .filter_map(|app| app.path.clone())
                    .filter(|path| !self.icons.contains_key(path))
                    .collect();
                let is_first = self.startup.is_none();
                self.startup = Some(apps);
                if is_first && !missing.is_empty() {
                    return Task::run(system::icons(missing), Message::Icon);
                }
            }
            Loaded::Service(service) => self.service = Some(service),
            Loaded::About(about) => self.about = Some(about),
        }
        Task::none()
    }

    /// Screen whose settings are shown.
    pub fn screen(&self) -> Option<(usize, &Screen)> {
        let picked = self
            .screens
            .iter()
            .position(|screen| Some(&screen.device) == self.screen.as_ref());
        let index = picked.unwrap_or(0);
        Some((index, self.screens.get(index)?))
    }

    /// Place of that screen in the order of their numbers.
    fn screen_place(&self) -> usize {
        self.screen().map_or(0, |(_, shown)| {
            let before = |screen: &&Screen| screen.number < shown.number;
            self.screens.iter().filter(before).count()
        })
    }

    /// Where the map shows the screens.
    pub fn areas(&self) -> Vec<Area> {
        let now = || self.screens.iter().map(|screen| screen.area).collect();
        self.arranged.clone().unwrap_or_else(now)
    }

    /// Same, with the name of each screen.
    pub fn places(&self) -> Vec<(String, i32, i32)> {
        let names = self.screens.iter().map(|screen| screen.device.clone());
        names
            .zip(self.areas())
            .map(|(device, area)| (device, area.x, area.y))
            .collect()
    }

    fn drop_screen(&mut self, index: usize, at: Point) {
        let mut areas = self.areas();
        if index >= areas.len() {
            return;
        }
        let dropped = areas.remove(index);
        #[allow(clippy::cast_possible_truncation)] // Pixels of a desktop.
        let dropped = Area {
            x: at.x.round() as i32,
            y: at.y.round() as i32,
            ..dropped
        };
        areas.insert(index, screens::settle(dropped, &areas));
        // Only the places relative to each other matter.
        let from_first = |areas: &[Area]| -> Vec<(i32, i32)> {
            let first = areas[0];
            areas
                .iter()
                .map(|area| (area.x - first.x, area.y - first.y))
                .collect()
        };
        let now: Vec<Area> = self.screens.iter().map(|screen| screen.area).collect();
        self.arranged = (from_first(&areas) != from_first(&now)).then_some(areas);
    }

    fn set(&mut self, setting: Setting) {
        self.dismiss();
        setting.apply(&mut self.settings);
        self.language = self.settings.interface_language();
        let corners = self.tokens.radius;
        self.follow_theme();
        if corners != self.tokens.radius {
            self.shape_window();
        }
        let _ = self.changes.send(Change::Save(setting));
    }

    fn shape_window(&self) {
        if let Some((_, raw)) = self.window
            && let Err(err) = window_effects::hide_caption_buttons(raw).and_then(|()| {
                window_effects::draw_own_shape(raw, &self.tokens, self.window_radius())
            })
        {
            tracing::warn!(%err, "Could not apply the window material");
        }
    }

    /// Shows at once what `action` will change. The next reading tells the truth.
    fn expect(&mut self, action: &Action) {
        match action {
            Action::UseDevice(id) => {
                if let Some(sound) = &mut self.sound {
                    for list in [&mut sound.outputs, &mut sound.inputs] {
                        if list.iter().any(|device| device.id == *id) {
                            for device in list {
                                device.is_default = device.id == *id;
                            }
                        }
                    }
                }
            }
            Action::Connect(name) | Action::Join(wifi::Network { name, .. }, _) => {
                self.joining = Some((name.clone(), Instant::now()));
            }
            Action::Wallpaper(path) => self.look.wallpaper = Some(path.clone()),
            Action::FullMenu(full) => self.full_menu = *full,
            Action::Allow(_, id, allowed) => {
                for asker in self.askers.iter_mut().filter(|asker| asker.id == *id) {
                    asker.is_allowed = *allowed;
                }
            }
            Action::Startup(changed, enabled) => {
                for app in self.startup.iter_mut().flatten() {
                    if app.source == changed.source && app.entry == changed.entry {
                        app.is_enabled = *enabled;
                    }
                }
            }
            _ => {}
        }
    }

    fn act(&mut self, action: Action) -> Task<Message> {
        self.running += 1;
        blocking(move || system::act(action), Message::Done)
    }

    fn complain(&mut self, problem: Problem) -> Task<Message> {
        if problem == Problem::JoinFailed {
            self.joining = None;
        }
        self.notice = Some(problem.describe(self.language));
        self.notice_id += 1;
        let id = self.notice_id;
        blocking(
            || std::thread::sleep(NOTICE),
            move |()| Message::NoticeExpired(id),
        )
    }

    fn device(&mut self, id: &str) -> Option<&mut Device> {
        let sound = self.sound.as_mut()?;
        sound
            .outputs
            .iter_mut()
            .chain(&mut sound.inputs)
            .find(|device| device.id == id)
    }

    /// Opens the list of what `choice` offers.
    fn choose(&mut self, choice: &Choice) {
        let (options, selected) = self.options(choice);
        if !options.is_empty() {
            self.show(OverlayKind::List {
                at: pointer(),
                options,
                selected,
            });
        }
    }

    #[allow(clippy::too_many_lines)] // One short list after the other.
    fn options(&self, choice: &Choice) -> (Vec<(String, Message)>, Option<usize>) {
        match choice {
            Choice::Resolution(screen) => {
                let Some(screen) = self.screens.get(*screen) else {
                    return (Vec::new(), None);
                };
                let sizes = sizes(&screen.modes);
                let options = sizes.iter().map(|&(width, height)| {
                    let mode = closest(&screen.modes, width, height, screen.mode.hertz);
                    let label = format!("{width} × {height}");
                    (label, Message::Try(screen.device.clone(), mode))
                });
                let now = (screen.mode.width, screen.mode.height);
                (
                    options.collect(),
                    sizes.iter().position(|size| *size == now),
                )
            }
            Choice::Rate(screen) => {
                let Some(screen) = self.screens.get(*screen) else {
                    return (Vec::new(), None);
                };
                let modes: Vec<Mode> = screen
                    .modes
                    .iter()
                    .filter(|mode| {
                        (mode.width, mode.height) == (screen.mode.width, screen.mode.height)
                    })
                    .copied()
                    .collect();
                let options = modes.iter().map(|&mode| {
                    let label = format!("{} Hz", mode.hertz);
                    (label, Message::Try(screen.device.clone(), mode))
                });
                (
                    options.collect(),
                    modes.iter().position(|mode| *mode == screen.mode),
                )
            }
            Choice::Scale(screen) => {
                let screen = self.screens.get(*screen);
                let Some((device, scale)) =
                    screen.and_then(|screen| Some((&screen.device, screen.scale.as_ref()?)))
                else {
                    return (Vec::new(), None);
                };
                let options = scale.choices.iter().map(|&percent| {
                    let label = if percent == scale.recommended {
                        format!("{percent} % ({})", self.text().recommended)
                    } else {
                        format!("{percent} %")
                    };
                    let action = Action::Scale(device.clone(), percent);
                    (label, Message::Do(action))
                });
                (
                    options.collect(),
                    scale.choices.iter().position(|one| *one == scale.current),
                )
            }
            Choice::Turn(screen) => {
                let Some(screen) = self.screens.get(*screen) else {
                    return (Vec::new(), None);
                };
                let options = self.turns().iter().zip(0..).map(|(name, turn)| {
                    let mode = screen.mode.turned(turn);
                    (name.clone(), Message::Try(screen.device.clone(), mode))
                });
                (options.collect(), usize::try_from(screen.mode.turn).ok())
            }
            Choice::Output | Choice::Input => {
                let Some(sound) = &self.sound else {
                    return (Vec::new(), None);
                };
                let devices = if matches!(choice, Choice::Output) {
                    &sound.outputs
                } else {
                    &sound.inputs
                };
                let options = devices.iter().map(|device| {
                    let action = Action::UseDevice(device.id.clone());
                    (device.name.clone(), Message::Do(action))
                });
                (
                    options.collect(),
                    devices.iter().position(|device| device.is_default),
                )
            }
            Choice::Windows(handle) => {
                let Some(setting) = self.find(*handle) else {
                    return (Vec::new(), None);
                };
                #[allow(clippy::cast_precision_loss)] // Short lists.
                let choices = self.choices(setting).into_iter().enumerate();
                #[allow(clippy::cast_precision_loss)] // Short lists.
                let choices = choices.map(|(index, name)| {
                    let value = Value::Number(index as f64);
                    let name = name.to_owned();
                    (index, (name, Message::SetWindows(*handle, value)))
                });
                // Some have no name: Windows does not offer them either.
                let (places, options): (Vec<_>, Vec<_>) =
                    choices.filter(|(_, (name, _))| !name.is_empty()).unzip();
                let selected = places
                    .iter()
                    .position(|index| Some(*index) == chosen(setting));
                (options, selected)
            }
            Choice::Acts(handle) => {
                let Some(setting) = self.find(*handle) else {
                    return (Vec::new(), None);
                };
                let options = setting.acts.iter().filter_map(|act| {
                    let label = self.words.get(name_of(act.kind))?.to_owned();
                    let message = if matches!(act.kind, ActKind::Uninstall | ActKind::Remove) {
                        Message::AskPress(setting.label.clone(), label.clone(), act.handle)
                    } else {
                        Message::Press(act.handle)
                    };
                    Some((label, message))
                });
                (options.collect(), None)
            }
            Choice::Language => {
                let choices = std::iter::once(None).chain(Language::ALL.map(Some));
                let choices: Vec<Option<Language>> = choices.collect();
                let options = choices.iter().map(|&language| {
                    let label = language.map_or(self.text().theme_windows, Language::native_name);
                    (label.to_owned(), Message::Set(Setting::Language(language)))
                });
                (
                    options.collect(),
                    choices
                        .iter()
                        .position(|language| *language == self.settings.language),
                )
            }
        }
    }

    /// Names of what a setting offers.
    pub fn choices<'a>(&'a self, setting: &'a windows_settings::Setting) -> Vec<&'a str> {
        if setting.choices.is_empty() {
            let names = known::choices(&setting.id).iter();
            return names
                .map(|name| self.words.get(name).unwrap_or_default())
                .collect();
        }
        setting
            .choices
            .iter()
            .map(|choice| self.words.choice(choice))
            .collect()
    }

    /// Names of the orientations of a screen, from the one without any turn.
    pub fn turns(&self) -> &[String] {
        self.shown
            .as_ref()
            .and_then(|shown| shown.get(ORIENTATION))
            .map(|setting| setting.choices.as_slice())
            .filter(|choices| choices.len() == 4)
            .unwrap_or_default()
    }

    fn with_window(&self, work: impl Fn(window::Id) -> Task<Message>) -> Task<Message> {
        self.window.map_or_else(Task::none, |(id, _)| work(id))
    }
}

fn glide(value: f32) -> Spring {
    Spring::new(value, 380.0, 34.0)
}

#[allow(clippy::cast_precision_loss)] // A dozen lines.
fn line_of(place: Place) -> f32 {
    place.line() as f32
}

/// Place of the choice of a setting among the ones it offers.
pub fn chosen(setting: &windows_settings::Setting) -> Option<usize> {
    setting.selected.or(match setting.value {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // An index.
        Value::Number(index) if index >= 0.0 && setting.choices.is_empty() => Some(index as usize),
        _ => None,
    })
}

fn read_avatar() -> Task<Message> {
    blocking(system::read_avatar, |avatar| {
        Message::Loaded(Loaded::Avatar(avatar))
    })
}

/// How Windows ends the names of the settings that pick the screen of a page.
const TARGET: &str = "TargetSelection";

/// Setting of Windows that names the orientations.
pub const ORIENTATION: &str = "SystemSettings_Display_Orientation";

/// Settings of Windows on the first page.
pub const HOME: [&str; 3] = [
    "SystemSettings_Device_BluetoothRadioToggle",
    "SystemSettings_MusUpdate_UpdateStatus3",
    "SystemSettings_Audio_Output_VolumeValue",
];

pub const fn name_of(act: ActKind) -> &'static str {
    match act {
        ActKind::Uninstall => known::UNINSTALL,
        ActKind::Modify => known::MODIFY,
        ActKind::Move => known::MOVE,
        ActKind::Manage => known::MANAGE,
        ActKind::Remove => known::REMOVE,
        ActKind::Connect => known::CONNECT,
        ActKind::Disconnect => known::DISCONNECT,
        ActKind::Queue => known::QUEUE,
    }
}

fn find_in<'a>(
    settings: impl IntoIterator<Item = &'a windows_settings::Setting>,
    handle: u64,
) -> Option<&'a windows_settings::Setting> {
    let mut left: Vec<_> = settings.into_iter().collect();
    while let Some(setting) = left.pop() {
        if setting.handle == handle {
            return Some(setting);
        }
        left.extend(&setting.children);
    }
    None
}

fn find_in_mut<'a>(
    settings: impl IntoIterator<Item = &'a mut windows_settings::Setting>,
    handle: u64,
) -> Option<&'a mut windows_settings::Setting> {
    let mut left: Vec<_> = settings.into_iter().collect();
    while let Some(setting) = left.pop() {
        if setting.handle == handle {
            return Some(setting);
        }
        left.extend(&mut setting.children);
    }
    None
}

/// Shows `setting` as it will be once Windows took `value`.
fn expect(setting: &mut windows_settings::Setting, value: &Value) {
    if let (Kind::List, Value::Number(index)) = (setting.kind, value) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // An index.
        let index = *index as usize;
        setting.selected = Some(index);
    } else {
        setting.value = value.clone();
    }
}

/// Starts the process that reads the settings of Windows.
fn follow_windows() -> (
    Client,
    iced::futures::channel::mpsc::UnboundedReceiver<Heard>,
) {
    let (sender, receiver) = iced::futures::channel::mpsc::unbounded();
    let program = std::env::current_exe().unwrap_or_default();
    let client =
        windows_settings::client(program, move |heard| sender.unbounded_send(heard).is_ok());
    (client, receiver)
}

/// Lengths that WPA accepts: a sentence, or the key itself in hexadecimal.
pub fn is_password(password: &str) -> bool {
    match password.len() {
        8..=63 => true,
        64 => password.chars().all(|letter| letter.is_ascii_hexdigit()),
        _ => false,
    }
}

/// Definitions of these modes, each of them once.
fn sizes(modes: &[Mode]) -> Vec<(u32, u32)> {
    let mut sizes: Vec<(u32, u32)> = modes.iter().map(|mode| (mode.width, mode.height)).collect();
    sizes.dedup();
    sizes
}

/// Mode of this definition whose rate is the closest to `hertz`.
fn closest(modes: &[Mode], width: u32, height: u32, hertz: u32) -> Mode {
    modes
        .iter()
        .filter(|mode| (mode.width, mode.height) == (width, height))
        .min_by_key(|mode| mode.hertz.abs_diff(hertz))
        .copied()
        .unwrap_or(Mode {
            width,
            height,
            hertz,
            turn: 0,
        })
}

/// Last position of the pointer. Moving it redraws nothing.
static POINTER: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

fn pointer() -> Point {
    let [x, y] = &POINTER;
    Point::new(
        f32::from_bits(x.load(Ordering::Relaxed)),
        f32::from_bits(y.load(Ordering::Relaxed)),
    )
}

fn on_event(event: Event, status: event::Status, _window: window::Id) -> Option<Message> {
    match event {
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            POINTER[0].store(position.x.to_bits(), Ordering::Relaxed);
            POINTER[1].store(position.y.to_bits(), Ordering::Relaxed);
            None
        }
        // Keys typed in a field belong to it, except the ones that leave it.
        Event::Keyboard(keyboard::Event::KeyPressed { key, .. })
            if status == event::Status::Ignored
                || matches!(key, Key::Named(Named::Escape | Named::Enter)) =>
        {
            Some(Message::Key(key))
        }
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
    fn a_new_definition_keeps_the_rate() {
        let mode = |width, height, hertz| Mode {
            width,
            height,
            hertz,
            turn: 0,
        };
        let modes = [
            mode(2560, 1440, 144),
            mode(2560, 1440, 60),
            mode(1920, 1080, 120),
            mode(1920, 1080, 60),
        ];
        assert_eq!(sizes(&modes), [(2560, 1440), (1920, 1080)]);
        assert_eq!(closest(&modes, 1920, 1080, 144), mode(1920, 1080, 120));
        assert_eq!(closest(&modes, 1920, 1080, 60), mode(1920, 1080, 60));
    }

    #[test]
    fn passwords_have_the_length_wifi_wants() {
        assert!(!is_password("short"));
        assert!(is_password("longenough"));
        assert!(is_password(&"a1".repeat(32)));
        assert!(!is_password(&"xy".repeat(32)));
    }
}
