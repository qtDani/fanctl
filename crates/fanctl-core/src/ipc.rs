//! Messages between the tray app and the service, sent as one JSON object
//! per line over the named pipe [`PIPE_NAME`].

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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Snapshot(Snapshot),
    Config { config: Config },
    Ok,
    Error { message: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub sensors: Vec<SensorInfo>,
    pub fans: Vec<FanInfo>,
    /// How busy the CPU, memory and graphics cards are (older services don't send it).
    #[serde(default)]
    pub usage: Usage,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// CPU load in percent, the number Task Manager shows (Windows' "% Processor Utility").
    pub cpu: Option<f32>,
    /// Memory in use and installed, in bytes.
    pub ram: Option<(u64, u64)>,
    /// Per NVIDIA card, in the same order as the `gpuG.*` ids.
    pub gpus: Vec<GpuUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuUsage {
    /// Load in percent, as nvidia-smi reports it.
    pub load: Option<f32>,
    /// Graphics memory in use and installed, in bytes.
    pub vram: Option<(u64, u64)>,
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
