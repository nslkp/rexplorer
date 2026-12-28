//! Global shortcuts: Alt+Tab for the window switcher, Alt+Space for the quick search, and those of
//! the Windows key that would open parts of `explorer.exe`.
//!
//! Uses a low-level keyboard hook, which Windows removes by itself when the process ends: the
//! original shortcuts then come back.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_A, VK_CONTROL, VK_E, VK_ESCAPE, VK_I, VK_LMENU, VK_LWIN,
    VK_MENU, VK_N, VK_Q, VK_RMENU, VK_RWIN, VK_S, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN,
    LLKHF_UP, MSG, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_APP, WM_QUIT,
};

use crate::desktop::windows::{OWN_KEY, allow_foreground_change, release};
use crate::error::{CoreError, Result};

/// Global shortcut pressed by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// Alt+Tab: open the switcher, or move to the next window.
    NextWindow,
    /// Alt+Shift+Tab.
    PreviousWindow,
    /// Alt was released: go to the selected window.
    ConfirmWindow,
    /// Escape during a switch.
    CancelSwitch,
    /// Alt+Space.
    Search,
    /// The Windows key alone.
    Apps,
    /// Windows+E.
    Files,
    /// Windows+I.
    Settings,
    /// Windows+A.
    Control,
    /// Windows+N.
    Notices,
}

/// Shortcuts to take over from Windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShortcutSet {
    pub switcher: bool,
    pub search: bool,
    /// The Windows key alone, and with E, I, A, N, S or Q.
    pub windows_key: bool,
}

struct Hook {
    shortcuts: ShortcutSet,
    sender: mpsc::Sender<Shortcut>,
}

static HOOK: Mutex<Option<Hook>> = Mutex::new(None);
/// Alt+Tab was pressed and Alt is still down.
static SWITCHING: AtomicBool = AtomicBool::new(false);
/// Space is held after Alt+Space, so key repeats are not new presses.
static SEARCH_HELD: AtomicBool = AtomicBool::new(false);

/// Asks the thread of the hook to press another key, now that the Windows key is down.
const MASK_WINDOWS_KEY: u32 = WM_APP + 1;

/// The Windows key went down and its release was not seen.
static WINDOWS_HELD: AtomicBool = AtomicBool::new(false);
/// Nothing else was pressed since the Windows key went down.
static WINDOWS_ALONE: AtomicBool = AtomicBool::new(false);
/// The menu of Windows must not open when the Windows key goes up.
static WINDOWS_TAKEN: AtomicBool = AtomicBool::new(false);

/// Shortcuts taken over from Windows. Dropping it gives them back.
#[derive(Debug)]
pub struct ShortcutListener {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl ShortcutListener {
    /// Starts listening on a background thread.
    ///
    /// # Errors
    /// Returns an error if a listener already runs or Windows refuses the hook.
    pub fn start(shortcuts: ShortcutSet) -> Result<(Self, mpsc::Receiver<Shortcut>)> {
        let (sender, receiver) = mpsc::channel();
        {
            let mut hook = HOOK
                .lock()
                .map_err(|_| CoreError::InvalidArgument("shortcut hook is poisoned"))?;
            if hook.is_some() {
                return Err(CoreError::InvalidArgument("shortcuts are already in use"));
            }
            *hook = Some(Hook { shortcuts, sender });
        }
        stop_raw_input();
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("rexplorer-shortcuts".to_owned())
            .spawn(move || run_hook(&ready))?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok((
                Self {
                    thread_id,
                    thread: Some(thread),
                },
                receiver,
            )),
            Ok(Err(err)) => {
                clear_hook();
                Err(err)
            }
            Err(_) => {
                clear_hook();
                Err(CoreError::InvalidArgument("shortcut thread stopped"))
            }
        }
    }
}

impl Drop for ShortcutListener {
    fn drop(&mut self) {
        // SAFETY: Ends the message loop of our own thread.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        clear_hook();
    }
}

/// Stops the direct reading of the keyboard that the windowing layer asks for and nothing uses.
/// While a window of ours is active, Windows would not call the hook of the same process.
fn stop_raw_input() {
    // Generic desktop page, keyboard.
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND::default(),
    };
    let size = u32::try_from(size_of::<RAWINPUTDEVICE>()).unwrap_or_default();
    // SAFETY: one valid structure of the announced size, copied by the call.
    if let Err(err) = unsafe { RegisterRawInputDevices(&[keyboard], size) } {
        tracing::debug!(%err, "The keyboard was not read directly");
    }
}

fn clear_hook() {
    if let Ok(mut hook) = HOOK.lock() {
        *hook = None;
    }
    SWITCHING.store(false, Ordering::Relaxed);
    SEARCH_HELD.store(false, Ordering::Relaxed);
}

