// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard tab: a card per part (CPU, graphics card, memory, each disk, network,
//! motherboard) and the fans along the bottom. Like the overlay, temperatures are orange on
//! the left and load is in the accent color on the right, each with the last five minutes.
use egui::text::{LayoutJob, TextWrapping};
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui};
use fanctl_core::config::Config;
use fanctl_core::ipc::{Snapshot, HISTORY_EVERY_MS, HISTORY_LEN};

use crate::fans::group_state;
use crate::readings::{self, bits_rate, bytes_rate, gb, size, History, Scale, CPU_TEMP, TEMP_SCALE};
use crate::sysinfo::{self, SysInfo};
use crate::theme::{self, rgb, st, Th};

const GAP: f32 = 10.0;
const PAD: f32 = 14.0;
/// Card height without its graph and footer: padding, header, label, big number, spacing.
const FIXED: f32 = 100.0;
const FACT_H: f32 = 19.0;
const BAR_H: f32 = 27.0;
const TILE_H: f32 = 62.0;

/// The empty part of a bar.
fn track(th: &Th) -> Color32 {
    if th.dark { th.field.gamma_multiply(1.6) } else { th.border }
}

/// The orange temperatures use (a deeper one on light backgrounds).
pub fn temp_color(th: &Th) -> Color32 {
    if th.dark { rgb(0xF59E0B) } else { rgb(0xC26A05) }
}

pub struct Dashboard {
    info: SysInfo,
}

/// One value on a card: label, big number and unit, and the graph under it.
struct Col {
    label: &'static str,
    num: String,
    unit: String,
    /// Shown after the number in small text, e.g. "of 31.1 GB · 45%".
    after: String,
    color: Color32,
    key: String,
    scale: Scale,
    /// Stored value → shown value, so the grid lands on round numbers (8: bytes as bits).
    factor: f32,
    /// How a past value is written when hovering the graph.
    fmt: fn(f32) -> String,
    tip: Option<String>,
}

enum Footer {
    /// Two label/value pairs side by side.
    Facts([(String, String); 2]),
    /// A drive's used space: "C:", "264 GB used of 3.6 TB", the bar and the percentage.
    Space { label: String, text: String, frac: f32 },
}

impl Footer {
    fn height(&self) -> f32 {
        match self {
            Footer::Facts(_) => FACT_H,
            Footer::Space { .. } => BAR_H,
        }
    }
}

enum Body {
    Cols(Vec<Col>),
    /// One line per sensor (the motherboard's): name, a small graph, the temperature.
    Rows(Vec<Row>),
}

struct Row {
    label: String,
    value: String,
    key: String,
}

struct Card {
    name: &'static str,
    model: String,
    body: Body,
    footer: Vec<Footer>,
}

impl Card {
    fn footer_h(&self) -> f32 {
        self.footer.iter().map(Footer::height).sum()
    }

    fn min_h(&self) -> f32 {
        match &self.body {
            Body::Cols(_) => FIXED + self.footer_h() + 44.0,
            Body::Rows(r) => 44.0 + r.len() as f32 * 24.0 + 8.0,
        }
    }
}

struct Tile {
    name: String,
    rpm: Option<f32>,
    duty: Option<f32>,
}

const DASH: &str = "—";

fn or_dash(v: Option<String>) -> String {
    v.unwrap_or_else(|| DASH.into())
}

fn fmt_temp(v: f32) -> String {
    theme::temp(v)
}
fn fmt_pct(v: f32) -> String {
    format!("{v:.0}%")
}
fn fmt_gb(v: f32) -> String {
    format!("{:.1} GB", gb(v as f64))
}
fn fmt_net(v: f32) -> String {
    readings::join(bits_rate(v as f64))
}

impl Dashboard {
    pub fn new() -> Self {
        Self { info: sysinfo::load() }
    }

    fn temp_col(th: &Th, key: String, c: Option<f32>) -> Col {
        let num = c.map(|c| theme::temp(c)).unwrap_or_else(|| DASH.into());
        Col { label: "Temp", num, unit: String::new(), after: String::new(), color: temp_color(th), key, scale: TEMP_SCALE, factor: 1.0, fmt: fmt_temp, tip: None }
    }

    fn pct_col(th: &Th, label: &'static str, key: String, v: Option<f32>) -> Col {
        Col { label, num: or_dash(v.map(fmt_pct)), unit: String::new(), after: String::new(), color: th.accent, key, scale: Scale::Fixed(0.0, 100.0), factor: 1.0, fmt: fmt_pct, tip: None }
    }

