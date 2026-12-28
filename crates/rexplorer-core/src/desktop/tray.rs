//! Icons that applications put next to the clock.
//!
//! Applications send them to the window of class `Shell_TrayWnd`, normally the task bar. Ours
//! stands in front of it, reads what goes by, and passes everything on to `explorer.exe`.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc;
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_GUID, NIF_ICON, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_SELECT, NIS_HIDDEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos,
    GetMessageW, GetWindowThreadProcessId, HICON, HWND_BOTTOM, HWND_BROADCAST, HWND_TOPMOST,
    IsWindow, MSG, PostMessageW, RegisterClassW, RegisterWindowMessageW, SMTO_ABORTIFHUNG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW, SendNotifyMessageW, SetTimer,
    SetWindowPos, WINDOW_EX_STYLE, WM_COMMAND, WM_CONTEXTMENU, WM_COPYDATA, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_USER, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::desktop::apps::{self, IconImage};
use crate::desktop::engine;
use crate::error::{CoreError, Result};

/// What tells an icon from the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayKey {
    Named([u8; 16]),
    /// Window of the application, and its own number for the icon.
    Numbered(u32, u32),
}

/// Icon of an application that runs in the background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayIcon {
    pub key: TrayKey,
    pub tip: String,
    pub image: Option<Arc<IconImage>>,
    window: u32,
    id: u32,
    callback: u32,
    version: u32,
    is_hidden: bool,
}

/// Click on an icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClick {
    Left,
    Double,
    Right,
}

/// Follows the icons on a thread of its own, that stops with the receiver.
///
/// # Errors
/// Returns an error if the thread cannot start.
pub fn follow() -> Result<mpsc::Receiver<Vec<TrayIcon>>> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("rexplorer-tray".to_owned())
        .spawn(move || {
            if let Err(err) = run(sender) {
                tracing::error!(%err, "The icons next to the clock are unavailable");
            }
        })?;
    Ok(receiver)
}

/// Passes a click on to the application behind `icon`.
pub fn click(icon: &TrayIcon, click: TrayClick) {
    let window = handle(icon.window);
    let mut place = POINT::default();
    let mut process = 0;
    // SAFETY: both are valid places for the results. A window that is gone is ignored.
    unsafe {
        let _ = GetCursorPos(&raw mut place);
        GetWindowThreadProcessId(window, Some(&raw mut process));
        // Its menu closes on a click elsewhere only if it may come forward.
        let _ = AllowSetForegroundWindow(process);
    }
    let is_modern = icon.version >= 3;
    let messages: &[u32] = match click {
        TrayClick::Left if is_modern => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
        TrayClick::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
        TrayClick::Double => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        TrayClick::Right if is_modern => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
        TrayClick::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
    };
    for &message in messages {
        let (first, second) = arguments(icon, message, place);
        // SAFETY: only numbers, for a window of another program.
        let _ = unsafe { SendNotifyMessageW(window, icon.callback, first, second) };
    }
}

/// Since version 4, the position comes first and the number of the icon goes with the message.
fn arguments(icon: &TrayIcon, message: u32, place: POINT) -> (WPARAM, LPARAM) {
    let pack = |low: u32, high: u32| (low & 0xFFFF) | (high << 16);
    if icon.version >= 4 {
        let place = pack(place.x.cast_unsigned(), place.y.cast_unsigned());
        (
            WPARAM(place as usize),
            LPARAM((pack(message, icon.id) as usize).cast_signed()),
        )
    } else {
        (
            WPARAM(icon.id as usize),
            LPARAM((message as usize).cast_signed()),
        )
    }
}

fn handle(raw: u32) -> HWND {
    // Handles are 32 bits wide between programs, and keep their sign.
    HWND(std::ptr::with_exposed_provenance_mut(
        (raw.cast_signed() as isize).cast_unsigned(),
    ))
}

struct Tray {
    icons: Vec<TrayIcon>,
    sender: mpsc::Sender<Vec<TrayIcon>>,
}

impl Tray {
    fn apply(&mut self, order: &Order) {
        let place = self.icons.iter().position(|icon| icon.key == order.key);
        match (order.message, place) {
            (message, Some(place)) if message == NIM_DELETE.0 => {
                self.icons.remove(place);
            }
            (message, place) if message == NIM_ADD.0 || message == NIM_MODIFY.0 => {
                let index = place.unwrap_or_else(|| {
                    self.icons.push(TrayIcon {
                        key: order.key,
                        tip: String::new(),
                        image: None,
                        window: order.window,
                        id: order.id,
                        callback: 0,
                        version: 0,
                        is_hidden: false,
                    });
                    self.icons.len() - 1
                });
                order.update(&mut self.icons[index]);
            }
            (message, Some(place)) if message == NIM_SETVERSION.0 => {
                self.icons[place].version = order.version;
                return;
            }
            _ => return,
        }
        self.tell();
    }

