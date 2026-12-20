// SPDX-License-Identifier: GPL-3.0-or-later
//! The temperature overlay: the same badges as on the taskbar, in a small window that stays on
//! top of everything, games included when they run borderless or windowed (exclusive fullscreen
//! hides it). Drag it anywhere on any screen; click it for the quick panel. Locked, it ignores
//! the mouse so clicks reach whatever is underneath.
//!
//! Its position lives in %APPDATA%\fanctl\overlay.txt ("x,y"), written only here;
//! Settings' "Reset position" deletes the file.
use std::cell::Cell;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::sys::wide;
use crate::taskbar::{present, render, Style};

const CLASS: &str = "fanctl.overlay";

pub fn position_file() -> PathBuf {
    fanctl_rgb::log::dir().join("overlay.txt")
}

fn saved_position() -> Option<(i32, i32)> {
    let text = std::fs::read_to_string(position_file()).ok()?;
    let (x, y) = text.trim().split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn save_position(x: i32, y: i32) {
    if let Err(e) = std::fs::write(position_file(), format!("{x},{y}")) {
        fanctl_rgb::log::log(&format!("Could not save the overlay position: {e}"));
    }
}

thread_local! {
    /// While the left button is down: cursor and window position at the press, and whether
    /// it has been dragged (a press without a drag is a click).
    static DRAG: Cell<Option<(POINT, POINT, bool)>> = const { Cell::new(None) };
}

#[derive(Clone, PartialEq)]
struct Look {
    texts: Vec<String>,
    rounded: bool,
    dpi: u32,
}

pub struct Overlay {
    hwnd: HWND,
    drawn: Option<(Look, i32, i32)>,
    locked: bool,
}

impl Overlay {
    pub fn new() -> Self {
        Self { hwnd: std::ptr::null_mut(), drawn: None, locked: false }
    }

    /// Shows `texts` (none = hidden). Locked = clicks go through.
    pub fn update(&mut self, texts: &[String], rounded: bool, locked: bool) {
        if texts.is_empty() {
            self.destroy();
            return;
        }
        unsafe {
            if self.hwnd.is_null() || IsWindow(self.hwnd) == 0 {
                self.hwnd = create(locked);
                self.locked = locked;
                self.drawn = None;
                if self.hwnd.is_null() {
                    return;
                }
            }
            if locked != self.locked {
                let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
                let ex = if locked { ex | WS_EX_TRANSPARENT as isize } else { ex & !(WS_EX_TRANSPARENT as isize) };
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
                self.locked = locked;
            }
            if DRAG.get().is_some() {
                return;
            }
            let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(self.hwnd).max(96);
            let look = Look { texts: texts.to_vec(), rounded, dpi };
            let (w, h) = match &self.drawn {
                Some((l, w, h)) if *l == look => (*w, *h),
                _ => {
                    let Some((w, h, pixels)) = render(texts, Style::Overlay, rounded, dpi as f32 / 96.0) else { return };
                    if !present(self.hwnd, w, h, &pixels) {
                        return;
                    }
                    self.drawn = Some((look, w, h));
                    (w, h)
                }
            };
            // Where it was dragged to, or the top-left of the main screen; re-asserting
            // "topmost" each time keeps it above windows that also want to be on top.
            let (x, y) = saved_position().filter(|&(x, y)| on_screen(x, y, w, h)).unwrap_or_else(|| default_position(dpi));
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    fn destroy(&mut self) {
        if !self.hwnd.is_null() {
            unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = std::ptr::null_mut();
        }
        self.drawn = None;
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.destroy();
    }
}

fn on_screen(x: i32, y: i32, w: i32, h: i32) -> bool {
    let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
    !unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_null()
}

fn default_position(dpi: u32) -> (i32, i32) {
    let margin = (16 * dpi / 96) as i32;
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return (margin, margin);
        }
        (mi.rcWork.left + margin, mi.rcWork.top + margin)
    }
}

fn cursor() -> POINT {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    p
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_LBUTTONDOWN => {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(h, &mut r);
                DRAG.set(Some((cursor(), POINT { x: r.left, y: r.top }, false)));
                SetCapture(h);
                0
            }
            WM_MOUSEMOVE => {
                if let Some((start, win, moved)) = DRAG.get() {
                    let now = cursor();
                    let (dx, dy) = (now.x - start.x, now.y - start.y);
                    if moved || dx.abs() + dy.abs() > 3 {
                        SetWindowPos(h, std::ptr::null_mut(), win.x + dx, win.y + dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        DRAG.set(Some((start, win, true)));
                    }
                }
                0
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if let Some((_, _, moved)) = DRAG.take() {
                    if moved {
                        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                        GetWindowRect(h, &mut r);
                        save_position(r.left, r.top);
                    } else if msg == WM_LBUTTONUP {
                        crate::tray::toggle_flyout();
                    }
                }
                if msg == WM_LBUTTONUP {
                    ReleaseCapture();
                }
                0
            }
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL));
                1
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}

unsafe fn create(locked: bool) -> HWND {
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
        let mut ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if locked {
            ex |= WS_EX_TRANSPARENT;
        }
        CreateWindowExW(
            ex,
            class.as_ptr(),
            wide("Fanctl overlay").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    }
}
