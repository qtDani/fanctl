//! The control loop: sample → decide → apply, plus request handling.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fanctl_core::config::{Config, FanConfig, FanMode};
use fanctl_core::controller::{Command, Controller};
use fanctl_core::ipc::{HISTORY_EVERY_MS, HISTORY_LEN, Reply, Request, Snapshot};
use tokio::sync::{mpsc, oneshot};

use crate::hardware::Hardware;
use crate::log;

pub enum Event {
    Request(Request, oneshot::Sender<Reply>),
    Suspend,
    Resume,
    Stop,
}

pub fn config_path() -> PathBuf {
    let pd = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
    PathBuf::from(pd).join("fanctl").join("config.toml")
}

fn load_config(path: &std::path::Path) -> Config {
    if !path.exists() {
        log!("no config at {} — waiting for setup; all fans stay on BIOS/driver control", path.display());
        return Config::default();
    }
    match Config::load(path) {
        Ok(c) => c,
        Err(e) => {
            log!("config error ({e}); all fans stay on BIOS/driver control until it is fixed");
            Config::default()
        }
    }
}

/// The config plus temporary entries for overridden fans that aren't configured
/// (used by the setup wizard to spin a fan before it has a curve).
fn effective(cfg: &Config, ctl: &Controller) -> Config {
    let mut eff = cfg.clone();
    for id in ctl.overridden_fans() {
        if !eff.fans.iter().any(|f| f.id == id) {
            eff.fans.push(FanConfig {
                id: id.to_owned(),
                name: id.to_owned(),
                mode: FanMode::Bios,
                min_duty: 0.0,
                start_duty: 0.0,
                allow_stop: true,
                linked: Vec::new(),
            });
        }
    }
    eff
}

/// The last few minutes of every reading in [`Snapshot::metrics`], for the dashboard's graphs.
struct History {
    series: BTreeMap<String, Series>,
    next: Instant,
    /// How many times values were kept.
    count: u64,
}

struct Series {
    values: VecDeque<f32>,
    /// `History::count` when this series last got a value.
    last: u64,
}

impl History {
    /// Samples a little early still count, so 1 s samples give an even 2 s spacing despite timer jitter.
    const SLACK: Duration = Duration::from_millis(200);

    fn new() -> Self {
        Self { series: BTreeMap::new(), next: Instant::now(), count: 0 }
    }

    /// Keeps the snapshot's values when the next one is due.
    fn record(&mut self, snap: &Snapshot, now: Instant) {
        if now + Self::SLACK < self.next {
            return;
        }
        // A fixed schedule keeps the average spacing exact; after a gap it starts over.
        let every = Duration::from_millis(HISTORY_EVERY_MS);
        self.next += every;
        if self.next <= now {
            self.next = now + every;
        }
        self.count += 1;
        for (key, v) in snap.metrics() {
            let s = self.series.entry(key).or_insert_with(|| Series { values: VecDeque::with_capacity(HISTORY_LEN), last: 0 });
            if s.values.len() == HISTORY_LEN {
                s.values.pop_front();
            }
            s.values.push_back(v);
            s.last = self.count;
        }
        // Readings that had no value for a whole window are gone (a removed disk, an unplugged fan).
        let count = self.count;
        self.series.retain(|_, s| count - s.last < HISTORY_LEN as u64);
    }

    /// Polling slower than the history period keeps a value every poll.
    fn reply(&self, poll_interval_ms: u32) -> Reply {
        Reply::History {
            every_ms: HISTORY_EVERY_MS.max(poll_interval_ms as u64),
            series: self.series.iter().map(|(k, s)| (k.clone(), s.values.iter().copied().collect())).collect(),
        }
    }
}

