//! What the PC is doing: processor, memory, disks, network, graphics card and processes.
//!
//! Windows only counts, since it started. A [`Sampler`] compares two readings, so that each
//! [`Sample`] is the exact average since the one before, however long that was.

mod gpu;
pub mod history;
mod process;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::{HANDLE, STATUS_INFO_LENGTH_MISMATCH};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::core::{HSTRING, Owned};

use crate::error::{CoreError, Result};

use gpu::GpuCounters;
pub use process::{Identity, Outcome, Process, ProcessKey, describe, end, set_suspended};

/// Share of something: 0 idle, 1 all of it.
pub type Load = f32;

#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub cpu: Load,
    pub cores: Vec<Load>,
    pub memory: Memory,
    pub disk: Disk,
    /// Bytes per second.
    pub received: u64,
    pub sent: u64,
    /// `None` without a graphics card that Windows follows.
    pub gpu: Option<Gpu>,
    pub processes: Vec<Process>,
}

/// In bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
    /// Files kept at hand, given back as soon as a program needs the room.
    pub cached: u64,
    pub committed: u64,
    pub commit_limit: u64,
}

impl Memory {
    #[must_use]
    pub const fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    #[must_use]
    pub fn load(&self) -> Load {
        share(self.used(), self.total)
    }
}

/// All the disks together, in bytes per second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Disk {
    pub read: u64,
    pub written: u64,
    /// Of the busiest one.
    pub busy: Load,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Gpu {
    /// Of the busiest part of the busiest card, as Windows shows it.
    pub load: Load,
    /// Bytes of its own memory in use.
    pub memory: u64,
}

/// `part` out of `whole`.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // For display.
#[must_use]
pub fn share(part: u64, whole: u64) -> Load {
    if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64).clamp(0.0, 1.0) as f32
    }
}

/// Counts read from Windows at one moment.
struct Counts {
    at: Instant,
    /// Idle and total time of each core.
    cores: Vec<(u64, u64)>,
    /// Processor time and bytes read and written, by process.
    processes: HashMap<ProcessKey, (u64, u64)>,
    disks: Vec<DISK_PERFORMANCE>,
    received: u64,
    sent: u64,
}

/// Follows the PC. Made for a thread of its own: some answers of Windows take a while.
pub struct Sampler {
    buffer: Vec<u64>,
    last: Option<Counts>,
    disks: Vec<Owned<HANDLE>>,
    gpu: Option<GpuCounters>,
    known: HashMap<ProcessKey, Arc<Identity>>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    #[must_use]
    pub fn new() -> Self {
        Self {
            buffer: vec![0; 64 * 1024],
            last: None,
            disks: open_disks(),
            gpu: GpuCounters::new()
                .inspect_err(|err| tracing::warn!(%err, "The graphics card is not followed"))
                .ok(),
            known: HashMap::new(),
        }
    }

    /// Average since the last call. The first one has no rates yet.
    ///
    /// # Errors
    /// Returns [`CoreError::Win32`] if Windows does not give its processes.
    pub fn sample(&mut self) -> Result<Sample> {
        /// `SystemProcessInformation`
        const PROCESSES: i32 = 5;

        self.query(PROCESSES)?;
        let found = process::parse(&self.buffer);
        let cores = self.cores()?;
        let (received, sent) = network();
        let now = Counts {
            at: Instant::now(),
            cores,
            processes: found
                .iter()
                .map(|process| (process.key, (process.time, process.transferred)))
                .collect(),
            disks: self
                .disks
                .iter()
                .filter_map(|disk| read_disk(**disk))
                .collect(),
            received,
            sent,
        };
        let (gpu, gpu_loads) = self
            .gpu
            .as_mut()
            .and_then(GpuCounters::read)
            .map_or((None, HashMap::new()), |(gpu, loads)| (Some(gpu), loads));

        let last = self.last.take();
        let rates = Rates::new(last.as_ref(), &now);
        self.known.retain(|key, _| now.processes.contains_key(key));
        let processes = found
            .into_iter()
            .map(|process| {
                let (cpu, disk) = rates.of(&process);
                let gpu = gpu_loads.get(&process.key.pid).copied().unwrap_or_default();
                let identity = self
                    .known
                    .entry(process.key)
                    .or_insert_with(|| Arc::new(Identity::new(process.key.pid, &process.name)));
                process.into_process(Arc::clone(identity), cpu, disk, gpu)
            })
            .collect();
        let (cpu, cores) = rates.cores();
        let sample = Sample {
            cpu,
            cores,
            memory: memory()?,
            disk: rates.disk(),
            received: rates.per_second(rates.before(|last| last.received), received),
            sent: rates.per_second(rates.before(|last| last.sent), sent),
            gpu,
            processes,
        };
        self.last = Some(now);
        Ok(sample)
    }