    /// The cards, in reading order.
    fn cards(&self, th: &Th, s: &Snapshot, hist: &History) -> Vec<Card> {
        let sensor = |id: &str| s.sensors.iter().find(|x| x.id == id).and_then(|x| x.celsius);
        let u = &s.usage;
        let mut cards = Vec::new();

        // CPU
        let ccds: Vec<(String, f32)> = s.sensors.iter().filter(|x| x.id.starts_with("cpu.ccd")).filter_map(|x| Some((x.id["cpu.ccd".len()..].to_owned(), x.celsius?))).collect();
        let second = match ccds.as_slice() {
            [] => [("Cores".into(), or_dash(self.info.cores.map(|c| c.0.to_string()))), ("Threads".into(), or_dash(self.info.cores.map(|c| c.1.to_string())))],
            [a] => [(format!("CCD {}", a.0), theme::temp(a.1)), (String::new(), String::new())],
            [a, b, ..] => [(format!("CCD {}", a.0), theme::temp(a.1)), (format!("CCD {}", b.0), theme::temp(b.1))],
        };
        cards.push(Card {
            name: "CPU",
            model: if self.info.cpu.is_empty() { "Processor".into() } else { self.info.cpu.clone() },
            body: Body::Cols(vec![Self::temp_col(th, CPU_TEMP.into(), sensor(CPU_TEMP)), Self::pct_col(th, "Load", "cpu.load".into(), u.cpu)]),
            footer: vec![
                Footer::Facts([("Clock".into(), or_dash(u.cpu_clock.map(|c| format!("{:.2} GHz", c / 1000.0)))), ("Power".into(), or_dash(u.cpu_power.map(|w| format!("{w:.0} W"))))]),
                Footer::Facts(second),
            ],
        });

        // Graphics cards (also one whose usage the service doesn't send yet)
        let gpus = u.gpus.len().max(usize::from(sensor("gpu0.core").is_some()));
        for g in 0..gpus {
            let x = u.gpus.get(g).cloned().unwrap_or_default();
            let fans: Vec<f32> = s.fans.iter().filter(|f| f.id.starts_with(&format!("gpu{g}.fan"))).filter_map(|f| f.rpm).collect();
            let fan_text = match fans.iter().copied().reduce(f32::max) {
                None => DASH.to_owned(),
                Some(r) if r < 50.0 => "Resting".into(),
                Some(_) => format!("{:.0} rpm", fans.iter().sum::<f32>() / fans.len() as f32),
            };
            cards.push(Card {
                name: "GPU",
                model: if x.name.is_empty() { "Graphics card".into() } else { x.name.clone() },
                body: Body::Cols(vec![Self::temp_col(th, format!("gpu{g}.core"), sensor(&format!("gpu{g}.core"))), Self::pct_col(th, "Load", format!("gpu{g}.load"), x.load)]),
                footer: vec![
                    Footer::Facts([("Clock".into(), or_dash(x.clock.map(|c| format!("{c:.0} MHz")))), ("Power".into(), or_dash(x.power.map(|w| format!("{w:.0} W"))))]),
                    Footer::Facts([("VRAM".into(), or_dash(x.vram.map(|(a, b)| format!("{:.1} / {:.1} GB", gb(a as f64), gb(b as f64))))), ("Fans".into(), fan_text)]),
                ],
            });
        }

        // Memory
        if let Some((used, total)) = u.ram {
            let m = &self.info.memory;
            cards.push(Card {
                name: "Memory",
                model: m.summary(),
                body: Body::Cols(vec![Col {
                    label: "Used",
                    num: format!("{:.1}", gb(used as f64)),
                    unit: "GB".into(),
                    after: format!("of {:.1} GB · {:.0}%", gb(total as f64), used as f64 / total.max(1) as f64 * 100.0),
                    color: th.accent,
                    key: "ram".into(),
                    scale: Scale::Fixed(0.0, total as f32),
                    factor: 1.0 / (1u64 << 30) as f32,
                    fmt: fmt_gb,
                    tip: None,
                }]),
                footer: vec![
                    Footer::Facts([("Free".into(), format!("{:.1} GB", gb(total.saturating_sub(used) as f64))), ("Speed".into(), or_dash(m.speed.map(|v| format!("{v} MT/s"))))]),
                    Footer::Facts([
                        ("Modules".into(), if m.maker.is_empty() { or_dash((!m.modules.is_empty()).then(|| m.modules.len().to_string())) } else { m.maker.clone() }),
                        ("Slots".into(), if m.slots > 0 { format!("{} of {}", m.modules.len(), m.slots) } else { DASH.into() }),
                    ]),
                ],
            });
        }

        // Disks
        for (i, d) in u.disks.iter().enumerate() {
            let mut active = Self::pct_col(th, "Active", format!("disk{i}.active"), d.active);
            active.tip = Some(format!(
                "Reading {} · writing {}",
                or_dash(d.read.map(|v| readings::join(bytes_rate(v)))),
                or_dash(d.write.map(|v| readings::join(bytes_rate(v))))
            ));
            let mut footer = Vec::new();
            if let Some(v) = d.volumes.iter().max_by_key(|v| v.total) {
                let more = if d.volumes.len() > 1 { format!(" (+{} more)", d.volumes.len() - 1) } else { String::new() };
                footer.push(Footer::Space { label: format!("{}{more}", v.letter), text: format!("{} used of {}", size(v.used), size(v.total)), frac: v.used as f32 / v.total.max(1) as f32 });
            }
            footer.push(match d.health {
                Some(h) => Footer::Facts([("Health".into(), format!("{h:.0}%")), ("Written".into(), or_dash(d.written.map(size)))]),
                None => Footer::Facts([("Read".into(), or_dash(d.read.map(|v| readings::join(bytes_rate(v))))), ("Write".into(), or_dash(d.write.map(|v| readings::join(bytes_rate(v)))))]),
            });
            let model = match (d.model.is_empty(), d.size) {
                (true, 0) => format!("Disk {i}"),
                (true, s) => size(s),
                (false, _) => d.model.clone(),
            };
            cards.push(Card { name: "Storage", model, body: Body::Cols(vec![Self::temp_col(th, format!("disk{i}.temp"), d.temp), active]), footer });
        }

        // Network
        if let Some(n) = &u.net {
            let col = |label: &'static str, key: &str, v: f64| {
                let (num, unit) = bits_rate(v);
                Col { label, num, unit: unit.into(), after: String::new(), color: th.accent, key: key.into(), scale: Scale::Root(125_000.0), factor: 8.0, fmt: fmt_net, tip: None }
            };
            let peak = |key: &str| hist.get(key).into_iter().reduce(f32::max).map(|v| fmt_net(v)).unwrap_or_else(|| DASH.into());
            cards.push(Card {
                name: "Network",
                model: n.name.clone(),
                body: Body::Cols(vec![col("Download", "net.down", n.down), col("Upload", "net.up", n.up)]),
                footer: vec![
                    Footer::Facts([("Peak".into(), peak("net.down")), ("Peak".into(), peak("net.up"))]),
                    Footer::Facts([("Link".into(), or_dash(n.link.map(readings::link))), (String::new(), String::new())]),
                ],
            });
        }

