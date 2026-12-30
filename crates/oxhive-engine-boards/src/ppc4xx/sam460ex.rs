// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PPC460EX/EXr/GT Embedded Processor User's Manual"
//! `sam460ex`, with a 460EX: four controllers of interrupts, DDR2, PCI-X, two empty buses of PCI Express, and the clock and the description of the memory on I2C.
//!
//! Its two controllers of USB are places where nobody answers yet, and its graphics and its disk card are not there.
use super::{CRITICAL, DEVICE_CONTROL, ORDINARY, dcr, processor, uic};
use crate::board::{self, Board, Contents, Firmware, On, Value, Wanted};
use crate::program;
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Made, Memory, Order, Part, Refused, Space};
use oxhive_engine_boot::flash::{Chips, Flash, Seen, Setup as FlashSetup};
use oxhive_engine_chips::i2c::{Bus as I2c, eeprom::Eeprom, m41t80::M41t80, spd};
use oxhive_engine_chips::ppc_uic;
use oxhive_engine_chips::ppc4xx_i2c::Ppc4xxI2c;
use oxhive_engine_chips::ppc4xx_mal::{self, Ppc4xxMal};
use oxhive_engine_chips::ppc440_sdram::{self, Ppc440Sdram};
use oxhive_engine_chips::ppc460ex_soc::{self, Ppc460exSoc};
use oxhive_engine_chips::serial::{self, Serial};
use oxhive_engine_chips::{ppc4xx_ebc, ppc4xx_plb};
use oxhive_engine_pci::host::RAM;
use oxhive_engine_pci::ppc440_pcix::Ppc440Pcix;
use oxhive_engine_pci::{Bus, Link};

