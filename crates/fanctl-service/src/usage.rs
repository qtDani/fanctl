//! CPU load and clock and memory use, from Windows itself.
//!
//! CPU load is the performance counter Task Manager shows on Windows 10 and 11,
//! `\Processor Information(_Total)\% Processor Utility` (it accounts for boost clocks, unlike
//! the older `% Processor Time`, which is the fallback). The clock is Task Manager's "Speed":
//! `\Processor Information(_Total)\Processor Frequency` (the base clock in MHz) times
//! `% Processor Performance` / 100 (how far above or below base the cores ran on average).
//! Each sample covers the time since the previous one. Memory comes from GlobalMemoryStatusEx:
//! installed minus available.

use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::log;

const LOAD: [&str; 2] = [r"\Processor Information(_Total)\% Processor Utility", r"\Processor(_Total)\% Processor Time"];
const BASE_MHZ: &str = r"\Processor Information(_Total)\Processor Frequency";
const PERFORMANCE: &str = r"\Processor Information(_Total)\% Processor Performance";
/// pdh.h: don't cap percentages at 100 (`% Processor Performance` goes above it while boosting).
const PDH_FMT_NOCAP100: u32 = 0x8000;

pub struct CpuCounters {
    query: isize,
    load: Option<isize>,
    /// Base frequency and performance.
    clock: Option<(isize, isize)>,
}

impl CpuCounters {
    pub fn open() -> Option<Self> {
        unsafe {
            let mut query = 0isize;
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                log!("CPU load: no performance counters");
                return None;
            }
            let load = LOAD.iter().find_map(|path| add_counter(query, path));
            let clock = add_counter(query, BASE_MHZ).zip(add_counter(query, PERFORMANCE));
            if load.is_none() {
                log!("CPU load: counter unavailable");
            }
            if clock.is_none() {
                log!("CPU clock: counters unavailable");
            }
            if load.is_none() && clock.is_none() {
                PdhCloseQuery(query);
                return None;
            }
            // The first collection only sets the starting point.
            PdhCollectQueryData(query);
            Some(Self { query, load, clock })
        }
    }

    /// Load in percent and average clock in MHz since the previous call.
    pub fn read(&mut self) -> (Option<f32>, Option<f32>) {
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return (None, None);
        }
        let load = self.load.and_then(value).map(|v| (v as f32).clamp(0.0, 100.0));
        let clock = self.clock.and_then(|(base, perf)| Some(value(base)? * value(perf)? / 100.0));
        (load, clock.map(|c| c as f32).filter(|c| *c > 0.0))
    }
}

impl Drop for CpuCounters {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

fn add_counter(query: isize, path: &str) -> Option<isize> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut counter = 0isize;
    (unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) } == 0).then_some(counter)
}

fn value(counter: isize) -> Option<f64> {
    unsafe {
        let mut v: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
        let ok = PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100, std::ptr::null_mut(), &mut v) == 0;
        (ok && matches!(v.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)).then_some(v.Anonymous.doubleValue)
    }
}

/// Memory in use and installed, in bytes.
pub fn ram() -> Option<(u64, u64)> {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 {
            return None;
        }
        Some((m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys))
    }
}
