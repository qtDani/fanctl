// SPDX-License-Identifier: GPL-3.0-or-later
//! The connected monitors: where they are, their names, and whether they have a taskbar.
//! A monitor is remembered by its device path, which stays the same across restarts and
//! re-plugging into the same port, and differs even between two identical monitors.
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, MONITORINFOF_PRIMARY};

use crate::sys::wide;

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Device path (or the GDI name if Windows gives none): what settings remember.
    pub key: String,
    /// The model, e.g. "LG ULTRAGEAR+".
    pub name: String,
    /// Left, top, right, bottom on the desktop.
    pub rect: [i32; 4],
    pub primary: bool,
    pub has_taskbar: bool,
    gdi: String,
}

/// Does `on` (the `taskbarOn` setting: "main", "others", "all" or "pick:key|key…") want
/// badges on this monitor?
pub fn wanted(on: &str, m: &Monitor) -> bool {
    match on {
        "others" => !m.primary,
        "all" => true,
        "main" => m.primary,
        _ => match on.strip_prefix("pick:") {
            Some(list) => list.split('|').any(|k| k == m.key),
            None => m.primary,
        },
    }
}

/// The `taskbarOn` value after clicking monitor `i`: an explicit list of monitors.
/// Monitors that are unplugged right now stay in it. None if that would leave no monitor.
pub fn toggled(on: &str, mons: &[Monitor], i: usize) -> Option<String> {
    let mut keys: Vec<String> = on
        .strip_prefix("pick:")
        .map(|l| l.split('|').filter(|k| !k.is_empty() && !mons.iter().any(|m| m.key == *k)).map(str::to_owned).collect())
        .unwrap_or_default();
    let mut any = false;
    for (j, m) in mons.iter().enumerate() {
        if m.has_taskbar && (wanted(on, m) != (j == i)) {
            keys.push(m.key.clone());
            any = true;
        }
    }
    any.then(|| format!("pick:{}", keys.join("|")))
}

fn wstr(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// Every taskbar: (window, is the main one).
pub fn taskbars() -> Vec<(HWND, bool)> {
    let mut out = Vec::new();
    unsafe {
        let main = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if !main.is_null() {
            out.push((main, true));
        }
        let class = wide("Shell_SecondaryTrayWnd");
        let mut prev: HWND = std::ptr::null_mut();
        loop {
            prev = FindWindowExW(std::ptr::null_mut(), prev, class.as_ptr(), std::ptr::null());
            if prev.is_null() {
                break;
            }
            out.push((prev, false));
        }
    }
    out
}

/// The GDI name (\\.\DISPLAY1) of a monitor.
fn gdi_name(h: HMONITOR) -> Option<(String, [i32; 4], bool)> {
    unsafe {
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(h, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) == 0 {
            return None;
        }
        let r = mi.monitorInfo.rcMonitor;
        Some((wstr(&mi.szDevice), [r.left, r.top, r.right, r.bottom], mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0))
    }
}

/// GDI name → (model name, device path), from Windows' display configuration.
fn names() -> Vec<(String, String, String)> {
    use windows_sys::Win32::Devices::Display::*;
    let mut out = Vec::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != 0 {
            return out;
        }
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); np as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), std::ptr::null_mut()) != 0 {
            return out;
        }
        for p in &paths[..np as usize] {
            let mut src: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            src.header.adapterId = p.sourceInfo.adapterId;
            src.header.id = p.sourceInfo.id;
            let mut tgt: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
            tgt.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            tgt.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            tgt.header.adapterId = p.targetInfo.adapterId;
            tgt.header.id = p.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src.header) == 0 && DisplayConfigGetDeviceInfo(&mut tgt.header) == 0 {
                out.push((wstr(&src.viewGdiDeviceName), wstr(&tgt.monitorFriendlyDeviceName), wstr(&tgt.monitorDevicePath)));
            }
        }
    }
    out
}

/// The monitors, left to right.
pub fn list() -> Vec<Monitor> {
    unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        unsafe { (*(data as *mut Vec<HMONITOR>)).push(h) };
        1
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut handles as *mut Vec<HMONITOR> as LPARAM) };
    let names = names();
    let with_taskbar: Vec<String> = taskbars()
        .iter()
        .filter_map(|(t, _)| gdi_name(unsafe { MonitorFromWindow(*t, MONITOR_DEFAULTTONEAREST) }).map(|g| g.0))
        .collect();
    let mut out: Vec<Monitor> = handles
        .into_iter()
        .filter_map(gdi_name)
        .map(|(gdi, rect, primary)| {
            let (name, path) = names.iter().find(|n| n.0 == gdi).map(|n| (n.1.clone(), n.2.clone())).unwrap_or_default();
            Monitor {
                key: if path.is_empty() { gdi.clone() } else { path },
                name: if name.is_empty() { "Display".into() } else { name },
                rect,
                primary,
                has_taskbar: with_taskbar.contains(&gdi),
                gdi,
            }
        })
        .collect();
    out.sort_by_key(|m| (m.rect[0], m.rect[1]));
    out
}

/// The monitor a window (a taskbar) is on.
pub fn of_window<'a>(hwnd: HWND, mons: &'a [Monitor]) -> Option<&'a Monitor> {
    let (gdi, _, _) = gdi_name(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    mons.iter().find(|m| m.gdi == gdi)
}

