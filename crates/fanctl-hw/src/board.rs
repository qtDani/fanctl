//! The motherboard fan controller with crash-safe take-over / hand-back.
//!
//! Before the first write to any channel, the original BIOS register values
//! are saved to a snapshot file (fsynced). On restore they are written back
//! exactly, and the file is removed once everything is back. If the process
//! dies, the next [`Mainboard::open`] finds the file and restores from it
//! before doing anything else.
//!
//! Take-over/restore semantics follow LibreHardwareMonitor's IT87XX.SetControl /
//! RestoreDefaultFanPwmControl (MPL-2.0); restore write order follows the
//! Linux it87 driver (duty before control). See docs/research-it87.md §3, §7.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::ite::{Ite, IteError, PwmState, Slot};
use crate::mutex::{ISA_BUS, MutexGuard, NamedMutex};
use crate::pawnio::PawnIo;

const REG_FAN_MAIN_CTRL: u8 = 0x13;
const PWM_CTRL: [u8; 6] = [0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF];
const PWM_DUTY: [u8; 6] = [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB];

#[derive(Debug, thiserror::Error)]
pub enum BoardError {
    #[error(transparent)]
    Ite(#[from] IteError),
    #[error("ISA bus mutex: {0}")]
    Mutex(std::io::Error),
    #[error("ISA bus busy (another monitoring tool held the lock)")]
    Busy,
    #[error("snapshot file {path}: {source}")]
    Snapshot { path: PathBuf, source: std::io::Error },
    #[error("channel {0} does not exist")]
    NoChannel(usize),
}

pub type Result<T> = std::result::Result<T, BoardError>;

/// Original BIOS state of one channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSnapshot {
    pub ctrl: u8,
    pub duty: u8,
    /// Bit `i` of register 0x13 (channels 0–2 only).
    pub main_ctrl_bit: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub chip_id: u16,
    pub channels: BTreeMap<usize, ChannelSnapshot>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardReadings {
    pub rpms: Vec<Option<f32>>,
    pub temps: Vec<Option<f32>>,
    pub pwm: Vec<PwmState>,
}

pub struct Mainboard {
    ite: Ite,
    isa: NamedMutex,
    snapshot_path: PathBuf,
    snapshot: Snapshot,
}

impl Mainboard {
    /// Default snapshot location: `%ProgramData%\fanctl\bios-fan-state.json`.
    pub fn default_snapshot_path() -> PathBuf {
        let pd = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
        Path::new(&pd).join("fanctl").join("bios-fan-state.json")
    }

    /// Detects the primary ITE chip. If a snapshot from a previous run exists,
    /// restores the BIOS state from it first (crash recovery).
    pub fn open(io: &PawnIo, snapshot_path: PathBuf) -> Result<Self> {
        let isa = NamedMutex::open(ISA_BUS).map_err(BoardError::Mutex)?;
        let ite = {
            let _g = lock(&isa, Duration::from_millis(500))?;
            Ite::detect(io, Slot::Primary)?.0
        };
        let mut this = Self { snapshot: Snapshot { chip_id: ite.chip_id(), ..Default::default() }, ite, isa, snapshot_path };

        if let Some(old) = this.load_snapshot()?
            && old.chip_id == this.ite.chip_id()
        {
            this.snapshot = old;
            this.restore_all()?;
        }
        Ok(this)
    }

    pub fn channels(&self) -> usize {
        self.ite.channels()
    }

    /// The ITE chip, e.g. 0x8696 for an IT8696E.
    pub fn chip_id(&self) -> u16 {
        self.ite.chip_id()
    }

    /// Whether fanctl currently controls `ch` (it has a saved BIOS state).
    pub fn is_controlled(&self, ch: usize) -> bool {
        self.snapshot.channels.contains_key(&ch)
    }

    /// Reads everything. Returns `Busy` if the bus lock wasn't available quickly.
    pub fn read(&self) -> Result<BoardReadings> {
        let _g = lock(&self.isa, Duration::from_millis(50))?;
        let rpms = self.ite.fan_rpms()?;
        let temps = self.ite.temps()?;
        let pwm = (0..self.channels()).map(|i| self.ite.pwm(i)).collect::<std::result::Result<_, _>>()?;
        Ok(BoardReadings { rpms, temps, pwm })
    }

