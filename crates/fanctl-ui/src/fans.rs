//! Fan groups: the selected group's editor (curve, fixed speed or BIOS) and the save bar.
//! The list of groups lives in the home sidebar (home.rs).
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Rect, RichText, Sense, Ui};
use fanctl_core::config::{Config, FanConfig, FanMode};
use fanctl_core::ipc::Snapshot;

use crate::profiles::{self, auto_sources, english_name, fan_label, follows_text, kind_of, make_fan, Kind, Profile, PROFILES};
use crate::theme::{self, Th};
use crate::{curve, ipc};

pub fn group_ids(f: &FanConfig) -> Vec<String> {
    std::iter::once(f.id.clone()).chain(f.linked.iter().cloned()).collect()
}

/// Live state of a group: average RPM, applied duty (None = BIOS/driver), any override.
pub struct GroupState {
    pub rpm: Option<f32>,
    pub duty: Option<f32>,
    pub overridden: bool,
}

pub fn group_state(f: &FanConfig, snap: &Snapshot) -> GroupState {
    let ids = group_ids(f);
    let members: Vec<_> = snap.fans.iter().filter(|x| ids.contains(&x.id)).collect();
    let rpms: Vec<f32> = members.iter().filter_map(|m| m.rpm).collect();
    let duties: Vec<f32> = members.iter().filter_map(|m| m.duty).collect();
    GroupState {
        rpm: (!rpms.is_empty()).then(|| rpms.iter().sum::<f32>() / rpms.len() as f32),
        duty: duties.iter().copied().reduce(f32::max),
        overridden: members.iter().any(|m| m.overridden),
    }
}

pub fn hottest(sources: &[String], snap: &Snapshot) -> Option<f32> {
    sources.iter().filter_map(|id| snap.sensors.iter().find(|s| &s.id == id)?.celsius).reduce(f32::max)
}

pub fn gpu_present(snap: &Snapshot) -> bool {
    snap.sensors.iter().any(|s| s.id == "gpu0.core")
}

/// The app icon: accent when spinning, muted when stopped.
pub fn glyph(ui: &mut Ui, th: &Th, rpm: Option<f32>, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let spinning = rpm.is_some_and(|r| r > 50.0);
    theme::fan_icon(ui.painter(), rect.center(), size, if spinning { th.accent } else { th.muted });
}

/// Every curve follows the sensors that match what it cools, and the group names the old
/// Italian setup suggested become English. Returns the config unchanged if nothing applies.
pub fn normalize(mut cfg: Config, gpu_present: bool) -> Config {
    for f in &mut cfg.fans {
        if let Some(en) = english_name(&f.name) {
            f.name = en.to_owned();
        }
        let kind = kind_of(&group_ids(f), &f.name);
        if let FanMode::Curve { sources, .. } = &mut f.mode {
            *sources = auto_sources(kind, gpu_present);
        }
    }
    cfg
}

#[derive(Clone, Copy, PartialEq)]
pub enum MsgKind {
    Muted,
    Good,
    Bad,
}

/// The "Add fan" form: which outputs, a name, a starting preset.
#[derive(Default)]
pub struct NewFan {
    pub name: String,
    pub outputs: Vec<String>,
    pub profile: usize,
}

pub struct FansTab {
    pub cfg: Option<Config>,
    saved: Option<Config>,
    pub sel: usize,
    last_try: Option<Instant>,
    msg: (String, MsgKind),
    pub new_fan: NewFan,
}

impl FansTab {
    pub fn new() -> Self {
        Self { cfg: None, saved: None, sel: 0, last_try: None, msg: (String::new(), MsgKind::Muted), new_fan: NewFan { profile: 1, ..Default::default() } }
    }

    /// Outputs that no fan uses yet.
    pub fn free_outputs(&self, snap: &Snapshot) -> Vec<String> {
        let Some(cfg) = &self.cfg else { return Vec::new() };
        let used: Vec<String> = cfg.fans.iter().flat_map(group_ids).collect();
        snap.fans.iter().map(|f| f.id.clone()).filter(|id| !used.contains(id)).collect()
    }

