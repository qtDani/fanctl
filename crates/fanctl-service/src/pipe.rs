//! Named-pipe server: one JSON request per line, one JSON reply per line.

use std::ffi::c_void;

use fanctl_core::ipc::{PIPE_NAME, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{mpsc, oneshot};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

use crate::engine::Event;
use crate::log;

/// SYSTEM and Administrators: full access. Interactively logged-on users: read/write
/// (so the unelevated tray app can talk to the service). Remote clients are rejected.
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

fn security_attributes() -> Option<&'static mut SECURITY_ATTRIBUTES> {
    let sddl: Vec<u16> = PIPE_SDDL.encode_utf16().chain(Some(0)).collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut())
    };
    if ok == 0 {
        return None;
    }
    // Leaked on purpose: lives for the whole process.
    Some(Box::leak(Box::new(SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    })))
}

fn create(first: bool, sa: *mut SECURITY_ATTRIBUTES) -> std::io::Result<NamedPipeServer> {
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(first).reject_remote_clients(true);
    // SAFETY: `sa` points to a valid, 'static SECURITY_ATTRIBUTES.
    unsafe { opts.create_with_security_attributes_raw(PIPE_NAME, sa as *mut c_void) }
}

pub async fn serve(tx: mpsc::UnboundedSender<Event>) {
    let Some(sa) = security_attributes() else {
        log!("pipe: could not build security descriptor; IPC disabled");
        return;
    };
    let sa: *mut SECURITY_ATTRIBUTES = sa;
    let mut server = match create(true, sa) {
        Ok(s) => s,
        Err(e) => {
            log!("pipe: create failed: {e}; IPC disabled");
            return;
        }
    };
    loop {
        if let Err(e) = server.connect().await {
            log!("pipe: connect: {e}");
            continue;
        }
        let conn = server;
        server = match create(false, sa) {
            Ok(s) => s,
            Err(e) => {
                log!("pipe: re-create failed: {e}; IPC disabled");
                return;
            }
        };
        tokio::task::spawn_local(handle(conn, tx.clone()));
    }
}

async fn handle(conn: NamedPipeServer, tx: mpsc::UnboundedSender<Event>) {
    let (rd, mut wr) = tokio::io::split(conn);
    let mut lines = BufReader::new(rd).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(req) => {
                let (otx, orx) = oneshot::channel();
                if tx.send(Event::Request(req, otx)).is_err() {
                    break;
                }
                orx.await.unwrap_or(Reply::Error { message: "service stopping".into() })
            }
            Err(e) => Reply::Error { message: format!("bad request: {e}") },
        };
        let mut out = serde_json::to_string(&reply).expect("serializable");
        out.push('\n');
        if wr.write_all(out.as_bytes()).await.is_err() {
            break;
        }
    }
}
