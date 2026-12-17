//! The per-tick control decision: config + sensor readings → fan commands.
//! Pure logic; the service applies the commands to hardware.

use std::collections::HashMap;

use crate::config::{Config, Fallback, FanConfig, FanMode};
use crate::curve::ResponseState;
use crate::{FanId, SensorId};

/// How long `start_duty` is held when a fan starts from a stop.
const KICK_SECONDS: f32 = 2.0;

pub type Readings = HashMap<SensorId, f32>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    /// Drive the fan at this duty (0–100 %).
    SetDuty(f32),
    /// Hand the fan back to BIOS / firmware control.
    Restore,
}

#[derive(Debug, Default)]
struct FanRuntime {
    response: ResponseState,
    last_duty: Option<f32>,
    kick_left_s: f32,
    released: bool,
}

#[derive(Debug, Default)]
pub struct Controller {
    fans: HashMap<FanId, FanRuntime>,
    overrides: HashMap<FanId, f32>,
}

impl Controller {
    pub fn new() -> Self {
        Self::default()
    }

    /// Temporary manual duty from the UI slider, or `None` to go back to the configured mode.
    pub fn set_override(&mut self, fan: &str, duty: Option<f32>) {
        match duty {
            Some(d) => {
                self.overrides.insert(fan.to_owned(), d.clamp(0.0, 100.0));
            }
            None => {
                self.overrides.remove(fan);
            }
        }
    }

    pub fn override_of(&self, fan: &str) -> Option<f32> {
        self.overrides.get(fan).copied()
    }

    /// Fans with an active manual override.
    pub fn overridden_fans(&self) -> impl Iterator<Item = &str> {
        self.overrides.keys().map(String::as_str)
    }

    /// Runs one control step. `dt` is seconds since the previous tick.
    pub fn tick(&mut self, cfg: &Config, readings: &Readings, dt: f32) -> Vec<(FanId, Command)> {
        let mut out = Vec::with_capacity(cfg.fans.len());

        // Fans that disappeared from the config go back to the BIOS.
        let configured: std::collections::HashSet<&str> = cfg.fans.iter().map(|f| f.id.as_str()).collect();
        let dropped: Vec<FanId> = self.fans.keys().filter(|id| !configured.contains(id.as_str())).cloned().collect();
        for id in dropped {
            if let Some(rt) = self.fans.remove(&id)
                && !rt.released
            {
                out.push((id, Command::Restore));
            }
        }

        for fan in &cfg.fans {
            let rt = self.fans.entry(fan.id.clone()).or_default();
            let cmd = Self::decide(fan, rt, self.overrides.get(&fan.id).copied(), cfg.on_sensor_loss, readings, dt);
            match cmd {
                Command::Restore => {
                    rt.response.reset();
                    rt.last_duty = None;
                    rt.kick_left_s = 0.0;
                    if !rt.released {
                        rt.released = true;
                        out.push((fan.id.clone(), Command::Restore));
                    }
                }
                Command::SetDuty(d) => {
                    rt.released = false;
                    out.push((fan.id.clone(), Command::SetDuty(d)));
                }
            }
        }
        out
    }

    /// Commands that hand every fan we touched back to the BIOS. Call on shutdown.
    pub fn release_all(&mut self) -> Vec<(FanId, Command)> {
        self.fans
            .drain()
            .filter(|(_, rt)| !rt.released)
            .map(|(id, _)| (id, Command::Restore))
            .collect()
    }

