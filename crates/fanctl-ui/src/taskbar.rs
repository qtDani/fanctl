// SPDX-License-Identifier: GPL-3.0-or-later
//! Temperature badges on the taskbar, drawn like the badges at the top of the main window
//! ("CPU  53°", "GPU  37°"): on the main taskbar just left of the tray icons, on the other
//! monitors' taskbars just left of their clock.
//!
//! A tray icon is a 16 px square, too small for that, so each set of badges is a small
//! transparent window docked into a taskbar (the way TrafficMonitor does it). Windows has no
//! official API for it: the windows are re-attached whenever Explorer restarts, and if no
//! taskbar can take them `update` returns false so the tray icon can show the digits instead.
//!
//! The windows become children of Explorer's taskbars, which ties our input queue to
//! Explorer's: the thread that owns them must never block (the tray polls the service on
//! another thread for this reason).
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::monitors::{self, Monitor};
use crate::readings::Scale;
use crate::sys::wide;

const CLASS: &str = "fanctl.taskbar";

/// What a dock shows; it is redrawn only when this changes.
#[derive(Clone, PartialEq)]
struct Look {
    texts: Vec<String>,
    dark: bool,
    rounded: bool,
    dpi: u32,
}

/// One set of badges docked into one taskbar.
struct Dock {
    taskbar: HWND,
    hwnd: HWND,
    drawn: Option<(Look, i32, i32)>,
}

impl Dock {
    fn destroy(&mut self) {
        if !self.hwnd.is_null() {
            unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = std::ptr::null_mut();
        }
    }
}

pub struct Badges {
    docks: Vec<Dock>,
    /// The monitors, looked up again every few seconds (they rarely change).
    monitors: Vec<Monitor>,
    listed: Option<std::time::Instant>,
}

impl Badges {
    pub fn new() -> Self {
        Self { docks: Vec::new(), monitors: Vec::new(), listed: None }
    }

    /// Shows `texts` as badges (none = hidden) on the taskbars of the monitors `on` asks for
    /// (the `taskbarOn` setting, see `monitors::wanted`).
    /// Returns false when no taskbar could take them.
    pub fn update(&mut self, texts: &[String], dark: bool, rounded: bool, on: &str) -> bool {
        if texts.is_empty() {
            self.clear();
            return true;
        }
        if self.listed.is_none_or(|t| t.elapsed().as_secs() >= 5) {
            self.monitors = monitors::list();
            self.listed = Some(std::time::Instant::now());
        }
        let mons = &self.monitors;
        let targets: Vec<(HWND, bool)> = monitors::taskbars()
            .into_iter()
            .filter(|(t, main)| match monitors::of_window(*t, mons) {
                Some(m) => monitors::wanted(on, m),
                None => *main && on == "main",
            })
            .collect();
        // Taskbars that went away (monitor unplugged, Explorer restarted) or aren't wanted.
        self.docks.retain_mut(|d| {
            let keep = targets.iter().any(|(t, _)| *t == d.taskbar) && unsafe { IsWindow(d.hwnd) != 0 && GetParent(d.hwnd) == d.taskbar };
            if !keep {
                d.destroy();
            }
            keep
        });
        let mut shown = false;
        for (taskbar, main) in targets {
            let i = match self.docks.iter().position(|d| d.taskbar == taskbar) {
                Some(i) => i,
                None => {
                    let hwnd = unsafe { create(taskbar) };
                    if hwnd.is_null() {
                        continue;
                    }
                    self.docks.push(Dock { taskbar, hwnd, drawn: None });
                    self.docks.len() - 1
                }
            };
            if unsafe { place(&mut self.docks[i], texts, dark, rounded, main) } {
                shown = true;
            } else {
                self.docks[i].destroy();
                self.docks.remove(i);
            }
        }
        shown
    }

    fn clear(&mut self) {
        for d in &mut self.docks {
            d.destroy();
        }
        self.docks.clear();
    }
}

