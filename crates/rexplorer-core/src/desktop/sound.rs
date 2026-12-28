//! Sound outputs and inputs, and which one is used.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::core::{GUID, PCWSTR};

use crate::desktop::status::Volume;
use crate::desktop::{ComScope, take_com_string, to_wide_null};
use crate::error::{CoreError, Result};

use self::policy::IPolicyConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Speakers, headphones.
    Output,
    /// Microphones.
    Input,
}

impl Direction {
    const fn flow(self) -> EDataFlow {
        match self {
            Self::Output => eRender,
            Self::Input => eCapture,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    /// `None` when the device has no level of its own.
    pub volume: Option<Volume>,
}

/// Lists the devices that can be used right now.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the Windows sound service does not answer.
pub fn devices(direction: Direction) -> Result<Vec<Device>> {
    let _com = ComScope::enter();
    let failed = |err| CoreError::from_windows("sound devices", &err);
    let all = enumerator()?;
    // SAFETY: COM is initialized and every interface is released on drop.
    unsafe {
        let default = all
            .GetDefaultAudioEndpoint(direction.flow(), eMultimedia)
            .and_then(|device| device.GetId())
            .map(take_com_string)
            .ok();
        let list = all
            .EnumAudioEndpoints(direction.flow(), DEVICE_STATE_ACTIVE)
            .map_err(failed)?;
        let count = list.GetCount().map_err(failed)?;
        let mut devices = Vec::new();
        for index in 0..count {
            let Ok(device) = list.Item(index) else {
                continue;
            };
            let Ok(id) = device.GetId().map(take_com_string) else {
                continue;
            };
            devices.push(Device {
                name: name_of(&device).unwrap_or_else(|| id.clone()),
                is_default: default.as_ref() == Some(&id),
                volume: level_of(&device).ok(),
                id,
            });
        }
        Ok(devices)
    }
}

/// Uses the device `id` from now on, for everything.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the device is gone or if Windows refuses.
pub fn set_default(id: &str) -> Result<()> {
    let _com = ComScope::enter();
    let id = to_wide_null(id);
    // SAFETY: `id` is NUL-terminated and outlives the calls.
    unsafe {
        CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG, None, CLSCTX_ALL).and_then(|policy| {
            [eConsole, eMultimedia, eCommunications]
                .into_iter()
                .try_for_each(|role| policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role).ok())
        })
    }
    .map_err(|err| CoreError::from_windows("SetDefaultEndpoint", &err))
}

/// Changes the level of the device `id`.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the device is gone or has no level.
pub fn set_volume(id: &str, volume: Volume) -> Result<()> {
    let _com = ComScope::enter();
    let id = to_wide_null(id);
    let all = enumerator()?;
    // SAFETY: `id` is NUL-terminated; a null event context is allowed.
    unsafe {
        all.GetDevice(PCWSTR(id.as_ptr()))
            .and_then(|device| device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
            .and_then(|level| {
                level.SetMasterVolumeLevelScalar(volume.level.clamp(0.0, 1.0), std::ptr::null())?;
                level.SetMute(volume.muted, std::ptr::null())
            })
    }
    .map_err(|err| CoreError::from_windows("SetMasterVolumeLevelScalar", &err))
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialized by the caller.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|err| CoreError::from_windows("MMDeviceEnumerator", &err))
}

fn name_of(device: &IMMDevice) -> Option<String> {
    let key = PKEY_Device_FriendlyName;
    // SAFETY: Read-only calls on a live interface.
    let name = unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .and_then(|store| store.GetValue(&raw const key))
    };
    name.ok()
        .map(|name| name.to_string())
        .filter(|name| !name.is_empty())
}

fn level_of(device: &IMMDevice) -> windows::core::Result<Volume> {
    // SAFETY: Read-only calls on a live interface.
    unsafe {
        let level: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        Ok(Volume {
            level: level.GetMasterVolumeLevelScalar()?,
            muted: level.GetMute()?.as_bool(),
        })
    }
}

const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

#[allow(non_snake_case)] // Names of Windows.
mod policy {
    use std::ffi::c_void;

    use windows::Win32::Media::Audio::ERole;
    use windows::core::{HRESULT, IUnknown, PCWSTR, interface};

    /// Chooses the default device. Windows does not document it, but its own settings use it, and it
    /// has not changed since Windows 7. Only the last method is called.
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, id: PCWSTR, format: *mut *mut c_void) -> HRESULT;
        fn GetDeviceFormat(&self, id: PCWSTR, default: i32, format: *mut *mut c_void) -> HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(&self, id: PCWSTR, one: *mut c_void, other: *mut c_void) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            id: PCWSTR,
            default: i32,
            usual: *mut i64,
            least: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, id: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, id: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            id: PCWSTR,
            store: i32,
            key: *const c_void,
            value: *mut c_void,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            id: PCWSTR,
            store: i32,
            key: *const c_void,
            value: *mut c_void,
        ) -> HRESULT;
        pub fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_one_device_is_used() {
        // A PC without sound has none.
        for direction in [Direction::Output, Direction::Input] {
            let devices = devices(direction).unwrap_or_default();
            assert!(devices.iter().filter(|device| device.is_default).count() <= 1);
            assert!(devices.iter().all(|device| !device.name.is_empty()));
        }
    }
}
