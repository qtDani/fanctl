// SPDX-License-Identifier: GPL-3.0-or-later
//! The tray icon: the only part that stays running (a few MB, no renderer).
//! Left click toggles the quick panel; right click shows a small menu. The icon follows
//! the taskbar's light/dark theme; the tooltip always shows both temperatures. CPU and/or
//! GPU temperatures can also sit on the taskbar as badges (taskbar.rs) and/or float on top
//! of everything (overlay.rs); if the taskbar
//! can't take them, the icon shows the temperature as digits instead.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fanctl_core::config::Config;
use fanctl_core::ipc::{Reply, Request, Snapshot, HISTORY_LEN};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostQuitMessage, SetTimer, TranslateMessage, MSG, WM_TIMER,
};

use crate::flyout::{closed_marker, tick_ms};
use crate::overlay::{self, Content, Overlay};
use crate::settings::Settings;
use crate::readings::{self, History};
use crate::taskbar::{Badges, Card, Layout, Metric, TEMP_COLOR};
use crate::{ipc, settings, sys, theme};

const WHITE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray_white_32.rgba"));
const BLACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray_black_32.rgba"));

fn fan_icon(dark_taskbar: bool) -> Icon {
    Icon::from_rgba(if dark_taskbar { WHITE } else { BLACK }.to_vec(), 32, 32).expect("tray icon")
}

/// The tray's icon size in pixels at the current display scale (16 at 100%).
fn tray_px() -> i32 {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::SM_CXSMICON;
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.clamp(16, 64)
}

