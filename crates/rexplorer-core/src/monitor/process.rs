//! Processes: reading the list of Windows, naming them, ending and suspending them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, NTSTATUS,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, IsProcessCritical, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};
use windows::core::{BOOL, HSTRING, Owned, PWSTR};

use crate::error::{CoreError, Result};
use crate::monitor::Load;

/// Tells processes apart: Windows gives the number of an ended one to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcessKey {
    pub pid: u32,
    /// Start of the process, as Windows counts it.
    pub created: i64,
}

#[derive(Debug, Clone)]
pub struct Process {
    pub key: ProcessKey,
    pub identity: Arc<Identity>,
    /// Share of the whole processor.
    pub cpu: Load,
    /// Bytes of memory that only this process uses.
    pub memory: u64,
    /// Bytes read and written per second, network included.
    pub disk: u64,
    pub gpu: Load,
    pub is_suspended: bool,
}

/// What does not change while a process runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// Name of the program, such as `notepad.exe`.
    pub name: String,
    /// Unknown for the most protected processes.
    pub path: Option<PathBuf>,
}

impl Identity {
    pub(super) fn new(pid: u32, name: &str) -> Self {
        Self {
            name: name.to_owned(),
            path: path_of(pid),
        }
    }
}

/// `SYSTEM_PROCESS_INFORMATION`, whose public definition hides most of the fields.
#[repr(C)]
struct Entry {
    next: u32,
    threads: u32,
    private_working_set: i64,
    _hard_faults: u32,
    _threads_peak: u32,
    _cycles: u64,
    created: i64,
    user_time: i64,
    kernel_time: i64,
    /// In bytes.
    name_length: u16,
    _name_room: u16,
    name: *const u16,
    _priority: i32,
    pid: usize,
    _parent: usize,
    _handles: u32,
    _session: u32,
    /// Unique key, then ten sizes of memory.
    _sizes: [usize; 13],
    _operations: [i64; 3],
    read: i64,
    written: i64,
    _other: i64,
}

/// `SYSTEM_THREAD_INFORMATION`
#[repr(C)]
struct Thread {
    _times: [i64; 3],
    _wait_time: u32,
    _start: usize,
    _id: [usize; 2],
    _priorities: [i32; 2],
    _switches: u32,
    state: u32,
    wait_reason: u32,
}

// The offsets that Windows uses.
const _: () = assert!(size_of::<Entry>() == 256 && size_of::<Thread>() == 80);

/// One process of the list.
pub(super) struct Raw {
    pub key: ProcessKey,
    pub name: String,
    /// Processor time, in tenths of a microsecond.
    pub time: u64,
    pub transferred: u64,
    memory: u64,
    is_suspended: bool,
}

impl Raw {
    pub fn into_process(self, identity: Arc<Identity>, cpu: Load, disk: u64, gpu: Load) -> Process {
        Process {
            key: self.key,
            identity,
            cpu,
            memory: self.memory,
            disk,
            gpu,
            is_suspended: self.is_suspended,
        }
    }
}

/// Reads the answer of Windows, each process followed by its threads.
pub(super) fn parse(buffer: &[u64]) -> Vec<Raw> {
    let size = size_of_val(buffer);
    let start = buffer.as_ptr().cast::<u8>();
    let mut processes = Vec::with_capacity(400);
    let mut at = 0;
    while at + size_of::<Entry>() <= size {
        // SAFETY: the entry lies within the buffer, and any bytes make valid numbers.
        let entry = unsafe { start.add(at).cast::<Entry>().read_unaligned() };
        // The idle time of the processor also has an entry, with the number 0.
        if let Some(pid) = u32::try_from(entry.pid).ok().filter(|pid| *pid != 0) {
            let first = at + size_of::<Entry>();
            let count = usize::try_from(entry.threads).unwrap_or_default();
            let fits = first + count * size_of::<Thread>() <= size;
            let is_suspended = count > 0
                && fits
                && (0..count).all(|index| {
                    // SAFETY: checked just above.
                    let thread = unsafe {
                        start
                            .add(first + index * size_of::<Thread>())
                            .cast::<Thread>()
                            .read_unaligned()
                    };
                    is_suspended(&thread)
                });
            let sum = |a: i64, b: i64| a.wrapping_add(b).max(0).cast_unsigned();
            processes.push(Raw {
                key: ProcessKey {
                    pid,
                    created: entry.created,
                },
                name: name_of(&entry, buffer),
                time: sum(entry.user_time, entry.kernel_time),
                transferred: sum(entry.read, entry.written),
                memory: entry.private_working_set.max(0).cast_unsigned(),
                is_suspended,
            });
        }
        if entry.next == 0 {
            break;
        }
        at += usize::try_from(entry.next).unwrap_or(size);
    }
    processes
}

const fn is_suspended(thread: &Thread) -> bool {
    const WAITING: u32 = 5;
    const SUSPENDED: u32 = 5;
    thread.state == WAITING && thread.wait_reason == SUSPENDED
}

fn name_of(entry: &Entry, buffer: &[u64]) -> String {
    let length = usize::from(entry.name_length) / 2;
    let range = buffer.as_ptr_range();
    let (from, to) = (entry.name.addr(), entry.name.addr() + length * 2);
    if length == 0 || from < range.start.addr() || to > range.end.addr() {
        return "System".to_owned();
    }
    // SAFETY: the name lies within the buffer, and Windows aligns it.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(entry.name, length) })
}

