// SPDX-License-Identifier: GPL-3.0-or-later
//! The main window's own title bar: the name, the tabs, the temperatures and the window
//! buttons in one row, instead of a Windows title bar with the tabs under it.
//!
//! The window keeps its normal frame (resizing, shadow, rounded corners); only the caption
//! is taken over. Windows asks what is under the pointer (`WM_NCHITTEST`) and we answer
//! "caption" or "maximize button", so dragging, double-click, the right-click menu, snapping
//! and the Windows 11 snap layouts all keep working.
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, StrokeKind, Ui};
use fanctl_core::ipc::Snapshot;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::sys;
use crate::theme::{self, rgb, st, Th};

pub const HEIGHT: f32 = 44.0;
const BTN_W: f32 = 46.0;
const TABS_W: f32 = 342.0;

/// Where things are, in the window's physical pixels, for the hit test.
#[derive(Clone, Copy, Default)]
struct Layout {
    height: i32,
    /// Left and right of the tabs (they take clicks; the rest of the bar drags the window).
    tabs: (i32, i32),
    /// Left edge of the three buttons, and one button's width.
    buttons: i32,
    button_w: i32,
}

static LAYOUT: Mutex<Layout> = Mutex::new(Layout { height: 0, tabs: (0, 0), buttons: 0, button_w: 0 });
static OLD_PROC: AtomicIsize = AtomicIsize::new(0);
/// The button under the pointer and the one being pressed, as hit-test codes (0: none).
static HOVER: AtomicUsize = AtomicUsize::new(0);
static PRESSED: AtomicUsize = AtomicUsize::new(0);
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Takes over the caption of the window called `title`; safe to call every frame.
pub fn install(title: &str, ctx: &egui::Context) {
    if OLD_PROC.load(Ordering::Relaxed) != 0 {
        return;
    }
    let Some(h) = sys::find_window(title) else { return };
    let _ = CTX.set(ctx.clone());
    unsafe {
        OLD_PROC.store(GetWindowLongPtrW(h, GWLP_WNDPROC), Ordering::Relaxed);
        SetWindowLongPtrW(h, GWLP_WNDPROC, proc as *const () as isize);
        // Ask for the frame to be worked out again, now without the caption.
        SetWindowPos(h, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Saves where the window is at the moments it may be the last chance to: after a move or
/// resize, before minimizing, on closing and when Windows shuts down.
fn remember(h: HWND, msg: u32, w: WPARAM) {
    let leaving = match msg {
        WM_EXITSIZEMOVE | WM_CLOSE => true,
        WM_ENDSESSION => w != 0,
        WM_SYSCOMMAND => w as u32 & 0xFFF0 == SC_MINIMIZE,
        _ => false,
    };
    if leaving {
        crate::winplace::save(h);
    }
}

fn repaint() {
    if let Some(c) = CTX.get() {
        c.request_repaint();
    }
}

fn is_button(code: usize) -> bool {
    [HTMINBUTTON, HTMAXBUTTON, HTCLOSE].iter().any(|&b| b as usize == code)
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let old: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(OLD_PROC.load(Ordering::Relaxed)) };
    let pass = || unsafe { CallWindowProcW(old, h, msg, w, l) };
    let resize_border = || unsafe {
        let dpi = GetDpiForWindow(h);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    };
    remember(h, msg, w);
    match msg {
        WM_NCCALCSIZE if w != 0 => {
            // Windows' own sides and bottom, but no caption: the client starts at the top.
            let params = l as *mut NCCALCSIZE_PARAMS;
            let top = unsafe { (*params).rgrc[0].top };
            let result = pass();
            // A maximized window hangs over the screen edge by the border's width.
            let over = if unsafe { IsZoomed(h) } != 0 { resize_border() } else { 0 };
            unsafe { (*params).rgrc[0].top = top + over };
            result
        }
        WM_NCHITTEST => {
            let hit = pass();
            if hit != HTCLIENT as LRESULT {
                return hit;
            }
            let mut pt = POINT { x: l as u16 as i16 as i32, y: (l >> 16) as u16 as i16 as i32 };
            unsafe { ScreenToClient(h, &mut pt) };
            let at = *LAYOUT.lock().unwrap_or_else(|e| e.into_inner());
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(h, &mut rc) };
            let code = if unsafe { IsZoomed(h) } == 0 && pt.y < resize_border() {
                if pt.x < resize_border() * 2 {
                    HTTOPLEFT
                } else if pt.x > rc.right - resize_border() * 2 {
                    HTTOPRIGHT
                } else {
                    HTTOP
                }
            } else if pt.y >= at.height {
                HTCLIENT
            } else if at.button_w > 0 && pt.x >= at.buttons {
                [HTMINBUTTON, HTMAXBUTTON, HTCLOSE][(((pt.x - at.buttons) / at.button_w) as usize).min(2)]
            } else if pt.x >= at.tabs.0 && pt.x < at.tabs.1 {
                HTCLIENT
            } else {
                HTCAPTION
            };
            code as LRESULT
        }
        WM_NCMOUSEMOVE => {
            let code = if is_button(w) { w } else { 0 };
            if HOVER.swap(code, Ordering::Relaxed) != code {
                repaint();
            }
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: h, dwHoverTime: 0 };
            unsafe { TrackMouseEvent(&mut track) };
            pass()
        }
        WM_NCMOUSELEAVE | WM_MOUSEMOVE => {
            if HOVER.swap(0, Ordering::Relaxed) != 0 {
                PRESSED.store(0, Ordering::Relaxed);
                repaint();
            }
            pass()
        }
        // The buttons are ours to press: Windows would draw its old ones over them.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button(w) => {
            PRESSED.store(w, Ordering::Relaxed);
            repaint();
            0
        }
        WM_NCLBUTTONUP if is_button(w) => {
            if PRESSED.swap(0, Ordering::Relaxed) == w {
                let command = match w as u32 {
                    HTMINBUTTON => SC_MINIMIZE,
                    HTMAXBUTTON if unsafe { IsZoomed(h) } != 0 => SC_RESTORE,
                    HTMAXBUTTON => SC_MAXIMIZE,
                    _ => SC_CLOSE,
                };
                unsafe { PostMessageW(h, WM_SYSCOMMAND, command as WPARAM, 0) };
            }
            repaint();
            0
        }
        _ => pass(),
    }
}

