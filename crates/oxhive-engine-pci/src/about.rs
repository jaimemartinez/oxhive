// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004
// Public: PCI Express Base Specification 5.0, PCI-SIG, May 2019
//! What a PCI function says of itself, once.
use crate::virtuals::Virtuals;
use oxhive_engine_base::{Area, Lines};

/// What a function is. It never changes: what a guest can change of it goes in the state.
#[derive(Clone, Debug, Default)]
pub struct About {
    pub vendor: u16,
    pub device: u16,
    pub revision: u8,
    /// Base, sub and interface, as `0x02_00_00` for a network card.
    pub class: u32,
    /// Vendor and device of the card. `None` for 1af4:1100, which is what those of QEMU have if they say nothing.
    pub subsystem: Option<(u16, u16)>,
    /// The pin of its interrupt, 0 for A.
    pub pin: Option<u8>,
    /// It has 4096 bytes of configuration and not 256.
    pub express: bool,
    pub bridge: bool,
    pub bars: Vec<Bar>,
    /// A program for the processor, that a firmware copies and runs. It is seen where the guest puts it, with zeros up to a power of 2.
    pub rom: Vec<u8>,
    /// Each one is put at the head of the list, so the last one is the first that a guest finds.
    pub caps: Vec<Cap>,
    pub extended: Vec<Extended>,
    /// Functions that the guest can turn on besides this one.
    pub virtuals: Option<Virtuals>,
    /// Areas that are in no BAR. The function says where they are with `cx.place`.
    pub areas: Vec<Area>,
    /// Lines besides the pin. The bus adds its own ones after them.
    pub lines_in: Vec<Lines>,
    pub lines_out: Vec<Lines>,
    /// Bytes of the configuration that begin with something else, and which of their bits can be written. From 0x40 on, what is said nowhere begins at 0 and can be written.
    pub begin: Vec<(u16, Vec<u8>)>,
    pub mask: Vec<(u16, Vec<u8>)>,
}

/// Where a BAR goes, and with how many bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wide {
    Ports,
    Memory,
    /// Memory that can be read ahead.
    Prefetch,
    /// It takes also the next BAR.
    Memory64,
    Prefetch64,
}

impl Wide {
    pub(crate) fn bits(self) -> u8 {
        match self {
            Wide::Ports => 1,
            Wide::Memory => 0,
            Wide::Prefetch => 8,
            Wide::Memory64 => 4,
            Wide::Prefetch64 => 12,
        }
    }
    pub(crate) fn is_64(self) -> bool {
        matches!(self, Wide::Memory64 | Wide::Prefetch64)
    }
}

/// A piece of memory or of ports that the guest puts where it wants.
#[derive(Clone, Debug)]
pub struct Bar {
    /// 0 to 5.
    pub number: u8,
    pub wide: Wide,
    /// A power of 2; for ports 4 at least, for memory 16.
    pub size: u64,
    /// The areas that there are in it, and where each one begins. If two are in the same place the last one is seen. Where there is none, nobody answers.
    pub parts: Vec<(u64, Area)>,
}

impl Bar {
    /// One that is a single area. Its size grows to a power of 2.
    pub fn new(number: u8, wide: Wide, area: Area) -> Bar {
        let least = if wide == Wide::Ports { 4 } else { 16 };
        Bar { number, wide, size: area.size.checked_next_power_of_two().unwrap_or(1 << 63).max(least), parts: vec![(0, area)] }
    }
}

/// A capability. `at` is where it goes; the first place with room if it is `None`.
#[derive(Clone, Debug)]
pub enum Cap {
    /// Its bytes from the third one on (after its number and the next one), and which of their bits can be written or go off with a 1; those that are not said cannot.
    Plain { id: u8, at: Option<u8>, bytes: Vec<u8>, mask: Vec<u8>, clears: Vec<u8> },
    /// Messages: `count` is a power of 2 up to 32. `masks`: the guest can hold each one.
    Msi { at: Option<u8>, count: u8, wide: bool, masks: bool },
    /// Up to 2048 messages, in a table of 16 bytes for each, and the bits of those that wait. Each one is in a BAR, from a multiple of 8 on.
    Msix { at: Option<u8>, count: u16, table: (u8, u32), pending: (u8, u32) },
    /// That of PCI Express, for a device that is not a port. Its kind is that of its seat. The older version (1) has 20 bytes and nothing to write.
    /// `resets`: the guest can reset the function alone. `link`: the bits of the control of the link that can be written.
    Express { at: Option<u8>, version: u8, resets: bool, link: u16 },
    /// It can be put to sleep: only D0 and D3. A function that is not in D0 has no BARs.
    Power { at: Option<u8> },
}

impl Cap {
    /// Messages of the second kind with a BAR only for them: 4 KiB, the table at 0 and those that wait at 2048; more if they do not fit. Its place is seen by saved machines and does not change.
    pub fn msix_alone(number: u8, count: u16) -> (Cap, Bar) {
        let table = u64::from(count) * 16;
        let waits = (u64::from(count).div_ceil(64) * 8).max(8);
        let (at, size) = if count <= 128 { (2048, 4096) } else { (table, (table + waits).next_power_of_two()) };
        let cap = Cap::Msix { at: None, count, table: (number, 0), pending: (number, at as u32) };
        (cap, Bar { number, wide: Wide::Memory, size, parts: Vec::new() })
    }
}

/// A capability of those that go from 0x100 on, in the order in which they are seen.
#[derive(Clone, Debug)]
pub struct Extended {
    pub id: u16,
    pub version: u8,
    pub at: u16,
    /// From the fifth byte on.
    pub bytes: Vec<u8>,
    pub mask: Vec<u8>,
    pub clears: Vec<u8>,
}
