//! Finds the threads that show a page, and visits each page regularly on its own thread.
//!
//! The host of `LogonUI.exe` offers none of the usual ways to have a page do some work. A window of
//! ours, never shown, lives on the thread of the page instead: its timer makes the visits.

use std::cell::RefCell;
use std::io::Write as _;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::StationsAndDesktops::{GetThreadDesktop, SetThreadDesktop};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, EnumThreadWindows,
    HWND_MESSAGE, RegisterClassW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_NULL, WM_TIMER, WNDCLASSW,
};
use windows::core::{BOOL, Error, PCWSTR, Result, w};

use crate::look::{self, Painter};
use crate::xaml::Element;

/// Pause between two visits: what is new shows the look of Windows until then.
const VISIT_MS: u32 = 100;
/// Pauses between two searches for threads, before and after a page is found.
const EAGER: Duration = Duration::from_millis(100);
const CALM: Duration = Duration::from_secs(1);
const LEAVE_LIMIT_MS: u32 = 4000;
const HOOK_LIMIT_MS: u32 = 500;

const CLASS: PCWSTR = w!("RexplorerVisitor");
/// Asks our window to give the page back and to go. It answers 1.
const WM_LEAVE: u32 = WM_APP;

static STOP: AtomicBool = AtomicBool::new(false);
static WORKING: AtomicBool = AtomicBool::new(false);
static TROUBLE: AtomicU32 = AtomicU32::new(0);
/// Threads that show a page, with the window that visits it.
static PAGES: Mutex<Vec<(u32, isize)>> = Mutex::new(Vec::new());
/// Threads met by [`hello`] that show none, with the reason.
static OTHERS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());
static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);