/// Digits drawn with GDI (Segoe UI Bold, grayscale anti-aliasing) at the exact tray size,
/// as large as they fit.
fn text_icon(text: &str, dark_taskbar: bool) -> Option<Icon> {
    use windows_sys::Win32::Foundation::{RECT, SIZE};
    use windows_sys::Win32::Graphics::Gdi::*;
    let size = tray_px();
    let wtext: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size;
        bmi.bmiHeader.biHeight = -size; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old_bmp = SelectObject(dc, bmp);
        SetTextColor(dc, 0x00FF_FFFF);
        SetBkMode(dc, TRANSPARENT as _);

        // Largest font whose text fits the icon width.
        let face = sys::wide("Segoe UI");
        let mut font = std::ptr::null_mut();
        let mut height = size + 2;
        while height > size / 2 {
            let f = CreateFontW(-height, 0, 0, 0, FW_BOLD as _, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, (DEFAULT_PITCH | FF_DONTCARE) as _, face.as_ptr());
            let prev = SelectObject(dc, f);
            let mut ext = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(dc, wtext.as_ptr(), wtext.len() as i32, &mut ext);
            if ext.cx <= size {
                font = f;
                break;
            }
            SelectObject(dc, prev);
            DeleteObject(f);
            height -= 1;
        }
        let mut rc = RECT { left: 0, top: 0, right: size, bottom: size };
        let mut buf = wtext.clone();
        DrawTextW(dc, buf.as_mut_ptr(), buf.len() as i32, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        GdiFlush();

        // White-on-black coverage becomes alpha; the color follows the taskbar.
        let px = std::slice::from_raw_parts(bits as *const u8, (size * size * 4) as usize);
        let fg: u8 = if dark_taskbar { 255 } else { 0x1B };
        let mut rgba = Vec::with_capacity(px.len());
        for p in px.chunks_exact(4) {
            let a = p[0].max(p[1]).max(p[2]);
            rgba.extend_from_slice(&[fg, fg, fg, a]);
        }

        SelectObject(dc, old_bmp);
        if !font.is_null() {
            DeleteObject(font);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
        Icon::from_rgba(rgba, size as u32, size as u32).ok()
    }
}

static EXIT: AtomicBool = AtomicBool::new(false);

/// "Exit": closes the window and quick panel and stops the service, which hands every fan
/// back to the BIOS and the graphics driver. Opening Fanctl starts it again.
fn exit_everything() {
    for title in [sys::MAIN_TITLE, sys::FLYOUT_TITLE] {
        if let Some(h) = sys::find_window(title) {
            sys::close_window(h);
        }
    }
    if let Err(e) = sys::stop_service() {
        fanctl_rgb::log::log(&format!("Exit: could not stop the service: {e}"));
    }
}

pub(crate) fn toggle_flyout() {
    if let Some(h) = sys::find_window(sys::FLYOUT_TITLE) {
        sys::close_window(h);
        return;
    }
    // The click that brought us here may have just closed the panel by taking its focus.
    let closed_at = std::fs::read_to_string(closed_marker()).ok().and_then(|s| s.trim().parse::<u64>().ok());
    if closed_at.is_some_and(|t| tick_ms().saturating_sub(t) < 400) {
        return;
    }
    let _ = sys::spawn_self(&["--flyout"]);
}

fn snapshot() -> Option<Snapshot> {
    match ipc::call(&Request::Snapshot) {
        Ok(Reply::Snapshot(s)) => Some(s),
        _ => None,
    }
}

fn sensor(s: &Option<Snapshot>, id: &str) -> Option<f32> {
    s.as_ref()?.sensors.iter().find(|x| x.id == id)?.celsius
}

fn tooltip(s: &Option<Snapshot>) -> String {
    if s.is_none() {
        return "Fanctl · service not running".into();
    }
    let mut parts = vec!["Fanctl".to_owned()];
    if let Some(c) = sensor(s, CPU) {
        parts.push(format!("CPU {}", theme::temp(c)));
    }
    if let Some(g) = sensor(s, GPU) {
        parts.push(format!("GPU {}", theme::temp(g)));
    }
    parts.join(" · ")
}

const CPU: &str = readings::CPU_TEMP;
const GPU: &str = readings::GPU_TEMP;

/// How often the service is asked for readings, and how many of them the overlay's graph
/// holds: 5 minutes.
const POLL: Duration = Duration::from_secs(2);
const GRAPH_SLOTS: usize = HISTORY_LEN;

/// The latest snapshot and fan setup, plus the last 5 minutes of every reading for the graph
/// (kept even while the graph is off, so turning it on shows a history at once).
#[derive(Clone, Default)]
struct Live {
    snap: Option<Snapshot>,
    cfg: Option<Config>,
    history: History,
}

impl Live {
    fn record(&mut self, s: Option<Snapshot>) {
        if let Some(s) = &s {
            self.history.record(s);
        }
        self.snap = s;
    }
}

/// The overlay's cards: one per part, its chosen readings side by side (temperatures in
/// orange, everything else in the accent color). Histories only for graph mode.
fn overlay_cards(ids: &[String], live: &Live, accent: u32, graph: bool) -> Vec<Card> {
    let Some(snap) = &live.snap else { return Vec::new() };
    readings::chosen(ids, snap, live.cfg.as_ref())
        .into_iter()
        .map(|(name, rs)| Card {
            name,
            metrics: rs
                .into_iter()
                .map(|r| Metric {
                    history: if graph { live.history.get(&r.key) } else { Vec::new() },
                    color: if r.temp { TEMP_COLOR } else { accent },
                    label: r.label,
                    value: r.value,
                    scale: r.scale,
                })
                .collect(),
        })
        .collect()
}

/// Puts the readings where the settings say: temperature badges on the taskbar, the overlay,
/// or both. Returns the digits for the tray icon when the taskbar was wanted but couldn't
/// take them.
fn show_temps(badges: &mut Badges, overlay: &mut Overlay, prefs: &Settings, live: &Live, dark: bool) -> Option<String> {
    let (bar, float) = match prefs.temps_as.as_str() {
        "taskbar" => (true, false),
        "overlay" => (false, true),
        "both" => (true, true),
        _ => (false, false),
    };
    // Taskbar badges: "CPU  53°".
    let texts: Vec<String> = if bar {
        let snap = live.snap.as_ref();
        taskbar_readings(&prefs.tray_shows).iter().filter_map(|id| readings::reading(id, snap?, None)).map(|r| format!("{}  {}", r.part, r.value)).collect()
    } else {
        Vec::new()
    };
    let on_taskbar = badges.update(&texts, dark, prefs.rounded, &prefs.taskbar_on);
    let accent = theme::ACCENTS[prefs.accent.min(theme::ACCENTS.len() - 1)].0;
    let shown = if float { overlay_cards(&prefs.overlay_readings, live, accent, prefs.overlay_graph) } else { Vec::new() };
    let content = if prefs.overlay_graph { Content::Graphs(shown, GRAPH_SLOTS) } else { Content::Numbers(shown) };
    let layout = if prefs.overlay_column { Layout::Column } else { Layout::Row };
    overlay.update(content, layout, prefs.rounded, prefs.overlay_opacity, prefs.overlay_size);
    if on_taskbar { None } else { icon_text(&prefs.tray_shows, &live.snap) }
}

/// The taskbar badges' readings: "cpu", "gpu" or "both" temperatures.
fn taskbar_readings(shows: &str) -> &'static [&'static str] {
    match shows {
        "cpu" => &["cpu.temp"],
        "gpu" => &["gpu.temp"],
        _ => &["cpu.temp", "gpu.temp"],
    }
}

