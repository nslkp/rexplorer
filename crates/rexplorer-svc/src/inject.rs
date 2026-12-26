//! Loading and unloading of a DLL in another process, with documented `user-mode` calls only.

use std::ffi::{CString, OsStr, c_void};
use std::mem::{size_of, transmute};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rexplorer_core::{CoreError, Result};
use windows::Wdk::System::SystemServices::PROCESS_EXTENDED_BASIC_INFORMATION;
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BAD_LENGTH, ERROR_PARTIAL_COPY, FreeLibrary, HANDLE, HMODULE, LUID,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_DEBUG_NAME,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CREATE_TOOLHELP_SNAPSHOT_FLAGS, CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW,
    Module32NextW, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{
    DONT_RESOLVE_DLL_REFERENCES, GetModuleHandleW, GetProcAddress, LoadLibraryExW,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetCurrentProcess, GetExitCodeProcess, GetExitCodeThread,
    LPTHREAD_START_ROUTINE, OpenProcess, OpenProcessToken, PROCESS_CREATE_THREAD,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject,
};
use windows::core::{PCSTR, PCWSTR, PWSTR, s, w};

use crate::contract::{self, Symbols};

/// Longest answer of a thread started in the other process.
const ANSWER_LIMIT_MS: u32 = 10_000;

struct OwnedHandle(HANDLE);

// SAFETY: Kernel handles can be used from any thread of the process.
unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: Owned, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Another process, opened with the rights needed to load a DLL.
pub struct Process {
    pub id: u32,
    handle: OwnedHandle,
}

impl Process {
    /// Opens process `id`, provided it runs the program at `image`. A name is not enough: anyone
    /// can call their program `dwm.exe`.
    pub fn open(id: u32, image: &Path) -> Result<Option<Self>> {
        let rights = PROCESS_CREATE_THREAD
            | PROCESS_TERMINATE
            | PROCESS_QUERY_INFORMATION
            | PROCESS_SYNCHRONIZE
            | PROCESS_VM_OPERATION
            | PROCESS_VM_READ
            | PROCESS_VM_WRITE;
        // SAFETY: The handle is owned right away.
        let handle = OwnedHandle(
            unsafe { OpenProcess(rights, false, id) }
                .map_err(|err| CoreError::from_windows("OpenProcess", &err))?,
        );
        let process = Self { id, handle };
        Ok(same_path(&process.image()?, image).then_some(process))
    }

    fn image(&self) -> Result<PathBuf> {
        let mut buffer = [0_u16; 1024];
        let mut len = 1024;
        // SAFETY: `len` is the size of `buffer`.
        unsafe {
            QueryFullProcessImageNameW(
                self.handle.0,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &raw mut len,
            )
        }
        .map_err(|err| CoreError::from_windows("QueryFullProcessImageNameW", &err))?;
        let len = usize::try_from(len).unwrap_or_default();
        Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
    }

    /// Exit code, or `None` while it runs.
    pub fn exit_code(&self) -> Option<u32> {
        // SAFETY: The handle is open with `PROCESS_SYNCHRONIZE` and query rights.
        unsafe {
            if WaitForSingleObject(self.handle.0, 0) == WAIT_TIMEOUT {
                return None;
            }
            let mut code = 0;
            let _ = GetExitCodeProcess(self.handle.0, &raw mut code);
            Some(code)
        }
    }

    /// Whether Windows keeps the process on hold, as it does with applications nobody sees.
    pub fn is_frozen(&self) -> bool {
        const FROZEN: u32 = 1 << 4;
        let size = size_u32::<PROCESS_EXTENDED_BASIC_INFORMATION>();
        let mut answer = PROCESS_EXTENDED_BASIC_INFORMATION {
            Size: size as usize,
            ..PROCESS_EXTENDED_BASIC_INFORMATION::default()
        };
        // SAFETY: `answer` has the size that is given, and starts with it as expected.
        unsafe {
            NtQueryInformationProcess(
                self.handle.0,
                ProcessBasicInformation,
                (&raw mut answer).cast(),
                size,
                std::ptr::null_mut(),
            )
            .is_ok()
                && answer.Anonymous.Flags & FROZEN != 0
        }
    }

