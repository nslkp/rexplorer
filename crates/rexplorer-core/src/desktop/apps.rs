//! Installed applications, their icons, and launching.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, IShellItemImageFactory,
    SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF,
    SIIGBF_ICONONLY, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO, SW_SHOWNORMAL};
use windows::core::{Interface, PCWSTR, w};

use crate::desktop::{ComScope, take_com_string, to_wide_null};
use crate::error::{CoreError, Result};

/// Virtual folder where Windows lists every application of the Start menu, Store apps included.
const APPS_FOLDER: &str = "shell:AppsFolder";

const EXPLORER_ID: &str = "Microsoft.Windows.Explorer";

/// Application of the Start menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// Application user model ID, accepted by [`launch`].
    pub id: String,
    /// Name in the language of Windows.
    pub name: String,
    /// Program behind the shortcut; `None` for Store apps.
    pub program: Option<PathBuf>,
}

impl App {
    /// Comes with Windows as a separate program, like its administration tools.
    #[must_use]
    pub fn is_windows_tool(&self) -> bool {
        let Some(windows) = std::env::var_os("SystemRoot") else {
            return false;
        };
        let windows = windows.to_string_lossy().to_lowercase();
        self.id != EXPLORER_ID
            && self.program.as_ref().is_some_and(|program| {
                Path::new(&program.to_string_lossy().to_lowercase()).starts_with(&windows)
            })
    }
}

/// Straight-alpha RGBA pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Lists the applications of the Start menu, sorted by name.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows cannot open its application list.
pub fn installed() -> Result<Vec<App>> {
    let _com = ComScope::enter();
    let folder: IShellItem = shell_item(APPS_FOLDER)?;
    // SAFETY: COM is initialized on this thread and every interface is released on drop.
    let items: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems) }
        .map_err(|err| CoreError::from_windows("BindToHandler(AppsFolder)", &err))?;

    let mut apps = Vec::new();
    loop {
        let mut slot = [None];
        let mut count = 0u32;
        // SAFETY: Writes at most one item into `slot`. The end of the list also reports success,
        // with a count of zero.
        let more = unsafe { items.Next(&mut slot, Some(&raw mut count)) };
        let [Some(item)] = slot else { break };
        if more.is_err() || count == 0 {
            break;
        }
        apps.extend(read_app(&item));
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    Ok(apps)
}

fn read_app(item: &IShellItem) -> Option<App> {
    // SAFETY: Both strings are owned by `take_com_string` afterwards.
    let (name, id) = unsafe {
        (
            take_com_string(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?),
            take_com_string(item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok()?),
        )
    };
    // Start menu shortcuts to web pages are not applications.
    let is_link = id.starts_with("http:") || id.starts_with("https:");
    if name.is_empty() || id.is_empty() || is_link {
        return None;
    }
    let program = item
        .cast::<IShellItem2>()
        .and_then(|item| {
            // SAFETY: Reads one property of a live item.
            unsafe { item.GetString(&PKEY_Link_TargetParsingPath) }
        })
        .map(take_com_string)
        .ok()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    // Neither are those to manuals and licences.
    if program.as_deref().is_some_and(is_document) {
        return None;
    }
    Some(App { id, name, program })
}

fn is_document(path: &Path) -> bool {
    const KINDS: [&str; 10] = [
        "txt", "htm", "html", "pdf", "chm", "rtf", "md", "url", "doc", "docx",
    ];
    path.extension()
        .is_some_and(|kind| KINDS.iter().any(|known| kind.eq_ignore_ascii_case(known)))
}

/// Icon of the application `id`, about `size` pixels wide.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the application is unknown or has no usable icon.
pub fn icon(id: &str, size: u32) -> Result<IconImage> {
    let _com = ComScope::enter();
    item_image(
        &shell_item(&format!(r"{APPS_FOLDER}\{id}"))?,
        size,
        SIIGBF_ICONONLY,
    )
}

