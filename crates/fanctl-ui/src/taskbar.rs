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
                let Some((w, h, pixels)) = render(texts, style, rounded, scale) else { return false };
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

/// How the badges are filled.
#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    /// On a light or dark taskbar: Windows 11 control colors, a faint fill and border.
    Light,
    Dark,
    /// Floating over anything (games included): dark, with the background opacity (percent)
    /// chosen in Settings, semibold digits and a dark outline around them so they stay
    /// readable over any color.
    Overlay(u32),
}

/// Draws the badges: 4 px or square corners, Segoe UI 13 px, like the main window's header.
/// Returns width, height and premultiplied BGRA pixels.
pub(crate) fn render(texts: &[String], style: Style, rounded: bool, scale: f32) -> Option<(i32, i32, Vec<u8>)> {
    let px = |v: f32| (v * scale).round() as i32;
    let (pad, h, gap, radius) = (px(10.0), px(26.0), px(6.0), if rounded { 4.0 * scale } else { 0.0 });
    let overlay = matches!(style, Style::Overlay(_));
    // (r, g, b, alpha) straight colors.
    let (fill, border, ink) = match style {
        Style::Dark => ((255.0, 255.0, 255.0, 0.07), (255.0, 255.0, 255.0, 0.14), (255.0, 255.0, 255.0, 1.0)),
        Style::Light => ((255.0, 255.0, 255.0, 0.70), (0.0, 0.0, 0.0, 0.13), (27.0, 27.0, 27.0, 1.0)),
        Style::Overlay(opacity) => ((32.0, 32.0, 32.0, opacity.min(100) as f32 / 100.0), (255.0, 255.0, 255.0, 0.24), (255.0, 255.0, 255.0, 1.0)),
    };
    let weight = if overlay { FW_SEMIBOLD } else { FW_NORMAL };
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let face = wide("Segoe UI");
        let font = CreateFontW(-px(13.0), 0, 0, 0, weight as _, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, (DEFAULT_PITCH | FF_DONTCARE) as _, face.as_ptr());
        let old_font = SelectObject(dc, font);
        let wtexts: Vec<Vec<u16>> = texts.iter().map(|t| t.encode_utf16().collect()).collect();
        let sizes: Vec<SIZE> = wtexts
            .iter()
            .map(|t| {
                let mut s = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(dc, t.as_ptr(), t.len() as i32, &mut s);
                s
            })
            .collect();
        // Badge boxes, left to right.
        let mut boxes = Vec::new();
        let mut x = 0;
        for s in &sizes {
            boxes.push((x, s.cx + 2 * pad));
            x += s.cx + 2 * pad + gap;
        }
        let w = (x - gap).max(1);

        // Text coverage: white on black, grayscale anti-aliasing.
        let (bmp, bits) = dib(dc, w, h);
        if bmp.is_null() {
            SelectObject(dc, old_font);
            DeleteObject(font);
            DeleteDC(dc);
            return None;
        }
        let old_bmp = SelectObject(dc, bmp);
        SetTextColor(dc, 0x00FF_FFFF);
        SetBkMode(dc, TRANSPARENT as _);
        for ((bx, bw), (t, s)) in boxes.iter().zip(wtexts.iter().zip(&sizes)) {
            TextOutW(dc, bx + (bw - s.cx) / 2, (h - s.cy) / 2, t.as_ptr(), t.len() as i32);
        }
        GdiFlush();
        let cover: Vec<f32> = std::slice::from_raw_parts(bits, (w * h * 4) as usize).chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2]) as f32 / 255.0).collect();
        SelectObject(dc, old_bmp);
        DeleteObject(bmp);
        SelectObject(dc, old_font);
        DeleteObject(font);
        DeleteDC(dc);

        // Shapes and text, composited back to front in premultiplied alpha.
        let line = scale.round().max(1.0);
        // The overlay's outline: the text grown by a line width, drawn dark under it.
        let halo: Vec<f32> = if overlay {
            let r = line as i32;
            (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let mut m = 0.0f32;
                    for yy in (y - r).max(0)..=(y + r).min(h - 1) {
                        for xx in (x - r).max(0)..=(x + r).min(w - 1) {
                            m = m.max(cover[(yy * w + xx) as usize]);
                        }
                    }
                    m
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let Some(&(bx, bw)) = boxes.iter().find(|(bx, bw)| x >= *bx && x < bx + bw) else { continue };
                let d = rounded_rect_sdf(x as f32 + 0.5 - bx as f32, y as f32 + 0.5, bw as f32, h as f32, radius);
                let inside = (0.5 - d).clamp(0.0, 1.0);
                let inner = (0.5 - (d + line)).clamp(0.0, 1.0);
                let mut acc = [0.0f32; 4]; // premultiplied r, g, b, a
                let mut over = |c: (f32, f32, f32, f32), cov: f32| {
                    let a = c.3 * cov;
                    acc = [c.0 * a + acc[0] * (1.0 - a), c.1 * a + acc[1] * (1.0 - a), c.2 * a + acc[2] * (1.0 - a), a + acc[3] * (1.0 - a)];
                };
                over(fill, inside);
                over(border, inside - inner);
                if overlay {
                    over((0.0, 0.0, 0.0, 0.65), halo[(y * w + x) as usize] * inner);
                }
                over(ink, cover[(y * w + x) as usize] * inner);
                let i = ((y * w + x) * 4) as usize;
                out[i] = acc[2].round() as u8;
                out[i + 1] = acc[1].round() as u8;
                out[i + 2] = acc[0].round() as u8;
                out[i + 3] = (acc[3] * 255.0).round() as u8;
            }
        }
        Some((w, h, out))
    }
}

/// Signed distance from (x, y) to a w×h rectangle at the origin with corner radius r.
fn rounded_rect_sdf(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hx, hy) = (w / 2.0, h / 2.0);
    let qx = (x - hx).abs() - (hx - r);
    let qy = (y - hy).abs() - (hy - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}
