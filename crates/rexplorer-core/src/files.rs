//! What the file manager needs from Windows: names, thumbnails, clipboard, copies and the original
//! right-click menu.
//!
//! Every function here may block, on a slow disk or on a dialog of Windows: call them away from the
//! interface thread. The only exceptions are [`file_date`] and [`clipboard_has_files`].

use std::cell::RefCell;
use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    FILETIME, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, SYSTEMTIME, WPARAM,
};
use windows::Win32::Globalization::{
    DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, LCMAP_SORTKEY, LCMapStringEx,
    LINGUISTIC_IGNORECASE, SORT_DIGITSASNUMBERS, TIME_NOSECONDS,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, MOVE_FILE_FLAGS, MoveFileExW,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, BHID_SFViewObject, CMF_NORMAL, CMINVOKECOMMANDINFO, DROPFILES, DragQueryFileW,
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_UI, FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION,
    FOF_SILENT, FOFX_ADDUNDORECORD, FOFX_SHOWELEVATIONPROMPT, FileOperation, HDROP, IContextMenu,
    IContextMenu2, IContextMenu3, IFileOperation, IFileOperationProgressSink, ILFree, IShellItem,
    IShellItem2, IShellItemImageFactory, SHCreateShellItemArrayFromIDLists, SHCreateThreadRef,
    SHFILEINFOW, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SHOP_FILEPATH,
    SHObjectProperties, SHParseDisplayName, SHSetThreadRef, SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetCursorPos, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
    QS_ALLINPUT, RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, WM_DRAWITEM, WM_INITMENUPOPUP,
    WM_MEASUREITEM, WM_MENUCHAR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Interface, PCSTR, PCWSTR, w};

use crate::desktop::apps::{IconImage, item_image, shell_item};
use crate::desktop::{take_com_string, to_wide_null, with_com};
use crate::dwm::WindowHandle;
use crate::error::{CoreError, Result};
use crate::i18n::Language;
use crate::progress::{Progress, Reporter};

/// Seconds between 1601, where Windows starts counting, and 1970.
const EPOCH_GAP: u64 = 11_644_473_600;

/// Preview of the content of a file (picture, video, PDF…), at most `size` pixels wide and high.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows has no preview for this kind of file.
pub fn thumbnail(path: &Path, size: u32) -> Result<IconImage> {
    with_com(|| {
        let item: IShellItemImageFactory = shell_item(&path.to_string_lossy())?;
        item_image(&item, size, SIIGBF_THUMBNAILONLY)
    })
}

/// Name Windows gives to a kind of file, such as "Text Document". `name` does not have to exist.
#[must_use]
pub fn type_name(name: &OsStr, is_dir: bool) -> String {
    with_com(|| {
        let name = wide(name);
        let mut info = SHFILEINFOW::default();
        let attributes = if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        };
        // SAFETY: `name` is NUL-terminated and `info` has the announced size.
        let found = unsafe {
            SHGetFileInfoW(
                PCWSTR(name.as_ptr()),
                attributes,
                Some(&raw mut info),
                u32::try_from(size_of::<SHFILEINFOW>()).unwrap_or_default(),
                SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if found == 0 {
            return String::new();
        }
        let text = info.szTypeName;
        let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..len])
    })
}

/// Bytes that sort like a person would: "file 2" before "file 10", and "é" next to "e".
#[must_use]
pub fn sort_key(name: &str, language: Language) -> Vec<u8> {
    let locale = to_wide_null(language.locale());
    let source: Vec<u16> = name.encode_utf16().collect();
    if source.is_empty() {
        return Vec::new();
    }
    let flags = LCMAP_SORTKEY | LINGUISTIC_IGNORECASE.0 | SORT_DIGITSASNUMBERS.0;
    let map = |target: Option<&mut [u16]>| {
        // SAFETY: Both buffers carry their own length. For a sort key that length is in bytes, so
        // the buffer below holds twice what is announced.
        unsafe {
            LCMapStringEx(
                PCWSTR(locale.as_ptr()),
                flags,
                &source,
                target,
                None,
                None,
                LPARAM(0),
            )
        }
    };
    let len = usize::try_from(map(None)).unwrap_or_default();
    let mut key = vec![0u16; len];
    if len == 0 || map(Some(&mut key)) == 0 {
        return name.to_lowercase().into_bytes();
    }
    let mut bytes: Vec<u8> = key.into_iter().flat_map(u16::to_le_bytes).collect();
    bytes.truncate(len);
    bytes
}

