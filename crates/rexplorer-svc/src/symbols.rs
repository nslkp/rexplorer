//! Finds functions inside a Windows DLL by name.
//!
//! Their addresses change with every update of Windows. Microsoft publishes the names of each
//! build on its symbol server, in a PDB file. Only that file is requested, and nothing about the
//! user or the PC is sent.

use std::fmt::Write as _;
use std::path::Path;

use rexplorer_core::registry::{self, Hive, RegistryValue};
use rexplorer_core::service::{DWM_SYMBOLS_VALUE, SERVICE_STATE_SUBKEY};
use rexplorer_core::{CoreError, Result};
use serde::{Deserialize, Serialize};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::contract::{DWM_FUNCTIONS, DWM_LAYOUT, Symbols};

const SERVER: PCWSTR = w!("msdl.microsoft.com");
const HTTPS_PORT: u16 = 443;
const HTTP_OK: u32 = 200;
const TIMEOUT_MS: i32 = 30_000;
/// These files weigh a few megabytes.
const MAX_DOWNLOAD: usize = 64 * 1024 * 1024;

const BAD_MODULE: CoreError = CoreError::InvalidArgument("unreadable Windows DLL");
const BAD_PDB: CoreError = CoreError::InvalidArgument("unreadable symbol file");

/// What is kept from one start to the next.
#[derive(Serialize, Deserialize)]
struct Saved {
    build: String,
    offsets: [u32; DWM_FUNCTIONS.len()],
}

/// Finds the functions of [`DWM_FUNCTIONS`] in the `udwm.dll` at `path`. Slow the first time a
/// build is seen, because its names are downloaded.
///
/// Returns `None` when this build lacks one of them, or arranges its objects differently.
pub fn find(path: &Path) -> Result<Option<Symbols>> {
    let file = std::fs::read(path)?;
    let module = Module::read(&file).ok_or(BAD_MODULE)?;
    let build = module.build;
    if let Some(offsets) = load(&module) {
        return Ok(Some(Symbols { build, offsets }));
    }
    let pdb = download(&module)?;
    let Some(offsets) = locate(&pdb, &module, &DWM_FUNCTIONS)? else {
        return Ok(None);
    };
    if !layout_is_known(&pdb, &module, &file)? {
        return Ok(None);
    }
    let saved = serde_json::to_string(&Saved {
        build: module.key(),
        offsets,
    })?;
    registry::write_value(
        Hive::Hklm,
        SERVICE_STATE_SUBKEY,
        DWM_SYMBOLS_VALUE,
        &RegistryValue::Sz(saved),
    )?;
    tracing::info!(build = module.key(), "New version of Windows recognized");
    Ok(Some(Symbols { build, offsets }))
}

fn load(module: &Module) -> Option<[u32; DWM_FUNCTIONS.len()]> {
    let value = registry::read_value(Hive::Hklm, SERVICE_STATE_SUBKEY, DWM_SYMBOLS_VALUE);
    let Ok(Some(RegistryValue::Sz(json))) = value else {
        return None;
    };
    let saved: Saved = serde_json::from_str(&json).ok()?;
    (saved.build == module.key()).then_some(saved.offsets)
}

/// The parts of a DLL needed to find and read its symbols.
struct Module {
    build: [u8; 20],
    /// Name of the symbol file.
    pdb: String,
    /// Address and size of each section, relative to the module.
    sections: Vec<(u32, u32)>,
    /// Where the code starts in the file.
    code: usize,
}

