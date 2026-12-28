//! "Do not disturb" of Windows: notifications are kept, without their bubbles.
//!
//! Windows has no documented way to change it. This is the interface its own settings use.

use std::ffi::c_void;

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR};

use crate::desktop::{take_com_string, to_wide_null, with_com};
use crate::error::{CoreError, Result};

const SETTINGS: GUID = GUID::from_u128(0xF533_21FA_34F8_4B7F_B9A3_3618_77CB_94CF);
const INTERFACE: GUID = GUID::from_u128(0x6BFF_4732_81EC_4FFB_AE67_B6C1_BC29_631F);

/// Only alarms still show their bubble, for their buttons.
pub(super) const ALARMS_ONLY: &str = "Microsoft.QuietHoursProfile.AlarmsOnly";

/// Profile chosen by the user.
pub(super) fn profile() -> Result<String> {
    type Get = unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT;
    with_settings(|settings| {
        let mut name = PWSTR::null();
        // SAFETY: first method of this interface, that gives a string to free.
        unsafe { method::<Get>(settings, 3)(settings.as_raw(), &raw mut name) }.ok()?;
        Ok(take_com_string(name))
    })
}

pub(super) fn set_profile(name: &str) -> Result<()> {
    type Set = unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT;
    let name = to_wide_null(name);
    with_settings(|settings| {
        // SAFETY: second method of this interface, that only reads the string.
        unsafe { method::<Set>(settings, 4)(settings.as_raw(), PCWSTR(name.as_ptr())) }.ok()
    })
}

fn with_settings<T>(work: impl FnOnce(&IUnknown) -> windows::core::Result<T>) -> Result<T> {
    with_com(|| {
        // SAFETY: COM is ready, and `query` gives a counted reference to the interface.
        let settings = unsafe {
            let object: IUnknown = CoCreateInstance(&SETTINGS, None, CLSCTX_ALL)?;
            let mut raw = std::ptr::null_mut();
            object.query(&INTERFACE, &raw mut raw).ok()?;
            IUnknown::from_raw(raw)
        };
        work(&settings)
    })
    .map_err(|err| CoreError::from_windows("do not disturb", &err))
}

/// Method at `place` in the table of `object`.
///
/// # Safety
/// `object` must have such a method, of type `F`, a pointer to a function.
unsafe fn method<F: Copy>(object: &IUnknown, place: usize) -> F {
    // SAFETY: a COM object starts with the address of its table; the rest is up to the caller.
    unsafe {
        let table = *object.as_raw().cast::<*const *const c_void>();
        std::mem::transmute_copy(&*table.add(place))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_choice_of_the_user() {
        // Absent from some editions.
        if let Ok(profile) = profile() {
            assert!(profile.starts_with("Microsoft.QuietHoursProfile."));
        }
    }
}
