//! Right-click context menu interception, system action dispatch, and Windows classic fallback.
//!
//! All Win32 hook and Shell execution logic stays isolated here; UI rendering lives in
//! `rexplorer-ui`, `rexplorer-shell`, and `rexplorer-files`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClassNameW, GetMessageW, HC_ACTION, HHOOK, MSG,
    MSLLHOOKSTRUCT, PostThreadMessageW, SW_SHOWNORMAL, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_QUIT, WM_RBUTTONUP, WindowFromPoint,
};
use windows::core::PCWSTR;

use crate::backup::RegistryTarget;
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};
use crate::registry::{self, Hive, RegistryValue};

/// Windows 11 registry subkey that restores the classic Explorer context menu when set to `""`.
pub const CLASSIC_MENU_CLSID_SUBKEY: &str =
    r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32";

/// Active context menu behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextMenuMode {
    /// Use Rexplorer's liquid glass context menu.
    #[default]
    Rexplorer,
    /// Fall back directly to the native Windows context menu.
    ClassicWindows,
}

/// Persistent settings controlling Rexplorer context menus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextMenuConfig {
    /// Active menu mode (`rexplorer` or `classic_windows`).
    pub mode: ContextMenuMode,
    /// Intercept desktop right-clicks when `mode == ContextMenuMode::Rexplorer`.
    pub intercept_desktop: bool,
    /// Use Rexplorer's context menu inside `rexplorer-files`.
    pub intercept_files: bool,
}

impl Default for ContextMenuConfig {
    fn default() -> Self {
        Self {
            mode: ContextMenuMode::Rexplorer,
            intercept_desktop: true,
            intercept_files: true,
        }
    }
}

/// Target surface that triggered a context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    /// Empty desktop background.
    Desktop,
    /// A file selected in `rexplorer-files` or on the desktop.
    File(PathBuf),
    /// A directory selected in `rexplorer-files` or on the desktop.
    Directory(PathBuf),
    /// Generic window surface under the cursor.
    Window {
        /// Window handle under the cursor.
        hwnd: WindowHandle,
        /// Win32 window class name.
        class_name: String,
    },
}

/// Semantic identifier for a context menu action.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ActionId {
    /// Open a file or directory with its default handler.
    Open,
    /// Open a directory in a new `rexplorer-files` tab.
    OpenInNewTab,
    /// Launch an executable elevated via UAC (`runas`).
    RunAsAdmin,
    /// Open a terminal window in the target directory.
    OpenTerminalHere,
    /// Copy the full filesystem path to the clipboard.
    CopyPath,
    /// Trigger inline rename in the UI.
    Rename,
    /// Move the target to the Windows Recycle Bin.
    DeleteToTrash,
    /// Open the native Windows file/folder properties dialog.
    ShowProperties,
    /// Refresh desktop state.
    RefreshDesktop,
    /// Open Display settings.
    DisplaySettings,
    /// Open Personalization / appearance settings.
    Personalize,
    /// Fall back on demand to the classic Windows context menu.
    OpenClassicMenu,
    /// Extensible custom action ID.
    Custom(String),
}

/// Single clickable item inside a context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuAction {
    /// Action identifier dispatched when clicked.
    pub id: ActionId,
    /// User-facing label.
    pub label: String,
    /// Optional human-readable keyboard shortcut (e.g. `Ctrl+Shift+C`).
    pub shortcut: Option<String>,
    /// Whether the item is currently interactive.
    pub enabled: bool,
    /// Whether the action is destructive (highlighted appropriately by `rexplorer-ui`).
    pub destructive: bool,
}

impl MenuAction {
    /// Creates an enabled, non-destructive [`MenuAction`].
    #[must_use]
    pub fn new(id: ActionId, label: impl Into<String>, shortcut: Option<&str>) -> Self {
        Self {
            id,
            label: label.into(),
            shortcut: shortcut.map(str::to_owned),
            enabled: true,
            destructive: false,
        }
    }

    /// Marks the action as destructive (e.g. delete).
    #[must_use]
    pub const fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

/// Structured menu entry consumed by `rexplorer-ui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    /// Clickable action row.
    Action(MenuAction),
    /// Visual divider line.
    Separator,
}

