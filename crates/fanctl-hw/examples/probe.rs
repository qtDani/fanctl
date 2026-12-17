//! Probe: identifies the Super I/O chips and dumps fans, temps and PWM state.
//! Does not change any fan setting. Must run as Administrator.
use std::time::Duration;

use fanctl_hw::ite::{Ite, Slot};
use fanctl_hw::mutex::{ISA_BUS, NamedMutex};
use fanctl_hw::pawnio::PawnIo;

fn main() {
    let io = PawnIo::load().expect("load PawnIO");
    let isa = NamedMutex::open(ISA_BUS).expect("open ISA mutex");

    let mut chips = Vec::new();
    for slot in [Slot::Primary, Slot::Secondary] {
        let _g = isa.lock(Duration::from_millis(500)).expect("ISA bus lock");
        match Ite::detect(&io, slot) {
            Ok((ite, info)) => {
                println!("{slot:?} @ {:#x}: {info:?}", slot.port());
                chips.push(ite);
            }
            Err(e) => println!("{slot:?} @ {:#x}: {e}", slot.port()),
        }
    }

    for round in 0..3 {
        println!("\n--- reading {round} ---");
        for ite in &chips {
            let _g = isa.lock(Duration::from_millis(100)).expect("ISA bus lock");
            println!(
                "{:?} chip {:#06x}: bank={:?} fan_main_ctrl(0x13)={:#04x?} fan_ctrl(0x14)={:#04x?}",
                ite.slot(),
                ite.chip_id(),
                ite.bank().ok(),
                ite.fan_main_ctrl().ok(),
                ite.fan_ctrl().ok()
            );
            println!("  temps: {:?}", ite.temps());
            let rpms = ite.fan_rpms();
            for i in 0..ite.channels() {
                let rpm = rpms.as_ref().ok().and_then(|r| r[i]);
                match ite.pwm(i) {
                    Ok(p) => println!(
                        "  ch{i}: rpm={:>6} ctrl={:#04x} ({}) duty={:>3} ({:.0}%)",
                        rpm.map(|r| format!("{r:.0}")).unwrap_or("-".into()),
                        p.ctrl,
                        if p.is_auto() { "auto" } else { "manual" },
                        p.duty,
                        p.duty as f32 / 2.55
                    ),
                    Err(e) => println!("  ch{i}: {e}"),
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