/// Date and time on the clock of the user: year, month, day, hour, minute, second. Archives write
/// them so.
pub type ClockTime = [u16; 6];

#[must_use]
pub fn clock_time(time: SystemTime) -> Option<ClockTime> {
    let ticks = u64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_nanos() / 100).ok()?;
    let ticks = ticks.checked_add(EPOCH_GAP * 10_000_000)?;
    let file_time = FILETIME {
        dwLowDateTime: u32::try_from(ticks & 0xFFFF_FFFF).ok()?,
        dwHighDateTime: u32::try_from(ticks >> 32).ok()?,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: Every structure is initialized.
    unsafe {
        FileTimeToSystemTime(&raw const file_time, &raw mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local).ok()?;
    }
    Some([
        local.wYear,
        local.wMonth,
        local.wDay,
        local.wHour,
        local.wMinute,
        local.wSecond,
    ])
}

/// The reverse of [`clock_time`].
#[must_use]
pub fn from_clock_time([year, month, day, hour, minute, second]: ClockTime) -> Option<SystemTime> {
    let local = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        wSecond: second,
        ..SYSTEMTIME::default()
    };
    let (mut utc, mut file_time) = (SYSTEMTIME::default(), FILETIME::default());
    // SAFETY: Every structure is initialized. Impossible dates are refused.
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &raw const local, &raw mut utc).ok()?;
        SystemTimeToFileTime(&raw const utc, &raw mut file_time).ok()?;
    }
    let ticks = u64::from(file_time.dwHighDateTime) << 32 | u64::from(file_time.dwLowDateTime);
    let seconds = (ticks / 10_000_000).checked_sub(EPOCH_GAP)?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds))
}

/// Short local date and time, written the way of `language`.
#[must_use]
pub fn file_date(time: SystemTime, language: Language) -> String {
    let Ok(since) = time.duration_since(UNIX_EPOCH) else {
        return String::new();
    };
    let ticks = (since.as_secs() + EPOCH_GAP) * 10_000_000;
    let file_time = FILETIME {
        dwLowDateTime: u32::try_from(ticks & 0xFFFF_FFFF).unwrap_or_default(),
        dwHighDateTime: u32::try_from(ticks >> 32).unwrap_or_default(),
    };
    let locale = to_wide_null(language.locale());
    let locale = PCWSTR(locale.as_ptr());
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let (mut date, mut hour) = ([0u16; 64], [0u16; 64]);
    // SAFETY: Every structure is initialized and every buffer carries its own length.
    let (date_len, hour_len) = unsafe {
        if FileTimeToSystemTime(&raw const file_time, &raw mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local).is_err()
        {
            return String::new();
        }
        (
            GetDateFormatEx(
                locale,
                DATE_SHORTDATE,
                Some(&raw const local),
                None,
                Some(&mut date),
                None,
            ),
            GetTimeFormatEx(
                locale,
                TIME_NOSECONDS,
                Some(&raw const local),
                None,
                Some(&mut hour),
            ),
        )
    };
    // The lengths count the final NUL.
    let text = |buffer: &[u16], len: i32| {
        let len = usize::try_from(len).unwrap_or_default().saturating_sub(1);
        String::from_utf16_lossy(&buffer[..len])
    };
    format!("{} {}", text(&date, date_len), text(&hour, hour_len))
}