        // Motherboard
        let rows: Vec<Row> = s
            .sensors
            .iter()
            .filter(|x| x.id.starts_with("mb.temp"))
            .filter_map(|x| {
                Some(Row {
                    label: x.label.strip_prefix("Motherboard ").map(|n| format!("Sensor {n}")).unwrap_or_else(|| x.label.clone()),
                    value: theme::temp(x.celsius?),
                    key: x.id.clone(),
                })
            })
            .collect();
        if !rows.is_empty() {
            let model = match (self.info.board.is_empty(), self.info.bios.is_empty()) {
                (false, false) => format!("{} · BIOS {}", self.info.board, self.info.bios),
                (false, true) => self.info.board.clone(),
                _ => String::new(),
            };
            cards.push(Card { name: "Motherboard", model, body: Body::Rows(rows), footer: Vec::new() });
        }
        cards
    }

    pub fn ui(&mut self, ui: &mut Ui, th: &Th, snap: Option<&Snapshot>, hist: &History, cfg: Option<&Config>) {
        let Some(s) = snap else {
            theme::card(th).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("No readings").font(theme::semibold(18.0)));
                ui.add(egui::Label::new(RichText::new("The Fanctl service isn't running, so there's nothing to read. Start it in Settings → Service.").color(th.muted)).wrap());
            });
            return;
        };
        let cards = self.cards(th, s, hist);
        let tiles = fan_tiles(s, cfg);
        let area = ui.available_rect_before_wrap();
        let w = area.width();
        let cols = if w < 700.0 { 2 } else { 3 };
        let tile_cols = ((w / 180.0).floor() as usize).clamp(1, 6).min(tiles.len().max(1));
        let strip_h = if tiles.is_empty() { 0.0 } else { tiles.len().div_ceil(tile_cols) as f32 * TILE_H + GAP };

        // Rows share the height left by the fans; graphs stretch to fill it (within reason).
        let rows: Vec<&[Card]> = cards.chunks(cols).collect();
        let n = rows.len().max(1) as f32;
        let share = (area.height() - strip_h - GAP * (n - 1.0)) / n;
        let heights: Vec<(f32, f32)> = rows
            .iter()
            .map(|r| {
                let footer = r.iter().map(Card::footer_h).fold(0.0, f32::max);
                let min = r.iter().map(Card::min_h).fold(0.0, f32::max);
                (share.min(FIXED + footer + 200.0).max(min), footer)
            })
            .collect();
        let total = heights.iter().map(|h| h.0).sum::<f32>() + GAP * (n - 1.0) + strip_h;

        egui::ScrollArea::vertical().id_salt("dashboard").show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), total), Sense::hover());
            let cw = (rect.width() - GAP * (cols as f32 - 1.0)) / cols as f32;
            let mut y = rect.top();
            for (row, (h, footer)) in rows.iter().zip(&heights) {
                for (j, c) in row.iter().enumerate() {
                    let r = Rect::from_min_size(pos2(rect.left() + j as f32 * (cw + GAP), y), vec2(cw, *h));
                    draw_card(ui, th, r, c, *footer, hist);
                }
                y += h + GAP;
            }
            if !tiles.is_empty() {
                let r = Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), rect.bottom()));
                draw_tiles(ui, th, r, &tiles, tile_cols);
            }
        });
    }
}

