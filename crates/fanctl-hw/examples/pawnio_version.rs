//! Smoke test: loads PawnIOLib.dll and prints its version.
fn main() {
    match fanctl_hw::pawnio::PawnIo::load().and_then(|io| io.version()) {
        Ok((a, b, c)) => println!("PawnIOLib {a}.{b}.{c}"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
