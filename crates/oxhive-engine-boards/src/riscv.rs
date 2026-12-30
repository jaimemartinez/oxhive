// Spec: docs/engine-specs/riscv-virt.md
// Public: RISC-V Platform-Level Interrupt Controller 1.0; RISC-V ACLINT 1.0; The RISC-V Advanced Interrupt Architecture 1.0
//! `virt` of RISC-V, of 32 and 64 bits: a machine that is of nobody, with devices that a guest finds in a tree that it is given.
use crate::board::{self, Board, Contents, On, Processor, Value, Wanted};
use crate::places::Places;
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Made, Memory, Opt, Options, Order, Part, Refused, Slot, Space};
use oxhive_engine_boot::flash::{Chips, Flash, Seen, Setup as FlashSetup};
use oxhive_engine_boot::fw_cfg::{self, FwCfg, key};
use oxhive_engine_chips::aclint_mtimer::{Mtimer, MtimerSetup};
use oxhive_engine_chips::aclint_swi::{Swi, SwiSetup};
use oxhive_engine_chips::aplic::{Aplic, AplicSetup};
use oxhive_engine_chips::imsic::{Imsic, ImsicSetup};
use oxhive_engine_chips::msi_ways::{Ways, WaysSetup};
use oxhive_engine_chips::plic::{Mode, Plic, PlicSetup};
use oxhive_engine_chips::serial_mm::{SerialMm, Setup as SerialSetup};
use oxhive_engine_chips::{goldfish_rtc, serial, sifive_test, virtio_place};
use oxhive_engine_pci::gpex::{Gpex, Piece, Setup as BridgeSetup};
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::sync::Arc;

pub static VIRT: Board = Board {
    name: "virt",
    about: "RISC-V VirtIO board",
    on: &[On { program: "riscv64", cpu: "rv64-riscv-cpu", order: Order::Little, usual: false }, On { program: "riscv32", cpu: "rv32-riscv-cpu", order: Order::Little, usual: false }],
    cpus: 512,
    ram: Some("riscv_virt_board.ram"),
    options: &[
        Opt { name: "aclint", kind: "yes", about: "software interrupts of supervisor, and the timer apart from those of machine" },
        Opt { name: "aia", kind: "text", about: "the interrupt controller: none (a PLIC), aplic or aplic-imsic" },
        Opt { name: "aia-guests", kind: "number", about: "with aplic-imsic, how many guests of its own each processor can give interrupts to: 0 to 7" },
    ],
    make: virt,
    ..Board::PLAIN
};

/// Where each thing is, and how long.
mod map {
    pub const START: (u64, u64) = (0x1000, 0xf000);
    pub const TEST: u64 = 0x10_0000;
    pub const CLOCK: u64 = 0x10_1000;
    pub const TIMER: (u64, u64) = (0x200_0000, 0x1_0000);
    /// The part of `TIMER` where the timer is, if there are software interrupts before it; and how long one is by itself.
    pub const TIMER_AFTER: u64 = 0x4000;
    pub const TIMER_ALONE: u64 = 0x8000;
    pub const SOFTWARE: (u64, u64) = (0x2f0_0000, 0x4000);
    pub const PORTS: (u64, u64) = (0x300_0000, 0x1_0000);
    pub const PLIC: (u64, u64) = (0xc00_0000, 0x60_0000);
    pub const APLIC: [u64; 2] = [0xc00_0000, 0xd00_0000];
    pub const APLIC_LEN: u64 = 0x8000;
    pub const SERIAL: u64 = 0x1000_0000;
    pub const VIRTIO: (u64, u64) = (0x1000_1000, 0x1000);
    pub const FW_CFG: u64 = 0x1010_0000;
    pub const FLASH: (u64, u64) = (0x2000_0000, 0x200_0000);
    /// Of machine and of supervisor, and how far one group of processors is from the next one.
    pub const MESSAGES: [u64; 2] = [0x2400_0000, 0x2800_0000];
    pub const MESSAGES_STEP: u64 = 0x100_0000;
    pub const CONFIG: (u64, u64) = (0x3000_0000, 0x1000_0000);
    pub const PCI: (u64, u64) = (0x4000_0000, 0x4000_0000);
    pub const MEMORY: u64 = 0x8000_0000;
}
/// The inputs of the interrupt controller.
mod irq {
    pub const VIRTIO: u16 = 1;
    pub const SERIAL: u16 = 10;
    pub const CLOCK: u16 = 11;
    pub const PCI: u16 = 32;
    /// With number 0, that is of nobody.
    pub const ALL: u16 = 96;
}
/// The interrupts of a processor, by their bits in `mip`; a guest of its own has from 64 on, by its number, as in `hgeip`.
pub mod enters {
    pub const SOFTWARE: [u16; 2] = [3, 1];
    pub const TIMER: u16 = 7;
    pub const OUTSIDE: [u16; 2] = [11, 9];
    pub const GUEST: u16 = 64;
}
/// Where a processor finds the files of its messages in `Space(4)`: `hart << HART`, and those of supervisor `SUPERVISOR` after those of machine.
pub mod registers {
    use oxhive_engine_base::Space;
    pub const SPACE: Space = Space(4);
    pub const HART: u32 = 21;
    pub const SUPERVISOR: u64 = 1 << 20;
}

