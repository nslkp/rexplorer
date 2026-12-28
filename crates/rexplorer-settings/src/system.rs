//! Everything that asks something of Windows, always away from the interface.

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;

use iced::futures::channel::mpsc::{UnboundedReceiver, unbounded};
use iced::widget::image::Handle;
use rexplorer_core::config::{self, RexplorerConfig, ThemeMode};
use rexplorer_core::context_menu::{self, ContextMenuMode};
use rexplorer_core::desktop::identify;
use rexplorer_core::desktop::screens::{self, Screen};
use rexplorer_core::desktop::sound::{self, Device, Direction};
use rexplorer_core::desktop::status::{self, Volume};
use rexplorer_core::desktop::wifi::{self, Wifi};
use rexplorer_core::desktop::{apps, status::Network};
use rexplorer_core::dwm::CornerPreference;
use rexplorer_core::i18n::{Language, SettingsStrings};
use rexplorer_core::ipc::Target;
use rexplorer_core::permissions::Asker;
use rexplorer_core::registry::{self, Hive};
use rexplorer_core::service::{self, ServiceState, TargetChoice};
use rexplorer_core::startup::{self, Source, StartupApp};
use rexplorer_core::window_frames::RgbColor;
use rexplorer_core::{account, admin, appearance, ipc, permissions, restore, wallpaper};

/// Pixels of the icons, sharp up to 200 % scaling.
const ICON: u32 = 48;
/// Size of the small wallpapers, twice what they take on screen.
pub const THUMBNAIL: (u32, u32) = (264, 165);

/// What went wrong, for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Refused,
    NotSaved,
    NeedsAdmin,
    JoinFailed,
    UndoIncomplete,
}

impl Problem {
    pub fn describe(self, language: Language) -> &'static str {
        let text = language.strings();
        let own: &SettingsStrings = &text.settings;
        match self {
            Self::Refused => own.refused,
            Self::NotSaved => own.not_saved,
            Self::NeedsAdmin => own.needs_admin,
            Self::JoinFailed => own.join_failed,
            Self::UndoIncomplete => text.setup.rolled_back_partly.detail,
        }
    }
}

/// Setting of Rexplorer itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Setting {
    Theme(ThemeMode),
    Accent(Option<RgbColor>),
    Corners(CornerPreference),
    Glass(bool),
    Language(Option<Language>),
    BarHeight(u32),
    ClockSeconds(bool),
    DockHides(bool),
    OwnMenu(bool),
    MenuOnDesktop(bool),
    MenuInFiles(bool),
    IconView(bool),
    HiddenFiles(bool),
}

impl Setting {
    pub fn apply(self, config: &mut RexplorerConfig) {
        match self {
            Self::Theme(theme) => config.theme = theme,
            Self::Accent(color) => config.window_frames.accent_color = color,
            Self::Corners(corners) => config.glass.corners = corners,
            Self::Glass(enabled) => config.glass.enabled = enabled,
            Self::Language(language) => config.language = language,
            Self::BarHeight(height) => config.shell.top_bar_height = height,
            Self::ClockSeconds(shown) => config.shell.show_clock_seconds = shown,
            Self::DockHides(hides) => config.shell.dock_hides = hides,
            Self::OwnMenu(own) => {
                config.context_menu.mode = if own {
                    ContextMenuMode::Rexplorer
                } else {
                    ContextMenuMode::ClassicWindows
                };
            }
            Self::MenuOnDesktop(enabled) => config.context_menu.intercept_desktop = enabled,
            Self::MenuInFiles(enabled) => config.context_menu.intercept_files = enabled,
            Self::IconView(enabled) => config.files.icon_view = enabled,
            Self::HiddenFiles(shown) => config.files.show_hidden = shown,
        }
    }
}

/// Change that can follow another one closely, such as the steps of a slider.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Save(Setting),
    Volume(String, Volume),
    Brightness(f32),
}

impl Change {
    /// Whether this one makes `older` useless.
    fn replaces(&self, older: &Self) -> bool {
        match (self, older) {
            (Self::Save(a), Self::Save(b)) => {
                std::mem::discriminant(a) == std::mem::discriminant(b)
            }
            (Self::Volume(a, _), Self::Volume(b, _)) => a == b,
            (Self::Brightness(_), Self::Brightness(_)) => true,
            _ => false,
        }
    }

    fn run(self) -> Result<(), Problem> {
        let (result, problem) = match self {
            Self::Save(setting) => (
                config::update(|config| setting.apply(config)).map(drop),
                Problem::NotSaved,
            ),
            Self::Volume(id, volume) => (sound::set_volume(&id, volume), Problem::Refused),
            Self::Brightness(level) => {
                status::set_brightness(level);
                return Ok(());
            }
        };
        result.map_err(|err| {
            tracing::warn!(%err, "A change failed");
            problem
        })
    }
}