/// The fan groups as set up (or every fan header that's spinning, before setup).
fn fan_tiles(s: &Snapshot, cfg: Option<&Config>) -> Vec<Tile> {
    match cfg {
        Some(c) if !c.fans.is_empty() => c
            .fans
            .iter()
            .map(|f| {
                let gs = group_state(f, s);
                Tile { name: f.name.clone(), rpm: gs.rpm, duty: gs.duty }
            })
            .collect(),
        _ => s.fans.iter().filter(|f| f.rpm.is_some_and(|r| r > 0.0)).map(|f| Tile { name: f.label.clone(), rpm: f.rpm, duty: f.duty }).collect(),
    }
}

fn truncated(p: &Painter, text: &str, font: FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: max_w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

fn draw_card(ui: &Ui, th: &Th, rect: Rect, c: &Card, footer_h: f32, hist: &History) {
    let p = ui.painter();
    p.rect(rect, theme::rad_card(), th.surface, st(1.0, th.border), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(PAD, 0.0));

    // Header: the part, then its model dimmed.
    let name = p.text(pos2(inner.left(), rect.top() + 12.0), Align2::LEFT_TOP, c.name, theme::semibold(14.0), th.text);
    if !c.model.is_empty() {
        let g = truncated(p, &c.model, FontId::proportional(12.0), th.muted, inner.right() - name.right() - 8.0);
        p.galley(pos2(name.right() + 8.0, name.bottom() - g.size().y - 1.0), g, th.muted);
    }
    let top = rect.top() + 40.0;

    match &c.body {
        Body::Rows(rows) => {
            // The rows share the card's height; each has a small graph between name and value.
            let row_h = ((rect.bottom() - 8.0 - top) / rows.len().max(1) as f32).clamp(24.0, 40.0);
            let font = FontId::proportional(12.5);
            let label_w = rows.iter().map(|r| p.layout_no_wrap(r.label.clone(), font.clone(), th.muted).size().x).fold(0.0, f32::max);
            let mut y = top;
            for (i, row) in rows.iter().enumerate() {
                if i > 0 {
                    p.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], st(1.0, th.border.gamma_multiply(0.6)));
                }
                let mid = y + row_h / 2.0;
                p.text(pos2(inner.left(), mid), Align2::LEFT_CENTER, &row.label, font.clone(), th.muted);
                p.text(pos2(inner.right(), mid), Align2::RIGHT_CENTER, &row.value, FontId::proportional(13.0), temp_color(th));
                let spark = Rect::from_min_max(pos2(inner.left() + label_w + 18.0, y + 6.0), pos2(inner.right() - 46.0, y + row_h - 6.0));
                if spark.width() > 40.0 && spark.height() > 8.0 {
                    let look = Look { scale: Scale::Follow(10.0), factor: 1.0, color: temp_color(th), fmt: fmt_temp, grid: false };
                    graph(ui, th, spark, &hist.get(&row.key), &look);
                }
                y += row_h;
            }
        }
        Body::Cols(cols) => {
            let split = 19.0;
            let n = cols.len() as f32;
            let cw = (inner.width() - split * (n - 1.0)) / n;
            let graph_h = rect.height() - FIXED - footer_h;
            for (i, col) in cols.iter().enumerate() {
                let x = inner.left() + i as f32 * (cw + split);
                if i > 0 {
                    let dx = x - split / 2.0;
                    p.line_segment([pos2(dx, top), pos2(dx, top + 44.0 + graph_h)], st(1.0, th.border));
                }
                p.text(pos2(x, top), Align2::LEFT_TOP, col.label, FontId::proportional(11.5), th.muted);
                let big = p.text(pos2(x, top + 13.0), Align2::LEFT_TOP, &col.num, theme::semibold(22.0), col.color);
                let mut after_x = big.right() + 4.0;
                if !col.unit.is_empty() {
                    let u = p.text(pos2(after_x, big.bottom() - 5.0), Align2::LEFT_BOTTOM, &col.unit, FontId::proportional(12.5), th.muted);
                    after_x = u.right() + 6.0;
                }
                if !col.after.is_empty() {
                    p.text(pos2(after_x, big.bottom() - 5.0), Align2::LEFT_BOTTOM, &col.after, FontId::proportional(12.0), th.muted);
                }
                let g = Rect::from_min_size(pos2(x, top + 44.0), vec2(cw, graph_h));
                let look = Look { scale: col.scale, factor: col.factor, color: col.color, fmt: col.fmt, grid: true };
                graph(ui, th, g, &hist.get(&col.key), &look);
                if let Some(tip) = &col.tip {
                    let id = ui.id().with(("dash-tip", &col.key));
                    let head = Rect::from_min_size(pos2(x, top), vec2(cw, 40.0));
                    ui.interact(head, id, Sense::hover()).on_hover_text(tip);
                }
            }
            // Footer lines, from the bottom of the graph area down.
            let mut y = rect.bottom() - 10.0 - footer_h;
            for f in &c.footer {
                draw_footer(p, th, Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), f.height())), f);
                y += f.height();
            }
        }
    }
}