const VIRTIO_PLACES: u16 = 8;
const PRIORITY_BITS: u32 = 3;
const NUMBERS: u16 = 255;
const MOST_GUESTS: u16 = 7;
const FLASHES: [Space; 2] = [Space(6), Space(7)];
const SECTOR: u32 = 256 << 10;
/// Of 32 bits, the memory that it can have: the rest of its 34 bits of address has other things.
const MOST_OF_32: u64 = 10 << 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Aia {
    None,
    Wired,
    Messages,
}

/// What its options say.
struct How {
    aclint: bool,
    aia: Aia,
    guests: u16,
}

impl How {
    fn read(o: &Options) -> Result<How, Refused> {
        let aia = match o.text("aia") {
            None | Some("none") => Aia::None,
            Some("aplic") => Aia::Wired,
            Some("aplic-imsic") => Aia::Messages,
            Some(_) => return Err(Refused::new("Invalid AIA interrupt controller type\nValid values are none, aplic, and aplic-imsic.")),
        };
        let guests = o.number("aia-guests")?.unwrap_or(0);
        let guests = u16::try_from(guests).ok().filter(|n| *n <= MOST_GUESTS).ok_or_else(|| Refused::new(format!("Invalid number of AIA IMSIC guests\nValid values be between 0 and {MOST_GUESTS}.")))?;
        Ok(How { aclint: o.yes("aclint")?.unwrap_or(false), aia, guests })
    }
}

/// Processors that are together: each group has its own controller of interrupts and its timers.
#[derive(Clone, Copy)]
struct Group {
    first: u32,
    harts: u16,
}