/// Icon of a program or any other file.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the file is missing or has no usable icon.
pub fn file_icon(path: &Path, size: u32) -> Result<IconImage> {
    let _com = ComScope::enter();
    item_image(&shell_item(&path.to_string_lossy())?, size, SIIGBF_ICONONLY)
}

/// Starts the application `id`, or brings its window forward if it only allows one.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows cannot start it.
pub fn launch(id: &str) -> Result<()> {
    open(&format!(r"{APPS_FOLDER}\{id}"))
}

/// Opens the settings on `page`: those of Rexplorer when they are there, or else those of Windows.
///
/// # Errors
/// Returns [`CoreError::Win32`] if neither can be opened.
pub fn open_settings(page: SettingsPage) -> Result<()> {
    let own = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(SETTINGS_EXE))
        .filter(|exe| exe.is_file());
    if let Some(exe) = own {
        match Command::new(exe).arg(page.name()).spawn() {
            Ok(_) => return Ok(()),
            Err(err) => tracing::warn!(%err, "Could not start the settings of Rexplorer"),
        }
    }
    open(page.windows_page())
}

/// Opens the file manager: the one of Rexplorer when it is there, or else the one of Windows.
///
/// # Errors
/// Returns an error if neither can be opened.
pub fn open_files() -> Result<()> {
    let own = std::env::current_exe()?.with_file_name("rexplorer-files.exe");
    if own.is_file() {
        Command::new(own).spawn()?;
        return Ok(());
    }
    open("explorer.exe")
}

const SETTINGS_EXE: &str = "rexplorer-settings.exe";

/// Pages other programs open directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPage {
    Home,
    Display,
    Network,
    Power,
    Appearance,
}

impl SettingsPage {
    /// Name on the command line of `rexplorer-settings`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Appearance => "appearance",
            Self::Display => "display",
            Self::Network => "network",
            Self::Power => "power",
        }
    }

    const fn windows_page(self) -> &'static str {
        match self {
            Self::Home => "ms-settings:",
            Self::Display => "ms-settings:display",
            Self::Network => "ms-settings:network",
            Self::Power => "ms-settings:powersleep",
            Self::Appearance => "ms-settings:personalization",
        }
    }
}

/// Opens a file, program or `ms-settings:` page with its default handler.
///
/// # Errors
/// Returns [`CoreError::Win32`] if nothing can open it.
pub fn open(target: &str) -> Result<()> {
    let _com = ComScope::enter();
    let target = to_wide_null(target);
    // SAFETY: `target` is NUL-terminated and outlives the call.
    let result = unsafe {
        ShellExecuteW(
            None::<HWND>,
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // By contract, values up to 32 are error codes.
    let code = result.0 as usize;
    if code > 32 {
        Ok(())
    } else {
        Err(CoreError::from_win32_code(
            "ShellExecuteW",
            u32::try_from(code).unwrap_or(1),
        ))
    }
}

pub(crate) fn shell_item<T: Interface>(name: &str) -> Result<T> {
    let name = to_wide_null(name);
    // SAFETY: `name` is NUL-terminated and outlives the call; COM is initialized by the caller.
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }
        .map_err(|err| CoreError::from_windows("SHCreateItemFromParsingName", &err))
}

pub(crate) fn item_image(
    factory: &IShellItemImageFactory,
    size: u32,
    kind: SIIGBF,
) -> Result<IconImage> {
    let edge = i32::try_from(size).map_err(|_| CoreError::InvalidArgument("icon size"))?;
    // SAFETY: The returned bitmap is deleted below, after its pixels are copied.
    let bitmap = unsafe { factory.GetImage(SIZE { cx: edge, cy: edge }, kind) }
        .map_err(|err| CoreError::from_windows("GetImage", &err))?;
    let image = copy_pixels(bitmap);
    // SAFETY: `bitmap` belongs to this function and is not selected in any device context.
    let _ = unsafe { DeleteObject(bitmap.into()) };
    image.ok_or(CoreError::InvalidArgument("unreadable icon"))
}

/// Pixels of an icon that belongs to any program.
pub(super) fn icon_pixels(icon: HICON) -> Option<IconImage> {
    let mut parts = ICONINFO::default();
    // SAFETY: `parts` is a valid place for the result. An icon that is gone gives an error.
    unsafe { GetIconInfo(icon, &raw mut parts) }.ok()?;
    let mut image = copy_pixels(parts.hbmColor);
    // Old icons say apart what is transparent, in white.
    if let Some(image) = &mut image
        && image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255)
        && let Some(mask) =
            copy_pixels(parts.hbmMask).filter(|mask| mask.rgba.len() == image.rgba.len())
    {
        let pixels = image.rgba.as_chunks_mut::<4>().0.iter_mut();
        for (pixel, mask) in pixels.zip(mask.rgba.as_chunks::<4>().0) {
            if mask[0] == 255 {
                pixel[3] = 0;
            }
        }
    }
    // SAFETY: both were made for this function by `GetIconInfo`. A missing one is ignored.
    unsafe {
        let _ = DeleteObject(parts.hbmColor.into());
        let _ = DeleteObject(parts.hbmMask.into());
    }
    image
}