impl Drop for Badges {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Draws (if needed) and positions one dock. False when its taskbar can't take badges.
unsafe fn place(d: &mut Dock, texts: &[String], dark: bool, rounded: bool, main: bool) -> bool {
    unsafe {
        let mut tb = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(d.taskbar, &mut tb);
        // A vertical (hacked) taskbar has no room for badges.
        if tb.bottom - tb.top > tb.right - tb.left {
            return false;
        }
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(d.taskbar).max(96);
        let scale = dpi as f32 / 96.0;
        // Where the badges end: the tray area on the main taskbar, the clock on the others.
        let anchor = if main {
            let notify = FindWindowExW(d.taskbar, std::ptr::null_mut(), wide("TrayNotifyWnd").as_ptr(), std::ptr::null());
            if notify.is_null() {
                return false;
            }
            let mut tray = tb;
            GetWindowRect(notify, &mut tray);
            tray.left - (6.0 * scale).round() as i32
        } else {
            tb.right - clock_width(scale) - (10.0 * scale).round() as i32
        };
        let look = Look { texts: texts.to_vec(), dark, rounded, dpi };
        let (w, h) = match &d.drawn {
            Some((l, w, h)) if *l == look => (*w, *h),
            _ => {
                let style = if dark { Style::Dark } else { Style::Light };
                let Some((w, h, pixels)) = render(texts, style, rounded, scale, Layout::Row) else { return false };
                // Size first so the new pixels fit, then hand them over.
                SetWindowPos(d.hwnd, HWND_TOP, 0, 0, w, h, SWP_NOMOVE | SWP_NOACTIVATE);
                if !present(d.hwnd, w, h, &pixels) {
                    return false;
                }
                d.drawn = Some((look, w, h));
                (w, h)
            }
        };
        // Keep above the taskbar's own content, which Explorer may re-stack.
        let at = (anchor - tb.left - w, (tb.bottom - tb.top - h) / 2);
        SetWindowPos(d.hwnd, HWND_TOP, at.0, at.1, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        true
    }
}

/// The width of the clock and notification button at the right of a secondary taskbar.
/// There is no window to measure there, so it's worked out from the date and time text.
fn clock_width(scale: f32) -> i32 {
    use windows_sys::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, DATE_SHORTDATE, TIME_NOSECONDS};
    let mut widest = 0;
    unsafe {
        let mut date = [0u16; 64];
        let mut time = [0u16; 64];
        let nd = GetDateFormatEx(std::ptr::null(), DATE_SHORTDATE, std::ptr::null(), std::ptr::null(), date.as_mut_ptr(), 64, std::ptr::null()).max(1) - 1;
        let nt = GetTimeFormatEx(std::ptr::null(), TIME_NOSECONDS, std::ptr::null(), std::ptr::null(), time.as_mut_ptr(), 64).max(1) - 1;
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if !dc.is_null() {
            let face = wide("Segoe UI");
            let font = CreateFontW(-(12.0 * scale).round() as i32, 0, 0, 0, FW_NORMAL as _, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, (DEFAULT_PITCH | FF_DONTCARE) as _, face.as_ptr());
            let old = SelectObject(dc, font);
            for (buf, n) in [(&date, nd), (&time, nt)] {
                let mut s = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(dc, buf.as_ptr(), n, &mut s);
                widest = widest.max(s.cx);
            }
            SelectObject(dc, old);
            DeleteObject(font);
            DeleteDC(dc);
        }
    }
    if widest == 0 {
        widest = (60.0 * scale) as i32;
    }
    // Clock padding on both sides, plus the notification bell and the show-desktop sliver.
    widest + (16.0 * scale + 44.0 * scale).round() as i32
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_LBUTTONUP => {
                crate::tray::toggle_flyout();
                0
            }
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
                1
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}

unsafe fn create(taskbar: HWND) -> HWND {
    unsafe {
        use std::sync::Once;
        static REGISTER: Once = Once::new();
        let class = wide(CLASS);
        let instance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        REGISTER.call_once(|| {
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
        });
        // A layered child window (per-pixel alpha) needs the Windows 8+ manifest entry (build.rs).
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            wide("Fanctl temperatures").as_ptr(),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            taskbar,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    }
}

/// Hands the premultiplied BGRA pixels to the window.
pub(crate) unsafe fn present(hwnd: HWND, w: i32, h: i32, pixels: &[u8]) -> bool {
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let (bmp, bits) = dib(dc, w, h);
        let mut ok = false;
        if !bmp.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, pixels.len());
            let old = SelectObject(dc, bmp);
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            ok = UpdateLayeredWindow(hwnd, screen, std::ptr::null(), &size, dc, &src, 0, &blend, ULW_ALPHA) != 0;
            SelectObject(dc, old);
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
        ok
    }
}