pub static SAM460EX: Board = Board {
    name: "sam460ex",
    about: "aCube Sam460ex",
    on: &[
        On { program: "ppc", cpu: "460exb-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "460exb-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    memory: 512 << 20,
    ram: Some("ppc4xx.sdram"),
    firmware: &[("ppc", FIRMWARE), ("ppc64", FIRMWARE)],
    make,
    ..Board::PLAIN
};
const FIRMWARE: &str = "u-boot-sam460-20100605.bin";

mod map {
    /// The memory that stands for the second cache.
    pub const CACHE: (u64, u64) = (0x4_0000_0000, 256 << 10);
    pub const OHCI: (u64, u64) = (0x4_bffd_0000, 0x100);
    pub const EHCI: (u64, u64) = (0x4_bffd_0400, 0x1000);
    pub const SERIAL: [u64; 2] = [0x4_ef60_0300, 0x4_ef60_0400];
    pub const I2C: [u64; 2] = [0x4_ef60_0700, 0x4_ef60_0800];
    pub const FLASH: (u64, u64) = (0x4_fff0_0000, 1 << 20);
    /// Where the firmware is in the flash.
    pub const FIRMWARE: u64 = 0x8_0000;
    pub const PORTS: u64 = 0xc_0800_0000;
    pub const CONFIG: u64 = 0xc_0ec0_0000;
    pub const BRIDGE: u64 = 0xc_0ec8_0000;
}
/// The controllers of interrupts after the first one: where each one has its registers, and the input of the first one for its ordinary output; the critical one goes to the next.
const OTHERS: [(u64, u16); 3] = [(0xd0, 30), (0xe0, 10), (0xf0, 16)];
/// Whose input each one is, and which.
mod input {
    pub const SERIAL: [(usize, u16); 2] = [(1, 1), (0, 1)];
    pub const I2C: [(usize, u16); 2] = [(0, 2), (0, 3)];
    pub const PCI: (usize, u16) = (1, 0);
    pub const NETWORK: (usize, u16) = (2, 3);
}
const BLOCK: u32 = 64 << 10;
/// Where what the flash holds is kept.
const FLASH: Space = Space(6);

fn number(kind: &'static str, n: u64) -> Value {
    Value::Number(kind, n)
}

/// What the module of memory says of itself.
fn module(memory: u64) -> Result<[u8; 256], Refused> {
    let kind = if memory < 128 << 20 { spd::Kind::Ddr } else { spd::Kind::Ddr2 };
    let mut all = spd::describe(kind, memory).ok_or_else(|| Refused::new("no module of memory has so much"))?;
    // It is a small one.
    all[20] = 4;
    all[63] = spd::sum(&all);
    Ok(all)
}

/// What the flash holds, and whether it can be written.
fn flash(w: &Wanted) -> Result<(Memory, bool), Refused> {
    match w.flashes.first().and_then(Option::as_ref) {
        Some(Contents { memory, len, writable }) if *len == map::FLASH.1 => return Ok((memory.clone(), *writable)),
        Some(c) => return Err(Refused::new(format!("device 'cfi.pflash01' requires {} bytes, pflash0 block backend provides {} bytes", map::FLASH.1, c.len))),
        None => {}
    }
    let memory = Memory::new(vec![Part { start: 0, len: map::FLASH.1, file: None, read_only: false }])?;
    match &w.firmware {
        Firmware::Given(file) => {
            let bytes = program::whole(file.as_ref(), map::FLASH.1 - map::FIRMWARE)?;
            memory.write(map::FIRMWARE, &bytes).map_err(|_| Refused::new("the firmware does not fit in the flash"))?;
        }
        // To look at the board nothing has to run.
        _ if w.held => {}
        _ => return Err(Refused::new(format!("could not load firmware '{FIRMWARE}'"))),
    }
    Ok((memory, true))
}

fn make(w: &Wanted) -> Result<board::Made, Refused> {
    if w.kernel.is_some() {
        return Err(Refused::new("-kernel is not there yet in this board"));
    }
    let setup = ppc440_sdram::Setup { memory: w.memory, space: RAM };
    let sdram = Made::of::<Ppc440Sdram>(setup)?;
    let mut b = Build::new(vec![Part { start: map::CACHE.0, len: map::CACHE.1, file: None, read_only: false }], w.held)?;
    b.region(crate::small::UNATTACHED, "ppc440.l2cache_ram", map::CACHE.0, map::CACHE.1, 0);
    let machine = b.made.machine.clone();
    // The rest is seen through its controller.
    machine.set_memory_of(RAM, Memory::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }])?);
    let control = |slot, area, register: u64| machine.place(slot, area, Some((DEVICE_CONTROL, register * 4)));

    processor(&mut b, w, "460exb");
    let path = b.unnamed();
    let plb = b.plain(&path, &ppc4xx_plb::KIND, &[], [])?;
    control(&plb, 0, ppc4xx_plb::FIRST);
    let first = uic(&mut b, dcr::UIC)?;
    b.interrupt(&first, ppc_uic::ORDINARY, 0, ORDINARY);
    b.interrupt(&first, ppc_uic::CRITICAL, 0, CRITICAL);
    let mut uics = vec![first.clone()];
    for (at, enters) in OTHERS {
        let one = uic(&mut b, at)?;
        b.join(&one, ppc_uic::ORDINARY, &first, enters);
        b.join(&one, ppc_uic::CRITICAL, &first, enters + 1);
        uics.push(one);
    }

    let path = b.unnamed();
    let sdram = b.chip(&path, sdram, "ppc4xx-sdram-ddr2", &[], [("nbanks", number("uint32", 1))])?;
    control(&sdram, ppc440_sdram::INDEX, dcr::SDRAM);
    control(&sdram, ppc440_sdram::BANKS, 0x40);

    let mut bus = I2c::new();
    bus.chip(0x50, None, Eeprom::new(256, 1, true, &module(w.memory)?)?)?;
    bus.chip(0x68, None, M41t80::new())?;
    for (n, (bus, at)) in [bus, I2c::new()].into_iter().zip(map::I2C).enumerate() {
        let path = b.unnamed();
        let i2c = b.chip(&path, Made::of::<Ppc4xxI2c>(bus)?, "ppc4xx-i2c", &[Some(at)], [])?;
        b.thing(format!("{path}/i2c"), "i2c-bus", Vec::new());
        let (of, enters) = input::I2C[n];
        b.join(&i2c, 0, &uics[of], enters);
        for (kind, address) in [("smbus-eeprom", 0x50), ("m41t80", 0x68)].into_iter().filter(|_| n == 0) {
            let path = b.unnamed();
            b.thing(path, kind, Build::device([("address", number("uint8", address))]));
        }
    }

    let path = b.unnamed();
    let ebc = b.plain(&path, &ppc4xx_ebc::KIND, &[], [])?;
    control(&ebc, 0, ppc4xx_ebc::FIRST);
    let path = b.unnamed();
    let mal = b.chip(&path, Made::of::<Ppc4xxMal>(ppc4xx_mal::Setup { sends: 4, receives: 16 })?, "ppc4xx-mal", &[], [("txc-num", number("uint8", 4)), ("rxc-num", number("uint8", 16))])?;
    control(&mal, 0, ppc4xx_mal::FIRST);
    for n in 0..4 {
        b.join(&mal, n, &uics[input::NETWORK.0], input::NETWORK.1 + n);
    }
    b.absent("ppc4xx-ehci-usb", map::EHCI.0, map::EHCI.1, 0)?;
    b.absent("sysbus-ohci", map::OHCI.0, map::OHCI.1, 0)?;

    // What it has inside is in one device, with its two buses of PCI Express.
    let buses = [Bus::new(0x100)?, Bus::new(0x200)?];
    let soc = b.chip("/machine/soc", Made::of::<Ppc460exSoc>(ppc460ex_soc::Setup { buses: buses.map(|bus| Some(bus.config())) })?, "ppc460ex-soc", &[], [])?;
    for (area, register) in ppc460ex_soc::PLACES {
        control(&soc, area, register);
    }
    for n in 0..2 {
        let path = b.unnamed();
        b.thing(&path, "ppc460ex-pcie-host", Build::device([("busnum", number("int32", n)), ("dcrn-base", number("int32", 0x100 + n * 0x20))]));
        b.thing(format!("{path}/pcie.{n}"), "PCIE", Vec::new());
    }

    let path = b.unnamed();
    let bridge = b.chip(&path, Made::of::<Ppc440Pcix>(Bus::ROOT)?, "ppc440-pcix-host", &[Some(map::CONFIG), Some(map::CONFIG + 4), Some(map::BRIDGE)], [])?;
    b.thing(format!("{path}/pci.0"), "PCI", Vec::new());
    b.join(&bridge, 0, &uics[input::PCI.0], input::PCI.1);
    machine.window(0, Some(oxhive_engine_base::Window { space: Space::MEMORY, at: map::PORTS, len: 0x1_0000, rank: 0, shows: (Space::PORTS, 0), read_only: false, written: None }));

    for (at, (of, enters)) in map::SERIAL.into_iter().zip(input::SERIAL).take(w.serials.unwrap_or(1)) {
        let path = b.unnamed();
        let made = Made::of::<Serial>(serial::Setup { baudbase: 399_193, ..serial::Setup::default() })?;
        let slot = b.chip(&path, made, "serial-mm", &[Some(at)], [("regshift", number("uint8", 0)), ("endianness", number("uint8", 1))])?;
        b.join(&slot, 0, &uics[of], enters);
        b.made.serials.push(slot);
    }

    let path = b.unnamed();
    let (contents, writable) = flash(w)?;
    machine.set_memory_of(FLASH, contents.clone());
    let orders = Some(Seen { space: Space::MEMORY, at: map::FLASH.0, rank: 0 });
    let setup = FlashSetup { contents, space: FLASH, len: map::FLASH.1 as u32, writable, chips: Chips::Alone { block: BLOCK }, orders, reads: None };
    let values = [
        ("num-blocks", number("uint32", map::FLASH.1 / u64::from(BLOCK))),
        ("sector-length", number("uint64", BLOCK.into())),
        ("width", number("uint8", 1)),
        ("big-endian", Value::Yes(true)),
        ("id0", number("uint16", 0x89)),
        ("id1", number("uint16", 0x18)),
        ("name", Value::Text("str", "sam460ex.flash".into())),
    ];
    let slot = b.chip(&path, Made::of::<Flash>(setup)?, "cfi.pflash01", &[], values)?;
    b.region(&path, "sam460ex.flash", map::FLASH.0, map::FLASH.1, 0);
    b.made.flashes.push(slot);

    b.made.buses = Some(Box::new(Root::new(&machine, &bridge, Link::Pci)?.only(1, 31)));
    Ok(b.made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Door, Options, Reset};
    use oxhive_engine_pci::sample;

    fn wanted() -> Wanted {
        Wanted { program: "ppc", memory: 512 << 20, serials: Some(2), held: true, ..Wanted::default() }
    }
    fn get(d: &mut Door, space: Space, at: u64) -> u32 {
        let mut b = [0; 4];
        d.read(space, at, &mut b);
        u32::from_be_bytes(b)
    }

    #[test]
    fn it_answers_as_the_original() {
        crate::said::says(&SAM460EX, &Wanted { serials: Some(1), ..wanted() }, include_str!("said/sam460ex.txt"));
    }

    #[test]
    fn what_is_in_each_place() {
        let mut made = SAM460EX.made(&wanted()).unwrap();
        made.buses.as_mut().unwrap().add("card", &sample::KIND, Options::default()).unwrap();
        made.machine.reset_all(Reset::On);
        let mut d = made.machine.door();
        // The first card is in the slot 1.
        d.write(Space::MEMORY, map::CONFIG, &0x800u32.to_le_bytes());
        assert_eq!(get(&mut d, Space::MEMORY, map::CONFIG + 4).swap_bytes(), 0x10ff_1af4);
        // The memory to its end, and the one that stands for the cache.
        for at in [(512 << 20) - 4, map::CACHE.0, map::CACHE.0 + map::CACHE.1 - 4] {
            d.write(Space::MEMORY, at, &7u32.to_be_bytes());
            assert_eq!(get(&mut d, Space::MEMORY, at), 7, "{at:#x}");
        }
        assert_eq!(get(&mut d, Space::MEMORY, 512 << 20), 0);
        // Each one of device control is where the processor looks for it.
        d.write(DEVICE_CONTROL, 0x0c * 4, &0x60u32.to_be_bytes());
        assert_eq!([0x0d, 0x34, 0x40].map(|r| get(&mut d, DEVICE_CONTROL, r * 4)), [0xb501_0900, 0x8000_0000, 0xf001]);
    }

    #[test]
    fn the_interrupts_go_by_the_first_controller() {
        let made = SAM460EX.made(&wanted()).unwrap();
        made.machine.reset_all(Reset::On);
        let mut d = made.machine.door();
        // The first port is of the second controller, that is in the input 30 of the first.
        for (at, bit) in [(0xd0, 1), (0xc0, 30)] {
            d.write(DEVICE_CONTROL, (at + 2) * 4, &(1u32 << (31 - bit)).to_be_bytes());
        }
        d.write(Space::MEMORY, map::SERIAL[0] + 1, &[2]);
        let (first, line, enters) = &made.processors[0].lines[0];
        assert_eq!((first.holds().0[usize::from(*line)], *enters), (true, ORDINARY));
        d.write(Space::MEMORY, map::SERIAL[0] + 1, &[0]);
        assert_eq!(get(&mut d, DEVICE_CONTROL, (0xd0 + 6) * 4), 0);
    }

    #[test]
    fn what_cannot_be_is_refused() {
        for memory in [32 << 20, 4 << 30, 192 << 20] {
            assert!(SAM460EX.made(&Wanted { memory, ..wanted() }).is_err());
        }
        // Without its program it does not begin.
        assert!(SAM460EX.made(&Wanted { held: false, ..wanted() }).is_err());
        for memory in [64 << 20, 2 << 30] {
            assert_eq!(module(memory).unwrap()[20], 4);
        }
    }
}
