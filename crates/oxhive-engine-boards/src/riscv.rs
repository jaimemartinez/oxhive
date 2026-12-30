// Spec: docs/engine-specs/riscv-virt.md
// Public: RISC-V Platform-Level Interrupt Controller 1.0; RISC-V ACLINT 1.0; The RISC-V Advanced Interrupt Architecture 1.0
//! `virt` of RISC-V, of 32 and 64 bits: a machine that is of nobody, with devices that a guest finds in a tree that it is given.
use crate::board::{self, Board, On, Processor, Smbios, Value, Wanted};
use crate::generic::{self, FlashPlace, Platform, asked};
use crate::places::Places;
use crate::program;
use crate::small::Build;
use oxhive_engine_base::{Made, Opt, Options, Order, Part, Refused, Slot, Space};
use oxhive_engine_boot::fw_cfg::{self, Item, key};
use oxhive_engine_chips::aclint_mtimer::{Mtimer, MtimerSetup};
use oxhive_engine_chips::aclint_swi::{Swi, SwiSetup};
use oxhive_engine_chips::aplic::{Aplic, AplicSetup};
use oxhive_engine_chips::imsic::{Imsic, ImsicSetup};
use oxhive_engine_chips::msi_ways::{Ways, WaysSetup};
use oxhive_engine_chips::plic::{Mode, Plic, PlicSetup};
use oxhive_engine_chips::serial_mm::{SerialMm, Setup as SerialSetup};
use oxhive_engine_chips::{goldfish_rtc, serial, sifive_test, virtio_place};
use oxhive_engine_pci::gpex::{Piece, Setup as BridgeSetup};
use oxhive_engine_tables::fdt;
use oxhive_engine_tables::machine::Span;
use oxhive_engine_tables::riscv_acpi;
use oxhive_engine_tables::riscv::{self as told, Controller, Group, Model, NUMBERS, files_len, irq, map};
use std::sync::Arc;

mod start;

pub static VIRT: Board = Board {
    name: "virt",
    about: "RISC-V VirtIO board",
    on: &[On { program: "riscv64", cpu: "rv64-riscv-cpu", order: Order::Little, usual: false }, On { program: "riscv32", cpu: "rv32-riscv-cpu", order: Order::Little, usual: false }],
    cpus: 512,
    ram: Some("riscv_virt_board.ram"),
    options: &[
        Opt { name: "acpi", kind: "OnOffAuto", about: "Enable ACPI" },
        Opt { name: "aclint", kind: "yes", about: "software interrupts of supervisor, and the timer apart from those of machine" },
        Opt { name: "aia", kind: "text", about: "the interrupt controller: none (a PLIC), aplic or aplic-imsic" },
        Opt { name: "aia-guests", kind: "number", about: "with aplic-imsic, how many guests of its own each processor can give interrupts to: 0 to 7" },
    ],
    firmware: &[("riscv64", "opensbi-riscv64-generic-fw_dynamic.bin"), ("riscv32", "opensbi-riscv32-generic-fw_dynamic.bin")],
    acpi: true,
    drives_by_virtio: true,
    // The guest is told of them only by SMBIOS: its groups are those of the memory.
    places: true,
    smbios: Some(Smbios { family: &[("riscv64", 0x201), ("riscv32", 0x200)], memory: map::MEMORY, ..Smbios::PLAIN }),
    make: virt,
    ..Board::PLAIN
};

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

/// Of those that are added without a bus.
const ALONE: &[&str] = &["ramfb", "uefi-vars-sysbus", "tpm-tis-device"];
const PRIORITY_BITS: u32 = 3;
const MOST_GUESTS: u16 = 7;
const FLASHES: [Space; 2] = [Space(6), Space(7)];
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
    acpi: bool,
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
        Ok(How { acpi: asked(o, "acpi", true)?, aclint: o.yes("aclint")?.unwrap_or(false), aia, guests })
    }
}

