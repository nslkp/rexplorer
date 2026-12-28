//! `explorer.exe` as a hidden engine behind Rexplorer.
//!
//! Windows only lets programs signed by Microsoft run the applications of the Store, receive the
//! notifications and start what opens with the session. `explorer.exe` keeps that work, without
//! its task bar and with as little else as its settings allow. What is changed for that is written
//! down first, and [`give_back`] undoes it.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_LOW, OpenProcess,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
    ProcessMemoryPriority, ProcessPowerThrottling, SetProcessInformation,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_OBJECT_SHOW, FindWindowExW, GetClassNameW, GetMessageW, GetShellWindow,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, MSG, OBJID_WINDOW,
    PostThreadMessageW, SW_HIDE, SW_SHOWNA, ShowWindowAsync, WINEVENT_OUTOFCONTEXT, WM_QUIT,
};
use windows::core::PCWSTR;

use crate::backup::RegistryBackupEntry;
use crate::desktop::icons::{self, Kept};
use crate::desktop::{quiet, to_wide_null};
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};
use crate::paths;
use crate::process::release_memory_of;
use crate::registry::{self, Hive, RegistryValue};

const TASK_BAR: &str = "Shell_TrayWnd";
const OTHER_TASK_BARS: &str = "Shell_SecondaryTrayWnd";

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const SERIALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize";
/// What `explorer.exe` would otherwise load for a task bar that nobody sees, and its wait for a
/// computer at rest before the applications that open with the session. A busy one never is.
const EXTRAS: [(&str, &str); 7] = [
    (SERIALIZE, "WaitforIdleState"),
    (SERIALIZE, "StartupDelayInMSec"),
    (ADVANCED, "MMTaskbarEnabled"),
    (ADVANCED, "ShowTaskViewButton"),
    (ADVANCED, "TaskbarMn"),
    (ADVANCED, "TaskbarDa"),
    (
        r"Software\Microsoft\Windows\CurrentVersion\Search",
        "SearchboxTaskbarMode",
    ),
];

/// Settings of the user as they were before Rexplorer.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Before {
    registry: Vec<RegistryBackupEntry>,
    task_bar_state: Option<u32>,
    quiet_profile: Option<String>,
    #[serde(default)]
    icons: Option<Vec<Kept>>,
}

impl Before {
    fn path() -> Result<PathBuf> {
        Ok(paths::data_dir()?.join("engine.json"))
    }

