//! Read-only: prints NVIDIA GPU temperature and fan info.
fn main() {
    let path = std::env::temp_dir().join("fanctl-gpu-probe-state.json");
    let gpus = fanctl_hw::gpu::Gpus::open(path).expect("NVML init");
    for i in 0..gpus.count().expect("device count") {
        println!("{:#?}", gpus.read(i));
    }
}
