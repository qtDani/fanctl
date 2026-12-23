// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-user app settings (look, startup, RGB colors) in %APPDATA%\fanctl\settings.txt.
//! Same key=value format as Duce's settings.txt, plus fanctl's own keys.
//! Fan curves are NOT here: they belong to the service (C:\ProgramData\fanctl\config.toml).
use fanctl_rgb::log::{dir, log};

pub const MAX_CUSTOM_THEMES: usize = 6;

#[derive(Clone, PartialEq)]
pub struct RgbTheme {
    pub name: String,
    pub fans: u32,
    pub gpu: u32,
}

/// A color of -1 means fanctl has never set that controller, so it is left alone.
#[derive(Clone)]
pub struct Settings {
    pub fans_rgb: i32,
    pub gpu_rgb: i32,
    pub select_fans: bool,
    pub select_gpu: bool,
    pub brightness: i32,
    pub theme_mode: String,
    pub accent: usize,
    /// Rounded corners like Windows 11 (default), or square like Windows 10.
    pub rounded: bool,
    /// Start the tray icon with Windows.
    pub start_at_login: bool,
    /// Re-apply the saved RGB colors at login.
    pub rgb_at_login: bool,
    /// The window opens where, and as large as, it was last left (the place itself is in
    /// window.txt, see winplace.rs).
    pub remember_window: bool,
    /// UI size in percent (90, 100, 110, 125).
    pub ui_scale: u32,
    /// Show temperatures in °F (curves are still stored in °C).
    pub fahrenheit: bool,
    /// Which temperatures the taskbar badges show: "cpu", "gpu" or "both".
    pub tray_shows: String,
    /// Which taskbars get the temperature badges: "main", "others", "all" or
    /// "pick:<monitor>|<monitor>…" (see monitors.rs).
    pub taskbar_on: String,
    /// Where the readings go: "off", "taskbar", "overlay" or "both".
    pub temps_as: String,
    /// The overlay's background opacity in percent (30-100, solid by default) and size in
    /// percent (100, 125, 150).
    /// Where it is, and whether it's pinned, is in overlay.txt (see overlay.rs).
    pub overlay_opacity: u32,
    pub overlay_size: u32,
    /// The overlay shows a small graph per reading instead of just the numbers.
    pub overlay_graph: bool,
    /// What the overlay shows: ids from `readings::choices`.
    pub overlay_readings: Vec<String>,
    /// The overlay's badges or cards are stacked instead of side by side.
    pub overlay_column: bool,
    pub custom_themes: Vec<RgbTheme>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            fans_rgb: -1,
            gpu_rgb: -1,
            select_fans: true,
            select_gpu: true,
            brightness: 100,
            theme_mode: "system".into(),
            accent: 0,
            rounded: true,
            start_at_login: true,
            rgb_at_login: true,
            remember_window: true,
            ui_scale: 100,
            fahrenheit: false,
            tray_shows: "both".into(),
            taskbar_on: "main".into(),
            temps_as: "off".into(),
            overlay_opacity: 100,
            overlay_size: 100,
            overlay_graph: false,
            overlay_readings: vec!["cpu.temp".into(), "gpu.temp".into()],
            overlay_column: false,
            custom_themes: Vec::new(),
        }
    }
}

/// Saved colors stay as picked; brightness only dims what gets sent to the lights.
pub fn dim(rgb: i32, brightness: i32) -> i32 {
    if rgb < 0 {
        return -1;
    }
    let f = |c: i32| c * brightness / 100;
    f(rgb >> 16 & 255) << 16 | f(rgb >> 8 & 255) << 8 | f(rgb & 255)
}

fn path() -> std::path::PathBuf {
    dir().join("settings.txt")
}

fn hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim(), 16).ok().map(|v| v & 0xFFFFFF)
}

fn color(s: &str) -> Option<i32> {
    if s == "none" { Some(-1) } else { hex(s).map(|v| v as i32) }
}

