// SPDX-License-Identifier: GPL-3.0-or-later
//! The Settings tab: a list of sections on the left, the chosen section on the right.
use egui::{pos2, vec2, Align2, CornerRadius, FontId, Rect, RichText, Sense, StrokeKind, Ui};
use fanctl_core::config::{Config, Fallback};
use fanctl_core::ipc::Snapshot;

use crate::app::App;
use crate::fans::{gpu_present, normalize, with_preset};
use crate::ipc::IpcError;
use crate::profiles::PROFILES;
use crate::theme::{self, st, Th, ACCENTS, PALETTES};
use crate::wizard::Wizard;
use crate::{settings, sys};

const SECTIONS: [&str; 6] = ["Appearance", "Startup & tray", "Fan control", "Backup", "Service", "About"];

impl App {
    pub(crate) fn settings_tab(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        let full = ui.available_rect_before_wrap();
        let nav = Rect::from_min_size(full.min, vec2(200.0, full.height()));
        let body = Rect::from_min_max(pos2(nav.right() + 14.0, full.top()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(nav), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, name) in SECTIONS.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
                let p = ui.painter();
                if i == self.prefs_section {
                    p.rect(rect, theme::rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
                    p.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 10.0), vec2(3.0, rect.height() - 20.0)), theme::rad(), th.accent);
                } else if resp.hovered() {
                    p.rect_filled(rect, theme::rad(), th.field.gamma_multiply(0.6));
                }
                p.text(pos2(rect.left() + 16.0, rect.center().y), Align2::LEFT_CENTER, *name, FontId::proportional(14.0), th.text);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.prefs_section = i;
                    self.prefs_msg = None;
                    self.confirm_preset = None;
                    self.confirm_remove = false;
                }
            }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            theme::card(&th).show(ui, |ui| {
                ui.set_min_size(body.size() - vec2(26.0, 26.0));
                egui::ScrollArea::vertical().id_salt("prefs").show(ui, |ui| {
                    ui.set_max_width(640.0);
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    ui.label(RichText::new(SECTIONS[self.prefs_section]).font(theme::semibold(20.0)));
                    ui.add_space(4.0);
                    match self.prefs_section {
                        0 => self.appearance(ui),
                        1 => self.startup(ui),
                        2 => self.fan_control(ui, live),
                        3 => self.backup(ui, live),
                        4 => self.service_section(ui, live),
                        _ => self.about(ui, live),
                    }
                });
            });
        });
        ui.allocate_rect(full, Sense::hover());
    }

    fn save_prefs(&mut self, ctx: &egui::Context) {
        self.home.rgb.save();
        self.restyle(ctx);
    }

    // ---------------------------------------------------------------- appearance
    fn appearance(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let th = self.th;
        title(ui, &th, "Theme", "Follow Windows, or pick a look.");
        let w = ((ui.available_width() - 16.0) / 3.0).min(190.0);
        let mut ids: Vec<(&str, &str)> = vec![("system", "System")];
        ids.extend(PALETTES.iter().map(|p| (p.id, p.name)));
        let mut picked = None;
        for chunk in ids.chunks(3) {
            ui.horizontal(|ui| {
                for (id, name) in chunk {
                    if app_theme_card(ui, &th, w, id, name, self.home.rgb.s.theme_mode == *id).clicked() {
                        picked = Some(id.to_string());
                    }
                }
            });
        }
        if let Some(id) = picked {
            self.home.rgb.s.theme_mode = id;
            self.save_prefs(&ctx);
        }

        gap(ui);
        title(ui, &th, "Accent color", "Buttons, curves and highlights.");
        ui.horizontal(|ui| {
            for (i, (c, name)) in ACCENTS.iter().enumerate() {
                if theme::swatch(ui, &th, 38.0, *c, i == self.home.rgb.s.accent).on_hover_text(*name).clicked() {
                    self.home.rgb.s.accent = i;
                    self.save_prefs(&ctx);
                }
            }
        });

        gap(ui);
        title(ui, &th, "Corners", "Square like Windows 10, or rounded like Windows 11.");
        let mut i = usize::from(self.home.rgb.s.rounded);
        if theme::segmented(ui, &th, 260.0, &["Square", "Rounded"], &mut i) {
            self.home.rgb.s.rounded = i == 1;
            self.save_prefs(&ctx);
        }

        gap(ui);
        title(ui, &th, "Size", "Makes text and controls bigger or smaller.");
        const SCALES: [u32; 4] = [90, 100, 110, 125];
        let mut i = SCALES.iter().position(|&v| v == self.home.rgb.s.ui_scale).unwrap_or(1);
        if theme::segmented(ui, &th, 340.0, &["90%", "100%", "110%", "125%"], &mut i) {
            self.home.rgb.s.ui_scale = SCALES[i];
            self.save_prefs(&ctx);
        }

        gap(ui);
        title(ui, &th, "Temperature unit", "Only changes how temperatures are shown.");
        let mut i = usize::from(self.home.rgb.s.fahrenheit);
        if theme::segmented(ui, &th, 200.0, &["°C", "°F"], &mut i) {
            self.home.rgb.s.fahrenheit = i == 1;
            self.save_prefs(&ctx);
        }
    }

    // ---------------------------------------------------------------- startup & tray
    fn startup(&mut self, ui: &mut Ui) {
        let th = self.th;
        let s = &mut self.home.rgb.s;
        if theme::toggle_row(ui, &th, "Start with Windows", "Puts the fanctl icon in the tray at login (a few MB of memory)", &mut s.start_at_login) {
            sys::set_autostart(s.start_at_login);
            settings::save(s);
        }
        if theme::toggle_row(ui, &th, "Restore lighting at login", "Re-applies your colors after a restart", &mut s.rgb_at_login) {
            settings::save(s);
        }
        theme::muted(ui, &th, "Fan curves always run, even without the tray icon: the service applies them.");

        gap(ui);
        title(ui, &th, "Tray icon shows", "Show a temperature as numbers instead of the fan icon. The tooltip always shows both.");
        let opts = ["icon", "cpu", "gpu"];
        let mut i = opts.iter().position(|o| *o == s.tray_shows).unwrap_or(0);
        if theme::segmented(ui, &th, 360.0, &["Fan icon", "CPU temp", "GPU temp"], &mut i) {
            s.tray_shows = opts[i].into();
            settings::save(s);
        }
        theme::muted(ui, &th, "The tray picks up the change within a few seconds.");
    }

    // ---------------------------------------------------------------- fan control
    fn fan_control(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        title(ui, &th, "Guided setup", "Identify each fan output again, name the groups and pick a profile.");
        if ui.button("Run guided setup again").clicked() {
            self.wizard = Some(Wizard::new());
        }

        let Some(saved) = self.home.fans.saved().cloned() else {
            gap(ui);
            theme::muted(ui, &th, "The other options are available while the fanctl service is running.");
            return;
        };
        let snap = live.as_ref().ok();

        gap(ui);
        title(ui, &th, "Apply a preset to every fan", "Puts every fan on the preset curve for what it cools. The pump stays at 100%.");
        ui.horizontal(|ui| {
            for (i, (p, name, _)) in PROFILES.iter().enumerate() {
                let armed = self.confirm_preset == Some(i);
                let label = if armed { format!("Click again: {name}") } else { name.to_string() };
                if ui.add(egui::Button::new(if armed { RichText::new(label).color(th.accent) } else { RichText::new(label) })).clicked() {
                    if armed {
                        self.confirm_preset = None;
                        let c = with_preset(&saved, *p, snap.is_some_and(gpu_present));
                        self.prefs_msg = Some(match self.home.fans.save_now(c) {
                            Ok(()) => (format!("{name} applied to every fan."), true),
                            Err(e) => (format!("Could not save: {e}"), false),
                        });
                    } else {
                        self.confirm_preset = Some(i);
                    }
                }
            }
        });

        gap(ui);
        title(ui, &th, "Update rate", "How often temperatures are read and fan speeds adjusted.");
        const RATES: [u32; 3] = [500, 1000, 2000];
        let mut i = RATES.iter().position(|&r| r == saved.poll_interval_ms).unwrap_or(1);
        if theme::segmented(ui, &th, 300.0, &["0.5 s", "1 s", "2 s"], &mut i) {
            let ms = RATES[i];
            self.prefs_msg = self.home.fans.apply_global(|c: &mut Config| c.poll_interval_ms = ms).err().map(|e| (format!("Could not save: {e}"), false));
        }

        gap(ui);
        title(ui, &th, "If a temperature sensor stops responding", "What fans on a curve do until the sensor is back.");
        let mut i = usize::from(saved.on_sensor_loss == Fallback::Full);
        if theme::segmented(ui, &th, 320.0, &["Back to BIOS", "Fans to 100%"], &mut i) {
            let f = if i == 0 { Fallback::Bios } else { Fallback::Full };
            self.prefs_msg = self.home.fans.apply_global(|c: &mut Config| c.on_sensor_loss = f).err().map(|e| (format!("Could not save: {e}"), false));
        }

        gap(ui);
        crate::fans::note(ui, &th, "When the service stops, or the PC goes to sleep, every fan goes back to the BIOS and the graphics card's own control.", false);
        self.message(ui);
    }

    // ---------------------------------------------------------------- backup
    fn backup(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        title(ui, &th, "Fan setup", "Save your fan groups and curves to a file, or load them back.");
        let running = self.home.fans.saved().is_some();
        ui.horizontal(|ui| {
            if ui.add_enabled(running, egui::Button::new("Export…")).clicked() {
                if let (Some(c), Some(path)) = (self.home.fans.saved().cloned(), sys::setup_file_dialog(true, "fanctl-setup.toml")) {
                    self.prefs_msg = Some(match c.to_toml().map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                        Ok(()) => (format!("Exported to {}", path.display()), true),
                        Err(e) => (format!("Could not export: {e}"), false),
                    });
                }
            }
            if ui.add_enabled(running, egui::Button::new("Import…")).clicked() {
                if let Some(path) = sys::setup_file_dialog(false, "") {
                    let gpu = live.as_ref().ok().is_some_and(gpu_present);
                    let loaded = std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|t| Config::from_toml(&t).and_then(|c| c.validated()).map_err(|e| e.to_string()));
                    self.prefs_msg = Some(match loaded {
                        Ok(c) => match self.home.fans.save_now(normalize(c, gpu)) {
                            Ok(()) => ("Imported. Your fans now use the loaded setup.".into(), true),
                            Err(e) => (format!("Could not save: {e}"), false),
                        },
                        Err(e) => (format!("That file isn't a valid fanctl setup: {e}"), false),
                    });
                }
            }
        });
        if !running {
            theme::muted(ui, &th, "Available while the fanctl service is running.");
        }
        self.message(ui);

        gap(ui);
        title(ui, &th, "Folders", "Where fanctl keeps its files.");
        ui.horizontal(|ui| {
            if ui.button("App settings & lighting").on_hover_text(fanctl_rgb::log::dir().display().to_string()).clicked() {
                sys::open_path(&fanctl_rgb::log::dir());
            }
            let svc = sys::service_data_dir();
            if ui.button("Fan setup & service log").on_hover_text(svc.display().to_string()).clicked() {
                sys::open_path(&svc);
            }
        });
    }

    fn message(&self, ui: &mut Ui) {
        if let Some((m, good)) = &self.prefs_msg {
            ui.add(egui::Label::new(RichText::new(m).color(if *good { self.th.good } else { self.th.bad }).small()).wrap());
        }
    }

    // ---------------------------------------------------------------- service
    pub(crate) fn service_section(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        if let Some((what, h)) = self.svc_job.take_if(|(_, h)| h.is_finished()) {
            self.svc_msg = Some(match h.join() {
                Ok(Ok(())) => (format!("{what}: done."), true),
                Ok(Err(e)) => (format!("{what}: {e}"), false),
                Err(_) => (format!("{what}: failed"), false),
            });
            self.home.fans.reload();
        }
        title(ui, &th, "fanctl service", "A small Windows service that drives the fans, even with no window open.");
        let (status, ok) = match live {
            Ok(_) => ("Running: your curves are active.", true),
            Err(IpcError::NotRunning) if sys::service_installed() => ("Installed but stopped.", false),
            Err(IpcError::NotRunning) => ("Not installed.", false),
            Err(_) => ("Not responding.", false),
        };
        ui.label(RichText::new(format!("● {status}")).color(if ok { th.good } else { th.bad }));
        let busy = self.svc_job.is_some();
        ui.horizontal(|ui| {
            let installed = sys::service_installed();
            let label = if installed { "Reinstall" } else { "Install" };
            if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                let arg = if installed { "reinstall" } else { "install" };
                self.svc_job = Some((label, std::thread::spawn(move || {
                    if arg == "reinstall" {
                        sys::run_service_exe_elevated("uninstall")?;
                    }
                    sys::run_service_exe_elevated("install")
                })));
            }
            if installed {
                let text = if self.confirm_remove { "Click again to confirm" } else { "Remove service" };
                if ui.add_enabled(!busy, egui::Button::new(RichText::new(text).color(th.bad))).clicked() {
                    if self.confirm_remove {
                        self.confirm_remove = false;
                        self.svc_job = Some(("Remove", std::thread::spawn(|| sys::run_service_exe_elevated("uninstall"))));
                    } else {
                        self.confirm_remove = true;
                    }
                }
            }
        });
        if busy {
            theme::muted(ui, &th, "Confirm the Windows prompt…");
        }
        if let Some((m, good)) = &self.svc_msg {
            ui.label(RichText::new(m).color(if *good { th.good } else { th.bad }).small());
        }
        theme::muted(ui, &th, "Removing the service hands every fan back to the BIOS and the graphics card.");
    }

    // ---------------------------------------------------------------- about
    fn about(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
            theme::fan_icon(ui.painter(), rect.center(), 48.0, th.accent);
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("fanctl {}", env!("CARGO_PKG_VERSION"))).font(theme::semibold(18.0)));
                ui.label(RichText::new("Fan curves and lighting for Windows, without a browser engine.").color(th.muted));
            });
        });
        gap(ui);
        if let Ok(s) = live {
            let outputs = s.fans.len();
            let sensors = s.sensors.iter().filter(|x| x.celsius.is_some()).count();
            title(ui, &th, "This PC", &format!("{outputs} fan outputs and {sensors} temperature sensors found."));
            gap(ui);
        }
        title(ui, &th, "Licenses", "");
        theme::muted(ui, &th, "App: GPL-3.0-or-later (it includes the lighting code from Duce, GPL-2.0-or-later).");
        theme::muted(ui, &th, "Service and fan-control core: MPL-2.0. The motherboard fan code follows LibreHardwareMonitor (MPL-2.0); hardware access goes through the signed PawnIO driver.");
        theme::muted(ui, &th, "Graphics card fans use NVIDIA's NVML library.");
    }
}