/// Outcome of executing a [`MenuAction`] through [`execute_action`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    /// Action was executed directly via a Windows system API.
    Executed,
    /// Action should be handled by the calling UI crate (e.g. inline rename, tabs, trash).
    DelegatedToUi(ActionId),
    /// User requested the native Windows classic context menu fallback.
    FallbackToClassicMenu,
}

/// Event emitted when the low-level hook intercepts a right-click on a Rexplorer-managed surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightClickEvent {
    /// Screen X coordinate in physical pixels.
    pub x: i32,
    /// Screen Y coordinate in physical pixels.
    pub y: i32,
    /// Native window handle under the cursor, if any.
    pub hwnd: Option<WindowHandle>,
    /// Win32 class name of the window under the cursor.
    pub class_name: String,
}

/// Returns registry keys related to Windows context menus tracked by `backup` / `restore`.
#[must_use]
pub fn tracked_registry_targets() -> Vec<RegistryTarget> {
    vec![RegistryTarget::new(
        Hive::Hkcu,
        CLASSIC_MENU_CLSID_SUBKEY,
        "",
    )]
}

/// Enables or disables the Windows 11 classic Explorer context menu registry override.
///
/// Setting `use_classic = true` registers the empty `InprocServer32` override; setting `false`
/// removes it cleanly to restore the default Windows 11 menu behavior.
///
/// # Errors
/// Returns an error if updating `HKCU` fails.
pub fn set_classic_windows_menu_override(use_classic: bool) -> Result<()> {
    if use_classic {
        registry::write_value(
            Hive::Hkcu,
            CLASSIC_MENU_CLSID_SUBKEY,
            "",
            &RegistryValue::Sz(String::new()),
        )?;
    } else {
        registry::delete_value(Hive::Hkcu, CLASSIC_MENU_CLSID_SUBKEY, "")?;
    }

    tracing::info!(
        use_classic,
        "Updated classic Windows context menu registry fallback"
    );
    Ok(())
}

/// Builds the default, clean Rexplorer context menu items for a given [`ContextTarget`].
#[must_use]
pub fn default_items_for_target(target: &ContextTarget) -> Vec<MenuItem> {
    match target {
        ContextTarget::Desktop => desktop_menu_items(),
        ContextTarget::File(path) => file_menu_items(path),
        ContextTarget::Directory(_) => directory_menu_items(),
        ContextTarget::Window { .. } => vec![classic_menu_item()],
    }
}

fn classic_menu_item() -> MenuItem {
    MenuItem::Action(MenuAction::new(
        ActionId::OpenClassicMenu,
        "Classic Windows Menu",
        Some("Shift+F10"),
    ))
}

fn desktop_menu_items() -> Vec<MenuItem> {
    vec![
        MenuItem::Action(MenuAction::new(
            ActionId::RefreshDesktop,
            "Refresh",
            Some("F5"),
        )),
        MenuItem::Action(MenuAction::new(
            ActionId::OpenTerminalHere,
            "Open Terminal",
            Some("Ctrl+Shift+T"),
        )),
        MenuItem::Separator,
        MenuItem::Action(MenuAction::new(
            ActionId::DisplaySettings,
            "Display Settings",
            None,
        )),
        MenuItem::Action(MenuAction::new(ActionId::Personalize, "Personalize", None)),
        MenuItem::Separator,
        classic_menu_item(),
    ]
}

fn file_menu_items(path: &Path) -> Vec<MenuItem> {
    let mut items = vec![MenuItem::Action(MenuAction::new(
        ActionId::Open,
        "Open",
        Some("Enter"),
    ))];
    if is_executable_path(path) {
        items.push(MenuItem::Action(MenuAction::new(
            ActionId::RunAsAdmin,
            "Run as Administrator",
            None,
        )));
    }
    items.extend(common_entry_actions());
    items
}

fn directory_menu_items() -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::Action(MenuAction::new(ActionId::Open, "Open", Some("Enter"))),
        MenuItem::Action(MenuAction::new(
            ActionId::OpenInNewTab,
            "Open in New Tab",
            Some("Ctrl+Enter"),
        )),
        MenuItem::Action(MenuAction::new(
            ActionId::OpenTerminalHere,
            "Open Terminal Here",
            None,
        )),
    ];
    items.extend(common_entry_actions());
    items
}

