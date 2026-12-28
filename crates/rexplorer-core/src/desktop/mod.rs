//! Building blocks of the Rexplorer desktop: screen edges, open windows, applications, system
//! status and global shortcuts.
//!
//! Everything here works next to `explorer.exe` and leaves no trace once the process ends, except
//! [`engine`] that hides it and writes down what to put back.

pub mod apps;
pub mod capture;
pub mod carried;
pub mod engine;
pub mod icon_cache;
pub mod icons;
pub mod identify;
pub mod keyboard;
pub mod launchpad;
pub mod notices;
mod quiet;
pub mod screens;
pub mod sound;
pub mod status;
pub mod surface;
pub mod tray;
pub mod wifi;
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
pub(crate) fn take_com_string(raw: PWSTR) -> String {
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

pub(crate) fn to_wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows what the settings read on this PC, without changing anything.
    #[test]
    #[ignore = "prints the state of the PC"]
    fn reads_this_pc() {
        let start = std::time::Instant::now();
        let screens = screens::list();
        println!("screens read in {:?}", start.elapsed());
        let start = std::time::Instant::now();
        println!("light {:?} in {:?}", status::brightness(), start.elapsed());
        for screen in screens {
            println!(
                "{} {:?} {:?} {:?}, {} modes",
                screen.device,
                screen.name,
                screen.mode,
                screen.scale,
                screen.modes.len()
            );
        }
        for direction in [sound::Direction::Output, sound::Direction::Input] {
            println!("{:#?}", sound::devices(direction));
        }
        match wifi::read() {
            Ok(wifi::Wifi::On(networks)) => println!("{} networks", networks.len()),
            other => println!("{other:?}"),
        }
        for app in crate::startup::list().unwrap_or_default() {
            let found = app.path.is_some();
            println!("{:?} {} {} {found}", app.source, app.name, app.is_enabled);
        }
        println!(
            "dark {} transparent {} wallpapers {}",
            crate::appearance::is_dark(),
            crate::appearance::is_transparent(),
            crate::appearance::wallpapers().len()
        );
    }
}
