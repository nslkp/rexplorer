//! Screens: place, definition, refresh rate and scale.

use std::collections::BTreeSet;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    CDS_NORESET, CDS_SET_PRIMARY, CDS_TEST, CDS_TYPE, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW,
    DEVMODE_DISPLAY_ORIENTATION, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
    DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW, EnumDisplaySettingsW,
};
use windows::core::PCWSTR;

use crate::desktop::to_wide_null;
use crate::error::{CoreError, Result};

/// Scales Windows offers, in percent.
const SCALES: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];
/// Reads and writes the scale. Windows does not document them, but its own settings use them.
const GET_SCALE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-3);
const SET_SCALE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-4);

/// Definition, refresh rate and orientation of a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hertz: u32,
    /// Quarters of a turn, from 0 to 3. The width and height are those once turned.
    pub turn: u32,
}

impl Mode {
    /// Same mode, turned to `turn` quarters.
    #[must_use]
    pub const fn turned(self, turn: u32) -> Self {
        let is_across = self.turn % 2 != turn % 2;
        Self {
            width: if is_across { self.height } else { self.width },
            height: if is_across { self.width } else { self.height },
            hertz: self.hertz,
            turn,
        }
    }
}

/// Place of a screen on the desktop, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    const fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// Scale of a screen, in percent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scale {
    pub current: u32,
    pub recommended: u32,
    pub choices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    /// Name Windows gives to the output, such as `\\.\DISPLAY1`.
    pub device: String,
    /// Name of the screen itself, when it tells one.
    pub name: Option<String>,
    pub is_primary: bool,
    /// Number to tell it from the others, from 1.
    pub number: usize,
    pub area: Area,
    pub mode: Mode,
    /// Every mode the screen accepts, the largest first.
    pub modes: Vec<Mode>,
    /// `None` when Windows does not tell.
    pub scale: Option<Scale>,
}

/// Lists the screens in use, the main one first.
#[must_use]
pub fn list() -> Vec<Screen> {
    let paths = active_paths();
    let mut screens = Vec::new();
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of_u32::<DISPLAY_DEVICEW>(),
            ..DISPLAY_DEVICEW::default()
        };
        // SAFETY: `device` is writable and announces its size.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &raw mut device, 0) }.as_bool() {
            break;
        }
        if !device
            .StateFlags
            .contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)
        {
            continue;
        }
        let name = text(&device.DeviceName);
        let Some((mode, x, y)) = read_mode(&name, ENUM_CURRENT_SETTINGS) else {
            continue;
        };
        let path = paths
            .iter()
            .find(|path| source_name(path).as_deref() == Some(name.as_str()));
        screens.push(Screen {
            name: path.and_then(screen_name),
            is_primary: device.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE),
            number: screens.len() + 1,
            area: Area {
                x,
                y,
                width: mode.width.cast_signed(),
                height: mode.height.cast_signed(),
            },
            mode,
            modes: modes(&name, mode),
            scale: path.and_then(read_scale),
            device: name,
        });
    }
    screens.sort_by_key(|screen| !screen.is_primary);
    screens
}

/// Shows `mode` without remembering it: [`forget_mode`] or a restart brings the former one back.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if the screen refuses this mode.
pub fn try_mode(device: &str, mode: Mode) -> Result<()> {
    change_mode(device, mode, CDS_TEST)?;
    change_mode(device, mode, CDS_TYPE(0))
}

/// Shows `mode` from now on.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if the screen refuses this mode.
pub fn keep_mode(device: &str, mode: Mode) -> Result<()> {
    change_mode(device, mode, CDS_UPDATEREGISTRY)
}

/// Goes back to the last mode that was kept.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if Windows refuses.
pub fn forget_mode(device: &str) -> Result<()> {
    let device = to_wide_null(device);
    // SAFETY: `device` is NUL-terminated; no mode means the one of the registry.
    let changed =
        unsafe { ChangeDisplaySettingsExW(PCWSTR(device.as_ptr()), None, None, CDS_TYPE(0), None) };
    accepted(changed)
}