unsafe fn dib(dc: HDC, w: i32, h: i32) -> (HBITMAP, *mut u8) {
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            return (std::ptr::null_mut(), std::ptr::null_mut());
        }
        (bmp, bits.cast())
    }
}

/// How the taskbar badges are filled: Windows 11 control colors for a light or dark
/// taskbar, a faint fill and border. (The overlay draws its own dark cards.)
#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Light,
    Dark,
}

/// Badges or cards side by side, or stacked.
#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    Row,
    Column,
}

/// The overlay's color for temperatures; everything else uses the accent color.
pub const TEMP_COLOR: u32 = 0xF59E0B;

/// One value on an overlay card, e.g. "Temp" 53° in orange.
#[derive(Clone, PartialEq)]
pub struct Metric {
    /// "Temp", "Load", "Clock", a fan group's name…
    pub label: String,
    /// "53°", "23%", "12.3 GB".
    pub value: String,
    /// The recent values in the reading's raw unit, oldest first; the newest sits at the
    /// right edge. Empty in numbers mode.
    pub history: Vec<f32>,
    pub scale: Scale,
    pub color: u32,
}

/// One overlay card: a part (CPU, GPU, RAM, SSD, Net, Board, Fans) with its values side by side.
#[derive(Clone, PartialEq)]
pub struct Card {
    pub name: &'static str,
    pub metrics: Vec<Metric>,
}

/// A memory DC with Segoe UI at a pixel height and weight, for measuring and drawing text.
struct TextDc {
    dc: HDC,
    font: HFONT,
    old_font: HGDIOBJ,
}

impl TextDc {
    fn new(height: i32, weight: u32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let face = wide("Segoe UI");
            let font = CreateFontW(-height, 0, 0, 0, weight as _, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, (DEFAULT_PITCH | FF_DONTCARE) as _, face.as_ptr());
            let old_font = SelectObject(dc, font);
            Some(Self { dc, font, old_font })
        }
    }

    fn size(&self, text: &str) -> SIZE {
        let t: Vec<u16> = text.encode_utf16().collect();
        let mut s = SIZE { cx: 0, cy: 0 };
        unsafe { GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32, &mut s) };
        s
    }

    /// Coverage (0–1) of `texts` drawn at their (left, top) on a w×h canvas: white on black,
    /// grayscale anti-aliasing.
    fn cover(&self, w: i32, h: i32, texts: &[(i32, i32, &str)]) -> Option<Vec<f32>> {
        unsafe {
            let (bmp, bits) = dib(self.dc, w, h);
            if bmp.is_null() {
                return None;
            }
            let old_bmp = SelectObject(self.dc, bmp);
            SetTextColor(self.dc, 0x00FF_FFFF);
            SetBkMode(self.dc, TRANSPARENT as _);
            for (x, y, text) in texts {
                let t: Vec<u16> = text.encode_utf16().collect();
                TextOutW(self.dc, *x, *y, t.as_ptr(), t.len() as i32);
            }
            GdiFlush();
            let cover = std::slice::from_raw_parts(bits, (w * h * 4) as usize).chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2]) as f32 / 255.0).collect();
            SelectObject(self.dc, old_bmp);
            DeleteObject(bmp);
            Some(cover)
        }
    }
}

impl Drop for TextDc {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_font);
            DeleteObject(self.font);
            DeleteDC(self.dc);
        }
    }
}

