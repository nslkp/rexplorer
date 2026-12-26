//! Clock, battery, network, volume and brightness.

use windows::Win32::Devices::Display::{
    DISPLAY_BRIGHTNESS, DestroyPhysicalMonitors, GetMonitorBrightness,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS, PHYSICAL_MONITOR,
    SetMonitorBrightness,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, POINT};
use windows::Win32::Globalization::{
    ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetTimeFormatEx, TIME_FORMAT_FLAGS, TIME_NOSECONDS,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::Networking::NetworkListManager::{
    INetworkListManager, NLM_ENUM_NETWORK_CONNECTED, NetworkListManager,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::{PCWSTR, w};

use crate::desktop::{ComScope, to_wide_null};
use crate::error::{CoreError, Result};
use crate::i18n::Language;

/// Current time and date, written the way `language` does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Clock {
    pub time: String,
    pub date: String,
}

impl Clock {
    #[must_use]
    pub fn now(language: Language, seconds: bool) -> Self {
        let locale = to_wide_null(language.locale());
        let locale = PCWSTR(locale.as_ptr());
        let mut buffer = [0u16; 80];
        let flags = if seconds {
            TIME_FORMAT_FLAGS(0)
        } else {
            TIME_NOSECONDS
        };
        // SAFETY: `locale` is NUL-terminated and the length of `buffer` is passed along with it.
        let len = unsafe { GetTimeFormatEx(locale, flags, None, None, Some(&mut buffer)) };
        let time = read_text(&buffer, len);
        // SAFETY: Same as above; the calendar argument is reserved and must be null.
        let len = unsafe {
            GetDateFormatEx(
                locale,
                ENUM_DATE_FORMATS_FLAGS(0),
                None,
                w!("ddd d MMM"),
                Some(&mut buffer),
                None,
            )
        };
        Self {
            time,
            date: read_text(&buffer, len),
        }
    }
}

/// `len` counts the final NUL, and is zero on failure.
fn read_text(buffer: &[u16], len: i32) -> String {
    let end = usize::try_from(len).unwrap_or_default().saturating_sub(1);
    String::from_utf16_lossy(&buffer[..end])
}

/// Battery charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// Reads the battery, or `None` on a desktop PC.
#[must_use]
pub fn battery() -> Option<Battery> {
    const NO_BATTERY: u8 = 128;
    const UNKNOWN: u8 = 255;
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid out-pointer.
    unsafe { GetSystemPowerStatus(&raw mut status) }.ok()?;
    let present = status.BatteryFlag & NO_BATTERY == 0 && status.BatteryLifePercent != UNKNOWN;
    present.then_some(Battery {
        percent: status.BatteryLifePercent.min(100),
        charging: status.ACLineStatus == 1,
    })
}

/// Network connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Network {
    pub online: bool,
    /// Name of the network, usually the one of the Wi-Fi.
    pub name: Option<String>,
}

/// Reads the network state. Unlike the Wi-Fi API, this needs no location permission.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the Windows network service does not answer.
pub fn network() -> Result<Network> {
    let _com = ComScope::enter();
    // SAFETY: COM is initialized on this thread and every interface is released on drop.
    unsafe {
        let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)
            .map_err(|err| CoreError::from_windows("NetworkListManager", &err))?;
        let online = manager
            .IsConnectedToInternet()
            .is_ok_and(windows::Win32::Foundation::VARIANT_BOOL::as_bool);
        let mut name = None;
        if let Ok(networks) = manager.GetNetworks(NLM_ENUM_NETWORK_CONNECTED) {
            loop {
                let mut slot = [None];
                let _ = networks.Next(&mut slot, None);
                let [Some(network)] = slot else { break };
                let label = network
                    .GetName()
                    .map(|name| String::from_utf16_lossy(&name))
                    .ok();
                // Virtual adapters are listed too: the one with internet access wins.
                if network
                    .IsConnectedToInternet()
                    .is_ok_and(windows::Win32::Foundation::VARIANT_BOOL::as_bool)
                {
                    name = label;
                    break;
                }
                name = name.or(label);
            }
        }
        Ok(Network { online, name })
    }
}

/// Sound level of the default output.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Volume {
    /// `0.0..=1.0`.
    pub level: f32,
    pub muted: bool,
}

/// Reads the volume of the default output.
///
/// # Errors
/// Returns [`CoreError::Win32`] if there is no sound output.
pub fn volume() -> Result<Volume> {
    let _com = ComScope::enter();
    let output = default_output()?;
    // SAFETY: Read-only calls on a live interface.
    unsafe {
        Ok(Volume {
            level: output
                .GetMasterVolumeLevelScalar()
                .map_err(|err| CoreError::from_windows("GetMasterVolumeLevelScalar", &err))?,
            muted: output.GetMute().is_ok_and(windows::core::BOOL::as_bool),
        })
    }
}

/// Changes the volume of the default output.
///
/// # Errors
/// Returns [`CoreError::Win32`] if there is no sound output.
pub fn set_volume(volume: Volume) -> Result<()> {
    let _com = ComScope::enter();
    let output = default_output()?;
    // SAFETY: A null event context is allowed.
    unsafe {
        output
            .SetMasterVolumeLevelScalar(volume.level.clamp(0.0, 1.0), std::ptr::null())
            .and_then(|()| output.SetMute(volume.muted, std::ptr::null()))
    }
    .map_err(|err| CoreError::from_windows("SetMasterVolumeLevelScalar", &err))
}