    fn load() -> Result<Option<Self>> {
        match fs::read(Self::path()?) {
            Ok(raw) => Ok(Some(serde_json::from_slice(&raw)?)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn save(&self) -> Result<()> {
        let path = Self::path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Never a half-written file: it is the only trace of the settings.
        let draft = path.with_extension("tmp");
        fs::write(&draft, serde_json::to_vec_pretty(self)?)?;
        fs::rename(draft, path)?;
        Ok(())
    }
}

/// Whether something already is the desktop of this session.
#[must_use]
pub fn is_desktop_taken() -> bool {
    // SAFETY: takes no argument.
    !unsafe { GetShellWindow() }.is_invalid()
}

/// Task bar of `explorer.exe`, hidden or not. The window that stands in for it has a title.
pub(super) fn task_bar() -> Option<HWND> {
    windows_of(TASK_BAR).into_iter().next()
}

fn windows_of(class: &str) -> Vec<HWND> {
    let class = to_wide_null(class);
    let mut found = Vec::new();
    let mut last = None;
    // SAFETY: the name ends with a zero and outlives the calls.
    while let Ok(window) =
        unsafe { FindWindowExW(None, last, PCWSTR(class.as_ptr()), PCWSTR::null()) }
    {
        // SAFETY: only reads the window.
        if unsafe { GetWindowTextLengthW(window) } == 0 {
            found.push(window);
        }
        last = Some(window);
        if found.len() > 32 {
            break;
        }
    }
    found
}

/// `explorer.exe` at work behind Rexplorer. Dropping it stops hiding the task bar.
#[derive(Debug)]
pub struct Engine {
    _hider: Hider,
    window: Option<WindowHandle>,
    missing: Option<Instant>,
    /// When to give it less of the processor: starting the session comes first.
    calm_at: Option<Instant>,
}

impl Engine {
    /// Time for the task bar to appear.
    const PATIENCE: Duration = Duration::from_secs(30);
    /// `explorer.exe` often comes back by itself.
    const ABSENCE: Duration = Duration::from_secs(4);
    /// Time between two calls of [`calm_down`].
    const CALM: Duration = Duration::from_secs(600);

    /// Starts `explorer.exe` and waits until it is ready. The call lasts a few seconds.
    ///
    /// # Errors
    /// Returns an error if the settings cannot be written down or the desktop does not open.
    pub fn start() -> Result<Self> {
        lighten()?;
        let mut engine = Self {
            _hider: Hider::start()?,
            window: None,
            missing: None,
            calm_at: None,
        };
        if !is_desktop_taken() {
            start_explorer()?;
        }
        engine.wait()?;
        Ok(engine)
    }

    fn wait(&mut self) -> Result<()> {
        let start = Instant::now();
        let window = loop {
            if let Some(window) = task_bar().filter(|_| is_desktop_taken()) {
                break window;
            }
            if start.elapsed() > Self::PATIENCE {
                return Err(CoreError::InvalidArgument("explorer.exe did not open"));
            }
            thread::sleep(Duration::from_millis(30));
        };
        self.window = WindowHandle::from_raw(window.0 as isize);
        self.missing = None;
        self.calm_at = Some(Instant::now() + Duration::from_secs(60));
        silence()?;
        hide_task_bars();
        Ok(())
    }

    /// Keeps it running and out of sight. Returns `true` when it was replaced by another one, that
    /// knows nothing of the windows and icons of Rexplorer.
    ///
    /// # Errors
    /// Returns an error if `explorer.exe` stopped and does not come back.
    pub fn check(&mut self) -> Result<bool> {
        let now = task_bar().and_then(|window| WindowHandle::from_raw(window.0 as isize));
        if now.is_some() && now == self.window {
            self.missing = None;
            hide_task_bars();
            if self.calm_at.is_some_and(|at| at <= Instant::now()) {
                self.calm_at = Some(Instant::now() + Self::CALM);
                calm_down(now);
            }
            return Ok(false);
        }
        let since = *self.missing.get_or_insert_with(Instant::now);
        if now.is_none() && since.elapsed() < Self::ABSENCE {
            return Ok(false);
        }
        if now.is_none() && !is_desktop_taken() {
            start_explorer()?;
        }
        self.wait()?;
        Ok(true)
    }
}

/// Opens the desktop of Windows.
///
/// # Errors
/// Returns [`CoreError::Io`] if `explorer.exe` cannot be started.
pub fn start_explorer() -> Result<()> {
    let root = std::env::var_os("SystemRoot").map_or_else(|| r"C:\Windows".into(), PathBuf::from);
    Command::new(root.join("explorer.exe")).spawn()?;
    Ok(())
}

/// Turns off what `explorer.exe` loads for its task bar. Read when it starts.
fn lighten() -> Result<()> {
    let mut before = Before::load()?.unwrap_or_default();
    let mut is_new = false;
    for (subkey, name) in EXTRAS {
        let is_known = before
            .registry
            .iter()
            .any(|entry| entry.subkey == subkey && entry.value_name == name);
        if !is_known {
            is_new = true;
            before.registry.push(RegistryBackupEntry {
                hive: Hive::Hkcu,
                subkey: subkey.to_owned(),
                value_name: name.to_owned(),
                previous_value: registry::read_value(Hive::Hkcu, subkey, name)?,
            });
        }
    }
    if is_new {
        before.save()?;
    }
    for (subkey, name) in EXTRAS {
        // Windows guards some of them. Without it, the task bar is only a bit heavier.
        if let Err(err) = registry::write_value(Hive::Hkcu, subkey, name, &RegistryValue::Dword(0))
        {
            tracing::debug!(%err, name, "Left as it is");
        }
    }
    Ok(())
}

/// Frees the edge of the screen and the corner of the notifications, that Rexplorer draws.
fn silence() -> Result<()> {
    let mut before = Before::load()?.unwrap_or_default();
    if before.task_bar_state.is_none() {
        before.task_bar_state = Some(task_bar_state());
    }
    if before.quiet_profile.is_none() {
        before.quiet_profile = quiet::profile()
            .inspect_err(|err| tracing::warn!(%err, "Windows will show its notifications too"))
            .ok();
    }
    before.save()?;
    set_task_bar_state(ABS_AUTOHIDE);
    if before.quiet_profile.is_some()
        && let Err(err) = quiet::set_profile(quiet::ALARMS_ONLY)
    {
        tracing::warn!(%err, "Windows will show its notifications too");
    }
    Ok(())
}

/// Puts the settings of the user back and shows the task bar again.
///
/// # Errors
/// Returns an error if something could not be restored. The rest is, and the next call tries again.
pub fn give_back() -> Result<()> {
    let Some(before) = Before::load()? else {
        // A rollback during the session put the settings back, and Rexplorer hid it again since.
        show_task_bars();
        return Ok(());
    };
    let mut result = Ok(());
    for entry in &before.registry {
        let now = registry::read_value(entry.hive, &entry.subkey, &entry.value_name)?;
        if now == entry.previous_value {
            continue;
        }
        let restored = match &entry.previous_value {
            Some(value) => {
                registry::write_value(entry.hive, &entry.subkey, &entry.value_name, value)
            }
            None => registry::delete_value(entry.hive, &entry.subkey, &entry.value_name),
        };
        result = result.and(restored);
    }
    if let Some(profile) = &before.quiet_profile {
        result = result.and(quiet::set_profile(profile));
    }
    if let Some(state) = before.task_bar_state {
        // Kept by the task bar itself, that saves it.
        if task_bar().is_some() {
            set_task_bar_state(state);
        }
    }
    show_task_bars();
    if let Some(kept) = &before.icons
        && is_desktop_taken()
    {
        result = result.and(icons::put_back(kept));
    }
    result?;
    fs::remove_file(Before::path()?)?;
    Ok(())
}

fn show_task_bars() {
    for class in [TASK_BAR, OTHER_TASK_BARS] {
        for window in windows_of(class) {
            // SAFETY: only shows a window.
            let _ = unsafe { ShowWindowAsync(window, SW_SHOWNA) };
        }
    }
}

/// Writes down the places of the icons of the desktop, unless an earlier session already did.
pub(super) fn keep_icons(read: impl FnOnce() -> Vec<Kept>) -> Result<()> {
    let mut before = Before::load()?.unwrap_or_default();
    if before.icons.is_none() {
        before.icons = Some(read());
        before.save()?;
    }
    Ok(())
}

fn appbar() -> APPBARDATA {
    APPBARDATA {
        cbSize: u32::try_from(size_of::<APPBARDATA>()).unwrap_or_default(),
        hWnd: task_bar().unwrap_or_default(),
        ..APPBARDATA::default()
    }
}

fn task_bar_state() -> u32 {
    let mut data = appbar();
    // SAFETY: `data` is a valid, sized `APPBARDATA`.
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &raw mut data) };
    u32::try_from(state).unwrap_or_default()
}

fn set_task_bar_state(state: u32) {
    let mut data = appbar();
    data.lParam = LPARAM(isize::try_from(state).unwrap_or_default());
    // SAFETY: `data` is a valid, sized `APPBARDATA`.
    unsafe { SHAppBarMessage(ABM_SETSTATE, &raw mut data) };
}

fn hide_task_bars() {
    for class in [TASK_BAR, OTHER_TASK_BARS] {
        for window in windows_of(class) {
            // SAFETY: only hides a window.
            unsafe {
                if IsWindowVisible(window).as_bool() {
                    let _ = ShowWindowAsync(window, SW_HIDE);
                }
            }
        }
    }
}

/// Lets `explorer.exe` run on the efficient cores, and takes back the memory that it no longer uses.
fn calm_down(window: Option<WindowHandle>) {
    let Some(window) = window else { return };
    let throttling = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    let memory = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: MEMORY_PRIORITY_LOW,
    };
    let size = |bytes| u32::try_from(bytes).unwrap_or_default();
    // SAFETY: both values outlive the calls that announce their size, and the handle is closed.
    let result = unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window.as_hwnd(), Some(&raw mut id));
        OpenProcess(PROCESS_SET_INFORMATION | PROCESS_SET_QUOTA, false, id).and_then(|process| {
            let speed = SetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&raw const throttling).cast(),
                size(size_of_val(&throttling)),
            );
            let memory = SetProcessInformation(
                process,
                ProcessMemoryPriority,
                (&raw const memory).cast(),
                size(size_of_val(&memory)),
            );
            let released = release_memory_of(process);
            let _ = CloseHandle(process);
            speed.and(memory).and(released)
        })
    };
    if let Err(err) = result {
        tracing::debug!(%err, "explorer.exe keeps its priority");
    }
}

