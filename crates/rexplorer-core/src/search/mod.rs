//! Instant search by name over whole drives.
//!
//! The names of every file are kept in memory ([`Index`]), so that a search never touches the
//! disk. `rexplorer-svc` fills one index per NTFS drive straight from the file table of the drive
//! ([`ntfs`]), keeps it up to date from its change journal, and answers through [`pipe`].

mod index;
pub mod ntfs;
pub mod pipe;
mod query;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
};

pub use index::{Index, Match, Node};
pub use query::Query;

/// Most results one search returns.
pub const MAX_RESULTS: usize = 2000;

/// Lets the interface go first while this thread reads a drive.
pub fn yield_to_interface() {
    // SAFETY: Only changes the priority of the calling thread, whose handle needs no closing.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
}

/// What to look for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Words the name must contain, in any order. `*` and `?` stand for any letters.
    pub text: String,
    /// Only look inside this folder; everywhere when `None`.
    pub folder: Option<PathBuf>,
    /// Also find hidden files, and files inside hidden folders.
    pub hidden: bool,
    pub limit: usize,
}

/// File or folder found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    /// Lower is better.
    pub rank: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// Best results first.
    pub hits: Vec<Hit>,
    /// There are more results than the limit.
    pub more: bool,
    /// Drives still being read: their files are missing for now.
    pub reading: Vec<PathBuf>,
    /// Drives this answer speaks for.
    pub drives: Vec<PathBuf>,
}

impl Answer {
    /// Adds the results of another drive, keeping the best ones first.
    pub fn merge(&mut self, other: Self, limit: usize) {
        self.hits.extend(other.hits);
        self.hits
            .sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.path.cmp(&b.path)));
        self.more |= other.more || self.hits.len() > limit;
        self.hits.truncate(limit);
        self.reading.extend(other.reading);
        self.drives.extend(other.drives);
    }
}
