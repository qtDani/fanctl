// SPDX-License-Identifier: GPL-3.0-or-later
//! fanctl — fan curves and RGB, without a browser engine.
//!
//!   fanctl.exe              the main window (fans, RGB, settings; setup wizard on first run)
//!   fanctl.exe --tray       the tray icon (autostart entry): a few MB, opens the others on click
//!   fanctl.exe --flyout     the quick panel above the taskbar; closes when it loses focus
//!   fanctl.exe --apply-rgb  apply the saved RGB colors and exit
//!   fanctl.exe --preset=quiet|balanced|performance  put every fan on that preset and exit
//!
//! Each window is its own short-lived process, so nothing heavy stays in memory
//! while no window is open. Fan control itself is done by fanctl-service.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod curve;
mod dashboard;
mod fans;
mod home;
mod flyout;
mod ipc;
mod monitors;
mod overlay;
mod prefs;
mod profiles;
mod readings;
mod rgb;
mod settings;
mod sys;
mod sysinfo;
mod taskbar;
mod theme;
mod titlebar;
mod tray;
mod winplace;
mod wizard;

pub const WINDOW_ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/window_64.rgba"));

pub fn window_icon() -> egui::IconData {
    egui::IconData { rgba: WINDOW_ICON.to_vec(), width: 64, height: 64 }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);
    if has("--tray") {
        tray::run(!has("--no-apply"));
    } else if has("--flyout") {
        flyout::run();
    } else if let Some(name) = args.iter().find_map(|a| a.strip_prefix("--preset=")) {
        std::process::exit(match apply_preset(name) {
            Ok(()) => 0,
            Err(e) => {
                fanctl_rgb::log::log(&format!("Preset ERROR: {e}"));
                1
            }
        });
    } else if has("--apply-rgb") {
        let errors = settings::apply_saved_rgb(true);
        std::process::exit(if errors.is_empty() { 0 } else { 1 });
    } else {
        app::run();
    }
}

/// `--preset=…`: the same as Settings → Fan control → "Apply a preset to every fan".
fn apply_preset(name: &str) -> Result<(), String> {
    let (profile, _, _) = profiles::PROFILES.iter().find(|(_, n, _)| n.eq_ignore_ascii_case(name)).ok_or_else(|| format!("unknown preset `{name}`"))?;
    let snap = match ipc::call(&fanctl_core::ipc::Request::Snapshot).map_err(|e| e.to_string())? {
        fanctl_core::ipc::Reply::Snapshot(s) => s,
        other => return Err(format!("unexpected reply {other:?}")),
    };
    let cfg = ipc::get_config().map_err(|e| e.to_string())?;
    ipc::set_config(fans::with_preset(&cfg, *profile, fans::gpu_present(&snap))).map_err(|e| e.to_string())
}