    /// The "Add fan" form in a card. Returns the new fan's index once it's added.
    pub fn new_fan_panel(&mut self, ui: &mut Ui, th: &Th, snap: &Snapshot) -> Option<usize> {
        let free = self.free_outputs(snap);
        let gpu = gpu_present(snap);
        let full = ui.available_rect_before_wrap();
        let mut added = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
            theme::card(th).show(ui, |ui| {
                ui.set_min_size(full.size() - vec2(26.0, 26.0));
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(RichText::new("Add a fan").font(theme::semibold(18.0)));
                let nf = &mut self.new_fan;
                nf.outputs.retain(|id| free.contains(id));
                if free.is_empty() {
                    theme::muted(ui, th, "Every fan output is already in use.");
                    return;
                }

                ui.add_space(4.0);
                ui.label(RichText::new("Name").font(theme::semibold(14.0)));
                ui.add_sized([320.0, 30.0], egui::TextEdit::singleline(&mut nf.name).hint_text("e.g. Bottom fans").char_limit(40));

                ui.add_space(6.0);
                ui.label(RichText::new("Plugged into").font(theme::semibold(14.0)));
                theme::muted(ui, th, "Tick every output this fan, or group of fans, is connected to. Not sure? The guided setup in Settings spins each output so you can tell.");
                for id in &free {
                    let rpm = snap.fans.iter().find(|f| &f.id == id).and_then(|f| f.rpm);
                    let rpm = match rpm {
                        Some(r) if r > 50.0 => format!("{r:.0} rpm"),
                        Some(_) => "not spinning".into(),
                        None => "no speed reading".into(),
                    };
                    let mut on = nf.outputs.contains(id);
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, fan_label(id)).changed() {
                            if on {
                                nf.outputs.push(id.clone());
                            } else {
                                nf.outputs.retain(|x| x != id);
                            }
                        }
                        ui.label(RichText::new(rpm).color(th.muted).small());
                    });
                }

                ui.add_space(6.0);
                ui.label(RichText::new("Start from").font(theme::semibold(14.0)));
                let names: Vec<&str> = PROFILES.iter().map(|(_, n, _)| *n).collect();
                theme::segmented(ui, th, 360.0, &names, &mut nf.profile);

