// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window: "Fans & lighting" and "Settings", plus the setup wizard on first run.
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, FontId, Rect, Sense, StrokeKind, Ui};

use crate::home::{Home, Sel};
use crate::ipc::{IpcError, Live};
use crate::rgb::RgbTab;
use crate::settings;
use crate::sys;
use crate::theme::{self, st, Th};
use crate::wizard::{self, Wizard};

pub struct App {
    pub(crate) th: Th,
    theme_checked: Instant,
    live: Live,
    pub(crate) tab: usize,
    pub(crate) home: Home,
    pub(crate) wizard: Option<Wizard>,
    wizard_checked: bool,
    pub(crate) svc_job: Option<(&'static str, JoinHandle<Result<(), String>>)>,
    pub(crate) svc_msg: Option<(String, bool)>,
    pub(crate) confirm_remove: bool,
    pub(crate) prefs_section: usize,
    pub(crate) confirm_preset: Option<usize>,
    pub(crate) prefs_msg: Option<(String, bool)>,
    /// Motherboard fan tuning being dragged in Settings (saved when the slider is released).
    pub(crate) tune: Option<crate::fans::Tuning>,
    /// The monitors for Settings → General, and when they were looked up.
    pub(crate) monitors: Option<(Instant, Vec<crate::monitors::Monitor>)>,
}

impl App {
    fn new(ctx: egui::Context) -> Self {
        theme::load_fonts(&ctx);
        let s = settings::load();
        sys::set_autostart(s.start_at_login);
        s.apply_prefs();
        ctx.set_zoom_factor(s.ui_scale as f32 / 100.0);
        let th = theme::resolve(&s.theme_mode, s.accent);
        theme::apply_style(&ctx, &th);
        let arg = std::env::args().skip(1).find(|a| a.starts_with("--tab="));
        let tab = if arg.as_deref() == Some("--tab=settings") { 1 } else { 0 };
        let lighting = arg.as_deref() == Some("--tab=rgb");
        Self {
            th,
            theme_checked: Instant::now(),
            live: Live::start(ctx.clone()),
            tab,
            home: Home::new(RgbTab::new(s, th), lighting),
            wizard: None,
            wizard_checked: false,
            svc_job: None,
            svc_msg: None,
            confirm_remove: false,
            prefs_section: 0,
            confirm_preset: None,
            prefs_msg: None,
            tune: None,
            monitors: None,
        }
    }

    /// Re-applies theme, accent, units and UI size after a settings change.
    pub(crate) fn restyle(&mut self, ctx: &egui::Context) {
        let s = &self.home.rgb.s;
        s.apply_prefs();
        self.th = theme::resolve(&s.theme_mode, s.accent);
        self.home.rgb.th = self.th;
        theme::apply_style(ctx, &self.th);
        ctx.set_zoom_factor(s.ui_scale as f32 / 100.0);
        sys::style_window(sys::MAIN_TITLE, &self.th);
    }

    fn frame(&mut self, ui: &mut Ui) {
        sys::style_window_once(sys::MAIN_TITLE, &self.th);
        let ctx = ui.ctx().clone();
        self.home.rgb.poll(&ctx);
        if self.home.rgb.s.theme_mode == "system" && self.theme_checked.elapsed() > Duration::from_secs(2) {
            self.theme_checked = Instant::now();
            if theme::system_is_dark() != self.th.dark {
                self.restyle(&ctx);
            }
        }
        let live = self.live.get();
        let snap = live.as_ref().ok();

        // First run: open the wizard once we know whether setup was done.
        if !self.wizard_checked {
            match &live {
                Ok(s) => {
                    self.home.fans.ensure_loaded(crate::fans::gpu_present(s));
                    if let Some(c) = &self.home.fans.cfg {
                        self.wizard_checked = true;
                        if !c.setup_complete {
                            self.wizard = Some(Wizard::new());
                        }
                    }
                }
                Err(IpcError::NotRunning) if !sys::service_installed() => {
                    self.wizard_checked = true;
                    self.wizard = Some(Wizard::new());
                }
                Err(_) => {}
            }
        }

        let th = self.th;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(th.bg).inner_margin(16)).show_inside(ui, |ui| {
            if let Some(w) = &mut self.wizard {
                match w.ui(ui, &th, snap) {
                    wizard::Outcome::Continue => {}
                    wizard::Outcome::Close => self.wizard = None,
                    wizard::Outcome::Saved => {
                        self.wizard = None;
                        self.home.fans.reload();
                        self.home.sel = Sel::Fan(0);
                        self.tab = 0;
                    }
                }
                return;
            }
            self.top_bar(ui, &live);
            ui.add_space(10.0);
            match self.tab {
                0 => self.home.ui(ui, &th, snap),
                _ => self.settings_tab(ui, &live),
            }
        });
        // Live values arrive once a second (Live repaints on its own); nothing else needs ticking.
        ctx.request_repaint_after(Duration::from_secs(2));
    }