/// Lays out n boxes of the given widths and one height: side by side or stacked (stacked
/// boxes all take the widest width). Returns [x, y, w, h] per box and the total size.
fn arrange(widths: &[i32], h: i32, gap: i32, layout: Layout) -> (Vec<[i32; 4]>, i32, i32) {
    let widest = widths.iter().copied().max().unwrap_or(1);
    let mut boxes = Vec::with_capacity(widths.len());
    let mut at = 0;
    for &bw in widths {
        match layout {
            Layout::Row => {
                boxes.push([at, 0, bw, h]);
                at += bw + gap;
            }
            Layout::Column => {
                boxes.push([0, at, widest, h]);
                at += h + gap;
            }
        }
    }
    let total = (at - gap).max(1);
    match layout {
        Layout::Row => (boxes, total, h),
        Layout::Column => (boxes, widest, total),
    }
}

fn in_box(b: &[i32; 4], x: i32, y: i32) -> bool {
    x >= b[0] && x < b[0] + b[2] && y >= b[1] && y < b[1] + b[3]
}

/// (r, g, b) of 0xRRGGBB.
fn rgb(c: u32) -> (f32, f32, f32) {
    ((c >> 16 & 255) as f32, (c >> 8 & 255) as f32, (c & 255) as f32)
}

/// Paints premultiplied colors front to back over one pixel.
struct Pixel([f32; 4]);

impl Pixel {
    /// `c` is a straight (r, g, b, alpha) color, `cov` how much of the pixel it covers.
    fn over(&mut self, c: (f32, f32, f32, f32), cov: f32) {
        let a = c.3 * cov;
        let p = &mut self.0;
        *p = [c.0 * a + p[0] * (1.0 - a), c.1 * a + p[1] * (1.0 - a), c.2 * a + p[2] * (1.0 - a), a + p[3] * (1.0 - a)];
    }

    fn store(&self, out: &mut [u8], i: usize) {
        out[i] = self.0[2].round() as u8;
        out[i + 1] = self.0[1].round() as u8;
        out[i + 2] = self.0[0].round() as u8;
        out[i + 3] = (self.0[3] * 255.0).round() as u8;
    }
}

/// Text drawn in one color: its coverage over the whole canvas.
struct Ink {
    color: (f32, f32, f32, f32),
    cover: Vec<f32>,
}

/// The overlay's dark box with a faint border; returns how much of the pixel is inside the
/// border (where content goes).
fn card_back(p: &mut Pixel, b: &[i32; 4], x: i32, y: i32, opacity: u32, radius: f32, line: f32) -> f32 {
    let d = rounded_rect_sdf((x - b[0]) as f32 + 0.5, (y - b[1]) as f32 + 0.5, b[2] as f32, b[3] as f32, radius);
    let inside = (0.5 - d).clamp(0.0, 1.0);
    let inner = (0.5 - (d + line)).clamp(0.0, 1.0);
    p.over((32.0, 32.0, 32.0, opacity.min(100) as f32 / 100.0), inside);
    p.over((255.0, 255.0, 255.0, 0.16), inside - inner);
    inner
}

/// Draws the badges: 4 px or square corners, Segoe UI 13 px, like the main window's header.
/// Returns width, height and premultiplied BGRA pixels.
pub(crate) fn render(texts: &[String], style: Style, rounded: bool, scale: f32, layout: Layout) -> Option<(i32, i32, Vec<u8>)> {
    if texts.is_empty() {
        return None;
    }
    let px = |v: f32| (v * scale).round() as i32;
    let (pad, bh, gap, radius) = (px(10.0), px(26.0), px(6.0), if rounded { 4.0 * scale } else { 0.0 });
    // (r, g, b, alpha) straight colors.
    let (fill, border, ink) = match style {
        Style::Dark => ((255.0, 255.0, 255.0, 0.07), (255.0, 255.0, 255.0, 0.14), (255.0, 255.0, 255.0, 1.0)),
        Style::Light => ((255.0, 255.0, 255.0, 0.70), (0.0, 0.0, 0.0, 0.13), (27.0, 27.0, 27.0, 1.0)),
    };
    let td = TextDc::new(px(13.0), FW_NORMAL)?;
    let sizes: Vec<SIZE> = texts.iter().map(|t| td.size(t)).collect();
    let widths: Vec<i32> = sizes.iter().map(|s| s.cx + 2 * pad).collect();
    let (boxes, w, h) = arrange(&widths, bh, gap, layout);
    let items: Vec<(i32, i32, &str)> =
        boxes.iter().zip(texts.iter().zip(&sizes)).map(|(b, (t, s))| (b[0] + (b[2] - s.cx) / 2, b[1] + (bh - s.cy) / 2, t.as_str())).collect();
    let cover = td.cover(w, h, &items)?;

    // Shapes and text, composited back to front in premultiplied alpha.
    let line = scale.round().max(1.0);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let Some(b) = boxes.iter().find(|b| in_box(b, x, y)) else { continue };
            let d = rounded_rect_sdf((x - b[0]) as f32 + 0.5, (y - b[1]) as f32 + 0.5, b[2] as f32, b[3] as f32, radius);
            let inside = (0.5 - d).clamp(0.0, 1.0);
            let inner = (0.5 - (d + line)).clamp(0.0, 1.0);
            let mut p = Pixel([0.0; 4]);
            p.over(fill, inside);
            p.over(border, inside - inner);
            p.over(ink, cover[(y * w + x) as usize] * inner);
            p.store(&mut out, ((y * w + x) * 4) as usize);
        }
    }
    Some((w, h, out))
}