                ui.add_space(10.0);
                let ready = !nf.outputs.is_empty() && !nf.name.trim().is_empty();
                ui.horizontal(|ui| {
                    if theme::primary(ui, th, "Add fan", ready).clicked() {
                        // Keep the outputs in the order the hardware lists them.
                        let ids: Vec<String> = free.iter().filter(|id| nf.outputs.contains(id)).cloned().collect();
                        let name = nf.name.trim().to_owned();
                        let kind = kind_of(&ids, &name);
                        let mut f = make_fan(&ids, &name, kind, PROFILES[nf.profile.min(PROFILES.len() - 1)].0, gpu);
                        if let Some(cfg) = self.cfg.as_mut() {
                            if let Some(t) = shared_tuning(cfg, kind == Kind::Gpu) {
                                if kind != Kind::Pump {
                                    t.apply(&mut f);
                                }
                            }
                            cfg.fans.push(f);
                            added = Some(cfg.fans.len() - 1);
                        }
                        *nf = NewFan { profile: nf.profile, ..Default::default() };
                    }
                    if !ready {
                        ui.label(RichText::new("Give it a name and tick at least one output.").color(th.muted).small());
                    }
                });
                ui.add_space(4.0);
                theme::muted(ui, th, "It's added as an unsaved change: press Save on the next page to start controlling it.");
            });
        });
        ui.allocate_rect(full, Sense::hover());
        added
    }

    pub fn dirty(&self) -> bool {
        self.cfg != self.saved
    }

    /// (Re)loads the config from the service, at most every 2 s while it fails. Older configs
    /// are brought up to date (automatic sensors, English names) and saved back once.
    pub fn ensure_loaded(&mut self, gpu_present: bool) {
        if self.cfg.is_some() || self.last_try.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.last_try = Some(Instant::now());
        if let Ok(c) = ipc::get_config() {
            let n = normalize(c.clone(), gpu_present);
            if n != c {
                let _ = ipc::set_config(n.clone());
            }
            self.saved = Some(n.clone());
            self.cfg = Some(n);
        }
    }

    pub fn reload(&mut self) {
        self.cfg = None;
        self.saved = None;
        self.last_try = None;
    }

    /// The last saved config (what the service runs).
    pub fn saved(&self) -> Option<&Config> {
        self.saved.as_ref()
    }

    /// Saves straight away (import, reset), replacing any unsaved edits.
    pub fn save_now(&mut self, cfg: Config) -> Result<(), ipc::IpcError> {
        ipc::set_config(cfg.clone())?;
        self.saved = Some(cfg.clone());
        self.cfg = Some(cfg);
        Ok(())
    }

    /// Changes something app-wide (update rate, fallback…) in the saved config and saves it,
    /// applying the same change to the copy being edited so unsaved curve edits survive.
    pub fn apply_global(&mut self, change: impl Fn(&mut Config)) -> Result<(), ipc::IpcError> {
        let mut saved = self.saved.clone().ok_or(ipc::IpcError::NotRunning)?;
        change(&mut saved);
        ipc::set_config(saved.clone())?;
        self.saved = Some(saved);
        if let Some(c) = &mut self.cfg {
            change(c);
        }
        Ok(())
    }

    /// The selected group's editor in a card, with the save bar under it.
    pub fn panel(&mut self, ui: &mut Ui, th: &Th, snap: &Snapshot) {
        let full = ui.available_rect_before_wrap();
        let bar_h = 40.0;
        let body = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - bar_h));
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            theme::card(th).show(ui, |ui| {
                ui.set_min_size(body.size() - vec2(26.0, 26.0));
                self.editor(ui, th, snap);
            });
        });
        let bar = Rect::from_min_max(pos2(full.left(), body.bottom() + 8.0), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| self.save_bar(ui, th, gpu_present(snap)));
        ui.allocate_rect(full, Sense::hover());
    }

    fn editor(&mut self, ui: &mut Ui, th: &Th, snap: &Snapshot) {
        let Some(cfg) = self.cfg.as_mut() else { return };
        if cfg.fans.is_empty() {
            theme::muted(ui, th, "Add a fan on the left, or run the guided setup from Settings.");
            return;
        }
        self.sel = self.sel.min(cfg.fans.len() - 1);
        let gpu = gpu_present(snap);
        let shared = [shared_tuning(cfg, false), shared_tuning(cfg, true)];
        let fan = &mut cfg.fans[self.sel];
        let mut delete = false;

        // name + remove
        ui.horizontal(|ui| {
            let w = ui.available_width() - 90.0;
            ui.add_sized([w, 32.0], egui::TextEdit::singleline(&mut fan.name).font(theme::semibold(18.0)).frame(egui::Frame::NONE).char_limit(40));
            if ui.add_sized([80.0, 28.0], egui::Button::new(RichText::new("Remove").color(th.bad))).on_hover_text("Hand this fan back to the BIOS").clicked() {
                delete = true;
            }
        });

        // mode
        let ids = group_ids(fan);
        let kind = kind_of(&ids, &fan.name);
        // No BIOS choice here: removing the fan (or stopping fanctl) hands it back to the BIOS.
        let mut mode_i = match fan.mode {
            FanMode::Curve { .. } => 0,
            FanMode::Fixed { .. } => 1,
            FanMode::Bios => 2,
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mode").color(th.muted).small());
            if theme::segmented(ui, th, 220.0, &["Curve", "Fixed"], &mut mode_i) {
                fan.mode = match mode_i {
                    0 => {
                        let k = if kind == Kind::Pump { Kind::Case } else { kind };
                        let mut tpl = profiles::make_fan(&ids, &fan.name, k, Profile::Balanced, gpu);
                        if let Some(t) = shared[usize::from(k == Kind::Gpu)] {
                            t.apply(&mut tpl);
                        }
                        fan.min_duty = tpl.min_duty;
                        fan.start_duty = tpl.start_duty;
                        fan.allow_stop = tpl.allow_stop;
                        tpl.mode
                    }
                    _ => FanMode::Fixed { duty: 60.0 },
                };
            }
        });
        ui.add_space(4.0);

        let gs = group_state(fan, snap);
        match &mut fan.mode {
            FanMode::Curve { sources, curve: c, .. } => {
                // Sensors are automatic; the name decides the kind, so keep them in step while editing.
                let auto = auto_sources(kind, gpu);
                if *sources != auto {
                    *sources = auto;
                }
                let t = hottest(sources, snap);
                ui.horizontal(|ui| {
                    let now = t.map(|t| format!(" · now {}", theme::temp(t))).unwrap_or_default();
                    ui.label(RichText::new(format!("{}{now}", follows_text(kind, gpu))).color(th.muted).small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let pk = if kind == Kind::Pump { Kind::Cpu } else { kind };
                        for (p, name, _) in PROFILES.iter().rev() {
                            let preset = profiles::curve(pk, *p);
                            let on = *c == preset;
                            if theme::chip(ui, th, name, on).on_hover_text("Replace this curve with the preset").clicked() {
                                *c = preset;
                            }
                        }
                        ui.label(RichText::new("Presets").color(th.muted).small());
                    });
                });

                // curve
                let live = t.map(|t| (t, gs.duty.unwrap_or_else(|| curve::eval(&c.points, t))));
                let h = (ui.available_height() - 34.0).max(180.0);
                curve::editor(ui, th, egui::Id::new(("curve", self.sel)), &mut c.points, live, h);
                theme::muted(ui, th, "Drag points · double-click to add one · right-click to remove it · smoothing and minimum speed are in Settings → Fan control");
            }
            FanMode::Fixed { duty } => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:.0}%", duty)).font(theme::semibold(28.0)));
                });
                ui.spacing_mut().slider_width = ui.available_width() - 60.0;
                ui.add(egui::Slider::new(duty, 0.0..=100.0).step_by(1.0).show_value(false));
                if kind == Kind::Pump {
                    note(ui, th, "Keep AIO pumps at 100%: slowing them down reduces CPU cooling.", true);
                }
            }
            FanMode::Bios => {
                let text = if ids.iter().any(|i| i.starts_with("gpu")) {
                    "Right now the graphics card uses its own automatic curve. Pick Curve or Fixed to control it from here."
                } else {
                    "Right now this fan follows the BIOS curve (Smart Fan). Pick Curve or Fixed to control it from here."
                };
                note(ui, th, text, false);
            }
        }

        if delete {
            cfg.fans.remove(self.sel);
            self.sel = self.sel.saturating_sub(1);
        }
    }

    fn save_bar(&mut self, ui: &mut Ui, th: &Th, gpu: bool) {
        let dirty = self.dirty();
        ui.horizontal(|ui| {
            let (text, kind) = if dirty && self.msg.0.is_empty() { ("Unsaved changes".to_owned(), MsgKind::Muted) } else { self.msg.clone() };
            let color = match kind {
                MsgKind::Muted => th.muted,
                MsgKind::Good => th.good,
                MsgKind::Bad => th.bad,
            };
            ui.label(RichText::new(text).color(color).small());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::primary(ui, th, "Save", dirty).clicked() {
                    if let Some(c) = self.cfg.clone() {
                        let c = normalize(c, gpu);
                        match ipc::set_config(c.clone()) {
                            Ok(()) => {
                                self.saved = Some(c.clone());
                                self.cfg = Some(c);
                                self.msg = ("Saved ✓".into(), MsgKind::Good);
                            }
                            Err(e) => self.msg = (format!("Error: {e}"), MsgKind::Bad),
                        }
                    }
                }
                if ui.add_enabled(dirty, egui::Button::new("Discard changes")).clicked() {
                    self.cfg = self.saved.clone();
                    self.msg = (String::new(), MsgKind::Muted);
                }
            });
        });
        if dirty && self.msg.1 == MsgKind::Good {
            self.msg = (String::new(), MsgKind::Muted);
        }
    }
}

