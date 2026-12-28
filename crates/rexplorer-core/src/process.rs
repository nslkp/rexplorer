//! Processes that must not outlive this one, and memory of the running ones.

use std::os::windows::io::AsRawHandle;
use std::process::Child;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::core::Owned;

use crate::error::{CoreError, Result};

/// Children that Windows stops with this process, even when it crashes, or when the group is
/// dropped. What they start themselves goes on.
#[derive(Debug)]
pub struct ChildGroup(Owned<HANDLE>);

impl ChildGroup {
    /// # Errors
    /// Returns [`CoreError::Win32`] if Windows refuses.
    pub fn new() -> Result<Self> {
        let failed = |err| CoreError::from_windows("process group", &err);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        let size = u32::try_from(size_of_val(&limits)).unwrap_or_default();
        // SAFETY: the limits outlive the call that announces their size, and `Owned` closes the
        // handle that was just made.
        unsafe {
            let job = Owned::new(CreateJobObjectW(None, None).map_err(failed)?);
            SetInformationJobObject(
                *job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size,
            )
            .map_err(failed)?;
            Ok(Self(job))
        }
    }

    /// # Errors
    /// Returns [`CoreError::Win32`] if Windows refuses, for instance when `child` already ended.
    pub fn add(&self, child: &Child) -> Result<()> {
        // SAFETY: `child` keeps its handle open during the call.
        unsafe { AssignProcessToJobObject(*self.0, HANDLE(child.as_raw_handle())) }
            .map_err(|err| CoreError::from_windows("process group", &err))
    }
}

/// Gives back the memory that this process no longer uses. Starting the graphics drivers takes far
/// more than drawing. What is needed after all comes back by itself.
pub fn release_memory() {
    // SAFETY: always valid for the calling process, and never closed.
    if let Err(err) = release_memory_of(unsafe { GetCurrentProcess() }) {
        tracing::debug!(%err, "The unused memory stays");
    }
}

/// `process` must have been opened with `PROCESS_SET_QUOTA`.
pub(crate) fn release_memory_of(process: HANDLE) -> windows::core::Result<()> {
    // SAFETY: Windows checks the handle. Both values together are the documented way to ask.
    unsafe { SetProcessWorkingSetSize(process, usize::MAX, usize::MAX) }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn children_end_with_their_group() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let group = ChildGroup::new().unwrap();
        group.add(&child).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(group);
        // Would last 29 seconds otherwise.
        let start = std::time::Instant::now();
        child.wait().unwrap();
        assert!(start.elapsed().as_secs() < 10);
    }
}
