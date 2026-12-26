//! `user-mode` DLL injected into `LogonUI.exe` to restyle its in-memory XAML/WinRT visual tree
//! (password input, clock, date, background, and liquid glass buttons) while preserving native
//! `Winlogon` security and isolation.
//!
//! Safety: every hook must validate symbols/offsets before attaching and fall back silently to
//! native Windows `LogonUI` on mismatch or error. Must be validated in a VM before deployment.

use std::ffi::c_void;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::core::BOOL;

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