/// Digits for the icon when the badges can't be shown.
fn icon_text(shows: &str, s: &Option<Snapshot>) -> Option<String> {
    let id = if shows == "gpu" { GPU } else { CPU };
    sensor(s, id).map(|c| format!("{:.0}", theme::temp_val(c)))
}

pub fn run(apply_rgb: bool) {
    let Some(_one) = sys::SingleInstance::acquire(r"Local\fanctl.tray") else { return };
    // Per-monitor DPI awareness, so temperature digits are drawn at the tray's real size.
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let prefs = settings::load();
    prefs.apply_prefs();
    // Keep the login entry pointing at this copy (e.g. after the installer moved it).
    sys::set_autostart(prefs.start_at_login);
    if apply_rgb && prefs.rgb_at_login {
        // At login the USB controller and the NVIDIA driver may need a moment; apply waits for them.
        std::thread::spawn(|| settings::apply_saved_rgb(true));
    }

    let open = MenuItem::new("Open Fanctl", true, None);
    let lighting = MenuItem::new("Lighting", true, None);
    let prefs_item = MenuItem::new("Settings", true, None);
    let quit = MenuItem::new("Hide icon", true, None);
    let exit = MenuItem::new("Exit (fans back to BIOS)", true, None);
    // Listed only while the overlay is on (see the timer below).
    let pin = CheckMenuItem::new("Pin the overlay", true, false, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[&open, &lighting, &prefs_item, &PredefinedMenuItem::separator(), &quit, &exit]);
    let (open_id, lighting_id, prefs_id, quit_id, exit_id, pin_id) =
        (open.id().clone(), lighting.id().clone(), prefs_item.id().clone(), quit.id().clone(), exit.id().clone(), pin.id().clone());

    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == open_id {
            let _ = sys::spawn_self(&[]);
        } else if e.id == lighting_id {
            let _ = sys::spawn_self(&["--tab=rgb"]);
        } else if e.id == prefs_id {
            let _ = sys::spawn_self(&["--tab=settings"]);
        } else if e.id == quit_id {
            // Only the icon goes away; the service keeps controlling the fans.
            unsafe { PostQuitMessage(0) };
        } else if e.id == pin_id {
            overlay::set_pinned(!overlay::pinned());
        } else if e.id == exit_id {
            // Everything stops (after the loop, once the badges are gone); opening Fanctl
            // again turns it back on.
            EXIT.store(true, Ordering::Relaxed);
            unsafe { PostQuitMessage(0) };
        }
    }));
    TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            toggle_flyout();
        }
    }));

    // The service is polled on its own thread: this thread owns the taskbar badges, which
    // share Explorer's input queue, so it must never wait on anything.
    // When the service (re)appears, its history and the fan setup are fetched too; the fan
    // setup is refreshed now and then (its group names show on the overlay).
    let latest: Arc<Mutex<Live>> = Arc::default();
    let poll = {
        let latest = latest.clone();
        let mut connected = false;
        let mut cfg_at = 0u32;
        move || {
            let s = snapshot();
            let fresh = (s.is_some() && !connected).then(History::fetch).flatten();
            let cfg = (s.is_some() && (!connected || cfg_at % 15 == 0)).then(|| ipc::get_config().ok()).flatten();
            cfg_at = cfg_at.wrapping_add(1);
            connected = s.is_some();
            let mut l = latest.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(h) = fresh {
                l.history = h;
            }
            if cfg.is_some() {
                l.cfg = cfg;
            }
            l.record(s);
        }
    };
    let mut poll = poll;
    poll();
    std::thread::spawn(move || loop {
        std::thread::sleep(POLL);
        poll();
    });
    let current = || latest.lock().unwrap_or_else(|e| e.into_inner()).clone();

    let live = current();
    let mut dark = theme::taskbar_is_dark();
    let mut badges = Badges::new();
    let mut overlay = Overlay::new();
    let mut shown = show_temps(&mut badges, &mut overlay, &prefs, &live, dark);
    let mut tip = tooltip(&live.snap);
    let first = shown.as_deref().and_then(|t| text_icon(t, dark)).unwrap_or_else(|| fan_icon(dark));
    let mut pin_listed = false;
    let sync_pin = |listed: &mut bool, prefs: &Settings| {
        let want = matches!(prefs.temps_as.as_str(), "overlay" | "both");
        if want != *listed {
            let _ = if want { menu.insert(&pin, 3) } else { menu.remove(&pin) };
            *listed = want;
        }
        if want {
            pin.set_checked(overlay::pinned());
        }
    };
    sync_pin(&mut pin_listed, &prefs);
    let Ok(tray) = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_menu_on_left_click(false)
        .with_tooltip(&tip)
        .with_icon(first)
        .build()
    else {
        return;
    };

    // Every second: follow the taskbar (theme, position, Explorer restarts) and the settings,
    // and show the latest temperatures.
    unsafe { SetTimer(std::ptr::null_mut(), 0, 1000, None) };
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        if msg.message == WM_TIMER && msg.hwnd.is_null() {
            let prefs = settings::load();
            prefs.apply_prefs();
            let live = current();
            let now_dark = theme::taskbar_is_dark();
            let text = show_temps(&mut badges, &mut overlay, &prefs, &live, now_dark);
            sync_pin(&mut pin_listed, &prefs);
            if now_dark != dark || text != shown {
                dark = now_dark;
                shown = text;
                let icon = shown.as_deref().and_then(|t| text_icon(t, dark)).unwrap_or_else(|| fan_icon(dark));
                let _ = tray.set_icon(Some(icon));
            }
            let now_tip = tooltip(&live.snap);
            if now_tip != tip {
                tip = now_tip;
                let _ = tray.set_tooltip(Some(&tip));
            }
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(badges);
    drop(overlay);
    if EXIT.load(Ordering::Relaxed) {
        exit_everything();
    }
    drop(tray);
    std::thread::sleep(Duration::from_millis(50));
}

