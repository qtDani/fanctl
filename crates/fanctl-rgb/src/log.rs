// SPDX-License-Identifier: GPL-2.0-or-later
//! Duce's small log, moved to %APPDATA%\fanctl\rgb.log (the app runs per user).
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Per-user fanctl folder: settings and logs live here.
pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("fanctl");
    let _ = std::fs::create_dir_all(&d);
    d
}

static LOCK: Mutex<()> = Mutex::new(());

pub fn log(s: &str) {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir().join("rgb.log");
    if std::fs::metadata(&path).map(|m| m.len() > 64 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {}\r",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, s
        );
    }
}
