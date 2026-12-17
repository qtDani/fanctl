//! Signed PawnIO module blobs, embedded at build time.
//!
//! Source: https://github.com/namazso/PawnIO.Modules release 0.2.12 (LGPL-2.1,
//! see vendor/pawnio-modules/release_0_2_12/COPYING). The driver verifies each
//! blob's signature on load. SHA-256 hashes are recorded in docs/research-pawnio.md.

pub const LPC_IO: &[u8] = include_bytes!("../../../vendor/pawnio-modules/release_0_2_12/LpcIO.bin");
pub const AMD_FAMILY_17: &[u8] = include_bytes!("../../../vendor/pawnio-modules/release_0_2_12/AMDFamily17.bin");
pub const ISA_BRIDGE_EC: &[u8] = include_bytes!("../../../vendor/pawnio-modules/release_0_2_12/IsaBridgeEC.bin");
