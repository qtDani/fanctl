//! fanctl background service.
//!
//!   fanctl-service run        run in the console (Ctrl+C to stop) — for testing
//!   fanctl-service install    register + start the Windows service (as Administrator)
//!   fanctl-service uninstall  stop + remove the Windows service
//!   fanctl-service service    entry point used by the Service Control Manager

mod disks;
mod engine;
mod hardware;
mod log;
mod net;
mod pipe;
mod svc;
mod usage;

use tokio::sync::mpsc;

use engine::Event;

fn log_path() -> std::path::PathBuf {
    engine::config_path().with_file_name("service.log")
}

/// Runs the engine and the pipe server until the engine stops.
pub(crate) fn run_runtime(tx: mpsc::UnboundedSender<Event>, rx: mpsc::UnboundedReceiver<Event>) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async move {
        let pipe = tokio::task::spawn_local(pipe::serve(tx));
        engine::run(rx).await;
        pipe.abort();
    });
}

fn main() {
    log::init(&log_path());
    std::panic::set_hook(Box::new(|info| log!("PANIC: {info}")));

    match std::env::args().nth(1).as_deref() {
        Some("service") => {
            if let Err(e) = svc::run_dispatcher() {
                log!("dispatcher: {e}");
            }
        }
        Some("run") => {
            let (tx, rx) = mpsc::unbounded_channel();
            let ctx = tx.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                rt.block_on(async {
                    let _ = tokio::signal::ctrl_c().await;
                    let _ = ctx.send(Event::Stop);
                });
            });
            run_runtime(tx, rx);
        }
        Some("install") => match svc::install() {
            Ok(()) => println!("Fanctl service installed and started"),
            Err(e) => {
                eprintln!("install failed: {e} (run as Administrator?)");
                std::process::exit(1);
            }
        },
        Some("uninstall") => match svc::uninstall() {
            Ok(()) => println!("Fanctl service removed"),
            Err(e) => {
                eprintln!("uninstall failed: {e}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("usage: fanctl-service run | install | uninstall");
            std::process::exit(2);
        }
    }
}