fn draw_footer(p: &Painter, th: &Th, r: Rect, f: &Footer) {
    let font = FontId::proportional(12.0);
    match f {
        Footer::Facts(pairs) => {
            let half = (r.width() - 16.0) / 2.0;
            for (i, (k, v)) in pairs.iter().enumerate() {
                let x = r.left() + i as f32 * (half + 16.0);
                let y = r.center().y;
                p.text(pos2(x, y), Align2::LEFT_CENTER, k, font.clone(), th.muted);
                p.text(pos2(x + half, y), Align2::RIGHT_CENTER, v, font.clone(), th.text);
            }
        }
        Footer::Space { label, text, frac } => {
            let y = r.top() + 9.0;
            let l = p.text(pos2(r.left(), y), Align2::LEFT_CENTER, label, font.clone(), th.text);
            p.text(pos2(l.right() + 8.0, y), Align2::LEFT_CENTER, text, font.clone(), th.muted);
            p.text(pos2(r.right(), y), Align2::RIGHT_CENTER, format!("{:.0}%", frac * 100.0), font, th.text);
            let bar = Rect::from_min_size(pos2(r.left(), r.top() + 18.0), vec2(r.width(), 5.0));
            p.rect_filled(bar, 3.0, track(th));
            let fill = Rect::from_min_size(bar.min, vec2((bar.width() * frac.clamp(0.0, 1.0)).max(5.0), bar.height()));
            p.rect_filled(fill, 3.0, th.accent);
        }
    }
}

/// How a graph is drawn.
struct Look {
    scale: Scale,
    factor: f32,
    color: Color32,
    fmt: fn(f32) -> String,
    /// Grid lines with their values, and a baseline (the cards' graphs, not the small ones
    /// in the motherboard's rows).
    grid: bool,
}

/// Each value averaged with the two before and after it. Temperature sensors flicker by a
/// degree or two from one reading to the next; the average is what the part is really at.
fn smooth(samples: &[f32]) -> Vec<f32> {
    (0..samples.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(2), (i + 3).min(samples.len()));
            samples[a..b].iter().sum::<f32>() / (b - a) as f32
        })
        .collect()
}

/// Grid values for a square-root graph, from the top down: round numbers (1, 2, 5 × a power
/// of ten as shown) far enough apart to read, at most three.
fn root_ticks(hi: f32, factor: f32, y_of: impl Fn(f32) -> f32, rect: Rect) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::new();
    let mut p = 10f32.powf((hi * factor).log10().floor());
    for _ in 0..4 {
        for m in [5.0, 2.0, 1.0] {
            let v = m * p / factor;
            let y = y_of(v);
            let apart = out.last().is_none_or(|&last| y - y_of(last) >= 16.0);
            if out.len() < 3 && v <= hi * 1.001 && apart && y < rect.bottom() - 12.0 {
                out.push(v);
            }
        }
        p /= 10.0;
    }
    out
}

/// "40.0 Mbps" → "40 Mbps" for the grid's labels.
fn tick(text: String) -> String {
    text.replace(".00 ", " ").replace(".0 ", " ")
}