    /// Ends the process. Only for an application on hold.
    pub fn close(&self) -> Result<()> {
        // SAFETY: The handle is open with `PROCESS_TERMINATE`.
        unsafe { TerminateProcess(self.handle.0, 0) }
            .map_err(|err| CoreError::from_windows("TerminateProcess", &err))
    }

    /// Loads `dll` and calls its attach function with `symbols`. Its answer is returned. The DLL is unloaded
    /// again unless it answers [`contract::DONE`].
    pub fn attach(&self, dll: &Path, symbols: Option<&Symbols>) -> Result<u32> {
        if self.module(dll)?.is_none() {
            self.load(dll)?;
        }
        let start = self.exported(dll, contract::ATTACH)?;
        let answer = match symbols {
            Some(symbols) => self.run_with(start, std::slice::from_ref(symbols)),
            None => self.run(start, std::ptr::null_mut()),
        };
        if !matches!(answer, Ok(contract::DONE)) {
            // After a missing answer the DLL may still be working: unloading it would crash the
            // process. It stays, unused.
            if answer.is_ok() {
                self.unload(dll)?;
            }
        }
        answer
    }

    /// What `dll` last failed to draw, when it can tell. See [`contract::TROUBLE`].
    pub fn trouble(&self, dll: &Path) -> Option<u32> {
        let start = self.exported(dll, contract::TROUBLE).ok()?;
        let code = self.run(start, std::ptr::null_mut()).ok()?;
        (code != 0).then_some(code)
    }

    /// Removes the hooks of `dll`, then the DLL itself.
    pub fn detach(&self, dll: &Path) -> Result<()> {
        if self.module(dll)?.is_none() {
            return Ok(());
        }
        let start = self.exported(dll, contract::DETACH)?;
        if self.run(start, std::ptr::null_mut())? != contract::DONE {
            return Err(CoreError::InvalidArgument("the DLL refused to let go"));
        }
        self.unload(dll)
    }

    fn load(&self, dll: &Path) -> Result<()> {
        self.run_with(loader_function(s!("LoadLibraryW"))?, &wide(dll.as_os_str()))?;
        // The exit code only holds half of the address: look for the DLL itself.
        if self.module(dll)?.is_none() {
            return Err(CoreError::InvalidArgument(
                "Windows refused to load the DLL",
            ));
        }
        Ok(())
    }