fn virt(w: &Wanted) -> Result<board::Made, Refused> {
    let how = How::read(&w.options)?;
    let wide = w.program != "riscv32";
    let mut memory = w.memory;
    if !wide && memory > MOST_OF_32 {
        memory = MOST_OF_32;
        eprintln!("the memory of a machine of 32 bits is 10 GiB at most: it has that");
    }
    let mut b = Build::new(vec![Part { start: map::MEMORY, len: memory, file: None, read_only: false }], w.held)?;
    let groups = [Group { first: 0, harts: w.cpus.try_into().map_err(|_| Refused::new("there are too many processors"))? }];

    processors(&mut b, w, wide, &groups);
    let mut ways = Vec::new();
    let mut inputs = Vec::new();
    for (n, group) in (0..).zip(&groups) {
        timers(&mut b, &how, n, group)?;
        inputs.push(match how.aia {
            Aia::None => plic(&mut b, n, group)?,
            Aia::Wired | Aia::Messages => {
                if how.aia == Aia::Messages {
                    messages(&mut b, &how, n, group, &mut ways)?;
                }
                aplic(&mut b, how.aia == Aia::Messages, n, group)?
            }
        });
    }
    // Each interrupt that is a message goes to whoever listens where it is written.
    let made = Made::of::<Ways>(WaysSetup(ways.iter().map(|(at, len, _)| (*at, *len)).collect()))?;
    let machine = b.made.machine.clone();
    let all = machine.add("msi-ways", made)?;
    machine.signals_to(&all, 0);
    for (line, (_, _, slot)) in (0..).zip(&ways) {
        let messages = line_in(slot, "messages")?;
        machine.join(&all, line, slot, messages);
    }
    // With two groups VirtIO and PCI go to the second one, and with three PCI goes to the third one.
    let input = |n: usize| inputs.get(n).or(inputs.last()).ok_or_else(|| Refused::new("there is no processor"));
    let (slow, virtio, pci) = (input(0)?.clone(), input(1)?.clone(), input(2)?.clone());

    b.rom(map::START.0, map::START.1, &[])?;
    let path = b.next();
    b.plain(&path, &sifive_test::KIND, &[Some(map::TEST)], [])?;
    let mut places = Places::new(&b.made.machine);
    for (line, n) in (irq::VIRTIO..).zip(0..VIRTIO_PLACES) {
        let at = map::VIRTIO.0 + map::VIRTIO.1 * u64::from(n);
        let path = b.next();
        let slot = b.plain(&path, &virtio_place::KIND, &[Some(at)], [("force-legacy", Value::Yes(true)), ("format_transport_address", Value::Yes(true))])?;
        b.join(&slot, 0, &virtio, line);
        places.place(at, &virtio, line);
    }
    let root = bridge(&mut b, &pci, memory, wide)?;
    b.made.buses = Some(Box::new(places.beside(root)));

    let path = b.next();
    let port = serial::Setup { baudbase: 3_686_400 / 16, ..serial::Setup::default() };
    let made = Made::of::<SerialMm>(SerialSetup { regshift: 0, order: Order::Little, port })?;
    let slot = b.chip(&path, made, "serial-mm", &[Some(map::SERIAL)], [("regshift", Value::Number("uint8", 0)), ("endianness", Value::Number("uint8", 2))])?;
    b.join(&slot, 0, &slow, irq::SERIAL);
    b.made.serials.push(slot);
    let path = b.next();
    let slot = b.plain(&path, &goldfish_rtc::KIND, &[Some(map::CLOCK)], [])?;
    b.join(&slot, 0, &slow, irq::CLOCK);

    for (n, space) in FLASHES.into_iter().enumerate() {
        flash(&mut b, n, space, w.flashes.get(n).and_then(Option::as_ref))?;
    }
    let mut items = fw_cfg::Setup { in_memory: true, files: w.files.clone(), ..fw_cfg::Setup::default() };
    let cpus = w.cpus as u16;
    items.number(key::NB_CPUS, cpus.to_le_bytes());
    items.number(key::MAX_CPUS, cpus.to_le_bytes());
    items.number(key::RAM_SIZE, memory.to_le_bytes());
    let made = Made::of::<FwCfg>(items)?;
    b.chip("/machine/fw_cfg", made, "fw_cfg_mem", &[Some(map::FW_CFG), Some(map::FW_CFG + 16), Some(map::FW_CFG + 8)], [("dma_enabled", Value::Yes(true)), ("data_width", Value::Number("uint32", 8))])?;
    Ok(b.made)
}