/// Starts the thread that applies the changes in order. A late one skips the outdated steps.
pub fn worker() -> (mpsc::Sender<Change>, UnboundedReceiver<Problem>) {
    let (sender, changes) = mpsc::channel::<Change>();
    let (problems, receiver) = unbounded();
    thread::spawn(move || {
        while let Ok(first) = changes.recv() {
            let waiting = std::iter::once(first).chain(changes.try_iter());
            for change in without_outdated(waiting) {
                if let Err(problem) = change.run() {
                    let _ = problems.unbounded_send(problem);
                }
            }
        }
    });
    (sender, receiver)
}

fn without_outdated(changes: impl Iterator<Item = Change>) -> Vec<Change> {
    let mut kept: Vec<Change> = Vec::new();
    for change in changes {
        kept.retain(|older| !change.replaces(older));
        kept.push(change);
    }
    kept
}

/// Change made once, by a click.
#[derive(Debug, Clone)]
pub enum Action {
    TryMode(String, screens::Mode),
    KeepMode(String, screens::Mode),
    ForgetMode(String),
    Scale(String, u32),
    /// Places of the screens, and the main one.
    Arrange(Vec<(String, i32, i32)>, String),
    Identify,
    AccountPicture(PathBuf),
    UseDevice(String),
    Wifi(bool),
    Connect(String),
    Join(wifi::Network, String),
    Disconnect,
    Forget(String),
    Wallpaper(PathBuf),
    FullMenu(bool),
    Startup(StartupApp, bool),
    /// Permission, application, and whether it is given.
    Allow(&'static str, String, bool),
    Targets(&'static [Target], bool),
    Undo,
    Open(&'static str),
}

/// Runs `action` and waits for its end.
pub fn act(action: Action) -> Result<(), Problem> {
    let (result, problem) = match action {
        Action::TryMode(device, mode) => (screens::try_mode(&device, mode), Problem::Refused),
        Action::KeepMode(device, mode) => (screens::keep_mode(&device, mode), Problem::Refused),
        Action::ForgetMode(device) => (screens::forget_mode(&device), Problem::Refused),
        Action::Scale(device, percent) => (screens::set_scale(&device, percent), Problem::Refused),
        Action::Arrange(places, main) => (screens::arrange(&places, &main), Problem::Refused),
        Action::Identify => (identify::identify(&screens::list()), Problem::Refused),
        Action::AccountPicture(path) => (account::set_picture(&path), Problem::Refused),
        Action::UseDevice(id) => (sound::set_default(&id), Problem::Refused),
        Action::Wifi(enabled) => (wifi::set_enabled(enabled), Problem::Refused),
        Action::Connect(profile) => (wifi::connect(&profile), Problem::Refused),
        Action::Join(network, password) => (wifi::join(&network, &password), Problem::JoinFailed),
        Action::Disconnect => (wifi::disconnect(), Problem::Refused),
        Action::Forget(profile) => (wifi::forget(&profile), Problem::Refused),
        Action::Wallpaper(path) => (appearance::set_wallpaper(&path), Problem::Refused),
        Action::FullMenu(full) => (
            context_menu::set_classic_windows_menu_override(full),
            Problem::Refused,
        ),
        Action::Startup(app, enabled) if app.source.needs_admin() => {
            let switch = on_off(enabled);
            return as_admin(&[STARTUP, app.source.key(), switch, &app.entry]);
        }
        Action::Startup(app, enabled) => (
            startup::set_enabled(app.source, &app.entry, enabled),
            Problem::Refused,
        ),
        Action::Targets(targets, enabled) => {
            let names: Vec<&str> = targets.iter().map(|target| target.name()).collect();
            return as_admin(&[TARGETS, &names.join(","), on_off(enabled)]);
        }
        Action::Allow(permission, app, allowed) => (
            permissions::allow(permission, &app, allowed),
            Problem::Refused,
        ),
        Action::Undo => return as_admin(&[UNDO]),
        Action::Open(target) => (apps::open(target), Problem::Refused),
    };
    result.map_err(|err| {
        tracing::warn!(%err, "An action failed");
        problem
    })
}

const STARTUP: &str = "--startup";
const TARGETS: &str = "--targets";
const UNDO: &str = "--restore";
const FAILED: u8 = 1;
const INCOMPLETE: u8 = 2;

const fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Has this program do something as an administrator, once the user agrees.
fn as_admin(args: &[&str]) -> Result<(), Problem> {
    match admin::run_elevated(args) {
        Ok(0) => Ok(()),
        Ok(code) if code == u32::from(INCOMPLETE) => Err(Problem::UndoIncomplete),
        Ok(_) => Err(Problem::Refused),
        Err(err) => {
            tracing::warn!(%err, "No administrator");
            Err(Problem::NeedsAdmin)
        }
    }
}

/// Other end of [`as_admin`]. `None` when the arguments ask for a window.
pub fn run_as_admin(args: &[String], language: Language) -> Option<ExitCode> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [STARTUP, source, switch, entry] => match Source::from_key(source) {
            Some(source) => startup::set_enabled(source, entry, *switch == "on"),
            None => return Some(ExitCode::from(FAILED)),
        },
        [TARGETS, names, switch] => set_targets(names, *switch == "on"),
        [UNDO] => match restore::undo_installation(&language.strings().setup) {
            Ok(report) if report.failures.is_empty() => Ok(()),
            Ok(report) => {
                for failure in &report.failures {
                    tracing::error!(%failure, "Not restored");
                }
                return Some(ExitCode::from(INCOMPLETE));
            }
            Err(err) => Err(err),
        },
        _ => return None,
    };
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(%err, "A change as administrator failed");
            ExitCode::from(FAILED)
        }
    })
}

