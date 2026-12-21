// SPDX-License-Identifier: GPL-3.0-or-later
//! The quick panel: opens above the taskbar from the tray icon, shows each fan group with a
//! manual slider, and closes when it loses focus. It is its own short-lived process.
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, FontId, Rect, RichText, Sense, StrokeKind, Ui};
use fanctl_core::config::{Config, FanMode};

use crate::fans::{group_ids, group_state};
use crate::ipc::{self, Live};
use crate::profiles::sensor_label;
use crate::theme::{self, st, Th};
use crate::{settings, sys};

const W: f32 = 360.0;
const ROW_H: f32 = 74.0;

/// Written when the panel closes itself on focus loss; the tray reads it so the click
/// that took the focus away doesn't immediately reopen the panel.
pub fn closed_marker() -> std::path::PathBuf {
    std::env::temp_dir().join("fanctl-flyout-closed")
}

pub fn tick_ms() -> u64 {
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

struct Flyout {
    th: Th,
    live: Live,
    cfg: Option<Config>,
    sliders: Vec<f32>,
    dragging: Option<usize>,
    last_sent: Option<(usize, f32, Instant)>,
    was_focused: bool,
}

impl Flyout {
    fn new(ctx: egui::Context, cfg: Option<Config>) -> Self {
        theme::load_fonts(&ctx);
        let s = settings::load();
        s.apply_prefs();
        ctx.set_zoom_factor(s.ui_scale as f32 / 100.0);
        let th = theme::resolve(&s.theme_mode, s.accent);
        theme::apply_style(&ctx, &th);
        let n = cfg.as_ref().map_or(0, |c| c.fans.len());
        Self { th, live: Live::start(ctx), cfg, sliders: vec![0.0; n], dragging: None, last_sent: None, was_focused: false }
    }

    fn close(&self, ctx: &egui::Context, lost_focus: bool) {
        if lost_focus {
            let _ = std::fs::write(closed_marker(), tick_ms().to_string());
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        sys::style_window_once(sys::FLYOUT_TITLE, &self.th);
        // Close on Esc, or when focus moves elsewhere (like Windows' own flyouts).
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
        if focused {
            self.was_focused = true;
        } else if self.was_focused {
            self.close(&ctx, true);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close(&ctx, false);
        }

        let th = self.th;
        let snap = self.live.get();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(th.bg).stroke(st(1.0, th.border)).inner_margin(14))
            .show_inside(ui, |ui| {
                // header
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Fans").font(theme::semibold(16.0)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Ok(s) = &snap {
                            for (id, label) in [("gpu0.core", "GPU"), ("cpu.tctl", "CPU")] {
                                if let Some(c) = s.sensors.iter().find(|x| x.id == id).and_then(|x| x.celsius) {
                                    theme::chip(ui, &th, &format!("{label}  {}", theme::temp(c)), false);
                                }
                            }
                        }
                    });
                });
                ui.add_space(4.0);

                let cfg_now = self.cfg.clone();
                match (&snap, &cfg_now) {
                    (Ok(s), Some(cfg)) if !cfg.fans.is_empty() => {
                        for (i, f) in cfg.fans.iter().enumerate() {
                            let gs = group_state(f, s);
                            self.row(ui, &th, i, f, &gs);
                        }
                    }
                    (Ok(_), _) => {
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("No fans set up yet.").color(th.muted));
                        });
                    }
                    (Err(e), _) => {
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(format!("Service: {e}")).color(th.bad));
                        });
                    }
                }

                // footer
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        let (dot, text) = if snap.is_ok() { (th.good, "Fan control on") } else { (th.bad, "Service stopped") };
                        ui.label(RichText::new(format!("● {text}")).color(dot).small());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Open Fanctl").clicked() {
                                let _ = sys::spawn_self(&[]);
                                self.close(&ctx, false);
                            }
                        });
                    });
                });
            });
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn row(&mut self, ui: &mut Ui, th: &Th, i: usize, f: &fanctl_core::config::FanConfig, gs: &crate::fans::GroupState) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H - 6.0), Sense::hover());
        let p = ui.painter();
        p.rect(rect, crate::theme::rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
        let spinning = gs.rpm.is_some_and(|r| r > 50.0);
        theme::fan_icon(p, pos2(rect.left() + 22.0, rect.top() + 22.0), 20.0, if spinning { th.accent } else { th.muted });
        p.text(pos2(rect.left() + 42.0, rect.top() + 15.0), Align2::LEFT_CENTER, &f.name, theme::semibold(14.0), th.text);
        let mode = if gs.overridden {
            "Manual".to_owned()
        } else {
            match &f.mode {
                FanMode::Curve { sources, .. } => format!("Curve · {}", sources.iter().map(|s| sensor_label(s)).collect::<Vec<_>>().join(" / ")),
                FanMode::Fixed { duty } => format!("Fixed {duty:.0}%"),
                FanMode::Bios => "BIOS / auto".into(),
            }
        };
        let rpm = gs.rpm.map(|r| format!("{r:.0} rpm")).unwrap_or("—".into());
        p.text(pos2(rect.left() + 42.0, rect.top() + 33.0), Align2::LEFT_CENTER, format!("{rpm} · {mode}"), FontId::proportional(11.5), th.muted);

        // slider
        let controlled = gs.duty.is_some();
        if self.dragging != Some(i) {
            self.sliders[i] = gs.duty.unwrap_or(0.0);
        }
        let pct_text = if self.dragging == Some(i) || controlled { format!("{:.0}%", self.sliders[i]) } else { "Auto".into() };
        p.text(pos2(rect.right() - 14.0, rect.top() + 22.0), Align2::RIGHT_CENTER, pct_text, theme::semibold(18.0), th.text);

        let auto_w = if gs.overridden { 52.0 } else { 0.0 };
        let track = Rect::from_min_max(pos2(rect.left() + 14.0, rect.bottom() - 22.0), pos2(rect.right() - 14.0 - auto_w, rect.bottom() - 8.0));
        let resp = ui.interact(track.expand2(vec2(6.0, 6.0)), ui.id().with(("slider", i)), Sense::click_and_drag());
        if resp.dragged() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.dragging = Some(i);
                self.sliders[i] = ((pos.x - track.left()) / track.width() * 100.0).clamp(0.0, 100.0).round();
                self.send(i, f);
            }
        }
        if resp.drag_stopped() || (resp.clicked() && !resp.dragged()) {
            self.send(i, f);
            self.dragging = None;
        }
        let color = if controlled || self.dragging == Some(i) { th.accent } else { th.muted };
        let y = track.center().y;
        let x = track.left() + self.sliders[i] / 100.0 * track.width();
        let p = ui.painter();
        p.rect_filled(Rect::from_min_max(pos2(track.left(), y - 2.0), pos2(track.right(), y + 2.0)), crate::theme::rad(), th.field.gamma_multiply(1.6));
        p.rect_filled(Rect::from_min_max(pos2(track.left(), y - 2.0), pos2(x, y + 2.0)), crate::theme::rad(), color);
        if theme::rounded() {
            p.circle(pos2(x, y), 8.0, color, st(3.0, th.surface));
        } else {
            p.rect(Rect::from_center_size(pos2(x, y), vec2(8.0, 22.0)), 0.0, color, st(1.0, th.surface), StrokeKind::Inside);
        }

        if gs.overridden {
            let b = Rect::from_min_size(pos2(rect.right() - 14.0 - 46.0, y - 12.0), vec2(46.0, 24.0));
            let r = ui.interact(b, ui.id().with(("auto", i)), Sense::click());
            ui.painter().rect(b, crate::theme::rad(), if r.hovered() { th.field } else { th.surface }, st(1.0, th.border), StrokeKind::Inside);
            ui.painter().text(b.center(), Align2::CENTER_CENTER, "Auto", FontId::proportional(12.0), th.text);
            if r.on_hover_text("Back to the curve").clicked() {
                for id in group_ids(f) {
                    let _ = ipc::set_override(&id, None);
                }
            }
        }
        ui.add_space(2.0);
    }

    /// Sends the slider value as a manual override, at most every 80 ms per fan.
    fn send(&mut self, i: usize, f: &fanctl_core::config::FanConfig) {
        let v = self.sliders[i];
        if let Some((j, last, at)) = self.last_sent {
            if j == i && (last == v || at.elapsed() < Duration::from_millis(80)) {
                return;
            }
        }
        for id in group_ids(f) {
            let _ = ipc::set_override(&id, Some(v));
        }
        self.last_sent = Some((i, v, Instant::now()));
    }
}