fn copy_pixels(bitmap: HBITMAP) -> Option<IconImage> {
    let mut source = BITMAP::default();
    let source_size = i32::try_from(size_of::<BITMAP>()).ok()?;
    // SAFETY: `source` is a writable `BITMAP` of the announced size.
    let read = unsafe {
        GetObjectW(
            bitmap.into(),
            source_size,
            Some((&raw mut source).cast::<c_void>()),
        )
    };
    if read == 0 {
        return None;
    }
    let width = u32::try_from(source.bmWidth).ok()?;
    let height = u32::try_from(source.bmHeight.abs()).ok()?;
    let mut rgba = vec![0u8; usize::try_from(width).ok()? * usize::try_from(height).ok()? * 4];
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
            biWidth: source.bmWidth,
            // Negative: first row on top.
            biHeight: -source.bmHeight.abs(),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: `rgba` holds exactly `width * height` 32-bit pixels, and the device context is
    // released right after.
    let rows = unsafe {
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            height,
            Some(rgba.as_mut_ptr().cast()),
            &raw mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        rows
    };
    if rows == 0 {
        return None;
    }
    to_straight_rgba(&mut rgba);
    Some(IconImage {
        width,
        height,
        rgba,
    })
}

/// Converts premultiplied BGRA, as Windows draws icons, to straight RGBA.
fn to_straight_rgba(pixels: &mut [u8]) {
    let pixels = pixels.as_chunks_mut::<4>().0;
    // Old icons carry no transparency at all.
    let opaque = pixels.iter().all(|pixel| pixel[3] == 0);
    for pixel in pixels {
        pixel.swap(0, 2);
        if opaque {
            pixel[3] = 255;
        }
        let alpha = u16::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = u8::try_from(u16::from(*channel) * 255 / alpha).unwrap_or(255);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manuals_are_not_applications() {
        assert!(is_document(Path::new(r"C:\Tools\COPYRIGHT.TXT")));
        assert!(is_document(Path::new(r"C:\Tools\debugger.chm")));
        assert!(!is_document(Path::new(r"C:\Tools\tool.exe")));
        assert!(!is_document(Path::new(r"C:\Tools\tool")));
    }

    #[test]
    fn converts_premultiplied_bgra() {
        let mut pixels = [0, 0, 128, 128, 10, 20, 30, 255];
        to_straight_rgba(&mut pixels);
        assert_eq!(pixels, [255, 0, 0, 128, 30, 20, 10, 255]);
    }

    #[test]
    fn lists_start_menu_applications() {
        let apps = installed().expect("read the application list");
        assert!(apps.iter().all(|app| !app.name.is_empty()));
        assert!(apps.iter().any(|app| app.program.is_some()));
    }
}
