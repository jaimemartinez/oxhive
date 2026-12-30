// Spec: docs/engine-specs/loongarch-virt.md, loongarch-virt-more.md
//! `virt` of LoongArch: a machine that is of nobody, with the interrupt controllers of a Loongson 3A5000 and of its bridge 7A1000.
use crate::board::{self, Board, Contents, Firmware, On, Processor, Value, Wanted};
use crate::generic::{self, FlashPlace, Platform};
use crate::program;
use crate::small::Build;
use oxhive_engine_base::{Made, Memory, Opt, Options, Order, Part, Refused, Slot, Space};
use oxhive_engine_boot::fw_cfg::{self, Item, key};
use oxhive_engine_boot::given::Shared;
use oxhive_engine_chips::acpi_ged::{self, Ged, GedSetup};
use oxhive_engine_chips::loongarch_extioi::{self as extioi, Extioi, ExtioiSetup};
use oxhive_engine_chips::loongarch_ipi::{self as ipi, Ipi, IpiSetup, iocsr};
use oxhive_engine_chips::loongarch_pch_msi::{Msi, MsiSetup};
use oxhive_engine_chips::loongarch_pic::{self as pic, Pic, PicSetup};
use oxhive_engine_chips::msi_ways::{Ways, WaysSetup};
use oxhive_engine_chips::serial_mm::{SerialMm, Setup as SerialSetup};
use oxhive_engine_chips::{ls7a_rtc, serial};
use oxhive_engine_pci::gpex::{Piece, Setup as BridgeSetup};
use oxhive_engine_tables::loongarch::{self as told, Core, line, map};
use oxhive_engine_tables::machine::Span;
use std::sync::Arc;

pub static VIRT: Board = Board {
    name: "virt",
    about: "LoongArch VirtIO board",
    on: &[On { program: "loongarch64", cpu: "la464-loongarch-cpu", order: Order::Little, usual: true }],
    models: &["la464", "la132", "max", "la464-loongarch-cpu", "la132-loongarch-cpu", "max-loongarch-cpu"],
    cpus: 256,
    ram: Some("loongarch.ram"),
    options: &[Opt { name: "acpi", kind: "OnOffAuto", about: "Enable ACPI" }, Opt { name: "v-eiointc", kind: "OnOffAuto", about: "Enable Virt Extend I/O Interrupt Controller." }],
    acpi: true,
    make: virt,
    ..Board::PLAIN
};

/// The interrupts of a processor.
pub mod enters {
    /// The first of those of the extended controller.
    pub const OUTSIDE: u16 = 2;
    pub const TIMER: u16 = 11;
    pub const BETWEEN: u16 = 12;
}

/// Where the processors begin, and where the tree of devices is.
pub const START: u64 = map::FLASH[0];
const TREE: u64 = 0x10_0000;
const FLASHES: [Space; 2] = [Space(6), Space(7)];
/// Of those that are added without a bus.
const ALONE: &[&str] = &["ramfb", "uefi-vars-sysbus", "tpm-tis-device"];

/// Up to the last byte, or nothing if there are none.
fn span(first: u64, len: u64) -> Option<Span> {
    Span::of(first, len)
}

/// `on`, `off`, or what the machine chooses.
fn asked(o: &Options, name: &str, by_itself: bool) -> Result<bool, Refused> {
    match o.text(name) {
        Some("auto") => Ok(by_itself),
        _ => Ok(o.yes(name)?.unwrap_or(by_itself)),
    }
}

