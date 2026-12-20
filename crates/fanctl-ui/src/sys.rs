//! Small Windows helpers: windows, processes, autostart, elevation, screen geometry.
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT, RECT};

pub const MAIN_TITLE: &str = "Fanctl";
pub const FLYOUT_TITLE: &str = "Fanctl · quick panel";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "fanctl";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("fanctl.exe"))
}

/// Starts another copy of this exe with `args`, detached.
pub fn spawn_self(args: &[&str]) -> Option<std::process::Child> {
    std::process::Command::new(exe()).args(args).spawn().ok()
}

pub fn find_window(title: &str) -> Option<HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let h = unsafe { FindWindowW(std::ptr::null(), wide(title).as_ptr()) };
    (!h.is_null()).then_some(h)
}

pub fn bring_to_front(h: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW};
    unsafe {
        ShowWindow(h, SW_RESTORE);
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
    }
}

pub fn close_window(h: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
}

/// A named mutex held for the life of the process; `None` if another copy holds it.
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    pub fn acquire(name: &str) -> Option<Self> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 1, wide(name).as_ptr());
            if h.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                return None;
            }
            Some(Self(h))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Work area (screen minus taskbar) of the monitor under the mouse, in physical pixels,
/// plus that monitor's scale factor.
pub fn work_area_at_cursor() -> (RECT, f32) {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (info.rcWork, dx as f32 / 96.0)
    }
}

// ---------------------------------------------------------------- autostart
pub fn set_autostart(on: bool) {
    use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    unsafe {
        if on {
            let data = wide(&format!("\"{}\" --tray", exe().display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                wide(RUN_NAME).as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            );
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide(RUN_NAME).as_ptr());
        }
    }
}

// ---------------------------------------------------------------- service
/// Whether the fanctl service is registered with Windows.
pub fn service_installed() -> bool {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ};
    let mut key: HKEY = std::ptr::null_mut();
    let ok = unsafe {
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(r"SYSTEM\CurrentControlSet\Services\fanctl").as_ptr(), 0, KEY_READ, &mut key)
    } == 0;
    if ok {
        unsafe { RegCloseKey(key) };
    }
    ok
}

/// Runs `fanctl-service.exe <arg>` (next to this exe) elevated, with a UAC prompt, and waits.
pub fn run_service_exe_elevated(arg: &str) -> Result<(), String> {
    let svc = exe().with_file_name("fanctl-service.exe");
    if !svc.exists() {
        return Err(format!("{} not found", svc.display()));
    }
    run_elevated(&svc.to_string_lossy(), arg).map_err(|e| format!("fanctl-service {arg}: {e}"))
}

/// Runs `file params` elevated, with a UAC prompt, and waits for it.
pub fn run_elevated(file: &str, params: &str) -> Result<(), String> {
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let verb = wide("runas");
    let file = wide(file);
    let params = wide(params);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err("the Windows prompt was cancelled".into());
    }
    let mut code = 1u32;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    if code == 0 { Ok(()) } else { Err(format!("exit code {code}")) }
}

/// Opens the fanctl service with `access`, runs `f` on it, closes it.
fn with_service<T>(access: u32, f: impl FnOnce(windows_sys::Win32::System::Services::SC_HANDLE) -> T) -> Option<T> {
    use windows_sys::Win32::System::Services::*;
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return None;
        }
        let svc = OpenServiceW(scm, wide("fanctl").as_ptr(), access);
        let out = (!svc.is_null()).then(|| f(svc));
        if !svc.is_null() {
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        out
    }
}

pub fn service_running() -> bool {
    use windows_sys::Win32::System::Services::*;
    with_service(SERVICE_QUERY_STATUS, |svc| {
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        (unsafe { QueryServiceStatus(svc, &mut st) } != 0) && st.dwCurrentState != SERVICE_STOPPED
    })
    .unwrap_or(false)
}

/// Starts the service. The installer lets signed-in users do that, so there's no UAC prompt.
pub fn start_service() -> bool {
    use windows_sys::Win32::System::Services::*;
    with_service(SERVICE_START, |svc| unsafe { StartServiceW(svc, 0, std::ptr::null()) } != 0).unwrap_or(false)
}

/// Stops the service: every fan goes back to the BIOS and the graphics driver. Falls back to
/// a UAC prompt if this install doesn't let users stop it.
pub fn stop_service() -> Result<(), String> {
    use windows_sys::Win32::System::Services::*;
    let sent = with_service(SERVICE_STOP, |svc| {
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        (unsafe { ControlService(svc, SERVICE_CONTROL_STOP, &mut st) }) != 0
    });
    match sent {
        Some(true) => Ok(()),
        _ if !service_running() => Ok(()),
        _ => run_elevated("sc.exe", "stop fanctl"),
    }
}

/// Window chrome: rounded or square corners (the app setting), and a title bar in the app's
/// light/dark background color so the window looks like one piece.
pub fn style_window(title: &str, th: &crate::theme::Th) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    };
    let Some(h) = find_window(title) else { return false };
    let round = if crate::theme::rounded() { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
    let dark = i32::from(th.dark);
    let [r, g, b, _] = th.bg.to_array();
    let caption = u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16;
    unsafe {
        DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&round as *const i32).cast(), 4);
        DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&dark as *const i32).cast(), 4);
        DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR as u32, (&caption as *const u32).cast(), 4);
    }
    true
}

/// `style_window` once per process, as soon as the window exists.
pub fn style_window_once(title: &str, th: &crate::theme::Th) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if !DONE.load(Ordering::Relaxed) && style_window(title, th) {
        DONE.store(true, Ordering::Relaxed);
    }
}

/// Windows' own Open / Save dialog for a fanctl setup file. Blocks until closed.
pub fn setup_file_dialog(save: bool, default_name: &str) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let mut buf = vec![0u16; 1024];
    for (slot, c) in buf.iter_mut().zip(default_name.encode_utf16()) {
        *slot = c;
    }
    let filter: Vec<u16> = "Fanctl setup (*.toml)\0*.toml\0All files\0*.*\0\0".encode_utf16().collect();
    let ext = wide("toml");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = find_window(MAIN_TITLE).unwrap_or(std::ptr::null_mut());
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrDefExt = ext.as_ptr();
    ofn.Flags = OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST };
    let ok = unsafe { if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) } } != 0;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    (ok && len > 0).then(|| std::ffi::OsString::from_wide(&buf[..len]).into())
}

/// Opens a folder or file with its default program (Explorer for folders).
pub fn open_path(path: &std::path::Path) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let p = wide(&path.to_string_lossy());
    unsafe { ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), p.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// %ProgramData%\fanctl — the service's config and log.
pub fn service_data_dir() -> std::path::PathBuf {
    std::env::var_os("ProgramData").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\ProgramData".into()).join("fanctl")
}
