//! First-run setup: install the service, identify each fan output, pick a profile.
use std::collections::HashMap;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use egui::{vec2, RichText, Ui};
use fanctl_core::config::{Config, Fallback, FanMode};
use fanctl_core::ipc::Snapshot;

use crate::fans::note;
use crate::profiles::{fan_label, kind_of, make_fan, sensor_label, Profile, PROFILES};
use crate::theme::{self, Th};
use crate::{ipc, sys};

const SUGGESTIONS: [&str; 6] = ["AIO radiator", "AIO pump", "Front fans", "Top fans", "Rear fan", "Bottom fans"];

#[derive(Clone)]
enum Step {
    Service,
    Identify { key: String, ids: Vec<String>, duty: f32, gpu: bool },
    Profile,
    Done,
}

pub enum Outcome {
    Continue,
    Close,
    Saved,
}

pub struct Wizard {
    steps: Vec<Step>,
    i: usize,
    names: HashMap<String, String>,
    profile: Profile,
    active: Option<Vec<String>>,
    baseline: HashMap<String, Option<f32>>,
    entered: Instant,
    installing: Option<JoinHandle<Result<(), String>>>,
    error: Option<String>,
    built: bool,
}

impl Wizard {
    pub fn new() -> Self {
        let mut names = HashMap::new();
        names.insert("mb.fan0".to_owned(), "AIO radiator".to_owned());
        names.insert("gpu".to_owned(), "Graphics card".to_owned());
        Self {
            steps: vec![Step::Service],
            i: 0,
            names,
            profile: Profile::Balanced,
            active: None,
            baseline: HashMap::new(),
            entered: Instant::now(),
            installing: None,
            error: None,
            built: false,
        }
    }

    fn build_steps(&mut self, snap: &Snapshot) {
        let mut steps = vec![Step::Service];
        for f in snap.fans.iter().filter(|f| f.id.starts_with("mb.")) {
            steps.push(Step::Identify { key: f.id.clone(), ids: vec![f.id.clone()], duty: 100.0, gpu: false });
        }
        let gpu: Vec<String> = snap.fans.iter().filter(|f| f.id.starts_with("gpu")).map(|f| f.id.clone()).collect();
        if !gpu.is_empty() {
            steps.push(Step::Identify { key: "gpu".into(), ids: gpu, duty: 70.0, gpu: true });
        }
        steps.push(Step::Profile);
        steps.push(Step::Done);
        self.steps = steps;
        self.built = true;
    }

    /// Hands any fan the wizard spun up back to its normal control.
    pub fn release(&mut self) {
        if let Some(ids) = self.active.take() {
            for id in ids {
                let _ = ipc::set_override(&id, None);
            }
        }
    }

    fn spin(&mut self, ids: &[String], duty: f32, snap: &Snapshot) {
        if self.active.as_deref() == Some(ids) {
            return;
        }
        self.release();
        self.baseline = ids.iter().map(|id| (id.clone(), snap.fans.iter().find(|f| &f.id == id).and_then(|f| f.rpm))).collect();
        for id in ids {
            let _ = ipc::set_override(id, Some(duty));
        }
        self.active = Some(ids.to_vec());
    }

    fn go(&mut self, delta: isize) {
        self.i = (self.i as isize + delta).clamp(0, self.steps.len() as isize - 1) as usize;
        self.entered = Instant::now();
        self.error = None;
        if !matches!(self.steps[self.i], Step::Identify { .. }) {
            self.release();
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, th: &Th, snap: Option<&Snapshot>) -> Outcome {
        let mut out = Outcome::Continue;
        let w = 600.0_f32.min(ui.available_width() - 40.0);
        ui.add_space(((ui.available_height() - 520.0) / 2.0).max(10.0));
        ui.vertical_centered(|ui| {
            ui.set_max_width(w);
            theme::card(th).inner_margin(26).show(ui, |ui| {
                ui.set_width(w - 52.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    self.progress(ui, th);
                    ui.add_space(6.0);
                    let step = self.steps[self.i].clone();
                    out = match step {
                        Step::Service => self.service(ui, th, snap),
                        Step::Identify { key, ids, duty, gpu } => match snap {
                            Some(s) => self.identify(ui, th, s, &key, &ids, duty, gpu),
                            None => {
                                ui.label("Waiting for the service…");
                                Outcome::Continue
                            }
                        },
                        Step::Profile => self.profile_step(ui, th),
                        Step::Done => self.done(ui, th, snap),
                    };
                });
            });
        });
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        out
    }

