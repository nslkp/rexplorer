//! Load of the graphics cards, through the performance counters of Windows.

use std::collections::HashMap;

use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{HSTRING, PCWSTR};

use crate::error::{CoreError, Result};
use crate::monitor::{Gpu, Load};

pub(super) struct GpuCounters {
    query: PDH_HQUERY,
    engines: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    /// Aligned for the items of Windows.
    buffer: Vec<u64>,
}

impl Drop for GpuCounters {
    fn drop(&mut self) {
        // SAFETY: opened by `new`, and closed only here.
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl GpuCounters {
    pub fn new() -> Result<Self> {
        let check = |code: u32| match code {
            0 => Ok(()),
            code => Err(CoreError::from_win32_code("performance counters", code)),
        };
        let mut counters = Self {
            query: PDH_HQUERY::default(),
            engines: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
            buffer: Vec::new(),
        };
        // SAFETY: valid places and texts. The query closes with `counters`.
        unsafe {
            check(PdhOpenQueryW(PCWSTR::null(), 0, &raw mut counters.query))?;
            for (path, counter) in [
                (
                    r"\GPU Engine(*)\Utilization Percentage",
                    &raw mut counters.engines,
                ),
                (
                    r"\GPU Adapter Memory(*)\Dedicated Usage",
                    &raw mut counters.memory,
                ),
            ] {
                let path = HSTRING::from(path);
                check(PdhAddEnglishCounterW(counters.query, &path, 0, counter))?;
            }
        }
        Ok(counters)
    }

    /// The cards, and the load of each process that uses them.
    pub fn read(&mut self) -> Option<(Gpu, HashMap<u32, Load>)> {
        // SAFETY: the query is open.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let mut engines: HashMap<String, Load> = HashMap::new();
        let mut processes: HashMap<u32, Load> = HashMap::new();
        self.each(self.engines, |name, value| {
            #[allow(clippy::cast_possible_truncation)] // A percentage.
            let load = (value / 100.0) as Load;
            if let Some((pid, engine)) = parse_engine(name).filter(|_| load > 0.0) {
                *engines.entry(engine.to_owned()).or_default() += load;
                let highest = processes.entry(pid).or_default();
                *highest = highest.max(load.min(1.0));
            }
        });
        let mut memory = 0.0_f64;
        self.each(self.memory, |_, value| memory = memory.max(value));
        let load = engines.into_values().fold(0.0, Load::max).min(1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Bytes.
        let memory = memory as u64;
        Some((Gpu { load, memory }, processes))
    }

    /// Calls `found` with every part of `counter` and its value.
    fn each(&mut self, counter: PDH_HCOUNTER, mut found: impl FnMut(&str, f64)) {
        let (mut size, mut count) = (0, 0);
        // The first call only tells the size.
        // SAFETY: without a buffer, Windows only writes in `size` and `count`.
        unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &raw mut size,
                &raw mut count,
                None,
            );
        }
        self.buffer
            .resize(usize::try_from(size).unwrap_or_default().div_ceil(8), 0);
        let items = self
            .buffer
            .as_mut_ptr()
            .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: the buffer has the size that Windows asked for. On success it starts with `count`
        // items, whose names lie in it too.
        unsafe {
            let status = PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &raw mut size,
                &raw mut count,
                Some(items),
            );
            if status != 0 || size == 0 {
                return;
            }
            let count = usize::try_from(count).unwrap_or_default();
            for item in std::slice::from_raw_parts(items, count) {
                // Any other status than 0 or 1 has no value: the very first reading, for instance.
                if item.FmtValue.CStatus <= 1
                    && let Ok(name) = item.szName.to_string()
                {
                    found(&name, item.FmtValue.Anonymous.doubleValue);
                }
            }
        }
    }
}

/// Process and engine in a name such as `pid_4_luid_0x0_0x1_phys_0_eng_2_engtype_3D`.
fn parse_engine(name: &str) -> Option<(u32, &str)> {
    let (pid, engine) = name.strip_prefix("pid_")?.split_once('_')?;
    Some((pid.parse().ok()?, engine))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_are_shared_between_processes() {
        let name = "pid_9416_luid_0x00000000_0x0001_phys_0_eng_2_engtype_3D";
        let (pid, engine) = parse_engine(name).unwrap();
        assert_eq!(pid, 9416);
        assert_eq!(engine, "luid_0x00000000_0x0001_phys_0_eng_2_engtype_3D");
        assert_eq!(parse_engine("_Total"), None);
    }
}
