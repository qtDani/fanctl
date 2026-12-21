//! Glue between fanctl-core's sensor/fan ids and the concrete hardware.
//!
//! Sensor ids: `cpu.tctl`, `cpu.ccdN`, `mb.tempN`, `gpuG.core`.
//! Fan ids:    `mb.fanN` (motherboard output N), `gpuG.fanF`.

use fanctl_core::controller::{Command, Readings};
use fanctl_core::ipc::{FanInfo, GpuUsage, SensorInfo, Snapshot};
use fanctl_hw::amd::{ZenPower, ZenTemps};
use fanctl_hw::board::Mainboard;
use fanctl_hw::gpu::Gpus;
use fanctl_hw::ite::CHIP_IT8696E;
use fanctl_hw::pawnio::PawnIo;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

use crate::disks::Disks;
use crate::log;
use crate::net::Network;
use crate::usage::{self, CpuCounters};

/// What the ITE temperature inputs `mb.temp0..5` measure on boards where that's known, from
/// LibreHardwareMonitor's SuperIOHardware.cs (Gigabyte IT8696E boards, `GetIteConfigurationsB`).
/// The B850 AORUS ELITE WIFI7 isn't listed there; it's the same design as the X870 one.
/// LHM's "CPU" is a thermistor by the socket, named so here to tell it from the CPU's own reading.
const BOARD_TEMPS: [(&[&str], [&str; 6]); 2] = [
    (
        &["X870 AORUS ELITE WIFI7", "X870 AORUS ELITE WIFI7 ICE", "B850 AORUS ELITE WIFI7", "B850 AORUS ELITE WIFI7 ICE"],
        ["System", "Chipset", "CPU socket", "PCIe x16", "VRM", "EC"],
    ),
    (
        &["X870E AORUS PRO", "X870E AORUS PRO ICE", "X870E AORUS XTREME AI TOP"],
        ["System", "Chipset", "CPU socket", "PCIe x16", "VRM", "External 1"],
    ),
];

/// The motherboard's model from SMBIOS, e.g. "B850 AORUS ELITE WIFI7".
fn board_product() -> Option<String> {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(r"HARDWARE\DESCRIPTION\System\BIOS"), wide("BaseBoardProduct"));
    let mut buf = [0u16; 256];
    let mut len = size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
    };
    if r != 0 {
        return None;
    }
    let s = &buf[..(len as usize / 2).min(buf.len())];
    Some(String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]).trim().to_owned())
}

fn board_temp_labels(chip: u16) -> Option<[&'static str; 6]> {
    if chip != CHIP_IT8696E {
        return None;
    }
    let product = board_product()?;
    BOARD_TEMPS.iter().find(|(boards, _)| boards.iter().any(|b| b.eq_ignore_ascii_case(&product))).map(|(_, labels)| *labels)
}

enum FanRef {
    Board(usize),
    Gpu(u32, u32),
}

fn parse_fan(id: &str) -> Option<FanRef> {
    if let Some(n) = id.strip_prefix("mb.fan") {
        return n.parse().ok().map(FanRef::Board);
    }
    let rest = id.strip_prefix("gpu")?;
    let (g, f) = rest.split_once(".fan")?;
    Some(FanRef::Gpu(g.parse().ok()?, f.parse().ok()?))
}

pub struct Hardware {
    board: Option<Mainboard>,
    cpu: Option<ZenTemps>,
    gpus: Option<Gpus>,
    gpu_min: Vec<u32>,
    fan_ids: Vec<String>,
    cpu_counters: Option<CpuCounters>,
    cpu_power: Option<ZenPower>,
    /// A CPU power read failed and was logged.
    power_warned: bool,
    board_labels: Option<[&'static str; 6]>,
    disks: Disks,
    net: Network,
}

impl Hardware {
    /// Opens every backend that's available; missing ones are logged and skipped.
    pub fn open() -> Self {
        let io = PawnIo::load().map_err(|e| log!("PawnIO unavailable: {e}")).ok();
        let board = io.as_ref().and_then(|io| {
            Mainboard::open(io, Mainboard::default_snapshot_path()).map_err(|e| log!("motherboard: {e}")).ok()
        });
        let cpu = io.as_ref().and_then(|io| ZenTemps::open(io).map_err(|e| log!("CPU temps: {e}")).ok());
        let cpu_power = io.as_ref().and_then(|io| ZenPower::open(io).map_err(|e| log!("CPU power: {e}")).ok());
        let board_labels = board.as_ref().and_then(|b| board_temp_labels(b.chip_id()));
        let gpus = Gpus::open(Gpus::default_state_path()).map_err(|e| log!("NVIDIA GPU: {e}")).ok();

        let mut fan_ids = Vec::new();
        if let Some(b) = &board {
            fan_ids.extend((0..b.channels()).map(|i| format!("mb.fan{i}")));
        }
        let mut gpu_min = Vec::new();
        if let Some(g) = &gpus {
            for gi in 0..g.count().unwrap_or(0) {
                let r = g.read(gi).ok();
                gpu_min.push(r.as_ref().and_then(|r| r.min_max).map_or(30, |m| m.0));
                let n = r.map_or(0, |r| r.fans.len());
                fan_ids.extend((0..n).map(|f| format!("gpu{gi}.fan{f}")));
            }
        }
        log!(
            "hardware: board={} (labels {}) cpu={} cpu_power={} gpus={} fans={:?}",
            board.is_some(),
            if board_labels.is_some() { "known" } else { "generic" },
            cpu.is_some(),
            cpu_power.is_some(),
            gpu_min.len(),
            fan_ids
        );
        Self {
            board,
            cpu,
            gpus,
            gpu_min,
            fan_ids,
            cpu_counters: CpuCounters::open(),
            cpu_power,
            power_warned: false,
            board_labels,
            disks: Disks::start(),
            net: Network::default(),
        }
    }

