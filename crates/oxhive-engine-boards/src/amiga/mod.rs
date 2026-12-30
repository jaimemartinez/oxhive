// Spec: docs/engine-specs/ppc-amiga.md
//! The boards of PowerPC for the systems of the Amiga: `amigaone`, with the bridge Articia S, and `pegasos2`, with the MV64361.
//!
//! Not there yet: a kernel, a drive for the memory that lasts, and what the south bridge does not have yet.
use crate::board::{self, Board, Firmware, On, Processor, Value, Wanted};
use crate::mac::{Family, Several, family};
use crate::small::Build;
use crate::via::{self, South};
use crate::{Root, program};
use oxhive_engine_base::*;
use oxhive_engine_chips::a1_nvram;
use oxhive_engine_chips::i2c::spd;
use oxhive_engine_pci::articia::{self, Articia};
use oxhive_engine_pci::mv64361::{self, Mv64361};
use oxhive_engine_pci::mv64361_bridge;
use oxhive_engine_pci::via_isa::Which;
use oxhive_engine_pci::{Bus, Link, Pci, Seat};

#[cfg(test)]
mod tests;

pub static AMIGAONE: Board = Board {
    name: "amigaone",
    about: "Eyetech AmigaOne/Mai Logic Teron",
    on: &[
        On { program: "ppc", cpu: "7457_v1.2-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "7457_v1.2-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    memory: 512 << 20,
    ram: Some("ram"),
    make: amigaone,
    ..Board::PLAIN
};

pub static PEGASOS2: Board = Board {
    name: "pegasos2",
    about: "Genesi/bPlan Pegasos II",
    on: &[
        On { program: "ppc", cpu: "7457_v1.2-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "7457_v1.2-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    memory: 512 << 20,
    ram: Some("pegasos2.ram"),
    make: pegasos2,
    ..Board::PLAIN
};

mod map {
    /// Memory for a firmware that has not found the other yet.
    pub const FIRST: u64 = 0x4000_0000;
    pub const FIRST_LEN: u64 = 0x8000;
    pub const NVRAM: u64 = 0xfd0e_0000;
    pub const ACKNOWLEDGE: u64 = 0xfef0_0000;
    pub const ROM: u64 = 0xfff0_0000;
    pub const ROM_LEN: u64 = 0x8_0000;
}
/// The input of the processor for the interrupts.
const INTERRUPT: u16 = 5;

/// A function that a system calls where there is no firmware: it gives its argument, 8 bits to the right and with each bit turned over.
const INSTEAD: [u32; 3] = [
    0x5463_c23e, // srwi r3, r3, 8
    0x7c63_18f8, // nor r3, r3, r3
    0x4e80_0020, // blr
];
const INSTEAD_AT: u64 = map::ROM + map::ROM_LEN - 0x80;

/// With its processor and its memory.
fn begin(w: &Wanted, more: Option<Part>, nobody_in_ports: u8) -> Result<Build, Refused> {
    if w.memory > 2 << 30 {
        return Err(Refused::new("RAM size more than 2 GiB is not supported"));
    }
    if w.kernel.is_some() {
        return Err(Refused::new("-kernel is not there yet in this board"));
    }
    if w.flashes.iter().any(Option::is_some) {
        return Err(Refused::new("a drive for the memory that lasts is not there yet in this board"));
    }
    let model = w.cpu.clone().unwrap_or_else(|| "7457_v1.2".into());
    if family(&model) != Some(Family::Classic) {
        return Err(Refused::new("Incompatible CPU, only 6xx bus supported"));
    }
    let mut parts = vec![Part { start: 0, len: w.memory, file: None, read_only: false }];
    parts.extend(more);
    let mut b = Build::with_ports(parts, w.held, nobody_in_ports)?;
    let kind = format!("{}-{}-cpu", model.split(',').next().unwrap_or_default(), if w.program == "ppc" { "powerpc" } else { "powerpc64" });
    let path = b.unnamed();
    b.thing(&path, kind, Build::device([]));
    for n in 0..8 {
        b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
    }
    b.made.processors.push(Processor { path, model, options: Vec::new(), lines: Vec::new() });
    Ok(b)
}

fn amigaone(w: &Wanted) -> Result<board::Made, Refused> {
    // Only where the memory of the machine does not reach.
    let reaches = w.memory >= map::FIRST + map::FIRST_LEN;
    let first = (!reaches).then(|| Part { start: w.memory.max(map::FIRST), len: map::FIRST + map::FIRST_LEN - w.memory.max(map::FIRST), file: None, read_only: false });
    let mut b = begin(w, first, 0xff)?;
    let machine = b.made.machine.clone();

    let path = b.unnamed();
    b.plain(&path, &a1_nvram::KIND, &[Some(map::NVRAM)], [])?;

    let host = b.unnamed();
    b.thing(&host, "articia", Build::device([]));
    b.thing(format!("{host}/pci.0"), "PCI", Vec::new());
    b.region(&host, "pci-mem-low", 0xfd00_0000, 0xe_0000, 0);
    b.region(&host, "pci-mem-high", 0x8000_0000, 2000 << 20, 0);
    b.region(&host, "pci-io", 0xfe00_0000, 0xc0_0000, 0);
    b.thing(format!("{host}/smbus"), "i2c-bus", Vec::new());
    let seat = |function| Seat { link: Link::Pci, zero: true, multifunction: true, ..Seat::new(Bus::ROOT, 0, function) };
    let path = b.unnamed();
    let bridge = b.chip(&path, Made::of::<Pci<Articia>>((seat(0), articia::Setup { memory: w.memory }))?, "articia-pci-host", &[], [])?;
    let path = b.unnamed();
    let second = b.chip(&path, Made::of::<Pci<Articia>>((seat(1), articia::Setup { memory: 0 }))?, "articia-pci-bridge", &[], [])?;
    let mut root = Root::new(&machine, &bridge, Link::Pci)?.with_zero().only(8, 24).having(seat(0), &bridge).having(seat(1), &second);
    for n in 0..articia::modules(w.memory).map_or(0, |all| all.len() as u64) {
        let path = b.unnamed();
        b.thing(path, "smbus-eeprom", Build::device([("address", Value::Number("uint8", 0x51 + n))]));
    }

    let south = South { which: Which::Vt82c686b, device: 7, ports: &format!("{host}/pci-io[0]"), memories: Vec::new() }.put(&mut b, &mut root, w)?;
    for n in 0..4 {
        b.join(&bridge, n, &south.isa, n);
    }
    b.interrupt(&south.pic, via::PIC_OUT, 0, INTERRUPT);
    machine.rank(&south.pic, via::PIC_ACKNOWLEDGE, 1);
    machine.place(&south.pic, via::PIC_ACKNOWLEDGE, Some((Space::MEMORY, map::ACKNOWLEDGE)));

    let given = match &w.firmware {
        Firmware::Given(file) => Some(program::whole(file.as_ref(), map::ROM_LEN)?),
        _ => None,
    };
    let instead = INSTEAD.map(u32::to_be_bytes).concat();
    b.rom(map::ROM, map::ROM_LEN, &[given.as_deref().map_or((INSTEAD_AT, &instead[..]), |bytes| (map::ROM, bytes))])?;
    b.region("/machine/unattached", "rom", map::ROM, map::ROM_LEN, 0);
    b.made.buses = Some(Box::new(root));
    Ok(b.made)
}

/// Where the registers of its bridge are in the beginning.
const REGISTERS: u64 = 0xf100_0000;
/// The slot of the south bridge.
const SOUTH: u8 = 12;
/// The pins of general use of the bridge: the four wires, and the south bridge.
const WIRES: u16 = 12;
const FROM_SOUTH: u16 = 31;

fn pegasos2(w: &Wanted) -> Result<board::Made, Refused> {
    let mut b = begin(w, None, 0)?;
    let machine = b.made.machine.clone();
    let memory = spd::describe(spd::Kind::Ddr, w.memory).ok_or_else(|| Refused::new(format!("no module of memory says that it has {} bytes: it is a power of two, from 32 MiB on", w.memory)))?;

    let chip = b.unnamed();
    // The first one of the machine is the second of the chip, that has the ports of a PC.
    let buses = [Bus::new(1)?, Bus::ROOT];
    let bridge = b.chip(&chip, Made::of::<Mv64361>(mv64361::Setup { buses })?, "mv64361", &[], [])?;
    b.interrupt(&bridge, 0, 0, INTERRUPT);
    let mut roots = Vec::new();
    for (n, bus) in buses.into_iter().enumerate() {
        let host = format!("{chip}/pcihost{n}");
        b.thing(&host, "mv64361-pcihost", Build::device([("index", Value::Number("uint8", n as u64))]));
        b.thing(format!("{host}/pci.{n}"), "PCI", Vec::new());
        for (piece, len) in [("mem", 1 << 32), ("io", 0x1_0000)] {
            b.region_in("", &host, &format!("pci{n}-{piece}"), (0, len), 0);
        }
        let seat = Seat { link: Link::Pci, zero: true, ..Seat::new(bus, 0, 0) };
        let path = b.unnamed();
        let slot = b.chip(&path, Made::of::<Pci<mv64361_bridge::Mv64361Bridge>>((seat, ()))?, "mv64361-pcibridge", &[], [])?;
        roots.push((Root::new(&machine, &slot, Link::Pci)?.of(bus).with_zero().having(seat, &slot), slot));
    }
    let [(first, one), (mut second, other)] = <[_; 2]>::try_from(roots).map_err(|_| Refused::new("this machine has two buses"))?;

    let ports = format!("{chip}/pcihost1/pci1-io[0]");
    let south = South { which: Which::Vt8231, device: SOUTH, ports: &ports, memories: vec![(7, memory)] }.put(&mut b, &mut second, w)?;
    for wires in [&one, &other] {
        for n in 0..4 {
            b.join(wires, n, &south.isa, n);
            b.join(wires, n, &bridge, WIRES + n);
        }
    }
    b.join(&south.pic, via::PIC_OUT, &bridge, FROM_SOUTH);
    machine.place(&south.pic, via::PIC_ACKNOWLEDGE, Some((mv64361::ACKNOWLEDGE, 0)));
    let path = b.unnamed();
    b.thing(path, "smbus-eeprom", Build::device([("address", Value::Number("uint8", 0x57))]));

    let pieces = match &w.firmware {
        Firmware::Given(file) => {
            // More than the memory where it goes, for what a file has besides.
            let bytes = program::whole(file.as_ref(), map::ROM_LEN * 4)?;
            if program::is_elf(&bytes) {
                let elf = program::elf(&bytes)?;
                if elf.order != Order::Big {
                    return Err(Refused::new("Could not load firmware: it is not of this processor"));
                }
                elf.pieces.iter().map(|p| (p.at & 0xffff_ffff, p.bytes.to_vec())).collect()
            } else {
                vec![(map::ROM, bytes)]
            }
        }
        // What the firmware of the board would do is done from outside after each reset.
        _ => {
            b.made.again = Some(Box::new(|machine| {
                prepare(&mut machine.door());
                Ok(Vec::new())
            }));
            Vec::new()
        }
    };
    b.rom(map::ROM, map::ROM_LEN, &pieces.iter().map(|(at, bytes)| (*at, &bytes[..])).collect::<Vec<_>>())?;
    b.region("/machine/unattached", "pegasos2.rom", map::ROM, map::ROM_LEN, 0);
    b.made.buses = Some(Box::new(Several(vec![second, first])));
    Ok(b.made)
}

/// How the firmware of the board leaves the chips.
fn prepare(door: &mut Door) {
    for (at, value) in [(0, 0x280_20ffu32), (0x278, 0xa_31fc), (0xf300, 0x11ff_0400), (0xf10c, 0x8000_0000), (0x01c, 0x0800_0000)] {
        door.write(Space::MEMORY, REGISTERS + at, &value.to_le_bytes());
    }
    let mut config = |bus: Bus, slot: u8, function: u8, at: u64, bytes: &[u8]| {
        door.write(bus.config(), u64::from(slot << 3 | function) << 12 | at, bytes);
    };
    // Whoever is in the place 0 of each bus.
    let first = Bus::new(1).into_iter().chain([Bus::ROOT]);
    first.for_each(|bus| config(bus, 0, 0, 4, &[7, 0]));
    let mut south = |function, at, bytes: &[u8]| config(Bus::ROOT, SOUTH, function, at, bytes);
    south(0, 0x3c, &[9, 0]);
    // The super I/O chip listens while this is so.
    south(0, 0x50, &[6]);
    for (at, value) in [(0xf4, 0xbe), (0xf6, 0xef), (0xf7, 0xfc), (0xf2, 0x14)] {
        door.write(Space::PORTS, 0x3f0, &[at]);
        door.write(Space::PORTS, 0x3f1, &[value]);
    }
    let mut south = |function: u8, at: u64, bytes: &[u8]| door.write(Bus::ROOT.config(), u64::from(SOUTH << 3 | function) << 12 | at, bytes);
    south(0, 0x50, &[2]);
    south(0, 0x55, &[0x90, 0x99, 0x90]);
    // The disks.
    south(1, 0x3c, &[9, 1]);
    south(1, 9, &[0xf]);
    south(1, 0x40, &[0xb]);
    south(1, 0x50, &[0x17; 4]);
    south(1, 4, &[0x87, 0]);
    // USB.
    for function in [2, 3] {
        south(function, 0x3c, &[9, 4]);
        south(function, 4, &[7, 0]);
    }
    // The power: where its ports are.
    south(4, 0x3c, &[9, 0]);
    south(4, 0x48, &0xf00u32.to_le_bytes());
    south(4, 0x40, &0x55_8020u32.to_le_bytes());
    south(4, 0x90, &0xd00u32.to_le_bytes());
    for function in [5, 6] {
        south(function, 0x3c, &[9, 3]);
    }
}
