// SPDX-License-Identifier: GPL-3.0-or-later
//! The temperature overlay: the same badges as on the taskbar, in a small window that stays on
//! top of everything, games included when they run borderless or windowed (exclusive fullscreen
//! hides it). Drag it anywhere on any screen; click it for the quick panel; right-click it to
//! pin it (it can't be dragged then) or unpin it. The tray menu and Settings can too. It never
//! goes past the edge of a screen. It shows the chosen readings (temperatures, usage, memory)
//! as badges or as small graphs, in a row or a column.
//!
//! Where it is lives in %APPDATA%\fanctl\overlay.txt, so it comes back there after a restart:
//! a line "x,y" once it has been dragged (none = the top-left of the main screen) and a line
//! "pinned" while it's pinned. Background opacity and size are ordinary settings.
use std::cell::Cell;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::sys::wide;
use crate::taskbar::{present, render, render_graphs, Card, Layout, Style};

const CLASS: &str = "fanctl.overlay";

pub fn position_file() -> PathBuf {
    fanctl_rgb::log::dir().join("overlay.txt")
}

#[derive(Default)]
struct Place {
    at: Option<(i32, i32)>,
    pinned: bool,
}

fn read_place() -> Place {
    let mut p = Place::default();
    for line in std::fs::read_to_string(position_file()).unwrap_or_default().lines() {
        let line = line.trim();
        if line == "pinned" {
            p.pinned = true;
        } else if let Some((x, y)) = line.split_once(',') {
            if let (Ok(x), Ok(y)) = (x.trim().parse(), y.trim().parse()) {
                p.at = Some((x, y));
            }
        }
    }
    p
}

fn write_place(p: &Place) {
    let mut text = String::new();
    if let Some((x, y)) = p.at {
        text += &format!("{x},{y}\r\n");
    }
    if p.pinned {
        text += "pinned\r\n";
    }
    if let Err(e) = std::fs::write(position_file(), text) {
        fanctl_rgb::log::log(&format!("Could not save the overlay position: {e}"));
    }
}

pub fn pinned() -> bool {
    read_place().pinned
}

pub fn set_pinned(on: bool) {
    let mut p = read_place();
    p.pinned = on;
    write_place(&p);
}

/// Where the overlay is on screen right now, if it's showing (asked from other processes,
/// e.g. the quick panel, which opens above it rather than on top of it).
pub fn window_rect() -> Option<RECT> {
    unsafe {
        let h = FindWindowW(wide(CLASS).as_ptr(), wide("Fanctl overlay").as_ptr());
        if h.is_null() || IsWindowVisible(h) == 0 {
            return None;
        }
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        (GetWindowRect(h, &mut r) != 0).then_some(r)
    }
}

/// Back to the top-left of the main screen (pinned or not stays as it was).
pub fn reset_position() {
    let mut p = read_place();
    p.at = None;
    write_place(&p);
}

thread_local! {
    /// While the left button is down: cursor and window position at the press, and whether
    /// it has been dragged (a press without a drag is a click).
    static DRAG: Cell<Option<(POINT, POINT, bool)>> = const { Cell::new(None) };
    /// Pinned as of the last update (or the right-click menu).
    static PINNED: Cell<bool> = const { Cell::new(false) };
}

/// What the overlay shows.
#[derive(Clone, PartialEq)]
pub enum Content {
    /// Badges like the taskbar's ("CPU  53°", "RAM  12.3 GB").
    Numbers(Vec<String>),
    /// A card with a graph per reading: the cards, how many samples the graph's width holds,
    /// and the line color.
    Graphs(Vec<Card>, usize, u32),
}

impl Content {
    fn is_empty(&self) -> bool {
        match self {
            Content::Numbers(t) => t.is_empty(),
            Content::Graphs(c, _, _) => c.is_empty(),
        }
    }
}

#[derive(Clone, PartialEq)]
struct Look {
    content: Content,
    layout: Layout,
    rounded: bool,
    opacity: u32,
    size: u32,
    dpi: u32,
}

pub struct Overlay {
    hwnd: HWND,
    drawn: Option<(Look, i32, i32)>,
}

impl Overlay {
    pub fn new() -> Self {
        Self { hwnd: std::ptr::null_mut(), drawn: None }
    }