/// The overlay's numbers mode: one badge per card, the name dimmed and each value in its
/// color ("CPU  53°  23%"). Motherboard sensors and fans also name each value, dimmed.
pub(crate) fn render_tags(cards: &[Card], opacity: u32, rounded: bool, scale: f32, layout: Layout) -> Option<(i32, i32, Vec<u8>)> {
    if cards.is_empty() {
        return None;
    }
    let px = |v: f32| (v * scale).round() as i32;
    let (pad, bh, gap, space, radius) = (px(10.0), px(26.0), px(6.0), px(9.0), if rounded { 4.0 * scale } else { 0.0 });
    let td = TextDc::new(px(13.0), FW_NORMAL)?;
    // Each card's pieces: (text, color), laid out left to right.
    let pieces: Vec<Vec<(&str, (f32, f32, f32, f32))>> = cards
        .iter()
        .map(|c| {
            let dim = (255.0, 255.0, 255.0, 0.72);
            let named = matches!(c.name, "Board" | "Fans");
            let mut v = vec![(c.name, dim)];
            for m in &c.metrics {
                let (r, g, b) = rgb(m.color);
                if named {
                    v.push((m.label.as_str(), (255.0, 255.0, 255.0, 0.55)));
                }
                v.push((m.value.as_str(), (r, g, b, 1.0)));
            }
            v
        })
        .collect();
    let widths: Vec<i32> = pieces.iter().map(|p| 2 * pad + p.iter().map(|(t, _)| td.size(t).cx).sum::<i32>() + space * (p.len() as i32 - 1)).collect();
    let (boxes, w, h) = arrange(&widths, bh, gap, layout);
    // One ink per piece position and color.
    let mut inks: Vec<Ink> = Vec::new();
    let mut groups: Vec<((f32, f32, f32, f32), Vec<(i32, i32, &str)>)> = Vec::new();
    for (b, p) in boxes.iter().zip(&pieces) {
        let mut x = b[0] + pad;
        for (text, color) in p {
            let s = td.size(text);
            let item = (x, b[1] + (bh - s.cy) / 2, *text);
            match groups.iter_mut().find(|g| g.0 == *color) {
                Some(g) => g.1.push(item),
                None => groups.push((*color, vec![item])),
            }
            x += s.cx + space;
        }
    }
    for (color, items) in &groups {
        inks.push(Ink { color: *color, cover: td.cover(w, h, items)? });
    }

    let line = scale.round().max(1.0);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let Some(b) = boxes.iter().find(|b| in_box(b, x, y)) else { continue };
            let mut p = Pixel([0.0; 4]);
            let inner = card_back(&mut p, b, x, y, opacity, radius, line);
            let at = (y * w + x) as usize;
            for ink in &inks {
                p.over(ink.color, ink.cover[at] * inner);
            }
            p.store(&mut out, at * 4);
        }
    }
    Some((w, h, out))
}