fn virt(w: &Wanted) -> Result<board::Made, Refused> {
    let tables = asked(&w.options, "acpi", true)?;
    // Whoever moves the clock from outside has no processor that is translated.
    let extension = asked(&w.options, "v-eiointc", w.held)?;
    let low = w.memory.min(map::LOW);
    let pieces: Vec<Span> = [span(0, low), span(map::HIGH, w.memory - low)].into_iter().flatten().collect();
    if w.memory > low && pieces.len() < 2 {
        return Err(Refused::new("there are not so many addresses for its memory"));
    }
    let parts = pieces.iter().map(|s| Part { start: s.first, len: s.len(), file: None, read_only: false });
    let mut b = Build::new(parts.collect(), w.held)?;
    let cores: Vec<Core> = (0..w.cpus).map(|n| Core { number: n, place: [0, n, 0], node: None, there: true }).collect();

    let mut firmware = firmware(w)?;
    // With a firmware it is the firmware that starts the kernel.
    let alone = w.kernel.as_ref().filter(|_| firmware.is_none() && !w.flashes.first().is_some_and(Option::is_some));
    if alone.is_some() {
        firmware = Some(held(&start::waits())?);
    }
    let model = processors(&mut b, w, &cores);
    let mut flashes = [0; 2];
    for (n, len) in flashes.iter_mut().enumerate() {
        let place = FlashPlace { at: map::FLASH[n], len: map::FLASH_SIZE, space: FLASHES[n], as_drive: true };
        let given = w.flashes.get(n).and_then(Option::as_ref);
        let program = if n == 0 { firmware.as_ref() } else { None };
        let slot;
        (slot, *len) = generic::flash(&mut b, n, &place, given.or(program))?;
        if given.is_some() {
            b.made.flashes.push(slot);
        }
    }
    let what = told::Virt { cores, model: model.into(), memory: pieces.iter().map(|s| (*s, None)).collect(), distances: Vec::new(), flashes, seed: Some(MARK) };
    let files = files(w, &what, tables, alone.is_none())?;
    generic::files(&mut b, map::FW_CFG, files)?;

    let to = interrupts(&mut b, &what.cores, extension)?;
    let setup = BridgeSetup {
        config: Some((map::PCI_CONFIG, map::PCI_CONFIG_SIZE)),
        memory: vec![Piece { at: map::PCI_MEMORY, len: map::PCI_MEMORY_SIZE, shows: map::PCI_MEMORY }],
        ports: Some(Piece { at: map::PCI_PORTS + map::PCI_FIRST_PORT, len: map::PCI_PORTS_SIZE, shows: map::PCI_FIRST_PORT }),
    };
    let root = generic::bridge(&mut b, setup, &to, line::PCI as u16)?;
    for n in (0..line::SERIALS).rev() {
        let path = b.unnamed();
        let port = serial::Setup { baudbase: 100_000_000 / 16, ..serial::Setup::default() };
        let made = Made::of::<SerialMm>(SerialSetup { regshift: 0, order: Order::Little, port })?;
        let at = map::SERIAL + u64::from(n) * map::SERIAL_EACH;
        let slot = b.chip(&path, made, "serial-mm", &[Some(at)], [("regshift", Value::Number("uint8", 0)), ("endianness", Value::Number("uint8", 2))])?;
        b.join(&slot, 0, &to, (line::SERIAL + n) as u16);
        b.made.serials.insert(0, slot);
    }
    b.absent("pch-dma", map::NOBODY, 4, 0)?;
    let path = b.unnamed();
    let slot = b.plain(&path, &ls7a_rtc::KIND, &[Some(map::CLOCK)], [])?;
    b.join(&slot, 0, &to, line::CLOCK as u16);
    let path = b.unnamed();
    let made = Made::of::<Ged>(GedSetup { memory: 0, processors: what.cores.iter().map(|c| (c.number.into(), c.there)).collect() })?;
    let happens = acpi_ged::event::BUTTON | acpi_ged::event::PROCESSOR;
    let slot = b.chip(&path, made, "acpi-ged", &[Some(map::EVENTS), Some(map::POWER), None, Some(map::PROCESSORS)], [("ged-event", Value::Number("uint32", happens.into()))])?;
    b.join(&slot, acpi_ged::leaves::EVENT, &to, line::EVENTS as u16);
    let platform = Platform::new(&mut b, (map::PLATFORM, map::PLATFORM_SIZE), (&to, line::PLATFORM as u16, 2), ALONE, root);
    b.made.buses = Some(Box::new(platform));

    let tree = told::tree(&what);
    if let Some(at) = tree.windows(MARK.len()).position(|w| w == MARK) {
        b.made.chance.push((TREE + at as u64, MARK.len() as u32));
    }
    let len = tree.len() as u64;
    if let Some(kernel) = alone {
        let place = span(TREE, len).filter(|s| s.last < low).ok_or_else(|| Refused::new("there is too little memory for a kernel"))?;
        let l = start::load(kernel, &pieces, place)?;
        b.made.begins.extend(l.begins);
        if let Some(first) = b.made.processors.first_mut() {
            first.options = vec![("number", what.cores[0].number.into()), ("start", l.entry), ("r4", l.registers[0]), ("r5", l.registers[1]), ("r6", l.registers[2])];
        }
    }
    if low < TREE + len {
        eprintln!("the tree of devices does not fit in so little memory: the guest will not have it");
        b.made.chance.clear();
    } else {
        b.made.begins.push((TREE, tree.into()));
    }
    Ok(b.made)
}

