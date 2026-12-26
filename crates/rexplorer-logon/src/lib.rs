//! `user-mode` DLL injected into `LogonUI.exe` and `LockApp.exe` to restyle their in-memory
//! XAML/WinRT visual tree (password input, clock, date, cards, and liquid glass buttons) while preserving native
//! `Winlogon` security and isolation.
//!
//! No function of Windows is replaced: the page is visited on its own thread, with the public
//! functions of XAML that any application uses on its own pages. What the page contains, the password
//! above all, is never read. An element that refuses its new look keeps the one of Windows. Must be validated in a VM before
//! deployment.

#[path = "../../rexplorer-svc/src/contract.rs"]
#[allow(dead_code)] // Names only used by the service.
mod contract;
#[path = "../../rexplorer-dwm/src/effect.rs"]
mod effect;
mod lens;
mod look;
mod visit;
mod xaml;

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::core::{BOOL, PCWSTR};

static OWN: AtomicUsize = AtomicUsize::new(0);

/// Standard Windows DLL entry point.
///
/// Strictly avoids heavy work or blocking inside the OS loader lock.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(
    module: HMODULE,
    call_reason: u32,
    _reserved: *const c_void,
) -> BOOL {
    if call_reason == DLL_PROCESS_ATTACH {
        // SAFETY: `module` is the DLL's own valid `HMODULE` provided by the Windows loader.
        let _ = unsafe { DisableThreadLibraryCalls(module) };
    }
    BOOL(1)
}

/// The DLL itself, once it is loaded.
pub(crate) fn own_module() -> Option<HMODULE> {
    let module = OWN.load(Ordering::SeqCst);
    (module != 0).then_some(HMODULE(module as *mut c_void))
}

/// Starts to dress the sign-in page as soon as it appears.
///
/// The page can still have a visit of ours in its queue, so the DLL never leaves
/// this process: `LogonUI.exe` closes at each sign-in, and the service closes `LockApp.exe`.
#[unsafe(no_mangle)]
pub extern "system" fn rexplorer_attach(_: *mut c_void) -> u32 {
    let mut module = HMODULE::default();
    // SAFETY: The address is that of a function of this DLL.
    let pinned = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            PCWSTR((rexplorer_attach as *const ()).cast()),
            &raw mut module,
        )
    };
    if pinned.is_err() {
        return contract::FAILED;
    }
    OWN.store(module.0 as usize, Ordering::SeqCst);
    visit::start();
    contract::DONE
}

/// Gives the page its look back.
#[unsafe(no_mangle)]
pub extern "system" fn rexplorer_detach(_: *mut c_void) -> u32 {
    if visit::stop() {
        contract::DONE
    } else {
        contract::FAILED
    }
}

/// Tells what was last refused. See [`contract::TROUBLE`].
#[unsafe(no_mangle)]
pub extern "system" fn rexplorer_trouble(_: *mut c_void) -> u32 {
    visit::trouble()
}