/// A reading's last minutes: a line with a soft fill under it. The full width holds five
/// minutes and the newest value sits at the right edge, so a short history starts partway.
/// Faint lines at round values give the scale. Hovering shows the value at that moment.
fn graph(ui: &Ui, th: &Th, rect: Rect, samples: &[f32], look: &Look) {
    let p = ui.painter();
    if look.grid {
        p.line_segment([rect.left_bottom(), rect.right_bottom()], st(1.0, th.border));
    }
    let n = samples.len().min(HISTORY_LEN);
    if n < 2 {
        return;
    }
    let samples = &samples[samples.len() - n..];
    // Temperatures (the scales that follow the values) are smoothed; load and speeds keep
    // their peaks.
    let shown = if matches!(look.scale, Scale::Follow(_)) { smooth(samples) } else { samples.to_vec() };
    // Grid lines at least 16 px apart.
    let lines = ((rect.height() - 4.0) / 16.0).floor().clamp(1.0, 4.0);
    let axis = look.scale.axis(&shown, look.factor, lines);
    let (lo, hi) = (axis.lo, axis.hi);
    let slots = (HISTORY_LEN - 1) as f32;
    let x_of = |i: usize| rect.right() - (n - 1 - i) as f32 / slots * rect.width();
    let y_of = |v: f32| rect.bottom() - 1.0 - look.scale.pos(v, lo, hi) * (rect.height() - 3.0);
    let pts: Vec<Pos2> = shown.iter().enumerate().map(|(i, &v)| pos2(x_of(i), y_of(v))).collect();

    // Grid lines at round values; the ones too close to the baseline are left out.
    let mut ticks = Vec::new();
    if look.grid {
        let line = th.border.gamma_multiply(if th.dark { 0.75 } else { 0.6 });
        let values: Vec<f32> = if matches!(look.scale, Scale::Root(_)) {
            root_ticks(hi, look.factor, |v| y_of(v), rect)
        } else if axis.step > 0.0 {
            let first = (lo / axis.step + 1e-3).ceil() as i64;
            let last = (hi / axis.step + 1e-3).floor() as i64;
            (first..=last.min(first + 6)).map(|k| k as f32 * axis.step).collect()
        } else {
            Vec::new()
        };
        for v in values {
            let y = y_of(v);
            if y < rect.bottom() - 12.0 {
                p.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], st(1.0, line));
                ticks.push((y, v));
            }
        }
    }

    let (r, g, b) = (look.color.r(), look.color.g(), look.color.b());
    let mut mesh = egui::Mesh::default();
    for pt in &pts {
        mesh.colored_vertex(*pt, Color32::from_rgba_unmultiplied(r, g, b, if th.dark { 80 } else { 64 }));
        mesh.colored_vertex(pos2(pt.x, rect.bottom()), Color32::from_rgba_unmultiplied(r, g, b, 8));
    }
    for i in 0..pts.len() as u32 - 1 {
        let (a, c) = (2 * i, 2 * i + 2);
        mesh.add_triangle(a, a + 1, c);
        mesh.add_triangle(c, a + 1, c + 1);
    }
    p.add(Shape::mesh(mesh));
    p.add(Shape::line(pts.clone(), Stroke::new(if look.grid { 1.6_f32 } else { 1.3 }, look.color)));
    // Each grid line's value, always just under it at the left (a label that moved out of
    // the readings' way would hop about as they change). A rim of the card's color keeps it
    // readable where the line of readings runs through it.
    for (y, v) in ticks {
        let text = tick((look.fmt)(v));
        let at = pos2(rect.left() + 1.0, y + 1.0);
        let font = FontId::proportional(10.0);
        let rim = p.layout_no_wrap(text.clone(), font.clone(), th.surface);
        for d in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(1.0, -1.0)] {
            p.galley(at + d, rim.clone(), th.surface);
        }
        p.galley(at, p.layout_no_wrap(text, font, th.muted), th.muted);
    }

    // The value under the pointer.
    let Some(at) = ui.ctx().pointer_hover_pos().filter(|at| rect.expand2(vec2(0.0, 4.0)).contains(*at)) else { return };
    let from_right = ((rect.right() - at.x) / rect.width() * slots).round() as usize;
    if from_right >= n {
        return;
    }
    let i = n - 1 - from_right;
    let pt = pts[i];
    p.line_segment([pos2(pt.x, rect.top()), pos2(pt.x, rect.bottom())], st(1.0, th.muted.gamma_multiply(0.5)));
    p.circle(pt, 3.5, look.color, st(1.5, th.surface));
    let secs = from_right as u64 * HISTORY_EVERY_MS / 1000;
    let when = if secs == 0 { "now".to_owned() } else if secs < 60 { format!("{secs} s ago") } else { format!("{}:{:02} ago", secs / 60, secs % 60) };
    let text = format!("{}  ·  {when}", (look.fmt)(samples[i]));
    let galley = p.layout_no_wrap(text, FontId::proportional(11.5), th.text);
    let size = galley.size() + vec2(12.0, 6.0);
    let left = if pt.x + 8.0 + size.x > rect.right() { pt.x - 8.0 - size.x } else { pt.x + 8.0 };
    let bx = Rect::from_min_size(pos2(left.max(rect.left() - 4.0), rect.top()), size);
    p.rect(bx, theme::rad(), th.bg, st(1.0, th.border), StrokeKind::Inside);
    p.galley(bx.min + vec2(6.0, 3.0), galley, th.text);
}

