//! Building blocks of the Rexplorer desktop: screen edges, open windows, applications, system
//! status and global shortcuts.
//!
//! Everything here works next to `explorer.exe` and leaves no trace once the process ends.

pub mod apps;
pub mod capture;
pub mod keyboard;
pub mod status;
pub mod surface;
pub mod windows;

use ::windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use ::windows::core::PWSTR;

/// COM initialized on the current thread, for as long as the value lives.
struct ComScope(bool);

impl ComScope {
    fn enter() -> Self {
        // SAFETY: No reserved pointer; balanced by `CoUninitialize` below when it succeeds. A
        // failure means the thread already uses another model, which serves these calls as well.
        Self(
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                .is_ok(),
        )
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances the successful `CoInitializeEx` of `enter`, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Runs `work` with COM ready on the current thread.
pub(crate) fn with_com<T>(work: impl FnOnce() -> T) -> T {
    let _com = ComScope::enter();
    work()
}

/// Copies a string allocated by COM, then frees it.
fn take_com_string(raw: PWSTR) -> String {
    if raw.is_null() {
        return String::new();
    }
    // SAFETY: COM returned a NUL-terminated string that this function now owns.
    unsafe {
        let text = String::from_utf16_lossy(raw.as_wide());
        CoTaskMemFree(Some(raw.as_ptr().cast_const().cast()));
        text
    }
}

fn to_wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
