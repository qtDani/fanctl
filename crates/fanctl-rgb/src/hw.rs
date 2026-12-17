// SPDX-License-Identifier: GPL-2.0-or-later
//! Applying colors to both controllers, one at a time (from Duce's hw.rs).
use crate::{board, gpu, log::log};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Same lock name as Duce (and the old MiniRGB), so they never write at the same time.
struct HardwareLock(HANDLE);

impl HardwareLock {
    fn take() -> Result<Self, String> {
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, wide(r"Local\MiniRGB.Hardware").as_ptr());
            if h.is_null() {
                return Err("Could not create the hardware lock".into());
            }
            let r = WaitForSingleObject(h, 45_000);
            if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
                Ok(HardwareLock(h))
            } else {
                CloseHandle(h);
                Err("Lights are busy".into())
            }
        }
    }
}

impl Drop for HardwareLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Checks a controller under the hardware lock, retrying a few times: NVIDIA's driver
/// sometimes fails a single read when other software is using the card.
pub fn identify(what: &str, check: fn() -> Result<String, String>) -> Result<String, String> {
    let mut last = String::new();
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        match HardwareLock::take().and_then(|_held| check()) {
            Ok(id) => return Ok(id),
            Err(e) => {
                log(&format!("{what} check failed (try {}): {e}", attempt + 1));
                last = e;
            }
        }
    }
    Err(last)
}

/// One quiet check under the hardware lock, for repeated background re-checks.
pub fn identify_once(check: fn() -> Result<String, String>) -> Result<String, String> {
    HardwareLock::take().and_then(|_held| check())
}

/// Each device is handled separately so a problem with one never blocks the other.
/// Returns the errors, one per line; empty = success.
pub fn apply(rgb: u32, fans: bool, gpu: bool, wait: bool) -> String {
    let (r, g, b) = ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    let mut errors = String::new();
    if fans {
        if let Err(e) = HardwareLock::take().and_then(|_held| board::apply(r, g, b, wait)) {
            log(&format!("Fans ERROR: {e}"));
            errors += &format!("Fan lights: {e}\n");
        }
    }
    if gpu {
        if let Err(e) = HardwareLock::take().and_then(|_held| gpu::apply(r, g, b, wait)) {
            log(&format!("GPU ERROR: {e}"));
            errors += &format!("Graphics card: {e}\n");
        }
    }
    errors
}
