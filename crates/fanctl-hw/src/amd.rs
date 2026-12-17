//! AMD Zen (family 17h–1Ah) CPU temperatures via SMN reads.
//!
//! Register addresses and decoding adapted from LibreHardwareMonitor
//! (LibreHardwareMonitorLib/Hardware/Cpu/Amd17Cpu.cs, MPL-2.0).

use std::time::Duration;

use crate::modules;
use crate::mutex::{self, NamedMutex};
use crate::pawnio::{Module, PawnIo, PawnIoError};

const THM_TCON_CUR_TMP: u64 = 0x0005_9800;
const CCD1_TEMP_RAPHAEL: u64 = 0x0005_9B08;
const TEMP_RANGE_SEL_MASK: u32 = 0x8_0000;
const TEMP_TJ_SEL_MASK: u32 = 0x3_0000;
const MAX_CCDS: u64 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuId {
    pub vendor_amd: bool,
    pub family: u32,
    pub model: u32,
}

impl CpuId {
    pub fn current() -> Self {
        use std::arch::x86_64::__cpuid;
        let (v, f) = (__cpuid(0), __cpuid(1));
        let vendor_amd = v.ebx == u32::from_le_bytes(*b"Auth") && v.edx == u32::from_le_bytes(*b"enti");
        let base_family = (f.eax >> 8) & 0xF;
        let ext_family = (f.eax >> 20) & 0xFF;
        let family = if base_family == 0xF { base_family + ext_family } else { base_family };
        let model = ((f.eax >> 4) & 0xF) | (((f.eax >> 16) & 0xF) << 4);
        Self { vendor_amd, family, model }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CpuTemps {
    /// Control temperature (Tctl/Tdie) in °C — what fan curves should follow.
    pub tctl: Option<f32>,
    /// Per-CCD die temperatures in °C (index = CCD number - 1).
    pub ccds: Vec<f32>,
}

pub struct ZenTemps {
    module: Module,
    pci: NamedMutex,
    has_ccd_regs: bool,
}

impl ZenTemps {
    pub fn open(io: &PawnIo) -> Result<Self, PawnIoError> {
        let id = CpuId::current();
        let module = io.open_module(modules::AMD_FAMILY_17)?;
        let pci = NamedMutex::open(mutex::PCI_BUS).map_err(|e| PawnIoError::Call {
            call: format!("open mutex {}: {e}", mutex::PCI_BUS),
            hr: e.raw_os_error().unwrap_or(0) as u32,
        })?;
        // Raphael (Zen 4, model 61h) and Granite Ridge (Zen 5, model 44h) desktop parts.
        let has_ccd_regs = matches!((id.family, id.model), (0x19, 0x61) | (0x1A, 0x44));
        Ok(Self { module, pci, has_ccd_regs })
    }

    fn read_smn(&self, addr: u64) -> Result<u32, PawnIoError> {
        let out = self.module.execute("ioctl_read_smn", &[addr], 1)?;
        out.first().map(|v| *v as u32).ok_or_else(|| PawnIoError::Call { call: "ioctl_read_smn (no output)".into(), hr: 0 })
    }

    /// Reads all temperatures. Returns `None` if another tool held the PCI lock too long.
    pub fn read(&self) -> Option<CpuTemps> {
        let _guard = self.pci.lock(Duration::from_millis(10))?;
        let tctl = self.read_smn(THM_TCON_CUR_TMP).ok().map(decode_tctl);
        let mut ccds = Vec::new();
        if self.has_ccd_regs {
            for i in 0..MAX_CCDS {
                if let Ok(raw) = self.read_smn(CCD1_TEMP_RAPHAEL + i * 4)
                    && let Some(t) = decode_ccd(raw)
                {
                    ccds.push(t);
                }
            }
        }
        Some(CpuTemps { tctl, ccds })
    }
}

fn decode_tctl(raw: u32) -> f32 {
    let offset = (raw & TEMP_RANGE_SEL_MASK) != 0 || (raw & TEMP_TJ_SEL_MASK) == TEMP_TJ_SEL_MASK;
    let t = (raw >> 21) as f32 * 0.125;
    if offset { t - 49.0 } else { t }
}

fn decode_ccd(raw: u32) -> Option<f32> {
    let v = raw & 0xFFF;
    let t = v as f32 * 0.125 - 305.0;
    (v > 0 && t < 125.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tctl_decoding() {
        // 52.5 °C, no offset
        assert_eq!(decode_tctl(420 << 21), 52.5);
        // Range-select bit set: -49
        assert_eq!(decode_tctl((800 << 21) | TEMP_RANGE_SEL_MASK), 51.0);
    }

    #[test]
    fn ccd_decoding() {
        assert_eq!(decode_ccd(0), None);
        assert_eq!(decode_ccd(2840), Some(50.0));
        assert_eq!(decode_ccd(0xFFF), None, "out of range");
    }
}
