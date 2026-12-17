//! Read-only smoke test: prints CPU temperatures once per second for 5 s.
//! Must run as Administrator (PawnIO requires it).
fn main() {
    let id = fanctl_hw::amd::CpuId::current();
    println!("CPU: AMD={} family={:#x} model={:#x}", id.vendor_amd, id.family, id.model);
    let io = fanctl_hw::pawnio::PawnIo::load().expect("load PawnIO");
    let temps = match fanctl_hw::amd::ZenTemps::open(&io) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error opening AMDFamily17 module: {e}");
            std::process::exit(1);
        }
    };
    for _ in 0..5 {
        match temps.read() {
            Some(t) => println!("Tctl: {:?} °C, CCDs: {:?}", t.tctl, t.ccds),
            None => println!("PCI lock busy"),
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