    /// Forgets the icons of programs that ended without removing them.
    fn sweep(&mut self) {
        let before = self.icons.len();
        self.icons
            // SAFETY: only asks whether the window exists.
            .retain(|icon| unsafe { IsWindow(Some(handle(icon.window))) }.as_bool());
        if self.icons.len() != before {
            self.tell();
        }
    }

    fn tell(&self) {
        let shown = self
            .icons
            .iter()
            .filter(|icon| !icon.is_hidden && icon.image.is_some())
            .cloned()
            .collect();
        let _ = self.sender.send(shown);
    }
}

/// `Shell_NotifyIcon` as it travels to the task bar.
struct Order {
    message: u32,
    key: TrayKey,
    window: u32,
    id: u32,
    flags: u32,
    callback: u32,
    icon: u32,
    tip: String,
    state: u32,
    state_mask: u32,
    version: u32,
}

impl Order {
    const SIGNATURE: u32 = 0x3475_3423;
    /// Icons that the bar of Rexplorer already has: volume, battery and network. Their names only
    /// differ by the first byte.
    const OWN: ([u8; 3], [u8; 15]) = (
        [0x73, 0x74, 0x75],
        [
            0xAE, 0x20, 0x78, 0xE3, 0x23, 0x29, 0x42, 0x82, 0xC1, 0xE4, 0x1C, 0xB6, 0x7D, 0x5B,
            0x9C,
        ],
    );

    /// Numbers are 32 bits wide whatever the program, and older ones send a shorter end.
    fn read(raw: &[u8]) -> Option<Self> {
        const TIP: usize = 32;
        const TIP_LENGTH: usize = 128;
        const STATE: usize = TIP + 2 * TIP_LENGTH;
        const VERSION: usize = STATE + 8 + 2 * 256;
        const NAME: usize = VERSION + 4 + 2 * 64 + 4;
        let number = |at: usize| {
            raw.get(at..at + 4)
                .and_then(|bytes| bytes.try_into().ok())
                .map(u32::from_le_bytes)
        };
        if number(0)? != Self::SIGNATURE {
            return None;
        }
        let flags = number(20)?;
        let (window, id) = (number(12)?, number(16)?);
        let name: Option<[u8; 16]> = raw
            .get(NAME..NAME + 16)
            .and_then(|bytes| bytes.try_into().ok())
            .filter(|_| flags & NIF_GUID.0 != 0);
        let key = name.map_or(TrayKey::Numbered(window, id), TrayKey::Named);
        if name.is_some_and(|name| Self::OWN.0.contains(&name[0]) && name[1..] == Self::OWN.1) {
            return None;
        }
        let tip: Vec<u16> = raw
            .get(TIP..STATE)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .take_while(|&unit| unit != 0)
            .collect();
        Some(Self {
            message: number(4)?,
            key,
            window,
            id,
            flags,
            callback: number(24)?,
            icon: number(28)?,
            tip: String::from_utf16_lossy(&tip),
            state: number(STATE).unwrap_or_default(),
            state_mask: number(STATE + 4).unwrap_or_default(),
            version: number(VERSION).unwrap_or_default(),
        })
    }

    fn update(&self, icon: &mut TrayIcon) {
        icon.window = self.window;
        icon.id = self.id;
        if self.flags & NIF_MESSAGE.0 != 0 {
            icon.callback = self.callback;
        }
        if self.flags & NIF_TIP.0 != 0 {
            icon.tip.clone_from(&self.tip);
        }
        if self.flags & NIF_ICON.0 != 0 {
            icon.image = apps::icon_pixels(HICON(handle(self.icon).0)).map(Arc::new);
        }
        if self.flags & NIF_STATE.0 != 0 && self.state_mask & NIS_HIDDEN.0 != 0 {
            icon.is_hidden = self.state & NIS_HIDDEN.0 != 0;
        }
    }
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

fn run(sender: mpsc::Sender<Vec<TrayIcon>>) -> Result<()> {
    let failed = |err| CoreError::from_windows("tray window", &err);
    TRAY.with(|tray| {
        *tray.borrow_mut() = Some(Tray {
            icons: Vec::new(),
            sender,
        });
    });
    // SAFETY: the window belongs to this thread, that serves it in the loop below.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(failed)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: w!("Shell_TrayWnd"),
            ..WNDCLASSW::default()
        });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0),
            w!("Shell_TrayWnd"),
            // The title tells it from the real one.
            w!("Rexplorer"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(failed)?;
        stay_first(window);
        WINDOW.store(
            window.0.expose_provenance().cast_signed(),
            Ordering::Release,
        );
        SetTimer(Some(window), 1, 500, None);
        // Applications send their icons again when a task bar appears.
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = SendNotifyMessageW(HWND_BROADCAST, created, WPARAM(0), LPARAM(0));
        let mut message = MSG::default();
        while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&raw const message);
        }
    }
    Ok(())
}