impl Module {
    fn read(file: &[u8]) -> Option<Self> {
        const DEBUG_DIRECTORY: usize = 6;
        const CODEVIEW: u32 = 2;

        let pe = usize_at(file, 0x3C)?;
        if file.get(pe..pe + 4)? != b"PE\0\0" {
            return None;
        }
        let count = usize::from(u16_at(file, pe + 6)?);
        let optional = pe + 24;
        // Only 64-bit modules have this mark.
        if u16_at(file, optional)? != 0x20B {
            return None;
        }
        let table = optional + usize::from(u16_at(file, pe + 20)?);
        let mut sections = Vec::with_capacity(count);
        let mut raw = Vec::with_capacity(count);
        for header in (0..count).map(|index| table + index * 40) {
            let (size, address) = (u32_at(file, header + 8)?, u32_at(file, header + 12)?);
            sections.push((address, size));
            raw.push(usize_at(file, header + 20)?);
        }

        let directory = optional + 112 + DEBUG_DIRECTORY * 8;
        let (address, size) = (u32_at(file, directory)?, usize_at(file, directory + 4)?);
        let section = sections
            .iter()
            .position(|&(start, size)| (start..start.saturating_add(size)).contains(&address))?;
        let start = raw[section] + usize::try_from(address - sections[section].0).ok()?;
        for entry in (0..size / 28).map(|index| start + index * 28) {
            if u32_at(file, entry + 12)? != CODEVIEW {
                continue;
            }
            let info = usize_at(file, entry + 24)?;
            if file.get(info..info + 4)? != b"RSDS" {
                continue;
            }
            let pdb = text_at(file, info + 24)?;
            // It ends up in a web address.
            let safe = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
            if !pdb.bytes().all(safe) {
                return None;
            }
            return Some(Self {
                build: file.get(info + 4..info + 24)?.try_into().ok()?,
                pdb: pdb.to_owned(),
                code: *raw.first()?,
                sections,
            });
        }
        None
    }

    /// Identity of the build, written the way the symbol server expects it.
    fn key(&self) -> String {
        let id = &self.build;
        let mut key = format!(
            "{:08X}{:04X}{:04X}",
            u32::from_le_bytes([id[0], id[1], id[2], id[3]]),
            u16::from_le_bytes([id[4], id[5]]),
            u16::from_le_bytes([id[6], id[7]]),
        );
        for byte in &id[8..16] {
            let _ = write!(key, "{byte:02X}");
        }
        let age = u32::from_le_bytes([id[16], id[17], id[18], id[19]]);
        let _ = write!(key, "{age:X}");
        key
    }
}

/// Reads the public names of a PDB file. Returns `None` when one of `names` is missing, or shares
/// its code with another function: redirecting it would affect both.
fn locate<const N: usize>(
    pdb: &[u8],
    module: &Module,
    names: &[&str; N],
) -> Result<Option<[u32; N]>> {
    let records = records(pdb, module)?;
    let publics = publics(&records);

    let mut offsets = [0; N];
    for (offset, name) in offsets.iter_mut().zip(names) {
        let mut found = publics.iter().filter(|public| public.name == *name);
        let Some(public) = found.next() else {
            tracing::warn!(name, "Function missing from this Windows");
            return Ok(None);
        };
        let shared = publics.iter().any(|other| {
            (other.section, other.offset) == (public.section, public.offset)
                && other.name != public.name
        });
        let section = usize::from(public.section)
            .checked_sub(1)
            .and_then(|index| module.sections.get(index));
        match section {
            Some(&(address, size)) if !shared && public.offset < size => {
                *offset = address + public.offset;
            }
            _ => {
                tracing::warn!(name, "Function not usable in this Windows");
                return Ok(None);
            }
        }
    }
    Ok(Some(offsets))
}

/// Checks that the functions of [`DWM_LAYOUT`] still use the places we rely on.
fn layout_is_known(pdb: &[u8], module: &Module, file: &[u8]) -> Result<bool> {
    let records = records(pdb, module)?;
    let publics = publics(&records);
    Ok(DWM_LAYOUT.iter().all(|(name, places)| {
        let known = code_of(&publics, name, module, file)
            .is_some_and(|code| places.iter().all(|place| uses(code, *place)));
        if !known {
            tracing::warn!(name, "Objects arranged differently in this Windows");
        }
        known
    }))
}

