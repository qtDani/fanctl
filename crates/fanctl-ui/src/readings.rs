// SPDX-License-Identifier: GPL-3.0-or-later
//! Every reading the dashboard and the overlay show: what it's called, how it's written,
//! its graph's scale and color, and the last five minutes of all of them.
//!
//! The service keeps the history too (`Request::History`), so a window that just opened
//! shows the last five minutes at once; after that each process adds the values it polls.
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use fanctl_core::config::Config;
use fanctl_core::ipc::{DiskInfo, Reply, Request, Snapshot, HISTORY_EVERY_MS, HISTORY_LEN};

use crate::fans::{group_ids, group_state};
use crate::theme;

pub const CPU_TEMP: &str = "cpu.tctl";
pub const GPU_TEMP: &str = "gpu0.core";

/// How a graph's vertical scale is chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    /// Always from the first to the second value, e.g. 0–100 for load.
    Fixed(f32, f32),
    /// Follows the values, spanning at least this much (temperatures: 20 °C), so small
    /// wobbles stay small.
    Follow(f32),
    /// From zero to a bit above the highest value, at least this high (speeds, power).
    Zero(f32),
    /// Like `Zero`, but heights follow the square root of the value (network speeds), so one
    /// big download doesn't flatten everything else into the baseline.
    Root(f32),
}

/// Temperatures: a 3° wobble at idle stays a ripple, not a mountain range.
pub const TEMP_SCALE: Scale = Scale::Follow(20.0);

/// A graph's vertical range, and the spacing of its grid lines (round numbers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    pub lo: f32,
    pub hi: f32,
    pub step: f32,
}

/// The smallest of 1, 2 or 5 × a power of ten that is at least `x`.
pub fn nice(x: f32) -> f32 {
    if !(x > 0.0) || !x.is_finite() {
        return 1.0;
    }
    let p = 10f32.powf(x.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * p).find(|v| *v >= x * 0.999).unwrap_or(10.0 * p)
}

