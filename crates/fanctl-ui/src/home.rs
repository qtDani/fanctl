// SPDX-License-Identifier: GPL-3.0-or-later
//! Home: fans and lighting on one page. The sidebar lists the fan groups, then the lights;
//! the right side shows whichever is selected (curve editor or color picker).
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, StrokeKind, Ui};
use fanctl_core::config::{FanConfig, FanMode};
use fanctl_core::ipc::Snapshot;

use crate::fans::{self, group_ids, group_state, FansTab};
use crate::rgb::RgbTab;
use crate::theme::{self, rgb, st, Th};

#[derive(Clone, Copy, PartialEq)]
pub enum Light {
    All,
    Fans,
    Gpu,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Sel {
    Fan(usize),
    NewFan,
    Light(Light),
}

pub struct Home {
    pub fans: FansTab,
    pub rgb: RgbTab,
    pub sel: Sel,
}

impl Home {
    pub fn new(rgb: RgbTab, lighting_first: bool) -> Self {
        let mut h = Self { fans: FansTab::new(), rgb, sel: Sel::Fan(0) };
        if lighting_first {
            h.show_lighting();
        }
        h
    }

    /// Selects the light(s) the picker was last used on.
    pub fn show_lighting(&mut self) {
        self.sel = Sel::Light(match (self.rgb.s.select_fans, self.rgb.s.select_gpu) {
            (true, false) => Light::Fans,
            (false, true) => Light::Gpu,
            _ => Light::All,
        });
    }

    pub fn ui(&mut self, ui: &mut Ui, th: &Th, snap: Option<&Snapshot>) {
        if let Some(s) = snap {
            self.fans.ensure_loaded(fans::gpu_present(s));
        }
        self.rgb.ensure_detect();
        let full = ui.available_rect_before_wrap();
        let left = Rect::from_min_size(full.min, vec2(250.0, full.height()));
        let right = Rect::from_min_max(pos2(left.right() + 14.0, full.top()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| self.sidebar(ui, th, snap));
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| match self.sel {
            Sel::Fan(i) => match snap {
                Some(s) if self.fans.cfg.is_some() => {
                    self.fans.sel = i;
                    self.fans.panel(ui, th, s);
                    self.sel = Sel::Fan(self.fans.sel);
                }
                Some(_) => {
                    ui.label(RichText::new("Loading…").color(th.muted));
                }
                None => service_down(ui, th),
            },
            Sel::NewFan => match snap {
                Some(s) if self.fans.cfg.is_some() => {
                    if let Some(i) = self.fans.new_fan_panel(ui, th, s) {
                        self.sel = Sel::Fan(i);
                    }
                }
                Some(_) => {
                    ui.label(RichText::new("Loading…").color(th.muted));
                }
                None => service_down(ui, th),
            },
            Sel::Light(l) => self.light_panel(ui, th, l, right),
        });
        ui.allocate_rect(full, Sense::hover());
    }