fn open(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<Owned<HANDLE>> {
    // SAFETY: `Owned` closes the handle that was just made.
    unsafe { OpenProcess(rights, false, pid).map(|handle| Owned::new(handle)) }
}

fn path_of(pid: u32) -> Option<PathBuf> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut buffer = [0_u16; 1024];
    let mut length = 1024;
    // SAFETY: `buffer` has the announced length, and Windows updates it.
    unsafe {
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut length,
        )
    }
    .ok()?;
    let length = usize::try_from(length).ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(
        buffer.get(..length)?,
    )))
}

/// Name that the maker of a program gives it, such as `Google Chrome`. Reads the file.
#[must_use]
pub fn describe(program: &Path) -> Option<String> {
    let path = HSTRING::from(program);
    // SAFETY: `data` has the size that Windows asks for, and outlives what is read from it.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        let mut data = vec![0_u8; usize::try_from(size).ok().filter(|size| *size > 0)?];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let read = |name: &str| {
            let mut value = std::ptr::null_mut();
            let mut length = 0;
            VerQueryValueW(
                data.as_ptr().cast(),
                &HSTRING::from(name),
                &raw mut value,
                &raw mut length,
            )
            .as_bool()
            .then_some((value, usize::try_from(length).unwrap_or_default()))
            .filter(|(value, length)| !value.is_null() && *length > 0)
        };
        let (languages, length) = read(r"\VarFileInfo\Translation")?;
        if length < 4 {
            return None;
        }
        let language = languages.cast::<[u16; 2]>().read_unaligned();
        let (text, length) = read(&format!(
            r"\StringFileInfo\{:04x}{:04x}\FileDescription",
            language[0], language[1]
        ))?;
        let text = std::slice::from_raw_parts(text.cast::<u16>(), length);
        let text = String::from_utf16_lossy(text);
        let text = text.trim_matches(['\0', ' ']);
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// What came of a request to a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// It ended by itself meanwhile.
    Gone,
    /// It belongs to an administrator or to Windows.
    NeedsAdmin,
    /// Windows stops at once without it.
    Vital,
}

/// Ends a process without asking it to save anything.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses for an unexpected reason.
pub fn end(key: ProcessKey) -> Result<Outcome> {
    act(key, PROCESS_TERMINATE, |process| {
        // SAFETY: opened with the right it takes.
        unsafe { TerminateProcess(process, 1) }
    })
}

/// Freezes a process where it is, or has it go on.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses for an unexpected reason.
pub fn set_suspended(key: ProcessKey, suspended: bool) -> Result<Outcome> {
    windows_core::link!("ntdll.dll" "system" fn NtSuspendProcess(process: HANDLE) -> NTSTATUS);
    windows_core::link!("ntdll.dll" "system" fn NtResumeProcess(process: HANDLE) -> NTSTATUS);
    act(key, PROCESS_SUSPEND_RESUME, |process| {
        // SAFETY: opened with the right they take.
        unsafe {
            if suspended {
                NtSuspendProcess(process)
            } else {
                NtResumeProcess(process)
            }
        }
        .ok()
    })
}

fn act(
    key: ProcessKey,
    right: PROCESS_ACCESS_RIGHTS,
    action: impl FnOnce(HANDLE) -> windows::core::Result<()>,
) -> Result<Outcome> {
    let outcome = |err: windows::core::Error| {
        if err.code() == ERROR_ACCESS_DENIED.to_hresult() {
            Ok(Outcome::NeedsAdmin)
        } else if err.code() == ERROR_INVALID_PARAMETER.to_hresult() {
            Ok(Outcome::Gone)
        } else {
            Err(CoreError::from_windows("process", &err))
        }
    };
    let process = match open(key.pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(process) => process,
        Err(err) => return outcome(err),
    };
    if created(*process) != Some(key.created) {
        return Ok(Outcome::Gone);
    }
    let mut is_vital = BOOL::default();
    // SAFETY: the process is open, and `is_vital` is a valid place.
    unsafe { IsProcessCritical(*process, &raw mut is_vital) }
        .map_err(|err| CoreError::from_windows("IsProcessCritical", &err))?;
    if is_vital.as_bool() {
        return Ok(Outcome::Vital);
    }
    // Still the same one: its number stays taken while it is open here.
    match open(key.pid, right).and_then(|process| action(*process)) {
        Ok(()) => Ok(Outcome::Done),
        Err(err) => outcome(err),
    }
}

fn created(process: HANDLE) -> Option<i64> {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: four valid places.
    unsafe { GetProcessTimes(process, created, ended, kernel, user) }.ok()?;
    let ticks = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
    Some(ticks.cast_signed())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::monitor::Sampler;

    #[test]
    fn a_process_is_suspended_resumed_and_ended() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut sampler = Sampler::new();
        let mut look = || {
            // The threads stop on their own time.
            std::thread::sleep(std::time::Duration::from_millis(100));
            let sample = sampler.sample().unwrap();
            let mut all = sample.processes.into_iter();
            all.find(|process| process.key.pid == child.id()).unwrap()
        };
        let process = look();
        assert!(process.identity.name.eq_ignore_ascii_case("ping.exe"));
        assert!(!process.is_suspended);
        assert_eq!(set_suspended(process.key, true).unwrap(), Outcome::Done);
        assert!(look().is_suspended);
        assert_eq!(set_suspended(process.key, false).unwrap(), Outcome::Done);
        assert!(!look().is_suspended);

        let other = ProcessKey {
            created: process.key.created + 1,
            ..process.key
        };
        assert_eq!(end(other).unwrap(), Outcome::Gone);
        assert_eq!(end(process.key).unwrap(), Outcome::Done);
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }

    #[test]
    fn programs_have_a_readable_name() {
        let explorer = Path::new(r"C:\Windows\explorer.exe");
        assert!(describe(explorer).is_some_and(|name| name.contains("Windows")));
        assert_eq!(describe(Path::new(r"C:\Windows\win.ini")), None);
    }
}