thread_local! {
    /// Never dropped: the page is already gone when its thread ends.
    static PAINTER: ManuallyDrop<RefCell<Painter>> = ManuallyDrop::default();
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn trouble() -> u32 {
    TROUBLE.load(Ordering::SeqCst)
}

fn note(err: &Error) {
    TROUBLE.store(err.code().0.cast_unsigned(), Ordering::SeqCst);
}

fn write(step: &str, text: &str) {
    if let Some(journal) = lock(&JOURNAL).as_mut() {
        journal.write(step, text);
    }
}

/// Looks for pages from a thread of ours, until the end.
pub fn start() {
    STOP.store(false, Ordering::SeqCst);
    lock(&JOURNAL).get_or_insert_with(Journal::new);
    if WORKING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(|| {
        while !STOP.load(Ordering::SeqCst) {
            search();
            let found = !lock(&PAGES).is_empty();
            thread::sleep(if found { CALM } else { EAGER });
        }
        WORKING.store(false, Ordering::SeqCst);
    });
}

/// Gives the pages back. Returns whether it is done.
pub fn stop() -> bool {
    STOP.store(true, Ordering::SeqCst);
    let pages = std::mem::take(&mut *lock(&PAGES));
    pages.into_iter().fold(true, |done, (_, window)| {
        let mut answer = 0;
        // SAFETY: The place for the answer outlives the call.
        let sent = unsafe {
            SendMessageTimeoutW(
                HWND(window as *mut _),
                WM_LEAVE,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                LEAVE_LIMIT_MS,
                Some(&raw mut answer),
            )
        };
        done && sent.0 != 0 && answer == 1
    })
}

/// Settles on the threads that show a page.
fn search() {
    // SAFETY: The module is only looked for.
    if unsafe { GetModuleHandleW(w!("Windows.UI.Xaml.dll")) }.is_err() {
        write("page", "library not loaded yet");
        return;
    }
    for (thread, window) in threads_with_windows() {
        let settled = || lock(&PAGES).iter().any(|(other, _)| *other == thread);
        if settled() {
            continue;
        }
        let met = meet(thread, window);
        let text = if settled() {
            "shows a page".to_owned()
        } else if let Err(err) = met {
            format!("out of reach {:#x}", err.code().0)
        } else {
            let mut others = lock(&OTHERS);
            let known = others.iter().position(|(other, _)| *other == thread);
            known.map_or_else(|| "silent".to_owned(), |index| others.swap_remove(index).1)
        };
        write(&format!("thread {thread}"), &text);
    }
}

/// Threads of this process that own a window, with one of these windows.
fn threads_with_windows() -> Vec<(u32, HWND)> {
    unsafe extern "system" fn first(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: The address is the one given below, during the call.
        unsafe { *(found.0 as *mut HWND) = window };
        BOOL(0)
    }

    let mut threads = Vec::new();
    // SAFETY: The handle is closed, and the entry has the size it announces.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return threads;
        };
        let mut entry = THREADENTRY32 {
            dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or_default(),
            ..Default::default()
        };
        let own = GetCurrentProcessId();
        let mut more = Thread32First(snapshot, &raw mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == own {
                let mut window = HWND::default();
                let place = LPARAM((&raw mut window) as isize);
                let _ = EnumThreadWindows(entry.th32ThreadID, Some(first), place);
                if !window.is_invalid() {
                    threads.push((entry.th32ThreadID, window));
                }
            }
            more = Thread32Next(snapshot, &raw mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    threads
}

/// Has `thread` call [`hello`].
fn meet(thread: u32, window: HWND) -> Result<()> {
    // SAFETY: The function stays loaded with this DLL, and only sees messages of our own process.
    unsafe {
        // Only threads of one desktop can meet, and the sign-in screen has its own.
        SetThreadDesktop(GetThreadDesktop(thread)?)?;
        let hook = SetWindowsHookExW(WH_CALLWNDPROC, Some(hello), None, thread)?;
        let _ = SendMessageTimeoutW(
            window,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            HOOK_LIMIT_MS,
            None,
        );
        UnhookWindowsHookEx(hook)
    }
}

unsafe extern "system" fn hello(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    thread_local!(static INSIDE: RefCell<bool> = const { RefCell::new(false) });
    // Looking around sends messages too.
    if code >= 0 && !INSIDE.replace(true) {
        // SAFETY: Nothing to respect.
        let thread = unsafe { GetCurrentThreadId() };
        let known = lock(&PAGES).iter().any(|(other, _)| *other == thread)
            || lock(&OTHERS).iter().any(|(other, _)| *other == thread);
        if !known && !STOP.load(Ordering::SeqCst) {
            let settled = Element::root().and_then(|_| {
                settle().map_err(|err| format!("no room for us {:#x}", err.code().0))
            });
            match settled {
                Ok(window) => lock(&PAGES).push((thread, window.0 as isize)),
                Err(reason) => lock(&OTHERS).push((thread, reason)),
            }
        }
        INSIDE.set(false);
    }
    // SAFETY: Passed on as received.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Makes our window on this thread. Windows never shows this kind of window.
fn settle() -> Result<HWND> {
    let own = crate::own_module().map(|module| HINSTANCE(module.0));
    let class = WNDCLASSW {
        lpfnWndProc: Some(answer),
        hInstance: own.unwrap_or_default(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // SAFETY: The function stays loaded with this DLL. The class may exist already.
    unsafe {
        RegisterClassW(&raw const class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            own,
            None,
        )?;
        if SetTimer(Some(window), 1, VISIT_MS, None) == 0 {
            let err = Error::from_thread();
            let _ = DestroyWindow(window);
            return Err(err);
        }
        Ok(window)
    }
}

unsafe extern "system" fn answer(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => {
            if !STOP.load(Ordering::SeqCst) {
                visit();
            }
            LRESULT(0)
        }
        WM_LEAVE => {
            PAINTER.with(|painter| {
                // A visit in progress on this very thread cannot be interrupted.
                let Ok(mut painter) = painter.try_borrow_mut() else {
                    return LRESULT(0);
                };
                if let Err(err) = painter.restore() {
                    note(&err);
                }
                // SAFETY: Our own window, on its own thread. Its timer goes with it.
                let _ = unsafe { DestroyWindow(window) };
                LRESULT(1)
            })
        }
        // SAFETY: Passed on as received.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// On the thread of the page.
fn visit() {
    // SAFETY: Nothing to respect.
    let title = format!("page of {}", unsafe { GetCurrentThreadId() });
    let (root, way) = match Element::root() {
        Ok(found) => found,
        Err(reasons) => return write(&title, &reasons),
    };
    write(&title, &format!("found by {way}"));
    PAINTER.with(|painter| {
        // Changing the page can bring the timer back before the end.
        let Ok(mut painter) = painter.try_borrow_mut() else {
            return;
        };
        painter.visit(&root, &mut |name, err| {
            note(err);
            write(name, &format!("REFUSED {:#x}", err.code().0));
        });
    });
    if let Some(journal) = lock(&JOURNAL).as_mut() {
        journal.describe(&root);
    }
}

/// Written next to the DLL when an administrator has made `logon-page.txt` or `lock-page.txt` there: what was found,
/// with the types and names of the elements, never what they show.
struct Journal {
    start: Instant,
    file: Option<PathBuf>,
    last: Vec<(String, String)>,
    described: Vec<String>,
}

impl Journal {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            file: report(),
            last: Vec::new(),
            described: Vec::new(),
        }
    }

    /// Says the same thing only once.
    fn write(&mut self, step: &str, text: &str) {
        let Some(file) = &self.file else { return };
        if self.last.iter().any(|(s, t)| s == step && t == text) {
            return;
        }
        self.last.retain(|(other, _)| other != step);
        self.last.push((step.to_owned(), text.to_owned()));
        let time = self.start.elapsed().as_millis();
        append(
            file,
            &format!("# {} {time} ms {step}: {text}\n", std::process::id()),
        );
    }

    /// Writes the structure of the page each time it is a new one, up to a limit.
    fn describe(&mut self, root: &Element) {
        const LIMIT: usize = 12;
        let Some(file) = &self.file else { return };
        if self.described.len() >= LIMIT {
            return;
        }
        let text = look::describe(root);
        if !self.described.contains(&text) {
            append(file, &format!("{text}\n"));
            self.described.push(text);
        }
    }
}

fn append(path: &Path, text: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = file.write_all(text.as_bytes());
    }
}

fn in_lock_screen() -> bool {
    std::env::current_exe()
        .is_ok_and(|path| path.file_name().is_some_and(|name| name == "LockApp.exe"))
}

fn report() -> Option<PathBuf> {
    let mut path = [0; 1024];
    // SAFETY: The module is the one that holds this function.
    let length = unsafe { GetModuleFileNameW(crate::own_module(), &mut path) } as usize;
    let file = PathBuf::from(String::from_utf16(path.get(..length)?).ok()?).with_file_name(
        if in_lock_screen() {
            "lock-page.txt"
        } else {
            "logon-page.txt"
        },
    );
    file.exists().then_some(file)
}
