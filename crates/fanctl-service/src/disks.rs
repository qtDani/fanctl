//! Physical disks: model, size, temperature, wear, activity and the volumes on them.
//!
//! Everything comes from Windows' storage IOCTLs on `\\.\PhysicalDriveN` (N = Windows' disk
//! number) and `\\.\C:`:
//! - model and bus: IOCTL_STORAGE_QUERY_PROPERTY / StorageDeviceProperty (vendor + product);
//!   an SSD is on the NVMe bus or has no seek penalty (StorageDeviceSeekPenaltyProperty);
//! - size: IOCTL_DISK_GET_DRIVE_GEOMETRY_EX (it works on a handle without read access);
//! - temperature: StorageDeviceTemperatureProperty, for NVMe drives falling back to the log below;
//! - NVMe wear: the SMART / Health Information log page (02h, NVMe base spec "SMART / Health
//!   Information") through StorageDevice/AdapterProtocolSpecificProperty;
//! - activity: the IOCTL_DISK_PERFORMANCE counters, the same ones behind Task Manager's
//!   "Active time" and transfer rates;
//! - volumes: IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, GetDiskFreeSpaceExW, GetVolumeInformationW.
//!
//! All of these work on a handle opened without any access rights (no Administrator needed).
//! A worker thread does the reading, so a slow or sleeping disk never holds up the fan loop;
//! [`Disks::latest`] returns its last result. Handles are opened for each pass and not kept,
//! so USB disks can still be ejected.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use fanctl_core::ipc::{DiskInfo, VolumeInfo};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BusTypeNvme, CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
    GetVolumeInformationW, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_EXTENT, DISK_GEOMETRY_EX, DISK_PERFORMANCE, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
    IOCTL_DISK_PERFORMANCE, IOCTL_STORAGE_QUERY_PROPERTY, NVMeDataTypeLogPage, PropertyStandardQuery, ProtocolTypeNvme,
    STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY, STORAGE_PROTOCOL_SPECIFIC_DATA,
    STORAGE_TEMPERATURE_DATA_DESCRIPTOR, StorageAdapterProtocolSpecificProperty, StorageDeviceProperty,
    StorageDeviceProtocolSpecificProperty, StorageDeviceSeekPenaltyProperty, StorageDeviceTemperatureProperty,
};

use crate::log;

/// Disk numbers tried.
const MAX_DISKS: u32 = 32;
/// How often the disk list, models, sizes, volumes and NVMe wear are refreshed.
const SCAN_EVERY: Duration = Duration::from_secs(60);
const TEMP_EVERY: Duration = Duration::from_secs(5);
/// Activity counters are read once per pass.
const PASS: Duration = Duration::from_secs(1);
/// GetDriveTypeW's DRIVE_FIXED.
const DRIVE_FIXED: u32 = 3;
/// NVMe log page identifier of "SMART / Health Information".
const NVME_LOG_HEALTH: u32 = 0x02;
/// One NVMe "data unit" is 1000 blocks of 512 bytes.
const NVME_DATA_UNIT: u128 = 512_000;

/// The latest disk readings, refreshed by a worker thread.
pub struct Disks {
    latest: Arc<Mutex<Vec<DiskInfo>>>,
}

impl Disks {
    /// Starts the worker; it ends by itself once this is dropped.
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(Vec::new()));
        let out = Arc::downgrade(&latest);
        if let Err(e) = std::thread::Builder::new().name("disks".into()).spawn(move || run(out)) {
            log!("disks: worker thread: {e}");
        }
        Self { latest }
    }

    pub fn latest(&self) -> Vec<DiskInfo> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn run(out: Weak<Mutex<Vec<DiskInfo>>>) {
    let mut disks = Vec::new();
    let mut models = Vec::new();
    let (mut scanned, mut temps) = (None::<Instant>, None::<Instant>);
    loop {
        let now = Instant::now();
        if scanned.is_none_or(|t| now - t >= SCAN_EVERY) {
            scanned = Some(now);
            disks = scan(std::mem::take(&mut disks));
            let found: Vec<String> = disks.iter().map(|d| d.info.model.clone()).collect();
            if found != models {
                log!("disks: {found:?}");
                models = found;
            }
        }
        let read_temps = temps.is_none_or(|t| now - t >= TEMP_EVERY);
        if read_temps {
            temps = Some(now);
        }
        for d in &mut disks {
            d.refresh(read_temps);
        }
        let Some(out) = out.upgrade() else { return };
        *out.lock().unwrap_or_else(|e| e.into_inner()) = disks.iter().map(|d| d.info.clone()).collect();
        drop(out);
        std::thread::sleep(PASS);
    }
}