pub fn load() -> Settings {
    let mut s = Settings::default();
    let Ok(text) = std::fs::read_to_string(path()) else { return s };
    let mut readings = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let good = match key {
            "fans" => color(value).map(|v| s.fans_rgb = v).is_some(),
            "gpu" => color(value).map(|v| s.gpu_rgb = v).is_some(),
            "selectFans" => { s.select_fans = value == "1"; true }
            "selectGpu" => { s.select_gpu = value == "1"; true }
            // The old color themes map to light or dark.
            "theme" => { s.theme_mode = match value { "system" => "system", "light" | "sand" => "light", _ => "dark" }.into(); true }
            "accent" => value.parse::<usize>().map(|v| s.accent = v.min(4)).is_ok(),
            "brightness" => value.parse::<i32>().map(|v| s.brightness = v.clamp(0, 100)).is_ok(),
            "startAtLogin" => { s.start_at_login = value == "1"; true }
            "rgbAtLogin" => { s.rgb_at_login = value == "1"; true }
            "rememberWindow" => { s.remember_window = value == "1"; true }
            // "corners" (v0.1) always held "square", the old default, so it's ignored.
            "cornerStyle" => { s.rounded = value != "square"; true }
            "uiScale" => value.parse::<u32>().map(|v| s.ui_scale = v.clamp(80, 150)).is_ok(),
            "tempUnit" => { s.fahrenheit = value == "f"; true }
            // "icon" (up to 0.2.1) meant no temperatures anywhere.
            "trayShows" => { if ["icon", "cpu", "gpu", "both"].contains(&value) { s.tray_shows = value.into(); } true }
            "taskbarOn" => { if ["main", "others", "all"].contains(&value) || value.starts_with("pick:") { s.taskbar_on = value.into(); } true }
            "tempsAs" => { if ["off", "taskbar", "overlay", "both"].contains(&value) { s.temps_as = value.into(); } true }
            "overlayOpacity" => value.parse::<u32>().map(|v| s.overlay_opacity = v.clamp(30, 100)).is_ok(),
            "overlaySize" => value.parse::<u32>().map(|v| s.overlay_size = v.clamp(100, 150)).is_ok(),
            "overlayShows" => { s.overlay_graph = value == "graph"; true }
            "overlayReadings" => { readings = Some(value.split(',').filter(|r| crate::readings::valid_id(r)).map(str::to_owned).collect()); true }
            "overlayLayout" => { s.overlay_column = value == "column"; true }
            "rgbTheme" if s.custom_themes.len() < MAX_CUSTOM_THEMES => {
                let parts: Vec<&str> = value.split('|').collect();
                match (parts.len() == 3, parts.get(1).and_then(|p| hex(p)), parts.get(2).and_then(|p| hex(p))) {
                    (true, Some(fans), Some(gpu)) if !parts[0].trim().is_empty() => {
                        s.custom_themes.push(RgbTheme { name: parts[0].trim().into(), fans, gpu });
                        true
                    }
                    _ => false,
                }
            }
            _ => true,
        };
        if !good {
            log(&format!("Ignored bad setting: {line}"));
        }
    }
    // Before 0.2.2 the overlay showed the taskbar's temperatures, and "icon" turned them off.
    if s.tray_shows == "icon" || !text.contains("trayShows=") {
        s.tray_shows = "both".into();
        s.temps_as = "off".into();
    } else if !text.contains("tempsAs=") {
        s.temps_as = "taskbar".into();
    }
    s.overlay_readings = readings.unwrap_or_else(|| match s.tray_shows.as_str() {
        "cpu" => vec!["cpu.temp".into()],
        "gpu" => vec!["gpu.temp".into()],
        _ => vec!["cpu.temp".into(), "gpu.temp".into()],
    });
    s
}

const CRLF: &str = "\r\n";

static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn save(s: &Settings) {
    let c = |v: i32| if v < 0 { "none".to_string() } else { format!("{v:06X}") };
    let b = |v: bool| if v { "1" } else { "0" };
    let mut text = format!(
        "fans={}\r\ngpu={}\r\nselectFans={}\r\nselectGpu={}\r\ntheme={}\r\naccent={}\r\nbrightness={}\r\nstartAtLogin={}\r\nrgbAtLogin={}\r\ncornerStyle={}\r\nuiScale={}\r\ntempUnit={}\r\ntrayShows={}\r\n",
        c(s.fans_rgb), c(s.gpu_rgb), b(s.select_fans), b(s.select_gpu), s.theme_mode, s.accent, s.brightness,
        b(s.start_at_login), b(s.rgb_at_login), if s.rounded { "rounded" } else { "square" }, s.ui_scale,
        if s.fahrenheit { "f" } else { "c" }, s.tray_shows
    );
    let (opacity, size) = (s.overlay_opacity.to_string(), s.overlay_size.to_string());
    for (k, v) in [("taskbarOn", s.taskbar_on.as_str()), ("tempsAs", s.temps_as.as_str()), ("overlayOpacity", &opacity), ("overlaySize", &size), ("overlayShows", if s.overlay_graph { "graph" } else { "numbers" }), ("overlayReadings", &s.overlay_readings.join(",")), ("overlayLayout", if s.overlay_column { "column" } else { "row" }), ("rememberWindow", b(s.remember_window))] {
        text += &format!("{k}={v}");
        text += CRLF;
    }
    for t in &s.custom_themes {
        text += &format!("rgbTheme={}|{:06X}|{:06X}\r\n", t.name, t.fans, t.gpu);
    }
    // Write then swap, so a power cut mid-save can't leave a damaged settings file.
    let _held = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = path().with_extension("txt.tmp");
    if let Err(e) = std::fs::write(&temp, text).and_then(|_| std::fs::rename(&temp, path())) {
        log(&format!("Could not save settings: {e}"));
    }
}

/// Applies each controller's saved color (dimmed). Returns the errors; empty = success.
pub fn apply_saved_rgb(wait: bool) -> String {
    let s = load();
    let mut errors = String::new();
    if s.fans_rgb >= 0 {
        errors += &fanctl_rgb::hw::apply(dim(s.fans_rgb, s.brightness) as u32, true, false, wait);
    }
    if s.gpu_rgb >= 0 {
        errors += &fanctl_rgb::hw::apply(dim(s.gpu_rgb, s.brightness) as u32, false, true, wait);
    }
    errors
}

impl Settings {
    /// Pushes the display preferences (corners, units) to the theme module.
    pub fn apply_prefs(&self) {
        crate::theme::set_prefs(self.rounded, self.fahrenheit);
    }
}
