//! Fan groups: the selected group's editor (curve, fixed speed or BIOS) and the save bar.
//! The list of groups lives in the home sidebar (home.rs).
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Rect, RichText, Sense, Ui};
use fanctl_core::config::{Config, FanConfig, FanMode};
use fanctl_core::curve::Response;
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

pub struct FansTab {
    pub cfg: Option<Config>,
    saved: Option<Config>,
    pub sel: usize,
    last_try: Option<Instant>,
    msg: (String, MsgKind),
}

impl FansTab {
    pub fn new() -> Self {
        Self { cfg: None, saved: None, sel: 0, last_try: None, msg: (String::new(), MsgKind::Muted) }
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
        let used: Vec<String> = cfg.fans.iter().flat_map(group_ids).collect();
        let free: Vec<String> = snap.fans.iter().map(|f| f.id.clone()).filter(|id| !used.contains(id)).collect();
        let gpu = gpu_present(snap);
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

        // members
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Outputs").color(th.muted).small());
            let ids = group_ids(fan);
            let mut drop_id = None;
            for id in &ids {
                let label = if ids.len() > 1 { format!("{}  ×", fan_label(id)) } else { fan_label(id) };
                let r = theme::chip(ui, th, &label, true);
                if ids.len() > 1 && r.on_hover_text("Remove from the group").clicked() {
                    drop_id = Some(id.clone());
                }
            }
            if let Some(d) = drop_id {
                let rest: Vec<String> = ids.into_iter().filter(|x| *x != d).collect();
                fan.id = rest[0].clone();
                fan.linked = rest[1..].to_vec();
            }
            if !free.is_empty() {
                egui::ComboBox::from_id_salt("join").width(130.0).selected_text("+ add output…").show_ui(ui, |ui| {
                    for id in &free {
                        if ui.selectable_label(false, fan_label(id)).clicked() {
                            fan.linked.push(id.clone());
                        }
                    }
                });
            }
        });
        ui.add_space(2.0);

        // mode
        let ids = group_ids(fan);
        let kind = kind_of(&ids, &fan.name);
        let mut mode_i = match fan.mode {
            FanMode::Curve { .. } => 0,
            FanMode::Fixed { .. } => 1,
            FanMode::Bios => 2,
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mode").color(th.muted).small());
            if theme::segmented(ui, th, 330.0, &["Curve", "Fixed", "BIOS / auto"], &mut mode_i) {
                fan.mode = match mode_i {
                    0 => {
                        let k = if kind == Kind::Pump { Kind::Case } else { kind };
                        let tpl = profiles::make_fan(&ids, &fan.name, k, Profile::Balanced, gpu);
                        fan.min_duty = tpl.min_duty;
                        fan.start_duty = tpl.start_duty;
                        fan.allow_stop = tpl.allow_stop;
                        tpl.mode
                    }
                    1 => FanMode::Fixed { duty: 60.0 },
                    _ => FanMode::Bios,
                };
            }
        });
        ui.add_space(4.0);

        let gs = group_state(fan, snap);
        match &mut fan.mode {
            FanMode::Curve { sources, curve: c, response } => {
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
                            if theme::chip(ui, th, name, false).on_hover_text("Replace this curve with the preset").clicked() {
                                *c = profiles::curve(pk, *p);
                            }
                        }
                        ui.label(RichText::new("Presets").color(th.muted).small());
                    });
                });

                // curve
                let live = t.map(|t| (t, gs.duty.unwrap_or_else(|| curve::eval(&c.points, t))));
                let h = (ui.available_height() - 120.0).max(180.0);
                curve::editor(ui, th, egui::Id::new(("curve", self.sel)), &mut c.points, live, h);
                theme::muted(ui, th, "Drag points · double-click to add one · right-click to remove it");

                // tuning
                ui.add_space(2.0);
                tuning(ui, th, response, &mut fan.min_duty, &mut fan.allow_stop);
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
                    "The graphics card uses its own automatic curve (fans stop when it's cool)."
                } else {
                    "This fan follows the curve set in the BIOS (Smart Fan)."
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

fn tuning(ui: &mut Ui, th: &Th, r: &mut Response, min_duty: &mut f32, allow_stop: &mut bool) {
    let w = (ui.available_width() - 3.0 * 16.0) / 4.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        let slider = |ui: &mut Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64, unit: &str, tip: &str| {
            ui.vertical(|ui| {
                ui.set_width(w);
                ui.label(RichText::new(format!("{label}  {}{unit}", fmt_num(*v))).small().color(th.muted)).on_hover_text(tip);
                ui.spacing_mut().slider_width = w;
                ui.add(egui::Slider::new(v, range).step_by(step).show_value(false)).on_hover_text(tip);
            });
        };
        slider(ui, "Smoothing", &mut r.smoothing_s, 0.0..=30.0, 0.5, " s", "Averages the temperature over a few seconds, so short CPU spikes don't rev the fans.");
        slider(ui, "Hysteresis", &mut r.hysteresis_c, 0.0..=8.0, 0.5, "°", "Only slows down once the temperature has dropped by at least this much.");
        slider(ui, "Minimum speed", min_duty, 0.0..=60.0, 1.0, "%", "The fan never goes below this.");
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.label(RichText::new("Allow stopping").small().color(th.muted)).on_hover_text("Let a 0% point really stop the fan.");
            let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 26.0), Sense::click());
            if resp.clicked() {
                *allow_stop = !*allow_stop;
            }
            theme::toggle_switch(ui, th, resp.id, rect.center(), *allow_stop);
        });
    });
}

fn fmt_num(v: f32) -> String {
    if (v - v.round()).abs() < 0.01 { format!("{v:.0}") } else { format!("{v:.1}") }
}

pub fn note(ui: &mut Ui, th: &Th, text: &str, warn: bool) {
    let fill = if warn { theme::rgb(0xEA580C).gamma_multiply(0.18) } else { th.accent.gamma_multiply(0.15) };
    egui::Frame::new().fill(fill).corner_radius(theme::rad()).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).color(th.text)).wrap());
    });
}

/// Every fan on the preset curve for its kind (the pump stays at 100%).
pub fn with_preset(cfg: &Config, profile: Profile, gpu_present: bool) -> Config {
    let mut c = cfg.clone();
    for f in &mut c.fans {
        let ids = group_ids(f);
        *f = make_fan(&ids, &f.name, kind_of(&ids, &f.name), profile, gpu_present);
    }
    normalize(c, gpu_present)
}
