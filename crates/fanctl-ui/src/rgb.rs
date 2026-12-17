// SPDX-License-Identifier: GPL-3.0-or-later
//! Lighting panel, ported from Duce's color tab: color square + hue bar,
//! swatches, RGB/HSV fields, brightness and themes. A color is applied to the selected
//! controllers shortly after it stops changing.
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, FontId, Rect, Sense, StrokeKind, Ui};
use fanctl_rgb::{board, gpu, hw, log::log};

use crate::settings::{self, dim, RgbTheme, Settings, MAX_CUSTOM_THEMES};
use crate::theme::{accent_button, draw_knob, rgb, st, swatch, Th};

const DEBOUNCE: Duration = Duration::from_millis(250);
const HUE_H: f32 = 16.0;
const HEX_ROW_H: f32 = 32.0;
const RIGHT_W: f32 = 300.0;
const SWATCHES: [u32; 8] = [0x000000, 0xFF0000, 0xFFFF00, 0x00FF00, 0x00FFFF, 0x0000FF, 0xFF00FF, 0xFFFFFF];

fn built_in_themes() -> [RgbTheme; 6] {
    let t = |name: &str, fans, gpu| RgbTheme { name: name.into(), fans, gpu };
    [
        t("Ember", 0xFF2D00, 0xFF8A00),
        t("Ocean", 0x0066FF, 0x00D5FF),
        t("Aurora", 0x00FF88, 0x8B00FF),
        t("Synthwave", 0xFF00C8, 0x00E5FF),
        t("Ice", 0xFFFFFF, 0x88CCFF),
        t("Lights off", 0x000000, 0x000000),
    ]
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    to(r) << 16 | to(g) << 8 | to(b)
}

/// Keeps the previous hue for grays, so the picker's marker doesn't jump.
fn rgb_to_hsv(c: u32, hue: f32) -> (f32, f32, f32) {
    let r = (c >> 16 & 255) as f32 / 255.0;
    let g = (c >> 8 & 255) as f32 / 255.0;
    let b = (c & 255) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let mut h = hue;
    if d > 0.0 {
        h = if max == r { 60.0 * (((g - b) / d) % 6.0) } else if max == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
        if h < 0.0 {
            h += 360.0;
        }
    }
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Muted,
    Good,
    Bad,
}

struct Outcome {
    fans: i32,
    gpu: i32,
    level: i32,
    fans_ok: bool,
    gpu_ok: bool,
    errors: String,
}

pub struct RgbTab {
    pub s: Settings,
    pub th: Th,
    fans_found: Option<bool>,
    gpu_found: Option<bool>,
    detect: Option<JoinHandle<(bool, bool)>>,
    gpu_recheck: Option<JoinHandle<bool>>,
    gpu_recheck_at: Option<Instant>,
    gpu_rechecks: u32,
    current: u32,
    h: f32,
    sat: f32,
    val: f32,
    hex_text: String,
    want_fans: i32,
    want_gpu: i32,
    sent_fans: i32,
    sent_gpu: i32,
    dirty_at: Option<Instant>,
    worker: Option<JoinHandle<Outcome>>,
    status: (String, Kind),
    theme_name: String,
    saving_theme: bool,
    saving_focus: bool,
    sv_tex: Option<(f32, egui::TextureHandle)>,
    hue_tex: Option<egui::TextureHandle>,
}

impl RgbTab {
    pub fn new(s: Settings, th: Th) -> Self {
        let start = if s.select_fans && s.fans_rgb >= 0 { s.fans_rgb }
            else if s.select_gpu && s.gpu_rgb >= 0 { s.gpu_rgb }
            else if s.fans_rgb >= 0 { s.fans_rgb }
            else if s.gpu_rgb >= 0 { s.gpu_rgb }
            else { 0xFF0000 };
        let mut t = RgbTab {
            sent_fans: dim(s.fans_rgb, s.brightness),
            sent_gpu: dim(s.gpu_rgb, s.brightness),
            s,
            th,
            fans_found: None,
            gpu_found: None,
            detect: None,
            gpu_recheck: None,
            gpu_recheck_at: None,
            gpu_rechecks: 0,
            current: 0,
            h: 0.0,
            sat: 0.0,
            val: 0.0,
            hex_text: String::new(),
            want_fans: -1,
            want_gpu: -1,
            dirty_at: None,
            worker: None,
            status: (String::new(), Kind::Muted),
            theme_name: String::new(),
            saving_theme: false,
            saving_focus: false,
            sv_tex: None,
            hue_tex: None,
        };
        t.load_color(start as u32);
        t
    }