struct Disk {
    number: u32,
    nvme: bool,
    info: DiskInfo,
    /// The previous activity counters and when they were read.
    perf: Option<(DISK_PERFORMANCE, Instant)>,
    /// The disk did I/O since its temperature was last read. Spinning disks are only asked for
    /// their temperature then, so fanctl never wakes one up.
    busy: bool,
    /// The NVMe log failure was logged.
    warned: bool,
}

/// Finds the disks and reads what rarely changes. Disks that are still there keep their
/// activity counters.
fn scan(mut old: Vec<Disk>) -> Vec<Disk> {
    let mut disks = Vec::new();
    for number in 0..MAX_DISKS {
        let Some(h) = open_disk(number) else { continue };
        let Some((model, size, nvme)) = identify(&h) else { continue };
        let same = old.iter().position(|d| d.number == number && d.info.model == model && d.info.size == size);
        let mut d = match same {
            Some(i) => old.swap_remove(i),
            None => Disk {
                number,
                nvme,
                info: DiskInfo { model, size, ssd: if nvme { Some(true) } else { no_seek_penalty(&h) }, ..Default::default() },
                perf: None,
                busy: false,
                warned: false,
            },
        };
        d.info.volumes.clear();
        if nvme {
            match nvme_health(&h) {
                Some(log) => {
                    d.info.temp = log.temp.or(d.info.temp);
                    d.info.health = Some(log.health);
                    d.info.written = Some(log.written);
                    d.info.hours = Some(log.hours);
                }
                None if !d.warned => {
                    d.warned = true;
                    log!("disk {number}: NVMe health log unavailable: {}", std::io::Error::last_os_error());
                }
                None => {}
            }
        }
        disks.push(d);
    }
    for (number, v) in volumes() {
        if let Some(d) = disks.iter_mut().find(|d| d.number == number) {
            d.info.volumes.push(v);
        }
    }
    disks
}

impl Disk {
    /// Reads the activity counters, and the temperature when `temp` is set.
    fn refresh(&mut self, temp: bool) {
        let Some(h) = open_disk(self.number) else {
            (self.info.read, self.info.write, self.info.active, self.perf) = (None, None, None, None);
            return;
        };
        self.activity(&h);
        if temp && (self.info.ssd == Some(true) || self.busy) {
            self.busy = false;
            self.info.temp = temperature(&h).or_else(|| self.nvme.then(|| nvme_health(&h).and_then(|l| l.temp)).flatten());
        }
    }

    fn activity(&mut self, h: &Handle) {
        let mut p: DISK_PERFORMANCE = unsafe { std::mem::zeroed() };
        let now = Instant::now();
        let cur = h.ioctl(IOCTL_DISK_PERFORMANCE, &(), &mut p).is_some().then_some((p, now));
        let (Some((p, _)), Some((p0, t0))) = (cur, std::mem::replace(&mut self.perf, cur)) else {
            (self.info.read, self.info.write, self.info.active) = (None, None, None);
            return;
        };
        let dt = (now - t0).as_secs_f64().max(0.001);
        let rate = |b: i64, b0: i64| (b - b0).max(0) as f64 / dt;
        let (read, write) = (rate(p.BytesRead, p0.BytesRead), rate(p.BytesWritten, p0.BytesWritten));
        // Idle and query times are both in 100 ns ticks; busy = the part that wasn't idle.
        let (idle, total) = (p.IdleTime - p0.IdleTime, p.QueryTime - p0.QueryTime);
        self.info.active = (total > 0).then(|| (100.0 * (1.0 - idle as f64 / total as f64)).clamp(0.0, 100.0) as f32);
        (self.info.read, self.info.write) = (Some(read), Some(write));
        self.busy |= read > 0.0 || write > 0.0;
    }
}

/// Model, size in bytes, and whether it's an NVMe drive. `None` for disks without media.
fn identify(h: &Handle) -> Option<(String, u64, bool)> {
    let mut buf = Buf::<1024>::new();
    let n = property(h, StorageDeviceProperty, &mut buf)?;
    if n < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return None;
    }
    let desc: STORAGE_DEVICE_DESCRIPTOR = buf.get(0);
    let text = &buf.0[..n];
    let model = model_name(&c_string(text, desc.VendorIdOffset), &c_string(text, desc.ProductIdOffset));

    let mut geo = Buf::<256>::new();
    h.ioctl(IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &(), &mut geo)?;
    let size = geo.get::<DISK_GEOMETRY_EX>(0).DiskSize;
    (size > 0).then_some((model, size as u64, desc.BusType == BusTypeNvme))
}

