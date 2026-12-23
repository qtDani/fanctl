// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the main window was last, so it opens there again (Settings → General). Kept in
//! %APPDATA%\fanctl\window.txt as "left,top,width,height", plus a line "maximized".
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONULL};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::sys;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    rect: (i32, i32, i32, i32),
    maximized: bool,
}

fn path() -> std::path::PathBuf {
    fanctl_rgb::log::dir().join("window.txt")
}

fn parse(text: &str) -> Option<Place> {
    let mut lines = text.lines().map(str::trim);
    let n: Vec<i32> = lines.next()?.split(',').map(|v| v.parse().ok()).collect::<Option<_>>()?;
    let [x, y, w, h] = n[..] else { return None };
    (w > 0 && h > 0).then(|| Place { rect: (x, y, w, h), maximized: lines.any(|l| l == "maximized") })
}

fn format(p: Place) -> String {
    let (x, y, w, h) = p.rect;
    format!("{x},{y},{w},{h}\r\n{}", if p.maximized { "maximized\r\n" } else { "" })
}

fn read() -> Option<Place> {
    parse(&std::fs::read_to_string(path()).ok()?)
}

/// The window's place now; `None` while it's minimized (the last one saved stands).
fn current(h: HWND) -> Option<Place> {
    unsafe {
        if IsIconic(h) != 0 || IsWindowVisible(h) == 0 {
            return None;
        }
        // The rectangle as it is on screen, so a snapped window comes back snapped-sized.
        // Maximized, keep the size it had before, for when it's restored.
        if IsZoomed(h) != 0 {
            let before = read().map(|p| p.rect);
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            // A new maximize on another monitor must reopen on that monitor.
            let rect = before.filter(|b| same_monitor(*b, &r)).unwrap_or((r.left + 60, r.top + 60, 1040, 720));
            return Some(Place { rect, maximized: true });
        }
        let mut r: RECT = std::mem::zeroed();
        (GetWindowRect(h, &mut r) != 0).then(|| Place { rect: (r.left, r.top, r.right - r.left, r.bottom - r.top), maximized: false })
    }
}

fn to_rect((x, y, w, h): (i32, i32, i32, i32)) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

fn same_monitor(a: (i32, i32, i32, i32), b: &RECT) -> bool {
    unsafe { MonitorFromRect(&to_rect(a), MONITOR_DEFAULTTONULL) == MonitorFromRect(b, MONITOR_DEFAULTTONULL) }
}

pub fn save(h: HWND) {
    if let Some(p) = current(h) {
        if let Err(e) = std::fs::write(path(), format(p)) {
            fanctl_rgb::log::log(&format!("Could not save the window's place: {e}"));
        }
    }
}

/// Puts the window back where it was, the first time it's called. A place on a monitor that
/// is no longer there is left alone.
pub fn restore_once(title: &str, wanted: bool) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) {
        return;
    }
    let Some(h) = sys::find_window(title) else { return };
    DONE.store(true, Ordering::Relaxed);
    if wanted {
        if let Some(p) = read() {
            apply(h, p);
        }
    }
}

fn apply(h: HWND, p: Place) {
    let (x, y, w, ht) = p.rect;
    unsafe {
        if MonitorFromRect(&to_rect(p.rect), MONITOR_DEFAULTTONULL).is_null() {
            return;
        }
        // Twice: moving to a monitor with another scaling resizes the window on the way.
        for _ in 0..2 {
            SetWindowPos(h, std::ptr::null_mut(), x, y, w, ht, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        if p.maximized {
            ShowWindow(h, SW_MAXIMIZE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes() {
        for p in [Place { rect: (-1200, -250, 1078, 624), maximized: false }, Place { rect: (10, 20, 1040, 720), maximized: true }] {
            assert_eq!(parse(&format(p)), Some(p));
        }
        for bad in ["", "1,2,3", "1,2,0,5", "a,b,c,d"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    /// A saved place lands on a window exactly (hidden, so nothing shows).
    #[test]
    fn applies_to_a_window() {
        let h = unsafe { CreateWindowExW(0, sys::wide("BUTTON").as_ptr(), sys::wide("Fanctl place test").as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, 300, 200, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null()) };
        apply(h, Place { rect: (120, 140, 900, 600), maximized: false });
        let mut r: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetWindowRect(h, &mut r) };
        assert_eq!((r.left, r.top, r.right, r.bottom), (120, 140, 1020, 740));
        unsafe { DestroyWindow(h) };
    }
}