pub fn note(ui: &mut Ui, th: &Th, text: &str, warn: bool) {
    let fill = if warn { theme::rgb(0xEA580C).gamma_multiply(0.18) } else { th.accent.gamma_multiply(0.15) };
    egui::Frame::new().fill(fill).corner_radius(theme::rad()).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).color(th.text)).wrap());
    });
}

/// Every fan on the preset curve for its kind (the pump stays at 100%).
/// The fans' own tuning (smoothing, hysteresis, minimum speed, stopping) is kept: that lives
/// in Settings → Fan control, so a preset only changes the curves.
pub fn with_preset(cfg: &Config, profile: Profile, gpu_present: bool) -> Config {
    let shared = [shared_tuning(cfg, false), shared_tuning(cfg, true)];
    let mut c = cfg.clone();
    for f in &mut c.fans {
        let ids = group_ids(f);
        *f = make_fan(&ids, &f.name, kind_of(&ids, &f.name), profile, gpu_present);
    }
    for (gpu, t) in shared.iter().enumerate() {
        if let Some(t) = t {
            set_tuning(&mut c, gpu == 1, *t);
        }
    }
    normalize(c, gpu_present)
}

// ---------------------------------------------------------------- shared tuning
/// How the fans react, set once for all of them in Settings → Fan control. The motherboard
/// fans share one set; the graphics card has its own (it heats up much faster), of which
/// only "stop when cool" is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tuning {
    pub smoothing_s: f32,
    pub hysteresis_c: f32,
    pub min_duty: f32,
    pub allow_stop: bool,
}