    fn decide(
        fan: &FanConfig,
        rt: &mut FanRuntime,
        override_duty: Option<f32>,
        fallback: Fallback,
        readings: &Readings,
        dt: f32,
    ) -> Command {
        let raw = if let Some(d) = override_duty {
            d
        } else {
            match &fan.mode {
                FanMode::Bios => return Command::Restore,
                FanMode::Fixed { duty } => *duty,
                FanMode::Curve { sources, curve, response } => {
                    let hottest = sources.iter().filter_map(|s| readings.get(s)).copied().filter(|t| t.is_finite()).reduce(f32::max);
                    match hottest {
                        Some(t) => rt.response.step(curve, response, t, dt),
                        None => match fallback {
                            Fallback::Bios => return Command::Restore,
                            Fallback::Full => {
                                rt.response.reset();
                                100.0
                            }
                        },
                    }
                }
            }
        };

        let mut duty = if raw <= 0.0 && fan.allow_stop { 0.0 } else { raw.max(fan.min_duty) };

        // Kick-start a fan that is starting from a stop.
        let was_stopped = matches!(rt.last_duty, Some(d) if d <= 0.0);
        if was_stopped && duty > 0.0 {
            rt.kick_left_s = KICK_SECONDS;
        }
        if duty > 0.0 && rt.kick_left_s > 0.0 {
            duty = duty.max(fan.start_duty);
            rt.kick_left_s -= dt;
        }

        let duty = duty.clamp(0.0, 100.0);
        rt.last_duty = Some(duty);
        Command::SetDuty(duty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_cpu_curve;
    use crate::curve::Response;

    fn fan(id: &str, mode: FanMode) -> FanConfig {
        FanConfig { id: id.into(), name: id.into(), mode, min_duty: 20.0, start_duty: 50.0, allow_stop: false, linked: vec![] }
    }

    fn instant() -> Response {
        Response { smoothing_s: 0.0, hysteresis_c: 0.0, ramp_up_pct_s: 0.0, ramp_down_pct_s: 0.0 }
    }

    fn curve_fan(id: &str, sources: &[&str]) -> FanConfig {
        fan(
            id,
            FanMode::Curve {
                sources: sources.iter().map(|s| s.to_string()).collect(),
                curve: default_cpu_curve(),
                response: instant(),
            },
        )
    }

    fn readings(pairs: &[(&str, f32)]) -> Readings {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn uses_hottest_source() {
        let cfg = Config { fans: vec![curve_fan("f", &["cpu", "gpu"])], ..Default::default() };
        let mut c = Controller::new();
        let out = c.tick(&cfg, &readings(&[("cpu", 45.0), ("gpu", 80.0)]), 1.0);
        assert_eq!(out, vec![("f".into(), Command::SetDuty(75.0))]);
    }

    #[test]
    fn sensor_loss_restores_once_then_resumes() {
        let cfg = Config { fans: vec![curve_fan("f", &["cpu"])], ..Default::default() };
        let mut c = Controller::new();
        c.tick(&cfg, &readings(&[("cpu", 60.0)]), 1.0);
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0), vec![("f".into(), Command::Restore)]);
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0), vec![], "restore is not repeated");
        assert_eq!(c.tick(&cfg, &readings(&[("cpu", 60.0)]), 1.0), vec![("f".into(), Command::SetDuty(40.0))]);
    }

    #[test]
    fn sensor_loss_full_speed_fallback() {
        let cfg = Config { fans: vec![curve_fan("f", &["cpu"])], on_sensor_loss: Fallback::Full, ..Default::default() };
        let mut c = Controller::new();
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0), vec![("f".into(), Command::SetDuty(100.0))]);
    }

    #[test]
    fn min_duty_and_stop_with_kick() {
        let mut f = fan("f", FanMode::Fixed { duty: 0.0 });
        let mut cfg = Config { fans: vec![f.clone()], ..Default::default() };
        let mut c = Controller::new();
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0)[0].1, Command::SetDuty(20.0), "min duty applies");

        f.allow_stop = true;
        cfg.fans = vec![f.clone()];
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0)[0].1, Command::SetDuty(0.0), "stop allowed");

        f.mode = FanMode::Fixed { duty: 30.0 };
        cfg.fans = vec![f];
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0)[0].1, Command::SetDuty(50.0), "kick-start");
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0)[0].1, Command::SetDuty(50.0), "kick held 2 s");
        assert_eq!(c.tick(&cfg, &readings(&[]), 1.0)[0].1, Command::SetDuty(30.0), "kick over");
    }

    #[test]
    fn override_wins_and_clears() {
        let cfg = Config { fans: vec![curve_fan("f", &["cpu"])], ..Default::default() };
        let mut c = Controller::new();
        c.set_override("f", Some(90.0));
        assert_eq!(c.tick(&cfg, &readings(&[("cpu", 45.0)]), 1.0)[0].1, Command::SetDuty(90.0));
        c.set_override("f", None);
        assert_eq!(c.tick(&cfg, &readings(&[("cpu", 45.0)]), 1.0)[0].1, Command::SetDuty(30.0));
    }

    #[test]
    fn removed_fan_and_shutdown_restore() {
        let mut cfg = Config { fans: vec![curve_fan("a", &["cpu"]), curve_fan("b", &["cpu"])], ..Default::default() };
        let mut c = Controller::new();
        c.tick(&cfg, &readings(&[("cpu", 50.0)]), 1.0);
        cfg.fans.truncate(1);
        let out = c.tick(&cfg, &readings(&[("cpu", 50.0)]), 1.0);
        assert!(out.contains(&("b".into(), Command::Restore)));
        assert_eq!(c.release_all(), vec![("a".into(), Command::Restore)]);
    }
}
