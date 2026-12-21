//! Messages between the tray app and the service, sent as one JSON object
//! per line over the named pipe [`PIPE_NAME`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::{FanId, SensorId};

pub const PIPE_NAME: &str = r"\\.\pipe\fanctl";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Current sensor values and fan states.
    Snapshot,
    GetConfig,
    /// Replace the config; the service validates, applies and saves it.
    SetConfig { config: Config },
    /// Temporary manual duty for one fan (`None` clears it). Not saved.
    SetOverride { fan: FanId, duty: Option<f32> },
    /// The last few minutes of every reading in [`Snapshot::metrics`].
    History,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Snapshot(Snapshot),
    Config { config: Config },
    Ok,
    Error { message: String },
    /// Per metric key, oldest first, one value every `every_ms` (missed samples are skipped).
    History { every_ms: u64, series: BTreeMap<String, Vec<f32>> },
}

/// How often the history keeps a value, and how many it keeps (five minutes).
pub const HISTORY_EVERY_MS: u64 = 2000;
pub const HISTORY_LEN: usize = 150;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub sensors: Vec<SensorInfo>,
    pub fans: Vec<FanInfo>,
    /// How busy the CPU, memory and graphics cards are (older services don't send it).
    #[serde(default)]
    pub usage: Usage,
}

/// Fields added after 0.2.1 default to empty, so either side can be older.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// CPU load in percent, the number Task Manager shows (Windows' "% Processor Utility").
    pub cpu: Option<f32>,
    /// Memory in use and installed, in bytes.
    pub ram: Option<(u64, u64)>,
    /// Per NVIDIA card, in the same order as the `gpuG.*` ids.
    pub gpus: Vec<GpuUsage>,
    /// Average effective CPU clock in MHz (Task Manager's "Speed").
    pub cpu_clock: Option<f32>,
    /// CPU package power in watts.
    pub cpu_power: Option<f32>,
    /// Physical disks, in Windows' disk number order (`diskN.*` keys use the position here).
    pub disks: Vec<DiskInfo>,
    /// All wired and wireless adapters together.
    pub net: Option<NetUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuUsage {
    /// Load in percent, as nvidia-smi reports it.
    pub load: Option<f32>,
    /// Graphics memory in use and installed, in bytes.
    pub vram: Option<(u64, u64)>,
    /// e.g. "NVIDIA GeForce RTX 5080".
    pub name: String,
    /// Graphics clock in MHz.
    pub clock: Option<f32>,
    /// Board power draw in watts.
    pub power: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiskInfo {
    /// e.g. "Samsung SSD 990 PRO 4TB".
    pub model: String,
    /// Capacity in bytes.
    pub size: u64,
    /// True for SSDs (NVMe or SATA), false for spinning drives, `None` when unknown.
    pub ssd: Option<bool>,
    pub temp: Option<f32>,
    /// Percent of the time the disk was busy, like Task Manager's "Active time".
    pub active: Option<f32>,
    /// Bytes per second.
    pub read: Option<f64>,
    pub write: Option<f64>,
    /// Percent of the rated endurance left (NVMe: 100 − "Percentage Used").
    pub health: Option<f32>,
    /// Bytes written over the drive's life.
    pub written: Option<u64>,
    pub hours: Option<u64>,
    pub volumes: Vec<VolumeInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeInfo {
    /// "C:".
    pub letter: String,
    pub label: String,
    /// Bytes.
    pub used: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetUsage {
    /// The busiest adapter's name, e.g. "Realtek PCIe 2.5GbE Family Controller".
    pub name: String,
    /// Its link speed in bits per second.
    pub link: Option<u64>,
    /// Bytes per second, all adapters together.
    pub down: f64,
    pub up: f64,
}

impl Snapshot {
    /// Every reading as (key, value) in its raw unit, for graphs:
    /// sensor ids in °C (`cpu.tctl`, `mb.temp0`, `gpu0.core`), `<fan id>.rpm`, `cpu.load` %,
    /// `cpu.clock` MHz, `cpu.power` W, `ram` bytes, `gpuG.load` %, `gpuG.clock` MHz, `gpuG.power` W,
    /// `gpuG.vram` bytes, `diskN.temp` °C, `diskN.active` %, `diskN.read`/`.write` bytes/s,
    /// `net.down`/`net.up` bytes/s.
    pub fn metrics(&self) -> Vec<(String, f32)> {
        let mut m = Vec::new();
        let mut put = |k: String, v: Option<f32>| {
            if let Some(v) = v.filter(|v| v.is_finite()) {
                m.push((k, v));
            }
        };
        for s in &self.sensors {
            put(s.id.clone(), s.celsius);
        }
        for f in &self.fans {
            put(format!("{}.rpm", f.id), f.rpm);
        }
        let u = &self.usage;
        put("cpu.load".into(), u.cpu);
        put("cpu.clock".into(), u.cpu_clock);
        put("cpu.power".into(), u.cpu_power);
        put("ram".into(), u.ram.map(|r| r.0 as f32));
        for (g, x) in u.gpus.iter().enumerate() {
            put(format!("gpu{g}.load"), x.load);
            put(format!("gpu{g}.clock"), x.clock);
            put(format!("gpu{g}.power"), x.power);
            put(format!("gpu{g}.vram"), x.vram.map(|v| v.0 as f32));
        }
        for (d, x) in u.disks.iter().enumerate() {
            put(format!("disk{d}.temp"), x.temp);
            put(format!("disk{d}.active"), x.active);
            put(format!("disk{d}.read"), x.read.map(|v| v as f32));
            put(format!("disk{d}.write"), x.write.map(|v| v as f32));
        }
        if let Some(n) = &u.net {
            put("net.down".into(), Some(n.down as f32));
            put("net.up".into(), Some(n.up as f32));
        }
        m
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorInfo {
    pub id: SensorId,
    /// Hardware label, e.g. "CPU (Tctl)", "GPU core", "System 1".
    pub label: String,
    pub celsius: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanInfo {
    pub id: FanId,
    /// Header label, e.g. "CPU_FAN", "SYS_FAN1".
    pub label: String,
    pub rpm: Option<f32>,
    /// Duty currently applied by fanctl; `None` while the BIOS is in control.
    pub duty: Option<f32>,
    /// A manual override from the UI is active.
    pub overridden: bool,
}