/// What `-bios` gives, as the first flash has it: from its first byte, and only to be read.
fn firmware(w: &Wanted) -> Result<Option<Contents>, Refused> {
    let Firmware::Given(file) = &w.firmware else { return Ok(None) };
    if w.flashes.first().is_some_and(Option::is_some) {
        return Err(Refused::new("cannot use both '-bios' and '-drive if=pflash'options at once"));
    }
    held(&program::whole(file.as_ref(), map::FLASH_SIZE)?).map(Some)
}
/// A flash that begins with this, and is only read.
fn held(bytes: &[u8]) -> Result<Contents, Refused> {
    let memory = Memory::new(vec![Part { start: 0, len: map::FLASH_SIZE, file: None, read_only: false }])?;
    memory.write(0, bytes).map_err(|_| Refused::new("the firmware does not fit in its flash"))?;
    Ok(Contents { memory, len: map::FLASH_SIZE, writable: false })
}

/// What is in the place of the bytes of chance until each start puts them.
const MARK: [u8; 32] = *b"here go thirty-two bytes by luck";

/// Gives how the tree says its model.
fn processors(b: &mut Build, w: &Wanted, cores: &[Core]) -> &'static str {
    let model = w.cpu.as_deref().unwrap_or("la464");
    let name = model.split(',').next().unwrap_or_default().trim_end_matches("-loongarch-cpu");
    let kind = format!("{name}-loongarch-cpu");
    for c in cores {
        let path = b.unnamed();
        let [socket, core, thread] = c.place;
        let number = |n: u32| Value::Number("int32", n.into());
        let values = [("socket-id", number(socket)), ("core-id", number(core)), ("thread-id", number(thread)), ("node-id", number(c.node.unwrap_or(0)))];
        b.thing(&path, &kind, Build::device(values));
        b.made.processors.push(Processor { path, model: model.into(), options: vec![("number", c.number.into()), ("start", START)], lines: Vec::new() });
    }
    if name == "la132" { "loongarch,Loongson-1C103" } else { "loongarch,Loongson-3A5000" }
}