/// Folder or file a shortcut (`.lnk`) points to.
#[must_use]
pub fn shortcut_target(path: &Path) -> Option<PathBuf> {
    with_com(|| {
        let item: IShellItem2 = shell_item(&path.to_string_lossy()).ok()?;
        // SAFETY: Reads one property of a live item; the string is then owned by this function.
        let target = unsafe { item.GetString(&PKEY_Link_TargetParsingPath) }.ok()?;
        Some(take_com_string(target))
            .filter(|target| !target.is_empty())
            .map(PathBuf::from)
    })
}

/// Renames a file or folder, and fails rather than replacing another one.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the name is taken or refused by Windows.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (wide(from.as_os_str()), wide(to.as_os_str()));
    // SAFETY: Both paths are NUL-terminated. Without a flag, an existing target is an error.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(|err| CoreError::from_windows("MoveFileExW", &err))
}

/// Copies or moves `sources` into the folder `destination`. Windows asks what to do with names
/// already taken; its *Undo* can revert the result.
///
/// Stopping, from that question or through `progress`, is not an error.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows cannot read a source or write to the destination.
pub fn transfer(
    sources: &[PathBuf],
    destination: &Path,
    move_them: bool,
    progress: &Arc<Progress>,
) -> Result<()> {
    let elsewhere = |path: &&PathBuf| path.parent() != Some(destination);
    let all_elsewhere = sources.iter().all(|path| elsewhere(&path));
    // Silent only hides the progress window of Windows, not its questions.
    let mut flags = FOF_SILENT
        | FOF_ALLOWUNDO
        | FOF_NOCONFIRMMKDIR
        | FOFX_ADDUNDORECORD
        | FOFX_SHOWELEVATIONPROMPT;
    if !move_them && !all_elsewhere {
        // A copy next to its original takes another name.
        flags |= FOF_RENAMEONCOLLISION;
    }
    with_com(|| {
        let target: IShellItem = shell_item(&destination.to_string_lossy())?;
        let failed = |err: windows::core::Error| CoreError::from_windows("IFileOperation", &err);
        // SAFETY: COM is ready on this thread and every interface is released on drop.
        unsafe {
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(failed)?;
            operation
                .SetOperationFlags(FILEOPERATION_FLAGS(flags.0))
                .map_err(failed)?;
            let reporter: IFileOperationProgressSink = Reporter(Arc::clone(progress)).into();
            operation.Advise(&reporter).map_err(failed)?;
            for source in sources {
                // Moving an item where it already is does nothing.
                if move_them && !elsewhere(&source) {
                    continue;
                }
                let item: IShellItem = shell_item(&source.to_string_lossy())?;
                if move_them {
                    operation.MoveItem(&item, &target, None, None)
                } else {
                    operation.CopyItem(&item, &target, None, None)
                }
                .map_err(failed)?;
            }
            match operation.PerformOperations() {
                Err(_) if progress.is_cancelled() => Ok(()),
                Err(err)
                    if !operation
                        .GetAnyOperationsAborted()
                        .is_ok_and(windows::core::BOOL::as_bool) =>
                {
                    // Nothing was queued: every item was already in place.
                    if move_them && !sources.iter().any(|path| elsewhere(&path)) {
                        return Ok(());
                    }
                    Err(failed(err))
                }
                _ => Ok(()),
            }
        }
    })
}

/// Deletes `items` for good, without asking. They are given by their path or, in the Recycle Bin, by
/// the name Windows gives them there. Stopping through `progress` is not an error.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows could not delete everything.
pub fn delete_forever(items: &[OsString], progress: &Arc<Progress>) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    with_com(|| {
        let failed = |err: windows::core::Error| CoreError::from_windows("IFileOperation", &err);
        // SAFETY: COM is ready on this thread and every interface is released on drop.
        unsafe {
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(failed)?;
            operation.SetOperationFlags(FOF_NO_UI).map_err(failed)?;
            let reporter: IFileOperationProgressSink = Reporter(Arc::clone(progress)).into();
            operation.Advise(&reporter).map_err(failed)?;
            for item in items {
                let item: IShellItem = shell_item(&item.to_string_lossy())?;
                operation.DeleteItem(&item, None).map_err(failed)?;
            }
            let result = operation.PerformOperations();
            if progress.is_cancelled() {
                return Ok(());
            }
            result.map_err(failed)?;
            if operation
                .GetAnyOperationsAborted()
                .map_err(failed)?
                .as_bool()
            {
                return Err(CoreError::InvalidArgument(
                    "some items could not be deleted",
                ));
            }
        }
        Ok(())
    })
}

