// SPDX-License-Identifier: GPL-3.0-or-later
//! Look and shared widgets. Palettes, accents and most widgets come from Duce's ui.rs,
//! so fanctl and Duce look like one family.
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui};

use crate::sys::wide;

pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub bg: u32,
    pub surface: u32,
    pub field: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub good: u32,
    pub bad: u32,
}

#[rustfmt::skip]
pub const PALETTES: [Palette; 7] = [
    Palette { id: "light",    name: "Light",      dark: false, bg: 0xF5F5F7, surface: 0xFFFFFF, field: 0xFFFFFF, border: 0xC9C9CF, text: 0x1C1C1E, muted: 0x62626A, good: 0x147A42, bad: 0xC62828 },
    Palette { id: "dark",     name: "Dark",       dark: true,  bg: 0x1C1C1E, surface: 0x2A2A2D, field: 0x333337, border: 0x48484D, text: 0xF2F2F4, muted: 0xA8A8AF, good: 0x6EDC9A, bad: 0xFF8A80 },
    Palette { id: "black",    name: "Black",      dark: true,  bg: 0x000000, surface: 0x141416, field: 0x1C1C1F, border: 0x3A3A3F, text: 0xF5F5F5, muted: 0xA0A0A8, good: 0x6EDC9A, bad: 0xFF8A80 },
    Palette { id: "midnight", name: "Midnight",   dark: true,  bg: 0x0F172A, surface: 0x1E293B, field: 0x273449, border: 0x475569, text: 0xF1F5F9, muted: 0xA3B1C6, good: 0x6EE7A8, bad: 0xFCA5A5 },
    Palette { id: "forest",   name: "Forest",     dark: true,  bg: 0x14201A, surface: 0x1E2E26, field: 0x27392F, border: 0x47604F, text: 0xEAF3EC, muted: 0xA5BBAB, good: 0x7FE0A0, bad: 0xFF9C8F },
    Palette { id: "plum",     name: "Plum",       dark: true,  bg: 0x1F1626, surface: 0x2D2136, field: 0x382A43, border: 0x5A4868, text: 0xF3ECF7, muted: 0xB8A9C2, good: 0x7FE0A0, bad: 0xFF9C8F },
    Palette { id: "sand",     name: "Sand",       dark: false, bg: 0xF6F1E7, surface: 0xFFFBF2, field: 0xFFFBF2, border: 0xD3C8B2, text: 0x2B2418, muted: 0x6B5F4B, good: 0x1F6B3A, bad: 0xB3261E },
];

pub const ACCENTS: [(u32, &str); 5] =
    [(0x3B82F6, "Blue"), (0x8B5CF6, "Purple"), (0x22C55E, "Green"), (0xF97316, "Orange"), (0xEC4899, "Pink")];

// ---------------------------------------------------------------- display preferences
// Process-wide, set from settings.txt at startup and whenever the user changes them.
use std::sync::atomic::{AtomicBool, Ordering};
static ROUNDED: AtomicBool = AtomicBool::new(false);
static FAHRENHEIT: AtomicBool = AtomicBool::new(false);

pub fn set_prefs(rounded: bool, fahrenheit: bool) {
    ROUNDED.store(rounded, Ordering::Relaxed);
    FAHRENHEIT.store(fahrenheit, Ordering::Relaxed);
}

pub fn rounded() -> bool {
    ROUNDED.load(Ordering::Relaxed)
}

/// Corner radius for controls: square (Windows 10 look, the default) or rounded.
pub fn rad() -> f32 {
    if rounded() { 6.0 } else { 0.0 }
}

/// Corner radius for cards and panels.
pub fn rad_card() -> f32 {
    if rounded() { 10.0 } else { 0.0 }
}

/// A temperature value in the chosen unit (stored values are always °C).
pub fn temp_val(c: f32) -> f32 {
    if FAHRENHEIT.load(Ordering::Relaxed) { c * 9.0 / 5.0 + 32.0 } else { c }
}

/// "52°" or "126°F".
pub fn temp(c: f32) -> String {
    if FAHRENHEIT.load(Ordering::Relaxed) { format!("{:.0}°F", temp_val(c)) } else { format!("{c:.0}°") }
}

