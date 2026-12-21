//! CPU load and memory use, from Windows itself.
//!
//! CPU load is the performance counter Task Manager shows on Windows 10 and 11,
//! `\Processor Information(_Total)\% Processor Utility` (it accounts for boost clocks, unlike
//! the older `% Processor Time`, which is the fallback). Each sample covers the time since the
//! previous one. Memory comes from GlobalMemoryStatusEx: installed minus available.

use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::log;

const COUNTERS: [&str; 2] = [r"\Processor Information(_Total)\% Processor Utility", r"\Processor(_Total)\% Processor Time"];

pub struct CpuLoad {
    query: isize,
    counter: isize,
}

impl CpuLoad {
    pub fn open() -> Option<Self> {
        unsafe {
            let mut query = 0isize;
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                log!("CPU load: no performance counters");
                return None;
            }
            for path in COUNTERS {
                let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                let mut counter = 0isize;
                if PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) == 0 {
                    // The first collection only sets the starting point.
                    PdhCollectQueryData(query);
                    return Some(Self { query, counter });
                }
            }
            log!("CPU load: counter unavailable");
            PdhCloseQuery(query);
            None
        }
    }

    /// Percent since the previous call.
    pub fn read(&mut self) -> Option<f32> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let mut value: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
            if PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut value) != 0 || value.CStatus != 0 {
                return None;
            }
            Some((value.Anonymous.doubleValue as f32).clamp(0.0, 100.0))
        }
    }
}

impl Drop for CpuLoad {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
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