/// Moves the screens to these places. `main`, that becomes the main one, sets the origin.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if `main` is unknown or if Windows refuses, in which
/// case the screens stay where they were.
pub fn arrange(places: &[(String, i32, i32)], main: &str) -> Result<()> {
    let origin = |places: &[(String, i32, i32)], main: &str| {
        let found = places.iter().find(|(device, ..)| device == main);
        found
            .map(|(_, x, y)| (*x, *y))
            .ok_or(CoreError::InvalidArgument("this screen is gone"))
    };
    let store = |places: &[(String, i32, i32)], main: &str| -> Result<()> {
        let (left, top) = origin(places, main)?;
        for (device, x, y) in places {
            let flags = if device == main {
                CDS_UPDATEREGISTRY | CDS_NORESET | CDS_SET_PRIMARY
            } else {
                CDS_UPDATEREGISTRY | CDS_NORESET
            };
            place(device, x - left, y - top, flags)?;
        }
        Ok(())
    };
    origin(places, main)?;
    let before = list();
    let stored = store(places, main);
    if stored.is_err() {
        let former = before.iter().find(|screen| screen.is_primary);
        let places: Vec<_> = before
            .iter()
            .map(|screen| (screen.device.clone(), screen.area.x, screen.area.y))
            .collect();
        if let Some(former) = former {
            store(&places, &former.device)?;
        }
        return stored;
    }
    // SAFETY: no device and no mode: Windows takes what was just stored.
    accepted(unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) })
}

/// Remembers a place, that Windows only takes with the ones of the other screens.
fn place(device: &str, x: i32, y: i32, how: CDS_TYPE) -> Result<()> {
    let device = to_wide_null(device);
    let mut wanted = DEVMODEW {
        dmFields: DM_POSITION,
        ..empty_mode()
    };
    wanted.Anonymous1.Anonymous2.dmPosition = POINTL { x, y };
    // SAFETY: `device` is NUL-terminated and `wanted` announces its size.
    accepted(unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(device.as_ptr()),
            Some(&raw const wanted),
            None,
            how,
            None,
        )
    })
}

/// Closest place for a screen dropped at `moved`: against another one, and over none.
#[must_use]
pub fn settle(moved: Area, others: &[Area]) -> Area {
    /// Side by side over at least that much, so that the pointer can go through.
    const TOUCH: i32 = 120;
    /// Sides closer than that line up.
    const SNAP: i32 = 90;
    // Along an edge: lined up with an end or the middle when close to it.
    let along = |at: i32, size: i32, other: i32, length: i32| {
        let touch = TOUCH.min(size).min(length);
        let at = at.clamp(other - size + touch, other + length - touch);
        [other, other + length - size, other + (length - size) / 2]
            .into_iter()
            .min_by_key(|line| (line - at).abs())
            .filter(|line| (line - at).abs() <= SNAP)
            .unwrap_or(at)
    };
    others
        .iter()
        .flat_map(|other| {
            let x = along(moved.x, moved.width, other.x, other.width);
            let y = along(moved.y, moved.height, other.y, other.height);
            [
                (other.x - moved.width, y),
                (other.x + other.width, y),
                (x, other.y - moved.height),
                (x, other.y + other.height),
            ]
        })
        .map(|(x, y)| Area { x, y, ..moved })
        .filter(|area| !others.iter().any(|other| area.overlaps(*other)))
        .min_by_key(|area| {
            let (x, y) = (i64::from(area.x - moved.x), i64::from(area.y - moved.y));
            x * x + y * y
        })
        .unwrap_or(moved)
}

/// Changes the size of everything on a screen.
///
/// # Errors
/// Returns an error if the screen is gone or if Windows refuses.
pub fn set_scale(device: &str, percent: u32) -> Result<()> {
    let paths = active_paths();
    let path = paths
        .iter()
        .find(|path| source_name(path).as_deref() == Some(device))
        .ok_or(CoreError::InvalidArgument("this screen is gone"))?;
    let steps = scale_steps(path).ok_or(CoreError::InvalidArgument("no scale for this screen"))?;
    let step = steps
        .step_of(percent)
        .ok_or(CoreError::InvalidArgument("scale out of range"))?;
    let request = SetScale {
        header: header::<SetScale>(SET_SCALE, path.sourceInfo.adapterId, path.sourceInfo.id),
        step,
    };
    // SAFETY: `request` starts with its header, which announces its size.
    let status = unsafe { DisplayConfigSetDeviceInfo((&raw const request).cast()) };
    if status == 0 {
        Ok(())
    } else {
        Err(CoreError::from_win32_code(
            "DisplayConfigSetDeviceInfo(scale)",
            status.cast_unsigned(),
        ))
    }
}

