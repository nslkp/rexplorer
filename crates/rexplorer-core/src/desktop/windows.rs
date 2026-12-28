//! Open application windows: listing, activation, minimizing and closing.

use std::collections::HashMap;
use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, IsZoomed, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SetForegroundWindow, ShowWindowAsync, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};
use windows::core::{BOOL, PWSTR};

use crate::desktop::surface::ScreenRect;
use crate::desktop::{ComScope, surface, take_com_string};
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};

/// Window of a running application, as Alt+Tab would list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWindow {
    pub handle: WindowHandle,
    pub title: String,
    pub minimized: bool,
    pub owner: AppIdentity,
}

/// What identifies the application behind a window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct AppIdentity {
    /// Application user model ID, when the window declares one (always for Store apps).
    pub app_id: Option<String>,
    /// Program running the window. Unknown for protected processes.
    pub program: Option<PathBuf>,
}

/// Lists open windows, remembering who owns each one between calls.
#[derive(Debug, Default)]
pub struct WindowTracker {
    owners: HashMap<WindowHandle, AppIdentity>,
    last_active: Option<WindowHandle>,
}

impl WindowTracker {
    /// Application windows, most recently used first. Rexplorer's own windows are left out.
    ///
    /// # Errors
    /// Returns [`CoreError::Win32`] if Windows cannot enumerate its windows.
    pub fn list(&mut self) -> Result<Vec<OpenWindow>> {
        let handles = switchable_windows()?;
        self.owners.retain(|handle, _| handles.contains(handle));
        let _com = ComScope::enter();
        Ok(handles
            .into_iter()
            .map(|handle| OpenWindow {
                handle,
                title: window_title(handle.as_hwnd()),
                // SAFETY: Read-only query on a window handle.
                minimized: unsafe { IsIconic(handle.as_hwnd()) }.as_bool(),
                owner: self
                    .owners
                    .entry(handle)
                    .or_insert_with(|| identify(handle.as_hwnd()))
                    .clone(),
            })
            .collect())
    }

    /// Window the user works in. While Rexplorer itself has the keyboard, the previous one.
    pub fn active(&mut self, open: &[OpenWindow]) -> Option<WindowHandle> {
        // SAFETY: Read-only query.
        let foreground = unsafe { GetForegroundWindow() };
        if !is_own_window(foreground) {
            self.last_active = WindowHandle::from_raw(foreground.0 as isize);
        }
        self.last_active
            .filter(|handle| open.iter().any(|window| window.handle == *handle))
    }
}

/// The active window and its place on the screen. Cheap enough to notice many times per second that
/// something moved.
#[must_use]
pub fn active_place() -> Option<(WindowHandle, ScreenRect)> {
    let mut rect = RECT::default();
    // SAFETY: read-only queries; `rect` is a valid out-pointer.
    let window = unsafe {
        let window = GetForegroundWindow();
        GetWindowRect(window, &raw mut rect).ok()?;
        window
    };
    Some((
        WindowHandle::from_raw(window.0 as isize)?,
        ScreenRect::from_win32(rect),
    ))
}

