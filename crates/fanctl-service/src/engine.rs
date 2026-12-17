//! The control loop: sample → decide → apply, plus request handling.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fanctl_core::config::{Config, FanConfig, FanMode};
use fanctl_core::controller::{Command, Controller};
use fanctl_core::ipc::{Reply, Request, Snapshot};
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

pub async fn run(mut rx: mpsc::UnboundedReceiver<Event>) {
    let path = config_path();
    let mut cfg = load_config(&path);
    let mut hw = Hardware::open();
    let mut ctl = Controller::new();
    let mut snap = Snapshot::default();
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