/// Signed distance from (x, y) to a w×h rectangle at the origin with corner radius r.
fn rounded_rect_sdf(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hx, hy) = (w / 2.0, h / 2.0);
    let qx = (x - hx).abs() - (hx - r);
    let qy = (y - hy).abs() - (hy - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// One value's graph on the canvas: its columns' line heights and color.
struct Plot {
    x: i32,
    cols: i32,
    top: f32,
    bottom: f32,
    pts: Vec<Option<f32>>,
    color: (f32, f32, f32),
}

/// The overlay's graph mode: per card the part's name on top, then its values side by side
/// (temperature left, load right), each with a small label, a big number in its color and
/// the last minutes as a line underneath. The full width of a graph holds `slots` samples; a
/// shorter history (just started) fills it from the right.
/// Returns width, height and premultiplied BGRA pixels.
pub(crate) fn render_cards(cards: &[Card], slots: usize, opacity: u32, rounded: bool, scale: f32, layout: Layout) -> Option<(i32, i32, Vec<u8>)> {
    if cards.is_empty() {
        return None;
    }
    let px = |v: f32| (v * scale).round() as i32;
    let (pad, gap, half, split, graph_h) = (px(10.0), px(6.0), px(96.0), px(19.0), px(26.0));
    let radius = if rounded { 4.0 * scale } else { 0.0 };
    let names = TextDc::new(px(13.0), FW_NORMAL)?;
    let labels = TextDc::new(px(11.0), FW_NORMAL)?;
    let big = TextDc::new(px(18.0), FW_SEMIBOLD)?;
    // Rows inside a card, from the top.
    let name_y = px(8.0);
    let label_y = name_y + names.size("CPU").cy + px(2.0);
    let big_y = label_y + labels.size("Temp").cy;
    let graph_y = big_y + big.size("53°").cy + px(4.0);
    let ch = graph_y + graph_h + px(9.0);

    // Each value's column: at least `half`, wider for a long label or value.
    let cols: Vec<Vec<i32>> = cards
        .iter()
        .map(|c| c.metrics.iter().map(|m| half.max(labels.size(&m.label).cx + px(4.0)).max(big.size(&m.value).cx + px(6.0))).collect())
        .collect();
    let widths: Vec<i32> = cols
        .iter()
        .map(|cw| {
            let n = cw.len().max(1) as i32;
            2 * pad + cw.iter().sum::<i32>() + (n - 1) * split
        })
        .collect();
    let (boxes, w, h) = arrange(&widths, ch, gap, layout);

    // Where each value goes; stacked cards share the widest width, so values spread out.
    let mut name_items = Vec::new();
    let mut label_items = Vec::new();
    let mut value_groups: Vec<(u32, Vec<(i32, i32, &str)>)> = Vec::new();
    let mut plots: Vec<Vec<Plot>> = Vec::new();
    let mut dividers: Vec<Vec<i32>> = Vec::new();
    for ((b, c), (cw, natural)) in boxes.iter().zip(cards).zip(cols.iter().zip(&widths)) {
        name_items.push((b[0] + pad, b[1] + name_y, c.name));
        let n = c.metrics.len().max(1) as i32;
        // Stacked cards share the widest width: the extra goes evenly to the columns.
        let extra = (b[2] - natural) / n;
        let mut card_plots = Vec::new();
        let mut card_dividers = Vec::new();
        let mut hx = b[0] + pad;
        for (j, m) in c.metrics.iter().enumerate() {
            let hw = cw[j] + extra;
            if j > 0 {
                card_dividers.push(hx - split / 2 - 1);
            }
            label_items.push((hx, b[1] + label_y, m.label.as_str()));
            let item = (hx, b[1] + big_y, m.value.as_str());
            match value_groups.iter_mut().find(|g| g.0 == m.color) {
                Some(g) => g.1.push(item),
                None => value_groups.push((m.color, vec![item])),
            }
            let (top, bottom) = ((b[1] + graph_y) as f32 + 1.0, (b[1] + graph_y + graph_h) as f32);
            card_plots.push(Plot {
                x: hx,
                cols: hw.max(2),
                top,
                bottom,
                pts: graph_line(&m.history, m.scale, slots, hw.max(2) as usize, top, bottom),
                color: rgb(m.color),
            });
            hx += hw + split;
        }
        plots.push(card_plots);
        dividers.push(card_dividers);
    }
    let mut inks = vec![
        Ink { color: (255.0, 255.0, 255.0, 0.72), cover: names.cover(w, h, &name_items)? },
        Ink { color: (255.0, 255.0, 255.0, 0.60), cover: labels.cover(w, h, &label_items)? },
    ];
    for (color, items) in &value_groups {
        let (r, g, b) = rgb(*color);
        inks.push(Ink { color: (r, g, b, 1.0), cover: big.cover(w, h, items)? });
    }

    let line = scale.round().max(1.0);
    let half_line = 0.8 * scale; // half the graph line's width
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let Some(i) = boxes.iter().position(|b| in_box(b, x, y)) else { continue };
            let b = &boxes[i];
            let mut p = Pixel([0.0; 4]);
            let inner = card_back(&mut p, b, x, y, opacity, radius, line);
            // A thin line between the values.
            if dividers[i].contains(&x) && y >= b[1] + label_y && y < b[1] + graph_y + graph_h {
                p.over((255.0, 255.0, 255.0, 0.12), inner);
            }
            let fy = y as f32 + 0.5;
            for plot in &plots[i] {
                let col = x - plot.x;
                if col < -2 || col > plot.cols + 1 || fy < plot.top - 3.0 || fy > plot.bottom + 1.0 {
                    continue;
                }
                let (r, g, bl) = plot.color;
                // A soft fill under the line, then the line itself.
                if col >= 0 && col < plot.cols {
                    if let Some(yl) = plot.pts[col as usize] {
                        if fy > yl {
                            let fade = 1.0 - ((fy - yl) / (plot.bottom - yl).max(1.0)).min(1.0);
                            p.over((r, g, bl, 0.10 + 0.22 * fade), (plot.bottom - fy + 0.5).clamp(0.0, 1.0) * inner);
                        }
                    }
                }
                let lx = (x - plot.x) as f32 + 0.5;
                let mut dist = f32::MAX;
                for k in (col - 2).max(0)..=(col + 2).min(plot.cols - 2) {
                    if let (Some(y0), Some(y1)) = (plot.pts[k as usize], plot.pts[k as usize + 1]) {
                        dist = dist.min(segment_distance(lx, fy, k as f32 + 0.5, y0, k as f32 + 1.5, y1));
                    }
                }
                if dist < f32::MAX {
                    p.over((r, g, bl, 1.0), (half_line + 0.5 - dist).clamp(0.0, 1.0) * inner);
                }
            }
            let at = (y * w + x) as usize;
            for ink in &inks {
                p.over(ink.color, ink.cover[at] * inner);
            }
            p.store(&mut out, at * 4);
        }
    }
    Some((w, h, out))
}