/// "Vendor Product", without the vendor when it's only the bus ("NVMe", "ATA") or already
/// starts the product name.
fn model_name(vendor: &str, product: &str) -> String {
    let bus = ["", "NVMe", "ATA"].iter().any(|b| vendor.eq_ignore_ascii_case(b));
    if bus || product.to_ascii_lowercase().starts_with(&vendor.to_ascii_lowercase()) {
        product.to_owned()
    } else {
        format!("{vendor} {product}").trim().to_owned()
    }
}

/// The NUL-terminated string at `offset` (0 = none), trimmed.
fn c_string(buf: &[u8], offset: u32) -> String {
    let Some(s) = buf.get(offset as usize..).filter(|_| offset != 0) else { return String::new() };
    let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).trim().to_owned()
}

fn no_seek_penalty(h: &Handle) -> Option<bool> {
    let mut d: DEVICE_SEEK_PENALTY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let n = property(h, StorageDeviceSeekPenaltyProperty, &mut d)?;
    (n >= size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>()).then_some(d.IncursSeekPenalty == 0)
}

/// °C, from the first (for NVMe: composite) sensor.
fn temperature(h: &Handle) -> Option<f32> {
    let mut buf = Buf::<256>::new();
    let n = property(h, StorageDeviceTemperatureProperty, &mut buf)?;
    if n < size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() {
        return None;
    }
    let d: STORAGE_TEMPERATURE_DATA_DESCRIPTOR = buf.get(0);
    let t = d.TemperatureInfo[0].Temperature;
    (d.InfoCount > 0 && (1..150).contains(&t)).then_some(t as f32)
}

struct HealthLog {
    temp: Option<f32>,
    health: f32,
    written: u64,
    hours: u64,
}

/// STORAGE_PROPERTY_QUERY carrying a STORAGE_PROTOCOL_SPECIFIC_DATA in its AdditionalParameters,
/// followed by room for the log page. The reply, a STORAGE_PROTOCOL_DATA_DESCRIPTOR, has the same
/// layout: Version and Size in place of PropertyId and QueryType.
#[repr(C)]
struct NvmeLogQuery {
    head: [u32; 2],
    data: STORAGE_PROTOCOL_SPECIFIC_DATA,
    log: [u8; 512],
}

/// The NVMe SMART / Health Information log. Offsets from the NVMe base spec: composite
/// temperature in kelvins at 1–2, Percentage Used at 5, Data Units Written at 48–63 and
/// Power On Hours at 128–143 (128-bit little-endian counters).
fn nvme_health(h: &Handle) -> Option<HealthLog> {
    let log = [StorageDeviceProtocolSpecificProperty, StorageAdapterProtocolSpecificProperty]
        .into_iter()
        .find_map(|property| nvme_log(h, property, NVME_LOG_HEALTH))?;
    let u128_at = |at: usize| u128::from_le_bytes(log[at..at + 16].try_into().expect("16 bytes"));
    let kelvin = u16::from_le_bytes([log[1], log[2]]);
    Some(HealthLog {
        temp: (kelvin > 273).then(|| (kelvin - 273) as f32),
        health: (100.0 - log[5] as f32).max(0.0),
        written: (u128_at(48) * NVME_DATA_UNIT).min(u64::MAX as u128) as u64,
        hours: u128_at(128).min(u64::MAX as u128) as u64,
    })
}

fn nvme_log(h: &Handle, property: STORAGE_PROPERTY_ID, page: u32) -> Option<[u8; 512]> {
    let mut q: NvmeLogQuery = unsafe { std::mem::zeroed() };
    q.head = [property as u32, PropertyStandardQuery as u32];
    q.data.ProtocolType = ProtocolTypeNvme;
    q.data.DataType = NVMeDataTypeLogPage as u32;
    q.data.ProtocolDataRequestValue = page;
    q.data.ProtocolDataOffset = size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() as u32;
    q.data.ProtocolDataLength = q.log.len() as u32;
    let n = h.ioctl_inout(IOCTL_STORAGE_QUERY_PROPERTY, &mut q)?;
    // The reply's Version and Size are both sizeof(STORAGE_PROTOCOL_DATA_DESCRIPTOR); the log
    // must sit right after the protocol data, where we left room for it.
    let descriptor = (size_of::<[u32; 2]>() + size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>()) as u32;
    let ok = q.head == [descriptor, descriptor]
        && q.data.ProtocolDataOffset == size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() as u32
        && q.data.ProtocolDataLength >= q.log.len() as u32
        && n >= size_of::<NvmeLogQuery>();
    ok.then_some(q.log)
}

