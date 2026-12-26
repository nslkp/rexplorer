//! `user-mode` DLL injected into `dwm.exe` to customize third-party window rendering
//! (borders, rounded corners, shadows, caption buttons, and liquid glass blur).
//!
//! Safety: every hook must validate offsets/symbols before attaching and fall back silently to
//! native Windows DWM rendering on mismatch or error. Must be validated in a VM before deployment.

#[path = "../../rexplorer-svc/src/contract.rs"]
#[allow(dead_code)] // Names only used by the service.
mod contract;

mod buttons;
mod effect;
mod frame;
mod glass;
mod hooks;
mod liquid;

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleHandleW};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::core::{BOOL, w};

use crate::contract::Symbols;
use crate::hooks::{Hooks, Module};

/// How many names, at the end of [`contract::DWM_FUNCTIONS`], are data rather than code.
const DWM_VARIABLES: usize = 4;

static HOOKS: Mutex<Option<Hooks>> = Mutex::new(None);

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

/// Installs the hooks, provided the `udwm.dll` in this process is the one `symbols` describes.
///
/// # Safety
/// `symbols` must be null or point to a [`Symbols`].
#[unsafe(no_mangle)]
pub unsafe extern "system" fn rexplorer_attach(symbols: *const c_void) -> u32 {
    let mut hooks = HOOKS.lock().unwrap_or_else(PoisonError::into_inner);
    if hooks.is_some() {
        return contract::DONE;
    }
    // SAFETY: The caller vouches for the pointer.
    let Some(symbols) = (unsafe { symbols.cast::<Symbols>().as_ref() }) else {
        return contract::UNSUPPORTED;
    };
    // SAFETY: `dwm.exe` keeps `udwm.dll` loaded for as long as it runs.
    let udwm = unsafe { GetModuleHandleW(w!("udwm.dll")).map(|module| Module::new(module)) };
    let Ok(udwm) = udwm else {
        return contract::UNSUPPORTED;
    };
    if udwm.build() != Some(symbols.build) {
        return contract::UNSUPPORTED;
    }
    let mut functions = [0; contract::DWM_FUNCTIONS.len()];
    let first_variable = functions.len() - DWM_VARIABLES;
    for (index, offset) in symbols.offsets.into_iter().enumerate() {
        let address = if index >= first_variable {
            udwm.at(offset)
        } else {
            udwm.code_at(offset)
        };
        let Some(address) = address else {
            return contract::UNSUPPORTED;
        };
        functions[index] = address;
    }
    *hooks = Hooks::install(udwm, &frame::replacements(functions));
    if hooks.is_some() {
        frame::refresh();
        contract::DONE
    } else {
        contract::FAILED
    }
}

/// Tells why the last glass was refused. See [`contract::TROUBLE`].
#[unsafe(no_mangle)]
pub extern "system" fn rexplorer_trouble(_: *const c_void) -> u32 {
    glass::trouble()
}

/// Gives every window its look back, then removes the hooks. Must leave nothing behind: the DLL is
/// unloaded right after.
#[unsafe(no_mangle)]
pub extern "system" fn rexplorer_detach(_: *const c_void) -> u32 {
    let mut hooks = HOOKS.lock().unwrap_or_else(PoisonError::into_inner);
    if hooks.is_some() {
        frame::leave();
    }
    match hooks.take().map(Hooks::remove) {
        None | Some(Ok(())) => contract::DONE,
        Some(Err(stuck)) => {
            *hooks = Some(stuck);
            contract::FAILED
        }
    }
}