    /// Fills the buffer with an answer of unknown length, and returns that length in bytes.
    fn query(&mut self, class: i32) -> Result<usize> {
        loop {
            let size = u32::try_from(size_of_val(&self.buffer[..])).unwrap_or(u32::MAX);
            let mut length = 0;
            // SAFETY: Windows writes at most `size` bytes in the buffer, aligned for any of its
            // structures.
            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_INFORMATION_CLASS(class),
                    self.buffer.as_mut_ptr().cast(),
                    size,
                    &raw mut length,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                // Processes start meanwhile: some more room than asked.
                let words = usize::try_from(length).unwrap_or_default() / 8 + 8 * 1024;
                self.buffer.resize(words.max(self.buffer.len() + 1), 0);
                continue;
            }
            status
                .ok()
                .map_err(|err| CoreError::from_windows("NtQuerySystemInformation", &err))?;
            return Ok(usize::try_from(length).unwrap_or_default());
        }
    }

    fn cores(&mut self) -> Result<Vec<(u64, u64)>> {
        /// `SystemProcessorPerformanceInformation`
        const CORES: i32 = 8;
        /// Words of one core: idle, kernel (idle included), user, and two parts of the kernel time.
        const WORDS: usize = 6;

        let length = self.query(CORES)? / 8;
        Ok(self.buffer[..length.min(self.buffer.len())]
            .chunks_exact(WORDS)
            .map(|core| (core[0], core[1] + core[2]))
            .collect())
    }
}

/// Compares two readings.
struct Rates<'a> {
    last: Option<&'a Counts>,
    now: &'a Counts,
    seconds: f64,
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // For display.
impl<'a> Rates<'a> {
    fn new(last: Option<&'a Counts>, now: &'a Counts) -> Self {
        let seconds = last.map_or(0.0, |last| (now.at - last.at).as_secs_f64());
        Self { last, now, seconds }
    }

    fn before(&self, read: impl Fn(&Counts) -> u64) -> Option<u64> {
        self.last.map(read)
    }

    fn per_second(&self, before: Option<u64>, now: u64) -> u64 {
        match before {
            // A card that was unplugged takes its count away.
            Some(before) if self.seconds > 0.0 => {
                (now.saturating_sub(before) as f64 / self.seconds) as u64
            }
            _ => 0,
        }
    }

    /// Share of the whole processor and bytes per second.
    fn of(&self, process: &process::Raw) -> (Load, u64) {
        let Some(last) = self.last else {
            return (0.0, 0);
        };
        // Everything a new process did is recent.
        let (time, transferred) = last
            .processes
            .get(&process.key)
            .copied()
            .unwrap_or_default();
        // Windows counts in tenths of a microsecond.
        let room = self.seconds * 1e7 * self.now.cores.len().max(1) as f64;
        let cpu = process.time.saturating_sub(time) as f64 / room.max(1.0);
        (
            cpu.clamp(0.0, 1.0) as f32,
            self.per_second(Some(transferred), process.transferred),
        )
    }

    fn cores(&self) -> (Load, Vec<Load>) {
        let Some(last) = self.last else {
            return (0.0, vec![0.0; self.now.cores.len()]);
        };
        let cores: Vec<Load> = self
            .now
            .cores
            .iter()
            .zip(&last.cores)
            .map(|(now, last)| {
                let total = now.1.saturating_sub(last.1);
                share(total.saturating_sub(now.0.saturating_sub(last.0)), total)
            })
            .collect();
        let mean = cores.iter().sum::<Load>() / cores.len().max(1) as f32;
        (mean, cores)
    }