fn set_targets(names: &str, enabled: bool) -> rexplorer_core::Result<()> {
    for target in Target::ALL {
        if !names.split(',').any(|name| name == target.name()) {
            continue;
        }
        if enabled {
            ipc::enable(target)?;
        } else {
            let answer = ipc::ask(ipc::Request::Disable(target))?;
            answer.map_err(|err| rexplorer_core::CoreError::Io(std::io::Error::other(err)))?;
        }
    }
    Ok(())
}

/// Sound devices of both directions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sound {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

pub fn read_sound() -> Sound {
    let read = |direction| {
        sound::devices(direction).unwrap_or_else(|err| {
            tracing::warn!(%err, "Could not list the sound devices");
            Vec::new()
        })
    };
    Sound {
        outputs: read(Direction::Output),
        inputs: read(Direction::Input),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Connection {
    pub wifi: Wifi,
    pub network: Network,
    pub address: Option<String>,
}

pub fn read_network(scan: bool) -> Connection {
    let wifi = wifi::read().unwrap_or_else(|err| {
        tracing::warn!(%err, "Could not read the Wi-Fi");
        Wifi::Absent
    });
    if scan
        && matches!(wifi, Wifi::On(_))
        && let Err(err) = wifi::scan()
    {
        tracing::debug!(%err, "No scan");
    }
    Connection {
        wifi,
        network: status::network().unwrap_or_default(),
        address: own_address(),
    }
}

/// Address of this PC on the network that leads outside, rather than the ones of virtual cards.
fn own_address() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // Only chooses the way there: nothing is sent. This address is reserved for documentation.
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_loopback() && !address.is_unspecified()).then(|| address.to_string())
}

/// Look of Windows itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub is_dark: bool,
    pub wallpaper: Option<PathBuf>,
}

pub fn read_look() -> Look {
    Look {
        is_dark: appearance::is_dark(),
        wallpaper: wallpaper::current_path(),
    }
}

/// Whether Windows 11 shows its whole menu at once.
pub fn read_full_menu() -> bool {
    registry::read_value(Hive::Hkcu, context_menu::CLASSIC_MENU_CLSID_SUBKEY, "")
        .is_ok_and(|value| value.is_some())
}

pub fn read_askers(permission: &str) -> Vec<Asker> {
    permissions::askers(permission).unwrap_or_else(|err| {
        tracing::warn!(%err, permission, "Could not list the applications");
        Vec::new()
    })
}

