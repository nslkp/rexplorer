//! Icons on the desktop of Windows.

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, FWF_AUTOARRANGE, IFolderView2, ILFree, IShellBrowser, IShellItem, IShellWindows,
    SID_STopLevelBrowser, SIGDN_PARENTRELATIVEPARSING, SVGIO_ALLVIEW, SVSI_POSITIONITEM,
    SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::core::Interface;

use crate::desktop::surface::{self, ScreenRect};
use crate::desktop::{engine, take_com_string, with_com};
use crate::error::{CoreError, Result};

/// Where an icon was, by its name on the desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Kept {
    name: String,
    x: i32,
    y: i32,
}

/// Moves the icons that the bar or the dock covers, which `explorer.exe` does not always do. Their
/// places are written down first, for the day it takes the desktop back.
///
/// Returns how many moved.
///
/// # Errors
/// Returns an error if the desktop does not answer or the places cannot be written down.
pub fn uncover() -> Result<usize> {
    let area = surface::work_area();
    with_com(|| {
        let view = desktop_view().map_err(|err| failed(&err))?;
        // SAFETY: only reads settings.
        let (flags, cell) = unsafe {
            let mut cell = POINT::default();
            view.GetSpacing(&raw mut cell).map_err(|err| failed(&err))?;
            (
                view.GetCurrentFolderFlags().map_err(|err| failed(&err))?,
                cell,
            )
        };
        // Windows chooses the places itself then.
        if flags & FWF_AUTOARRANGE.0.cast_unsigned() != 0 {
            return Ok(0);
        }
        let mut moved = 0;
        // Windows may bring them back on its own grid, a bit higher. One row lower always fits.
        for lower in [0, cell.y] {
            let icons = icons(&view).map_err(|err| failed(&err))?;
            let before: Vec<_> = icons.iter().map(|icon| icon.place).collect();
            let after = arrange(&before, area, cell, lower);
            if after == before {
                break;
            }
            engine::keep_icons(|| {
                icons
                    .iter()
                    .map(|icon| Kept {
                        name: icon.name.clone(),
                        x: icon.place.x,
                        y: icon.place.y,
                    })
                    .collect()
            })?;
            place(&view, &icons, &after).map_err(|err| failed(&err))?;
            moved = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        }
        Ok(moved)
    })
}

/// Puts the icons back where they were. Those that are gone are ignored.
pub(super) fn put_back(kept: &[Kept]) -> Result<()> {
    with_com(|| {
        let view = desktop_view()?;
        let icons = icons(&view)?;
        let places: Vec<_> = icons
            .iter()
            .map(|icon| {
                kept.iter()
                    .find(|kept| kept.name == icon.name)
                    .map_or(icon.place, |kept| POINT {
                        x: kept.x,
                        y: kept.y,
                    })
            })
            .collect();
        place(&view, &icons, &places)
    })
    .map_err(|err| failed(&err))
}

fn failed(err: &windows::core::Error) -> CoreError {
    CoreError::from_windows("desktop icons", err)
}

fn place(
    view: &IFolderView2,
    icons: &[DesktopIcon],
    places: &[POINT],
) -> windows::core::Result<()> {
    let ids: Vec<*const ITEMIDLIST> = icons.iter().map(|icon| icon.id.cast_const()).collect();
    // SAFETY: both lists have this length and outlive the call.
    unsafe {
        view.SelectAndPositionItems(
            u32::try_from(ids.len()).unwrap_or_default(),
            ids.as_ptr(),
            Some(places.as_ptr()),
            SVSI_POSITIONITEM.0.cast_unsigned(),
        )
    }
}

