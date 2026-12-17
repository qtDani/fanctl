//! ITE IT87xx Super I/O environment controller (fans, PWM, temps) via PawnIO LpcIO.
//!
//! Register map, detection sequence and the 0x4E special-casing are adapted
//! from LibreHardwareMonitor (LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/
//! LpcIO.cs, IT87XX.cs; KernelDriver/PawnIo/LpcPort.cs — MPL-2.0).
//! See docs/research-it87.md for the full reference.
//!
//! All functions here assume the caller holds the ISA bus mutex
//! ([`crate::mutex::ISA_BUS`]).

use std::time::Duration;

use crate::modules;
use crate::pawnio::{Module, PawnIo, PawnIoError};

pub const CHIP_IT8696E: u16 = 0x8696;
pub const CHIP_IT87952E: u16 = 0x8695;

const REG_CONFIG: u8 = 0x00;
const REG_BANK: u8 = 0x06;
const REG_FAN_ENABLE: u8 = 0x0C;
const REG_FAN_MAIN_CTRL: u8 = 0x13;
const REG_FAN_CTRL: u8 = 0x14;
const REG_VENDOR: u8 = 0x58;
const TEMP_BASE: u8 = 0x29;

const TACH_LSB: [u8; 6] = [0x0D, 0x0E, 0x0F, 0x80, 0x82, 0x4C];
const TACH_MSB: [u8; 6] = [0x18, 0x19, 0x1A, 0x81, 0x83, 0x4D];
const PWM_CTRL: [u8; 6] = [0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF];
const PWM_DUTY: [u8; 6] = [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB];

/// Super I/O config-port slot: 0 ⇒ 0x2E, 1 ⇒ 0x4E.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Primary,
    Secondary,
}