#[cfg(test)]
mod preview {
    //! The overlay with every reading, offscreen: `cargo test -p fanctl-ui overlay_png -- --ignored`.
    use super::*;
    use crate::dashboard::preview::{snapshot, write_bmp};
    use crate::taskbar::{render_cards, render_tags};

    fn save(path: &str, img: Option<(i32, i32, Vec<u8>)>) {
        let (w, h, bgra) = img.expect("rendered");
        // Premultiplied BGRA over the window background, as it would show on a dark game.
        let px: Vec<[u8; 4]> = bgra.chunks_exact(4).map(|p| {
            let a = p[3] as f32 / 255.0;
            let bg = 70.0 * (1.0 - a);
            [(p[2] as f32 + bg) as u8, (p[1] as f32 + bg) as u8, (p[0] as f32 + bg) as u8, 255]
        }).collect();
        write_bmp(path, w as usize, h as usize, &px);
    }

    #[test]
    #[ignore]
    fn overlay_png() {
        let (snap, history) = snapshot();
        let cfg = Config::load(std::path::Path::new(r"C:\ProgramData\fanctl\config.toml")).ok();
        let live = Live { snap: Some(snap.clone()), cfg: cfg.clone(), history };
        let dir = std::env::var("PREVIEW_DIR").unwrap_or_else(|_| ".".into());
        let all: Vec<String> = readings::choices(Some(&snap), cfg.as_ref()).into_iter().flat_map(|(_, v)| v.into_iter().map(|(id, _)| id)).collect();
        let some: Vec<String> = ["cpu.temp", "cpu.load", "gpu.temp", "gpu.load", "ram", "disk.temp", "disk.active", "net.down", "net.up"].map(String::from).to_vec();
        let accent = theme::ACCENTS[0].0;
        save(&format!("{dir}/ov_all_column.bmp"), render_cards(&overlay_cards(&all, &live, accent, true), GRAPH_SLOTS, 100, true, 1.0, Layout::Column));
        save(&format!("{dir}/ov_some_row.bmp"), render_cards(&overlay_cards(&some, &live, accent, true), GRAPH_SLOTS, 100, true, 1.0, Layout::Row));
        save(&format!("{dir}/ov_tags.bmp"), render_tags(&overlay_cards(&all, &live, accent, false), 100, true, 1.0, Layout::Column));
    }
}