fn virt(w: &Wanted) -> Result<board::Made, Refused> {
    let how = How::read(&w.options)?;
    let wide = w.program != "riscv32";
    let model = model(w, wide, how.aia != Aia::None)?;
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

    let told = starts(&mut b, w, &how, model, &groups, memory)?;
    let path = b.unnamed();
    b.plain(&path, &sifive_test::KIND, &[Some(map::TEST)], [])?;
    let mut places = Places::new(&b.made.machine);
    for (line, n) in (irq::VIRTIO..).zip(0..map::VIRTIO_COUNT) {
        let at = map::VIRTIO.0 + map::VIRTIO.1 * u64::from(n);
        let path = b.unnamed();
        let slot = b.plain(&path, &virtio_place::KIND, &[Some(at)], [("force-legacy", Value::Yes(true)), ("format_transport_address", Value::Yes(true))])?;
        b.join(&slot, 0, &virtio, line);
        places.place(at, &virtio, line);
    }
    let setup = BridgeSetup {
        config: Some(map::CONFIG),
        memory: vec![Piece { at: map::PCI.0, len: map::PCI.1, shows: map::PCI.0 }, high(memory, wide)],
        ports: Some(Piece { at: map::PORTS.0, len: map::PORTS.1, shows: 0 }),
    };
    let root = generic::bridge(&mut b, setup, &pci, irq::PCI)?;
    let platform = Platform::new(&mut b, map::PLATFORM, (&slow, irq::PLATFORM, irq::ALL - irq::PLATFORM), ALONE, root);
    b.made.buses = Some(Box::new(places.beside(platform)));

    let path = b.unnamed();
    let port = serial::Setup { baudbase: 3_686_400 / 16, ..serial::Setup::default() };
    let made = Made::of::<SerialMm>(SerialSetup { regshift: 0, order: Order::Little, port })?;
    let slot = b.chip(&path, made, "serial-mm", &[Some(map::SERIAL)], [("regshift", Value::Number("uint8", 0)), ("endianness", Value::Number("uint8", 2))])?;
    b.join(&slot, 0, &slow, irq::SERIAL);
    b.made.serials.push(slot);
    let path = b.unnamed();
    let slot = b.plain(&path, &goldfish_rtc::KIND, &[Some(map::CLOCK)], [])?;
    b.join(&slot, 0, &slow, irq::CLOCK);

    for (n, space) in FLASHES.into_iter().enumerate() {
        let place = FlashPlace { at: map::FLASH.0 + n as u64 * map::FLASH.1, len: map::FLASH.1, space, as_drive: false };
        let given = w.flashes.get(n).and_then(Option::as_ref);
        let (slot, _) = generic::flash(&mut b, n, &place, given)?;
        if given.is_some() {
            b.made.flashes.push(slot);
        }
    }
    let mut items = fw_cfg::Setup { files: w.files.clone(), ..fw_cfg::Setup::default() };
    let cpus = w.cpus as u16;
    items.number(key::NB_CPUS, cpus.to_le_bytes());
    items.number(key::MAX_CPUS, cpus.to_le_bytes());
    items.number(key::RAM_SIZE, memory.to_le_bytes());
    if how.acpi {
        for file in riscv_acpi::acpi(&told).for_firmware() {
            items.files.insert(file.name.into(), Item::bytes(file.bytes));
        }
    }
    generic::files(&mut b, map::FW_CFG, items)?;
    Ok(b.made)
}

/// All that a processor has if nobody takes anything away, after its base, in the order in which it is told.
#[rustfmt::skip]
const USUAL: [&str; 49] = [
    "m", "a", "f", "d", "c", "h", "zic64b", "zicbom", "zicbop", "zicboz", "ziccamoa", "ziccif", "zicclsm", "ziccrse", "zicntr", "zicsr", "zifencei", "zihintntl", "zihintpause", "zihpm", "zmmul", "za64rs", "zaamo", "zalrsc", "zawrs",
    "zfa", "zca", ONLY_OF_32, "zcd", "zba", "zbb", "zbc", "zbs", "shcounterenw", "shgatpa", "shtvala", "shvsatpa", "shvstvala", "shvstvecd", WITH_AIA[0], WITH_AIA[1], "ssccptr", "sscounterenw", "sstc", "sstvala", "sstvecd", "ssu64xl", "svadu", "svvptc",
];
const ONLY_OF_32: &str = "zcf";
const WITH_AIA: [&str; 2] = ["smaia", "ssaia"];