/// The y of the line at each of `cols` columns between `top` and `bottom`. The newest sample
/// is at the last column and the full width spans `slots` samples.
fn graph_line(history: &[f32], scale: Scale, slots: usize, cols: usize, top: f32, bottom: f32) -> Vec<Option<f32>> {
    let n = history.len().min(slots);
    let samples = &history[history.len() - n..];
    if n < 2 {
        return vec![None; cols];
    }
    let (lo, hi) = scale.bounds(samples);
    let span = (hi - lo).max(1e-3);
    let first = (slots - n) as f32; // the slot of the oldest sample
    (0..cols)
        .map(|c| {
            let slot = c as f32 / (cols - 1) as f32 * (slots - 1) as f32;
            if slot < first {
                return None;
            }
            let at = slot - first;
            let (a, frac) = (at.floor() as usize, at.fract());
            let v = if a + 1 < n { samples[a] + (samples[a + 1] - samples[a]) * frac } else { samples[n - 1] };
            Some(bottom - ((v - lo) / span).clamp(0.0, 1.0) * (bottom - top))
        })
        .collect()
}

/// Distance from (px, py) to the segment (x0, y0)-(x1, y1).
fn segment_distance(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let t = (((px - x0) * dx + (py - y0) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    ((px - x0 - t * dx).powi(2) + (py - y0 - t * dy).powi(2)).sqrt()
}
