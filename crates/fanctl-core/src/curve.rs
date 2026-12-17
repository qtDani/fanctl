//! Fan curves: temperature → duty mapping, plus the response shaping
//! (smoothing, hysteresis, ramp limits) that keeps fans calm on spiky CPUs.

use serde::{Deserialize, Serialize};

/// One curve point: at `temp` °C, run at `duty` percent (0–100).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub temp: f32,
    pub duty: f32,
}

/// A piecewise-linear curve. Below the first point the first duty applies,
/// above the last point the last duty applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub points: Vec<Point>,
}

impl Curve {
    /// Sorts points by temperature and clamps duties to 0–100.
    pub fn normalized(mut self) -> Self {
        self.points.sort_by(|a, b| a.temp.total_cmp(&b.temp));
        for p in &mut self.points {
            p.duty = p.duty.clamp(0.0, 100.0);
        }
        self
    }

    /// Duty in percent for `temp`. Assumes points are sorted (see [`Curve::normalized`]).
    /// An empty curve yields 100% — the safe answer.
    pub fn eval(&self, temp: f32) -> f32 {
        let pts = &self.points;
        let (Some(first), Some(last)) = (pts.first(), pts.last()) else {
            return 100.0;
        };
        if temp <= first.temp {
            return first.duty;
        }
        if temp >= last.temp {
            return last.duty;
        }
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if temp <= b.temp {
                let span = b.temp - a.temp;
                if span <= f32::EPSILON {
                    return b.duty;
                }
                return a.duty + (temp - a.temp) / span * (b.duty - a.duty);
            }
        }
        last.duty
    }
}

/// How quickly and calmly a fan follows its curve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Response {
    /// Average the temperature over roughly this many seconds before
    /// looking it up. Filters out the short spikes X3D CPUs are known for.
    pub smoothing_s: f32,
    /// Speed up immediately when temperature rises, but only slow down
    /// once it has dropped this many °C below the last trigger point.
    pub hysteresis_c: f32,
    /// Max duty increase per second (percentage points).
    pub ramp_up_pct_s: f32,
    /// Max duty decrease per second (percentage points).
    pub ramp_down_pct_s: f32,
}

impl Default for Response {
    fn default() -> Self {
        Self { smoothing_s: 3.0, hysteresis_c: 3.0, ramp_up_pct_s: 15.0, ramp_down_pct_s: 5.0 }
    }
}

/// Per-fan runtime state of the response shaping.
#[derive(Debug, Clone, Default)]
pub struct ResponseState {
    smoothed: Option<f32>,
    trigger_temp: Option<f32>,
    duty: Option<f32>,
}

impl ResponseState {
    /// Feed one temperature sample taken `dt` seconds after the previous one
    /// and get the shaped duty for it.
    pub fn step(&mut self, curve: &Curve, resp: &Response, temp: f32, dt: f32) -> f32 {
        // 1. Exponential smoothing with a time constant of `smoothing_s`.
        let smoothed = match self.smoothed {
            Some(prev) if resp.smoothing_s > 0.0 => {
                let alpha = (dt / (resp.smoothing_s + dt)).clamp(0.0, 1.0);
                prev + alpha * (temp - prev)
            }
            _ => temp,
        };
        self.smoothed = Some(smoothed);

        // 2. Hysteresis: rising temps act immediately, falling temps only
        //    once they've dropped `hysteresis_c` below the trigger point.
        let trigger = match self.trigger_temp {
            Some(t) if smoothed < t && t - smoothed < resp.hysteresis_c => t,
            _ => smoothed,
        };
        self.trigger_temp = Some(trigger);

        // 3. Ramp limiting towards the curve's target.
        let target = curve.eval(trigger);
        let duty = match self.duty {
            Some(prev) => {
                let up = resp.ramp_up_pct_s * dt;
                let down = resp.ramp_down_pct_s * dt;
                let limited = if resp.ramp_up_pct_s > 0.0 { target.min(prev + up) } else { target };
                if limited < prev && resp.ramp_down_pct_s > 0.0 { limited.max(prev - down) } else { limited }
            }
            None => target,
        };
        self.duty = Some(duty);
        duty
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve() -> Curve {
        Curve {
            points: vec![
                Point { temp: 45.0, duty: 30.0 },
                Point { temp: 60.0, duty: 40.0 },
                Point { temp: 80.0, duty: 75.0 },
                Point { temp: 90.0, duty: 100.0 },
            ],
        }
    }

    #[test]
    fn eval_clamps_and_interpolates() {
        let c = curve();
        assert_eq!(c.eval(20.0), 30.0);
        assert_eq!(c.eval(100.0), 100.0);
        assert_eq!(c.eval(60.0), 40.0);
        assert!((c.eval(70.0) - 57.5).abs() < 1e-4);
    }

    #[test]
    fn empty_curve_is_full_speed() {
        assert_eq!(Curve { points: vec![] }.eval(50.0), 100.0);
    }

    #[test]
    fn normalized_sorts_and_clamps() {
        let c = Curve {
            points: vec![Point { temp: 80.0, duty: 150.0 }, Point { temp: 40.0, duty: -5.0 }],
        }
        .normalized();
        assert_eq!(c.points[0], Point { temp: 40.0, duty: 0.0 });
        assert_eq!(c.points[1], Point { temp: 80.0, duty: 100.0 });
    }

    #[test]
    fn short_spike_is_smoothed_away() {
        let c = curve();
        let r = Response { smoothing_s: 5.0, hysteresis_c: 0.0, ramp_up_pct_s: 0.0, ramp_down_pct_s: 0.0 };
        let mut s = ResponseState::default();
        for _ in 0..10 {
            s.step(&c, &r, 50.0, 1.0);
        }
        // A 1-second jump to 85°C should barely move the fan.
        let d = s.step(&c, &r, 85.0, 1.0);
        assert!(d < c.eval(60.0), "spike leaked through: {d}");
    }

    #[test]
    fn hysteresis_holds_until_drop_exceeds_band() {
        let c = curve();
        let r = Response { smoothing_s: 0.0, hysteresis_c: 4.0, ramp_up_pct_s: 0.0, ramp_down_pct_s: 0.0 };
        let mut s = ResponseState::default();
        let high = s.step(&c, &r, 70.0, 1.0);
        assert_eq!(s.step(&c, &r, 67.0, 1.0), high, "dropped within band");
        assert!(s.step(&c, &r, 65.0, 1.0) < high, "dropped past band");
        assert!(s.step(&c, &r, 72.0, 1.0) > high, "rise acts immediately");
    }

    #[test]
    fn ramp_limits_both_directions() {
        let c = curve();
        let r = Response { smoothing_s: 0.0, hysteresis_c: 0.0, ramp_up_pct_s: 10.0, ramp_down_pct_s: 2.0 };
        let mut s = ResponseState::default();
        assert_eq!(s.step(&c, &r, 40.0, 1.0), 30.0);
        assert_eq!(s.step(&c, &r, 90.0, 1.0), 40.0);
        assert_eq!(s.step(&c, &r, 40.0, 1.0), 38.0);
    }
}