/// The app icon (the white swirl from assets/icon.svg), tinted, in a square of `size`.
pub fn fan_icon(p: &egui::Painter, center: Pos2, size: f32, tint: Color32) {
    let id = egui::Id::new("fanctl-icon-texture");
    let tex = p.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
        let img = egui::ColorImage::from_rgba_unmultiplied([64, 64], crate::WINDOW_ICON);
        let t = p.ctx().load_texture("fanctl-icon", img, egui::TextureOptions::LINEAR);
        p.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    p.image(tex.id(), Rect::from_center_size(center, vec2(size, size)), uv, tint);
}

pub fn st(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

pub fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The colors in use right now, resolved from the chosen palette and accent.
#[derive(Clone, Copy)]
pub struct Th {
    pub dark: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub field: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub good: Color32,
    pub bad: Color32,
    pub accent: Color32,
    /// Second accent for live markers (teal).
    pub live: Color32,
}

fn reg_dword(name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut value = 0u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    } == 0;
    ok.then_some(value)
}

/// Apps use dark mode.
pub fn system_is_dark() -> bool {
    reg_dword("AppsUseLightTheme") == Some(0)
}

/// The taskbar uses dark mode (it can differ from apps).
pub fn taskbar_is_dark() -> bool {
    reg_dword("SystemUsesLightTheme") != Some(1)
}

fn palette_for(mode: &str) -> &'static Palette {
    let id = if mode == "system" { if system_is_dark() { "dark" } else { "light" } } else { mode };
    PALETTES.iter().find(|p| p.id == id).unwrap_or(&PALETTES[1])
}

pub fn resolve(mode: &str, accent: usize) -> Th {
    let p = palette_for(mode);
    Th {
        dark: p.dark,
        bg: rgb(p.bg),
        surface: rgb(p.surface),
        field: rgb(p.field),
        border: rgb(p.border),
        text: rgb(p.text),
        muted: rgb(p.muted),
        good: rgb(p.good),
        bad: rgb(p.bad),
        accent: rgb(ACCENTS[accent.min(ACCENTS.len() - 1)].0),
        live: if p.dark { rgb(0x2DD4BF) } else { rgb(0x0D9488) },
    }
}

pub fn apply_style(ctx: &egui::Context, th: &Th) {
    let mut v = if th.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = th.bg;
    v.window_fill = th.surface;
    v.extreme_bg_color = th.field;
    v.faint_bg_color = th.surface;
    v.override_text_color = Some(th.text);
    v.selection.bg_fill = th.accent;
    v.selection.stroke = st(1.0, Color32::WHITE);
    v.slider_trailing_fill = true;
    v.text_cursor.stroke = st(1.5, th.accent);
    let r = CornerRadius::same(rad() as u8);
    for (w, fill, stroke) in [
        (&mut v.widgets.noninteractive, th.bg, th.border),
        (&mut v.widgets.inactive, th.field, th.border),
        (&mut v.widgets.hovered, th.field, th.accent),
        (&mut v.widgets.active, th.field, th.accent),
        (&mut v.widgets.open, th.field, th.accent),
    ] {
        w.corner_radius = r;
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = st(1.0, stroke);
        w.fg_stroke = st(1.0, th.text);
        w.expansion = 0.0;
    }
    v.window_corner_radius = CornerRadius::same(rad_card() as u8);
    v.menu_corner_radius = CornerRadius::same(rad() as u8);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.button_padding = vec2(10.0, 5.0);
        use egui::TextStyle::*;
        s.text_styles.insert(Body, FontId::proportional(14.0));
        s.text_styles.insert(Button, FontId::proportional(14.0));
        s.text_styles.insert(Small, FontId::proportional(12.0));
        s.text_styles.insert(Heading, FontId::proportional(18.0));
    });
}

pub fn load_fonts(ctx: &egui::Context) {
    // Segoe UI, Windows' own font, when it's there; egui's built-in fonts stay as a fallback.
    let mut fonts = egui::FontDefinitions::default();
    for (name, file) in [("segoe", r"C:\Windows\Fonts\segoeui.ttf"), ("segoe-semibold", r"C:\Windows\Fonts\seguisb.ttf")] {
        if let Ok(bytes) = std::fs::read(file) {
            fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        }
    }
    if fonts.font_data.contains_key("segoe") {
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    if fonts.font_data.contains_key("segoe-semibold") {
        fonts.families.insert(egui::FontFamily::Name("semibold".into()), vec!["segoe-semibold".into(), "segoe".into()]);
    } else {
        fonts.families.insert(egui::FontFamily::Name("semibold".into()), fonts.families[&egui::FontFamily::Proportional].clone());
    }
    ctx.set_fonts(fonts);
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("semibold".into()))
}