/// Files waiting in the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFiles {
    pub paths: Vec<PathBuf>,
    /// They were cut, so pasting moves them.
    pub cut: bool,
}

/// `true` when the clipboard holds files. Immediate.
#[must_use]
pub fn clipboard_has_files() -> bool {
    // SAFETY: Only reads which formats are present.
    unsafe { IsClipboardFormatAvailable(u32::from(CF_HDROP.0)) }.is_ok()
}

/// Reads the files copied or cut here, in Explorer or in any other program.
#[must_use]
pub fn read_clipboard(owner: WindowHandle) -> Option<ClipboardFiles> {
    let _clipboard = Clipboard::open(owner).ok()?;
    // SAFETY: The clipboard stays open, and so its data valid, until the end of the function.
    unsafe {
        let drop = HDROP(
            GetClipboardData(u32::from(CF_HDROP.0))
                .ok()?
                .0
                .cast::<c_void>(),
        );
        let paths = (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|index| {
                let len = usize::try_from(DragQueryFileW(drop, index, None)).unwrap_or_default();
                let mut buffer = vec![0u16; len + 1];
                DragQueryFileW(drop, index, Some(&mut buffer));
                PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]))
            })
            .collect();
        let effect = GetClipboardData(drop_effect_format())
            .ok()
            .and_then(|data| {
                let memory = HGLOBAL(data.0);
                let effect = GlobalLock(memory).cast::<u32>();
                let value = (!effect.is_null()).then(|| effect.read_unaligned());
                let _ = GlobalUnlock(memory);
                value
            });
        Some(ClipboardFiles {
            paths,
            cut: effect.is_some_and(|effect| effect & DROPEFFECT_MOVE.0 != 0),
        })
    }
}

/// Puts files in the clipboard, ready to be pasted in any program.
///
/// # Errors
/// Returns [`CoreError::Win32`] if another program holds the clipboard.
pub fn write_clipboard(owner: WindowHandle, files: &ClipboardFiles) -> Result<()> {
    let header = DROPFILES {
        pFiles: u32::try_from(size_of::<DROPFILES>()).unwrap_or_default(),
        fWide: true.into(),
        ..DROPFILES::default()
    };
    // SAFETY: A packed structure without padding, read as bytes.
    let mut list = unsafe {
        std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>())
    }
    .to_vec();
    for path in &files.paths {
        list.extend(
            wide(path.as_os_str())
                .into_iter()
                .flat_map(u16::to_ne_bytes),
        );
    }
    list.extend([0, 0]);
    let effect = if files.cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };

    let _clipboard = Clipboard::open(owner)?;
    // SAFETY: The clipboard is open and belongs to `owner` once emptied.
    unsafe { EmptyClipboard() }.map_err(|err| CoreError::from_windows("EmptyClipboard", &err))?;
    give_to_clipboard(u32::from(CF_HDROP.0), &list)?;
    give_to_clipboard(drop_effect_format(), &effect.0.to_ne_bytes())
}

/// Empties the clipboard, once cut files have been moved.
pub fn clear_clipboard(owner: WindowHandle) {
    if let Ok(_clipboard) = Clipboard::open(owner) {
        // SAFETY: The clipboard is open.
        let _ = unsafe { EmptyClipboard() };
    }
}

/// The clipboard, open until dropped.
struct Clipboard;

