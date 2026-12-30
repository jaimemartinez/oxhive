// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PPC460EX/EXr/GT Embedded Processor User's Manual"
//! What a 460EX has inside besides its larger devices, all of it of device control, four bytes for each register: its clocks, its system registers, the bridge to the slow bus, the cache and the memory inside, the copies of memory, and
//! the registers of its two buses of PCI Express, where there is no card.
//!
//! A copy ends before the order that asks for it does. It is of 512 KiB at most, and from memory to memory: one to or from a device is not done yet.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc460exSoc>();

/// Each area and the register where it begins.
pub const PLACES: [(u16, u64); 8] = [(CLOCKS, 0x0c), (CACHE, 0x20), (MORE, 0x66), (BRIDGE, 0xa4), (INSIDE, 0xb0), (COPIES, 0x200), (BUSES, 0x100), (LAST, 0x320)];
/// The clocks and the system: an index and its value, twice.
const CLOCKS: u16 = 0;
/// The memory inside, and from 0x30 on the cache.
const CACHE: u16 = 1;
const MORE: u16 = 2;
const BRIDGE: u16 = 3;
const INSIDE: u16 = 4;
const COPIES: u16 = 5;
const BUSES: u16 = 6;
const LAST: u16 = 7;
/// What there is in each bus of PCI Express, that is nobody: the board gives where.
const NOBODY: u16 = 8;

const CACHE_STATE: u64 = 0x34 - 0x20;
/// How many registers each bus has, and from one to the next.
const OF_BUS: usize = 23;
const NEXT_BUS: u64 = 0x20;
const CONFIG_HIGH: usize = 0;
const CONFIG_LOW: usize = 1;
const CONFIG_MASK: usize = 2;
const LEAST: u64 = 1 << 20;
const MOST: u64 = 256 << 20;

/// Of each channel.
mod copy {
    pub const CONTROL: usize = 0;
    pub const COUNT: usize = 1;
    pub const FROM: usize = 2;
    pub const TO: usize = 4;
    pub const STATE: u64 = 0x20;
    pub const GO: u32 = 1 << 31;
    pub const TO_GOES_ON: u32 = 1 << 24;
    pub const FROM_GOES_ON: u32 = 1 << 23;
    pub const DOWN: u32 = 1 << 2;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// The configuration of each bus of PCI Express.
    pub buses: [Option<Space>; 2],
}

state! {
    pub struct CopyState: "ppc440-dma-channel", version 1 {
        /// The control, the count, and the high and the low half of from where, to where and the list.
        registers: [u32; 8],
    }
}
state! {
    pub struct BusState: "ppc460ex-pcie-host", version 1 {
        registers: [u32; 23],
    }
}
state! {
    pub struct Ppc460exSocState: "ppc460ex-soc", version 1 {
        clock: u32,
        system: u32,
        bridge: [u32; 2],
        copies: [CopyState; 4],
        copied: u32,
        buses: [BusState; 2],
    }
}
const COPY: CopyState = CopyState { registers: [0; 8] };
const BUS: BusState = BusState { registers: [0; OF_BUS] };
const NEW: Ppc460exSocState = Ppc460exSocState { clock: 0, system: 0, bridge: [0; 2], copies: [COPY; 4], copied: 0, buses: [BUS; 2] };

pub struct Ppc460exSoc {
    setup: Setup,
    s: Ppc460exSocState,
}

fn clock(index: u32) -> u32 {
    match index {
        0x60 => 0xb501_0900,
        0x80 => 0x0500_0000,
        0xc0 => 0x0200_0000,
        0xe0 | 0x100 => 0x0100_0000,
        _ => 0,
    }
}
fn system(index: u32) -> u32 {
    match index {
        0x20 => 0xb519,
        0x21 => 0xa900_0000,
        0x83 => 0x0010_0000,
        0xe1 => 0x2000_0000,
        // Its two ports of PCI Express.
        0x303 | 0x343 => 0x1000,
        0x304 | 0x344 => 0x0101_0000,
        0x305 | 0x345 => 0x0001_1000,
        0x310 | 0x365 => 1,
        _ => 0,
    }
}