fn processors(b: &mut Build, w: &Wanted, wide: bool, groups: &[Group]) {
    let usual = if wide { "rv64" } else { "rv32" };
    let model = w.cpu.as_deref().unwrap_or(usual);
    let kind = format!("{}-riscv-cpu", model.split(',').next().unwrap_or(usual));
    for (n, g) in groups.iter().enumerate() {
        let soc = format!("/machine/soc{n}");
        let values = [("num-harts", Value::Number("uint32", g.harts.into())), ("hartid-base", Value::Number("uint32", g.first.into())), ("cpu-type", Value::Text("str", kind.clone())), ("resetvec", Value::Number("uint64", map::START.0))];
        b.thing(&soc, "riscv.hart_array", Build::device(values));
        for h in 0..g.harts {
            let path = format!("{soc}/harts[{h}]");
            b.thing(&path, &kind, Build::device([("start-powered-off", Value::Yes(false))]));
            let hart = u64::from(g.first) + u64::from(h);
            b.made.processors.push(Processor { path, model: model.into(), options: vec![("mhartid", hart), ("resetvec", map::START.0)], lines: Vec::new() });
        }
    }
}

/// Its lines, one for each processor of the group from `line` on, go to that interrupt of each one.
fn to_each(b: &mut Build, from: &Arc<Slot>, line: u16, group: &Group, enters: u16) {
    for h in 0..group.harts {
        b.interrupt(from, line + h, group.first as usize + usize::from(h), enters);
    }
}

fn timers(b: &mut Build, how: &How, n: u64, g: &Group) -> Result<(), Refused> {
    let alone = how.aclint && how.aia == Aia::Messages;
    let software = |b: &mut Build, at: u64, supervisor: bool| {
        let path = b.next();
        let made = Made::of::<Swi>(SwiSetup { first: g.first, harts: g.harts, supervisor })?;
        let values = [("hartid-base", Value::Number("uint32", g.first.into())), ("num-harts", Value::Number("uint32", g.harts.into())), ("sswi", Value::Number("uint32", supervisor.into()))];
        let slot = b.chip(&path, made, "riscv.aclint.swi", &[Some(at)], values)?;
        to_each(b, &slot, 0, g, enters::SOFTWARE[usize::from(supervisor)]);
        Ok::<_, Refused>(())
    };
    let at = if alone {
        map::TIMER.0 + n * map::TIMER_ALONE
    } else {
        let at = map::TIMER.0 + n * map::TIMER.1;
        software(b, at, false)?;
        at + map::TIMER_AFTER
    };
    let path = b.next();
    let setup = MtimerSetup { first: g.first, harts: g.harts, ..MtimerSetup::CLINT };
    let number = |n: u32| Value::Number("uint32", n.into());
    let values = [
        ("hartid-base", number(g.first)),
        ("num-harts", number(g.harts.into())),
        ("timecmp-base", number(setup.values)),
        ("time-base", number(setup.count)),
        ("aperture-size", number(setup.size)),
        ("timebase-freq", number(setup.frequency)),
    ];
    let slot = b.chip(&path, Made::of::<Mtimer>(setup)?, "riscv.aclint.mtimer", &[Some(at)], values)?;
    to_each(b, &slot, 0, g, enters::TIMER);
    if how.aclint && !alone {
        software(b, map::SOFTWARE.0 + n * map::SOFTWARE.1, true)?;
    }
    Ok(())
}

fn plic(b: &mut Build, n: u64, g: &Group) -> Result<Arc<Slot>, Refused> {
    let contexts = (0..g.harts).flat_map(|h| [(h, Mode::Machine), (h, Mode::Supervisor)]).collect();
    let setup = PlicSetup {
        first: g.first,
        harts: g.harts,
        contexts,
        sources: irq::ALL,
        priorities: (1 << PRIORITY_BITS) - 1,
        priority_at: 0,
        pending_at: 0x1000,
        enable_at: 0x2000,
        enable_step: 0x80,
        context_at: 0x20_0000,
        context_step: 0x1000,
        size: map::PLIC.1 as u32,
    };
    let number = |n: u32| Value::Number("uint32", n.into());
    let modes = vec!["MS"; g.harts.into()].join(",");
    let values = [
        ("hart-config", Value::Text("str", modes)),
        ("hartid-base", number(g.first)),
        ("num-sources", number(setup.sources.into())),
        ("num-priorities", number(setup.priorities)),
        ("priority-base", number(setup.priority_at)),
        ("pending-base", number(setup.pending_at)),
        ("enable-base", number(setup.enable_at)),
        ("enable-stride", number(setup.enable_step)),
        ("context-base", number(setup.context_at)),
        ("context-stride", number(setup.context_step)),
        ("aperture-size", number(setup.size)),
    ];
    let path = b.next();
    let slot = b.chip(&path, Made::of::<Plic>(setup)?, "riscv.sifive.plic", &[Some(map::PLIC.0 + n * map::PLIC.1)], values)?;
    to_each(b, &slot, 0, g, enters::OUTSIDE[0]);
    to_each(b, &slot, g.harts, g, enters::OUTSIDE[1]);
    Ok(slot)
}