impl Slot {
    pub fn port(self) -> u16 {
        match self {
            Slot::Primary => 0x2E,
            Slot::Secondary => 0x4E,
        }
    }
    fn index(self) -> u64 {
        match self {
            Slot::Primary => 0,
            Slot::Secondary => 1,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IteError {
    #[error(transparent)]
    PawnIo(#[from] PawnIoError),
    #[error("no ITE chip at {port:#x} (chip id {id:#06x})")]
    NotFound { port: u16, id: u16 },
    #[error("unsupported chip {id:#06x} at {port:#x}")]
    Unsupported { port: u16, id: u16 },
    #[error("invalid environment controller base {base:#x}/{verify:#x} at {port:#x}")]
    BadBase { port: u16, base: u16, verify: u16 },
    #[error("chip at {port:#x} failed sanity check: vendor {vendor:#04x}, config {config:#04x}")]
    Sanity { port: u16, vendor: u8, config: u8 },
    #[error("register {0:#04x} read failed index validation")]
    InvalidRead(u8),
}

/// Diagnostics gathered during detection (logged by the probe).
#[derive(Debug, Clone, Default)]
pub struct DetectInfo {
    pub port: u16,
    pub chip_id: u16,
    pub version: u8,
    pub base: u16,
    pub was_in_config_mode: bool,
    /// LDN 0x0F register 0x30 (Gigabyte SMFI) — secondary chip only.
    pub smfi_30: Option<u8>,
}

/// One detected ITE environment controller.
pub struct Ite {
    lpc: Module,
    slot: Slot,
    chip_id: u16,
    base: u16,
    channels: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PwmState {
    /// Raw PWM control register; bit 7 set ⇒ automatic (BIOS SmartGuardian).
    pub ctrl: u8,
    /// Raw duty (0–255) in manual mode; start-PWM of the BIOS curve in auto mode.
    pub duty: u8,
}

impl PwmState {
    pub fn is_auto(self) -> bool {
        self.ctrl & 0x80 != 0
    }
}

impl Ite {
    /// Detects the chip on `slot`. Leaves 0x2E out of config mode; never exits 0x4E (see module docs).
    pub fn detect(io: &PawnIo, slot: Slot) -> Result<(Self, DetectInfo), IteError> {
        let lpc = io.open_module(modules::LPC_IO)?;
        lpc.execute("ioctl_select_slot", &[slot.index()], 0)?;
        let port = slot.port();
        let mut info = DetectInfo { port, ..Default::default() };

        let cfg_inw = |reg: u8| -> Result<u16, PawnIoError> {
            Ok(lpc.execute("ioctl_superio_inw", &[reg as u64], 1)?.first().copied().unwrap_or(0xFFFF) as u16)
        };
        let enter = || -> Result<(), PawnIoError> {
            let last = if slot == Slot::Secondary { 0xAA } else { 0x55 };
            for b in [0x87u64, 0x01, 0x55, last] {
                lpc.execute("ioctl_pio_outb", &[port as u64, b], 0)?;
            }
            Ok(())
        };

        // The secondary chip may already be (and must stay) in config mode;
        // re-entering it can corrupt its ID. Only enter if it reads 0xFFFF.
        let mut id = if slot == Slot::Secondary { cfg_inw(0x20)? } else { 0xFFFF };
        if id == 0xFFFF {
            enter()?;
            id = cfg_inw(0x20)?;
        } else {
            info.was_in_config_mode = true;
        }
        info.chip_id = id;

        let result = (|| {
            if id == 0 || id == 0xFFFF {
                return Err(IteError::NotFound { port, id });
            }
            let channels = match id {
                CHIP_IT8696E => 6,
                CHIP_IT87952E => 3,
                _ => return Err(IteError::Unsupported { port, id }),
            };
            info.version = (lpc.execute("ioctl_superio_inb", &[0x22], 1)?.first().copied().unwrap_or(0) & 0x0F) as u8;
            lpc.execute("ioctl_find_bars", &[], 0)?;
            lpc.execute("ioctl_superio_outb", &[0x07, 0x04], 0)?;
            let base = cfg_inw(0x60)?;
            std::thread::sleep(Duration::from_millis(1));
            let verify = cfg_inw(0x60)?;
            if base != verify || base < 0x100 || (base & 0xF007) != 0 {
                return Err(IteError::BadBase { port, base, verify });
            }
            info.base = base;
            if slot == Slot::Secondary {
                lpc.execute("ioctl_superio_outb", &[0x07, 0x0F], 0)?;
                info.smfi_30 = lpc.execute("ioctl_superio_inb", &[0x30], 1)?.first().map(|v| *v as u8);
            }
            Ok((base, channels))
        })();

        if slot == Slot::Primary {
            // Exit config mode: register 0x02 = 0x02.
            let _ = lpc.execute("ioctl_pio_outb", &[port as u64, 0x02], 0);
            let _ = lpc.execute("ioctl_pio_outb", &[port as u64 + 1, 0x02], 0);
        }

        let (base, channels) = result?;
        let ite = Self { lpc, slot, chip_id: id, base, channels };
        let vendor = ite.read(REG_VENDOR)?;
        let config = ite.read(REG_CONFIG)?;
        if !(vendor == 0x90 || vendor == 0x7F) || config & 0x10 == 0 {
            return Err(IteError::Sanity { port, vendor, config });
        }
        Ok((ite, info))
    }

    pub fn slot(&self) -> Slot {
        self.slot
    }
    pub fn chip_id(&self) -> u16 {
        self.chip_id
    }
    pub fn channels(&self) -> usize {
        self.channels
    }

    fn outb(&self, port: u16, v: u8) -> Result<(), PawnIoError> {
        self.lpc.execute("ioctl_pio_outb", &[port as u64, v as u64], 0).map(drop)
    }

    fn inb(&self, port: u16) -> Result<u8, PawnIoError> {
        Ok(self.lpc.execute("ioctl_pio_inb", &[port as u64], 1)?.first().copied().unwrap_or(0) as u8)
    }

    /// Reads an environment-controller register, validating the index port read-back.
    pub fn read(&self, reg: u8) -> Result<u8, IteError> {
        self.outb(self.base + 5, reg)?;
        let v = self.inb(self.base + 6)?;
        if self.inb(self.base + 5)? != reg {
            return Err(IteError::InvalidRead(reg));
        }
        Ok(v)
    }

    /// Writes an environment-controller register.
    pub fn write(&self, reg: u8, v: u8) -> Result<(), IteError> {
        self.outb(self.base + 5, reg)?;
        self.outb(self.base + 6, v)?;
        Ok(())
    }

    /// Bank-select bits (register 0x06, bits 5–6). Should be 0.
    pub fn bank(&self) -> Result<u8, IteError> {
        Ok((self.read(REG_BANK)? >> 5) & 0x3)
    }

    pub fn fan_main_ctrl(&self) -> Result<u8, IteError> {
        self.read(REG_FAN_MAIN_CTRL)
    }

    pub fn fan_ctrl(&self) -> Result<u8, IteError> {
        self.read(REG_FAN_CTRL)
    }

    fn fan_enabled(&self, i: usize, mask: u8) -> bool {
        if self.channels < 6 {
            return true;
        }
        match i {
            3 => mask & 0x10 != 0,
            4 => mask & 0x20 != 0,
            5 => mask & 0x04 != 0,
            _ => true,
        }
    }

    /// RPM per channel. `None` = channel disabled or no valid reading; `Some(0.0)` = stopped.
    pub fn fan_rpms(&self) -> Result<Vec<Option<f32>>, IteError> {
        let mask = if self.channels >= 6 { self.read(REG_FAN_ENABLE)? } else { 0xFF };
        (0..self.channels)
            .map(|i| {
                if !self.fan_enabled(i, mask) {
                    return Ok(None);
                }
                let count = self.read(TACH_LSB[i])? as u32 | (self.read(TACH_MSB[i])? as u32) << 8;
                Ok(match count {
                    0..=0x3F => None,
                    0xFFFF => Some(0.0),
                    c => Some(675_000.0 / c as f32),
                })
            })
            .collect()
    }

    /// Temperatures 0x29+i in °C (`None` if out of the plausible range).
    pub fn temps(&self) -> Result<Vec<Option<f32>>, IteError> {
        let n = if self.chip_id == CHIP_IT8696E { 6 } else { 3 };
        (0..n)
            .map(|i| {
                let v = self.read(TEMP_BASE + i as u8)? as i8;
                Ok((v > 0 && v < 127).then_some(v as f32))
            })
            .collect()
    }

    pub fn pwm(&self, i: usize) -> Result<PwmState, IteError> {
        Ok(PwmState { ctrl: self.read(PWM_CTRL[i])?, duty: self.read(PWM_DUTY[i])? })
    }
}