fn common_entry_actions() -> [MenuItem; 7] {
    [
        MenuItem::Separator,
        MenuItem::Action(MenuAction::new(
            ActionId::CopyPath,
            "Copy Path",
            Some("Ctrl+Shift+C"),
        )),
        MenuItem::Action(MenuAction::new(ActionId::Rename, "Rename", Some("F2"))),
        MenuItem::Action(
            MenuAction::new(ActionId::DeleteToTrash, "Move to Trash", Some("Del")).destructive(),
        ),
        MenuItem::Separator,
        MenuItem::Action(MenuAction::new(
            ActionId::ShowProperties,
            "Properties",
            Some("Alt+Enter"),
        )),
        classic_menu_item(),
    ]
}

/// Executes a system context menu action via Win32 Shell APIs, or delegates UI-local actions
/// back to the calling crate.
///
/// # Errors
/// Returns an error if the target is incompatible with the action or if `ShellExecuteW` fails.
pub fn execute_action(action: &ActionId, target: &ContextTarget) -> Result<ActionOutcome> {
    match action {
        ActionId::Open => {
            let path = target_path(target)?;
            shell_execute("open", path.as_os_str(), None, None)?;
            Ok(ActionOutcome::Executed)
        }
        ActionId::RunAsAdmin => {
            let path = target_path(target)?;
            shell_execute("runas", path.as_os_str(), None, None)?;
            Ok(ActionOutcome::Executed)
        }
        ActionId::ShowProperties => {
            let path = target_path(target)?;
            shell_execute("properties", path.as_os_str(), None, None)?;
            Ok(ActionOutcome::Executed)
        }
        ActionId::OpenTerminalHere => {
            let dir = match target {
                ContextTarget::Directory(dir) => dir.clone(),
                ContextTarget::File(file) => file
                    .parent()
                    .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
                ContextTarget::Desktop | ContextTarget::Window { .. } => {
                    dirs::desktop_dir().unwrap_or_else(|| PathBuf::from("."))
                }
            };
            // Prefer Windows Terminal (`wt.exe`), falling back cleanly to `powershell.exe`.
            if shell_execute("open", OsStr::new("wt.exe"), None, Some(dir.as_os_str())).is_err() {
                shell_execute(
                    "open",
                    OsStr::new("powershell.exe"),
                    None,
                    Some(dir.as_os_str()),
                )?;
            }
            Ok(ActionOutcome::Executed)
        }
        ActionId::DisplaySettings => {
            shell_execute("open", OsStr::new("ms-settings:display"), None, None)?;
            Ok(ActionOutcome::Executed)
        }
        ActionId::Personalize => {
            shell_execute(
                "open",
                OsStr::new("ms-settings:personalization"),
                None,
                None,
            )?;
            Ok(ActionOutcome::Executed)
        }
        ActionId::OpenClassicMenu => Ok(ActionOutcome::FallbackToClassicMenu),
        ActionId::OpenInNewTab
        | ActionId::CopyPath
        | ActionId::Rename
        | ActionId::DeleteToTrash
        | ActionId::RefreshDesktop
        | ActionId::Custom(_) => Ok(ActionOutcome::DelegatedToUi(action.clone())),
    }
}

/// Returns `true` if a Win32 window class name corresponds to the Windows desktop surface.
#[must_use]
pub fn is_desktop_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman" | "WorkerW" | "SysListView32" | "SHELLDLL_DefView"
    )
}

/// Non-blocking Win32 low-level mouse hook for intercepting desktop right-clicks.
///
/// Runs on a dedicated background thread and can be toggled to classic Windows passthrough at
/// any instant via [`Self::set_enabled`]. Dropping the guard cleanly stops the hook thread.
pub struct RightClickInterceptor {
    enabled: Arc<AtomicBool>,
    thread_id: u32,
    join_handle: Option<JoinHandle<()>>,
}

struct ActiveHookState {
    enabled: Arc<AtomicBool>,
    sender: mpsc::Sender<RightClickEvent>,
}

static ACTIVE_HOOK: OnceLock<Mutex<Option<ActiveHookState>>> = OnceLock::new();