    /// Shows `content` (nothing = hidden) with the background `opacity` and `size` (both percent).
    pub fn update(&mut self, content: Content, layout: Layout, rounded: bool, opacity: u32, size: u32) {
        if content.is_empty() {
            self.destroy();
            return;
        }
        let place = read_place();
        PINNED.set(place.pinned);
        unsafe {
            if self.hwnd.is_null() || IsWindow(self.hwnd) == 0 {
                self.hwnd = create();
                self.drawn = None;
                if self.hwnd.is_null() {
                    return;
                }
            }
            if DRAG.get().is_some() {
                return;
            }
            let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(self.hwnd).max(96);
            let look = Look { content, layout, rounded, opacity, size, dpi };
            let (w, h) = match &self.drawn {
                Some((l, w, h)) if *l == look => (*w, *h),
                _ => {
                    let scale = dpi as f32 / 96.0 * size as f32 / 100.0;
                    let drawn = match &look.content {
                        Content::Numbers(texts) => render(texts, Style::Overlay(opacity), rounded, scale, layout),
                        Content::Graphs(cards, slots, accent) => render_graphs(cards, *slots, opacity, *accent, rounded, scale, layout),
                    };
                    let Some((w, h, pixels)) = drawn else { return };
                    if !present(self.hwnd, w, h, &pixels) {
                        return;
                    }
                    self.drawn = Some((look, w, h));
                    (w, h)
                }
            };
            // Where it was left, kept whole on the screen it is mostly on (it may have grown,
            // or been saved half off an edge), or the top-left of the main screen while that
            // place is off every screen (a monitor unplugged, or not awake yet at login).
            // Re-asserting "topmost" each time keeps it above windows that also want to be on top.
            let (x, y) = match place.at.filter(|&(x, y)| on_screen(x, y, w, h)) {
                Some((x, y)) => {
                    let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
                    inside(x, y, w, h, MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST))
                }
                None => default_position(dpi),
            };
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

/// (x, y) moved so a w×h box at it lies entirely on monitor `mon`.
fn inside(x: i32, y: i32, w: i32, h: i32, mon: HMONITOR) -> (i32, i32) {
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return (x, y);
        }
        let m = mi.rcMonitor;
        (x.min(m.right - w).max(m.left), y.min(m.bottom - h).max(m.top))
    }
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

fn window_pos(h: HWND) -> (i32, i32) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(h, &mut r) };
    (r.left, r.top)
}

const PIN: usize = 1;
const RESET: usize = 2;
const SETTINGS: usize = 3;

/// The right-click menu: pin it where it is (or unpin it), put it back in the corner, or open
/// Settings.
unsafe fn context_menu(h: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let pinned = PINNED.get();
        for (id, text) in [(PIN, if pinned { "Unpin" } else { "Pin here" }), (RESET, "Reset position"), (0, ""), (SETTINGS, "Overlay settings")] {
            if id == 0 {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            } else {
                AppendMenuW(menu, MF_STRING, id, wide(text).as_ptr());
            }
        }
        // A menu only closes properly when its window is in the foreground; afterwards the
        // keyboard goes back to whatever had it (a game, usually).
        let before = GetForegroundWindow();
        SetForegroundWindow(h);
        let p = cursor();
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, p.x, p.y, 0, h, std::ptr::null()) as usize;
        PostMessageW(h, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if !before.is_null() && before != h {
            SetForegroundWindow(before);
        }
        match picked {
            PIN if pinned => {
                set_pinned(false);
                PINNED.set(false);
            }
            PIN => {
                write_place(&Place { at: Some(window_pos(h)), pinned: true });
                PINNED.set(true);
            }
            RESET => reset_position(),
            SETTINGS => {
                let _ = crate::sys::spawn_self(&["--tab=settings"]);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_LBUTTONDOWN => {
                let (x, y) = window_pos(h);
                DRAG.set(Some((cursor(), POINT { x, y }, false)));
                SetCapture(h);
                0
            }
            WM_MOUSEMOVE => {
                if let Some((start, win, moved)) = DRAG.get() {
                    let now = cursor();
                    let (dx, dy) = (now.x - start.x, now.y - start.y);
                    // Pinned: a press is only ever a click.
                    if !PINNED.get() && (moved || dx.abs() + dy.abs() > 3) {
                        // It stays whole on the screen under the cursor, so it can't be
                        // dragged past an edge but still moves from one monitor to another.
                        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                        GetWindowRect(h, &mut r);
                        let (w, ht) = (r.right - r.left, r.bottom - r.top);
                        let (x, y) = inside(win.x + dx, win.y + dy, w, ht, MonitorFromPoint(now, MONITOR_DEFAULTTONEAREST));
                        SetWindowPos(h, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        DRAG.set(Some((start, win, true)));
                    }
                }
                0
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if let Some((_, _, moved)) = DRAG.take() {
                    if moved {
                        let mut p = read_place();
                        p.at = Some(window_pos(h));
                        write_place(&p);
                    } else if msg == WM_LBUTTONUP {
                        crate::tray::toggle_flyout();
                    }
                }
                if msg == WM_LBUTTONUP {
                    ReleaseCapture();
                }
                0
            }
            WM_RBUTTONUP => {
                if DRAG.get().is_none() {
                    context_menu(h);
                }
                0
            }
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), if PINNED.get() { IDC_ARROW } else { IDC_SIZEALL }));
                1
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}

unsafe fn create() -> HWND {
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
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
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