fn run_hook(ready: &mpsc::Sender<Result<u32>>) {
    // SAFETY: The hook is served by the message loop below and removed before the thread ends.
    unsafe {
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0) {
            Ok(hook) => hook,
            Err(err) => {
                let _ = ready.send(Err(CoreError::from_windows("SetWindowsHookExW", &err)));
                return;
            }
        };
        let _ = ready.send(Ok(GetCurrentThreadId()));
        let mut message = MSG::default();
        while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {
            if message.message == MASK_WINDOWS_KEY {
                allow_foreground_change();
            }
            DispatchMessageW(&raw const message);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        // SAFETY: With `HC_ACTION`, `lparam` points to a `KBDLLHOOKSTRUCT`.
        let key = unsafe { *(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let pressed = !key.flags.contains(LLKHF_UP);
        let alt = key.flags.contains(LLKHF_ALTDOWN);
        let code = u16::try_from(key.vkCode).unwrap_or_default();
        let is_ours = key.dwExtraInfo == OWN_KEY;
        if !is_ours && handle_key(VIRTUAL_KEY(code), pressed, alt) {
            return LRESULT(1);
        }
    }
    // SAFETY: Lets every other key through.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Returns `true` when the key belongs to Rexplorer and must not reach other programs.
fn handle_key(key: VIRTUAL_KEY, pressed: bool, alt: bool) -> bool {
    // Never wait here: a slow hook would delay the keyboard of the whole system.
    let Ok(guard) = HOOK.try_lock() else {
        return false;
    };
    let Some(hook) = guard.as_ref() else {
        return false;
    };
    let send = |shortcut| hook.sender.send(shortcut).is_ok();
    let switching = SWITCHING.load(Ordering::Relaxed);

    if hook.shortcuts.windows_key
        && let Some(taken) = handle_windows_key(key, pressed, &send)
    {
        return taken;
    }
    match key {
        VK_TAB if hook.shortcuts.switcher => {
            // Ctrl+Alt+Tab stays with Windows.
            if pressed && alt && !is_down(VK_CONTROL) {
                let shortcut = if is_down(VK_SHIFT) {
                    Shortcut::PreviousWindow
                } else {
                    Shortcut::NextWindow
                };
                let taken = send(shortcut);
                SWITCHING.store(taken, Ordering::Relaxed);
                return taken;
            }
            switching
        }
        VK_ESCAPE if switching && pressed => {
            SWITCHING.store(false, Ordering::Relaxed);
            send(Shortcut::CancelSwitch);
            allow_foreground_change();
            true
        }
        VK_MENU | VK_LMENU | VK_RMENU if switching && !pressed => {
            SWITCHING.store(false, Ordering::Relaxed);
            // Before Alt goes up, so that the active window does not open its menu bar.
            allow_foreground_change();
            send(Shortcut::ConfirmWindow);
            false
        }
        VK_SPACE if hook.shortcuts.search => {
            if pressed && alt && !is_down(VK_CONTROL) {
                if !SEARCH_HELD.swap(true, Ordering::Relaxed) {
                    allow_foreground_change();
                    send(Shortcut::Search);
                }
                return true;
            }
            !pressed && SEARCH_HELD.swap(false, Ordering::Relaxed)
        }
        _ => false,
    }
}

/// `None` when the Windows key has nothing to do with it.
fn handle_windows_key(
    key: VIRTUAL_KEY,
    pressed: bool,
    send: &impl Fn(Shortcut) -> bool,
) -> Option<bool> {
    if key == VK_LWIN || key == VK_RWIN {
        if pressed {
            // A key held down repeats itself. The release after Windows+L is never seen, and the
            // state, the one before this event, can be late: a new press needs only one of them.
            let was_held = WINDOWS_HELD.swap(true, Ordering::Relaxed);
            if !was_held || !is_down(key) {
                WINDOWS_ALONE.store(true, Ordering::Relaxed);
                WINDOWS_TAKEN.store(false, Ordering::Relaxed);
                // Whatever happens until the release, the menu of Windows stays closed. Pressed
                // from here, the other key would come before this one.
                // SAFETY: Posts a message without pointers to this very thread.
                let _ = unsafe {
                    PostThreadMessageW(GetCurrentThreadId(), MASK_WINDOWS_KEY, WPARAM(0), LPARAM(0))
                };
            }
            return Some(false);
        }
        WINDOWS_HELD.store(false, Ordering::Relaxed);
        let is_alone = WINDOWS_ALONE.swap(false, Ordering::Relaxed);
        if is_alone || WINDOWS_TAKEN.swap(false, Ordering::Relaxed) {
            // Windows opens its menu only if no other key was pressed in between.
            allow_foreground_change();
            release(key);
            if is_alone {
                send(Shortcut::Apps);
            }
            return Some(true);
        }
        return Some(false);
    }
    if !is_down(VK_LWIN) && !is_down(VK_RWIN) {
        return None;
    }
    // The release of a key pressed earlier does not count, nor those that virtual machines send.
    if pressed {
        WINDOWS_ALONE.store(false, Ordering::Relaxed);
    }
    if [VK_CONTROL, VK_MENU, VK_SHIFT].into_iter().any(is_down) {
        return None;
    }
    let shortcut = match key {
        VK_E => Shortcut::Files,
        VK_I => Shortcut::Settings,
        VK_A => Shortcut::Control,
        VK_N => Shortcut::Notices,
        VK_S | VK_Q => Shortcut::Search,
        _ => return None,
    };
    if pressed {
        WINDOWS_TAKEN.store(true, Ordering::Relaxed);
        if !is_down(key) {
            allow_foreground_change();
            send(shortcut);
        }
    }
    Some(true)
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: Reads the state of one key; the sign bit means "down".
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}