/// Draws the bar across the top of `ui` and returns once its space is used. `tabs` is `None`
/// while the setup wizard is up.
pub fn show(ui: &mut Ui, th: &Th, snap: Result<&Snapshot, ()>, tabs: Option<&mut usize>) {
    let bar = ui.available_rect_before_wrap();
    let bar = Rect::from_min_size(bar.min, vec2(bar.width(), HEIGHT));
    ui.allocate_rect(bar, Sense::hover());
    let maximized = sys::find_window(sys::MAIN_TITLE).is_some_and(|h| unsafe { IsZoomed(h) } != 0);
    let hover = HOVER.load(Ordering::Relaxed);
    let pressed = PRESSED.load(Ordering::Relaxed);
    let p = ui.painter();
    theme::fan_icon(p, pos2(bar.left() + 24.0, bar.center().y), 22.0, th.accent);
    let name = p.text(pos2(bar.left() + 42.0, bar.center().y), Align2::LEFT_CENTER, "Fanctl", theme::semibold(15.0), th.text);

    // Minimize, maximize or restore, close.
    let buttons = bar.right() - 3.0 * BTN_W;
    for (i, code) in [HTMINBUTTON, HTMAXBUTTON, HTCLOSE].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(buttons + i as f32 * BTN_W, bar.top()), vec2(BTN_W, HEIGHT));
        let close = code == HTCLOSE;
        let on = hover == code as usize;
        let mut ink = th.text;
        if on {
            let down = pressed == code as usize;
            let fill = match close {
                true => rgb(0xC42B1C).gamma_multiply(if down { 0.8 } else { 1.0 }),
                false => th.text.gamma_multiply(if down { 0.14 } else { 0.08 }),
            };
            p.rect_filled(r, 0.0, fill);
            if close {
                ink = Color32::WHITE;
            }
        }
        let c = r.center();
        let line = st(1.0, ink);
        match code {
            HTMINBUTTON => {
                p.line_segment([c + vec2(-5.0, 0.5), c + vec2(5.0, 0.5)], line);
            }
            HTMAXBUTTON if maximized => {
                p.rect_stroke(Rect::from_min_size(c + vec2(-5.0, -3.0), vec2(8.0, 8.0)), 1.0, line, StrokeKind::Inside);
                p.line_segment([c + vec2(-2.5, -5.0), c + vec2(5.0, -5.0)], line);
                p.line_segment([c + vec2(5.0, -5.0), c + vec2(5.0, 2.5)], line);
            }
            HTMAXBUTTON => {
                p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.0, line, StrokeKind::Inside);
            }
            _ => {
                p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], line);
                p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], line);
            }
        }
    }

    let tabs_rect = tabs.as_ref().map(|_| Rect::from_center_size(bar.center(), vec2(TABS_W.min(bar.width() - 2.0 * 3.0 * BTN_W), 34.0)));
    // The temperatures, left of the buttons, when there's room next to the tabs.
    let limit = tabs_rect.map_or(name.right(), |r| r.right()) + 8.0;
    match snap {
        Ok(s) => {
            let chips: Vec<_> = [("cpu.tctl", "CPU"), ("gpu0.core", "GPU")]
                .iter()
                .filter_map(|(id, label)| {
                    let c = s.sensors.iter().find(|x| x.id == *id)?.celsius?;
                    Some(p.layout_no_wrap(format!("{label}  {}", theme::temp(c)), FontId::proportional(12.5), th.text))
                })
                .collect();
            let width: f32 = chips.iter().map(|g| g.size().x + 18.0 + 6.0).sum();
            let mut x = buttons - 6.0 - width;
            if x >= limit {
                for g in chips {
                    let r = Rect::from_min_size(pos2(x, bar.center().y - 12.0), vec2(g.size().x + 18.0, 24.0));
                    p.rect(r, theme::rad(), th.surface, st(1.0, th.border), StrokeKind::Inside);
                    p.galley(r.center() - g.size() / 2.0, g, th.text);
                    x = r.right() + 6.0;
                }
            }
        }
        Err(()) => {
            p.text(pos2(buttons - 8.0, bar.center().y), Align2::RIGHT_CENTER, "● service not running", FontId::proportional(12.0), th.bad);
        }
    }

    let scale = ui.ctx().pixels_per_point();
    let px = |v: f32| (v * scale).round() as i32;
    *LAYOUT.lock().unwrap_or_else(|e| e.into_inner()) = Layout {
        height: px(bar.bottom()),
        tabs: tabs_rect.map_or((0, 0), |r| (px(r.left()), px(r.right()))),
        buttons: px(buttons),
        button_w: px(BTN_W),
    };

    if let (Some(selected), Some(r)) = (tabs, tabs_rect) {
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            theme::segmented(ui, th, r.width(), &["Dashboard", "Fans & lighting", "Settings"], selected);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;

    /// The caption takeover on a window that is never shown.
    #[test]
    fn hidden_window() {
        let title = "Fanctl title bar test";
        let h = unsafe { CreateWindowExW(0, sys::wide("BUTTON").as_ptr(), sys::wide(title).as_ptr(), WS_OVERLAPPEDWINDOW, 100, 100, 1000, 700, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null()) };
        assert!(!h.is_null());
        install(title, &egui::Context::default());

        // The client area now starts at the very top of the window.
        let mut window: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetWindowRect(h, &mut window) };
        let mut origin = POINT { x: 0, y: 0 };
        unsafe { ClientToScreen(h, &mut origin) };
        assert_eq!(origin.y, window.top);
        assert!(origin.x > window.left, "the side border is still there");

        *LAYOUT.lock().unwrap() = Layout { height: 44, tabs: (300, 600), buttons: 800, button_w: 46 };
        let hit = |x: i32, y: i32| {
            let (sx, sy) = (origin.x + x, origin.y + y);
            unsafe { SendMessageW(h, WM_NCHITTEST, 0, ((sy as u16 as u32) << 16 | sx as u16 as u32) as LPARAM) as i32 }
        };
        assert_eq!(hit(100, 20), HTCAPTION as i32);
        assert_eq!(hit(400, 20), HTCLIENT as i32);
        assert_eq!(hit(810, 20), HTMINBUTTON as i32);
        assert_eq!(hit(856, 20), HTMAXBUTTON as i32);
        assert_eq!(hit(900, 20), HTCLOSE as i32);
        assert_eq!(hit(400, 1), HTTOP as i32);
        assert_eq!(hit(100, 200), HTCLIENT as i32);
        unsafe { DestroyWindow(h) };
    }
}