impl Clipboard {
    fn open(owner: WindowHandle) -> Result<Self> {
        const ATTEMPTS: u32 = 5;
        for attempt in 1.. {
            // SAFETY: `owner` is a window of this process; closed on drop.
            match unsafe { OpenClipboard(Some(owner.as_hwnd())) } {
                Ok(()) => break,
                Err(err) if attempt == ATTEMPTS => {
                    return Err(CoreError::from_windows("OpenClipboard", &err));
                }
                // Another program is reading it, which only lasts an instant.
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        Ok(Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: Opened by `open`, on the same thread.
        let _ = unsafe { CloseClipboard() };
    }
}

fn drop_effect_format() -> u32 {
    // SAFETY: Registers, or finds again, a well-known format name.
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

/// Hands a copy of `data` over to the clipboard, which must be open.
fn give_to_clipboard(format: u32, data: &[u8]) -> Result<()> {
    // SAFETY: The block is as large as `data`, and belongs to the clipboard once accepted.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len())
            .map_err(|err| CoreError::from_windows("GlobalAlloc", &err))?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(CoreError::InvalidArgument("clipboard memory"));
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
        let _ = GlobalUnlock(memory);
        if let Err(err) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(CoreError::from_windows("SetClipboardData", &err));
        }
    }
    Ok(())
}

/// Opens the properties window of Windows, and returns once it is closed.
///
/// # Errors
/// Returns [`CoreError::Win32`] if the item does not exist.
pub fn show_properties(path: &Path) -> Result<()> {
    with_shell_thread(|| {
        let name = wide(path.as_os_str());
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let shown = unsafe {
            SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(name.as_ptr()), PCWSTR::null())
        };
        if shown.as_bool() {
            Ok(())
        } else {
            Err(CoreError::from_windows(
                "SHObjectProperties",
                &windows::core::Error::from_thread(),
            ))
        }
    })
}

/// What the original Windows menu opens on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSubject {
    /// Files and folders, all from the same place.
    Items(Vec<PathBuf>),
    /// The empty space of a folder.
    Background(PathBuf),
}

/// Opens the original Windows menu at the pointer, with the entries added by other programs, and
/// returns once the chosen command is over.
///
/// # Errors
/// Returns [`CoreError::Win32`] if an item disappeared or Windows has no menu for it.
pub fn show_windows_menu(subject: &MenuSubject) -> Result<()> {
    with_shell_thread(|| {
        let menu = match subject {
            MenuSubject::Items(paths) => items_menu(paths)?,
            MenuSubject::Background(folder) => {
                let item: IShellItem = shell_item(&folder.to_string_lossy())?;
                // SAFETY: COM is ready on this thread.
                unsafe { item.BindToHandler(None, &BHID_SFViewObject) }
                    .map_err(|err| CoreError::from_windows("BindToHandler(folder menu)", &err))?
            }
        };
        run_menu(&menu)
    })
}

fn items_menu(paths: &[PathBuf]) -> Result<IContextMenu> {
    /// Item identifiers, freed on drop.
    struct Ids(Vec<*const ITEMIDLIST>);
    impl Drop for Ids {
        fn drop(&mut self) {
            for id in &self.0 {
                // SAFETY: Allocated by `SHParseDisplayName` and freed once.
                unsafe { ILFree(Some(*id)) };
            }
        }
    }
    let mut ids = Ids(Vec::with_capacity(paths.len()));
    for path in paths {
        let name = wide(path.as_os_str());
        let mut id = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and `id` receives an allocation owned by `ids`.
        unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &raw mut id, 0, None) }
            .map_err(|err| CoreError::from_windows("SHParseDisplayName", &err))?;
        ids.0.push(id);
    }
    // SAFETY: The identifiers live until the end of the function.
    unsafe {
        SHCreateShellItemArrayFromIDLists(&ids.0)
            .and_then(|items| items.BindToHandler(None, &BHID_SFUIObject))
    }
    .map_err(|err| CoreError::from_windows("BindToHandler(menu)", &err))
}