/// Our window, for [`step_aside`].
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Lets `work` find the task bar of `explorer.exe` instead of our window.
pub(super) fn step_aside<T>(work: impl FnOnce() -> T) -> T {
    let window = HWND(std::ptr::with_exposed_provenance_mut(
        WINDOW.load(Ordering::Acquire).cast_unsigned(),
    ));
    if window.is_invalid() {
        return work();
    }
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: only reorders our own window, that is never shown.
    let _ = unsafe { SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, flags) };
    let result = work();
    stay_first(window);
    result
}

/// Applications take the first window of this class, from the front to the back.
fn stay_first(window: HWND) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: only reorders our own window, that is never shown.
    let _ = unsafe { SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => {
            stay_first(window);
            with_tray(Tray::sweep);
            LRESULT(0)
        }
        WM_COPYDATA => {
            // SAFETY: with this message, Windows gives a copy of the data for its duration.
            let order = unsafe {
                (lparam.0 as *const COPYDATASTRUCT)
                    .as_ref()
                    .filter(|data| data.dwData == 1 && !data.lpData.is_null())
                    .and_then(|data| {
                        Order::read(std::slice::from_raw_parts(
                            data.lpData.cast::<u8>(),
                            data.cbData as usize,
                        ))
                    })
            };
            // The order may come while an earlier one waits for `explorer.exe` below.
            if let Some(order) = &order {
                with_tray(|tray| tray.apply(order));
            }
            pass_on(message, wparam, lparam)
        }
        WM_COMMAND | WM_USER.. => {
            if let Some(bar) = engine::task_bar() {
                // SAFETY: only numbers, for a window of another program.
                let _ = unsafe { PostMessageW(Some(bar), message, wparam, lparam) };
            }
            LRESULT(0)
        }
        // SAFETY: everything else is handled as for any window.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn with_tray(work: impl FnOnce(&mut Tray)) {
    TRAY.with(|tray| {
        if let Ok(mut tray) = tray.try_borrow_mut()
            && let Some(tray) = tray.as_mut()
        {
            work(tray);
        }
    });
}

/// Gives the message to the real task bar, and its answer back.
fn pass_on(message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(bar) = engine::task_bar() else {
        // Rexplorer has the icon: that is a success for the application.
        return LRESULT(1);
    };
    let mut answer = 0;
    // SAFETY: the data is still valid here, and Windows copies it for the other program.
    unsafe {
        SendMessageTimeoutW(
            bar,
            message,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            2000,
            Some(&raw mut answer),
        )
    };
    LRESULT(answer.cast_signed())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(message: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut raw = vec![0u8; 976];
        let mut put = |at: usize, value: u32| raw[at..at + 4].copy_from_slice(&value.to_le_bytes());
        put(0, Order::SIGNATURE);
        put(4, message);
        put(12, 0xFFFF_1234);
        put(16, 7);
        put(20, flags);
        put(24, 0x8001);
        put(808, 4);
        for (index, unit) in tip.encode_utf16().enumerate() {
            raw[32 + 2 * index..34 + 2 * index].copy_from_slice(&unit.to_le_bytes());
        }
        raw
    }

    #[test]
    fn follows_the_life_of_an_icon() {
        let (sender, receiver) = mpsc::channel();
        let mut tray = Tray {
            icons: Vec::new(),
            sender,
        };
        let all = NIF_MESSAGE.0 | NIF_TIP.0;
        tray.apply(&Order::read(&order(NIM_ADD.0, all, "Éclair")).unwrap());
        assert_eq!(tray.icons[0].tip, "Éclair");
        assert_eq!(tray.icons[0].callback, 0x8001);
        // Changes only what it announces.
        tray.apply(&Order::read(&order(NIM_MODIFY.0, NIF_MESSAGE.0, "no")).unwrap());
        assert_eq!(tray.icons[0].tip, "Éclair");
        tray.apply(&Order::read(&order(NIM_SETVERSION.0, 0, "")).unwrap());
        assert_eq!(tray.icons[0].version, 4);
        tray.apply(&Order::read(&order(NIM_DELETE.0, 0, "")).unwrap());
        assert_eq!(tray.icons, []);
        // Without a picture there is nothing to show.
        assert!(receiver.try_iter().all(|icons| icons.is_empty()));
    }

    #[test]
    fn refuses_what_is_not_an_icon() {
        assert!(Order::read(&[]).is_none());
        assert!(Order::read(&[0; 976]).is_none());
    }

    #[test]
    fn clicks_follow_the_version_of_the_icon() {
        let raw = order(NIM_ADD.0, NIF_MESSAGE.0, "");
        let (sender, _receiver) = mpsc::channel();
        let mut tray = Tray {
            icons: Vec::new(),
            sender,
        };
        tray.apply(&Order::read(&raw).unwrap());
        let icon = &mut tray.icons[0];
        let place = POINT { x: 10, y: -2 };
        let (first, second) = arguments(icon, WM_LBUTTONUP, place);
        assert_eq!((first.0, second.0), (7, 0x202));
        icon.version = 4;
        let (first, second) = arguments(icon, WM_LBUTTONUP, place);
        assert_eq!(first.0, 0xFFFE_000A);
        assert_eq!(second.0, (7 << 16) | 0x202);
    }
}
