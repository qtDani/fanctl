//! Talking to the fanctl service over its named pipe (synchronous: a local round trip
//! takes well under a millisecond). Live data is fetched on a background thread so a
//! stuck service can never freeze the window.
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fanctl_core::config::Config;
use fanctl_core::ipc::{PIPE_NAME, Reply, Request, Snapshot};

use crate::readings::History;

#[derive(Debug, Clone, PartialEq)]
pub enum IpcError {
    /// The service isn't running (or not installed).
    NotRunning,
    Other(String),
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IpcError::NotRunning => f.write_str("the service is not running"),
            IpcError::Other(s) => f.write_str(s),
        }
    }
}

pub fn call(req: &Request) -> Result<Reply, IpcError> {
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut tries = 0;
    let pipe = loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
            Ok(p) => break p,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => return Err(IpcError::NotRunning),
            Err(e) => return Err(IpcError::Other(format!("pipe: {e}"))),
        }
    };
    let mut line = serde_json::to_string(req).map_err(|e| IpcError::Other(e.to_string()))?;
    line.push('\n');
    (&pipe).write_all(line.as_bytes()).map_err(|e| IpcError::Other(format!("write: {e}")))?;
    let mut reply = String::new();
    BufReader::new(&pipe).read_line(&mut reply).map_err(|e| IpcError::Other(format!("read: {e}")))?;
    match serde_json::from_str::<Reply>(&reply) {
        Ok(Reply::Error { message }) => Err(IpcError::Other(message)),
        Ok(r) => Ok(r),
        Err(e) => Err(IpcError::Other(format!("invalid reply: {e}"))),
    }
}

pub fn get_config() -> Result<Config, IpcError> {
    match call(&Request::GetConfig)? {
        Reply::Config { config } => Ok(config),
        r => Err(IpcError::Other(format!("unexpected reply {r:?}"))),
    }
}

pub fn set_config(config: Config) -> Result<(), IpcError> {
    call(&Request::SetConfig { config }).map(drop)
}

pub fn set_override(fan: &str, duty: Option<f32>) -> Result<(), IpcError> {
    call(&Request::SetOverride { fan: fan.to_owned(), duty }).map(drop)
}

/// Latest snapshot, refreshed every second on a background thread, and the last five
/// minutes of every reading (from the service when it connects, then from the snapshots).
#[derive(Clone)]
pub struct Live {
    inner: Arc<Mutex<Result<Snapshot, IpcError>>>,
    history: Arc<Mutex<History>>,
}

impl Live {
    pub fn start(ctx: egui::Context) -> Self {
        let inner = Arc::new(Mutex::new(Err(IpcError::NotRunning)));
        let history: Arc<Mutex<History>> = Arc::default();
        let (shared, hist) = (inner.clone(), history.clone());
        std::thread::spawn(move || {
            let mut connected = false;
            loop {
                let r = match call(&Request::Snapshot) {
                    Ok(Reply::Snapshot(s)) => Ok(s),
                    Ok(other) => Err(IpcError::Other(format!("unexpected reply {other:?}"))),
                    Err(e) => Err(e),
                };
                if let Ok(s) = &r {
                    let fresh = if connected { None } else { History::fetch() };
                    let mut h = hist.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(fresh) = fresh {
                        *h = fresh;
                    }
                    h.record(s);
                }
                connected = r.is_ok();
                *shared.lock().unwrap_or_else(|e| e.into_inner()) = r;
                ctx.request_repaint();
                std::thread::sleep(Duration::from_millis(1000));
            }
        });
        Self { inner, history }
    }

    pub fn get(&self) -> Result<Snapshot, IpcError> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn history(&self) -> History {
        self.history.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