/// How far the files of supervisor of a processor are from those of the next one: its own and one for each guest, up to a power of 2.
fn files_len(guests: u16) -> u64 {
    0x1000 * u64::from((guests + 1).next_power_of_two())
}

/// The files where each processor of the group keeps its messages. `ways` gets where they are.
fn messages(b: &mut Build, how: &How, n: u64, g: &Group, ways: &mut Vec<(u64, u64, Arc<Slot>)>) -> Result<(), Refused> {
    for (level, pages) in [1, how.guests + 1].into_iter().enumerate() {
        let len = if level == 0 { 0x1000 } else { files_len(how.guests) };
        for h in 0..g.harts {
            let hart = g.first + u32::from(h);
            let setup = ImsicSetup { hart, machine: level == 0, pages, numbers: NUMBERS };
            let at = map::MESSAGES[level] + n * map::MESSAGES_STEP + u64::from(h) * len;
            let values = [("hartid", Value::Number("uint32", hart.into())), ("mmode", Value::Yes(level == 0)), ("num-pages", Value::Number("uint32", pages.into())), ("num-irqs", Value::Number("uint32", (NUMBERS + 1).into()))];
            let path = b.next();
            let slot = b.chip(&path, Made::of::<Imsic>(setup)?, "riscv.imsic", &[Some(at)], values)?;
            let own = (u64::from(hart) << registers::HART) + level as u64 * registers::SUPERVISOR;
            b.made.machine.place(&slot, 1, Some((registers::SPACE, own)));
            let processor = hart as usize;
            b.interrupt(&slot, 0, processor, enters::OUTSIDE[level]);
            (1..pages).for_each(|guest| b.interrupt(&slot, guest, processor, enters::GUEST + guest));
            ways.push((at, 0x1000 * u64::from(pages), slot));
        }
    }
    Ok(())
}

/// The controller of machine and the one of supervisor, that has from it what it gives away. Gives the first one: all come to it.
fn aplic(b: &mut Build, messages: bool, n: u64, g: &Group) -> Result<Arc<Slot>, Refused> {
    let mut both = Vec::new();
    for (level, base) in map::APLIC.into_iter().enumerate() {
        let machine = level == 0;
        let setup = AplicSetup { first: g.first, harts: g.harts, sources: irq::ALL, priorities: (1 << PRIORITY_BITS) - 1, messages, machine, children: machine.into(), size: map::APLIC_LEN as u32 };
        let number = |n: u32| Value::Number("uint32", n.into());
        let values = [
            ("hartid-base", number(g.first)),
            ("num-harts", number(g.harts.into())),
            ("iprio-mask", number(setup.priorities.into())),
            ("num-irqs", number(setup.sources.into())),
            ("msimode", Value::Yes(messages)),
            ("mmode", Value::Yes(machine)),
            ("aperture-size", number(setup.size)),
        ];
        let path = b.next();
        let slot = b.chip(&path, Made::of::<Aplic>(setup)?, "riscv.aplic", &[Some(base + n * map::APLIC_LEN)], values)?;
        if !messages {
            to_each(b, &slot, 0, g, enters::OUTSIDE[level]);
        }
        both.push((slot, setup));
    }
    let [(above, top), (below, low)] = &both[..] else { return Err(Refused::new("it has two controllers")) };
    let machine = &b.made.machine;
    (1..irq::ALL).for_each(|source| machine.join(above, top.given(0, source), below, source));
    machine.join(above, top.addresses(0), below, low.told());
    Ok(above.clone())
}

