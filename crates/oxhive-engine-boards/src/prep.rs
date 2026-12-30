// From: hw/ppc/prep.c
//
// Release 10.0.16 of QEMU.
//
// QEMU PPC PREP hardware System Emulator
//
// Copyright (c) 2003-2007 Jocelyn Mayer
// Copyright (c) 2017 Hervé Poussineau
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! `40p`, a small server of IBM (RS/6000 7020) of the PowerPC Reference Platform: a bridge Raven, and the slow chips of a PC.
//!
//! Not there yet: its disks (53C810), its screen, its network card and its sound. The cards see the memory from 0x80000000 on, and nothing else.
use crate::board::{self, Board, On, Processor, Thing, Value, Wanted};
use crate::mac::{self, Device, FILES, Family, family, own, processor};
use crate::small::Build;
use crate::via::{PIC_ACKNOWLEDGE, PIC_OUT, slow};
use crate::root::Moved;
use crate::{Root, generic, program};
use oxhive_engine_base::{Behind, Machine, Made, Memory, Order, Part, Refused, Size, Slot, Space};
use oxhive_engine_boot::fw_cfg::{self, Item, key};
use oxhive_engine_chips::i82374::{self, I82374};
use oxhive_engine_chips::m48t59::{self, M48t59};
use oxhive_engine_chips::pc87312::{self, Pc87312};
use oxhive_engine_chips::prep_systemio::{self, PrepSystemio};
use oxhive_engine_chips::rs6000_mc::{self, Rs6000Mc};
use oxhive_engine_chips::{dma, floppy, keyboard, parallel, pic, pit, rtc, serial};
use oxhive_engine_pci::host::RAM;
use oxhive_engine_pci::i82378::I82378;
use oxhive_engine_pci::raven::Raven;
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::sync::Arc;

