// SPDX-License-Identifier: GPL-2.0-or-later
//! RGB lighting, taken from Duce (https://github.com/qtDani/Duce).
//!
//! `board` (Gigabyte ITE USB HID: IT5711 / IT8297 / IT5702) and `gpu` (ASUS NVIDIA
//! cards with an ENE "AUMA" chip, over NVAPI I2C) are Duce's modules unchanged.
//! Credit: the OpenRGB project (GPL-2.0-or-later) for the controller protocols.

pub mod board;
pub mod gpu;
pub mod hw;
pub mod log;