// ---------------------------------------------------------------- widgets
pub fn draw_knob(p: &egui::Painter, at: Pos2, color: Color32) {
    p.circle_filled(at, 8.0, color);
    p.circle_stroke(at, 8.0, st(2.5, Color32::WHITE));
    p.circle_stroke(at, 9.5, st(1.0, Color32::from_black_alpha(140)));
}

/// Tabs as one pill with the selected part filled. Returns true when the selection changed.
pub fn segmented(ui: &mut Ui, th: &Th, width: f32, items: &[&str], selected: &mut usize) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect(rect, rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
    let w = rect.width() / items.len() as f32;
    let mut changed = false;
    for (i, name) in items.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + w * i as f32, rect.top()), vec2(w, rect.height())).shrink(3.0);
        let resp = ui.interact(r, ui.id().with(("seg", items.len(), i, *name)), Sense::click());
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let on = *selected == i;
        if on {
            ui.painter().rect_filled(r, rad(), th.accent);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, rad(), th.field);
        }
        let color = if on { Color32::WHITE } else { th.text };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *name, FontId::proportional(14.0), color);
    }
    changed
}

pub fn swatch(ui: &mut Ui, th: &Th, size: f32, c: u32, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let p = ui.painter();
    let inner = rect.shrink(3.0);
    p.rect(inner, rad(), rgb(c), st(1.0, th.border), StrokeKind::Inside);
    if selected {
        p.rect_stroke(rect.shrink(0.5), rad(), st(2.0, th.accent), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_stroke(rect.shrink(0.5), rad(), st(1.0, th.muted), StrokeKind::Inside);
    }
    resp.on_hover_text(format!("#{c:06X}"))
}

pub fn accent_button(ui: &mut Ui, th: &Th, text: &str, w: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    let fill = if resp.hovered() { th.accent.gamma_multiply(0.85) } else { th.accent };
    ui.painter().rect_filled(rect, rad(), fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Like `accent_button` but sized to its text and disable-able.
pub fn primary(ui: &mut Ui, th: &Th, text: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::WHITE);
    let w = galley.size().x + 28.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), sense);
    let base = if enabled { th.accent } else { th.accent.gamma_multiply(0.4) };
    let fill = if enabled && resp.hovered() { base.gamma_multiply(0.85) } else { base };
    ui.painter().rect_filled(rect, rad(), fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Returns true when the switch was flipped.
pub fn toggle_row(ui: &mut Ui, th: &Th, title: &str, sub: &str, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let p = ui.painter();
    p.text(pos2(rect.left(), rect.top() + 13.0), Align2::LEFT_CENTER, title, FontId::proportional(14.0), th.text);
    p.text(pos2(rect.left(), rect.top() + 32.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), th.muted);
    toggle_switch(ui, th, resp.id, pos2(rect.right() - 20.0, rect.center().y), *on);
    resp.clicked()
}

pub fn toggle_switch(ui: &Ui, th: &Th, id: egui::Id, center: Pos2, on: bool) {
    let t = ui.ctx().animate_bool(id, on);
    let track = Rect::from_center_size(center, vec2(38.0, 22.0));
    let fill = if on { th.accent } else { th.field };
    let p = ui.painter();
    p.rect(track, 11.0, fill, st(1.0, if on { th.accent } else { th.border }), StrokeKind::Inside);
    let x = egui::lerp(track.left() + 11.0..=track.right() - 11.0, t);
    p.circle_filled(pos2(x, track.center().y), 8.0, if on { Color32::WHITE } else { th.muted });
}

/// A small rounded toggle chip, e.g. sensor choices.
pub fn chip(ui: &mut Ui, th: &Th, text: &str, on: bool) -> Response {
    let font = FontId::proportional(12.5);
    let color = if on { th.text } else { th.muted };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let size = vec2(galley.size().x + 20.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if on { th.accent.gamma_multiply(0.22) } else if resp.hovered() { th.field } else { th.surface };
    let stroke = if on { st(1.0, th.accent) } else { st(1.0, th.border) };
    ui.painter().rect(rect, rad(), fill, stroke, StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A card: surface fill, thin border, rounded.
pub fn card(th: &Th) -> egui::Frame {
    egui::Frame::new().fill(th.surface).stroke(st(1.0, th.border)).corner_radius(rad_card()).inner_margin(12)
}

pub fn muted(ui: &mut Ui, th: &Th, text: &str) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).color(th.muted).small()).wrap())
}

