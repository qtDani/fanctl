//! Network throughput: the byte counters of the wired and wireless adapters, from GetIfTable2.
//!
//! Only real adapters count: hardware interfaces that aren't filter layers stacked on them
//! (each adapter also appears once per filter driver, e.g. "…-WFP Native MAC Layer
//! LightWeight Filter-0000", with the same counters), that are up, and that are Ethernet
//! (IF_TYPE_ETHERNET_CSMACD) or Wi-Fi (IF_TYPE_IEEE80211).

use std::collections::HashMap;
use std::time::Instant;

use fanctl_core::ipc::NetUsage;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;

use crate::log;

/// MIB_IF_ROW2.InterfaceAndOperStatusFlags bits (netioapi.h).
const HARDWARE_INTERFACE: u8 = 1 << 0;
const FILTER_INTERFACE: u8 = 1 << 1;

struct Adapter {
    luid: u64,
    name: String,
    /// Bits per second.
    link: u64,
    rx: u64,
    tx: u64,
}

#[derive(Default)]
pub struct Network {
    /// Per adapter LUID, the byte counters last seen.
    last: HashMap<u64, (u64, u64)>,
    when: Option<Instant>,
    /// Per adapter LUID, bytes moved since the service started (to name the busiest).
    moved: HashMap<u64, u64>,
    warned: bool,
}

impl Network {
    /// Throughput since the previous call (`None` on the first, or without any adapter up).
    pub fn read(&mut self) -> Option<NetUsage> {
        let Some(adapters) = adapters() else {
            if !std::mem::replace(&mut self.warned, true) {
                log!("network: GetIfTable2 failed");
            }
            return None;
        };
        let now = Instant::now();
        let dt = self.when.replace(now).map(|t| (now - t).as_secs_f64());
        let (mut down, mut up) = (0u64, 0u64);
        let mut last = HashMap::with_capacity(adapters.len());
        for a in &adapters {
            if let Some(&(rx, tx)) = self.last.get(&a.luid) {
                // A counter that went backwards was reset (adapter restarted): no traffic to add.
                let (rx, tx) = (a.rx.saturating_sub(rx), a.tx.saturating_sub(tx));
                down += rx;
                up += tx;
                *self.moved.entry(a.luid).or_default() += rx + tx;
            }
            last.insert(a.luid, (a.rx, a.tx));
        }
        self.last = last;
        let dt = dt.filter(|&d| d > 0.0)?;
        // The adapter that moved the most; the first one while nothing has moved yet.
        let busiest = adapters.iter().rev().max_by_key(|a| self.moved.get(&a.luid).copied().unwrap_or(0))?;
        Some(NetUsage {
            name: busiest.name.clone(),
            link: Some(busiest.link).filter(|&l| l > 0 && l != u64::MAX),
            down: down as f64 / dt,
            up: up as f64 / dt,
        })
    }
}

fn adapters() -> Option<Vec<Adapter>> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return None;
    }
    // SAFETY: GetIfTable2 returned a table of NumEntries rows; freed below.
    let rows: &[MIB_IF_ROW2] = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) };
    let out = rows
        .iter()
        .filter(|r| {
            let flags = r.InterfaceAndOperStatusFlags._bitfield;
            flags & HARDWARE_INTERFACE != 0
                && flags & FILTER_INTERFACE == 0
                && r.OperStatus == IfOperStatusUp
                && matches!(r.Type, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
        })
        .map(|r| Adapter {
            luid: unsafe { r.InterfaceLuid.Value },
            name: String::from_utf16_lossy(&r.Description[..r.Description.iter().position(|&c| c == 0).unwrap_or(0)]),
            link: r.ReceiveLinkSpeed,
            rx: r.InOctets,
            tx: r.OutOctets,
        })
        .collect();
    unsafe { FreeMibTable(table.cast()) };
    Some(out)
}
