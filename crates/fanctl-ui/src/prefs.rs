// SPDX-License-Identifier: GPL-3.0-or-later
//! The Settings tab: a list of sections on the left, the chosen section on the right.
use egui::{pos2, vec2, Align2, CornerRadius, FontId, Rect, RichText, Sense, StrokeKind, Ui};
use fanctl_core::config::{Config, Fallback};
use fanctl_core::ipc::Snapshot;

use crate::app::App;
use crate::fans::{gpu_present, normalize, set_tuning, shared_tuning, with_preset, Tuning};
use crate::ipc::IpcError;
use crate::profiles::PROFILES;
use crate::readings;
use crate::theme::{self, st, Th, ACCENTS, PALETTES};
use crate::wizard::Wizard;
use crate::monitors::{self, Monitor};
use crate::{settings, sys};

const SECTIONS: [&str; 8] = ["General", "Overlay", "Appearance", "Fan control", "Hardware", "Backup", "Service", "About"];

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
                    self.tune = None;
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
                        0 => self.general(ui),
                        1 => self.overlay_section(ui, live),
                        2 => self.appearance(ui),
                        3 => self.fan_control(ui, live),
                        4 => self.hardware(ui, live),
                        5 => self.backup(ui, live),
                        6 => self.service_section(ui, live),
                        _ => self.about(ui, live),
                    }
                });
            });
        });
        ui.allocate_rect(full, Sense::hover());
    }

    /// The monitors, looked up again every couple of seconds while Settings is open.
    fn monitor_list(&mut self) -> Vec<Monitor> {
        if self.monitors.as_ref().is_none_or(|(t, _)| t.elapsed().as_secs() >= 2) {
            self.monitors = Some((std::time::Instant::now(), monitors::list()));
        }
        self.monitors.as_ref().map(|(_, m)| m.clone()).unwrap_or_default()
    }

    fn save_prefs(&mut self, ctx: &egui::Context) {
        self.home.rgb.save();
        self.restyle(ctx);
    }

    // ---------------------------------------------------------------- general
    fn general(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let th = self.th;
        let mons = self.monitor_list();
        let s = &mut self.home.rgb.s;
        if theme::toggle_row(ui, &th, "Start with Windows", "Puts the Fanctl icon in the tray at login (a few MB of memory)", &mut s.start_at_login) {
            sys::set_autostart(s.start_at_login);
            settings::save(s);
        }
        if theme::toggle_row(ui, &th, "Remember the window", "Opens where you left it, at the same size", &mut s.remember_window) {
            settings::save(s);
        }
        if theme::toggle_row(ui, &th, "Restore lighting at login", "Re-applies your colors after a restart", &mut s.rgb_at_login) {
            settings::save(s);
        }
        theme::muted(ui, &th, "Fan curves always run, even without the tray icon: the service applies them.");

        gap(ui);
        title(ui, &th, "Taskbar temperatures", "Small badges like the ones at the top of this window, on the taskbar. For more readings, or on top of games, use the overlay (Settings → Overlay).");
        let (mut bar, float) = shows(&s.temps_as);
        if theme::toggle_row(ui, &th, "Show temperatures on the taskbar", "Needs the tray icon (Start with Windows)", &mut bar) {
            s.temps_as = temps_as(bar, float).into();
            settings::save(s);
        }
        if bar {
            let opts = ["cpu", "gpu", "both"];
            let mut i = opts.iter().position(|o| *o == s.tray_shows).unwrap_or(2);
            if theme::segmented(ui, &th, 300.0, &["CPU", "GPU", "CPU + GPU"], &mut i) {
                s.tray_shows = opts[i].into();
                settings::save(s);
            }
            if !mons.is_empty() {
                ui.add_space(6.0);
                if let Some(on) = monitor_picker(ui, &th, &mons, &s.taskbar_on) {
                    s.taskbar_on = on;
                    settings::save(s);
                }
                theme::muted(ui, &th, "Click a monitor to show or hide them on its taskbar. On other monitors they sit next to the clock, so they stay visible while a game is fullscreen on the main one.");
            }
        }

        gap(ui);
        title(ui, &th, "Temperature unit", "Only changes how temperatures are shown.");
        let mut i = usize::from(s.fahrenheit);
        if theme::segmented(ui, &th, 200.0, &["°C", "°F"], &mut i) {
            s.fahrenheit = i == 1;
            self.save_prefs(&ctx);
        }
    }

    // ---------------------------------------------------------------- overlay
    fn overlay_section(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        let cfg = self.home.fans.cfg.clone();
        let s = &mut self.home.rgb.s;
        let (bar, mut float) = shows(&s.temps_as);
        if theme::toggle_row(ui, &th, "Show the overlay", "Needs the tray icon (Start with Windows). Changes show within a second.", &mut float) {
            s.temps_as = temps_as(bar, float).into();
            settings::save(s);
        }
        theme::muted(ui, &th, "A small box that stays on top of every window, and of games in borderless or windowed mode (exclusive fullscreen hides it). Drag it anywhere; click it for the quick panel; right-click it to pin or unpin it. It comes back where you left it after a restart, and never goes past the edge of a screen.");
        if !float {
            return;
        }

        gap(ui);
        title(ui, &th, "Readings", "Each part gets its own card, with what you pick side by side. Temperatures are orange; everything else is in your accent color.");
        let mut changed = false;
        for (group, items) in readings::choices(live.as_ref().ok(), cfg.as_ref()) {
            ui.label(RichText::new(group).small().color(th.muted));
            ui.horizontal_wrapped(|ui| {
                for (id, name) in items {
                    let on = s.overlay_readings.contains(&id);
                    if theme::chip(ui, &th, &name, on).clicked() {
                        if on {
                            s.overlay_readings.retain(|r| *r != id);
                        } else {
                            s.overlay_readings.push(id);
                        }
                        changed = true;
                    }
                }
            });
            ui.add_space(2.0);
        }
        if changed {
            settings::save(s);
        }
        if s.overlay_readings.is_empty() {
            theme::muted(ui, &th, "Pick at least one reading to see the overlay.");
        }

        gap(ui);
        title(ui, &th, "Look", "");
        let (mut graph, mut column) = (usize::from(s.overlay_graph), usize::from(s.overlay_column));
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Show").small().color(th.muted));
                changed |= theme::segmented(ui, &th, 200.0, &["Numbers", "Graphs"], &mut graph);
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("Layout").small().color(th.muted));
                changed |= theme::segmented(ui, &th, 200.0, &["Row", "Column"], &mut column);
            });
        });
        if changed {
            (s.overlay_graph, s.overlay_column) = (graph == 1, column == 1);
            settings::save(s);
        }
        theme::muted(
            ui,
            &th,
            if s.overlay_graph {
                "Like the Dashboard: a big number and the last 5 minutes under each reading. Usage and memory use a fixed scale (0-100%, 0 to all of it); temperatures zoom to their recent range."
            } else {
                "One line per card: \"CPU  52°  23%\"."
            },
        );
        ui.add_space(4.0);
        let mut opacity = s.overlay_opacity as f32;
        let done = slider(ui, &th, 300.0, "Background", &mut opacity, 30.0..=100.0, 5.0, "%", "How solid the box is: lower lets the game show through, 100% (the default) is solid.");
        s.overlay_opacity = opacity.round() as u32;
        if done {
            settings::save(s);
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Size").small().color(th.muted));
        let sizes = [100, 125, 150];
        let mut i = sizes.iter().position(|v| *v == s.overlay_size).unwrap_or(0);
        if theme::segmented(ui, &th, 300.0, &["Small", "Medium", "Large"], &mut i) {
            s.overlay_size = sizes[i];
            settings::save(s);
        }

        gap(ui);
        title(ui, &th, "Position", "");
        let mut pinned = crate::overlay::pinned();
        if theme::toggle_row(ui, &th, "Pin in place", "It can't be dragged by accident. Right-click it to unpin.", &mut pinned) {
            crate::overlay::set_pinned(pinned);
        }
        if ui.button("Reset position").on_hover_text("Back to the top-left corner of the main screen").clicked() {
            crate::overlay::reset_position();
        }
    }

    // ---------------------------------------------------------------- appearance
    fn appearance(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let th = self.th;
        title(ui, &th, "Theme", "The same light and dark colors as Windows 11.");
        let w = ((ui.available_width() - 16.0) / 3.0).min(190.0);
        let mut picked = None;
        ui.horizontal(|ui| {
            for (id, name) in [("system", "Follow Windows"), ("light", "Light"), ("dark", "Dark")] {
                if app_theme_card(ui, &th, w, id, name, self.home.rgb.s.theme_mode == id).clicked() {
                    picked = Some(id.to_string());
                }
            }
        });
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
        title(ui, &th, "Corners", "Rounded like Windows 11, or square like Windows 10.");
        let mut i = usize::from(!self.home.rgb.s.rounded);
        if theme::segmented(ui, &th, 260.0, &["Rounded", "Square"], &mut i) {
            self.home.rgb.s.rounded = i == 0;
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
            theme::muted(ui, &th, "The other options are available while the Fanctl service is running.");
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
        self.how_fans_react(ui, &saved);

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

    /// Smoothing, hysteresis, minimum speed and stopping, for every fan at once.
    fn how_fans_react(&mut self, ui: &mut Ui, saved: &Config) {
        let th = self.th;
        title(ui, &th, "How fans react", "Applies to every fan on a curve. Presets change the curves, never these.");
        let mb = shared_tuning(saved, false);
        let gpu = shared_tuning(saved, true);
        if mb.is_none() && gpu.is_none() {
            theme::muted(ui, &th, "No fan is on a curve yet.");
            return;
        }
        let mut commit: Option<(bool, Tuning)> = None;

        if let Some(base) = mb {
            ui.add_space(2.0);
            ui.label(RichText::new("Motherboard fans").font(theme::semibold(13.5)));
            let mut t = self.tune.unwrap_or(base);
            let mut done = false;
            let w = ((ui.available_width() - 2.0 * 16.0) / 3.0).min(190.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                done |= slider(ui, &th, w, "Smoothing", &mut t.smoothing_s, 0.0..=30.0, 0.5, " s",
                    "Averages the temperature over this many seconds, so short CPU spikes don't rev the fans.");
                done |= slider(ui, &th, w, "Hysteresis", &mut t.hysteresis_c, 0.0..=8.0, 0.5, "°",
                    "Fans speed up right away, but only slow down once the temperature has dropped this much. Stops them going up and down when the temperature hovers.");
                done |= slider(ui, &th, w, "Minimum speed", &mut t.min_duty, 0.0..=60.0, 1.0, "%",
                    "The fans never go below this.");
            });
            if theme::toggle_row(ui, &th, "Allow stopping", "A 0% point on the curve really stops the fan (otherwise it holds the minimum speed)", &mut t.allow_stop) {
                done = true;
            }
            if t != base {
                self.tune = Some(t);
            }
            if done && t != base {
                commit = Some((false, t));
            }
        }

        if let Some(base) = gpu {
            ui.add_space(2.0);
            ui.label(RichText::new("Graphics card").font(theme::semibold(13.5)));
            let mut stop = base.allow_stop;
            if theme::toggle_row(ui, &th, "Fans stop when cool", "Below the curve's 0% point the fans stop, like the card does on its own", &mut stop) {
                commit = Some((true, Tuning { allow_stop: stop, min_duty: if stop { 0.0 } else { 30.0 }, ..base }));
            }
        }

        if let Some((gpu, t)) = commit {
            self.tune = None;
            self.prefs_msg = self.home.fans.apply_global(|c: &mut Config| set_tuning(c, gpu, t)).err().map(|e| (format!("Could not save: {e}"), false));
        }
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
                        Err(e) => (format!("That file isn't a valid Fanctl setup: {e}"), false),
                    });
                }
            }
        });
        if !running {
            theme::muted(ui, &th, "Available while the Fanctl service is running.");
        }
        self.message(ui);

        gap(ui);
        title(ui, &th, "Folders", "Where Fanctl keeps its files.");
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
        title(ui, &th, "Fanctl service", "A small Windows service that drives the fans, even with no window open.");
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
            if installed && matches!(live, Err(IpcError::NotRunning)) && ui.add_enabled(!busy, egui::Button::new("Start")).clicked() {
                self.svc_msg = Some(if sys::start_service() {
                    ("Starting…".into(), true)
                } else {
                    ("Could not start it. Try Reinstall.".into(), false)
                });
            }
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
    // ---------------------------------------------------------------- hardware
    /// What Fanctl found on this PC, and what it works with (for buying new parts).
    fn hardware(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        self.home.rgb.ensure_detect();
        let (board_rgb, gpu_rgb) = self.home.rgb.found();
        let snap = live.as_ref().ok();
        title(ui, &th, "On this PC", "What Fanctl found and controls right now.");
        let board_fans = snap.map(|s| s.fans.iter().filter(|f| f.id.starts_with("mb.")).count());
        let has = |id: &str| snap.map(|s| s.sensors.iter().any(|x| x.id == id && x.celsius.is_some()));
        let rows: [(&str, Option<bool>, String, &str); 5] = [
            (
                "Motherboard fans",
                board_fans.map(|n| n > 0),
                format!("{} fan headers on the motherboard's ITE chip", board_fans.unwrap_or(0)),
                "No supported fan chip: these fans follow the BIOS",
            ),
            ("CPU temperature", has("cpu.tctl"), "AMD Ryzen".into(), "Not available: fan curves can't follow the CPU"),
            ("Graphics card", has("gpu0.core"), "NVIDIA: fans, temperature and usage".into(), "No NVIDIA card found"),
            ("Motherboard lighting", board_rgb, "Gigabyte RGB controller: the ARGB and RGB headers".into(), "No supported controller"),
            ("Graphics card lighting", gpu_rgb, "ASUS card's lighting chip".into(), "No supported card"),
        ];
        for (name, found, yes, no) in rows {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
                let color = match found {
                    Some(true) => th.good,
                    Some(false) => th.muted,
                    None => th.border,
                };
                ui.painter().circle_filled(dot.center(), 4.0, color);
                ui.label(RichText::new(name).color(th.text));
                let detail = match (found, live.is_ok()) {
                    (Some(true), _) => yes.as_str(),
                    (Some(false), _) => no,
                    (None, false) => "The service isn't running",
                    (None, true) => "Checking…",
                };
                ui.label(RichText::new(detail).color(th.muted).small());
            });
        }

        gap(ui);
        title(ui, &th, "Buying new parts", "What Fanctl works with, so an upgrade keeps working.");
        let section = |ui: &mut Ui, name: &str, works: &[&str], not: &[&str]| {
            ui.add_space(4.0);
            ui.label(RichText::new(name).font(theme::semibold(13.5)));
            for line in works {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("✓").color(th.good));
                    ui.add(egui::Label::new(RichText::new(*line).color(th.text).small()).wrap());
                });
            }
            for line in not {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("✗").color(th.bad));
                    ui.add(egui::Label::new(RichText::new(*line).color(th.muted).small()).wrap());
                });
            }
        };
        section(
            ui,
            "Fans",
            &[
                "Any 3-pin or 4-pin fan plugged into a motherboard fan header (CPU_FAN, SYS_FAN, pump), also through splitters, daisy chains and hubs that take their speed from the motherboard. 4-pin (PWM) fans give the finest control.",
                "AIO coolers whose pump and fans plug into motherboard headers.",
            ],
            &["Fans and AIOs run by their own USB controller and app, such as Lian Li L-Connect, Corsair iCUE and iCUE LINK, or NZXT CAM."],
        );
        section(
            ui,
            "Lighting",
            &[
                "Anything on the motherboard's lighting headers: 5V 3-pin addressable (ARGB) and 12V 4-pin RGB fans and strips, also through splitters and daisy chains. Needs a Gigabyte board with an ITE RGB controller (IT5711, IT8297 or IT5702).",
                "ASUS NVIDIA graphics cards with the ENE lighting chip, such as ROG Astral, ROG Strix and TUF.",
            ],
            &["Lighting run by its own USB controller (Lian Li, Corsair, NZXT), RAM lighting, and other graphics card brands."],
        );
        section(
            ui,
            "Main parts",
            &[
                "Motherboard: Gigabyte boards with an ITE IT8696E fan chip (plus the IT87952E), such as recent AM5 B850 and X870 boards.",
                "CPU: AMD Ryzen, Zen 2 and newer.",
                "Graphics card: NVIDIA, for fans, temperature and usage.",
            ],
            &[
                "ASUS, MSI and ASRock boards use Nuvoton fan chips, not supported yet: their fans stay on the BIOS curve (graphics card fans and temperatures still work).",
                "Intel CPUs (no CPU temperature yet) and AMD Radeon or Intel Arc graphics cards.",
            ],
        );
    }

    fn about(&mut self, ui: &mut Ui, live: &Result<Snapshot, IpcError>) {
        let th = self.th;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
            theme::fan_icon(ui.painter(), rect.center(), 48.0, th.accent);
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("Fanctl {}", env!("CARGO_PKG_VERSION"))).font(theme::semibold(18.0)));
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