/// New places of icons that take `cell` each, so that all are inside `area`. They go down together
/// to keep their order, and those pushed out at the bottom take the closest free place.
fn arrange(places: &[POINT], area: ScreenRect, cell: POINT, lower: i32) -> Vec<POINT> {
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let highest = places.iter().map(|place| place.y).min().unwrap_or(area.y);
    let shift = if highest < area.y {
        area.y - highest + lower
    } else {
        0
    };
    let mut places: Vec<_> = places
        .iter()
        .map(|place| POINT {
            x: place.x,
            y: place.y + shift,
        })
        .collect();
    if cell.x <= 0 || cell.y <= 0 {
        return places;
    }
    for index in 0..places.len() {
        let place = places[index];
        // The other screens have no bar.
        if place.y + cell.y <= bottom || place.x < area.x || place.x >= right {
            continue;
        }
        let is_free = |x: i32, y: i32| {
            places.iter().enumerate().all(|(other, taken)| {
                other == index || (taken.x - x).abs() >= cell.x || (taken.y - y).abs() >= cell.y
            })
        };
        let columns = (0..=area.width / cell.x)
            .flat_map(|step| [place.x - step * cell.x, place.x + step * cell.x])
            .filter(|x| *x >= area.x && x + cell.x <= right.max(place.x + cell.x));
        let rows = (0..)
            .map(|row| area.y + row * cell.y)
            .take_while(|y| y + cell.y <= bottom);
        let free = columns
            .flat_map(|x| rows.clone().map(move |y| POINT { x, y }))
            .find(|free| is_free(free.x, free.y));
        if let Some(free) = free {
            places[index] = free;
        }
    }
    places
}

struct DesktopIcon {
    id: *mut ITEMIDLIST,
    name: String,
    place: POINT,
}

impl Drop for DesktopIcon {
    fn drop(&mut self) {
        // SAFETY: the view gave this to us.
        unsafe { ILFree(Some(self.id)) };
    }
}

fn icons(view: &IFolderView2) -> windows::core::Result<Vec<DesktopIcon>> {
    // SAFETY: plain questions to the view; each identifier is freed with its icon.
    unsafe {
        (0..view.ItemCount(SVGIO_ALLVIEW)?)
            .map(|index| {
                let mut icon = DesktopIcon {
                    id: view.Item(index)?,
                    name: String::new(),
                    place: POINT::default(),
                };
                icon.place = view.GetItemPosition(icon.id)?;
                let item: IShellItem = view.GetItem(index)?;
                icon.name = take_com_string(item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)?);
                Ok(icon)
            })
            .collect()
    }
}

fn desktop_view() -> windows::core::Result<IFolderView2> {
    // SAFETY: COM is ready, and the arguments ask for the desktop.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let mut handle = 0;
        let desktop = windows.FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP.cast_signed()),
            &VARIANT::default(),
            SWC_DESKTOP,
            &raw mut handle,
            SWFO_NEEDDISPATCH,
        )?;
        let browser: IShellBrowser = desktop
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        browser.QueryActiveShellView()?.cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: POINT = POINT { x: 94, y: 98 };

    fn column(x: i32, count: i32) -> impl Iterator<Item = POINT> {
        (0..count).map(move |row| POINT { x, y: 2 + row * 98 })
    }

    #[test]
    fn full_columns_find_room() {
        let area = ScreenRect {
            x: 0,
            y: 32,
            width: 2560,
            height: 1312,
        };
        let before: Vec<_> = column(1903, 4)
            .chain(column(1997, 14))
            .chain(column(2467, 14))
            .collect();
        let after = arrange(&before, area, CELL, 0);
        assert_eq!(after[0], POINT { x: 1903, y: 32 });
        for (index, place) in after.iter().enumerate() {
            assert!(place.y >= 32 && place.y + 98 <= 1344, "{place:?}");
            let is_alone = after[index + 1..].iter().all(|other| {
                (other.x - place.x).abs() >= CELL.x || (other.y - place.y).abs() >= CELL.y
            });
            assert!(is_alone, "{place:?}");
        }
        // Then nothing is left to do.
        assert_eq!(arrange(&after, area, CELL, 0), after);
    }

    #[test]
    fn visible_icons_stay() {
        let area = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let before: Vec<_> = column(23, 5).collect();
        assert_eq!(arrange(&before, area, CELL, 0), before);
        assert_eq!(arrange(&[], area, CELL, 0), []);
    }

    #[test]
    #[ignore = "asks the desktop of this PC"]
    fn finds_the_icons() {
        let (icons, cell) = with_com(|| {
            let view = desktop_view()?;
            let mut cell = POINT::default();
            // SAFETY: only reads a setting.
            unsafe { view.GetSpacing(&raw mut cell)? };
            icons(&view).map(|icons| (icons, cell))
        })
        .unwrap();
        assert!(icons.iter().all(|icon| !icon.name.is_empty()));
        println!("{} icons, {cell:?}", icons.len());
    }
}
