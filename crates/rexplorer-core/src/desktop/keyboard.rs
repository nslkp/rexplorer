//! Global shortcuts: Alt+Tab for the window switcher and Alt+Space for the quick search.
//!
//! Uses a low-level keyboard hook, which Windows removes by itself when the process ends: the
//! original shortcuts then come back.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LMENU, VK_MENU, VK_RMENU, VK_SHIFT,
    VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN,
    LLKHF_UP, MSG, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_QUIT,
};

use crate::desktop::windows::allow_foreground_change;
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
}

/// Shortcuts to take over from Windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShortcutSet {
    pub switcher: bool,
    pub search: bool,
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
        if handle_key(VIRTUAL_KEY(code), pressed, alt) {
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

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: Reads the state of one key; the sign bit means "down".
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}