/// Every fixed volume with a drive letter, with the disk it starts on.
fn volumes() -> Vec<(u32, VolumeInfo)> {
    let drives = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| drives & (1 << i) != 0).filter_map(|i| volume(char::from(b'A' + i))).collect()
}

fn volume(letter: char) -> Option<(u32, VolumeInfo)> {
    let root = wide(&format!("{letter}:\\"));
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    /// VOLUME_DISK_EXTENTS with room for a few extents (a spanned volume starts on the first).
    #[repr(C)]
    struct Extents {
        count: u32,
        extents: [DISK_EXTENT; 4],
    }
    let h = Handle::open(&format!(r"\\.\{letter}:"))?;
    let mut ext: Extents = unsafe { std::mem::zeroed() };
    h.ioctl(IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &(), &mut ext)?;
    if ext.count == 0 {
        return None;
    }
    let (mut total, mut free) = (0u64, 0u64);
    if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) } == 0 {
        return None;
    }
    let mut label = [0u16; 261];
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    } != 0;
    let label = if ok { String::from_utf16_lossy(&label[..label.iter().position(|&c| c == 0).unwrap_or(0)]) } else { String::new() };
    let info = VolumeInfo { letter: format!("{letter}:"), label, used: total.saturating_sub(free), total };
    Some((ext.extents[0].DiskNumber, info))
}

fn property<O>(h: &Handle, id: STORAGE_PROPERTY_ID, out: &mut O) -> Option<usize> {
    let q = STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    h.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &q, out)
}

fn open_disk(number: u32) -> Option<Handle> {
    Handle::open(&format!(r"\\.\PhysicalDrive{number}"))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// An 8-byte aligned buffer for replies that end in variable-length data.
#[repr(C, align(8))]
struct Buf<const N: usize>([u8; N]);

impl<const N: usize> Buf<N> {
    fn new() -> Self {
        Self([0; N])
    }

    /// The `T` at byte `at`.
    fn get<T: Copy>(&self, at: usize) -> T {
        assert!(at + size_of::<T>() <= N);
        // SAFETY: in bounds (checked above); T is a plain C struct, valid for any bytes.
        unsafe { std::ptr::read_unaligned(self.0.as_ptr().add(at).cast()) }
    }
}

struct Handle(HANDLE);

impl Handle {
    /// Opens a device for queries only (no access rights asked for).
    fn open(path: &str) -> Option<Self> {
        let path = wide(path);
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        (h != INVALID_HANDLE_VALUE).then_some(Self(h))
    }

    /// Sends `input` (`&()` for none) and receives into `out`; returns the bytes received.
    fn ioctl<I, O>(&self, code: u32, input: &I, out: &mut O) -> Option<usize> {
        let input = if size_of::<I>() > 0 { (input as *const I).cast() } else { std::ptr::null() };
        self.call(code, input, size_of::<I>(), (out as *mut O).cast(), size_of::<O>())
    }

    /// Like [`Handle::ioctl`] with one buffer for both directions.
    fn ioctl_inout<T>(&self, code: u32, buf: &mut T) -> Option<usize> {
        let p: *mut c_void = (buf as *mut T).cast();
        self.call(code, p, size_of::<T>(), p, size_of::<T>())
    }

    fn call(&self, code: u32, input: *const c_void, in_len: usize, out: *mut c_void, out_len: usize) -> Option<usize> {
        let mut n = 0u32;
        let ok = unsafe { DeviceIoControl(self.0, code, input, in_len as u32, out, out_len as u32, &mut n, std::ptr::null_mut()) };
        (ok != 0).then_some(n as usize)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names() {
        assert_eq!(model_name("NVMe", "Samsung SSD 990 PRO 4TB"), "Samsung SSD 990 PRO 4TB");
        assert_eq!(model_name("", "WDC WD40EFRX-68N32N0"), "WDC WD40EFRX-68N32N0");
        assert_eq!(model_name("Samsung", "Samsung Portable SSD T7"), "Samsung Portable SSD T7");
        assert_eq!(model_name("SanDisk", "Extreme 55AE"), "SanDisk Extreme 55AE");
    }

    #[test]
    fn layouts() {
        // STORAGE_PROPERTY_QUERY.AdditionalParameters starts at 8; STORAGE_PROTOCOL_SPECIFIC_DATA is 40 bytes.
        assert_eq!(std::mem::offset_of!(NvmeLogQuery, data), 8);
        assert_eq!(std::mem::offset_of!(NvmeLogQuery, log), 48);
        assert_eq!(size_of::<NvmeLogQuery>(), 560);
    }
}