fn draw_tiles(ui: &Ui, th: &Th, rect: Rect, tiles: &[Tile], cols: usize) {
    let p = ui.painter();
    let rows = tiles.len().div_ceil(cols);
    let tw = rect.width() / cols as f32;
    for row in 0..rows {
        let r = Rect::from_min_size(pos2(rect.left(), rect.top() + row as f32 * TILE_H), vec2(rect.width(), TILE_H - if row + 1 < rows { 6.0 } else { 0.0 }));
        p.rect(r, theme::rad_card(), th.surface, st(1.0, th.border), StrokeKind::Inside);
        for (j, t) in tiles.iter().skip(row * cols).take(cols).enumerate() {
            let x = r.left() + j as f32 * tw;
            if j > 0 {
                p.line_segment([pos2(x, r.top() + 10.0), pos2(x, r.bottom() - 10.0)], st(1.0, th.border));
            }
            let spinning = t.rpm.is_some_and(|v| v > 50.0);
            theme::fan_icon(p, pos2(x + 26.0, r.center().y), 22.0, if spinning { th.accent } else { th.muted });
            let left = x + 46.0;
            let right = x + tw - 16.0;
            let g = truncated(p, &t.name, theme::semibold(13.0), th.text, right - left);
            p.galley(pos2(left, r.top() + 11.0), g, th.text);
            let speed = match t.rpm {
                Some(v) if v > 50.0 => format!("{v:.0} rpm"),
                Some(_) => "Resting".into(),
                None => DASH.into(),
            };
            p.text(pos2(left, r.top() + 36.0), Align2::LEFT_CENTER, speed, FontId::proportional(12.0), th.muted);
            p.text(pos2(right, r.top() + 36.0), Align2::RIGHT_CENTER, t.duty.map_or("Auto".to_owned(), |d| format!("{d:.0}%")), FontId::proportional(12.0), th.muted);
            let bar = Rect::from_min_max(pos2(left, r.top() + 47.0), pos2(right, r.top() + 51.0));
            p.rect_filled(bar, 2.0, track(th));
            if let Some(d) = t.duty {
                p.rect_filled(Rect::from_min_size(bar.min, vec2((bar.width() * d / 100.0).clamp(4.0, bar.width()), bar.height())), 2.0, th.accent);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod preview {
    //! Renders the dashboard offscreen with made-up readings, to look at without a window:
    //! `cargo test -p fanctl-ui dashboard_png -- --ignored`, then open the BMP it names.
    use std::collections::BTreeMap;

    use fanctl_core::ipc::*;

    use super::*;

    /// 150 values: a busy stretch in the middle, a little noise.
    pub fn series(base: f32, busy: f32, noise: f32, seed: u32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(2_654_435_761) | 1;
        (0..HISTORY_LEN)
            .map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let r = (s % 1000) as f32 / 1000.0 - 0.5;
                let b = if (70..98).contains(&i) { 1.0 } else { 0.35 * (i as f32 / 8.0).sin().max(0.0) };
                (base + busy * b + noise * r).max(0.0)
            })
            .collect()
    }

    pub fn snapshot() -> (Snapshot, History) {
        let t = |id: &str, label: &str, c: f32| SensorInfo { id: id.into(), label: label.into(), celsius: Some(c) };
        let f = |id: &str, rpm: f32, duty: Option<f32>| FanInfo { id: id.into(), label: id.into(), rpm: Some(rpm), duty, overridden: false };
        let gib = 1u64 << 30;
        let snap = Snapshot {
            sensors: vec![
                t("cpu.tctl", "CPU", 51.1),
                t("cpu.ccd1", "CPU CCD1", 33.0),
                t("cpu.ccd2", "CPU CCD2", 47.0),
                t("mb.temp0", "System", 22.0),
                t("mb.temp1", "Chipset", 33.0),
                t("mb.temp2", "CPU socket", 51.0),
                t("mb.temp3", "PCIe x16", 28.0),
                t("mb.temp4", "VRM", 37.0),
                t("gpu0.core", "GPU", 36.0),
            ],
            fans: vec![f("mb.fan0", 1281.0, Some(32.0)), f("mb.fan1", 1063.0, Some(100.0)), f("mb.fan2", 968.0, Some(100.0)), f("gpu0.fan0", 0.0, None), f("gpu0.fan1", 0.0, None)],
            usage: Usage {
                cpu: Some(11.0),
                ram: Some((15 * gib, 31 * gib + gib / 10)),
                gpus: vec![GpuUsage { load: Some(7.0), vram: Some((2 * gib, 16 * gib)), name: "NVIDIA GeForce RTX 5080".into(), clock: Some(480.0), power: Some(27.0) }],
                cpu_clock: Some(4740.0),
                cpu_power: Some(51.0),
                disks: vec![DiskInfo {
                    model: "Samsung SSD 990 PRO 4TB".into(),
                    size: 4_000_787_030_016,
                    ssd: Some(true),
                    temp: Some(40.0),
                    active: Some(2.0),
                    read: Some(1.2e6),
                    write: Some(4.0e5),
                    health: Some(99.0),
                    written: Some(12_300_000_000_000),
                    hours: Some(812),
                    volumes: vec![VolumeInfo { letter: "C:".into(), label: String::new(), used: 284_000_000_000, total: 4_000_000_000_000 }],
                }],
                net: Some(NetUsage { name: "Realtek PCIe 2.5GbE Family Controller".into(), link: Some(1_000_000_000), down: 212_500.0, up: 37_500.0 }),
            },
        };
        let mut h = BTreeMap::new();
        let mut put = |k: &str, v: Vec<f32>| {
            h.insert(k.to_owned(), v);
        };
        put("cpu.tctl", series(48.0, 9.0, 1.4, 1));
        put("cpu.load", series(9.0, 48.0, 9.0, 2));
        put("gpu0.core", series(35.5, 1.5, 0.8, 3));
        put("gpu0.load", series(5.0, 5.0, 4.0, 4));
        put("ram", series(14.0 * gib as f32, 0.4 * gib as f32, 0.05 * gib as f32, 5));
        put("disk0.temp", series(39.5, 2.0, 0.5, 6));
        put("disk0.active", series(1.0, 12.0, 4.0, 7));
        put("net.down", series(150_000.0, 5_000_000.0, 100_000.0, 8));
        put("net.up", series(30_000.0, 250_000.0, 30_000.0, 9));
        (snap, History::from_series(h))
    }

    /// Writes a 32-bit BMP (top-down) of RGBA pixels.
    pub fn write_bmp(path: &str, w: usize, h: usize, rgba: &[[u8; 4]]) {
        let mut out = Vec::with_capacity(54 + w * h * 4);
        let size = (54 + w * h * 4) as u32;
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(-(h as i32)).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for p in rgba {
            out.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
        std::fs::write(path, out).expect("write bmp");
    }

    /// Runs `ui` in a w×h window body (the window's background and margins) and writes a BMP.
    pub fn render(path: &str, w: f32, h: f32, dark: bool, ui_fn: impl FnMut(&mut Ui, &Th)) {
        render_with(path, w, h, dark, 16, ui_fn);
    }

    /// `render` with a margin of your choice (0 for a whole window, title bar included).
    pub fn render_with(path: &str, w: f32, h: f32, dark: bool, margin: i8, mut ui_fn: impl FnMut(&mut Ui, &Th)) {
        let ctx = egui::Context::default();
        theme::load_fonts(&ctx);
        let th = theme::resolve(if dark { "dark" } else { "light" }, 0);
        theme::apply_style(&ctx, &th);
        let raw = || egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))), ..Default::default() };
        // Every frame's texture changes count (the font atlas comes in the first one).
        let mut all = egui::TexturesDelta::default();
        let mut out = None;
        for _ in 0..3 {
            let o = ctx.run_ui(raw(), |ui| {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(th.bg).inner_margin(margin)).show_inside(ui, |ui| ui_fn(ui, &th));
            });
            all.append(o.textures_delta.clone());
            out = Some(o);
        }
        let out = out.unwrap();
        let jobs = ctx.tessellate(out.shapes.clone(), out.pixels_per_point);
        let (pw, ph) = (w as usize, h as usize);
        let mut buf = vec![[0u8; 4]; pw * ph];
        let mut r = egui_software_backend::EguiSoftwareRender::new(egui_software_backend::ColorFieldOrder::Rgba).with_caching(false);
        let mut b = egui_software_backend::BufferMutRef::new(&mut buf, pw, ph);
        r.render(&mut b, &jobs, &all, out.pixels_per_point);
        write_bmp(path, pw, ph, &buf);
    }

    /// The running service's real readings and history.
    #[test]
    #[ignore]
    fn dashboard_live_png() {
        let snap = match crate::ipc::call(&Request::Snapshot) {
            Ok(Reply::Snapshot(s)) => s,
            other => panic!("no snapshot: {other:?}"),
        };
        let hist = History::fetch().expect("history");
        let cfg = crate::ipc::get_config().ok();
        let mut dash = Dashboard::new();
        let dir = std::env::var("PREVIEW_DIR").unwrap_or_else(|_| ".".into());
        // PREVIEW_SIZE=1078x530 matches a window of another size.
        let size = std::env::var("PREVIEW_SIZE").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))));
        let (w, h) = size.unwrap_or((1040.0, 676.0));
        let name = std::env::var("PREVIEW_NAME").unwrap_or_else(|_| "dash_live".into());
        render_with(&format!("{dir}/{name}.bmp"), w, h, true, 0, |ui, th| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut tab = 0;
            crate::titlebar::show(ui, th, Ok(&snap), Some(&mut tab));
            egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 16, top: 8, bottom: 16 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                dash.ui(ui, th, Some(&snap), &hist, cfg.as_ref());
            });
        });
        println!("{}", serde_json::to_string_pretty(&snap.usage).unwrap());
    }

    #[test]
    #[ignore]
    fn dashboard_png() {
        let (snap, hist) = snapshot();
        let cfg = fanctl_core::config::Config::load(std::path::Path::new(r"C:\ProgramData\fanctl\config.toml")).ok();
        let mut dash = Dashboard::new();
        let dir = std::env::var("PREVIEW_DIR").unwrap_or_else(|_| ".".into());
        for (name, w, h, dark) in [("dash_dark", 1040.0, 676.0, true), ("dash_light", 1040.0, 676.0, false), ("dash_small", 820.0, 516.0, true)] {
            render(&format!("{dir}/{name}.bmp"), w, h, dark, |ui, th| dash.ui(ui, th, Some(&snap), &hist, cfg.as_ref()));
        }
    }
}