    pub fn has_fan(&self, id: &str) -> bool {
        self.fan_ids.iter().any(|f| f == id)
    }

    /// Reads every sensor and fan.
    pub fn sample(&mut self) -> (Readings, Snapshot) {
        let mut readings = Readings::new();
        let mut snap = Snapshot::default();
        (snap.usage.cpu, snap.usage.cpu_clock) = self.cpu_counters.as_mut().map_or((None, None), CpuCounters::read);
        snap.usage.cpu_power = self.cpu_power.as_mut().and_then(|p| {
            p.read().unwrap_or_else(|e| {
                if !std::mem::replace(&mut self.power_warned, true) {
                    log!("CPU power: {e}");
                }
                None
            })
        });
        snap.usage.ram = usage::ram();
        snap.usage.disks = self.disks.latest();
        snap.usage.net = self.net.read();
        let mut gpu_usage = Vec::new();
        let mut sensor = |id: String, label: String, v: Option<f32>| {
            if let Some(v) = v {
                readings.insert(id.clone(), v);
            }
            snap.sensors.push(SensorInfo { id, label, celsius: v });
        };

        if let Some(cpu) = &self.cpu
            && let Some(t) = cpu.read()
        {
            sensor("cpu.tctl".into(), "CPU".into(), t.tctl);
            for (i, c) in t.ccds.iter().enumerate() {
                sensor(format!("cpu.ccd{}", i + 1), format!("CPU CCD{}", i + 1), Some(*c));
            }
        }

        let mut fans = Vec::new();
        if let Some(b) = &self.board {
            match b.read() {
                Ok(r) => {
                    for (i, t) in r.temps.iter().enumerate() {
                        let label = self.board_labels.and_then(|l| l.get(i).map(|s| s.to_string()));
                        sensor(format!("mb.temp{i}"), label.unwrap_or_else(|| format!("Motherboard {}", i + 1)), *t);
                    }
                    for i in 0..b.channels() {
                        fans.push(FanInfo {
                            id: format!("mb.fan{i}"),
                            label: format!("Header {}", i + 1),
                            rpm: r.rpms.get(i).copied().flatten(),
                            duty: b.is_controlled(i).then(|| r.pwm[i].duty as f32 / 2.55),
                            overridden: false,
                        });
                    }
                }
                Err(e) => log!("board read: {e}"),
            }
        }

        if let Some(g) = &self.gpus {
            for gi in 0..self.gpu_min.len() as u32 {
                let r = g.read(gi);
                gpu_usage.push(r.as_ref().map_or_else(
                    |_| GpuUsage::default(),
                    |r| GpuUsage {
                        load: r.load.map(|l| l as f32),
                        vram: r.vram,
                        name: r.name.clone(),
                        clock: r.clock.map(|c| c as f32),
                        power: r.power,
                    },
                ));
                if let Ok(r) = r {
                    sensor(format!("gpu{gi}.core"), "GPU".into(), r.temp_c);
                    for (fi, f) in r.fans.iter().enumerate() {
                        fans.push(FanInfo {
                            id: format!("gpu{gi}.fan{fi}"),
                            label: format!("GPU fan {}", fi + 1),
                            rpm: f.rpm.map(|v| v as f32),
                            duty: g.is_controlled(gi, fi as u32).then_some(f.percent.map(|p| p as f32)).flatten(),
                            overridden: false,
                        });
                    }
                }
            }
        }
        snap.fans = fans;
        snap.usage.gpus = gpu_usage;
        (readings, snap)
    }

    pub fn apply(&mut self, id: &str, cmd: Command) {
        let res = match (parse_fan(id), cmd) {
            (Some(FanRef::Board(ch)), Command::SetDuty(d)) => self.board.as_mut().map(|b| b.set_duty(ch, d).map_err(|e| e.to_string())),
            (Some(FanRef::Board(ch)), Command::Restore) => self.board.as_mut().map(|b| b.restore(ch).map_err(|e| e.to_string())),
            (Some(FanRef::Gpu(g, f)), Command::SetDuty(d)) => {
                let min = self.gpu_min.get(g as usize).copied().unwrap_or(30) as f32;
                self.gpus.as_mut().map(|gp| {
                    // Below the driver's manual minimum, let the card run its own curve
                    // (which includes zero-RPM mode at idle).
                    if d < min { gp.restore(g, f) } else { gp.set_fan(g, f, d) }.map_err(|e| e.to_string())
                })
            }
            (Some(FanRef::Gpu(g, f)), Command::Restore) => self.gpus.as_mut().map(|gp| gp.restore(g, f).map_err(|e| e.to_string())),
            (None, _) => Some(Err("unknown fan id".into())),
        };
        if let Some(Err(e)) = res {
            log!("apply {id} {cmd:?}: {e}");
        }
    }

    /// Hands every fan back to BIOS / driver control.
    pub fn restore_everything(&mut self) {
        if let Some(b) = &mut self.board
            && let Err(e) = b.restore_all()
        {
            log!("restore board: {e}");
        }
        if let Some(g) = &mut self.gpus
            && let Err(e) = g.restore_all()
        {
            log!("restore gpu: {e}");
        }
    }
}
