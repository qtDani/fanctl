//! Safe wrapper around PawnIOLib.dll (https://github.com/namazso/PawnIO).
//!
//! The DLL is loaded at runtime from the PawnIO install directory, so the
//! build needs no import library. Each [`Module`] is one executor handle with
//! one signed module blob (e.g. LpcIO.bin) loaded into it.

use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use libloading::{Library, Symbol};

type Handle = *mut c_void;
type HResult = i32;

type OpenFn = unsafe extern "system" fn(*mut Handle) -> HResult;
type LoadFn = unsafe extern "system" fn(Handle, *const u8, usize) -> HResult;
type ExecuteFn = unsafe extern "system" fn(Handle, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> HResult;
type CloseFn = unsafe extern "system" fn(Handle) -> HResult;
type VersionFn = unsafe extern "system" fn(*mut u32) -> HResult;

#[derive(Debug, thiserror::Error)]
pub enum PawnIoError {
    #[error("PawnIO is not installed (could not load {path}): {source}")]
    NotInstalled { path: PathBuf, source: libloading::Error },
    #[error("PawnIOLib.dll is missing `{0}`")]
    MissingSymbol(&'static str),
    #[error("PawnIO {call} failed with HRESULT {hr:#010x}")]
    Call { call: String, hr: u32 },
    #[error("reading module blob {path}: {source}")]
    Blob { path: PathBuf, source: std::io::Error },
}

pub type Result<T> = std::result::Result<T, PawnIoError>;

/// The loaded PawnIOLib.dll. Cheap to clone.
#[derive(Clone)]
pub struct PawnIo {
    lib: Arc<Library>,
}

impl PawnIo {
    /// Default install location: `%ProgramFiles%\PawnIO\PawnIOLib.dll`.
    pub fn default_path() -> PathBuf {
        let pf = std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into());
        Path::new(&pf).join("PawnIO").join("PawnIOLib.dll")
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        // SAFETY: PawnIOLib has no DllMain side effects beyond normal CRT init.
        let lib = unsafe { Library::new(path) }.map_err(|source| PawnIoError::NotInstalled { path: path.to_owned(), source })?;
        let this = Self { lib: Arc::new(lib) };
        // Fail early if the DLL doesn't look like PawnIOLib.
        this.sym::<OpenFn>("pawnio_open")?;
        this.sym::<LoadFn>("pawnio_load")?;
        this.sym::<ExecuteFn>("pawnio_execute")?;
        this.sym::<CloseFn>("pawnio_close")?;
        Ok(this)
    }

    fn sym<T>(&self, name: &'static str) -> Result<Symbol<'_, T>> {
        let cname = format!("{name}\0");
        // SAFETY: the function types above match PawnIOLib.h.
        unsafe { self.lib.get::<T>(cname.as_bytes()) }.map_err(|_| PawnIoError::MissingSymbol(name))
    }

    /// Library version as (major, minor, patch).
    pub fn version(&self) -> Result<(u8, u8, u8)> {
        let f = self.sym::<VersionFn>("pawnio_version")?;
        let mut v = 0u32;
        check("pawnio_version", unsafe { f(&mut v) })?;
        Ok(((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    /// Opens a new executor and loads `blob` (a signed PawnIO module) into it.
    pub fn open_module(&self, blob: &[u8]) -> Result<Module> {
        let open = self.sym::<OpenFn>("pawnio_open")?;
        let load = self.sym::<LoadFn>("pawnio_load")?;
        let mut handle: Handle = std::ptr::null_mut();
        check("pawnio_open", unsafe { open(&mut handle) })?;
        let module = Module { io: self.clone(), handle };
        check("pawnio_load", unsafe { load(module.handle, blob.as_ptr(), blob.len()) })?;
        Ok(module)
    }

    pub fn open_module_file(&self, path: &Path) -> Result<Module> {
        let blob = std::fs::read(path).map_err(|source| PawnIoError::Blob { path: path.to_owned(), source })?;
        self.open_module(&blob)
    }
}

/// An executor handle with one module loaded. Closed on drop.
pub struct Module {
    io: PawnIo,
    handle: Handle,
}

// SAFETY: the handle is a kernel file handle; PawnIO serializes calls per handle.
unsafe impl Send for Module {}

impl Module {
    /// Calls `function` in the module. Returns the output values it wrote.
    pub fn execute(&self, function: &str, input: &[u64], out_len: usize) -> Result<Vec<u64>> {
        let exec = self.io.sym::<ExecuteFn>("pawnio_execute")?;
        let name = CString::new(function).expect("function name has no NUL");
        let mut out = vec![0u64; out_len];
        let mut written = 0usize;
        let hr = unsafe {
            exec(
                self.handle,
                name.as_ptr().cast(),
                input.as_ptr(),
                input.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut written,
            )
        };
        check(function, hr)?;
        out.truncate(written.min(out_len));
        Ok(out)
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        if let Ok(close) = self.io.sym::<CloseFn>("pawnio_close") {
            unsafe { close(self.handle) };
        }
    }
}

fn check(call: &str, hr: HResult) -> Result<()> {
    if hr < 0 { Err(PawnIoError::Call { call: call.to_owned(), hr: hr as u32 }) } else { Ok(()) }
}