/// Whether some instruction reaches `place` bytes into an object.
fn uses(code: &[u8], place: u32) -> bool {
    match u8::try_from(place) {
        // Short form: `mov`, `lea` or `cmp`, then a register plus one byte.
        Ok(place) if place < 0x80 => code.windows(3).any(|bytes| {
            matches!(bytes[0], 0x39 | 0x3B | 0x89 | 0x8B | 0x8D)
                && bytes[1] >> 6 == 1
                && bytes[1] & 7 != 4
                && bytes[2] == place
        }),
        _ => code.windows(4).any(|bytes| bytes == place.to_le_bytes()),
    }
}

/// Instructions of a function, up to the next one.
fn code_of<'a>(
    publics: &[Public<'_>],
    name: &str,
    module: &Module,
    file: &'a [u8],
) -> Option<&'a [u8]> {
    let function = publics
        .iter()
        .find(|public| public.name == name && public.section == 1)?;
    let end = publics
        .iter()
        .filter(|other| other.section == 1 && other.offset > function.offset)
        .map(|other| other.offset)
        .min()?;
    let at = |offset: u32| Some(module.code + usize::try_from(offset).ok()?);
    file.get(at(function.offset)?..at(end)?)
}

/// The list of names of a PDB file, once sure that it describes `module`.
fn records(pdb: &[u8], module: &Module) -> Result<Vec<u8>> {
    let pdb = Pdb::read(pdb).ok_or(BAD_PDB)?;
    let info = pdb.stream(1).ok_or(BAD_PDB)?;
    if info.get(12..28) != module.build.get(..16) {
        return Err(CoreError::InvalidArgument("symbols of another build"));
    }
    let debug = pdb.stream(3).ok_or(BAD_PDB)?;
    pdb.stream(usize::from(u16_at(&debug, 20).ok_or(BAD_PDB)?))
        .ok_or(BAD_PDB)
}

struct Public<'a> {
    section: u16,
    offset: u32,
    name: &'a str,
}

fn publics(records: &[u8]) -> Vec<Public<'_>> {
    const PUBLIC: u16 = 0x110E;

    let mut publics = Vec::new();
    let mut at = 0;
    while let (Some(len), Some(kind)) = (u16_at(records, at), u16_at(records, at + 2)) {
        if kind == PUBLIC
            && let (Some(offset), Some(section), Some(name)) = (
                u32_at(records, at + 8),
                u16_at(records, at + 12),
                text_at(records, at + 14),
            )
        {
            publics.push(Public {
                section,
                offset,
                name,
            });
        }
        at += 2 + usize::from(len);
    }
    publics
}

/// A PDB file is a small file system: numbered streams cut into blocks.
struct Pdb<'a> {
    file: &'a [u8],
    block_size: usize,
    /// Size and blocks of each stream.
    streams: Vec<(usize, Vec<usize>)>,
}

impl<'a> Pdb<'a> {
    fn read(file: &'a [u8]) -> Option<Self> {
        const MAGIC: &[u8] = b"Microsoft C/C++ MSF 7.00\r\n\x1ADS\0\0\0";
        const EMPTY: u32 = u32::MAX;

        if !file.starts_with(MAGIC) {
            return None;
        }
        let block_size = usize_at(file, 32)?;
        if !(512..=65_536).contains(&block_size) {
            return None;
        }
        let mut pdb = Self {
            file,
            block_size,
            streams: Vec::new(),
        };
        let size = usize_at(file, 44)?;
        let map = usize_at(file, 52)?.checked_mul(block_size)?;
        let blocks = (0..size.div_ceil(block_size))
            .map(|index| usize_at(file, map + index * 4))
            .collect::<Option<Vec<_>>>()?;
        let directory = pdb.join(size, &blocks)?;

        let count = usize_at(&directory, 0)?;
        let mut at = 4 + count.checked_mul(4)?;
        for index in 0..count {
            let size = match u32_at(&directory, 4 + index * 4)? {
                EMPTY => 0,
                size => usize::try_from(size).ok()?,
            };
            let blocks = (0..size.div_ceil(block_size))
                .map(|index| usize_at(&directory, at + index * 4))
                .collect::<Option<Vec<_>>>()?;
            at += blocks.len() * 4;
            pdb.streams.push((size, blocks));
        }
        Some(pdb)
    }