/// Hides the task bar at the very moment it shows itself.
#[derive(Debug)]
struct Hider {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Hider {
    fn start() -> Result<Self> {
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("rexplorer-task-bar".to_owned())
            .spawn(move || {
                // SAFETY: the hook is served by the loop below, on the same thread, and removed
                // when it ends.
                unsafe {
                    let hook = SetWinEventHook(
                        EVENT_OBJECT_SHOW,
                        EVENT_OBJECT_SHOW,
                        None,
                        Some(on_show),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    );
                    let _ = ready.send(GetCurrentThreadId());
                    let mut message = MSG::default();
                    while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {
                        DispatchMessageW(&raw const message);
                    }
                    let _ = UnhookWinEvent(hook);
                }
            })?;
        let thread_id = started
            .recv()
            .map_err(|_| CoreError::InvalidArgument("the task bar thread stopped"))?;
        Ok(Self {
            thread_id,
            thread: Some(thread),
        })
    }
}

impl Drop for Hider {
    fn drop(&mut self) {
        // SAFETY: ends the message loop of our own thread.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

unsafe extern "system" fn on_show(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 {
        return;
    }
    let mut name = [0u16; 32];
    // SAFETY: `name` is writable, and hiding a window that is gone does nothing.
    unsafe {
        let length = GetClassNameW(window, &mut name);
        let name = String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or_default()]);
        if (name == TASK_BAR || name == OTHER_TASK_BARS) && GetWindowTextLengthW(window) == 0 {
            let _ = ShowWindowAsync(window, SW_HIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_the_file() {
        let before = Before {
            registry: vec![RegistryBackupEntry {
                hive: Hive::Hkcu,
                subkey: ADVANCED.to_owned(),
                value_name: "TaskbarMn".to_owned(),
                previous_value: None,
            }],
            task_bar_state: Some(2),
            quiet_profile: Some("a".to_owned()),
            icons: None,
        };
        let raw = serde_json::to_vec(&before).unwrap();
        let read: Before = serde_json::from_slice(&raw).unwrap();
        assert_eq!(read.registry, before.registry);
        assert_eq!(read.task_bar_state, Some(2));
        assert_eq!(read.quiet_profile, before.quiet_profile);
    }

    #[test]
    fn finds_the_task_bar_of_windows() {
        // Tests may run without a desktop.
        assert!(is_desktop_taken() || task_bar().is_none());
    }
}