/// A labelled slider. Returns true when an edit is finished (drag released, or a click/key).
#[allow(clippy::too_many_arguments)]
fn slider(ui: &mut Ui, th: &Th, w: f32, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64, unit: &str, tip: &str) -> bool {
    let fmt = |v: f32| if (v - v.round()).abs() < 0.01 { format!("{v:.0}") } else { format!("{v:.1}") };
    ui.vertical(|ui| {
        ui.set_width(w);
        ui.label(RichText::new(format!("{label}  {}{unit}", fmt(*v))).small().color(th.muted)).on_hover_text(tip);
        ui.spacing_mut().slider_width = w;
        let r = ui.add(egui::Slider::new(v, range).step_by(step).show_value(false)).on_hover_text(tip);
        r.drag_stopped() || (r.changed() && !r.dragged())
    })
    .inner
}

/// The monitors laid out as in Windows' display settings; the ones with badges are
/// highlighted, with a little taskbar. Returns the new `taskbarOn` value after a click.
fn monitor_picker(ui: &mut Ui, th: &Th, mons: &[Monitor], on: &str) -> Option<String> {
    let min_x = mons.iter().map(|m| m.rect[0]).min()?;
    let min_y = mons.iter().map(|m| m.rect[1]).min()?;
    let max_x = mons.iter().map(|m| m.rect[2]).max()?;
    let max_y = mons.iter().map(|m| m.rect[3]).max()?;
    let (dw, dh) = ((max_x - min_x).max(1) as f32, (max_y - min_y).max(1) as f32);
    let scale = (ui.available_width().min(480.0) / dw).min(170.0 / dh);
    let (area, _) = ui.allocate_exact_size(vec2(dw * scale, dh * scale), Sense::hover());
    let at = |x: i32, y: i32| area.min + vec2((x - min_x) as f32 * scale, (y - min_y) as f32 * scale);
    let mut clicked = None;
    for (i, m) in mons.iter().enumerate() {
        let r = Rect::from_min_max(at(m.rect[0], m.rect[1]), at(m.rect[2], m.rect[3])).shrink(3.0);
        let here = m.has_taskbar && monitors::wanted(on, m);
        let sense = if m.has_taskbar { Sense::click() } else { Sense::hover() };
        let resp = ui.interact(r, ui.id().with(("monitor", i)), sense);
        let p = ui.painter();
        let fill = if here { th.accent.gamma_multiply(0.22) } else if resp.hovered() && m.has_taskbar { th.field } else { th.surface };
        let stroke = if here { st(2.0, th.accent) } else { st(1.0, th.border) };
        p.rect(r, theme::rad(), fill, stroke, StrokeKind::Inside);
        // A little taskbar along the bottom, with the badges when they're shown there.
        if m.has_taskbar {
            let bar = Rect::from_min_max(pos2(r.left() + 2.0, r.bottom() - 10.0), pos2(r.right() - 2.0, r.bottom() - 2.0));
            p.rect_filled(bar, theme::rad() / 2.0, th.bg);
            if here {
                for k in 0..2 {
                    let x = bar.right() - 14.0 - (k as f32) * 13.0;
                    p.rect_filled(Rect::from_min_size(pos2(x - 11.0, bar.top() + 2.0), vec2(11.0, 4.0)), 1.0, th.accent);
                }
            }
        }
        let size = format!("{}×{}", m.rect[2] - m.rect[0], m.rect[3] - m.rect[1]);
        let mut text = format!("{}\n{size}", m.name);
        if m.primary {
            text += "\nMain";
        }
        if !m.has_taskbar {
            text += "\nNo taskbar";
        }
        let color = if m.has_taskbar { th.text } else { th.muted };
        let galley = p.layout(text, FontId::proportional(12.0), color, (r.width() - 10.0).max(20.0));
        p.galley(r.center() - galley.size() / 2.0 - vec2(0.0, 5.0), galley, color);
        let tip = if m.has_taskbar {
            "Click to show or hide the temperatures on this monitor's taskbar"
        } else {
            "This monitor has no taskbar. Windows Settings → Personalization → Taskbar → Taskbar behaviors → Show my taskbar on all displays"
        };
        let resp = resp.on_hover_text(tip);
        if m.has_taskbar {
            resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked.and_then(|i| monitors::toggled(on, mons, i))
}

/// Whether temperatures go on the taskbar and the overlay, from the `tempsAs` setting.
fn shows(temps_as: &str) -> (bool, bool) {
    (matches!(temps_as, "taskbar" | "both"), matches!(temps_as, "overlay" | "both"))
}

fn temps_as(bar: bool, float: bool) -> &'static str {
    match (bar, float) {
        (true, true) => "both",
        (true, false) => "taskbar",
        (false, true) => "overlay",
        (false, false) => "off",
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