/// The four controllers. Gives that of the bridge, where the devices are joined.
fn interrupts(b: &mut Build, cores: &[Core], extension: bool) -> Result<Arc<Slot>, Refused> {
    let numbers: Vec<u32> = cores.iter().map(|c| c.number).collect();
    let machine = b.made.machine.clone();
    let many = Value::Number("uint32", cores.len() as u64);
    let path = b.unnamed();
    let between = b.chip(&path, Made::of::<Ipi>(IpiSetup(numbers.clone()))?, "loongarch_ipi", &[], [("num-cpu", many.clone())])?;
    let path = b.unnamed();
    let setup = ExtioiSetup { numbers: numbers.clone(), extension, kernel: false };
    let values = [("num-cpu", many), ("has-virtualization-extension", Value::Yes(extension))];
    let extended = b.chip(&path, Made::of::<Extioi>(setup)?, "loongarch.extioi", &[], values)?;
    let count = numbers.len() as u16;
    for (n, number) in (0..count).zip(&numbers) {
        machine.place(&between, n, Some((iocsr::SPACE, iocsr::at(*number, ipi::BASE))));
        for (kind, (address, _)) in (0..).zip(extioi::areas::ALL) {
            machine.place(&extended, kind * count + n, Some((iocsr::SPACE, iocsr::at(*number, address))));
        }
        b.interrupt(&between, n, n.into(), enters::BETWEEN);
        for output in 0..extioi::OUTPUTS {
            b.interrupt(&extended, n * extioi::OUTPUTS + output, n.into(), enters::OUTSIDE + output);
        }
    }
    machine.join(&between, count, &extended, extioi::OTHERS);

    let path = b.unnamed();
    let to = b.chip(&path, Made::of::<Pic>(PicSetup { inputs: pic::MOST })?, "loongarch_pic", &[Some(map::BRIDGE)], [("pch_pic_irq_num", Value::Number("uint32", pic::MOST.into()))])?;
    (0..pic::MOST).for_each(|n| b.join(&to, n, &extended, n));
    let path = b.unnamed();
    let setup = MsiSetup { first: line::MESSAGES as u16, count: line::MESSAGES_COUNT as u16 };
    let values = [("msi_irq_base", Value::Number("uint32", setup.first.into())), ("msi_irq_num", Value::Number("uint32", setup.count.into()))];
    let messages = b.chip(&path, Made::of::<Msi>(setup)?, "loongarch_pch_msi", &[Some(map::MESSAGES)], values)?;
    machine.join(&messages, 0, &extended, extioi::MESSAGES);
    // A message of a card that is written in another place goes to the memory.
    let ways = machine.add("msi-ways", Made::of::<Ways>(WaysSetup(vec![(map::MESSAGES, 8)]))?)?;
    machine.signals_to(&ways, 0);
    machine.join(&ways, 0, &messages, 0);
    Ok(to)
}

/// What the firmware reads.
fn files(w: &Wanted, what: &told::Virt, tables: bool, firmware: bool) -> Result<fw_cfg::Setup, Refused> {
    let mut items = fw_cfg::Setup { files: w.files.clone(), ..fw_cfg::Setup::default() };
    let cpus = u16::try_from(what.cores.len()).map_err(|_| Refused::new("there are too many processors"))?;
    items.number(key::NB_CPUS, cpus.to_le_bytes());
    items.number(key::MAX_CPUS, cpus.to_le_bytes());
    items.number(key::RAM_SIZE, w.memory.to_le_bytes());
    // Each piece: where it is, how long, its kind and nothing.
    let memory = what.memory.iter().flat_map(|(s, _)| [&s.first.to_le_bytes()[..], &s.len().to_le_bytes(), &1u32.to_le_bytes(), &[0; 4]].concat()).collect::<Vec<u8>>();
    items.files.insert("etc/memmap".into(), Item::bytes(memory));
    // Whole, as it came.
    if let Some(k) = w.kernel.as_ref().filter(|_| firmware) {
        let len = |what: &Shared| what.len().ok().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| Refused::new("the kernel or its first disk is too long, or cannot be read"));
        items.number(key::KERNEL_SIZE, len(&k.kernel)?.to_le_bytes());
        items.items.insert(key::KERNEL_DATA, Item::Fixed(k.kernel.clone()));
        if let Some(disk) = &k.disk {
            items.number(key::INITRD_SIZE, len(disk)?.to_le_bytes());
            items.items.insert(key::INITRD_DATA, Item::Fixed(disk.clone()));
        }
        let line = [k.line.as_bytes(), &[0]].concat();
        items.number(key::CMDLINE_SIZE, (line.len() as u32).to_le_bytes());
        items.number(key::CMDLINE_DATA, line);
    }
    if tables {
        for file in told::acpi(what, &told::Told::default()).for_firmware() {
            items.files.insert(file.name.into(), Item::bytes(file.bytes));
        }
    }
    Ok(items)
}

mod start;
#[cfg(test)]
mod tests;
