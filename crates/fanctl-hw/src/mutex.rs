//! The global named mutexes hardware-monitoring tools share so they don't
//! interleave Super I/O or PCI index/data accesses (same names and access
//! rules as LibreHardwareMonitor, HWiNFO, etc.).

use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};

pub const ISA_BUS: &str = r"Global\Access_ISABUS.HTP.Method";
pub const PCI_BUS: &str = r"Global\Access_PCI";

pub struct NamedMutex {
    handle: HANDLE,
}

// SAFETY: a mutex handle may be used from any thread.
unsafe impl Send for NamedMutex {}
unsafe impl Sync for NamedMutex {}

impl NamedMutex {
    /// Creates the mutex (Everyone: full access, like LHM) or opens the existing one.
    pub fn open(name: &str) -> std::io::Result<Self> {
        let wname: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let sddl: Vec<u16> = "D:(A;;GA;;;WD)".encode_utf16().chain(Some(0)).collect();
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            let have_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            ) != 0;
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let mut handle = CreateMutexW(if have_sd { &sa } else { std::ptr::null() }, 0, wname.as_ptr());
            if have_sd {
                LocalFree(sd as _);
            }
            if handle.is_null() {
                handle = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, wname.as_ptr());
            }
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { handle })
        }
    }

    /// Waits up to `timeout`. An abandoned mutex (owner crashed) counts as acquired.
    pub fn lock(&self, timeout: Duration) -> Option<MutexGuard<'_>> {
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        match unsafe { WaitForSingleObject(self.handle, ms) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Some(MutexGuard { mutex: self }),
            _ => None,
        }
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.handle) };
    }
}

pub struct MutexGuard<'a> {
    mutex: &'a NamedMutex,
}

impl Drop for MutexGuard<'_> {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.mutex.handle) };
    }
}