    /// Drives channel `ch` at `percent` (0–100), taking it over from the BIOS if needed.
    pub fn set_duty(&mut self, ch: usize, percent: f32) -> Result<()> {
        if ch >= self.channels() {
            return Err(BoardError::NoChannel(ch));
        }
        let duty = (percent.clamp(0.0, 100.0) * 2.55).round() as u8;
        let _g = lock(&self.isa, Duration::from_millis(250))?;

        let snap = match self.snapshot.channels.get(&ch) {
            Some(s) => *s,
            None => {
                let pwm = self.ite.pwm(ch)?;
                let main_ctrl_bit =
                    if ch < 3 { Some(self.ite.read(REG_FAN_MAIN_CTRL)? & (1 << ch) != 0) } else { None };
                let s = ChannelSnapshot { ctrl: pwm.ctrl, duty: pwm.duty, main_ctrl_bit };
                self.snapshot.channels.insert(ch, s);
                // Persist BEFORE the first write; roll back the in-memory entry if that fails.
                if let Err(e) = self.save_snapshot() {
                    self.snapshot.channels.remove(&ch);
                    return Err(e);
                }
                s
            }
        };

        if snap.main_ctrl_bit == Some(false) {
            let v = self.ite.read(REG_FAN_MAIN_CTRL)?;
            self.ite.write(REG_FAN_MAIN_CTRL, v | (1 << ch))?;
        }
        // Clear bit 7 (auto) every time — cheap, and self-heals if firmware flipped it back.
        self.ite.write(PWM_CTRL[ch], snap.ctrl & 0x7F)?;
        self.ite.write(PWM_DUTY[ch], duty)?;
        Ok(())
    }

    /// Hands channel `ch` back to the BIOS with its exact original register values.
    pub fn restore(&mut self, ch: usize) -> Result<()> {
        let Some(snap) = self.snapshot.channels.get(&ch).copied() else { return Ok(()) };
        {
            let _g = lock(&self.isa, Duration::from_secs(2))?;
            self.write_back(ch, snap)?;
        }
        self.snapshot.channels.remove(&ch);
        self.save_snapshot()
    }

    /// Restores every controlled channel. Tries all of them even if one fails.
    pub fn restore_all(&mut self) -> Result<()> {
        let chans: Vec<usize> = self.snapshot.channels.keys().copied().collect();
        let mut first_err = None;
        for ch in chans {
            if let Err(e) = self.restore(ch) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    fn write_back(&self, ch: usize, s: ChannelSnapshot) -> Result<()> {
        self.ite.write(PWM_DUTY[ch], s.duty)?;
        self.ite.write(PWM_CTRL[ch], s.ctrl)?;
        if let Some(bit) = s.main_ctrl_bit {
            let v = self.ite.read(REG_FAN_MAIN_CTRL)?;
            let nv = if bit { v | (1 << ch) } else { v & !(1 << ch) };
            if nv != v {
                self.ite.write(REG_FAN_MAIN_CTRL, nv)?;
            }
        }
        // Verify.
        let now = self.ite.pwm(ch)?;
        if now.ctrl != s.ctrl || now.duty != s.duty {
            return Err(IteError::InvalidRead(PWM_CTRL[ch]).into());
        }
        Ok(())
    }

    fn load_snapshot(&self) -> Result<Option<Snapshot>> {
        match std::fs::read_to_string(&self.snapshot_path) {
            Ok(s) => Ok(serde_json::from_str(&s).ok()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(BoardError::Snapshot { path: self.snapshot_path.clone(), source }),
        }
    }

    /// Writes the snapshot durably (temp file + fsync + rename), or deletes it when empty.
    fn save_snapshot(&self) -> Result<()> {
        let path = &self.snapshot_path;
        let err = |source| BoardError::Snapshot { path: path.clone(), source };
        if self.snapshot.channels.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
                _ => Ok(()),
            };
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut f = std::fs::File::create(&tmp).map_err(err)?;
        f.write_all(serde_json::to_string_pretty(&self.snapshot).expect("serializable").as_bytes()).map_err(err)?;
        f.sync_all().map_err(err)?;
        drop(f);
        std::fs::rename(&tmp, path).map_err(err)
    }
}

impl Drop for Mainboard {
    fn drop(&mut self) {
        let _ = self.restore_all();
    }
}

fn lock(m: &NamedMutex, timeout: Duration) -> Result<MutexGuard<'_>> {
    // Retry in short slices instead of one long wait, so a stuck holder can't stall us forever.
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(g) = m.lock(Duration::from_millis(10)) {
            return Ok(g);
        }
        if Instant::now() >= deadline {
            return Err(BoardError::Busy);
        }
    }
}