impl Scale {
    /// How high `v` sits between the bottom (0) and the top (1) of a `lo`–`hi` graph.
    pub fn pos(self, v: f32, lo: f32, hi: f32) -> f32 {
        let f = ((v - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0);
        if matches!(self, Scale::Root(_)) { f.sqrt() } else { f }
    }

    /// The bottom and top for these samples.
    pub fn bounds(self, samples: &[f32]) -> (f32, f32) {
        let a = self.axis(samples, 1.0, 4.0);
        (a.lo, a.hi)
    }

    /// The range for these samples, ending on round numbers so the graph doesn't rescale at
    /// every new value, and a grid step giving at most `lines` lines. `unit` turns stored
    /// values into shown ones (8 for bytes per second shown as bits) so the round numbers are
    /// round on screen.
    pub fn axis(self, samples: &[f32], unit: f32, lines: f32) -> Axis {
        let lo = samples.iter().copied().fold(f32::MAX, f32::min) * unit;
        let hi = samples.iter().copied().fold(f32::MIN, f32::max) * unit;
        let (lo, hi) = match self {
            Scale::Fixed(a, b) => (a * unit, b * unit),
            _ if samples.is_empty() => (0.0, unit),
            Scale::Follow(min_span) => {
                let min_span = min_span * unit;
                let snap = nice(min_span / 4.0);
                let span = (hi - lo).max(min_span);
                let mid = (lo + hi) / 2.0;
                let mut bottom = ((mid - span / 2.0) / snap).floor() * snap;
                let mut top = ((mid + span / 2.0) / snap).ceil() * snap;
                // Keep the line off the edges.
                if top - hi < snap * 0.3 {
                    top += snap;
                }
                if lo - bottom < snap * 0.3 {
                    bottom -= snap;
                }
                (bottom, top)
            }
            Scale::Zero(min_top) => {
                let x = (hi * 1.05).max(min_top * unit);
                let step = nice(x / lines);
                (0.0, (x / step).ceil() * step)
            }
            Scale::Root(min_top) => {
                let x = (hi * 1.1).max(min_top * unit);
                let p = 10f32.powf(x.log10().floor());
                let top = [1.0, 1.5, 2.0, 3.0, 5.0, 7.5, 10.0].into_iter().map(|m| m * p).find(|v| *v >= x).unwrap_or(10.0 * p);
                (0.0, top)
            }
        };
        Axis { lo: lo / unit, hi: hi / unit, step: nice((hi - lo) / lines) / unit }
    }
}

// ---------------------------------------------------------------- formatting
/// GB as Windows counts them (GiB).
pub fn gb(bytes: f64) -> f64 {
    bytes / (1u64 << 30) as f64
}

/// "14.2 GB", or "3.6 TB" from 1000 GB up (binary, like File Explorer).
pub fn size(bytes: u64) -> String {
    let g = gb(bytes as f64);
    if g >= 1000.0 { format!("{:.1} TB", g / 1024.0) } else if g >= 100.0 { format!("{g:.0} GB") } else { format!("{g:.1} GB") }
}

/// Disk speed: "820 KB/s", "12.4 MB/s", "1.2 GB/s".
pub fn bytes_rate(b: f64) -> (String, &'static str) {
    if b >= 1e9 {
        (format!("{:.2}", b / 1e9), "GB/s")
    } else if b >= 1e8 {
        (format!("{:.0}", b / 1e6), "MB/s")
    } else if b >= 1e6 {
        (format!("{:.1}", b / 1e6), "MB/s")
    } else {
        (format!("{:.0}", b / 1e3), "KB/s")
    }
}

/// Network speed from bytes per second: "420 Kbps", "1.7 Mbps", "1.20 Gbps".
pub fn bits_rate(bytes: f64) -> (String, &'static str) {
    let b = bytes * 8.0;
    if b >= 1e9 {
        (format!("{:.2}", b / 1e9), "Gbps")
    } else if b >= 1e8 {
        (format!("{:.0}", b / 1e6), "Mbps")
    } else if b >= 1e6 {
        (format!("{:.1}", b / 1e6), "Mbps")
    } else {
        (format!("{:.0}", b / 1e3), "Kbps")
    }
}

/// A link speed in bits per second: "1 Gbps", "2.5 Gbps", "100 Mbps".
pub fn link(bits: u64) -> String {
    let b = bits as f64;
    if b >= 1e9 { format!("{} Gbps", trim(b / 1e9)) } else { format!("{} Mbps", trim(b / 1e6)) }
}

fn trim(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

pub fn join(v: (String, &str)) -> String {
    format!("{} {}", v.0, v.1)
}

// ---------------------------------------------------------------- readings
/// One reading as shown: which card it belongs to, its label there, the history key its
/// graph uses, the value as text, and the graph's scale. `temp` readings are orange; the rest
/// use the accent color.
#[derive(Clone, Debug)]
pub struct Reading {
    pub part: &'static str,
    pub label: String,
    pub key: String,
    pub value: String,
    pub scale: Scale,
    pub temp: bool,
}

/// The card names, in the order the overlay shows them.
pub const PARTS: [&str; 8] = ["CPU", "GPU", "RAM", "SSD", "Disk", "Net", "Board", "Fans"];

fn sensor(snap: &Snapshot, id: &str) -> Option<f32> {
    snap.sensors.iter().find(|x| x.id == id)?.celsius
}

/// The disk Windows runs from (the one holding C:), or else the first one.
pub fn system_disk(snap: &Snapshot) -> Option<(usize, &DiskInfo)> {
    let disks = &snap.usage.disks;
    disks.iter().enumerate().find(|(_, d)| d.volumes.iter().any(|v| v.letter.eq_ignore_ascii_case("C:"))).or_else(|| disks.iter().enumerate().next())
}

/// The reading behind an overlay id (see [`choices`]), if it has a value right now.
pub fn reading(id: &str, snap: &Snapshot, cfg: Option<&Config>) -> Option<Reading> {
    let u = &snap.usage;
    let gpu = u.gpus.first();
    let r = |part, label: &str, key: &str, value: String, scale, temp| Some(Reading { part, label: label.into(), key: key.into(), value, scale, temp });
    let temp = |part, key: &str, label: &str| r(part, label, key, theme::temp(sensor(snap, key)?), TEMP_SCALE, true);
    let percent = |v: f32| format!("{v:.0}%");
    match id {
        "cpu.temp" => temp("CPU", CPU_TEMP, "Temp"),
        "cpu.load" => r("CPU", "Load", "cpu.load", percent(u.cpu?), Scale::Fixed(0.0, 100.0), false),
        "cpu.clock" => r("CPU", "Clock", "cpu.clock", format!("{:.2} GHz", u.cpu_clock? / 1000.0), Scale::Follow(1000.0), false),
        "cpu.power" => r("CPU", "Power", "cpu.power", format!("{:.0} W", u.cpu_power?), Scale::Zero(50.0), false),
        "gpu.temp" => temp("GPU", GPU_TEMP, "Temp"),
        "gpu.load" => r("GPU", "Load", "gpu0.load", percent(gpu?.load?), Scale::Fixed(0.0, 100.0), false),
        "gpu.clock" => r("GPU", "Clock", "gpu0.clock", format!("{:.0} MHz", gpu?.clock?), Scale::Zero(1000.0), false),
        "gpu.power" => r("GPU", "Power", "gpu0.power", format!("{:.0} W", gpu?.power?), Scale::Zero(50.0), false),
        "vram" => {
            let (used, total) = gpu?.vram?;
            r("GPU", "VRAM", "gpu0.vram", format!("{:.1} GB", gb(used as f64)), Scale::Fixed(0.0, total as f32), false)
        }
        "ram" => {
            let (used, total) = u.ram?;
            r("RAM", "Used", "ram", format!("{:.1} GB", gb(used as f64)), Scale::Fixed(0.0, total as f32), false)
        }
        "disk.temp" | "disk.active" => {
            let (i, d) = system_disk(snap)?;
            let part = if d.ssd == Some(false) { "Disk" } else { "SSD" };
            if id == "disk.temp" {
                r(part, "Temp", &format!("disk{i}.temp"), theme::temp(d.temp?), TEMP_SCALE, true)
            } else {
                r(part, "Active", &format!("disk{i}.active"), percent(d.active?), Scale::Fixed(0.0, 100.0), false)
            }
        }
        "net.down" => r("Net", "Down", "net.down", join(bits_rate(u.net.as_ref()?.down)), Scale::Root(125_000.0), false),
        "net.up" => r("Net", "Up", "net.up", join(bits_rate(u.net.as_ref()?.up)), Scale::Root(125_000.0), false),
        _ if id.starts_with("mb.temp") => {
            let s = snap.sensors.iter().find(|s| s.id == id)?;
            r("Board", &short_board_label(&s.label), id, theme::temp(s.celsius?), TEMP_SCALE, true)
        }
        _ => {
            let name = id.strip_prefix("fan:")?;
            let f = cfg?.fans.iter().find(|f| f.name == name)?;
            let rpm = group_state(f, snap).rpm?;
            let key = format!("{}.rpm", group_ids(f).first()?);
            r("Fans", name, &key, format!("{rpm:.0} rpm"), Scale::Zero(1000.0), false)
        }
    }
}

/// "Motherboard 3" reads "Sensor 3" on a card that already says Board.
fn short_board_label(label: &str) -> String {
    label.strip_prefix("Motherboard ").map(|n| format!("Sensor {n}")).unwrap_or_else(|| label.to_owned())
}

/// What the overlay can show, grouped by part as Settings lists them: (group, [(id, name)]).
/// Motherboard sensors and fan groups come from the live data and the fan setup.
pub fn choices(snap: Option<&Snapshot>, cfg: Option<&Config>) -> Vec<(&'static str, Vec<(String, String)>)> {
    let fixed = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    let mut out = vec![
        ("CPU", fixed(&[("cpu.temp", "Temperature"), ("cpu.load", "Usage"), ("cpu.clock", "Clock"), ("cpu.power", "Power")])),
        ("GPU", fixed(&[("gpu.temp", "Temperature"), ("gpu.load", "Usage"), ("gpu.clock", "Clock"), ("gpu.power", "Power"), ("vram", "VRAM")])),
        ("Memory", fixed(&[("ram", "RAM in use")])),
        ("Storage", fixed(&[("disk.temp", "Temperature"), ("disk.active", "Activity")])),
        ("Network", fixed(&[("net.down", "Download"), ("net.up", "Upload")])),
    ];
    if let Some(s) = snap {
        let board: Vec<(String, String)> = s.sensors.iter().filter(|x| x.id.starts_with("mb.temp") && x.celsius.is_some()).map(|x| (x.id.clone(), short_board_label(&x.label))).collect();
        if !board.is_empty() {
            out.push(("Motherboard", board));
        }
    }
    if let Some(c) = cfg {
        let fans: Vec<(String, String)> = c.fans.iter().map(|f| (format!("fan:{}", f.name), f.name.clone())).collect();
        if !fans.is_empty() {
            out.push(("Fans", fans));
        }
    }
    out
}

/// Whether a saved overlay id is one [`reading`] understands (the list itself depends on
/// the hardware, so unknown-looking ids from the same families are kept).
pub fn valid_id(id: &str) -> bool {
    const FIXED: [&str; 14] =
        ["cpu.temp", "cpu.load", "cpu.clock", "cpu.power", "gpu.temp", "gpu.load", "gpu.clock", "gpu.power", "vram", "ram", "disk.temp", "disk.active", "net.down", "net.up"];
    FIXED.contains(&id) || id.starts_with("mb.temp") || id.strip_prefix("fan:").is_some_and(|n| !n.is_empty())
}

/// The chosen readings that have a value, grouped into cards in [`PARTS`] order and, within
/// a card, in the order Settings lists them.
pub fn chosen(ids: &[String], snap: &Snapshot, cfg: Option<&Config>) -> Vec<(&'static str, Vec<Reading>)> {
    let mut cards: Vec<(&'static str, Vec<Reading>)> = Vec::new();
    let order = choices(Some(snap), cfg);
    for id in order.iter().flat_map(|(_, v)| v.iter().map(|(id, _)| id)) {
        if !ids.contains(id) {
            continue;
        }
        if let Some(r) = reading(id, snap, cfg) {
            match cards.iter_mut().find(|c| c.0 == r.part) {
                Some(c) => c.1.push(r),
                None => cards.push((r.part, vec![r])),
            }
        }
    }
    cards.sort_by_key(|c| PARTS.iter().position(|p| *p == c.0));
    cards
}

// ---------------------------------------------------------------- history
/// The last five minutes of every reading, keyed like `Snapshot::metrics`.
#[derive(Clone, Default)]
pub struct History {
    series: BTreeMap<String, VecDeque<f32>>,
    last: Option<Instant>,
}

impl History {
    /// What the service remembers (empty if it's an older one that doesn't).
    pub fn fetch() -> Option<Self> {
        match crate::ipc::call(&Request::History) {
            Ok(Reply::History { series, .. }) => Some(Self {
                series: series.into_iter().map(|(k, v)| (k, v.into_iter().rev().take(HISTORY_LEN).rev().collect())).collect(),
                last: Some(Instant::now()),
            }),
            _ => None,
        }
    }

    /// Adds a snapshot's values, at most one every `HISTORY_EVERY_MS` (a little early is fine:
    /// polls don't line up exactly).
    pub fn record(&mut self, snap: &Snapshot) {
        let every = Duration::from_millis(HISTORY_EVERY_MS * 9 / 10);
        if self.last.is_some_and(|t| t.elapsed() < every) {
            return;
        }
        self.last = Some(Instant::now());
        for (k, v) in snap.metrics() {
            let h = self.series.entry(k).or_default();
            h.push_back(v);
            if h.len() > HISTORY_LEN {
                h.pop_front();
            }
        }
    }

    /// One reading's values, oldest first.
    pub fn get(&self, key: &str) -> Vec<f32> {
        self.series.get(key).map(|h| h.iter().copied().collect()).unwrap_or_default()
    }
}

#[cfg(test)]
impl History {
    /// For previews: a ready-made history.
    pub fn from_series(series: BTreeMap<String, Vec<f32>>) -> Self {
        Self { series: series.into_iter().map(|(k, v)| (k, v.into())).collect(), last: None }
    }
}