#[repr(C)]
struct GetScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    steps: Steps,
}

#[repr(C)]
struct SetScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    step: i32,
}

/// Places in [`SCALES`], counted from the recommended one.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct Steps {
    lowest: i32,
    current: i32,
    highest: i32,
}

impl Steps {
    fn percent(self, step: i32) -> Option<u32> {
        let index = usize::try_from(step.checked_sub(self.lowest)?).ok()?;
        SCALES.get(index).copied()
    }

    fn step_of(self, percent: u32) -> Option<i32> {
        (self.lowest..=self.highest).find(|step| self.percent(*step) == Some(percent))
    }

    fn to_scale(self) -> Option<Scale> {
        // Windows reports a scale typed by hand out of these bounds.
        let current = self.current.clamp(self.lowest, self.highest);
        Some(Scale {
            current: self.percent(current)?,
            recommended: self.percent(0)?,
            choices: (self.lowest..=self.highest)
                .filter_map(|step| self.percent(step))
                .collect(),
        })
    }
}

fn read_scale(path: &DISPLAYCONFIG_PATH_INFO) -> Option<Scale> {
    scale_steps(path)?.to_scale()
}

fn scale_steps(path: &DISPLAYCONFIG_PATH_INFO) -> Option<Steps> {
    let mut request = GetScale {
        header: header::<GetScale>(GET_SCALE, path.sourceInfo.adapterId, path.sourceInfo.id),
        steps: Steps::default(),
    };
    // SAFETY: `request` starts with its header, which announces its size.
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut request).cast()) };
    (status == 0 && request.steps.lowest <= request.steps.highest).then_some(request.steps)
}

fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    let (mut paths, mut modes) = (0, 0);
    // SAFETY: The arrays are as long as announced.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &raw mut paths, &raw mut modes)
            != ERROR_SUCCESS
        {
            return Vec::new();
        }
        let length = |count: u32| usize::try_from(count).unwrap_or_default();
        let mut found = vec![DISPLAYCONFIG_PATH_INFO::default(); length(paths)];
        let mut unused = vec![DISPLAYCONFIG_MODE_INFO::default(); length(modes)];
        let status = QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &raw mut paths,
            found.as_mut_ptr(),
            &raw mut modes,
            unused.as_mut_ptr(),
            None,
        );
        if status != ERROR_SUCCESS {
            return Vec::new();
        }
        found.truncate(length(paths));
        found
    }
}

fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut request = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            path.sourceInfo.adapterId,
            path.sourceInfo.id,
        ),
        ..DISPLAYCONFIG_SOURCE_DEVICE_NAME::default()
    };
    // SAFETY: `request` starts with its header, which announces its size.
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut request).cast()) };
    (status == 0).then(|| text(&request.viewGdiDeviceName))
}

fn screen_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut request = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            path.targetInfo.adapterId,
            path.targetInfo.id,
        ),
        ..DISPLAYCONFIG_TARGET_DEVICE_NAME::default()
    };
    // SAFETY: `request` starts with its header, which announces its size.
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut request).cast()) };
    Some(text(&request.monitorFriendlyDeviceName))
        .filter(|name| status == 0 && !name.trim().is_empty())
}

fn header<T>(
    r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type,
        size: size_of_u32::<T>(),
        adapterId: adapter,
        id,
    }
}

/// Modes of `device`, always with the current one.
fn modes(device: &str, current: Mode) -> Vec<Mode> {
    let mut found = BTreeSet::from([current]);
    for index in 0.. {
        let Some((mode, ..)) = read_mode(device, ENUM_DISPLAY_SETTINGS_MODE(index)) else {
            break;
        };
        // Windows itself no longer fits in less.
        if mode.width >= 1024 && mode.height >= 720 {
            found.insert(mode);
        }
    }
    found.into_iter().rev().collect()
}

