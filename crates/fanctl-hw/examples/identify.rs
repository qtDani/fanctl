//! Fan identification: drives each motherboard fan output to 100% for a few
//! seconds, one at a time, then restores the exact BIOS settings.
//! Usage (as Administrator): identify [log-file]
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fanctl_hw::board::Mainboard;
use fanctl_hw::pawnio::PawnIo;

const BOOST_SECS: u64 = 10;
const SETTLE_SECS: u64 = 8;

struct Log(Option<std::fs::File>);

impl Log {
    fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        if let Some(f) = &mut self.0 {
            let _ = writeln!(f, "{}", s.as_ref());
            let _ = f.flush();
        }
    }
}

fn rpm_str(r: Option<f32>) -> String {
    r.map(|r| format!("{r:.0}")).unwrap_or_else(|| "-".into())
}

fn main() {
    let mut log = Log(std::env::args().nth(1).and_then(|p| std::fs::File::create(p).ok()));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst)).expect("ctrl-c handler");
    }
    let sleep = |secs: u64| {
        for _ in 0..secs * 10 {
            if stop.load(Ordering::SeqCst) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    };

    let io = PawnIo::load().expect("load PawnIO");
    let mut board = match Mainboard::open(&io, Mainboard::default_snapshot_path()) {
        Ok(b) => b,
        Err(e) => {
            log.line(format!("ERROR opening board: {e}"));
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
    };

    log.line("=== fanctl fan identification ===");
    log.line("Each output goes to 100% for 10 seconds, then back to your BIOS settings.");
    log.line("Watch and listen for which fan speeds up. Ctrl+C stops safely at any time.\n");
    for n in (1..=10).rev() {
        log.line(format!("Starting in {n}..."));
        if !sleep(1) {
            return;
        }
    }

    let base = board.read().expect("read");
    log.line(format!("Baseline RPM: {:?}", base.rpms.iter().map(|r| rpm_str(*r)).collect::<Vec<_>>()));

    let mut summary = Vec::new();
    for ch in 0..board.channels() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        print!("\x07");
        log.line(format!("\n>>> OUTPUT {ch} -> 100% NOW  (step {} of {})", ch + 1, board.channels()));
        let mut peak: Option<f32> = None;
        for s in 0..BOOST_SECS {
            if let Err(e) = board.set_duty(ch, 100.0) {
                log.line(format!("  set_duty failed: {e}"));
                break;
            }
            if !sleep(1) {
                break;
            }
            if let Ok(r) = board.read() {
                peak = match (peak, r.rpms[ch]) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                log.line(format!("  {}s  rpm={}", s + 1, rpm_str(r.rpms[ch])));
            }
        }
        match board.restore(ch) {
            Ok(()) => log.line(format!("<<< output {ch} restored to BIOS")),
            Err(e) => log.line(format!("!!! restore of output {ch} failed: {e} (will retry on exit)")),
        }
        summary.push((ch, base.rpms[ch], peak));
        if !sleep(SETTLE_SECS) {
            break;
        }
    }

    drop(board); // restores anything still held, deletes the snapshot file
    log.line("\n=== summary (baseline -> at 100%) ===");
    for (ch, before, peak) in summary {
        log.line(format!("output {ch}: {} -> {} rpm", rpm_str(before), rpm_str(peak)));
    }
    log.line("\nAll outputs are back under BIOS control. This window closes in 15 s.");
    std::thread::sleep(Duration::from_secs(15));
}