impl Tuning {
    pub fn apply(&self, f: &mut FanConfig) {
        let gpu = is_gpu(f);
        if let FanMode::Curve { response, .. } = &mut f.mode {
            if !gpu {
                response.smoothing_s = self.smoothing_s;
                response.hysteresis_c = self.hysteresis_c;
            }
        }
        f.allow_stop = self.allow_stop;
        f.min_duty = self.min_duty;
        if gpu {
            f.start_duty = if self.allow_stop { 0.0 } else { 40.0 };
        }
    }
}

fn is_gpu(f: &FanConfig) -> bool {
    kind_of(&group_ids(f), &f.name) == Kind::Gpu
}

/// The tuning of the first curve fan of that class (motherboard or graphics card).
pub fn shared_tuning(cfg: &Config, gpu: bool) -> Option<Tuning> {
    cfg.fans.iter().filter(|f| is_gpu(f) == gpu && kind_of(&group_ids(f), &f.name) != Kind::Pump).find_map(|f| match &f.mode {
        FanMode::Curve { response, .. } => Some(Tuning {
            smoothing_s: response.smoothing_s,
            hysteresis_c: response.hysteresis_c,
            min_duty: f.min_duty,
            allow_stop: f.allow_stop,
        }),
        _ => None,
    })
}

/// Puts `t` on every curve fan of that class (pumps keep their own settings).
pub fn set_tuning(cfg: &mut Config, gpu: bool, t: Tuning) {
    for f in &mut cfg.fans {
        if is_gpu(f) == gpu && kind_of(&group_ids(f), &f.name) != Kind::Pump && matches!(f.mode, FanMode::Curve { .. }) {
            t.apply(f);
        }
    }
}