pub fn read_startup() -> Vec<StartupApp> {
    startup::list().unwrap_or_else(|err| {
        tracing::warn!(%err, "Could not list the applications of the session");
        Vec::new()
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Service {
    pub state: ServiceState,
    pub windows: TargetChoice,
    pub logon: TargetChoice,
    /// What a return to Windows would change.
    pub to_undo: Vec<String>,
}

pub fn read_service() -> Service {
    let [logon, lock] = [Target::Logon, Target::Lock].map(service::target_choice);
    Service {
        state: service::query_service_status(service::SERVICE_NAME)
            .unwrap_or(ServiceState::NotInstalled),
        windows: service::target_choice(Target::Dwm),
        logon: TargetChoice {
            is_enabled: logon.is_enabled || lock.is_enabled,
            is_blocked: logon.is_blocked || lock.is_blocked,
        },
        to_undo: restore::preview(None).unwrap_or_else(|err| {
            tracing::warn!(%err, "Could not tell what would be restored");
            vec![err.to_string()]
        }),
    }
}

#[derive(Debug, Clone, Default)]
pub struct About {
    pub pc_name: String,
    pub version: String,
    pub processor: String,
    /// In bytes.
    pub memory: u64,
}

pub fn read_about() -> About {
    let mut about = About {
        pc_name: sysinfo::System::host_name().unwrap_or_default(),
        version: sysinfo::System::long_os_version().unwrap_or_default(),
        ..About::default()
    };
    if let Ok(mut system) = sysinfo::System::new() {
        system.refresh_memory();
        system.refresh_cpu_all();
        about.memory = system.total_memory();
        if let Some(cpu) = system.cpus().first() {
            cpu.brand().trim().clone_into(&mut about.processor);
        }
    }
    about
}

pub fn read_screens() -> Vec<Screen> {
    screens::list()
}

/// Picture ready to be shown.
#[derive(Debug, Clone)]
pub struct Picture {
    pub path: PathBuf,
    pub handle: Handle,
}

/// Reads small versions of these pictures, one after the other.
pub fn thumbnails(paths: Vec<PathBuf>) -> UnboundedReceiver<Picture> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        for path in paths {
            let Some(handle) = thumbnail(&path) else {
                continue;
            };
            if sender.unbounded_send(Picture { path, handle }).is_err() {
                break;
            }
        }
    });
    receiver
}

/// Side of the picture of the account, twice what is shown.
const AVATAR: u32 = 192;

fn thumbnail(path: &Path) -> Option<Handle> {
    let picture = image::open(path)
        .inspect_err(|err| tracing::debug!(%err, path = %path.display(), "No thumbnail"))
        .ok()?;
    let (width, height) = THUMBNAIL;
    // Reducing first by whole blocks keeps twenty 4K pictures quick.
    let small = picture
        .thumbnail(width * 2, height * 2)
        .resize_to_fill(width, height, image::imageops::FilterType::Triangle)
        .to_rgba8();
    Some(Handle::from_rgba(width, height, small.into_raw()))
}

/// Picture of the account of the user.
pub fn read_avatar() -> Option<Picture> {
    let path = account::picture()?;
    let picture = image::open(&path).ok()?;
    let small = picture.resize_to_fill(AVATAR, AVATAR, image::imageops::FilterType::Triangle);
    let handle = Handle::from_rgba(AVATAR, AVATAR, small.to_rgba8().into_raw());
    Some(Picture { path, handle })
}

/// Reads the icons of these programs.
pub fn icons(paths: Vec<PathBuf>) -> UnboundedReceiver<Picture> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        for path in paths {
            let Ok(icon) = apps::file_icon(&path, ICON) else {
                continue;
            };
            let handle = Handle::from_rgba(icon.width, icon.height, icon.rgba);
            if sender.unbounded_send(Picture { path, handle }).is_err() {
                break;
            }
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_only_sends_its_last_step() {
        let volume = |id: &str, level| {
            let muted = false;
            Change::Volume(id.to_owned(), Volume { level, muted })
        };
        let kept = without_outdated(
            [
                volume("a", 0.1),
                Change::Save(Setting::Glass(true)),
                volume("b", 0.5),
                volume("a", 0.2),
                Change::Save(Setting::ClockSeconds(true)),
                Change::Save(Setting::Glass(false)),
            ]
            .into_iter(),
        );
        assert_eq!(
            kept,
            [
                volume("b", 0.5),
                volume("a", 0.2),
                Change::Save(Setting::ClockSeconds(true)),
                Change::Save(Setting::Glass(false)),
            ]
        );
    }

    #[test]
    fn settings_reach_the_file() {
        let mut config = RexplorerConfig::default();
        Setting::OwnMenu(false).apply(&mut config);
        Setting::Theme(ThemeMode::Light).apply(&mut config);
        Setting::BarHeight(40).apply(&mut config);
        assert_eq!(config.context_menu.mode, ContextMenuMode::ClassicWindows);
        assert_eq!(config.theme, ThemeMode::Light);
        assert_eq!(config.shell.top_bar_height, 40);
    }

    #[test]
    fn only_known_orders_run_as_admin() {
        let run = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
            run_as_admin(&args, Language::English)
        };
        assert!(run(&[]).is_none());
        assert!(run(&["display"]).is_none());
        assert!(run(&[STARTUP, "nowhere", "on", "x"]).is_some());
    }
}