    fn progress(&self, ui: &mut Ui, th: &Th) {
        let n = self.steps.len().max(1);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), egui::Sense::hover());
        let w = (rect.width() - 6.0 * (n - 1) as f32) / n as f32;
        for k in 0..n {
            let r = egui::Rect::from_min_size(rect.min + vec2(k as f32 * (w + 6.0), 0.0), vec2(w, 4.0));
            ui.painter().rect_filled(r, crate::theme::rad(), if k <= self.i { th.accent } else { th.border });
        }
    }

    fn buttons(&mut self, ui: &mut Ui, th: &Th, back: bool, extra: Option<&str>, next: Option<(&str, bool)>) -> (bool, bool, bool) {
        let (mut b, mut e, mut n) = (false, false, false);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if back && ui.add(egui::Button::new("Back").frame(false)).clicked() {
                b = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((label, enabled)) = next {
                    n = theme::primary(ui, th, label, enabled).clicked();
                }
                if let Some(label) = extra {
                    e = ui.add_sized([0.0, 30.0], egui::Button::new(label)).clicked();
                }
            });
        });
        (b, e, n)
    }

    fn service(&mut self, ui: &mut Ui, th: &Th, snap: Option<&Snapshot>) -> Outcome {
        if let Some(s) = snap {
            if !self.built {
                self.build_steps(s);
            }
            self.go(1);
            return Outcome::Continue;
        }
        if let Some(h) = self.installing.take_if(|h| h.is_finished()) {
            if let Ok(Err(e)) = h.join() {
                self.error = Some(e);
            }
        }
        let installed = sys::service_installed();
        ui.label(RichText::new("Welcome to Fanctl").font(theme::semibold(22.0)));
        ui.add(egui::Label::new(RichText::new(
            "Fanctl uses a small Windows service to drive the fans, even when no window is open. \
             It is installed once and needs administrator permission.").color(th.muted)).wrap());
        note(ui, th, "If the service ever stops, the fans go back to the BIOS and graphics card settings on their own.", false);
        if let Some(e) = &self.error {
            note(ui, th, &format!("The service could not be installed: {e}"), true);
        }
        let busy = self.installing.is_some();
        if busy {
            ui.label(RichText::new("Confirm the Windows prompt…").color(th.muted));
        } else if installed {
            ui.label(RichText::new("The service is installed but not answering yet…").color(th.muted));
        }
        let label = if installed { "Try again" } else { "Install service" };
        let (_, later, go) = self.buttons(ui, th, false, Some("Later"), Some((label, !busy)));
        if later {
            return Outcome::Close;
        }
        if go {
            self.error = None;
            if installed {
                // Just wait for the next snapshot.
            } else {
                self.installing = Some(std::thread::spawn(|| sys::run_service_exe_elevated("install")));
            }
        }
        Outcome::Continue
    }

    #[allow(clippy::too_many_arguments)]
    fn identify(&mut self, ui: &mut Ui, th: &Th, snap: &Snapshot, key: &str, ids: &[String], duty: f32, gpu: bool) -> Outcome {
        self.spin(ids, duty, snap);
        let title = if gpu { "Graphics card fans".to_owned() } else { format!("{}: which fan is speeding up?", fan_label(&ids[0])) };
        ui.label(RichText::new(title).font(theme::semibold(20.0)));
        let sub = if gpu {
            "The graphics card fans are running at 70%. Give them your own curve, or leave them to NVIDIA's automatic control."
        } else {
            "This output is at 100%. Look and listen, then name the fan. Giving several outputs the same name joins them into one group."
        };
        ui.add(egui::Label::new(RichText::new(sub).color(th.muted)).wrap());

        // live rpm
        let rpms: Vec<f32> = ids.iter().filter_map(|id| snap.fans.iter().find(|f| &f.id == id)?.rpm).collect();
        let rpm = (!rpms.is_empty()).then(|| rpms.iter().sum::<f32>() / rpms.len() as f32);
        let before: Vec<f32> = ids.iter().filter_map(|id| self.baseline.get(id).copied().flatten()).collect();
        theme::card(th).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                crate::fans::glyph(ui, th, rpm, 40.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(rpm.map(|r| format!("{r:.0} rpm")).unwrap_or("no signal".into())).font(theme::semibold(24.0)));
                    if !before.is_empty() {
                        ui.label(RichText::new(format!("before: {:.0} rpm", before.iter().sum::<f32>() / before.len() as f32)).color(th.muted).small());
                    }
                });
            });
        });
        if !gpu && self.entered.elapsed() > Duration::from_secs(4) && rpm.is_none_or(|r| r < 50.0) {
            note(ui, th, "This output reports no speed: maybe nothing is plugged in, or the fan has no speed wire. If nothing speeds up, press Skip.", false);
        }

        // name
        let earlier: Vec<String> = {
            let mut v = Vec::new();
            for s in &self.steps[..self.i] {
                if let Step::Identify { key, .. } = s {
                    if let Some(n) = self.names.get(key).filter(|n| !n.trim().is_empty()) {
                        if !v.contains(n) {
                            v.push(n.clone());
                        }
                    }
                }
            }
            v
        };
        let name = self.names.entry(key.to_owned()).or_default();
        ui.add_sized([ui.available_width(), 32.0], egui::TextEdit::singleline(name).hint_text("e.g. Front fans").char_limit(40));
        ui.horizontal_wrapped(|ui| {
            let list: Vec<String> = if gpu {
                vec!["Graphics card".into()]
            } else {
                let mut l = earlier.clone();
                l.extend(SUGGESTIONS.iter().map(|s| s.to_string()).filter(|s| !earlier.contains(s)));
                l
            };
            for n in list {
                let same = earlier.contains(&n);
                let label = if same { format!("{n} (same group)") } else { n.clone() };
                let on = name.trim().eq_ignore_ascii_case(&n);
                let r = theme::chip(ui, th, &label, on);
                let r = if same { r.on_hover_text("Same name = same group: they share one curve") } else { r };
                if r.clicked() {
                    *name = n;
                }
            }
        });
        let n = name.to_lowercase();
        if n.contains("pomp") || n.contains("pump") {
            note(ui, th, "The pump will always be kept at 100%, to be safe.", true);
        }
        let ok = !name.trim().is_empty();
        let skip_label = if gpu { "Leave automatic" } else { "Skip (leave to BIOS)" };
        let (back, skip, next) = self.buttons(ui, th, true, Some(skip_label), Some(("Next", ok)));
        if skip {
            self.names.remove(key);
            self.go(1);
        } else if next {
            self.go(1);
        } else if back {
            self.go(-1);
        }
        Outcome::Continue
    }

    fn profile_step(&mut self, ui: &mut Ui, th: &Th) -> Outcome {
        ui.label(RichText::new("How should your PC sound?").font(theme::semibold(20.0)));
        ui.label(RichText::new("You can change every curve later, fan by fan.").color(th.muted));
        let w = (ui.available_width() - 16.0) / 3.0;
        ui.horizontal_top(|ui| {
            for (p, name, desc) in PROFILES {
                let on = self.profile == p;
                let stroke = if on { theme::st(2.0, th.accent) } else { theme::st(1.0, th.border) };
                let r = egui::Frame::new().fill(th.surface).stroke(stroke).corner_radius(crate::theme::rad()).inner_margin(12).show(ui, |ui| {
                    ui.set_width(w - 26.0);
                    ui.set_min_height(86.0);
                    ui.label(RichText::new(name).font(theme::semibold(15.0)));
                    ui.add(egui::Label::new(RichText::new(desc).color(th.muted).small()).wrap());
                });
                if ui.interact(r.response.rect, ui.id().with(("profile", name)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.profile = p;
                }
            }
        });
        let (back, _, next) = self.buttons(ui, th, true, None, Some(("Next", true)));
        if next {
            self.go(1);
        } else if back {
            self.go(-1);
        }
        Outcome::Continue
    }

    fn config(&self, snap: Option<&Snapshot>) -> Config {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for s in &self.steps {
            if let Step::Identify { key, ids, .. } = s {
                let Some(n) = self.names.get(key).map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()) else { continue };
                match groups.iter_mut().find(|(g, _)| g.eq_ignore_ascii_case(&n)) {
                    Some((_, v)) => v.extend(ids.iter().cloned()),
                    None => groups.push((n, ids.clone())),
                }
            }
        }
        let gpu_present = snap.is_some_and(|s| s.sensors.iter().any(|x| x.id == "gpu0.core"));
        Config {
            setup_complete: true,
            poll_interval_ms: 1000,
            on_sensor_loss: Fallback::Bios,
            fans: groups.iter().map(|(n, ids)| make_fan(ids, n, kind_of(ids, n), self.profile, gpu_present)).collect(),
        }
    }

    fn done(&mut self, ui: &mut Ui, th: &Th, snap: Option<&Snapshot>) -> Outcome {
        let c = self.config(snap);
        ui.label(RichText::new("All set").font(theme::semibold(22.0)));
        let profile = PROFILES.iter().find(|p| p.0 == self.profile).map(|p| p.1).unwrap_or_default();
        let text = if c.fans.is_empty() {
            "You didn't name any fan: they all stay with the BIOS and the graphics card.".to_owned()
        } else {
            format!("{profile} profile. Outputs you skipped stay with the BIOS.")
        };
        ui.label(RichText::new(text).color(th.muted));
        for f in &c.fans {
            theme::card(th).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&f.name).font(theme::semibold(14.0)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let n = 1 + f.linked.len();
                        let how = match &f.mode {
                            FanMode::Fixed { duty } => format!("fixed {duty:.0}%"),
                            FanMode::Curve { sources, .. } => format!("curve on {}", sources.iter().map(|s| sensor_label(s)).collect::<Vec<_>>().join(" / ")),
                            FanMode::Bios => "BIOS".into(),
                        };
                        let prefix = if n > 1 { format!("{n} outputs · ") } else { String::new() };
                        ui.label(RichText::new(format!("{prefix}{how}")).color(th.muted).small());
                    });
                });
            });
        }
        if let Some(e) = &self.error {
            note(ui, th, &format!("Could not save: {e}"), true);
        }
        let (back, _, save) = self.buttons(ui, th, true, None, Some(("Save and start", true)));
        if save {
            self.release();
            match ipc::set_config(c) {
                Ok(()) => return Outcome::Saved,
                Err(e) => self.error = Some(e.to_string()),
            }
        } else if back {
            self.go(-1);
        }
        Outcome::Continue
    }
}

impl Drop for Wizard {
    fn drop(&mut self) {
        self.release();
    }
}