impl egui_software_backend::App for Flyout {
    fn ui(&mut self, ui: &mut Ui, _backend: &mut egui_software_backend::SoftwareBackend) {
        self.frame(ui);
    }
}

pub fn run() {
    let Some(_one) = sys::SingleInstance::acquire(r"Local\fanctl.flyout") else {
        if let Some(h) = sys::find_window(sys::FLYOUT_TITLE) {
            sys::close_window(h);
        }
        return;
    };
    let cfg = ipc::get_config().ok();
    let n = cfg.as_ref().map_or(1, |c| c.fans.len().max(1)) as f32;
    let zoom = settings::load().ui_scale as f32 / 100.0;
    let h = (58.0 + n * ROW_H + 48.0).min(640.0) * zoom;
    let w = W * zoom;
    let (wa, scale) = sys::work_area_at_cursor();
    let margin = 12.0;
    let x = wa.right as f32 / scale - w - margin;
    let mut y = wa.bottom as f32 / scale - h - margin;
    // Where it would cover the temperature overlay, it opens just above it instead (if there's
    // room), so both stay visible.
    if let Some(r) = crate::overlay::window_rect() {
        let (left, top, right, bottom) = (r.left as f32 / scale, r.top as f32 / scale, r.right as f32 / scale, r.bottom as f32 / scale);
        let above = top - margin - h;
        if left < x + w && right > x && top < y + h && bottom > y && above >= wa.top as f32 / scale {
            y = above;
        }
    }
    let config = egui_software_backend::SoftwareBackendAppConfiguration::new().viewport_builder(
        egui::ViewportBuilder::default()
            .with_title(sys::FLYOUT_TITLE)
            .with_icon(crate::window_icon())
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_inner_size([w, h])
            .with_position([x, y]),
    );
    let _ = egui_software_backend::run_app_with_software_backend(config, move |ctx| Flyout::new(ctx, cfg.clone()));
}
