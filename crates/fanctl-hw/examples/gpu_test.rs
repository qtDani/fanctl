//! Sets every GPU fan to 50% for 8 s, then restores the driver's automatic mode.
//! Usage (as Administrator): gpu_test [log-file]
use std::io::Write;
use std::time::Duration;

use fanctl_hw::gpu::Gpus;

fn main() {
    let mut log = std::env::args().nth(1).and_then(|p| std::fs::File::create(p).ok());
    let mut say = |s: String| {
        println!("{s}");
        if let Some(f) = &mut log {
            let _ = writeln!(f, "{s}");
        }
    };
    let mut gpus = Gpus::open(Gpus::default_state_path()).expect("NVML init");
    let r = gpus.read(0).expect("read");
    say(format!("before: {} {:?}°C fans={:?}", r.name, r.temp_c, r.fans));
    for fan in 0..r.fans.len() as u32 {
        if let Err(e) = gpus.set_fan(0, fan, 50.0) {
            say(format!("set fan {fan} failed: {e}"));
        }
    }
    for s in 1..=8 {
        std::thread::sleep(Duration::from_secs(1));
        say(format!("{s}s: {:?}", gpus.read(0).map(|r| r.fans)));
    }
    say(format!("restore: {:?}", gpus.restore_all()));
    std::thread::sleep(Duration::from_secs(3));
    say(format!("after: {:?}", gpus.read(0).map(|r| r.fans)));
}