fn model(w: &Wanted, wide: bool, aia: bool) -> Result<Model, Refused> {
    let usual = if wide { "rv64" } else { "rv32" };
    if let Some(other) = w.cpu.as_deref().filter(|c| *c != usual) {
        return Err(Refused::new(format!("-cpu {other} is not there yet in this machine, that has only {usual}")));
    }
    let extensions = USUAL.into_iter().filter(|e| (!wide || *e != ONLY_OF_32) && (aia || !WITH_AIA.contains(e))).collect();
    Ok(Model { wide, extensions, pages: Some(if wide { "sv57" } else { "sv32" }), blocks: [Some(64); 3] })
}

/// What is in the place of the bytes of chance until each start puts them.
const MARK: &[u8; 32] = b"here go thirty-two bytes by luck";

/// The programs in the memory, the tree, and the first instructions, that tell the firmware where they are.
fn starts<'a>(b: &mut Build, w: &'a Wanted, how: &How, model: Model, groups: &[Group], memory: u64) -> Result<told::Virt<'a>, Refused> {
    let room = start::Room { at: map::MEMORY, len: memory, wide: model.wide };
    let flash = w.flashes.first().and_then(Option::as_ref).map(|_| map::FLASH.0);
    let mut loaded = room.load(&w.firmware, w.kernel.as_ref(), flash)?;
    let high = high(memory, model.wide);
    let told = told::Virt {
        model,
        groups: groups.to_vec(),
        controller: match how.aia {
            Aia::None => Controller::Plic,
            Aia::Wired => Controller::Aplic,
            Aia::Messages => Controller::Messages { guests: how.guests },
        },
        aclint: how.aclint,
        memory: Span::of(map::MEMORY, memory).into_iter().collect(),
        nodes: false,
        distances: Vec::new(),
        high: Span { first: high.at, last: high.at + (high.len - 1) },
        iommu: false,
        order: w.kernel.as_ref().map(|k| k.line.as_str()),
        disk: loaded.disk.and_then(|(at, end)| Span::of(at, end - at)),
        random: *MARK,
    };
    let tree = match w.kernel.as_ref().and_then(|k| k.tree.as_ref()) {
        Some(file) => told::given(&program::whole(&**file, fdt::LONGEST)?, &told).map_err(Refused::new)?,
        None => told::tree(&told),
    };
    let chance = tree.windows(MARK.len()).position(|w| w == MARK).map(|at| at as u64);
    let at = match room.tree(&mut loaded, tree) {
        Ok(at) => at,
        // With so little memory and nothing to run, only a test is there.
        Err(_) if loaded.first.is_none() => 0,
        Err(e) => return Err(e),
    };
    b.rom(map::START.0, map::START.1, &[(map::START.0, &room.first(&loaded, at))])?;
    b.made.chance.extend(chance.filter(|_| at > 0).map(|from| (at + from, MARK.len() as u32)));
    b.made.begins.extend(loaded.begins);
    Ok(told)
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
            b.made.processors.push(Processor { path, model: model.into(), options: vec![("mhartid", hart), ("resetvec", map::START.0)], ..Processor::default() });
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
        let path = b.unnamed();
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
    let path = b.unnamed();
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
    let path = b.unnamed();
    let slot = b.chip(&path, Made::of::<Plic>(setup)?, "riscv.sifive.plic", &[Some(map::PLIC.0 + n * map::PLIC.1)], values)?;
    to_each(b, &slot, 0, g, enters::OUTSIDE[0]);
    to_each(b, &slot, g.harts, g, enters::OUTSIDE[1]);
    Ok(slot)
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
            let path = b.unnamed();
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
        let path = b.unnamed();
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

#[cfg(test)]
mod tests;
