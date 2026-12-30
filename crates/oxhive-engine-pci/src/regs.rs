// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004
// Public: PCI-to-PCI Bridge Architecture Specification 1.2, PCI-SIG, June 2003
//! The places and the bits of the configuration that are used by name.

pub const VENDOR: usize = 0x00;
pub const DEVICE: usize = 0x02;
pub const COMMAND: usize = 0x04;
pub const STATUS: usize = 0x06;
pub const REVISION: usize = 0x08;
pub const CLASS: usize = 0x09;
pub const CACHE_LINE: usize = 0x0c;
pub const HEADER: usize = 0x0e;
pub const BARS: usize = 0x10;
pub const SUBSYSTEM: usize = 0x2c;
pub const ROM: usize = 0x30;
pub const CAPS: usize = 0x34;
pub const LINE: usize = 0x3c;
pub const PIN: usize = 0x3d;
/// Where a header ends and what is of each device begins.
pub const OWN: usize = 0x40;

/// Those of a bridge.
pub mod bridge {
    pub const PRIMARY: usize = 0x18;
    pub const SECONDARY: usize = 0x19;
    pub const SUBORDINATE: usize = 0x1a;
    pub const LATENCY: usize = 0x1b;
    pub const PORTS_BASE: usize = 0x1c;
    pub const PORTS_LIMIT: usize = 0x1d;
    pub const STATUS: usize = 0x1e;
    pub const MEMORY_BASE: usize = 0x20;
    pub const MEMORY_LIMIT: usize = 0x22;
    pub const PREFETCH_BASE: usize = 0x24;
    pub const PREFETCH_LIMIT: usize = 0x26;
    pub const PREFETCH_BASE_HIGH: usize = 0x28;
    pub const PREFETCH_LIMIT_HIGH: usize = 0x2c;
    pub const PORTS_BASE_HIGH: usize = 0x30;
    pub const PORTS_LIMIT_HIGH: usize = 0x32;
    pub const ROM: usize = 0x38;
    pub const CONTROL: usize = 0x3e;
}

pub mod command {
    pub const PORTS: u16 = 1;
    pub const MEMORY: u16 = 2;
    /// It may write and read in the memory of the guest, and send messages.
    pub const MASTER: u16 = 4;
    pub const SERR: u16 = 0x100;
    pub const NO_PIN: u16 = 0x400;
}
pub mod status {
    pub const PIN: u16 = 8;
    pub const CAPS: u16 = 0x10;
    /// Those that go off when 1 is written.
    pub const FAULTS: u16 = 0xf900;
}
pub mod cap {
    pub const POWER: u8 = 0x01;
    pub const MSI: u8 = 0x05;
    pub const VENDOR: u8 = 0x09;
    pub const SUBSYSTEM: u8 = 0x0d;
    pub const EXPRESS: u8 = 0x10;
    pub const MSIX: u8 = 0x11;
}
pub const MULTIFUNCTION: u8 = 0x80;

pub fn word(bytes: &[u8], at: usize) -> u16 {
    number(bytes, at, 2) as u16
}
pub fn long(bytes: &[u8], at: usize) -> u32 {
    number(bytes, at, 4) as u32
}
/// The lowest byte first. What is out of `bytes` is 0.
pub fn number(bytes: &[u8], at: usize, len: usize) -> u64 {
    (0..len).rev().fold(0, |n, i| n << 8 | u64::from(bytes.get(at.saturating_add(i)).copied().unwrap_or(0)))
}