    /// Asks each controller to identify itself (once, in the background).
    pub fn ensure_detect(&mut self) {
        if self.fans_found.is_none() && self.detect.is_none() {
            self.detect = Some(std::thread::spawn(|| {
                let probe = |r: Result<String, String>| r.map_err(|e| log(&format!("Not available: {e}"))).is_ok();
                (probe(hw::identify("Fans", board::identify)), probe(hw::identify("GPU", gpu::identify)))
            }));
        }
    }

    fn set_status(&mut self, text: impl Into<String>, kind: Kind) {
        self.status = (text.into(), kind);
    }

    pub fn save(&self) {
        settings::save(&self.s);
    }

    fn load_color(&mut self, c: u32) {
        self.current = c;
        let (h, s, v) = rgb_to_hsv(c, self.h);
        (self.h, self.sat, self.val) = (h, s, v);
        self.hex_text = format!("{c:06X}");
    }

    fn from_rgb(&mut self, c: u32) {
        self.load_color(c);
        self.color_changed();
    }

    fn from_hsv(&mut self) {
        self.current = hsv_to_rgb(self.h, self.sat, self.val);
        self.hex_text = format!("{:06X}", self.current);
        self.color_changed();
    }

    fn color_changed(&mut self) {
        if !self.fans_on() && !self.gpu_on() {
            self.set_status("Pick a light on the left to change it.", Kind::Muted);
        }
        if self.fans_on() {
            self.want_fans = self.current as i32;
        }
        if self.gpu_on() {
            self.want_gpu = self.current as i32;
        }
        self.dirty_at = Some(Instant::now());
    }

    fn fans_on(&self) -> bool {
        self.s.select_fans && self.fans_found != Some(false)
    }
    fn gpu_on(&self) -> bool {
        self.s.select_gpu && self.gpu_found != Some(false)
    }

    fn selection_changed(&mut self) {
        self.save();
        if self.dirty_at.take().is_some() {
            self.start_apply();
        }
        let only = if self.fans_on() && !self.gpu_on() { self.s.fans_rgb }
            else if self.gpu_on() && !self.fans_on() { self.s.gpu_rgb }
            else { -1 };
        if only >= 0 {
            self.load_color(only as u32);
        }
        if !self.fans_on() && !self.gpu_on() {
            self.set_status("Pick a light on the left to change it.", Kind::Muted);
        } else if self.fans_on() && self.gpu_on() && self.s.fans_rgb != self.s.gpu_rgb {
            self.set_status("They have different colors. Pick one to make them match.", Kind::Muted);
        } else {
            self.set_status("", Kind::Muted);
        }
    }

    fn take_wanted(&mut self) -> (i32, i32) {
        let level = self.s.brightness;
        let pick = |want: i32, found: Option<bool>, saved: i32, sent: i32| {
            if found == Some(true) && want >= 0 && (want != saved || dim(want, level) != sent) { want } else { -1 }
        };
        let fans = pick(self.want_fans, self.fans_found, self.s.fans_rgb, self.sent_fans);
        let gpu = pick(self.want_gpu, self.gpu_found, self.s.gpu_rgb, self.sent_gpu);
        self.want_fans = -1;
        self.want_gpu = -1;
        (fans, gpu)
    }

    fn start_apply(&mut self) {
        if self.worker.is_some() || self.detect.is_some() {
            self.dirty_at = Some(Instant::now());
            return;
        }
        let (fans, gpu) = self.take_wanted();
        if fans < 0 && gpu < 0 {
            return;
        }
        self.set_status("Applying…", Kind::Muted);
        let level = self.s.brightness;
        self.worker = Some(std::thread::spawn(move || apply_now(fans, gpu, level)));
    }