impl RightClickInterceptor {
    /// Starts the desktop right-click interceptor on a background thread.
    ///
    /// Returns both the RAII guard and a receiver of [`RightClickEvent`]s for the UI thread.
    ///
    /// # Errors
    /// Returns an error if another interceptor is already active or if `SetWindowsHookExW` fails.
    pub fn start(initially_enabled: bool) -> Result<(Self, mpsc::Receiver<RightClickEvent>)> {
        let slot = ACTIVE_HOOK.get_or_init(|| Mutex::new(None));
        let (event_tx, event_rx) = mpsc::channel();
        let enabled = Arc::new(AtomicBool::new(initially_enabled));

        {
            let mut guard = slot
                .lock()
                .map_err(|_| CoreError::InvalidArgument("context menu hook mutex poisoned"))?;
            if guard.is_some() {
                return Err(CoreError::InvalidArgument(
                    "right-click interceptor is already running",
                ));
            }
            *guard = Some(ActiveHookState {
                enabled: Arc::clone(&enabled),
                sender: event_tx,
            });
        }

        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32>>();
        let join_handle = thread::Builder::new()
            .name("rexplorer-context-hook".to_owned())
            .spawn(move || run_mouse_hook_loop(&ready_tx))?;

        let thread_id = match ready_rx.recv() {
            Ok(Ok(tid)) => tid,
            Ok(Err(err)) => {
                clear_active_hook_state();
                let _ = join_handle.join();
                return Err(err);
            }
            Err(_) => {
                clear_active_hook_state();
                let _ = join_handle.join();
                return Err(CoreError::InvalidArgument(
                    "context menu hook thread exited before initialization",
                ));
            }
        };

        Ok((
            Self {
                enabled,
                thread_id,
                join_handle: Some(join_handle),
            },
            event_rx,
        ))
    }

    /// Toggles interception on or off. When disabled (`false`), all right-clicks pass straight
    /// through to the native Windows context menu.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Returns whether right-click interception is currently active.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
}

impl Drop for RightClickInterceptor {
    fn drop(&mut self) {
        self.enabled.store(false, Ordering::Relaxed);
        // SAFETY: Posting `WM_QUIT` to our own hook thread wakes `GetMessageW` cleanly.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
        clear_active_hook_state();
    }
}

fn clear_active_hook_state() {
    if let Some(slot) = ACTIVE_HOOK.get()
        && let Ok(mut guard) = slot.lock()
    {
        *guard = None;
    }
}

fn run_mouse_hook_loop(ready_tx: &mpsc::Sender<Result<u32>>) {
    // SAFETY: `GetCurrentThreadId` is always safe.
    let tid = unsafe { GetCurrentThreadId() };

    // SAFETY: Installs a process-wide low-level mouse hook serviced by this thread's message loop.
    let hook = match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0) }
    {
        Ok(hhook) => hhook,
        Err(err) => {
            let _ = ready_tx.send(Err(CoreError::from_windows(
                "SetWindowsHookExW(WH_MOUSE_LL)",
                &err,
            )));
            return;
        }
    };

    let _ = ready_tx.send(Ok(tid));

    let mut msg = MSG::default();
    // SAFETY: Standard Win32 message loop pumping messages until `WM_QUIT`.
    while unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.as_bool() {
        // SAFETY: `msg` was populated by `GetMessageW`.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            let _ = DispatchMessageW(&raw const msg);
        }
    }

    // SAFETY: `hook` was installed on this thread above and is unhooked exactly once.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
}

unsafe extern "system" fn low_level_mouse_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode == HC_ACTION.cast_signed()
        && wparam.0 == WM_RBUTTONUP as usize
        && let Some(slot) = ACTIVE_HOOK.get()
        && let Ok(guard) = slot.try_lock()
        && let Some(state) = guard.as_ref()
        && state.enabled.load(Ordering::Relaxed)
    {
        // SAFETY: For `WH_MOUSE_LL` with `ncode == HC_ACTION`, `lparam` points to `MSLLHOOKSTRUCT`.
        let info = unsafe { *(lparam.0 as *const MSLLHOOKSTRUCT) };
        let pt: POINT = info.pt;
        // SAFETY: `WindowFromPoint` safely queries the window at screen coordinates `pt`.
        let hwnd: HWND = unsafe { WindowFromPoint(pt) };
        let class_name = read_window_class(hwnd);

        if is_desktop_window_class(&class_name) {
            let event = RightClickEvent {
                x: pt.x,
                y: pt.y,
                hwnd: WindowHandle::from_raw(hwnd.0 as isize),
                class_name,
            };
            if state.sender.send(event).is_ok() {
                // Swallow the desktop right-click so Rexplorer renders its own liquid glass menu.
                return LRESULT(1);
            }
        }
    }

    // SAFETY: Always delegate unhandled events down the Win32 hook chain.
    unsafe { CallNextHookEx(None::<HHOOK>, ncode, wparam, lparam) }
}