    fn top_bar(&mut self, ui: &mut Ui, live: &Result<fanctl_core::ipc::Snapshot, IpcError>) {
        let th = self.th;
        let row = ui.available_rect_before_wrap();
        let row = Rect::from_min_size(row.min, vec2(row.width(), 34.0));
        ui.allocate_rect(row, Sense::hover());
        let p = ui.painter();
        theme::fan_icon(p, pos2(row.left() + 12.0, row.center().y), 24.0, th.accent);
        p.text(pos2(row.left() + 32.0, row.center().y), Align2::LEFT_CENTER, "Fanctl", theme::semibold(17.0), th.text);

        // temps on the right
        if let Ok(s) = live {
            let mut x = row.right();
            for (id, label) in [("gpu0.core", "GPU"), ("cpu.tctl", "CPU")] {
                if let Some(c) = s.sensors.iter().find(|x| x.id == id).and_then(|x| x.celsius) {
                    let text = format!("{label}  {}", theme::temp(c));
                    let galley = p.layout_no_wrap(text, FontId::proportional(13.0), th.text);
                    let r = Rect::from_min_size(pos2(x - galley.size().x - 20.0, row.center().y - 13.0), vec2(galley.size().x + 20.0, 26.0));
                    p.rect(r, theme::rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
                    p.galley(r.center() - galley.size() / 2.0, galley, th.text);
                    x = r.left() - 6.0;
                }
            }
        } else {
            p.text(pos2(row.right(), row.center().y), Align2::RIGHT_CENTER, "● service not running", FontId::proportional(12.5), th.bad);
        }

        let tabs_w = 300.0;
        let tabs = Rect::from_center_size(row.center(), vec2(tabs_w, 34.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(tabs), |ui| {
            theme::segmented(ui, &th, tabs_w, &["Fans & lighting", "Settings"], &mut self.tab);
        });
    }
}

impl egui_software_backend::App for App {
    fn ui(&mut self, ui: &mut Ui, _backend: &mut egui_software_backend::SoftwareBackend) {
        self.frame(ui);
    }

    fn on_exit(&mut self, _ctx: &egui::Context) {
        if let Some(mut w) = self.wizard.take() {
            w.release();
        }
        self.home.rgb.on_exit();
    }
}

pub fn run() {
    let Some(_one) = sys::SingleInstance::acquire(r"Local\fanctl.window") else {
        if let Some(h) = sys::find_window(sys::MAIN_TITLE) {
            sys::bring_to_front(h);
        }
        return;
    };
    // Opened after "Exit": turn fan control back on, and the tray icon with it.
    let restarted = sys::service_installed() && !sys::service_running() && sys::start_service();
    // Make sure the tray icon is there too (it exits at once if it already runs).
    if restarted || settings::load().start_at_login {
        let _ = sys::spawn_self(&["--tray", "--no-apply"]);
    }
    let config = egui_software_backend::SoftwareBackendAppConfiguration::new().viewport_builder(
        egui::ViewportBuilder::default()
            .with_title(sys::MAIN_TITLE)
            .with_icon(crate::window_icon())
            .with_inner_size([1040.0, 720.0])
            .with_min_inner_size([820.0, 560.0]),
    );
    if let Err(e) = egui_software_backend::run_app_with_software_backend(config, App::new) {
        fanctl_rgb::log::log(&format!("Window ERROR: {e:?}"));
    }
}
