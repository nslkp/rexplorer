//! Picture of the user's account.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, STGM_READ, STGM_SHARE_DENY_WRITE,
};
use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR};

use crate::desktop::{to_wide_null, with_com};
use crate::error::{CoreError, Result};
use crate::recycle_bin::user_id;
use crate::registry::{self, Hive, RegistryValue};

/// Picture of the current user, as a file. `None` when Windows shows its own drawing.
#[must_use]
pub fn picture() -> Option<PathBuf> {
    const PICTURES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AccountPicture\Users";
    let key = format!(r"{PICTURES}\{}", user_id().ok()?);
    ["Image240", "Image192", "Image448", "Image96"]
        .into_iter()
        .find_map(|name| match registry::read_value(Hive::Hklm, &key, name) {
            Ok(Some(RegistryValue::Sz(path))) => Some(PathBuf::from(path)),
            _ => None,
        })
        .filter(|path| path.is_file())
}

/// Gives the current user the picture in this file, everywhere in Windows.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the file is no picture or if Windows refuses.
pub fn set_picture(path: &Path) -> Result<()> {
    /// What the settings of Windows use. Not documented by Microsoft.
    const STORE: GUID = GUID::from_u128(0x09C5_DD34_009D_40FA_BCB9_0165_AD0C_15D4);
    const INTERFACE: GUID = GUID::from_u128(0xFB69_BC98_66A0_47BA_8B1D_F79B_9E84_2BBC);
    /// Place of the method that sets a picture.
    const SET_PICTURE: usize = 20;
    type SetPicture = unsafe extern "system" fn(
        store: *mut c_void,
        user: *const c_void,
        image: *mut c_void,
        video: *mut c_void,
        unused: *mut c_void,
    ) -> HRESULT;

    let failed = |err| CoreError::from_windows("account picture", &err);
    let path = to_wide_null(&path.to_string_lossy());
    with_com(|| {
        // SAFETY: COM is ready for the duration of this closure and everything lent outlives the
        // calls. Asking for this very interface guarantees the table of its methods; the current
        // user is the one without a name.
        unsafe {
            let access = (STGM_READ | STGM_SHARE_DENY_WRITE).0;
            let image = SHCreateStreamOnFileEx(PCWSTR(path.as_ptr()), access, 0, false, None)
                .map_err(failed)?;
            let store: IUnknown =
                CoCreateInstance(&STORE, None, CLSCTX_INPROC_SERVER).map_err(failed)?;
            let mut raw = std::ptr::null_mut();
            store.query(&INTERFACE, &raw mut raw).ok().map_err(failed)?;
            let _release = IUnknown::from_raw(raw);
            let methods = *raw.cast::<*const *const c_void>();
            let set = std::mem::transmute::<*const c_void, SetPicture>(*methods.add(SET_PICTURE));
            let none = std::ptr::null_mut();
            set(raw, none, image.as_raw(), none, none)
                .ok()
                .map_err(failed)
        }
    })
}