fn read_window_class(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    // SAFETY: `buf` is a writable UTF-16 buffer for `GetClassNameW`.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    let slice_len = usize::try_from(len).unwrap_or(0).min(buf.len());
    String::from_utf16_lossy(&buf[..slice_len])
}

fn target_path(target: &ContextTarget) -> Result<&Path> {
    match target {
        ContextTarget::File(path) | ContextTarget::Directory(path) => Ok(path.as_path()),
        ContextTarget::Desktop | ContextTarget::Window { .. } => Err(CoreError::InvalidArgument(
            "context menu action requires a file or directory target",
        )),
    }
}

fn is_executable_path(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "exe" | "bat" | "cmd" | "msi"
        )
    })
}

fn shell_execute(
    verb: &str,
    file: &OsStr,
    params: Option<&OsStr>,
    directory: Option<&OsStr>,
) -> Result<()> {
    let verb_wide = to_wide_null(OsStr::new(verb));
    let file_wide = to_wide_null(file);
    let params_wide = params.map(to_wide_null);
    let dir_wide = directory.map(to_wide_null);

    let params_ptr = params_wide
        .as_ref()
        .map_or(PCWSTR::null(), |buf| PCWSTR(buf.as_ptr()));
    let dir_ptr = dir_wide
        .as_ref()
        .map_or(PCWSTR::null(), |buf| PCWSTR(buf.as_ptr()));

    // SAFETY: All wide buffers remain alive across the synchronous `ShellExecuteW` call.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb_wide.as_ptr()),
            PCWSTR(file_wide.as_ptr()),
            params_ptr,
            dir_ptr,
            SW_SHOWNORMAL,
        )
    };

    if (result.0 as usize) > 32 {
        Ok(())
    } else {
        // SAFETY: `GetLastError` retrieves the failure code after `ShellExecuteW`.
        let code = unsafe { GetLastError() }.0;
        let effective = if code == 0 {
            u32::try_from(result.0 as usize).unwrap_or(1)
        } else {
            code
        };
        Err(CoreError::from_win32_code("ShellExecuteW", effective))
    }
}

fn to_wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_appropriate_items_for_desktop_and_executables() {
        let desktop_items = default_items_for_target(&ContextTarget::Desktop);
        assert!(desktop_items.iter().any(|item| matches!(
            item,
            MenuItem::Action(action) if action.id == ActionId::OpenClassicMenu
        )));

        let exe_items = default_items_for_target(&ContextTarget::File(PathBuf::from("app.exe")));
        assert!(exe_items.iter().any(|item| matches!(
            item,
            MenuItem::Action(action) if action.id == ActionId::RunAsAdmin
        )));

        let txt_items = default_items_for_target(&ContextTarget::File(PathBuf::from("notes.txt")));
        assert!(!txt_items.iter().any(|item| matches!(
            item,
            MenuItem::Action(action) if action.id == ActionId::RunAsAdmin
        )));
    }

    #[test]
    fn recognizes_windows_desktop_classes() {
        assert!(is_desktop_window_class("Progman"));
        assert!(is_desktop_window_class("WorkerW"));
        assert!(is_desktop_window_class("SysListView32"));
        assert!(!is_desktop_window_class("Notepad"));
    }

    #[test]
    fn delegates_ui_actions_and_classic_fallback() {
        let target = ContextTarget::Directory(PathBuf::from(r"C:\Temp"));
        assert_eq!(
            execute_action(&ActionId::OpenClassicMenu, &target).expect("fallback"),
            ActionOutcome::FallbackToClassicMenu
        );
        assert_eq!(
            execute_action(&ActionId::Rename, &target).expect("delegate rename"),
            ActionOutcome::DelegatedToUi(ActionId::Rename)
        );
    }
}