    fn finish(&mut self, o: Outcome) {
        if o.fans_ok {
            self.s.fans_rgb = o.fans;
            self.sent_fans = dim(o.fans, o.level);
        }
        if o.gpu_ok {
            self.s.gpu_rgb = o.gpu;
            self.sent_gpu = dim(o.gpu, o.level);
        }
        self.save();
        if !o.errors.is_empty() {
            self.set_status(o.errors.trim_end().to_string(), Kind::Bad);
            return;
        }
        let at = if o.level < 100 { format!(" at {}%.", o.level) } else { ".".into() };
        let msg = match (o.fans >= 0, o.gpu >= 0) {
            (true, true) if o.fans != o.gpu => format!("#{:06X} on the fans and #{:06X} on the graphics card{at}", o.fans, o.gpu),
            (true, true) => format!("#{:06X} on the fans and graphics card{at}", o.fans),
            (true, false) => format!("#{:06X} on the fans{at}", o.fans),
            _ => format!("#{:06X} on the graphics card{at}", o.gpu),
        };
        self.set_status(msg, Kind::Good);
    }

    /// Background work: detection, GPU re-checks, applying. Call every frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.detect.as_ref().is_some_and(|d| d.is_finished()) {
            let (fans, gpu) = self.detect.take().unwrap().join().unwrap_or((false, false));
            self.fans_found = Some(fans);
            self.gpu_found = Some(gpu);
            if !fans && !gpu {
                self.set_status("No supported RGB controller found on this PC.", Kind::Bad);
            }
            if !gpu {
                self.gpu_recheck_at = Some(Instant::now() + Duration::from_secs(2));
            }
        }
        if self.gpu_recheck_at.is_some_and(|t| Instant::now() >= t) && self.gpu_recheck.is_none() {
            self.gpu_recheck_at = None;
            self.gpu_rechecks += 1;
            self.gpu_recheck = Some(std::thread::spawn(|| hw::identify_once(gpu::identify).is_ok()));
        }
        if self.gpu_recheck.as_ref().is_some_and(|r| r.is_finished()) {
            if self.gpu_recheck.take().unwrap().join().unwrap_or(false) {
                log("GPU found on a later check");
                self.gpu_found = Some(true);
                if self.s.gpu_rgb >= 0 && self.want_gpu < 0 {
                    self.want_gpu = self.s.gpu_rgb;
                    self.dirty_at = Some(Instant::now());
                }
            } else if self.gpu_rechecks < 30 {
                self.gpu_recheck_at = Some(Instant::now() + Duration::from_secs(2));
            }
        }
        if self.worker.as_ref().is_some_and(|w| w.is_finished()) {
            if let Ok(o) = self.worker.take().unwrap().join() {
                self.finish(o);
            }
            if (self.want_fans >= 0 || self.want_gpu >= 0) && self.dirty_at.is_none() {
                self.start_apply();
            }
        }
        if self.dirty_at.is_some_and(|t| t.elapsed() >= DEBOUNCE) {
            self.dirty_at = None;
            self.save();
            self.start_apply();
        }
        if self.dirty_at.is_some() || self.worker.is_some() || self.detect.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if self.gpu_recheck.is_some() || self.gpu_recheck_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Finishes anything pending, so the last color picked is the one that sticks.
    pub fn on_exit(&mut self) {
        if let Some(w) = self.worker.take() {
            if let Ok(o) = w.join() {
                self.finish(o);
            }
        }
        if let Some(d) = self.detect.take() {
            let (fans, gpu) = d.join().unwrap_or((false, false));
            self.fans_found = Some(fans);
            self.gpu_found = Some(gpu);
        }
        let (fans, gpu) = self.take_wanted();
        if fans >= 0 || gpu >= 0 {
            let o = apply_now(fans, gpu, self.s.brightness);
            self.finish(o);
        }
        self.save();
    }

    fn brightness_changed(&mut self) {
        if self.want_fans < 0 && self.s.fans_rgb >= 0 {
            self.want_fans = self.s.fans_rgb;
        }
        if self.want_gpu < 0 && self.s.gpu_rgb >= 0 {
            self.want_gpu = self.s.gpu_rgb;
        }
        self.dirty_at = Some(Instant::now());
    }

    fn apply_rgb_theme(&mut self, t: &RgbTheme) {
        self.want_fans = t.fans as i32;
        self.want_gpu = t.gpu as i32;
        self.load_color(if self.s.select_fans || !self.s.select_gpu { t.fans } else { t.gpu });
        self.dirty_at = Some(Instant::now());
    }

    fn save_rgb_theme(&mut self) {
        let name = self.theme_name.trim().to_string();
        let taken = built_in_themes().iter().chain(self.s.custom_themes.iter()).any(|t| t.name.eq_ignore_ascii_case(&name));
        if name.is_empty() {
            self.set_status("Type a name for the theme first.", Kind::Bad);
        } else if name.contains('|') || name.contains('=') {
            self.set_status("Names can't contain | or =.", Kind::Bad);
        } else if taken {
            self.set_status(format!("There is already a theme called {name}."), Kind::Bad);
        } else if self.s.custom_themes.len() >= MAX_CUSTOM_THEMES {
            self.set_status(format!("You can save up to {MAX_CUSTOM_THEMES} themes. Delete one first."), Kind::Bad);
        } else {
            let pick = |c: i32, fallback: u32| if c >= 0 { c as u32 } else { fallback };
            let theme = RgbTheme { name: name.clone(), fans: pick(self.s.fans_rgb, self.current), gpu: pick(self.s.gpu_rgb, self.current) };
            self.s.custom_themes.push(theme);
            self.save();
            self.theme_name.clear();
            self.set_status(format!("Saved {name}."), Kind::Good);
        }
    }

    // ---------------------------------------------------------------- layout
    /// Whether each light was found: (fan lights, GPU light); None while still checking.
    pub fn found(&self) -> (Option<bool>, Option<bool>) {
        (self.fans_found, self.gpu_found)
    }

    /// Chooses which lights the picker changes (from the sidebar).
    pub fn select(&mut self, fans: bool, gpu: bool) {
        if self.s.select_fans != fans || self.s.select_gpu != gpu {
            self.s.select_fans = fans;
            self.s.select_gpu = gpu;
            self.selection_changed();
        }
    }

    /// The color editor for the selected lights: picker on the left, controls on the right.
    pub fn panel(&mut self, ui: &mut Ui) {
        self.ensure_detect();
        let area = ui.available_rect_before_wrap();
        let picker_h = (area.height() - 10.0).clamp(240.0, 520.0);
        let right_w = RIGHT_W.min(area.width() * 0.5);
        let left_w = (area.width() - right_w - 24.0).max(200.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(vec2(left_w, picker_h), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(left_w);
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                let square = (picker_h - HUE_H - HEX_ROW_H - 16.0).max(80.0);
                if self.color_picker(ui, square) {
                    self.from_hsv();
                }
                self.hex_row(ui);
            });
            ui.add_space(24.0);
            ui.allocate_ui_with_layout(vec2(right_w, picker_h), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(right_w);
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                self.color_controls(ui);
            });
        });
    }

    fn color_controls(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let size = (w - 4.0 * 7.0) / 8.0;
            for c in SWATCHES {
                if swatch(ui, &self.th, size, c, c == self.current).clicked() {
                    self.from_rgb(c);
                }
            }
        });

        let field_w = (w - 16.0) / 3.0;
        let mut c = [(self.current >> 16 & 255) as i32, (self.current >> 8 & 255) as i32, (self.current & 255) as i32];
        let mut rgb_changed = false;
        ui.horizontal(|ui| {
            for (v, p) in c.iter_mut().zip(["R  ", "G  ", "B  "]) {
                rgb_changed |= ui.add_sized([field_w, 28.0], egui::DragValue::new(v).range(0..=255).prefix(p)).changed();
            }
        });
        if rgb_changed {
            self.from_rgb((c[0] << 16 | c[1] << 8 | c[2]) as u32);
        }
        let mut hsv = [(self.h.round() as i32).min(359), (self.sat * 100.0).round() as i32, (self.val * 100.0).round() as i32];
        let mut hsv_changed = false;
        ui.horizontal(|ui| {
            hsv_changed |= ui.add_sized([field_w, 28.0], egui::DragValue::new(&mut hsv[0]).range(0..=359).prefix("H  ").suffix("°")).changed();
            hsv_changed |= ui.add_sized([field_w, 28.0], egui::DragValue::new(&mut hsv[1]).range(0..=100).prefix("S  ").suffix("%")).changed();
            hsv_changed |= ui.add_sized([field_w, 28.0], egui::DragValue::new(&mut hsv[2]).range(0..=100).prefix("V  ").suffix("%")).changed();
        });
        if hsv_changed {
            (self.h, self.sat, self.val) = (hsv[0] as f32, hsv[1] as f32 / 100.0, hsv[2] as f32 / 100.0);
            self.from_hsv();
        }

        ui.horizontal(|ui| {
            ui.label("Brightness");
            ui.spacing_mut().slider_width = w - 140.0;
            if ui.add(egui::Slider::new(&mut self.s.brightness, 0..=100).step_by(1.0).suffix("%")).changed() {
                self.brightness_changed();
            }
        });

        self.theme_controls(ui, w);
        let color = match self.status.1 {
            Kind::Muted => self.th.muted,
            Kind::Good => self.th.good,
            Kind::Bad => self.th.bad,
        };
        ui.add(egui::Label::new(egui::RichText::new(&self.status.0).color(color).small()).wrap());
    }

    fn theme_controls(&mut self, ui: &mut Ui, w: f32) {
        ui.add_space(2.0);
        ui.label(egui::RichText::new("Light theme").color(self.th.muted).small());
        let dd_w = w - 84.0;
        if self.saving_theme {
            ui.horizontal(|ui| {
                let edit = ui.add_sized([dd_w, 28.0], egui::TextEdit::singleline(&mut self.theme_name).hint_text("Name").char_limit(24));
                if self.saving_focus {
                    edit.request_focus();
                    self.saving_focus = false;
                }
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if accent_button(ui, &self.th, "Save", 76.0).clicked() || enter {
                    self.save_rgb_theme();
                    if self.theme_name.is_empty() {
                        self.saving_theme = false;
                    }
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.saving_theme = false;
                    self.theme_name.clear();
                }
            });
            return;
        }

        let mut themes: Vec<(RgbTheme, bool)> = built_in_themes().into_iter().map(|t| (t, false)).collect();
        themes.extend(self.s.custom_themes.iter().cloned().map(|t| (t, true)));
        let active = themes.iter().position(|(t, _)| self.s.fans_rgb == t.fans as i32 && self.s.gpu_rgb == t.gpu as i32);
        let (mut apply, mut delete) = (None, None);
        let th = self.th;
        ui.horizontal(|ui| {
            let combo = egui::ComboBox::from_id_salt("rgb_theme").width(dd_w).selected_text("").show_ui(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, (t, custom)) in themes.iter().enumerate() {
                    match theme_row(ui, &th, t, *custom, active == Some(i)) {
                        RowClick::Apply => apply = Some(t.clone()),
                        RowClick::Delete => delete = Some(t.name.clone()),
                        RowClick::None => {}
                    }
                }
            });
            let rect = combo.response.rect;
            let p = ui.painter();
            match active {
                Some(i) => {
                    let t = &themes[i].0;
                    draw_theme_dots(p, pos2(rect.left() + 16.0, rect.center().y), t.fans, t.gpu, th.border);
                    p.text(pos2(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, &t.name, FontId::proportional(14.0), th.text);
                }
                None => {
                    p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, "Custom", FontId::proportional(14.0), th.muted);
                }
            }
            if ui.add_sized([76.0, rect.height()], egui::Button::new("Save…")).on_hover_text("Save the current colors as a theme").clicked() {
                self.saving_theme = true;
                self.saving_focus = true;
            }
        });
        if let Some(t) = apply {
            self.apply_rgb_theme(&t);
        }
        if let Some(name) = delete {
            self.s.custom_themes.retain(|t| t.name != name);
            self.save();
            self.set_status(format!("Deleted {name}."), Kind::Muted);
        }
    }

    fn color_picker(&mut self, ui: &mut Ui, square_h: f32) -> bool {
        self.ensure_picker_textures(ui.ctx());
        let w = ui.available_width();
        let mut changed = false;
        let (sq, sq_resp) = ui.allocate_exact_size(vec2(w, square_h), Sense::click_and_drag());
        if sq_resp.dragged() || sq_resp.clicked() {
            if let Some(p) = sq_resp.interact_pointer_pos() {
                let snap = |f: f32| if f < 0.01 { 0.0 } else if f > 0.99 { 1.0 } else { f };
                let s = snap(((p.x - sq.left()) / sq.width()).clamp(0.0, 1.0));
                let v = 1.0 - snap(((p.y - sq.top()) / sq.height()).clamp(0.0, 1.0));
                if s != self.sat || v != self.val {
                    (self.sat, self.val) = (s, v);
                    changed = true;
                }
            }
        }
        if let Some((_, tex)) = &self.sv_tex {
            egui::Image::from_texture(egui::load::SizedTexture::from_handle(tex)).corner_radius(crate::theme::rad()).paint_at(ui, sq);
        }
        ui.painter().rect_stroke(sq, crate::theme::rad(), st(1.0, self.th.border), StrokeKind::Inside);
        let knob = pos2(sq.left() + self.sat * sq.width(), sq.top() + (1.0 - self.val) * sq.height());
        draw_knob(ui.painter(), knob, rgb(hsv_to_rgb(self.h, self.sat, self.val)));

        let (row, bar_resp) = ui.allocate_exact_size(vec2(w, HUE_H), Sense::click_and_drag());
        let bar = row.shrink2(vec2(10.0, 0.0));
        if bar_resp.dragged() || bar_resp.clicked() {
            if let Some(p) = bar_resp.interact_pointer_pos() {
                let h = ((p.x - bar.left()) / bar.width()).clamp(0.0, 0.9999) * 360.0;
                if h != self.h {
                    self.h = h;
                    changed = true;
                }
            }
        }
        if let Some(tex) = &self.hue_tex {
            egui::Image::from_texture(egui::load::SizedTexture::from_handle(tex)).corner_radius(crate::theme::rad()).paint_at(ui, bar);
        }
        let hue_knob = pos2(bar.left() + self.h / 360.0 * bar.width(), bar.center().y);
        draw_knob(ui.painter(), hue_knob, rgb(hsv_to_rgb(self.h, 1.0, 1.0)));

        let dragging = if sq_resp.dragged() { Some(knob) } else if bar_resp.dragged() { Some(hue_knob) } else { None };
        if let Some(at) = dragging {
            let code = format!("#{:06X}", hsv_to_rgb(self.h, self.sat, self.val));
            let font = FontId::monospace(14.0);
            let size = ui.painter().layout_no_wrap(code.clone(), font.clone(), self.th.text).size() + vec2(14.0, 8.0);
            let above = at.y - 16.0 - size.y > sq.top();
            let center = pos2(at.x.clamp(sq.left() + size.x / 2.0, sq.right() - size.x / 2.0), if above { at.y - 16.0 - size.y / 2.0 } else { at.y + 16.0 + size.y / 2.0 });
            let tag = Rect::from_center_size(center, size);
            let p = ui.painter();
            p.rect(tag, crate::theme::rad(), self.th.surface, st(1.0, self.th.border), StrokeKind::Inside);
            p.text(tag.center(), Align2::CENTER_CENTER, code, font, self.th.text);
        }
        changed
    }

    fn ensure_picker_textures(&mut self, ctx: &egui::Context) {
        if self.hue_tex.is_none() {
            let n = 360;
            let mut px = Vec::with_capacity(n * 4);
            for i in 0..n {
                let c = hsv_to_rgb(i as f32 * 360.0 / n as f32, 1.0, 1.0);
                px.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
            }
            self.hue_tex = Some(ctx.load_texture("hue", egui::ColorImage::from_rgba_unmultiplied([n, 1], &px), egui::TextureOptions::LINEAR));
        }
        if self.sv_tex.as_ref().is_none_or(|(h, _)| (h - self.h).abs() > 0.1) {
            let n = 128;
            let mut px = Vec::with_capacity(n * n * 4);
            for y in 0..n {
                for x in 0..n {
                    let c = hsv_to_rgb(self.h, x as f32 / (n - 1) as f32, 1.0 - y as f32 / (n - 1) as f32);
                    px.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
                }
            }
            self.sv_tex = Some((self.h, ctx.load_texture("sv", egui::ColorImage::from_rgba_unmultiplied([n, n], &px), egui::TextureOptions::LINEAR)));
        }
    }

    fn hex_row(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(44.0, HEX_ROW_H), Sense::hover());
            ui.painter().rect(rect, crate::theme::rad(), rgb(self.current), st(1.0, self.th.border), StrokeKind::Inside);
            ui.label(egui::RichText::new("#").font(FontId::monospace(14.0)).color(self.th.muted));
            let field_w = (ui.available_width() - 72.0 - ui.spacing().item_spacing.x).max(60.0);
            let edit = ui.add_sized(
                [field_w, HEX_ROW_H],
                egui::TextEdit::singleline(&mut self.hex_text).font(FontId::monospace(14.0)).char_limit(7).vertical_align(egui::Align::Center).margin(egui::Margin::symmetric(12, 0)),
            );
            if edit.changed() {
                let t = self.hex_text.trim().trim_start_matches('#').to_string();
                if t.len() == 6 {
                    if let Ok(c) = u32::from_str_radix(&t, 16) {
                        self.current = c;
                        (self.h, self.sat, self.val) = rgb_to_hsv(c, self.h);
                        self.color_changed();
                    }
                }
            }
            if edit.lost_focus() {
                self.hex_text = format!("{:06X}", self.current);
            }
            if ui.add_sized([72.0, HEX_ROW_H], egui::Button::new("Copy")).on_hover_text("Copy the # code").clicked() {
                let code = format!("#{:06X}", self.current);
                ui.ctx().copy_text(code.clone());
                self.set_status(format!("Copied {code}."), Kind::Good);
            }
        });
    }
}

