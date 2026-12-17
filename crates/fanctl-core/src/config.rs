//! User configuration. One entry per fan, with its curve and sensor(s)
//! stored right on the fan — no separate controls/curves/sensors to link up.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::curve::{Curve, Point, Response};
use crate::{FanId, SensorId};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading config: {0}")]
    Io(#[from] std::io::Error),
    #[error("parsing config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("writing config: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Set once the first-run setup wizard has finished.
    pub setup_complete: bool,
    /// How often sensors are read and fans updated.
    pub poll_interval_ms: u32,
    /// What a curve-controlled fan does when none of its sensors can be read.
    pub on_sensor_loss: Fallback,
    #[serde(rename = "fan")]
    pub fans: Vec<FanConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self { setup_complete: false, poll_interval_ms: 1000, on_sensor_loss: Fallback::Bios, fans: Vec::new() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fallback {
    /// Hand the fan back to the BIOS / firmware curve.
    Bios,
    /// Run the fan at 100%.
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanConfig {
    pub id: FanId,
    /// User-facing label, e.g. "Front intake".
    pub name: String,
    #[serde(flatten)]
    pub mode: FanMode,
    /// Lowest duty the fan is ever driven at (unless `allow_stop`).
    #[serde(default = "default_min_duty")]
    pub min_duty: f32,
    /// Duty briefly applied when starting from a stop, so the fan reliably spins up.
    #[serde(default = "default_start_duty")]
    pub start_duty: f32,
    /// Let a curve point at 0% actually stop the fan.
    #[serde(default)]
    pub allow_stop: bool,
    /// Other fans that mirror this one exactly (a group, e.g. both GPU fan
    /// controllers, or two headers with identical case fans).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<FanId>,
}

fn default_min_duty() -> f32 {
    20.0
}

fn default_start_duty() -> f32 {
    40.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum FanMode {
    /// Leave the fan to the BIOS / firmware.
    Bios,
    /// Constant duty in percent.
    Fixed { duty: f32 },
    /// Follow a curve driven by the hottest of `sources`.
    Curve {
        sources: Vec<SensorId>,
        curve: Curve,
        #[serde(default)]
        response: Response,
    },
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Self::from_toml(&std::fs::read_to_string(path)?)
    }

    pub fn from_toml(s: &str) -> Result<Self, ConfigError> {
        let cfg: Self = toml::from_str(s)?;
        cfg.validated()
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Writes atomically (temp file + rename) so a crash never leaves a half-written config.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let text = self.to_toml()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Checks invariants and normalizes curves. Returns the cleaned-up config.
    pub fn validated(mut self) -> Result<Self, ConfigError> {
        if !(100..=10_000).contains(&self.poll_interval_ms) {
            return Err(ConfigError::Invalid(format!(
                "poll_interval_ms must be 100–10000, got {}",
                self.poll_interval_ms
            )));
        }
        let mut seen = HashSet::new();
        for fan in &mut self.fans {
            for id in std::iter::once(&fan.id).chain(&fan.linked) {
                if !seen.insert(id.clone()) {
                    return Err(ConfigError::Invalid(format!("fan `{id}` is listed twice")));
                }
            }
            fan.min_duty = fan.min_duty.clamp(0.0, 100.0);
            fan.start_duty = fan.start_duty.clamp(0.0, 100.0);
            match &mut fan.mode {
                FanMode::Bios => {}
                FanMode::Fixed { duty } => *duty = duty.clamp(0.0, 100.0),
                FanMode::Curve { sources, curve, .. } => {
                    if sources.is_empty() {
                        return Err(ConfigError::Invalid(format!("fan `{}` has no sensor", fan.id)));
                    }
                    if curve.points.is_empty() {
                        return Err(ConfigError::Invalid(format!("fan `{}` has an empty curve", fan.id)));
                    }
                    *curve = std::mem::replace(curve, Curve { points: vec![] }).normalized();
                }
            }
        }
        Ok(self)
    }
}

impl Config {
    /// One entry per physical fan: each group member becomes its own copy of the
    /// group's settings. This is what the controller runs on.
    pub fn expanded(&self) -> Config {
        let mut out = self.clone();
        out.fans = self
            .fans
            .iter()
            .flat_map(|f| {
                std::iter::once(f.id.clone()).chain(f.linked.iter().cloned()).map(move |id| FanConfig {
                    id,
                    linked: Vec::new(),
                    ..f.clone()
                })
            })
            .collect();
        out
    }
}

/// A sensible starting curve for a Ryzen 9 9950X3D.
pub fn default_cpu_curve() -> Curve {
    Curve {
        points: vec![
            Point { temp: 45.0, duty: 30.0 },
            Point { temp: 60.0, duty: 40.0 },
            Point { temp: 70.0, duty: 55.0 },
            Point { temp: 80.0, duty: 75.0 },
            Point { temp: 90.0, duty: 100.0 },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
poll_interval_ms = 1000
on_sensor_loss = "bios"

[[fan]]
id = "mb.fan1"
name = "CPU cooler"
mode = "curve"
sources = ["cpu.tctl"]
curve = { points = [{ temp = 80, duty = 75 }, { temp = 45, duty = 30 }] }

[[fan]]
id = "mb.fan2"
name = "Front intake"
mode = "curve"
sources = ["cpu.tctl", "gpu0.core"]
curve = { points = [{ temp = 40, duty = 25 }, { temp = 85, duty = 100 }] }
response = { smoothing_s = 5, hysteresis_c = 4 }
allow_stop = true

[[fan]]
id = "mb.fan6"
name = "Pump"
mode = "fixed"
duty = 100

[[fan]]
id = "mb.fan3"
name = "Rear"
mode = "bios"
"#;

    #[test]
    fn parses_sample_and_normalizes() {
        let cfg = Config::from_toml(SAMPLE).unwrap();
        assert_eq!(cfg.fans.len(), 4);
        let FanMode::Curve { curve, .. } = &cfg.fans[0].mode else { panic!() };
        assert_eq!(curve.points[0].temp, 45.0, "points sorted");
        let FanMode::Curve { response, .. } = &cfg.fans[1].mode else { panic!() };
        assert_eq!(response.smoothing_s, 5.0);
        assert_eq!(response.ramp_down_pct_s, Response::default().ramp_down_pct_s, "partial response fills defaults");
        assert!(cfg.fans[1].allow_stop);
        assert_eq!(cfg.fans[0].min_duty, 20.0);
    }

    #[test]
    fn roundtrips_through_toml() {
        let cfg = Config::from_toml(SAMPLE).unwrap();
        let again = Config::from_toml(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(cfg, again);
    }

    #[test]
    fn groups_expand_and_reject_overlap() {
        let s = "[[fan]]\nid='gpu0.fan0'\nname='GPU'\nmode='fixed'\nduty=50\nlinked=['gpu0.fan1']\n";
        let cfg = Config::from_toml(s).unwrap();
        let ex = cfg.expanded();
        assert_eq!(ex.fans.len(), 2);
        assert_eq!(ex.fans[1].id, "gpu0.fan1");
        assert_eq!(ex.fans[1].mode, FanMode::Fixed { duty: 50.0 });
        assert!(ex.fans.iter().all(|f| f.linked.is_empty()));
        let overlap = format!("{s}[[fan]]\nid='gpu0.fan1'\nname='x'\nmode='bios'\n");
        assert!(Config::from_toml(&overlap).is_err());
    }

    #[test]
    fn rejects_duplicate_fans_and_missing_sensors() {
        let dup = "[[fan]]\nid='a'\nname='x'\nmode='bios'\n[[fan]]\nid='a'\nname='y'\nmode='bios'\n";
        assert!(Config::from_toml(dup).is_err());
        let nosrc = "[[fan]]\nid='a'\nname='x'\nmode='curve'\nsources=[]\ncurve={points=[{temp=1,duty=1}]}\n";
        assert!(Config::from_toml(nosrc).is_err());
    }
}
