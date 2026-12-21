//! NVIDIA GPU temperature, load and fan control through NVML (nvml.dll, ships with the driver).
//!
//! Setting fan speeds needs Administrator rights. Fans we touch are recorded
//! in a marker file before the first write; on the next start, any fan still
//! listed is handed back to the driver's automatic curve (crash recovery).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use nvml_wrapper::Nvml;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
pub use nvml_wrapper::error::NvmlError;

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error(transparent)]
    Nvml(#[from] NvmlError),
    #[error("GPU state file {path}: {source}")]
    State { path: PathBuf, source: std::io::Error },
}

pub type Result<T> = std::result::Result<T, GpuError>;

#[derive(Debug, Clone, PartialEq)]
pub struct GpuFan {
    /// Current duty in percent as reported by the driver.
    pub percent: Option<u32>,
    pub rpm: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuReading {
    pub name: String,
    pub temp_c: Option<f32>,
    pub fans: Vec<GpuFan>,
    /// Driver-enforced manual range in percent, e.g. (30, 100).
    pub min_max: Option<(u32, u32)>,
    /// Load in percent over the driver's last sample period.
    pub load: Option<u32>,
    /// Graphics memory in use (without the driver's reserved part) and installed, in bytes.
    pub vram: Option<(u64, u64)>,
    /// Current graphics clock in MHz.
    pub clock: Option<u32>,
    /// Board power draw in watts (NVML reports milliwatts).
    pub power: Option<f32>,
}

pub struct Gpus {
    nvml: Nvml,
    state_path: PathBuf,
    /// (gpu index, fan index) pairs currently under manual control.
    touched: BTreeSet<(u32, u32)>,
}

impl Gpus {
    pub fn default_state_path() -> PathBuf {
        let pd = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
        Path::new(&pd).join("fanctl").join("gpu-fan-state.json")
    }

    /// Initializes NVML and restores any fans left in manual mode by a previous run.
    pub fn open(state_path: PathBuf) -> Result<Self> {
        let nvml = Nvml::init()?;
        let mut this = Self { nvml, state_path, touched: BTreeSet::new() };
        if let Ok(s) = std::fs::read_to_string(&this.state_path)
            && let Ok(left) = serde_json::from_str::<BTreeSet<(u32, u32)>>(&s)
        {
            this.touched = left;
            this.restore_all()?;
        }
        Ok(this)
    }

    pub fn count(&self) -> Result<u32> {
        Ok(self.nvml.device_count()?)
    }

    pub fn read(&self, gpu: u32) -> Result<GpuReading> {
        let d = self.nvml.device_by_index(gpu)?;
        let n = d.num_fans().unwrap_or(0);
        Ok(GpuReading {
            name: d.name().unwrap_or_else(|_| format!("GPU {gpu}")),
            temp_c: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
            fans: (0..n).map(|i| GpuFan { percent: d.fan_speed(i).ok(), rpm: d.fan_speed_rpm(i).ok() }).collect(),
            min_max: d.min_max_fan_speed().ok(),
            load: d.utilization_rates().ok().map(|u| u.gpu),
            vram: d.memory_info().ok().map(|m| (m.used, m.total)),
            clock: d.clock_info(Clock::Graphics).ok(),
            power: d.power_usage().ok().map(|mw| mw as f32 / 1000.0),
        })
    }

    /// Sets a manual fan speed, clamped to the driver's allowed range.
    pub fn set_fan(&mut self, gpu: u32, fan: u32, percent: f32) -> Result<()> {
        let mut d = self.nvml.device_by_index(gpu)?;
        let (min, max) = d.min_max_fan_speed().unwrap_or((0, 100));
        let p = (percent.round() as u32).clamp(min, max);
        if self.touched.insert((gpu, fan)) {
            if let Err(e) = self.save() {
                self.touched.remove(&(gpu, fan));
                return Err(e);
            }
        }
        d.set_fan_speed(fan, p)?;
        Ok(())
    }

    /// Hands a fan back to the driver's automatic curve (including zero-RPM mode).
    pub fn restore(&mut self, gpu: u32, fan: u32) -> Result<()> {
        if !self.touched.contains(&(gpu, fan)) {
            return Ok(());
        }
        let mut d = self.nvml.device_by_index(gpu)?;
        d.set_default_fan_speed(fan)?;
        self.touched.remove(&(gpu, fan));
        self.save()
    }

    pub fn is_controlled(&self, gpu: u32, fan: u32) -> bool {
        self.touched.contains(&(gpu, fan))
    }

    pub fn restore_all(&mut self) -> Result<()> {
        let all: Vec<_> = self.touched.iter().copied().collect();
        let mut first = None;
        for (g, f) in all {
            if let Err(e) = self.restore(g, f) {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    fn save(&self) -> Result<()> {
        let err = |source| GpuError::State { path: self.state_path.clone(), source };
        if self.touched.is_empty() {
            return match std::fs::remove_file(&self.state_path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
                _ => Ok(()),
            };
        }
        if let Some(dir) = self.state_path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        std::fs::write(&self.state_path, serde_json::to_string(&self.touched).expect("serializable")).map_err(err)
    }
}

impl Drop for Gpus {
    fn drop(&mut self) {
        let _ = self.restore_all();
    }
}