fn apply_now(fans: i32, gpu: i32, level: i32) -> Outcome {
    let mut o = Outcome { fans, gpu, level, fans_ok: false, gpu_ok: false, errors: String::new() };
    if fans >= 0 {
        let e = hw::apply(dim(fans, level) as u32, true, false, false);
        o.fans_ok = e.is_empty();
        o.errors += &e;
    }
    if gpu >= 0 {
        let e = hw::apply(dim(gpu, level) as u32, false, true, false);
        o.gpu_ok = e.is_empty();
        o.errors += &e;
    }
    o
}

enum RowClick {
    None,
    Apply,
    Delete,
}

fn draw_theme_dots(p: &egui::Painter, at: egui::Pos2, fans: u32, gpu: u32, border: egui::Color32) {
    p.circle(at, 7.0, rgb(fans), st(1.0, border));
    p.circle(at + vec2(9.0, 0.0), 7.0, rgb(gpu), st(1.0, border));
}

fn theme_row(ui: &mut Ui, th: &Th, t: &RgbTheme, custom: bool, active: bool) -> RowClick {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, crate::theme::rad(), th.accent.gamma_multiply(0.25));
    } else if resp.hovered() {
        p.rect_filled(rect, crate::theme::rad(), th.field);
    }
    draw_theme_dots(p, pos2(rect.left() + 14.0, rect.center().y), t.fans, t.gpu, th.border);
    p.text(pos2(rect.left() + 34.0, rect.center().y), Align2::LEFT_CENTER, &t.name, FontId::proportional(14.0), th.text);
    if custom {
        let x = Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(18.0, 18.0));
        let over = resp.hover_pos().is_some_and(|pos| x.contains(pos));
        p.text(x.center(), Align2::CENTER_CENTER, "×", FontId::proportional(16.0), if over { th.bad } else { th.muted });
        if resp.clicked() && resp.interact_pointer_pos().is_some_and(|pos| x.contains(pos)) {
            return RowClick::Delete;
        }
    }
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { RowClick::Apply } else { RowClick::None }
}

