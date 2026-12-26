//! Redirects calls inside `udwm.dll`.
//!
//! Only the destination of existing `call` instructions changes, four bytes each. The functions of
//! Windows stay whole, so ours can still ask them, and taking the hooks out restores every byte.

use std::ffi::c_void;
use std::ops::Range;
use std::slice;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread,
    SuspendThread, THREAD_SUSPEND_RESUME,
};

/// Calls of our functions still running. The DLL can only leave once there are none.
pub static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Longest wait for them, far more than they need.
const LEAVE_LIMIT: Duration = Duration::from_secs(5);
/// `jmp [rip]`, followed by the destination.
const JUMP: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
const JUMP_LEN: usize = 16;

/// A loaded module.
#[derive(Clone, Copy)]
pub struct Module(usize);

impl Module {
    /// # Safety
    /// `module` must stay loaded for as long as the value is used.
    pub unsafe fn new(module: HMODULE) -> Self {
        Self(module.0 as usize)
    }

    /// Address `offset` bytes into the module, provided it lies in its code.
    pub fn code_at(self, offset: u32) -> Option<usize> {
        let address = self.0.checked_add(usize::try_from(offset).ok()?)?;
        self.code()?.contains(&address).then_some(address)
    }

    /// Address `offset` bytes into the module, whether it holds code or data.
    pub fn at(self, offset: u32) -> Option<usize> {
        let size = self.usize_at(self.optional_header()? + 56);
        let offset = usize::try_from(offset).ok()?;
        (offset < size).then(|| self.0 + offset)
    }

    /// Identity of the build: the `GUID` then the age written in its debug directory.
    pub fn build(self) -> Option<[u8; 20]> {
        const CODEVIEW: u32 = 2;

        let directory = self.optional_header()? + 112 + 6 * 8;
        let (start, size) = (self.usize_at(directory), self.usize_at(directory + 4));
        (0..size / 28)
            .map(|index| start + index * 28)
            .filter(|entry| self.u32_at(entry + 12) == CODEVIEW)
            .map(|entry| self.0 + self.usize_at(entry + 20))
            // SAFETY: The debug directory of a loaded module points inside it.
            .find(|&info| unsafe { (info as *const [u8; 4]).read() } == *b"RSDS")
            // SAFETY: Same as above; these bytes follow the mark.
            .map(|info| unsafe { ((info + 4) as *const [u8; 20]).read() })
    }

    /// Addresses of the first section, which holds the code.
    fn code(self) -> Option<Range<usize>> {
        const EXECUTABLE: u32 = 0x2000_0000;

        let optional = self.optional_header()?;
        let section = optional + usize::from(self.u16_at(optional - 4));
        if self.u32_at(section + 36) & EXECUTABLE == 0 {
            return None;
        }
        let start = self.0 + self.usize_at(section + 12);
        Some(start..start + self.usize_at(section + 8))
    }

    fn optional_header(self) -> Option<usize> {
        let pe = self.usize_at(0x3C);
        (self.u32_at(pe) == 0x4550 && self.u16_at(pe + 24) == 0x20B).then_some(pe + 24)
    }

    fn u16_at(self, offset: usize) -> u16 {
        // SAFETY: Only used on the headers of a loaded module.
        unsafe { ((self.0 + offset) as *const u16).read_unaligned() }
    }

    fn u32_at(self, offset: usize) -> u32 {
        // SAFETY: Same as above.
        unsafe { ((self.0 + offset) as *const u32).read_unaligned() }
    }

    fn usize_at(self, offset: usize) -> usize {
        self.u32_at(offset) as usize
    }
}

struct Site {
    /// Where the destination is written, relative to the next instruction.
    at: usize,
    original: i32,
    ours: i32,
}

/// Hooks in place.
pub struct Hooks {
    sites: Vec<Site>,
    jumps: usize,
}

impl Hooks {
    /// Sends every call to the first address of each pair to the second one. Changes nothing when
    /// one of them is never called, or on any error.
    pub fn install(module: Module, pairs: &[(usize, usize)]) -> Option<Self> {
        let code = module.code()?;
        // Our functions are too far for a `call`, which reaches two gigabytes: it goes through a
        // jump placed nearby.
        let jumps = allocate_near(&code)?;
        let hooks = Self {
            sites: Self::prepare(&code, jumps, pairs).unwrap_or_default(),
            jumps,
        };
        let ready = !hooks.sites.is_empty() && write_jumps(jumps, pairs);
        if ready && hooks.write(|site| site.ours) {
            return Some(hooks);
        }
        // Puts back what may have been written before the error.
        if hooks.write(|site| site.original) {
            hooks.free_jumps();
        }
        None
    }

    /// Puts every byte back, then waits until none of our code is running.
    pub fn remove(self) -> Result<(), Self> {
        if !self.write(|site| site.original) {
            return Err(self);
        }
        let start = Instant::now();
        loop {
            // Leaves time to the few instructions around the count.
            thread::sleep(Duration::from_millis(100));
            if RUNNING.load(Ordering::SeqCst) == 0 {
                break;
            }
            if start.elapsed() > LEAVE_LIMIT {
                return Err(self);
            }
        }
        self.free_jumps();
        Ok(())
    }

