//! Hardware-independent core of fanctl.
//!
//! Everything here is pure logic: curves, config, the per-tick control
//! decisions, and the IPC message types shared by the service and the UI.
//! The hardware layer feeds it sensor readings and applies its commands.

pub mod config;
pub mod controller;
pub mod curve;
pub mod ipc;

/// Identifies a temperature sensor, e.g. `"cpu.tctl"`, `"gpu0.core"`, `"mb.system1"`.
pub type SensorId = String;

/// Identifies a fan header / controllable fan, e.g. `"mb.fan1"`, `"gpu0.fan1"`.
pub type FanId = String;