    fn stream(&self, index: usize) -> Option<Vec<u8>> {
        let (size, blocks) = self.streams.get(index)?;
        self.join(*size, blocks)
    }

    fn join(&self, size: usize, blocks: &[usize]) -> Option<Vec<u8>> {
        // Checked first: a damaged file could announce any size.
        if size > self.file.len() {
            return None;
        }
        let mut data = Vec::with_capacity(size);
        for block in blocks {
            let start = block.checked_mul(self.block_size)?;
            let len = self.block_size.min(size - data.len());
            data.extend_from_slice(self.file.get(start..start.checked_add(len)?)?);
        }
        Some(data)
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn usize_at(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32_at(data, at)?).ok()
}

/// Text up to the next zero.
fn text_at(data: &[u8], at: usize) -> Option<&str> {
    let rest = data.get(at..)?;
    let len = rest.iter().position(|&byte| byte == 0)?;
    std::str::from_utf8(&rest[..len]).ok()
}

struct Connection(*mut std::ffi::c_void);

impl Connection {
    fn new(handle: *mut std::ffi::c_void, context: &'static str) -> Result<Self> {
        if handle.is_null() {
            let err = windows::core::Error::from_thread();
            return Err(CoreError::from_windows(context, &err));
        }
        Ok(Self(handle))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: Owned, closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Downloads the symbol file of `module` from Microsoft, over HTTPS.
fn download(module: &Module) -> Result<Vec<u8>> {
    let failed = |context: &'static str| {
        move |err: windows::core::Error| CoreError::from_windows(context, &err)
    };
    let path = HSTRING::from(format!(
        "/download/symbols/{0}/{1}/{0}",
        module.pdb,
        module.key()
    ));
    // SAFETY: Handles are owned right away and outlive the calls that use them; every buffer is
    // passed with its own size.
    unsafe {
        let session = Connection::new(
            WinHttpOpen(
                w!("Rexplorer"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "WinHttpOpen",
        )?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)
            .map_err(failed("WinHttpSetTimeouts"))?;
        let server = Connection::new(
            WinHttpConnect(session.0, SERVER, HTTPS_PORT, 0),
            "WinHttpConnect",
        )?;
        let request = Connection::new(
            WinHttpOpenRequest(
                server.0,
                w!("GET"),
                &path,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "WinHttpOpenRequest",
        )?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(failed("WinHttpSendRequest"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(failed("WinHttpReceiveResponse"))?;

        let mut status = 0_u32;
        let mut len = 4;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &raw mut len,
            std::ptr::null_mut(),
        )
        .map_err(failed("WinHttpQueryHeaders"))?;
        if status != HTTP_OK {
            return Err(std::io::Error::other(format!("the server answered {status}")).into());
        }

        let mut file = Vec::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let mut read = 0;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                64 * 1024,
                &raw mut read,
            )
            .map_err(failed("WinHttpReadData"))?;
            let Some(part) = usize::try_from(read)
                .ok()
                .and_then(|read| buffer.get(..read))
            else {
                return Err(BAD_PDB);
            };
            if part.is_empty() {
                return Ok(file);
            }
            if file.len() + part.len() > MAX_DOWNLOAD {
                return Err(BAD_PDB);
            }
            file.extend_from_slice(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract;
    use std::ffi::c_void;
    use std::mem::transmute;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        DONT_RESOLVE_DLL_REFERENCES, GetProcAddress, LOAD_LIBRARY_FLAGS, LoadLibraryExW,
    };
    use windows::core::s;

    #[test]
    fn damaged_files_are_refused() {
        assert!(Module::read(b"MZ").is_none());
        assert!(Module::read(&[0xFF; 4096]).is_none());
        assert!(Pdb::read(b"Microsoft C/C++ MSF 7.00\r\n\x1ADS\0\0\0").is_none());
        let mut file = b"Microsoft C/C++ MSF 7.00\r\n\x1ADS\0\0\0".to_vec();
        file.extend_from_slice(&4096_u32.to_le_bytes());
        file.extend_from_slice(&[0xFF; 8192]);
        assert!(Pdb::read(&file).is_none());
    }

    /// Loads the `udwm.dll` of this PC in the test itself, without running it, then checks that
    /// the hooks change what its functions answer, and that nothing is left once removed.
    #[test]
    #[ignore = "downloads the symbols from Microsoft, and needs `cargo build -p rexplorer-dwm`"]
    fn hooks_change_a_harmless_copy_of_udwm() {
        type Entry = extern "system" fn(*mut c_void) -> u32;
        type Margins = extern "system" fn(*const u8, *mut [i32; 4]) -> *mut [i32; 4];
        const MARGINS: &str = "?GetShadowMargins@CWindowBorder@@QEAA?AU_MARGINS@@XZ";

        // Another version can be tried with this variable.
        let path = std::env::var("REXPLORER_UDWM")
            .unwrap_or_else(|_| r"C:\Windows\System32\udwm.dll".to_owned());
        let file = std::fs::read(&path).unwrap();
        let module = Module::read(&file).unwrap();
        let pdb = download(&module).unwrap();
        let offsets = locate(&pdb, &module, &DWM_FUNCTIONS).unwrap().unwrap();
        assert!(layout_is_known(&pdb, &module, &file).unwrap());
        let [margins] = locate(&pdb, &module, &[MARGINS]).unwrap().unwrap();
        assert!(locate(&pdb, &module, &["missing"]).unwrap().is_none());
        let mut symbols = Symbols {
            build: module.build,
            offsets,
        };

        let hooks =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\target\debug\rexplorer_dwm.dll");
        let hooks = HSTRING::from(std::fs::canonicalize(hooks).unwrap().as_os_str());
        // SAFETY: `udwm.dll` is mapped without running, and the function called only reads two
        // numbers in the fake object given to it.
        unsafe {
            let udwm: HMODULE =
                LoadLibraryExW(&HSTRING::from(path), None, DONT_RESOLVE_DLL_REFERENCES).unwrap();
            let hooks = LoadLibraryExW(&hooks, None, LOAD_LIBRARY_FLAGS::default()).unwrap();
            let attach: Entry = transmute(GetProcAddress(hooks, s!("rexplorer_attach")).unwrap());
            let detach: Entry = transmute(GetProcAddress(hooks, s!("rexplorer_detach")).unwrap());
            let margins: Margins = transmute(udwm.0 as usize + margins as usize);
            let shadow = || {
                // A window border at 96 dpi, with the shadow of an active window.
                let mut border = [0_u8; 0x200];
                border[0x114] = 96;
                border[0x118] = 2;
                let mut answer = [0; 4];
                margins(border.as_ptr(), &raw mut answer);
                answer
            };

            let windows = shadow();
            assert!(windows[0] > 0);

            let mut other = symbols;
            other.build[0] ^= 1;
            assert_eq!(attach((&raw mut other).cast()), contract::UNSUPPORTED);
            assert_eq!(attach(std::ptr::null_mut()), contract::UNSUPPORTED);
            assert_eq!(shadow(), windows);

            assert_eq!(attach((&raw mut symbols).cast()), contract::DONE);
            let ours = shadow();
            assert!(ours[0] > windows[0], "{ours:?} {windows:?}");

            assert_eq!(detach(std::ptr::null_mut()), contract::DONE);
            assert_eq!(shadow(), windows);
        }
    }
}
