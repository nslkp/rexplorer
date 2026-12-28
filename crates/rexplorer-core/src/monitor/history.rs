//! What the PC did during the last [`DAYS`] days: one line per minute, in one file per day.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::monitor::{Load, Sample, Sampler};
use crate::paths;

pub const DAYS: u64 = 30;
const DAY: u64 = 24 * 60 * 60;
const PERIOD: Duration = Duration::from_secs(60);
const EXTENSION: &str = "jsonl";
/// Programs remembered for each minute.
const TOP: usize = 3;

/// Averages over one minute.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Seconds since 1970.
    #[serde(rename = "t")]
    pub at: u64,
    #[serde(rename = "c")]
    pub cpu: Load,
    #[serde(rename = "m")]
    pub memory: Load,
    #[serde(rename = "g")]
    pub gpu: Load,
    /// Bytes per second, as the next ones.
    #[serde(rename = "dr")]
    pub read: u64,
    #[serde(rename = "dw")]
    pub written: u64,
    #[serde(rename = "nr")]
    pub received: u64,
    #[serde(rename = "ns")]
    pub sent: u64,
    /// Programs that used the processor the most, and their share.
    #[serde(rename = "p", default)]
    pub top: Vec<(String, Load)>,
}

impl Point {
    fn new(at: u64, sample: &Sample) -> Self {
        // One in a thousand is precise enough, and takes less room.
        let short = |load: Load| (load * 1000.0).round() / 1000.0;
        let mut programs: Vec<(String, Load)> = Vec::new();
        for process in &sample.processes {
            let name = &process.identity.name;
            match programs.iter_mut().find(|(other, _)| other == name) {
                Some((_, cpu)) => *cpu += process.cpu,
                None => programs.push((name.clone(), process.cpu)),
            }
        }
        programs.sort_by(|a, b| b.1.total_cmp(&a.1));
        programs.truncate(TOP);
        programs.retain_mut(|(_, cpu)| {
            *cpu = short(*cpu);
            *cpu >= 0.005
        });
        Self {
            at,
            cpu: short(sample.cpu),
            memory: short(sample.memory.load()),
            gpu: short(sample.gpu.map_or(0.0, |gpu| gpu.load)),
            read: sample.disk.read,
            written: sample.disk.written,
            received: sample.received,
            sent: sample.sent,
            top: programs,
        }
    }
}

/// Seconds since 1970.
#[must_use]
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn folder() -> Result<PathBuf> {
    Ok(paths::data_dir()?.join("history"))
}

/// Writes one line per minute for as long as this program runs. Several programs may do it: the
/// first one of each minute wins.
pub fn record_in_background() {
    thread::spawn(|| {
        let mut sampler = Sampler::new();
        let _ = sampler.sample();
        loop {
            thread::sleep(PERIOD);
            let written = sampler
                .sample()
                .and_then(|sample| append(&folder()?, &Point::new(now(), &sample)));
            if let Err(err) = written {
                tracing::warn!(%err, "This minute is missing from the history");
            }
        }
    });
}

fn append(folder: &Path, point: &Point) -> Result<()> {
    let path = folder.join(format!("{}.{EXTENSION}", point.at / DAY));
    match fs::metadata(&path).and_then(|file| file.modified()) {
        // Another program does it. A clock set back counts as long ago.
        Ok(at) if at.elapsed().is_ok_and(|age| age < PERIOD / 2) => return Ok(()),
        Ok(_) => {}
        Err(_) => {
            fs::create_dir_all(folder)?;
            forget(folder, point.at / DAY)?;
        }
    }
    let mut line = serde_json::to_vec(point)?;
    line.push(b'\n');
    // In one go, so that two programs never mix their lines.
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)?;
    Ok(())
}

/// Days kept in `folder`, with their file.
fn days(folder: &Path) -> Vec<(u64, PathBuf)> {
    let mut days: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|known| known == EXTENSION))
        .filter_map(|path| Some((path.file_stem()?.to_str()?.parse().ok()?, path)))
        .collect();
    days.sort_unstable();
    days
}

fn forget(folder: &Path, today: u64) -> Result<()> {
    for (day, path) in days(folder) {
        if day + DAYS < today {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// Everything known since `from`, in seconds since 1970, oldest first.
#[must_use]
pub fn load(from: u64) -> Vec<Point> {
    folder().map_or_else(|_| Vec::new(), |folder| read(&folder, from))
}

fn read(folder: &Path, from: u64) -> Vec<Point> {
    let mut points = Vec::new();
    for (_, path) in days(folder).iter().filter(|(day, _)| *day >= from / DAY) {
        let text = fs::read_to_string(path).unwrap_or_default();
        // A line cut by a power failure is left out.
        let lines = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok());
        points.extend(lines.filter(|point: &Point| point.at >= from));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_come_back_and_old_days_go() {
        let folder = std::env::temp_dir().join(format!("rexplorer-history-{}", std::process::id()));
        let today = 20_000 * DAY;
        fs::create_dir_all(&folder).unwrap();
        for day in [19_969, 19_970] {
            fs::write(folder.join(format!("{day}.{EXTENSION}")), "").unwrap();
        }
        let point = Point {
            at: today + 5,
            cpu: 0.25,
            top: vec![("a.exe".to_owned(), 0.2)],
            ..Point::default()
        };
        append(&folder, &point).unwrap();
        // The same minute again.
        append(&folder, &point).unwrap();
        let kept: Vec<_> = days(&folder).into_iter().map(|(day, _)| day).collect();
        assert_eq!(kept, [19_970, 20_000]);
        let path = folder.join(format!("20000.{EXTENSION}"));
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("{\"t\":17");
        fs::write(&path, text).unwrap();
        assert_eq!(read(&folder, today), [point]);
        assert_eq!(read(&folder, today + 6), []);
        fs::remove_dir_all(folder).unwrap();
    }
}