    fn disk(&self) -> Disk {
        let Some(last) = self.last else {
            return Disk::default();
        };
        let mut all = Disk::default();
        for (now, last) in self.now.disks.iter().zip(&last.disks) {
            let since = |now: i64, last: i64| now.saturating_sub(last).max(0).cast_unsigned();
            all.read += self.per_second(Some(0), since(now.BytesRead, last.BytesRead));
            all.written += self.per_second(Some(0), since(now.BytesWritten, last.BytesWritten));
            let time = since(now.QueryTime, last.QueryTime);
            let idle = since(now.IdleTime, last.IdleTime);
            all.busy = all.busy.max(share(time.saturating_sub(idle), time));
        }
        all
    }
}

fn memory() -> Result<Memory> {
    let mut info = PERFORMANCE_INFORMATION::default();
    let size = u32::try_from(size_of_val(&info)).unwrap_or_default();
    // SAFETY: `info` is a valid place of the given size.
    unsafe { GetPerformanceInfo(&raw mut info, size) }
        .map_err(|err| CoreError::from_windows("GetPerformanceInfo", &err))?;
    let bytes = |pages: usize| (pages as u64).saturating_mul(info.PageSize as u64);
    Ok(Memory {
        total: bytes(info.PhysicalTotal),
        available: bytes(info.PhysicalAvailable),
        cached: bytes(info.SystemCache),
        committed: bytes(info.CommitTotal),
        commit_limit: bytes(info.CommitLimit),
    })
}

/// The counts of a disk can be read without opening its content, which takes no administrator.
fn open_disks() -> Vec<Owned<HANDLE>> {
    (0..16)
        .filter_map(|index| {
            let name = HSTRING::from(format!(r"\\.\PhysicalDrive{index}"));
            // SAFETY: the name outlives the call, and `Owned` closes the handle.
            unsafe {
                CreateFileW(
                    &name,
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES::default(),
                    None,
                )
                .map(|handle| Owned::new(handle))
            }
            .ok()
        })
        .collect()
}

fn read_disk(disk: HANDLE) -> Option<DISK_PERFORMANCE> {
    let mut counts = DISK_PERFORMANCE::default();
    let mut length = 0;
    // SAFETY: `counts` is a valid place of the given size.
    unsafe {
        DeviceIoControl(
            disk,
            IOCTL_DISK_PERFORMANCE,
            None,
            0,
            Some((&raw mut counts).cast()),
            u32::try_from(size_of_val(&counts)).unwrap_or_default(),
            Some(&raw mut length),
            None,
        )
    }
    .ok()?;
    Some(counts)
}

/// Bytes received and sent by the network cards.
fn network() -> (u64, u64) {
    /// Real cards only: the same bytes also go through virtual ones.
    const HARDWARE: u8 = 1;

    let mut table = std::ptr::null_mut();
    // SAFETY: on success, Windows gives a table of `NumEntries` rows, freed once read.
    unsafe {
        if GetIfTable2(&raw mut table).is_err() || table.is_null() {
            return (0, 0);
        }
        let count = usize::try_from((*table).NumEntries).unwrap_or_default();
        let rows = std::slice::from_raw_parts((&raw const (*table).Table).cast(), count);
        let sum = rows
            .iter()
            .filter(
                |row: &&windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2| {
                    row.InterfaceAndOperStatusFlags._bitfield & HARDWARE != 0
                },
            )
            .fold((0_u64, 0_u64), |(received, sent), row| {
                (
                    received.wrapping_add(row.InOctets),
                    sent.wrapping_add(row.OutOctets),
                )
            });
        FreeMibTable(table.cast());
        sum
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn follows_this_very_process() {
        let mut sampler = Sampler::new();
        sampler.sample().unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(300) {
            std::hint::black_box(start.elapsed());
        }
        let read = Instant::now();
        let sample = sampler.sample().unwrap();
        println!("read in {:?}", read.elapsed());
        let me = sample
            .processes
            .iter()
            .find(|process| process.key.pid == std::process::id())
            .expect("this process");
        // One core of them all was busy.
        let core = share(1, sample.cores.len() as u64);
        assert!(me.cpu > core * 0.5 && me.cpu < core * 2.0, "{}", me.cpu);
        assert!(sample.cpu >= me.cpu * 0.5 && sample.cpu <= 1.0);
        assert!(me.memory > 100_000 && !me.is_suspended);
        assert_eq!(me.identity.path, std::env::current_exe().ok());
        assert!(sample.memory.total > 1 << 30 && sample.memory.load() > 0.0);
        println!("{:?} {:?} {:?}", sample.memory, sample.disk, sample.gpu);
    }
}