thread_local! {
    /// Menu being shown, which draws and fills some of its entries itself.
    static OPEN_MENU: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn menu_window(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(
        message,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) && let Some(menu) = OPEN_MENU.with_borrow(Clone::clone)
    {
        // SAFETY: Forwards the message untouched to the menu it is about.
        unsafe {
            if let Ok(menu) = menu.cast::<IContextMenu3>() {
                let mut result = LRESULT(0);
                if menu
                    .HandleMenuMsg2(message, wparam, lparam, Some(&raw mut result))
                    .is_ok()
                {
                    return result;
                }
            } else if let Ok(menu) = menu.cast::<IContextMenu2>()
                && menu.HandleMenuMsg(message, wparam, lparam).is_ok()
            {
                return LRESULT(isize::from(message != WM_INITMENUPOPUP));
            }
        }
    }
    // SAFETY: Default processing of a message received by this window.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Shows `menu` and runs the chosen entry.
fn run_menu(menu: &IContextMenu) -> Result<()> {
    const CLASS: PCWSTR = w!("RexplorerFilesMenu");
    const FIRST: u32 = 1;
    const LAST: u32 = 0x7FFF;
    let failed = |api: &'static str| move |err| CoreError::from_windows(api, &err);

    // SAFETY: The window and the menu belong to this thread and are destroyed below; the class
    // stays registered, and registering it again only fails.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(failed("GetModuleHandleW"))?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(menu_window),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..WNDCLASSW::default()
        });
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(failed("CreateWindowExW"))?;
        let entries = match CreatePopupMenu() {
            Ok(entries) => entries,
            Err(err) => {
                let _ = DestroyWindow(window);
                return Err(CoreError::from_windows("CreatePopupMenu", &err));
            }
        };

        OPEN_MENU.set(Some(menu.clone()));
        let result = menu
            .QueryContextMenu(entries, 0, FIRST, LAST, CMF_NORMAL)
            .ok()
            .map_err(failed("QueryContextMenu"))
            .map(|()| {
                let mut at = POINT::default();
                let _ = GetCursorPos(&raw mut at);
                // Without this, clicking elsewhere would not close the menu.
                let _ = SetForegroundWindow(window);
                let chosen = TrackPopupMenuEx(
                    entries,
                    (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                    at.x,
                    at.y,
                    window,
                    None,
                );
                let Some(command) = u32::try_from(chosen.0)
                    .ok()
                    .and_then(|chosen| chosen.checked_sub(FIRST))
                else {
                    return;
                };
                let info = CMINVOKECOMMANDINFO {
                    cbSize: u32::try_from(size_of::<CMINVOKECOMMANDINFO>()).unwrap_or_default(),
                    hwnd: window,
                    // A number in place of a name, as Windows expects from a menu.
                    lpVerb: PCSTR(std::ptr::without_provenance(command as usize)),
                    nShow: SW_SHOWNORMAL.0,
                    ..CMINVOKECOMMANDINFO::default()
                };
                // Programs report here that the person cancelled: nothing to announce.
                if let Err(err) = menu.InvokeCommand(&raw const info) {
                    tracing::debug!(%err, "Windows menu command ended early");
                }
            });
        OPEN_MENU.set(None);
        let _ = DestroyMenu(entries);
        let _ = DestroyWindow(window);
        result
    }
}