    /// Runs `start` with the address of a copy of `data`.
    fn run_with<T: Copy>(&self, start: LPTHREAD_START_ROUTINE, data: &[T]) -> Result<u32> {
        let size = size_of_val(data);
        // SAFETY: Reserves memory in the other process, freed below.
        let remote = unsafe {
            VirtualAllocEx(
                self.handle.0,
                None,
                size,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if remote.is_null() {
            return Err(last_error("VirtualAllocEx"));
        }
        // SAFETY: `remote` has room for `data`.
        let answer =
            unsafe { WriteProcessMemory(self.handle.0, remote, data.as_ptr().cast(), size, None) }
                .map_err(|err| CoreError::from_windows("WriteProcessMemory", &err))
                .and_then(|()| self.run(start, remote));
        // Without an answer, the other process may still be reading it.
        if answer.is_ok() {
            // SAFETY: Allocated above and no longer read.
            let _ = unsafe { VirtualFreeEx(self.handle.0, remote, 0, MEM_RELEASE) };
        }
        answer
    }

    fn unload(&self, dll: &Path) -> Result<()> {
        if let Some(base) = self.module(dll)? {
            self.run(loader_function(s!("FreeLibrary"))?, base as *mut c_void)?;
        }
        Ok(())
    }

    /// Address, in the other process, of a function exported by `dll`.
    fn exported(&self, dll: &Path, function: &str) -> Result<LPTHREAD_START_ROUTINE> {
        let base = self
            .module(dll)?
            .ok_or(CoreError::InvalidArgument("the DLL is not loaded"))?;
        let address = base + export_offset(dll, function)?;
        // SAFETY: The contract gives these exports the signature of a thread function.
        Ok(unsafe { transmute::<usize, LPTHREAD_START_ROUTINE>(address) })
    }

    fn run(&self, start: LPTHREAD_START_ROUTINE, argument: *mut c_void) -> Result<u32> {
        // SAFETY: `start` is a thread function mapped in the other process.
        let thread = OwnedHandle(
            unsafe {
                CreateRemoteThread(
                    self.handle.0,
                    None,
                    0,
                    start,
                    Some(argument.cast_const()),
                    0,
                    None,
                )
            }
            .map_err(|err| CoreError::from_windows("CreateRemoteThread", &err))?,
        );
        let mut code = 0;
        // SAFETY: The thread handle is open.
        unsafe {
            if WaitForSingleObject(thread.0, ANSWER_LIMIT_MS) != WAIT_OBJECT_0 {
                return Err(CoreError::InvalidArgument("the process did not answer"));
            }
            GetExitCodeThread(thread.0, &raw mut code)
        }
        .map_err(|err| CoreError::from_windows("GetExitCodeThread", &err))?;
        Ok(code)
    }

    /// Address of `dll` in the other process.
    fn module(&self, dll: &Path) -> Result<Option<usize>> {
        let snapshot = snapshot(TH32CS_SNAPMODULE, self.id)?;
        let mut entry = MODULEENTRY32W {
            dwSize: size_u32::<MODULEENTRY32W>(),
            ..MODULEENTRY32W::default()
        };
        // SAFETY: `entry` is a sized out-structure.
        let mut found = unsafe { Module32FirstW(snapshot.0, &raw mut entry) };
        while found.is_ok() {
            if same_path(Path::new(&text(&entry.szExePath)), dll) {
                return Ok(Some(entry.modBaseAddr as usize));
            }
            // SAFETY: Same as above.
            found = unsafe { Module32NextW(snapshot.0, &raw mut entry) };
        }
        Ok(None)
    }
}

/// Identifiers of the processes called `name`.
pub fn processes_named(name: &str) -> Result<Vec<u32>> {
    let snapshot = snapshot(TH32CS_SNAPPROCESS, 0)?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_u32::<PROCESSENTRY32W>(),
        ..PROCESSENTRY32W::default()
    };
    let mut ids = Vec::new();
    // SAFETY: `entry` is a sized out-structure.
    let mut found = unsafe { Process32FirstW(snapshot.0, &raw mut entry) };
    while found.is_ok() {
        if text(&entry.szExeFile).eq_ignore_ascii_case(name) {
            ids.push(entry.th32ProcessID);
        }
        // SAFETY: Same as above.
        found = unsafe { Process32NextW(snapshot.0, &raw mut entry) };
    }
    Ok(ids)
}

/// Turns on the right to open the processes of other accounts, which `NT AUTHORITY\SYSTEM` holds:
/// each `dwm.exe` runs under an account of its own.
pub fn allow_system_processes() -> Result<()> {
    let mut token = HANDLE::default();
    let mut luid = LUID::default();
    // SAFETY: Out-pointers are valid and the token is closed by its owner.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &raw mut token)
            .map_err(|err| CoreError::from_windows("OpenProcessToken", &err))?;
        let token = OwnedHandle(token);
        LookupPrivilegeValueW(None, SE_DEBUG_NAME, &raw mut luid)
            .map_err(|err| CoreError::from_windows("LookupPrivilegeValueW", &err))?;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        AdjustTokenPrivileges(token.0, false, Some(&raw const privileges), 0, None, None)
            .map_err(|err| CoreError::from_windows("AdjustTokenPrivileges", &err))
    }
}

/// `kernel32.dll` sits at the same address in every process until the next restart.
fn loader_function(name: PCSTR) -> Result<LPTHREAD_START_ROUTINE> {
    // SAFETY: Both functions used here take one pointer-sized argument, like a thread function.
    unsafe {
        let kernel = GetModuleHandleW(w!("kernel32.dll"))
            .map_err(|err| CoreError::from_windows("GetModuleHandleW", &err))?;
        let address = GetProcAddress(kernel, name)
            .ok_or(CoreError::InvalidArgument("missing loader function"))?;
        Ok(transmute::<
            unsafe extern "system" fn() -> isize,
            LPTHREAD_START_ROUTINE,
        >(address))
    }
}