/// Mode, and place of the screen when it is the current one.
fn read_mode(device: &str, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<(Mode, i32, i32)> {
    let device = to_wide_null(device);
    let mut mode = empty_mode();
    // SAFETY: `device` is NUL-terminated and `mode` announces its size.
    unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), which, &raw mut mode) }
        .as_bool()
        .then(|| {
            // SAFETY: this side of the union is the one of screens, and holds plain numbers.
            let place = unsafe { mode.Anonymous1.Anonymous2 };
            let read = Mode {
                width: mode.dmPelsWidth,
                height: mode.dmPelsHeight,
                hertz: mode.dmDisplayFrequency,
                turn: place.dmDisplayOrientation.0,
            };
            (read, place.dmPosition.x, place.dmPosition.y)
        })
}

fn change_mode(device: &str, mode: Mode, how: CDS_TYPE) -> Result<()> {
    let device = to_wide_null(device);
    let mut wanted = DEVMODEW {
        dmPelsWidth: mode.width,
        dmPelsHeight: mode.height,
        dmDisplayFrequency: mode.hertz,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_DISPLAYORIENTATION,
        ..empty_mode()
    };
    wanted.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(mode.turn);
    // SAFETY: `device` is NUL-terminated and `wanted` announces its size.
    let changed = unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(device.as_ptr()),
            Some(&raw const wanted),
            None,
            how,
            None,
        )
    };
    accepted(changed)
}

fn accepted(changed: windows::Win32::Graphics::Gdi::DISP_CHANGE) -> Result<()> {
    if changed == DISP_CHANGE_SUCCESSFUL {
        Ok(())
    } else {
        Err(CoreError::InvalidArgument("the screen refuses this mode"))
    }
}

fn empty_mode() -> DEVMODEW {
    DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).unwrap_or_default(),
        ..DEVMODEW::default()
    }
}

fn size_of_u32<T>() -> u32 {
    u32::try_from(size_of::<T>()).unwrap_or_default()
}

fn text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_are_counted_from_the_recommended_one() {
        // A laptop at 150 % recommended, set to 125 %.
        let steps = Steps {
            lowest: -2,
            current: -1,
            highest: 3,
        };
        let scale = steps.to_scale().unwrap();
        assert_eq!((scale.current, scale.recommended), (125, 150));
        assert_eq!(scale.choices, [100, 125, 150, 175, 200, 225]);
        assert_eq!(steps.step_of(200), Some(2));
        assert_eq!(steps.step_of(300), None);
    }

    #[test]
    fn a_dropped_screen_lands_against_another() {
        let area = |x, y, width, height| Area {
            x,
            y,
            width,
            height,
        };
        let main = area(0, 0, 2560, 1440);
        let small = |x, y| area(x, y, 1920, 1080);
        // Dropped in the air on the right, almost lined up with the top.
        assert_eq!(settle(small(2900, 40), &[main]), small(2560, 0));
        // Mostly over the main one, to its left.
        assert_eq!(settle(small(-1500, 700), &[main]), small(-1920, 700));
        // Too low to touch: brought back, with a way through.
        assert_eq!(settle(small(2600, 1430), &[main]), small(2560, 1320));
        // The free side when the closest one is taken.
        let left = area(-1920, 0, 1920, 1080);
        let settled = settle(small(-1700, 100), &[main, left]);
        assert!(![main, left].iter().any(|other| settled.overlaps(*other)));
        // Alone, it stays where it is.
        assert_eq!(settle(small(5, 5), &[]), small(5, 5));
    }

    #[test]
    fn a_turned_mode_swaps_its_sides() {
        let mode = Mode {
            width: 1920,
            height: 1080,
            hertz: 60,
            turn: 0,
        };
        let upright = mode.turned(1);
        assert_eq!((upright.width, upright.height), (1080, 1920));
        assert_eq!(upright.turned(3).turned(2), mode.turned(2));
        assert_eq!(upright.turned(0), mode);
    }

    #[test]
    fn screens_know_their_own_mode() {
        for screen in list() {
            assert!(screen.modes.contains(&screen.mode), "{screen:?}");
            // Asks without changing anything.
            change_mode(&screen.device, screen.mode, CDS_TEST).unwrap();
        }
    }
}