fn line_in(slot: &Slot, name: &str) -> Result<u16, Refused> {
    crate::pc::line(&slot.shape().lines_in, name)
}

/// The memory of the devices over the one of the machine: where it begins, and how long it is.
fn high(memory: u64, wide: bool) -> Piece {
    let (at, len) = if wide {
        let len: u64 = 16 << 30;
        ((map::MEMORY + memory).next_multiple_of(len), len)
    } else {
        (0x3_0000_0000, 4 << 30)
    };
    Piece { at, len, shows: at }
}

fn bridge(b: &mut Build, to: &Arc<Slot>, memory: u64, wide: bool) -> Result<Root, Refused> {
    let path = b.next();
    b.thing(&path, "gpex-pcihost", Build::device([]));
    let setup = BridgeSetup {
        config: Some(map::CONFIG),
        memory: vec![Piece { at: map::PCI.0, len: map::PCI.1, shows: map::PCI.0 }, high(memory, wide)],
        ports: Some(Piece { at: map::PORTS.0, len: map::PORTS.1, shows: 0 }),
    };
    let seat = Seat { link: Link::Root, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };
    let slot = b.chip(&format!("{path}/gpex_root"), Made::of::<Pci<Gpex>>((seat, setup))?, "gpex-root", &[], [])?;
    for n in 0..4 {
        b.join(&slot, n, to, irq::PCI + n);
    }
    Ok(Root::new(&b.made.machine, &slot, Link::Root)?.with_zero().having(seat, &slot))
}

/// Two chips of 16 bits, one beside the other. Without a drive it has zeros, and what is written lasts as long as the machine.
fn flash(b: &mut Build, n: usize, space: Space, given: Option<&Contents>) -> Result<(), Refused> {
    let (at, len) = (map::FLASH.0 + n as u64 * map::FLASH.1, map::FLASH.1);
    let contents = match given {
        Some(c) if c.len != len => return Err(Refused::new(format!("device 'cfi.pflash01' requires {len} bytes, pflash{n} block backend provides {} bytes", c.len))),
        Some(c) => c.memory.clone(),
        None => Memory::new(vec![Part { start: 0, len, file: None, read_only: false }])?,
    };
    b.made.machine.set_memory_of(space, contents.clone());
    let setup = FlashSetup {
        contents,
        space,
        len: len as u32,
        writable: given.is_none_or(|c| c.writable),
        chips: Chips::Two { block: SECTOR },
        orders: Some(Seen { space: Space::MEMORY, at, rank: 0 }),
        reads: None,
    };
    let number = |kind, n: u64| Value::Number(kind, n);
    let values = [
        ("num-blocks", number("uint32", len / u64::from(SECTOR))),
        ("sector-length", number("uint64", SECTOR.into())),
        ("width", number("uint8", 4)),
        ("device-width", number("uint8", 2)),
        ("big-endian", Value::Yes(false)),
        ("id0", number("uint16", 0x89)),
        ("id1", number("uint16", 0x18)),
        ("id2", number("uint16", 0)),
        ("id3", number("uint16", 0)),
        ("name", Value::Text("str", format!("virt.flash{n}"))),
    ];
    let slot = b.chip(&format!("/machine/virt.flash{n}"), Made::of::<Flash>(setup)?, "cfi.pflash01", &[], values)?;
    b.region(&format!("/machine/virt.flash{n}"), &format!("virt.flash{n}"), at, len, 0);
    if given.is_some() {
        b.made.flashes.push(slot);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