pub async fn run(mut rx: mpsc::UnboundedReceiver<Event>) {
    let path = config_path();
    let mut cfg = load_config(&path);
    let mut hw = Hardware::open();
    let mut ctl = Controller::new();
    let mut snap = Snapshot::default();
    let mut history = History::new();
    let mut paused = false;

    let new_interval = |ms: u32| {
        let mut i = tokio::time::interval(Duration::from_millis(ms as u64));
        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        i
    };
    let mut interval = new_interval(cfg.poll_interval_ms);
    let mut last = Instant::now();
    log!("engine started");

    loop {
        tokio::select! {
            _ = interval.tick() => {
                let now = Instant::now();
                let dt = (now - last).as_secs_f32().clamp(0.05, 10.0);
                last = now;
                let (readings, s) = hw.sample();
                snap = s;
                if !paused {
                    for (id, cmd) in ctl.tick(&effective(&cfg.expanded(), &ctl), &readings, dt) {
                        hw.apply(&id, cmd);
                    }
                }
                for f in &mut snap.fans {
                    f.overridden = ctl.override_of(&f.id).is_some();
                }
                history.record(&snap, now);
            }
            ev = rx.recv() => match ev {
                None | Some(Event::Stop) => break,
                Some(Event::Suspend) => {
                    log!("suspend: handing fans back to BIOS/driver");
                    paused = true;
                    release(&mut ctl, &mut hw);
                }
                Some(Event::Resume) => {
                    log!("resume");
                    paused = false;
                    last = Instant::now();
                }
                Some(Event::Request(req, reply)) => {
                    let r = match req {
                        Request::Snapshot => Reply::Snapshot(snap.clone()),
                        Request::GetConfig => Reply::Config { config: cfg.clone() },
                        Request::History => history.reply(cfg.poll_interval_ms),
                        Request::SetConfig { config } => match config.validated() {
                            Ok(c) => match c.save(&path) {
                                Ok(()) => {
                                    if c.poll_interval_ms != cfg.poll_interval_ms {
                                        interval = new_interval(c.poll_interval_ms);
                                    }
                                    cfg = c;
                                    log!("config updated ({} fans)", cfg.fans.len());
                                    Reply::Ok
                                }
                                Err(e) => Reply::Error { message: e.to_string() },
                            },
                            Err(e) => Reply::Error { message: e.to_string() },
                        },
                        Request::SetOverride { fan, duty } => {
                            if hw.has_fan(&fan) {
                                ctl.set_override(&fan, duty);
                                Reply::Ok
                            } else {
                                Reply::Error { message: format!("unknown fan `{fan}`") }
                            }
                        }
                    };
                    let _ = reply.send(r);
                }
            }
        }
    }

    release(&mut ctl, &mut hw);
    log!("engine stopped; all fans handed back");
}

fn release(ctl: &mut Controller, hw: &mut Hardware) {
    for (id, cmd) in ctl.release_all() {
        debug_assert_eq!(cmd, Command::Restore);
        hw.apply(&id, cmd);
    }
    // Belt and braces: anything still held by the hardware layer.
    hw.restore_everything();
    *ctl = Controller::new();
}

#[cfg(test)]
mod tests {
    use fanctl_core::ipc::SensorInfo;

    use super::*;

    fn snap(ids: &[&str]) -> Snapshot {
        let sensors = ids.iter().map(|id| SensorInfo { id: id.to_string(), label: String::new(), celsius: Some(40.0) }).collect();
        Snapshot { sensors, ..Default::default() }
    }

    fn series(h: &History) -> BTreeMap<String, Vec<f32>> {
        let Reply::History { every_ms, series } = h.reply(1000) else { panic!() };
        assert_eq!(every_ms, HISTORY_EVERY_MS);
        series
    }

    #[test]
    fn keeps_one_value_per_period() {
        let mut h = History::new();
        let t0 = h.next;
        // Samples every second, a little jittery either way; the first is kept right away.
        for i in 0..10u64 {
            h.record(&snap(&["cpu.tctl"]), t0 + Duration::from_millis((i * 1000).saturating_sub(i % 2 * 3)));
        }
        assert_eq!(series(&h)["cpu.tctl"].len(), 5);
    }

    #[test]
    fn caps_length_and_drops_stale_series() {
        let mut h = History::new();
        let t0 = h.next;
        let every = Duration::from_millis(HISTORY_EVERY_MS);
        h.record(&snap(&["a", "b"]), t0);
        for i in 1..HISTORY_LEN as u32 + 10 {
            h.record(&snap(&["a"]), t0 + every * i);
        }
        let s = series(&h);
        assert_eq!(s["a"].len(), HISTORY_LEN);
        assert!(!s.contains_key("b"), "no value for a whole window");
    }

    #[test]
    fn slow_polling_reports_its_own_period() {
        let Reply::History { every_ms, .. } = History::new().reply(5000) else { panic!() };
        assert_eq!(every_ms, 5000);
    }
}