fn title(ui: &mut Ui, th: &Th, text: &str, sub: &str) {
    ui.label(RichText::new(text).font(theme::semibold(15.0)).color(th.text));
    if !sub.is_empty() {
        ui.add(egui::Label::new(RichText::new(sub).color(th.muted).small()).wrap());
    }
}

fn gap(ui: &mut Ui) {
    ui.add_space(10.0);
}

fn app_theme_card(ui: &mut Ui, th: &Th, w: f32, id: &str, name: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 64.0), Sense::click());
    let p = ui.painter();
    let stroke = if selected { st(2.0, th.accent) } else { st(1.0, th.border) };
    p.rect(rect, theme::rad(), if resp.hovered() { th.field } else { th.surface }, stroke, StrokeKind::Inside);
    let preview = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(rect.width() - 16.0, 28.0));
    let r = theme::rad() as u8;
    let draw = |area: Rect, pal: &theme::Palette, corner: CornerRadius| {
        p.rect_filled(area, corner, theme::rgb(pal.bg));
        p.rect_filled(Rect::from_min_size(area.min + vec2(6.0, 6.0), vec2(area.width() * 0.55, 6.0)), theme::rad() / 2.0, theme::rgb(pal.surface));
        p.rect_filled(Rect::from_min_size(area.min + vec2(6.0, 16.0), vec2(area.width() * 0.35, 5.0)), theme::rad() / 2.0, theme::rgb(pal.muted));
        p.circle_filled(pos2(area.right() - 10.0, area.center().y), 5.0, th.accent);
    };
    if id == "system" {
        let half = preview.width() / 2.0;
        draw(Rect::from_min_size(preview.min, vec2(half, preview.height())), &PALETTES[0], CornerRadius { nw: r, sw: r, ne: 0, se: 0 });
        draw(Rect::from_min_size(preview.min + vec2(half, 0.0), vec2(half, preview.height())), &PALETTES[1], CornerRadius { nw: 0, sw: 0, ne: r, se: r });
    } else if let Some(pal) = PALETTES.iter().find(|p| p.id == id) {
        draw(preview, pal, CornerRadius::same(r));
    }
    p.rect_stroke(preview, theme::rad(), st(1.0, th.border), StrokeKind::Inside);
    p.text(pos2(rect.left() + 10.0, rect.bottom() - 14.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), th.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
