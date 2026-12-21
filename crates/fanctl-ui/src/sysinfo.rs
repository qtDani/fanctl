// SPDX-License-Identifier: GPL-3.0-or-later
//! Names that don't change while Windows runs, for the dashboard's card headers: the CPU,
//! the motherboard and BIOS (from the registry), and the memory modules (from the SMBIOS
//! tables the BIOS hands to Windows). None of it needs administrator rights.
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;

use crate::sys::wide;

#[derive(Clone, Debug, Default)]
pub struct SysInfo {
    /// "AMD Ryzen 9 9950X3D".
    pub cpu: String,
    /// Physical cores and logical processors.
    pub cores: Option<(usize, usize)>,
    /// "B850 AORUS ELITE WIFI7".
    pub board: String,
    /// "F7b".
    pub bios: String,
    pub memory: Memory,
}

/// The installed memory modules.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// "DDR5".
    pub kind: String,
    /// MT/s the modules run at (configured speed), e.g. 6000.
    pub speed: Option<u32>,
    /// Size of each installed module in bytes.
    pub modules: Vec<u64>,
    /// Memory slots on the board, installed or not.
    pub slots: usize,
    /// "Corsair" (the first module's maker).
    pub maker: String,
}

impl Memory {
    /// "DDR5-6000 · 2 × 16 GB" (or as much of it as is known).
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        match (self.kind.is_empty(), self.speed) {
            (false, Some(s)) => parts.push(format!("{}-{s}", self.kind)),
            (false, None) => parts.push(self.kind.clone()),
            (true, Some(s)) => parts.push(format!("{s} MT/s")),
            _ => {}
        }
        if let Some(&first) = self.modules.first() {
            let gb = first >> 30;
            if self.modules.iter().all(|&m| m == first) {
                parts.push(format!("{} × {gb} GB", self.modules.len()));
            } else {
                parts.push(format!("{} modules", self.modules.len()));
            }
        }
        parts.join(" · ")
    }
}

pub fn load() -> SysInfo {
    let cpu_key = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let bios_key = r"HARDWARE\DESCRIPTION\System\BIOS";
    SysInfo {
        cpu: reg_string(cpu_key, "ProcessorNameString").map(|n| short_cpu(&n)).unwrap_or_default(),
        cores: cores(),
        board: reg_string(bios_key, "BaseBoardProduct").unwrap_or_default(),
        bios: reg_string(bios_key, "BIOSVersion").unwrap_or_default(),
        memory: memory().unwrap_or_default(),
    }
}

/// "AMD Ryzen 9 9950X3D 16-Core Processor" → "AMD Ryzen 9 9950X3D";
/// "Intel(R) Core(TM) i7-14700K" → "Intel Core i7-14700K".
fn short_cpu(name: &str) -> String {
    let mut s = name.replace("(R)", "").replace("(TM)", "").replace(" CPU", "");
    if let Some(at) = s.find(" @") {
        s.truncate(at);
    }
    let words: Vec<&str> = s.split_whitespace().collect();
    let keep = words.iter().position(|w| w.ends_with("-Core") || *w == "Processor").unwrap_or(words.len());
    words[..keep].join(" ")
}

fn reg_string(key: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    } == 0;
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

/// Physical cores and logical processors.
fn cores() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformation, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION};
    let mut len = 0u32;
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut len) };
    let n = len as usize / size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    if n == 0 {
        return None;
    }
    let mut v: Vec<SYSTEM_LOGICAL_PROCESSOR_INFORMATION> = Vec::with_capacity(n);
    if unsafe { GetLogicalProcessorInformation(v.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    unsafe { v.set_len(len as usize / size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>()) };
    let cores: Vec<usize> = v.iter().filter(|i| i.Relationship == RelationProcessorCore).map(|i| i.ProcessorMask.count_ones() as usize).collect();
    (!cores.is_empty()).then(|| (cores.len(), cores.iter().sum()))
}

/// The SMBIOS "Memory Device" (type 17) entries: one per slot.
fn memory() -> Option<Memory> {
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr().cast(), size) } != size {
        return None;
    }
    // RawSMBIOSData: 4 version bytes, a u32 length, then the structures.
    let len = u32::from_le_bytes(buf.get(4..8)?.try_into().ok()?) as usize;
    let table = buf.get(8..8 + len)?;
    let mut mem = Memory::default();
    let mut at = 0;
    while at + 4 <= table.len() {
        let (kind, flen) = (table[at], table[at + 1] as usize);
        if kind == 127 || flen < 4 || at + flen > table.len() {
            break;
        }
        let f = &table[at..at + flen];
        // The strings follow the formatted part, each null-terminated, ending with an extra null.
        let mut end = at + flen;
        while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
            end += 1;
        }
        let strings: Vec<String> = table[at + flen..end].split(|&b| b == 0).map(|s| String::from_utf8_lossy(s).trim().to_owned()).collect();
        let string = |off: usize| f.get(off).and_then(|&i| (i as usize).checked_sub(1)).and_then(|i| strings.get(i)).cloned().unwrap_or_default();
        let word = |off: usize| f.get(off..off + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        if kind == 17 && flen >= 0x15 {
            mem.slots += 1;
            let bytes = match word(0x0C) {
                None | Some(0) | Some(0xFFFF) => 0,
                Some(0x7FFF) => f.get(0x1C..0x20).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64) << 20,
                Some(s) if s & 0x8000 != 0 => ((s & 0x7FFF) as u64) << 10,
                Some(s) => (s as u64) << 20,
            };
            if bytes > 0 {
                mem.modules.push(bytes);
                if mem.kind.is_empty() {
                    mem.kind = match f[0x12] {
                        0x18 => "DDR3",
                        0x1A => "DDR4",
                        0x1B => "LPDDR",
                        0x1E => "LPDDR4",
                        0x22 => "DDR5",
                        0x23 => "LPDDR5",
                        _ => "",
                    }
                    .into();
                }
                let configured = word(0x20).filter(|&v| v != 0 && v != 0xFFFF);
                let rated = word(0x15).filter(|&v| v != 0 && v != 0xFFFF);
                if mem.speed.is_none() {
                    mem.speed = configured.or(rated).map(u32::from);
                }
                if mem.maker.is_empty() {
                    mem.maker = maker(&string(0x17));
                }
            }
        }
        at = end + 2;
    }
    Some(mem)
}

/// "CORSAIR" → "Corsair"; mixed case stays as it is.
fn maker(s: &str) -> String {
    if s.chars().any(|c| c.is_lowercase()) || s.is_empty() {
        return s.to_owned();
    }
    let mut c = s.chars();
    c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_names() {
        assert_eq!(short_cpu("AMD Ryzen 9 9950X3D 16-Core Processor"), "AMD Ryzen 9 9950X3D");
        assert_eq!(short_cpu("Intel(R) Core(TM) i7-14700K"), "Intel Core i7-14700K");
        assert_eq!(short_cpu("Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz"), "Intel Core i7-8700");
    }

    #[test]
    fn this_pc() {
        // Prints what this PC reports; it only fails if nothing can be read at all.
        let info = load();
        println!("{info:#?}\n{}", info.memory.summary());
        assert!(!info.cpu.is_empty());
    }
}
