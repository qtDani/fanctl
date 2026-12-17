//! Interactive fan-curve editor.
//!   drag a point to move it · double-click empty space to add one · right-click a point to remove it
use egui::{pos2, vec2, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};
use fanctl_core::curve::Point;

use crate::theme::{st, Th};

const T_MIN: f32 = 20.0;
const T_MAX: f32 = 100.0;
const PAD_L: f32 = 42.0;
const PAD_R: f32 = 14.0;
const PAD_T: f32 = 14.0;
const PAD_B: f32 = 26.0;

struct Map {
    r: Rect,
}

impl Map {
    fn x(&self, t: f32) -> f32 {
        self.r.left() + PAD_L + (t - T_MIN) / (T_MAX - T_MIN) * (self.r.width() - PAD_L - PAD_R)
    }
    fn y(&self, d: f32) -> f32 {
        self.r.bottom() - PAD_B - d / 100.0 * (self.r.height() - PAD_T - PAD_B)
    }
    fn p(&self, pt: &Point) -> Pos2 {
        pos2(self.x(pt.temp), self.y(pt.duty))
    }
    fn t(&self, x: f32) -> f32 {
        T_MIN + (x - self.r.left() - PAD_L) / (self.r.width() - PAD_L - PAD_R) * (T_MAX - T_MIN)
    }
    fn d(&self, y: f32) -> f32 {
        (self.r.bottom() - PAD_B - y) / (self.r.height() - PAD_T - PAD_B) * 100.0
    }
}