fn default_output() -> Result<IAudioEndpointVolume> {
    // SAFETY: COM is initialized by the caller.
    unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .and_then(|devices| devices.GetDefaultAudioEndpoint(eRender, eMultimedia))
            .and_then(|device| device.Activate(CLSCTX_ALL, None))
    }
    .map_err(|err| CoreError::from_windows("default audio output", &err))
}

/// Screen brightness in `0.0..=1.0`, or `None` when the screen cannot be controlled.
///
/// Can take a few hundred milliseconds with an external screen.
#[must_use]
pub fn brightness() -> Option<f32> {
    if let Some(level) = LaptopPanel::open().and_then(|panel| panel.brightness()) {
        return Some(level);
    }
    let mut level = None;
    with_primary_monitor(|monitor| {
        level = monitor_range(monitor)
            .map(|(min, now, max)| ratio(now.saturating_sub(min), max.saturating_sub(min)));
    });
    level
}

/// Changes the screen brightness. Does nothing when the screen cannot be controlled.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn set_brightness(level: f32) {
    // Zero can turn the backlight off completely.
    let level = level.clamp(0.02, 1.0);
    if LaptopPanel::open().is_some_and(|panel| panel.set_brightness((level * 100.0).round() as u8))
    {
        return;
    }
    with_primary_monitor(|monitor| {
        if let Some((min, _, max)) = monitor_range(monitor) {
            let value = min + (max.saturating_sub(min) as f32 * level).round() as u32;
            // SAFETY: `monitor` is open for the duration of this closure.
            unsafe { SetMonitorBrightness(monitor, value) };
        }
    });
}

#[allow(clippy::cast_precision_loss)] // Brightness steps are tiny numbers.
fn ratio(value: u32, max: u32) -> f32 {
    value as f32 / max.max(1) as f32
}

fn monitor_range(monitor: HANDLE) -> Option<(u32, u32, u32)> {
    let (mut min, mut now, mut max) = (0, 0, 0);
    // SAFETY: Three valid out-pointers and an open monitor.
    let read = unsafe { GetMonitorBrightness(monitor, &raw mut min, &raw mut now, &raw mut max) };
    (read != 0 && max > min).then_some((min, now, max))
}

/// Runs `action` on the primary external screen, over DDC/CI.
fn with_primary_monitor(action: impl FnOnce(HANDLE)) {
    let mut count = 0u32;
    // SAFETY: The array has the announced size and its handles are closed after use.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        if GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &raw mut count).is_err() {
            return;
        }
        let empty = PHYSICAL_MONITOR {
            hPhysicalMonitor: HANDLE::default(),
            szPhysicalMonitorDescription: [0; 128],
        };
        let mut screens = vec![empty; usize::try_from(count).unwrap_or_default()];
        if screens.is_empty() || GetPhysicalMonitorsFromHMONITOR(monitor, &mut screens).is_err() {
            return;
        }
        let first = screens[0].hPhysicalMonitor;
        action(first);
        let _ = DestroyPhysicalMonitors(&screens);
    }
}

/// Built-in screen of a laptop, driven through its backlight device.
struct LaptopPanel(HANDLE);

impl LaptopPanel {
    fn open() -> Option<Self> {
        // SAFETY: Constant, NUL-terminated device name. The handle is closed on drop.
        unsafe {
            CreateFileW(
                w!(r"\\.\LCD"),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .ok()
        .map(Self)
    }

    fn brightness(&self) -> Option<f32> {
        let mut state = DISPLAY_BRIGHTNESS::default();
        let mut read = 0u32;
        let size = u32::try_from(size_of::<DISPLAY_BRIGHTNESS>()).ok()?;
        // SAFETY: `state` is writable and has the announced size.
        unsafe {
            DeviceIoControl(
                self.0,
                IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
                None,
                0,
                Some((&raw mut state).cast()),
                size,
                Some(&raw mut read),
                None,
            )
        }
        .ok()?;
        let on_battery = battery().is_some_and(|battery| !battery.charging);
        let percent = if on_battery {
            state.ucDCBrightness
        } else {
            state.ucACBrightness
        };
        (read == size).then(|| ratio(u32::from(percent), 100))
    }

    fn set_brightness(&self, percent: u8) -> bool {
        // Applies both on battery and plugged in.
        const BOTH: u8 = 3;
        let state = DISPLAY_BRIGHTNESS {
            ucDisplayPolicy: BOTH,
            ucACBrightness: percent,
            ucDCBrightness: percent,
        };
        let Ok(size) = u32::try_from(size_of::<DISPLAY_BRIGHTNESS>()) else {
            return false;
        };
        let mut written = 0u32;
        // SAFETY: `state` is readable and has the announced size.
        unsafe {
            DeviceIoControl(
                self.0,
                IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
                Some((&raw const state).cast()),
                size,
                None,
                0,
                Some(&raw mut written),
                None,
            )
        }
        .is_ok()
    }
}

impl Drop for LaptopPanel {
    fn drop(&mut self) {
        // SAFETY: The handle was opened by `open` and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