    fn prepare(code: &Range<usize>, jumps: usize, pairs: &[(usize, usize)]) -> Option<Vec<Site>> {
        let mut sites = Vec::new();
        for (index, &(target, _)) in pairs.iter().enumerate() {
            let calls = calls_to(code, target);
            if calls.is_empty() {
                return None;
            }
            for at in calls {
                let next = at + 4;
                sites.push(Site {
                    at,
                    original: distance(next, target)?,
                    ours: distance(next, jumps + index * JUMP_LEN)?,
                });
            }
        }
        Some(sites)
    }

    /// Writes the chosen destination of each call while the other threads are paused.
    fn write(&self, destination: impl Fn(&Site) -> i32) -> bool {
        let threads = OtherThreads::list();
        // Nothing here may allocate memory: a paused thread could hold the lock of the heap.
        threads.pause();
        let written = self.sites.iter().fold(true, |written, site| {
            // SAFETY: `at` is the operand of a `call` in the code of the module.
            written & unsafe { overwrite(site.at, destination(site)) }
        });
        threads.resume();
        written
    }

    fn free_jumps(&self) {
        // SAFETY: Allocated by `install`, and nothing leads there anymore.
        let _ = unsafe { VirtualFree(self.jumps as *mut c_void, 0, MEM_RELEASE) };
    }
}

/// Finds the instructions `call target` and `jmp target`. Returns the address of their operand.
///
/// An operand that leads exactly to `target` by accident is one chance in four billion per byte.
fn calls_to(code: &Range<usize>, target: usize) -> Vec<usize> {
    // SAFETY: This is the code section of a loaded module, which can always be read.
    let bytes = unsafe { slice::from_raw_parts(code.start as *const u8, code.len()) };
    bytes
        .windows(5)
        .enumerate()
        .filter(|(index, window)| {
            let operand = i32::from_le_bytes([window[1], window[2], window[3], window[4]]);
            matches!(window[0], 0xE8 | 0xE9)
                && distance(code.start + index + 5, target) == Some(operand)
        })
        .map(|(index, _)| code.start + index + 1)
        .collect()
}

fn distance(from: usize, to: usize) -> Option<i32> {
    i32::try_from(to.cast_signed().checked_sub(from.cast_signed())?).ok()
}

/// Reserves a page that every instruction of `code` can reach.
fn allocate_near(code: &Range<usize>) -> Option<usize> {
    const STEP: usize = 64 * 1024;
    const REACH: usize = 0x7000_0000;

    let start = code.start & !(STEP - 1);
    (1..REACH / STEP)
        .map_while(|step| start.checked_sub(step * STEP))
        .find(|&address| {
            // SAFETY: Fails without any effect when the address is taken.
            let page = unsafe {
                VirtualAlloc(
                    Some(address as *const c_void),
                    4096,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            !page.is_null()
        })
}

fn write_jumps(page: usize, pairs: &[(usize, usize)]) -> bool {
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: The page is ours, writable, and larger than the few jumps.
    unsafe {
        for (index, &(_, ours)) in pairs.iter().enumerate() {
            let jump = page + index * JUMP_LEN;
            (jump as *mut [u8; 6]).write(JUMP);
            ((jump + JUMP.len()) as *mut usize).write_unaligned(ours);
        }
        VirtualProtect(page as *const c_void, 4096, PAGE_EXECUTE_READ, &raw mut old).is_ok()
            && FlushInstructionCache(GetCurrentProcess(), Some(page as *const c_void), 4096).is_ok()
    }
}

/// # Safety
/// `at` must be the operand of a `call` instruction in a loaded module.
unsafe fn overwrite(at: usize, value: i32) -> bool {
    let place = at as *const c_void;
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: The caller vouches for `at`; its protection is put back right after.
    unsafe {
        if VirtualProtect(place, 4, PAGE_EXECUTE_READWRITE, &raw mut old).is_err() {
            return false;
        }
        (at as *mut i32).write_unaligned(value);
        let mut ignored = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect(place, 4, old, &raw mut ignored);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(place), 4);
    }
    true
}

/// Every thread of the process but this one.
struct OtherThreads(Vec<HANDLE>);

impl OtherThreads {
    fn list() -> Self {
        let mut threads = Vec::new();
        // SAFETY: `entry` is a sized out-structure, and every handle is closed on drop.
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
                return Self(threads);
            };
            let (process, own) = (GetCurrentProcessId(), GetCurrentThreadId());
            let mut entry = THREADENTRY32 {
                dwSize: 28,
                ..THREADENTRY32::default()
            };
            let mut found = Thread32First(snapshot, &raw mut entry);
            while found.is_ok() {
                if entry.th32OwnerProcessID == process
                    && entry.th32ThreadID != own
                    && let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
                {
                    threads.push(thread);
                }
                found = Thread32Next(snapshot, &raw mut entry);
            }
            let _ = CloseHandle(snapshot);
        }
        Self(threads)
    }

    fn pause(&self) {
        for &thread in &self.0 {
            // SAFETY: The handle is open with the right to suspend.
            unsafe { SuspendThread(thread) };
        }
    }

    fn resume(&self) {
        for &thread in &self.0 {
            // SAFETY: Same as above. A thread that was not paused is left alone.
            unsafe { ResumeThread(thread) };
        }
    }
}

impl Drop for OtherThreads {
    fn drop(&mut self) {
        for &thread in &self.0 {
            // SAFETY: Owned, closed once.
            let _ = unsafe { CloseHandle(thread) };
        }
    }
}