impl CopyState {
    fn address(&self, n: usize) -> u64 {
        u64::from(self.registers[n]) << 32 | u64::from(self.registers[n + 1])
    }
    /// Does it, or nothing if some of it is not there.
    fn copy(&self, memory: &Memory) -> Option<()> {
        let control = self.registers[copy::CONTROL];
        let pieces = u64::from(self.registers[copy::COUNT] & 0xffff);
        let one = 1u64 << (control >> 25 & 3);
        // Of 512 KiB at most.
        let all = pieces.checked_mul(one).filter(|n| *n != 0)?;
        // Where each side begins, and how much of it is used.
        let side = |n: usize, goes_on: u32| {
            let at = self.address(n);
            match (control & goes_on != 0, control & copy::DOWN != 0) {
                (false, _) => Some((at, one)),
                (true, false) => Some((at, all)),
                (true, true) => Some((at.checked_sub(all - one)?, all)),
            }
        };
        let ((from, from_len), (to, to_len)) = (side(copy::FROM, copy::FROM_GOES_ON)?, side(copy::TO, copy::TO_GOES_ON)?);
        let mut bytes = vec![0; from_len as usize];
        memory.read(from, &mut bytes).ok()?;
        let one = one as usize;
        let written = match (from_len == all, to_len == all) {
            (true, true) => bytes,
            // The same piece in each place.
            (false, true) => bytes.repeat(pieces as usize),
            // Only the last one stays: the first in memory if it goes down.
            (true, false) if control & copy::DOWN != 0 => bytes[..one].to_vec(),
            (true, false) => bytes[bytes.len() - one..].to_vec(),
            (false, false) => bytes,
        };
        // It is looked at before it is written, so that a half is not left.
        let mut was = vec![0; written.len()];
        memory.read(to, &mut was).ok()?;
        memory.write(to, &written).ok()
    }
}

impl BusState {
    /// Where the configuration is seen, and how much of it.
    fn config(&self) -> Option<(u64, u64)> {
        let mask = self.registers[CONFIG_MASK];
        let len = u64::from((mask & !1).wrapping_neg()).min(MOST);
        let at = u64::from(self.registers[CONFIG_HIGH]) << 32 | u64::from(self.registers[CONFIG_LOW]);
        (mask & 1 != 0 && len >= LEAST && len.is_power_of_two() && at.checked_add(len).is_some()).then_some((at, len))
    }
}

impl Ppc460exSoc {
    fn show(&self, cx: &mut Cx) {
        for (n, (space, bus)) in (0u16..).zip(self.setup.buses.iter().zip(&self.s.buses)) {
            cx.rank(NOBODY + n, UNDER);
            cx.place(NOBODY + n, space.map(|s| (s, 0)));
            let seen = space.and_then(|s| bus.config().map(|(at, len)| Window { space: Space::MEMORY, at, len, rank: 1 + i32::from(n), shows: (s, 0), read_only: false, written: None }));
            cx.window(n, seen);
        }
    }
    fn of_bus(&mut self, at: u64) -> Option<&mut u32> {
        self.s.buses.get_mut((at / NEXT_BUS) as usize)?.registers.get_mut((at % NEXT_BUS) as usize)
    }
}
/// Under any card.
const UNDER: i32 = -1;

impl Device for Ppc460exSoc {
    const NAME: &'static str = "ppc460ex-soc";
    type Setup = Setup;
    type State = Ppc460exSocState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.buses[0].is_some() && setup.buses[0] == setup.buses[1] {
            return Err(Refused::new("its two buses are apart"));
        }
        Ok(Ppc460exSoc { setup, s: NEW })
    }
    fn shape(&self) -> Shape {
        let area = |name, registers: u64| Area::new(name, registers * 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big);
        Shape {
            areas: vec![
                area("clocks", 4),
                area("cache", 0x18),
                area("system", 2),
                area("ahb", 2),
                area("inside", 11),
                area("dma", 0x27),
                area("pcie", 0x20 + OF_BUS as u64),
                area("system-0", 1),
                Area::new("pcie-nobody-0", MOST),
                Area::new("pcie-nobody-1", MOST),
            ],
            lines_in: vec![],
            lines_out: vec![],
        }
    }
    fn state(&mut self) -> &mut Ppc460exSocState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.show(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = NEW;
        self.show(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        if place.area >= NOBODY {
            return u64::MAX;
        }
        let at = place.at / 4;
        u64::from(match (place.area, at) {
            (CLOCKS, 0) => self.s.clock,
            (CLOCKS, 1) => clock(self.s.clock),
            (CLOCKS, 2) => self.s.system,
            (CLOCKS, _) => system(self.s.system),
            (CACHE, CACHE_STATE) => 0x8000_0000,
            (BRIDGE, n) => self.s.bridge[n as usize & 1],
            (COPIES, copy::STATE) => self.s.copied,
            (COPIES, 0..copy::STATE) => self.s.copies[at as usize / 8].registers[at as usize % 8],
            (BUSES, _) => self.of_bus(at).copied().unwrap_or(0),
            _ => 0,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (at, value) = (place.at / 4, value as u32);
        match (place.area, at) {
            (CLOCKS, 0) => self.s.clock = value,
            (CLOCKS, 2) => self.s.system = value,
            (BRIDGE, n) => self.s.bridge[n as usize & 1] = value,
            (COPIES, copy::STATE) => self.s.copied &= !value,
            (COPIES, 0..copy::STATE) => {
                let channel = &mut self.s.copies[at as usize / 8];
                channel.registers[at as usize % 8] = value;
                if at as usize % 8 == copy::CONTROL && value & copy::GO != 0 {
                    // Nobody is told how it went.
                    let _ = channel.copy(cx.memory());
                }
            }
            (BUSES, _) => {
                if let Some(register) = self.of_bus(at) {
                    *register = value;
                }
                self.show(cx);
            }
            _ => {}
        }
    }
}