pub static PREP: Board = Board {
    name: "40p",
    about: "IBM RS/6000 7020 (40p)",
    on: &[
        On { program: "ppc", cpu: "604-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "604-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    firmware: &[("ppc", "openbios-ppc"), ("ppc64", "openbios-ppc")],
    make,
    ..Board::PLAIN
};

mod map {
    pub const ACKNOWLEDGE: u64 = 0xbfff_fff0;
    pub const PARITY: u64 = 0xbfff_eff0;
    pub const ROM: (u64, u64) = (0xfff0_0000, 1 << 20);
    pub const KERNEL: u64 = 0x100_0000;
    pub const LINE: u64 = 0x17f_f000;
    pub const DISK: u64 = 0x180_0000;
    /// The memory, in the bus.
    pub const OF_CARDS: u64 = 0x8000_0000;
}
/// The inputs of the pair of controllers for what is in the first bus.
const BUS_IRQ: u16 = 15;
/// The device of the bridge to the slow chips.
const SOUTH: u8 = 11;
/// The channel of DMA of the floppy, that asks for it by its line 1.
const CHANNEL: u16 = 2;
const ASKS: u16 = 1;
/// What the firmware is told: which machine it is, and the size of the screen.
const ID: u16 = 0;
const SCREEN: [u16; 3] = [800, 600, 32];
const PORTS: &str = "/machine/raven/pci-io[0]";

/// The sum of its memory of settings: it is in two places.
const SUM: [(u8, u8); 4] = [(0x2e, 0xa9), (0x3e, 0xa9), (0x2f, 0x6a), (0x3f, 0x6a)];

fn number(n: u64) -> Value {
    Value::Number("uint32", n)
}
fn byte(n: u64) -> Value {
    Value::Number("uint8", n)
}

/// Where the pieces of a start are: the kernel, its disk and its line. All of them 0 without a kernel.
#[derive(Default)]
struct Start {
    kernel: (u32, u32),
    disk: (u32, u32),
    line: Vec<u8>,
}
fn start(w: &Wanted, b: &mut Build) -> Result<Start, Refused> {
    let Some(given) = &w.kernel else { return Ok(Start::default()) };
    let mut put = |at: u64, end: u64, bytes: Vec<u8>, what: &str| {
        if at.checked_add(bytes.len() as u64).is_none_or(|e| e > end.min(w.memory)) {
            return Err(Refused::new(format!("could not load {what}: it does not fit in its place")));
        }
        let place = (at as u32, bytes.len() as u32);
        b.made.begins.push((at, bytes.into()));
        Ok(place)
    };
    // Before its line, that is just before the disk.
    let kernel = put(map::KERNEL, map::LINE, program::whole(given.kernel.as_ref(), map::LINE - map::KERNEL)?, "kernel")?;
    let mut line = given.line.clone().into_bytes();
    if !line.is_empty() {
        line.push(0);
        put(map::LINE, map::DISK, line.clone(), "the line of the kernel")?;
    }
    let disk = match &given.disk {
        Some(d) => put(map::DISK, w.memory, program::whole(d.as_ref(), w.memory.saturating_sub(map::DISK))?, "initial ram disk")?,
        None => (0, 0),
    };
    Ok(Start { kernel, disk, line })
}

/// What an old firmware (Open Hack'Ware) finds in the memory of the clock, with its sum.
fn parameters(w: &Wanted, device: u8, s: &Start) -> [u8; 0xfe] {
    let mut all = [0; 0xfe];
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(to) = all.get_mut(at..at + bytes.len()) {
            to.copy_from_slice(bytes);
        }
    };
    put(0, b"QEMU_BIOS");
    put(0x10, &2u32.to_be_bytes());
    put(0x14, &0x2000u16.to_be_bytes());
    put(0x20, b"PREP");
    put(0x34, &[device]);
    let words = [(0x30, w.memory as u32), (0x38, s.kernel.0), (0x3c, s.kernel.1), (0x40, map::LINE as u32), (0x44, s.line.len().saturating_sub(1) as u32), (0x48, s.disk.0), (0x4c, s.disk.1)];
    for (at, n) in words {
        put(at, &n.to_be_bytes());
    }
    for (at, n) in [0x54, 0x56, 0x58].into_iter().zip(SCREEN) {
        put(at, &n.to_be_bytes());
    }
    // Each two bytes that are together, so that all but the first and the last are counted twice.
    let sum = all[..0xf9].windows(2).fold(0xffff, |sum: u16, two| {
        let new = sum ^ u16::from_be_bytes([two[0], two[1]]);
        let low = new & 15;
        let both = new >> 4 & 15 ^ low;
        sum >> 8 ^ (low << 3 | low << 8) ^ (both | both << 7 | both << 12)
    });
    all[0xfc..].copy_from_slice(&sum.to_be_bytes());
    all
}

/// The files for the firmware.
fn files(w: &Wanted, device: u8, s: &Start) -> fw_cfg::Setup {
    let mut items = fw_cfg::Setup { dma: false, width: Size::One, files: w.files.clone(), ..fw_cfg::Setup::default() };
    items.items.insert(key::UUID, Item::bytes(w.uuid));
    items.number(key::RAM_SIZE, w.memory.to_le_bytes());
    let short = [(key::NB_CPUS, 1), (key::MAX_CPUS, 1), (key::MACHINE_ID, ID), (own::WIDTH, SCREEN[0]), (own::HEIGHT, SCREEN[1]), (own::DEPTH, SCREEN[2]), (key::BOOT_MENU, w.boot.menu.into())];
    for (key, n) in short {
        items.number(key, n.to_le_bytes());
    }
    items.items.insert(key::BOOT_DEVICE, Item::Fixed(Arc::new(Device::of(w, device))));
    items.number(own::TIMEBASE, 1_000_000_000u32.to_le_bytes());
    if w.kernel.is_some() {
        let mut numbers = vec![(key::KERNEL_ADDR, s.kernel.0), (key::KERNEL_SIZE, s.kernel.1)];
        if s.disk.1 != 0 {
            numbers.extend([(key::INITRD_ADDR, s.disk.0), (key::INITRD_SIZE, s.disk.1)]);
        }
        if !s.line.is_empty() {
            numbers.extend([(key::KERNEL_CMDLINE, map::LINE as u32), (key::CMDLINE_SIZE, s.line.len() as u32)]);
            items.items.insert(key::CMDLINE_DATA, Item::bytes(s.line.clone()));
        }
        for (key, n) in numbers {
            items.number(key, n.to_le_bytes());
        }
    }
    items
}

/// What is written once in the two memories that last.
fn write_once(machine: &Machine, parameters: &[u8]) {
    let mut door = machine.door();
    for (at, value) in SUM {
        door.write(Space::PORTS, 0x70, &[at]);
        door.write(Space::PORTS, 0x71, &[value]);
    }
    door.write(Space::PORTS, 0x70, &[0]);
    for (at, value) in (0u8..).zip(parameters) {
        door.write(Space::PORTS, 0x74, &[at]);
        door.write(Space::PORTS, 0x77, &[*value]);
    }
}

/// The slow chips, joined to the pair of controllers. Gives this pair.
fn chips(b: &mut Build, w: &Wanted, root: &mut Root, raven: &Arc<Slot>) -> Result<Arc<Slot>, Refused> {
    let port = |at: u64| (Space::PORTS, at);
    let seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, SOUTH, 0) };
    let path = b.unnamed();
    let south = b.chip(&path, Made::of::<Pci<I82378>>((seat, ()))?, "i82378", &[], [])?;
    b.thing(format!("{path}/isa.0"), "ISA", Vec::new());
    root.has(seat, &south)?;

    // The two controllers are one chip here.
    let paths = [b.unnamed(), b.unnamed()];
    let elcr = |at, mask, first| vec![("elcr_addr", number(at)), ("elcr_mask", byte(mask)), ("iobase", number(if first { 0x20 } else { 0xa0 })), ("master", Value::Yes(first))];
    let pic = slow::<pic::Pic>(b, PORTS, &paths[0], "isa-i8259", (), &[port(0x20), port(0xa0), port(0x4d0)], elcr(0x4d0, 0xf8, true))?;
    let values = elcr(0x4d1, 0xde, false).into_iter().map(|(n, v)| (n.to_string(), v)).collect();
    b.made.things.push(Thing { path: paths[1].clone(), kind: "isa-i8259".into(), values, slot: None });
    b.join(raven, 0, &pic, BUS_IRQ);
    let mut all = Vec::new();
    let path = b.unnamed();
    let pit = slow::<pit::Pit>(b, PORTS, &path, "isa-pit", pit::Setup::default(), &[port(0x40), port(0x61)], vec![("iobase", number(0x40))])?;
    let path_of_sound = b.unnamed();
    b.thing(&path_of_sound, "isa-pcspk", Build::device([("iobase", number(0x61)), ("pit", Value::Link("isa-pit", path))]));
    all.push((pit, 0, 0));
    let path = b.unnamed();
    slow::<I82374>(b, PORTS, &path, "i82374", (), &i82374::PORTS.map(port), vec![("iobase", number(0x400))])?;
    let mut dmas = Vec::new();
    for (n, wide, chan, cont, page) in [(0, false, 0, 8, 0x81), (1, true, 0xc0, 0xd0, 0x89)] {
        let values = vec![("base", number(chan)), ("page-base", number(page - 1)), ("pageh-base", number(page + 0x3ff)), ("dshift", number(n))];
        let places = [chan, cont, page, page + 6, page + 0x400, page + 0x406].map(port);
        dmas.push(slow::<dma::Dma>(b, PORTS, &format!("{path}/dma[{n}]"), "i8257", dma::Setup { wide }, &places, values)?);
    }

    let path = b.unnamed();
    let setup = rs6000_mc::Setup { memory: w.memory, space: RAM };
    slow::<Rs6000Mc>(b, PORTS, &path, "rs6000-mc", setup, &rs6000_mc::PORTS.map(port), vec![("ram-size", number(w.memory)), ("auto-configure", Value::Yes(true))])?;
    let path = b.unnamed();
    let clock = rtc::Setup { base_year: 1900, ..w.clock.clone().unwrap_or_default() };
    let values = vec![("iobase", number(0x70)), ("irq", byte(8)), ("base_year", Value::Number("int32", 1900))];
    let lasts = m48t59::Setup { follows: clock.follows, start: clock.start, offset: clock.offset, ..m48t59::Setup::default() };
    all.push((slow::<rtc::Rtc>(b, PORTS, &path, "mc146818rtc", clock, &[port(0x70)], values)?, 0, 8));
    let path = b.unnamed();
    let values = vec![("base-year", Value::Number("int32", 0)), ("iobase", number(0x74)), ("irq", byte(8))];
    all.push((slow::<M48t59>(b, PORTS, &path, "isa-m48t59", lasts, &[port(0x74)], values)?, 0, 8));

    // The number of its sound.
    b.unnamed();
    let sio = b.unnamed();
    slow::<Pc87312>(b, PORTS, &sio, "pc87312", pc87312::Setup { config: 12 }, &[port(0x398)], vec![("iobase", Value::Number("uint16", 0x398)), ("config", byte(12))])?;
    all.push((slow::<parallel::Parallel>(b, PORTS, &format!("{sio}/parallel0"), "isa-parallel", (), &[port(0x378)], vec![("index", number(0)), ("iobase", number(0x378)), ("irq", number(5))])?, 0, 5));
    for (n, at, irq) in [(0, 0x3f8, 4), (1, 0x2f8, 3)] {
        let wanted = n < w.serials.unwrap_or(1);
        let name = format!("{sio}/{}serial{n}", if wanted { "" } else { "discarding-" });
        let slot = slow::<serial::Serial>(b, PORTS, &name, "isa-serial", serial::Setup::default(), &[port(at)], vec![("index", number(n as u64)), ("iobase", number(at)), ("irq", number(irq.into()))])?;
        if wanted {
            b.made.serials.push(slot.clone());
        }
        all.push((slot, 0, irq));
    }
    let disks = slow::<floppy::Floppy>(b, PORTS, &format!("{sio}/isa-fdc"), "isa-fdc", floppy::Setup::default(), &[port(0x3f1), port(0x3f7)], vec![("iobase", number(0x3f0)), ("irq", number(6)), ("dma", number(CHANNEL.into()))])?;
    b.join(&disks, ASKS, &dmas[0], CHANNEL);
    b.join(&dmas[0], CHANNEL, &disks, 0);
    all.push((disks, 0, 6));
    let keys = slow::<keyboard::Keyboard>(b, PORTS, &format!("{sio}/i8042"), "i8042", keyboard::Setup::default(), &[port(0x60), port(0x64)], vec![("kbd-irq", number(1)), ("mouse-irq", number(12))])?;
    all.extend([(keys.clone(), 0, 1), (keys, 1, 12)]);
    // The number of the drive of the floppy.
    b.unnamed();
    for (from, line, to) in all {
        b.join(&from, line, &pic, to);
    }
    Ok(pic)
}