/// Runs `work`, then keeps the thread alive as long as the windows it opened need it.
fn with_shell_thread<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    with_com(|| {
        let mut users = 0i32;
        let mut reference = None;
        // SAFETY: `users` outlives every reference, since the loop below waits for the last one.
        unsafe {
            if SHCreateThreadRef(&raw mut users, &raw mut reference).is_ok() {
                let _ = SHSetThreadRef(reference.as_ref());
            }
        }
        let result = work();
        // SAFETY: Takes back what was set above.
        unsafe {
            let _ = SHSetThreadRef(None);
        }
        drop(reference);
        loop {
            let mut message = MSG::default();
            // SAFETY: Plain message loop of this thread; `users` is only touched by other threads
            // through interlocked operations, hence the volatile read.
            unsafe {
                while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                }
                if (&raw const users).read_volatile() <= 0 {
                    break;
                }
                MsgWaitForMultipleObjectsEx(None, 100, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
        result
    })
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty folder of its own for a test, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("rexplorer-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).expect("create the test folder");
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sorts_numbers_and_accents_like_a_person() {
        let mut names = [
            "fichier 10",
            "zoo",
            "École",
            "fichier 2",
            "eau",
            "FICHIER 3",
        ];
        names.sort_by_cached_key(|name| sort_key(name, Language::French));
        assert_eq!(
            names,
            [
                "eau",
                "École",
                "fichier 2",
                "FICHIER 3",
                "fichier 10",
                "zoo"
            ]
        );
    }

    #[test]
    fn rename_never_replaces_a_file() {
        let folder = Folder::new("rename");
        let (one, two) = (folder.0.join("one.txt"), folder.0.join("two.txt"));
        std::fs::write(&one, "1").expect("write");
        std::fs::write(&two, "2").expect("write");
        assert!(rename(&one, &two).is_err());
        assert_eq!(std::fs::read_to_string(&two).expect("read"), "2");
        // Changing only the case is allowed.
        rename(&one, &folder.0.join("ONE.txt")).expect("change the case");
    }

    #[test]
    fn copies_then_moves() {
        let progress = Arc::new(Progress::default());
        let folder = Folder::new("transfer");
        let file = folder.0.join("note.txt");
        let target = folder.0.join("target");
        std::fs::write(&file, "hello").expect("write");
        std::fs::create_dir(&target).expect("create");

        transfer(std::slice::from_ref(&file), &target, false, &progress).expect("copy");
        assert!(file.exists() && target.join("note.txt").exists());
        // Next to the original, the copy takes another name.
        transfer(std::slice::from_ref(&file), &folder.0, false, &progress).expect("duplicate");
        assert_eq!(std::fs::read_dir(&folder.0).expect("list").count(), 3);

        std::fs::remove_file(target.join("note.txt")).expect("remove");
        transfer(std::slice::from_ref(&file), &target, true, &progress).expect("move");
        assert!(!file.exists() && target.join("note.txt").exists());
        // Already there: nothing to do, and no error.
        transfer(&[target.join("note.txt")], &target, true, &progress).expect("stay");
    }

    #[test]
    fn deletes_for_good_and_reports() {
        let folder = Folder::new("delete");
        let items: Vec<OsString> = (0..20)
            .map(|index| {
                let path = folder.0.join(format!("{index}.txt"));
                std::fs::write(&path, "x").expect("write");
                path.into_os_string()
            })
            .collect();
        let count = || std::fs::read_dir(&folder.0).expect("list").count();

        let stopped = Arc::new(Progress::default());
        stopped.cancel();
        delete_forever(&items, &stopped).expect("stop");
        assert_eq!(count(), 20);

        let progress = Arc::new(Progress::default());
        delete_forever(&items, &progress).expect("delete");
        assert_eq!(count(), 0);
        assert_eq!(progress.fraction(), Some(1.0));
        assert!(delete_forever(&items[..1], &progress).is_err());
    }

    #[test]
    fn names_kinds_and_dates() {
        assert_ne!(type_name(OsStr::new("a.txt"), false), "");
        assert_ne!(type_name(OsStr::new("a"), true), "");
        let date = file_date(
            UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
            Language::French,
        );
        assert!(
            date.starts_with("14/11/2023") || date.starts_with("15/11/2023"),
            "{date}"
        );
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(clock_time(time).and_then(from_clock_time), Some(time));
        assert_eq!(from_clock_time([2024, 13, 1, 0, 0, 0]), None);
    }

    #[test]
    fn windows_has_a_menu_for_several_files() {
        let folder = Folder::new("menu");
        let paths = ["a.txt", "b.txt"].map(|name| folder.0.join(name));
        for path in &paths {
            std::fs::write(path, "").expect("write");
        }
        with_com(|| {
            assert!(items_menu(&paths).is_ok());
            assert!(items_menu(&[folder.0.join("missing")]).is_err());
        });
    }
}