/// `true` when `window` fills the whole primary screen, like a game or a video, rather than being
/// simply maximized.
#[must_use]
pub fn is_fullscreen(window: WindowHandle) -> bool {
    let hwnd = window.as_hwnd();
    let screen = surface::screen();
    let mut rect = RECT::default();
    // SAFETY: Read-only queries; `rect` is a valid out-pointer.
    unsafe {
        GetWindowRect(hwnd, &raw mut rect).is_ok()
            && !IsZoomed(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && rect.left <= 0
            && rect.top <= 0
            && rect.right >= screen.width
            && rect.bottom >= screen.height
    }
}

/// Whether `window` shows itself over a part of `area`.
#[must_use]
pub fn reaches(window: WindowHandle, area: ScreenRect) -> bool {
    let mut rect = RECT::default();
    // The bounds of a window include invisible borders. This does not.
    // SAFETY: Read-only queries; `rect` is a valid out-pointer of the given size.
    let read = unsafe {
        !IsIconic(window.as_hwnd()).as_bool()
            && DwmGetWindowAttribute(
                window.as_hwnd(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut rect).cast(),
                u32::try_from(size_of::<RECT>()).unwrap_or_default(),
            )
            .is_ok()
    };
    read && ScreenRect::from_win32(rect).overlaps(area)
}

/// Brings `window` to the front, restoring it if it is minimized.
pub fn activate(window: WindowHandle) {
    let hwnd = window.as_hwnd();
    allow_foreground_change();
    // SAFETY: Asynchronous requests to another window; a stale handle is ignored.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// What the user can do to the size of `window`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sizing {
    pub maximized: bool,
    pub can_minimize: bool,
    pub can_maximize: bool,
}

/// Reads what the title bar buttons of `window` offer.
#[must_use]
pub fn sizing(window: WindowHandle) -> Sizing {
    let hwnd = window.as_hwnd();
    // SAFETY: Read-only queries; a stale handle has no style.
    let (style, maximized) =
        unsafe { (GetWindowLongPtrW(hwnd, GWL_STYLE), IsZoomed(hwnd).as_bool()) };
    let has = |bit: u32| isize::try_from(bit).is_ok_and(|bit| style & bit != 0);
    Sizing {
        maximized,
        can_minimize: has(WS_MINIMIZEBOX.0),
        can_maximize: has(WS_MAXIMIZEBOX.0),
    }
}

/// Maximizes `window`, or gives it its former size back.
pub fn toggle_maximized(window: WindowHandle) {
    let command = if sizing(window).maximized {
        SW_RESTORE
    } else {
        SW_MAXIMIZE
    };
    // SAFETY: Asynchronous request to another window; a stale handle is ignored.
    let _ = unsafe { ShowWindowAsync(window.as_hwnd(), command) };
}

/// Minimizes `window`.
pub fn minimize(window: WindowHandle) {
    // SAFETY: Asynchronous request to another window; a stale handle is ignored.
    let _ = unsafe { ShowWindowAsync(window.as_hwnd(), SW_MINIMIZE) };
}

/// Asks `window` to close, as its close button would: it may still offer to save.
pub fn close(window: WindowHandle) {
    // SAFETY: Posts a message without pointers; a stale handle is ignored.
    let _ = unsafe { PostMessageW(Some(window.as_hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Marks the keys sent by Rexplorer, that its own shortcuts must ignore.
pub(super) const OWN_KEY: usize = 0x5245_5850;

/// Lets go of a key on behalf of the user.
pub(super) fn release(key: VIRTUAL_KEY) {
    send_keys(&[(key, KEYEVENTF_KEYUP)]);
}

/// Windows only lets the process that received the last input change the active window. Sending an
/// unassigned key makes this process that one. It also stops a lone Alt release from opening the
/// menu bar of the active window.
pub(super) fn allow_foreground_change() {
    const UNASSIGNED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
    send_keys(&[
        (UNASSIGNED, KEYBD_EVENT_FLAGS::default()),
        (UNASSIGNED, KEYEVENTF_KEYUP),
    ]);
}

fn send_keys(keys: &[(VIRTUAL_KEY, KEYBD_EVENT_FLAGS)]) {
    let inputs: Vec<_> = keys
        .iter()
        .map(|&(key, flags)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: flags,
                    dwExtraInfo: OWN_KEY,
                    ..KEYBDINPUT::default()
                },
            },
        })
        .collect();
    let size = i32::try_from(size_of::<INPUT>()).unwrap_or_default();
    // SAFETY: `inputs` holds fully initialized keyboard events.
    unsafe { SendInput(&inputs, size) };
}

/// Windows of the applications, most recently used first, without what is slower to find.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows cannot enumerate its windows.
pub fn switchable_windows() -> Result<Vec<WindowHandle>> {
    unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` points to the vector below for the duration of `EnumWindows`.
        let list = unsafe { &mut *(list.0 as *mut Vec<WindowHandle>) };
        if is_switchable(hwnd)
            && let Some(handle) = WindowHandle::from_raw(hwnd.0 as isize)
        {
            list.push(handle);
        }
        BOOL(1)
    }

    let mut handles = Vec::new();
    // SAFETY: `collect` only uses the vector while `EnumWindows` runs.
    unsafe { EnumWindows(Some(collect), LPARAM((&raw mut handles) as isize)) }
        .map_err(|err| CoreError::from_windows("EnumWindows", &err))?;
    Ok(handles)
}

fn is_switchable(hwnd: HWND) -> bool {
    // SAFETY: Read-only queries on an enumerated window.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || is_own_window(hwnd) {
            return false;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let has = |bit: u32| isize::try_from(bit).is_ok_and(|bit| style & bit != 0);
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
        if has(WS_EX_TOOLWINDOW.0) || (owned && !has(WS_EX_APPWINDOW.0)) {
            return false;
        }
        // Suspended Store apps and windows of other virtual desktops are "visible" but cloaked.
        let mut cloaked = 0u32;
        let read = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            u32::try_from(size_of::<u32>()).unwrap_or_default(),
        );
        if read.is_ok() && cloaked != 0 {
            return false;
        }
    }
    let title = window_title(hwnd);
    !title.is_empty() && title != "Program Manager"
}

fn is_own_window(hwnd: HWND) -> bool {
    let mut process = 0u32;
    // SAFETY: `process` is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut process));
        process == GetCurrentProcessId()
    }
}

fn window_title(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: Writes at most the length of `buffer`.
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or_default()])
}

fn identify(hwnd: HWND) -> AppIdentity {
    // SAFETY: COM is initialized by the caller; the store and the value are released on drop.
    let app_id = unsafe {
        SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd)
            .and_then(|store| store.GetValue(&PKEY_AppUserModel_ID))
            .and_then(|value| PropVariantToStringAlloc(&raw const value))
    }
    .map(take_com_string)
    .ok()
    .filter(|id| !id.is_empty());
    AppIdentity {
        app_id,
        program: program_path(hwnd),
    }
}

fn program_path(hwnd: HWND) -> Option<PathBuf> {
    let mut process = 0u32;
    let mut buffer = [0u16; 1024];
    let mut len = u32::try_from(buffer.len()).ok()?;
    // SAFETY: The process handle is closed before returning and `len` matches `buffer`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut process));
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let read = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut len,
        );
        let _ = CloseHandle(handle);
        read.ok()?;
    }
    let path = String::from_utf16_lossy(buffer.get(..usize::try_from(len).ok()?)?);
    Some(PathBuf::from(path))
}
