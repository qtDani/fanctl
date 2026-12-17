//! Starting curves for the setup wizard and the preset buttons.
//! Researched for a Ryzen 9 9950X3D on a 360 mm AIO and an RTX 5080 (Tctl spikes are
//! smoothed out over ~25 s; the GPU fans stop at idle like the stock zero-RPM mode).
use fanctl_core::config::{FanConfig, FanMode};
use fanctl_core::curve::{Curve, Point, Response};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Quiet,
    Balanced,
    Performance,
}

pub const PROFILES: [(Profile, &str, &str); 3] = [
    (Profile::Quiet, "Quiet", "Least noise; fans only speed up under load."),
    (Profile::Balanced, "Balanced", "Quiet at idle, firm when gaming. Recommended."),
    (Profile::Performance, "Performance", "Lowest temperatures, more noise."),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cpu,
    Case,
    Gpu,
    Pump,
}

fn pts(p: &[(f32, f32)]) -> Curve {
    Curve { points: p.iter().map(|&(temp, duty)| Point { temp, duty }).collect() }
}

pub fn curve(kind: Kind, profile: Profile) -> Curve {
    use Profile::*;
    match (kind, profile) {
        (Kind::Cpu | Kind::Pump, Quiet) => pts(&[(50., 25.), (65., 30.), (75., 45.), (85., 70.), (92., 100.)]),
        (Kind::Cpu | Kind::Pump, Balanced) => pts(&[(45., 30.), (60., 35.), (72., 50.), (82., 75.), (90., 100.)]),
        (Kind::Cpu | Kind::Pump, Performance) => pts(&[(40., 35.), (55., 45.), (68., 60.), (78., 85.), (86., 100.)]),
        // Case fans follow the hotter of CPU and GPU, which is nearly always the CPU.
        (Kind::Case, Quiet) => pts(&[(60., 25.), (75., 35.), (85., 55.), (92., 80.), (95., 100.)]),
        (Kind::Case, Balanced) => pts(&[(55., 30.), (72., 40.), (82., 60.), (90., 85.), (94., 100.)]),
        (Kind::Case, Performance) => pts(&[(50., 35.), (68., 50.), (78., 70.), (86., 100.)]),
        // Zero-RPM below the first step, like the card's own BIOS.
        (Kind::Gpu, Quiet) => pts(&[(54., 0.), (55., 30.), (65., 38.), (72., 50.), (78., 65.), (83., 85.), (86., 100.)]),
        (Kind::Gpu, Balanced) => pts(&[(49., 0.), (50., 30.), (60., 40.), (68., 55.), (75., 70.), (82., 100.)]),
        (Kind::Gpu, Performance) => pts(&[(40., 30.), (55., 40.), (65., 55.), (72., 75.), (78., 100.)]),
    }
}
/// What kind of fan a group is, from its members and name.
pub fn kind_of(ids: &[String], name: &str) -> Kind {
    let n = name.to_lowercase();
    if n.contains("pomp") || n.contains("pump") {
        Kind::Pump
    } else if ids.iter().any(|i| i.starts_with("gpu")) {
        Kind::Gpu
    } else if ["aio", "dissip", "radiat", "cpu", "liquid"].iter().any(|k| n.contains(k)) || ids.iter().any(|i| i == "mb.fan0") {
        Kind::Cpu
    } else {
        Kind::Case
    }
}

/// A complete fan entry for this kind and profile.
pub fn make_fan(ids: &[String], name: &str, kind: Kind, profile: Profile, gpu_present: bool) -> FanConfig {
    let base = |mode| FanConfig {
        id: ids[0].clone(),
        name: name.to_owned(),
        mode,
        min_duty: 25.0,
        start_duty: 40.0,
        allow_stop: false,
        linked: ids[1..].to_vec(),
    };
    // Performance reacts about a third faster; Quiet and Balanced share the slow, steady response.
    let fast = profile == Profile::Performance;
    let resp = |smoothing_s: f32, hysteresis_c, ramp_up_pct_s, ramp_down_pct_s| Response {
        smoothing_s: if fast { (smoothing_s * 0.65).round() } else { smoothing_s },
        hysteresis_c,
        ramp_up_pct_s,
        ramp_down_pct_s,
    };
    let curve_mode = |response| FanMode::Curve { sources: auto_sources(kind, gpu_present), curve: curve(kind, profile), response };
    match kind {
        Kind::Pump => FanConfig { min_duty: 100.0, ..base(FanMode::Fixed { duty: 100.0 }) },
        Kind::Gpu if fast => FanConfig { min_duty: 30.0, ..base(curve_mode(resp(4.0, 2.5, 4.0, 1.5))) },
        Kind::Gpu => FanConfig { min_duty: 0.0, start_duty: 0.0, allow_stop: true, ..base(curve_mode(resp(4.0, 3.0, 4.0, 1.5))) },
        Kind::Cpu => base(curve_mode(resp(25.0, 3.5, 3.0, 1.0))),
        Kind::Case => base(curve_mode(resp(25.0, 3.0, 2.0, 1.0))),
    }
}
/// The sensors a fan follows, chosen from what it cools (no manual picking):
/// CPU cooler → CPU, graphics card → GPU, case fans → the hotter of CPU and GPU.
pub fn auto_sources(kind: Kind, gpu_present: bool) -> Vec<String> {
    match kind {
        Kind::Gpu => vec!["gpu0.core".into()],
        Kind::Cpu | Kind::Pump => vec!["cpu.tctl".into()],
        Kind::Case if gpu_present => vec!["cpu.tctl".into(), "gpu0.core".into()],
        Kind::Case => vec!["cpu.tctl".into()],
    }
}

/// Plain-words description of what a fan of this kind follows.
pub fn follows_text(kind: Kind, gpu_present: bool) -> &'static str {
    match kind {
        Kind::Gpu => "Follows the graphics card temperature",
        Kind::Cpu | Kind::Pump => "Follows the CPU temperature",
        Kind::Case if gpu_present => "Follows whichever is hotter: CPU or graphics card",
        Kind::Case => "Follows the CPU temperature",
    }
}

/// Friendly name for a sensor id.
pub fn sensor_label(id: &str) -> String {
    match id {
        "cpu.tctl" => return "CPU".into(),
        "gpu0.core" => return "GPU".into(),
        _ => {}
    }
    if let Some(n) = id.strip_prefix("cpu.ccd") {
        return format!("CPU CCD {n}");
    }
    if let Some(n) = id.strip_prefix("mb.temp").and_then(|n| n.parse::<u32>().ok()) {
        return format!("Motherboard {}", n + 1);
    }
    id.to_owned()
}

/// Friendly name for a fan output.
pub fn fan_label(id: &str) -> String {
    if let Some(n) = id.strip_prefix("mb.fan").and_then(|n| n.parse::<u32>().ok()) {
        return format!("Motherboard output {}", n + 1);
    }
    if let Some((_, f)) = id.strip_prefix("gpu").and_then(|r| r.split_once(".fan")) {
        if let Ok(f) = f.parse::<u32>() {
            return format!("GPU fans {}", f + 1);
        }
    }
    id.to_owned()
}

/// Group names the earlier Italian setup suggested, in English.
pub fn english_name(name: &str) -> Option<&'static str> {
    Some(match name.trim() {
        "Dissipatore AIO" => "AIO radiator",
        "Pompa AIO" => "AIO pump",
        "Ventole frontali" => "Front fans",
        "Ventole superiori" => "Top fans",
        "Ventola posteriore" => "Rear fan",
        "Ventole inferiori" => "Bottom fans",
        "Scheda video" => "Graphics card",
        _ => return None,
    })
}