/// Draws and edits `points` (kept sorted, temps strictly increasing). `live` = (temp, duty)
/// right now. Returns true when the curve changed.
pub fn editor(ui: &mut Ui, th: &Th, id: egui::Id, points: &mut Vec<Point>, live: Option<(f32, f32)>, height: f32) -> bool {
    let (rect, bg) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let m = Map { r: rect };
    let p = ui.painter_at(rect);
    let mut changed = false;

    // grid + axis labels
    let grid = if th.dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(16) };
    let mut t = T_MIN;
    while t <= T_MAX + 0.1 {
        p.line_segment([pos2(m.x(t), rect.top() + PAD_T), pos2(m.x(t), rect.bottom() - PAD_B)], st(1.0, grid));
        p.text(pos2(m.x(t), rect.bottom() - 12.0), Align2::CENTER_CENTER, format!("{:.0}°", crate::theme::temp_val(t)), FontId::proportional(11.0), th.muted);
        t += 10.0;
    }
    for d in (0..=100).step_by(20) {
        let d = d as f32;
        p.line_segment([pos2(rect.left() + PAD_L, m.y(d)), pos2(rect.right() - PAD_R, m.y(d))], st(1.0, grid));
        p.text(pos2(rect.left() + PAD_L - 8.0, m.y(d)), Align2::RIGHT_CENTER, format!("{d:.0}%"), FontId::proportional(11.0), th.muted);
    }

    // point interactions first (so drawing uses the updated positions)
    let mut remove = None;
    let mut hovered_point = None;
    let n = points.len();
    for i in 0..n {
        let at = m.p(&points[i]);
        let resp = ui.interact(Rect::from_center_size(at, vec2(20.0, 20.0)), id.with(("pt", i)), Sense::click_and_drag());
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let lo = if i > 0 { points[i - 1].temp + 1.0 } else { T_MIN };
                let hi = if i + 1 < n { points[i + 1].temp - 1.0 } else { T_MAX };
                let np = Point { temp: m.t(pos.x).round().clamp(lo, hi), duty: m.d(pos.y).round().clamp(0.0, 100.0) };
                if np != points[i] {
                    points[i] = np;
                    changed = true;
                }
            }
        }
        if resp.secondary_clicked() && n > 2 {
            remove = Some(i);
        }
        if resp.hovered() || resp.dragged() {
            hovered_point = Some(i);
            ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
    }
    if let Some(i) = remove {
        points.remove(i);
        hovered_point = None;
        changed = true;
    }

    // double-click on empty space adds a point
    if bg.double_clicked() && hovered_point.is_none() {
        if let Some(pos) = bg.interact_pointer_pos() {
            let temp = m.t(pos.x).round().clamp(T_MIN, T_MAX);
            if !points.iter().any(|q| q.temp == temp) {
                points.push(Point { temp, duty: m.d(pos.y).round().clamp(0.0, 100.0) });
                points.sort_by(|a, b| a.temp.total_cmp(&b.temp));
                changed = true;
            }
        }
    }

    if points.is_empty() {
        return changed;
    }

    // area + line
    let first = points[0];
    let last = *points.last().unwrap();
    let mut line: Vec<Pos2> = vec![pos2(m.x(T_MIN), m.y(first.duty))];
    line.extend(points.iter().map(|q| m.p(q)));
    line.push(pos2(m.x(T_MAX), m.y(last.duty)));
    let mut mesh = Mesh::default();
    let fill = th.accent.gamma_multiply(if th.dark { 0.22 } else { 0.16 });
    for w in line.windows(2) {
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(w[0], fill);
        mesh.colored_vertex(w[1], fill);
        mesh.colored_vertex(pos2(w[1].x, m.y(0.0)), fill);
        mesh.colored_vertex(pos2(w[0].x, m.y(0.0)), fill);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    p.add(Shape::mesh(mesh));
    p.add(Shape::line(line, Stroke::new(2.5_f32, th.accent)));

    // live marker
    if let Some((lt, ld)) = live {
        let x = m.x(lt.clamp(T_MIN, T_MAX));
        let y = m.y(ld.clamp(0.0, 100.0));
        p.add(Shape::dashed_line(&[pos2(x, rect.top() + PAD_T), pos2(x, rect.bottom() - PAD_B)], st(1.5, th.live), 4.0, 4.0));
        p.circle(pos2(x, y), 5.0, th.live, st(2.0, Color32::WHITE));
        let label = format!("now {} → {:.0}%", crate::theme::temp(lt), ld);
        let anchor = if x > rect.right() - 140.0 { Align2::RIGHT_TOP } else { Align2::LEFT_TOP };
        let off = if anchor == Align2::RIGHT_TOP { -8.0 } else { 8.0 };
        p.text(pos2(x + off, rect.top() + PAD_T + 2.0), anchor, label, crate::theme::semibold(12.0), th.live);
    }

    // points
    for (i, q) in points.iter().enumerate() {
        let at = m.p(q);
        let active = hovered_point == Some(i);
        if active {
            p.circle(at, 8.0, Color32::WHITE, st(3.0, th.accent));
        } else {
            p.circle(at, 7.0, th.accent, st(2.5, Color32::WHITE));
        }
    }

    // tooltip for the hovered / dragged point
    if let Some(i) = hovered_point.filter(|&i| i < points.len()) {
        let q = points[i];
        let at = m.p(&q);
        let text = format!("{} → {:.0}%", crate::theme::temp(q.temp), q.duty);
        let galley = p.layout_no_wrap(text, crate::theme::semibold(12.5), th.text);
        let size = galley.size() + vec2(14.0, 8.0);
        let mut box_min = at + vec2(12.0, -size.y - 10.0);
        box_min.x = box_min.x.min(rect.right() - size.x - 2.0);
        box_min.y = box_min.y.max(rect.top() + 2.0);
        let r = Rect::from_min_size(box_min, size);
        p.rect(r, crate::theme::rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
        p.galley(r.min + vec2(7.0, 4.0), galley, th.text);
    }

    changed
}

/// Duty for `t` on the curve (same rule as the service).
pub fn eval(points: &[Point], t: f32) -> f32 {
    fanctl_core::curve::Curve { points: points.to_vec() }.eval(t)
}