    // ---------------------------------------------------------------- sidebar
    fn sidebar(&mut self, ui: &mut Ui, th: &Th, snap: Option<&Snapshot>) {
        egui::ScrollArea::vertical().id_salt("home-sidebar").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            section(ui, th, "FANS");
            match (snap, &mut self.fans.cfg) {
                (Some(s), Some(cfg)) => {
                    for (i, f) in cfg.fans.iter().enumerate() {
                        let gs = group_state(f, s);
                        let sub = match (gs.rpm, gs.duty) {
                            (Some(r), Some(d)) => format!("{r:.0} rpm · {d:.0}%"),
                            (Some(r), None) => format!("{r:.0} rpm · {}", mode_word(f)),
                            _ => mode_word(f).to_owned(),
                        };
                        let spinning = gs.rpm.is_some_and(|r| r > 50.0);
                        let tint = if spinning { th.accent } else { th.muted };
                        let r = row(ui, th, self.sel == Sel::Fan(i), &f.name, &sub, |p, c| theme::fan_icon(p, c, 20.0, tint));
                        if r.clicked() {
                            self.sel = Sel::Fan(i);
                        }
                    }
                    if cfg.fans.is_empty() {
                        theme::muted(ui, th, "No fans set up yet.");
                    }
                    ui.add_space(6.0);
                    let free = s.fans.iter().filter(|o| !cfg.fans.iter().flat_map(group_ids).any(|id| id == o.id)).count();
                    if free > 0 {
                        let sub = if free == 1 { "1 free output".to_owned() } else { format!("{free} free outputs") };
                        let accent = th.accent;
                        let r = row(ui, th, self.sel == Sel::NewFan, "Add fan", &sub, |p, c| {
                            p.text(c, Align2::CENTER_CENTER, "+", FontId::proportional(22.0), accent);
                        });
                        if r.clicked() {
                            self.sel = Sel::NewFan;
                        }
                    }
                }
                (Some(_), None) => {
                    theme::muted(ui, th, "Loading…");
                }
                (None, _) => {
                    let r = row(ui, th, matches!(self.sel, Sel::Fan(_)), "Fan control is off", "The service isn't running", |p, c| theme::fan_icon(p, c, 20.0, th.bad));
                    if r.clicked() {
                        self.sel = Sel::Fan(0);
                    }
                }
            }

            ui.add_space(14.0);
            section(ui, th, "LIGHTING");
            let (fans_found, gpu_found) = self.rgb.found();
            let s = &self.rgb.s;
            let status = |found: Option<bool>, color: i32| match found {
                None => "Checking…".to_owned(),
                Some(false) => "Not found".to_owned(),
                Some(true) if color < 0 => "Not set".to_owned(),
                Some(true) => format!("#{color:06X}"),
            };
            let all_sub = match (fans_found, gpu_found) {
                (Some(false), Some(false)) => "No lights found".to_owned(),
                _ if s.fans_rgb >= 0 && s.fans_rgb == s.gpu_rgb => format!("#{:06X}", s.fans_rgb),
                _ => "Change everything at once".to_owned(),
            };
            let rows = [
                (Light::All, "All lights", all_sub, vec![s.fans_rgb, s.gpu_rgb]),
                (Light::Fans, "Fans & motherboard", status(fans_found, s.fans_rgb), vec![s.fans_rgb]),
                (Light::Gpu, "Graphics card", status(gpu_found, s.gpu_rgb), vec![s.gpu_rgb]),
            ];
            let mut picked = None;
            for (l, name, sub, colors) in rows {
                let border = th.border;
                let r = row(ui, th, self.sel == Sel::Light(l), name, &sub, |p, c| color_dots(p, c, &colors, border));
                if r.clicked() {
                    picked = Some(l);
                }
            }
            if let Some(l) = picked {
                self.sel = Sel::Light(l);
                let (f, g) = self.rgb.found();
                let (fans, gpu) = match l {
                    Light::All => (f != Some(false), g != Some(false)),
                    Light::Fans => (true, false),
                    Light::Gpu => (false, true),
                };
                self.rgb.select(fans, gpu);
            }
        });
    }

    fn light_panel(&mut self, ui: &mut Ui, th: &Th, l: Light, area: Rect) {
        let (title, sub) = match l {
            Light::All => ("All lights", "Every light changes to the color you pick."),
            Light::Fans => ("Fans & motherboard", "ARGB fans and the motherboard's own lights."),
            Light::Gpu => ("Graphics card", "The lights on the graphics card."),
        };
        theme::card(th).show(ui, |ui| {
            ui.set_min_size(area.size() - vec2(26.0, 26.0));
            ui.label(RichText::new(title).font(theme::semibold(18.0)));
            ui.label(RichText::new(sub).color(th.muted).small());
            ui.add_space(8.0);
            self.rgb.panel(ui);
        });
    }
}

fn mode_word(f: &FanConfig) -> &'static str {
    match f.mode {
        FanMode::Curve { .. } => "curve",
        FanMode::Fixed { .. } => "fixed",
        FanMode::Bios => "BIOS",
    }
}

fn section(ui: &mut Ui, th: &Th, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).font(theme::semibold(11.5)).color(th.muted));
    ui.add_space(2.0);
}

/// A sidebar row: icon, title, subtitle; accent bar when selected.
fn row(ui: &mut Ui, th: &Th, selected: bool, title: &str, sub: &str, icon: impl FnOnce(&egui::Painter, egui::Pos2)) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect(rect, theme::rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
        p.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 12.0), vec2(3.0, rect.height() - 24.0)), theme::rad(), th.accent);
    } else if resp.hovered() {
        p.rect_filled(rect, theme::rad(), th.field.gamma_multiply(0.6));
    }
    icon(p, pos2(rect.left() + 24.0, rect.center().y));
    p.text(pos2(rect.left() + 46.0, rect.top() + 16.0), Align2::LEFT_CENTER, title, theme::semibold(14.0), th.text);
    p.text(pos2(rect.left() + 46.0, rect.top() + 35.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), th.muted);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One or two overlapping color dots (a dashed ring when a light has no color yet).
fn color_dots(p: &egui::Painter, c: egui::Pos2, colors: &[i32], border: Color32) {
    let n = colors.len().max(1) as f32;
    let start = c.x - (n - 1.0) * 4.5;
    for (i, &col) in colors.iter().enumerate() {
        let at = pos2(start + i as f32 * 9.0, c.y);
        if col >= 0 {
            p.circle(at, 8.0, rgb(col as u32), st(1.0, border));
        } else {
            p.circle_stroke(at, 7.5, st(1.0, border));
        }
    }
}

fn service_down(ui: &mut Ui, th: &Th) {
    theme::card(th).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Fan control is paused").font(theme::semibold(18.0)));
        ui.add(egui::Label::new(
            RichText::new("The Fanctl service isn't running, so the fans follow the BIOS and the graphics card's own curve. Install or start it in Settings → Service.").color(th.muted),
        ).wrap());
    });
}