/// Distance between the start of `dll` and one of its functions.
fn export_offset(dll: &Path, function: &str) -> Result<usize> {
    let path = wide(dll.as_os_str());
    let function =
        CString::new(function).map_err(|_| CoreError::InvalidArgument("invalid function name"))?;
    // SAFETY: Maps the file without running any of its code, then unmaps it.
    unsafe {
        let module: HMODULE =
            LoadLibraryExW(PCWSTR(path.as_ptr()), None, DONT_RESOLVE_DLL_REFERENCES)
                .map_err(|err| CoreError::from_windows("LoadLibraryExW", &err))?;
        let offset = GetProcAddress(module, PCSTR(function.as_ptr().cast()))
            .map(|address| address as usize - module.0 as usize);
        let _ = FreeLibrary(module);
        offset.ok_or(CoreError::InvalidArgument("the DLL lacks a function"))
    }
}

fn snapshot(what: CREATE_TOOLHELP_SNAPSHOT_FLAGS, process: u32) -> Result<OwnedHandle> {
    let mut attempts = 20;
    loop {
        attempts -= 1;
        // SAFETY: The handle is owned right away.
        match unsafe { CreateToolhelp32Snapshot(what, process) } {
            Ok(handle) => return Ok(OwnedHandle(handle)),
            // The list of DLLs cannot be read while a process starts or loads one.
            Err(err)
                if attempts > 0
                    && [ERROR_PARTIAL_COPY, ERROR_BAD_LENGTH]
                        .iter()
                        .any(|code| err.code() == code.to_hresult()) =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(CoreError::from_windows("CreateToolhelp32Snapshot", &err)),
        }
    }
}

fn last_error(context: &'static str) -> CoreError {
    CoreError::from_windows(context, &windows::core::Error::from_thread())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn text(buffer: &[u16]) -> String {
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn size_u32<T>() -> u32 {
    u32::try_from(size_of::<T>()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// Runs the whole path on a harmless `cmd.exe` started for the occasion.
    #[test]
    #[ignore = "needs `cargo build -p rexplorer-dwm -p rexplorer-logon` first"]
    fn loads_and_unloads_the_real_dlls() {
        let shell = PathBuf::from(r"C:\Windows\System32\cmd.exe");
        let mut child = Command::new(&shell)
            .arg("/k")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        // The loader of a new process needs an instant.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let debug = Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\target\debug");
        let debug = PathBuf::from(
            std::fs::canonicalize(debug)
                .unwrap()
                .to_string_lossy()
                .trim_start_matches(r"\\?\"),
        );

        let result = std::panic::catch_unwind(|| {
            assert!(
                Process::open(child.id(), Path::new(r"C:\Windows\System32\dwm.exe"))
                    .unwrap()
                    .is_none(),
                "another program must be refused"
            );
            let process = Process::open(child.id(), &shell).unwrap().unwrap();
            for name in ["rexplorer_dwm.dll", "rexplorer_logon.dll"] {
                let dll = debug.join(name);
                process.load(&dll).unwrap();
                assert!(process.module(&dll).unwrap().is_some());
                process.detach(&dll).unwrap();
                assert!(process.module(&dll).unwrap().is_none());
            }
            // The windows cannot be dressed from `cmd.exe`.
            let windows = debug.join("rexplorer_dwm.dll");
            assert_eq!(
                process.attach(&windows, None).unwrap(),
                contract::UNSUPPORTED
            );
            assert!(process.module(&windows).unwrap().is_none());
            // The other one waits for a page that never comes, then gives up when asked. It stays
            // loaded, as it does in `LogonUI.exe`.
            let logon = debug.join("rexplorer_logon.dll");
            assert_eq!(process.attach(&logon, None).unwrap(), contract::DONE);
            std::thread::sleep(std::time::Duration::from_millis(300));
            process.detach(&logon).unwrap();
            assert!(process.module(&logon).unwrap().is_some());
            assert_eq!(process.exit_code(), None);
        });
        child.kill().unwrap();
        child.wait().unwrap();
        result.unwrap();
    }
}