fn make(w: &Wanted) -> Result<board::Made, Refused> {
    let model = w.cpu.clone().unwrap_or_else(|| "604".into());
    if family(&model) != Some(Family::Classic) {
        return Err(Refused::new("only 6xx bus is supported on this machine"));
    }
    if w.flashes.iter().any(Option::is_some) {
        return Err(Refused::new("this machine has no flash"));
    }
    let mut b = Build::with_ports(Vec::new(), w.held, 0)?;
    let machine = b.made.machine.clone();
    let kind = format!("{}-{}-cpu", model.split(',').next().unwrap_or_default(), if w.program == "ppc" { "powerpc" } else { "powerpc64" });
    let path = b.unnamed();
    b.thing(&path, kind, Build::device([]));
    for n in 0..8 {
        b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
    }
    b.made.processors.push(Processor { path, model, options: Vec::new(), lines: Vec::new() });

    let host = "/machine/raven";
    b.thing(host, "raven-pcihost", Build::device([("elf-machine", number(20)), ("bios-name", Value::Text("str", "openbios-ppc".into())), ("is-legacy-prep", Value::Yes(false))]));
    b.thing(format!("{host}/pci.0"), "PCI", Vec::new());
    for (name, at, size, rank) in [("pci-io", 0x8000_0000, 0x3f80_0000, 0), ("pci-io-non-contiguous", 0x8000_0000, 0x80_0000, 1), ("pciio", 0x8080_0000, 0x40_0000, 0), ("pci-memory", 0xc000_0000, 0x3f00_0000, 0), ("pci-intack", map::ACKNOWLEDGE, 1, 0)] {
        b.region(host, name, at, size, rank);
    }
    let path = b.unnamed();
    b.thing(path, "or-irq", Build::device([("num-lines", Value::Number("uint16", 4))]));
    let seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 0, 0) };
    let path = b.unnamed();
    let raven = b.chip(&path, Made::of::<Pci<Raven>>((seat, ()))?, "raven", &[], [])?;
    let bus = Arc::new(Moved { at: map::OF_CARDS, len: w.memory });
    let mut root = Root::new(&machine, &raven, Link::Pci)?.having(seat, &raven).seeing(move || Behind::new(bus.clone(), 0, 0));
    let pic = chips(&mut b, w, &mut root, &raven)?;
    machine.set_memory_of(RAM, Memory::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }])?);
    b.interrupt(&pic, PIC_OUT, 0, processor::INTERRUPT);
    machine.rank(&pic, PIC_ACKNOWLEDGE, 1);
    machine.place(&pic, PIC_ACKNOWLEDGE, Some((Space::MEMORY, map::ACKNOWLEDGE)));

    let path = b.unnamed();
    let values = vec![("ibm-planar-id", byte(0xfc)), ("equipment", byte(0xc0))];
    let ports = slow::<PrepSystemio>(&mut b, PORTS, &path, "prep-systemio", prep_systemio::Setup { planar: 0xfc, equipment: 0xc0 }, &prep_systemio::PORTS.map(|at| (Space::PORTS, at)), values)?;
    machine.place(&ports, prep_systemio::PARITY, Some((Space::MEMORY, map::PARITY)));
    b.region(&path, "ppc-parity", map::PARITY, 4, 0);
    b.interrupt(&ports, 1, 0, processor::RESET);

    let start = start(w, &mut b)?;
    let device = if w.kernel.is_some() { b'm' } else { w.boot.order.as_ref().and_then(|o| o.bytes().next()).unwrap_or(b'c') };
    generic::files_by_letters(&mut b, FILES, files(w, device, &start))?;
    let pieces = mac::firmware(w, map::ROM.0, map::ROM.1)?;
    b.rom(map::ROM.0, map::ROM.1, &pieces.iter().map(|(at, bytes)| (*at, &bytes[..])).collect::<Vec<_>>())?;
    b.region(&path_of(&raven, &b), "bios", map::ROM.0, map::ROM.1, 0);
    b.made.buses = Some(Box::new(root));
    let mut once = Some(parameters(w, device, &start));
    b.made.again = Some(Box::new(move |machine| {
        if let Some(parameters) = once.take() {
            write_once(machine, &parameters);
        }
        Ok(Vec::new())
    }));
    Ok(b.made)
}
/// Where it is in the tree.
fn path_of(slot: &Arc<Slot>, b: &Build) -> String {
    let its = |t: &&Thing| t.slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, slot));
    b.made.things.iter().find(its).map(|t| t.path.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Door, Options, Reset};
    use oxhive_engine_boot::given::{Kernel, Shared};
    use oxhive_engine_pci::sample;

    fn wanted() -> Wanted {
        Wanted { program: "ppc", held: true, ..Wanted::default() }
    }
    fn made(w: &Wanted) -> board::Made {
        let mut made = PREP.made(w).unwrap();
        made.buses.as_mut().unwrap().add("card", &sample::KIND, Options::default()).unwrap();
        for _ in 0..2 {
            made.machine.reset_all(Reset::On);
            made.again.as_mut().unwrap()(&made.machine).unwrap();
        }
        made
    }
    fn get<const N: usize>(d: &mut Door, at: u64) -> [u8; N] {
        let mut b = [0; N];
        d.read(Space::MEMORY, at, &mut b);
        b
    }

    #[test]
    fn its_cards_see_the_memory_from_another_address() {
        let mut m = PREP.made(&wanted()).unwrap();
        let card = m.buses.as_mut().unwrap().add("card", &sample::KIND, Options::default()).unwrap();
        m.machine.reset_all(Reset::On);
        let got = Arc::new(std::sync::Mutex::new(Memory::default()));
        let to = got.clone();
        m.machine.watch_memory_of(&card, Arc::new(move |m| *to.lock().unwrap() = m.clone()));
        let (seen, all) = (got.lock().unwrap().clone(), m.machine.memory());
        all.store_u8(0x1234, 9).unwrap();
        assert_eq!((seen.load_u8(0x8000_1234), seen.load_u8(0x1234).is_err(), seen.load_u8(0x7fff_ffff).is_err()), (Ok(9), true, true));
        let len = wanted().memory.max(1);
        assert!(seen.load_u8(0x8000_0000 + len).is_err() && seen.load_u8(u64::MAX).is_err());
    }

    #[test]
    fn it_answers_as_the_original() {
        crate::said::says(&PREP, &wanted(), include_str!("said/40p.txt"));
    }

    #[test]
    fn what_the_firmware_finds() {
        let made = made(&wanted());
        let mut d = made.machine.door();
        let mut item = |key: u16, len: usize| {
            d.write(Space::MEMORY, FILES, &key.to_be_bytes());
            (0..len).map(|_| get::<1>(&mut d, FILES + 2)[0]).collect::<Vec<_>>()
        };
        assert_eq!((item(key::RAM_SIZE, 4), item(own::TIMEBASE, 4), item(key::BOOT_DEVICE, 2)), (vec![0, 0, 0, 8], vec![0, 0xca, 0x9a, 0x3b], vec![b'c', 0]));
        // The memory of the clock, by its ports.
        let mut kept = |at: u16| {
            for (n, b) in (0..).zip(at.to_le_bytes()) {
                d.write(Space::MEMORY, 0x8000_0074 + n, &[b]);
            }
            get::<1>(&mut d, 0x8000_0077)[0]
        };
        assert_eq!([0, 1, 9, 0x20, 0x30, 0x34, 0x54, 0x55, 0xfc, 0xfd].map(&mut kept), [b'Q', b'E', 0, b'P', 8, b'c', 3, 0x20, 0x95, 6]);
        d.write(Space::MEMORY, 0x8000_0070, &[0x2e]);
        assert_eq!(get::<1>(&mut d, 0x8000_0071), [0xa9]);
    }

    #[test]
    fn a_kernel_goes_where_the_firmware_looks() {
        let given = |bytes: Vec<u8>| -> Shared { Arc::new(bytes) };
        let kernel = Kernel { kernel: given(vec![1, 2, 3]), disk: Some(given(vec![4; 5])), line: "quiet".into(), tree: None, shim: None };
        let made = made(&Wanted { kernel: Some(kernel), ..wanted() });
        assert_eq!(made.begins.iter().map(|(at, b)| (*at, b.len())).collect::<Vec<_>>(), [(map::KERNEL, 3), (map::LINE, 6), (map::DISK, 5)]);
        let mut d = made.machine.door();
        let mut item = |key: u16| {
            d.write(Space::MEMORY, FILES, &key.to_be_bytes());
            u32::from_le_bytes([(); 4].map(|()| get::<1>(&mut d, FILES + 2)[0]))
        };
        assert_eq!([key::KERNEL_ADDR, key::KERNEL_SIZE, key::INITRD_ADDR, key::INITRD_SIZE, key::KERNEL_CMDLINE, key::CMDLINE_SIZE].map(&mut item), [0x100_0000, 3, 0x180_0000, 5, 0x17f_f000, 6]);
        // One that would go over its line, or over the end of the memory.
        let huge = |memory: u64, size: usize| Wanted { memory, kernel: Some(Kernel { kernel: given(vec![1; size]), disk: None, line: String::new(), tree: None, shim: None }), ..wanted() };
        assert!(PREP.made(&huge(128 << 20, 9 << 20)).is_err());
        assert!(PREP.made(&huge(16 << 20, 1)).is_err());
    }

    #[test]
    fn the_interrupts_and_the_cards() {
        let made = made(&wanted());
        let mut d = made.machine.door();
        // The first place that is free is 1.
        assert_eq!(get::<4>(&mut d, 0x8080_1000), [0xf4, 0x1a, 0xff, 0x10]);
        // The two controllers begin, with the interrupts of the bus open.
        for (at, bytes) in [(0x20, [0x11]), (0xa0, [0x11])] {
            d.write(Space::MEMORY, 0x8000_0000 + at, &bytes);
        }
        for (at, value) in [(0x21, 0), (0x21, 4), (0x21, 1), (0xa1, 8), (0xa1, 2), (0xa1, 1), (0x21, 0), (0xa1, 0)] {
            d.write(Space::MEMORY, 0x8000_0000 + at, &[value]);
        }
        let raven = made.things.iter().find(|t| t.kind == "raven").and_then(|t| t.slot.clone()).unwrap();
        made.machine.set_line(&raven, 4, true);
        let (from, line, enters) = &made.processors[0].lines[0];
        assert_eq!((from.holds().0[usize::from(*line)], *enters), (true, processor::INTERRUPT));
        assert_eq!(get::<1>(&mut d, map::ACKNOWLEDGE), [15]);
        d.write(Space::MEMORY, 0x8000_0092, &[1]);
        let (from, line, enters) = &made.processors[0].lines[1];
        assert_eq!((from.holds().0[usize::from(*line)], *enters), (true, processor::RESET));
    }

    #[test]
    fn what_cannot_be_is_refused() {
        for w in [Wanted { memory: 100 << 20, ..wanted() }, Wanted { cpu: Some("970".into()), ..wanted() }, Wanted { held: false, ..wanted() }] {
            assert!(PREP.made(&w).is_err());
        }
    }
}
