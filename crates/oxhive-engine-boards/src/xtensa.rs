// From: hw/xtensa/xtfpga.c, hw/xtensa/sim.c, hw/xtensa/xtensa_memory.c
//
// Copyright (c) 2011, Max Filippov, Open Source and Linux Lab.
// Copyright (c) 2017, Max Filippov, Open Source and Linux Lab.
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//     * Redistributions of source code must retain the above copyright
//       notice, this list of conditions and the following disclaimer.
//     * Redistributions in binary form must reproduce the above copyright
//       notice, this list of conditions and the following disclaimer in the
//       documentation and/or other materials provided with the distribution.
//     * Neither the name of the Open Source and Linux Lab nor the
//       names of its contributors may be used to endorse or promote products
//       derived from this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
// ARE DISCLAIMED. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY
// DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
// (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
// LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND
// ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
// SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
// Public: the figures of each model of processor are those that Tensilica publishes in its core-isa.h
//! The boards of Xtensa: one that is only for trying programs, and those with an FPGA of Avnet and Xilinx, with and without a unit of memory in the processor.
//!
//! **Not done**: the board `virt`, the network card, the flash, more than one processor in the boards with an FPGA, the console of `sim`, and `-kernel`. What a person asks of them is refused.
use crate::board::{self, Board, On, Value, Wanted};
use crate::small::{Build, DEVICES, UNATTACHED};
use oxhive_engine_base::{Made, Order, Refused, Space};
use oxhive_engine_chips::{serial, serial_mm, xtfpga};

/// The memory next to a processor and that of the system, as each model has them: where, and how much.
struct Core {
    name: &'static str,
    order: Order,
    /// Of the processor, in a second.
    frequency: u32,
    near: &'static [(&'static str, u64, u64)],
    /// Where the memory of the machine begins.
    ram: u64,
    rom: (u64, u64),
}
/// With a unit of memory.
const MMU: Core = Core { name: "", order: Order::Little, frequency: 40_000_000, near: &[], ram: 0, rom: (0xfe00_0000, 32 << 20) };
const NO_MMU: Core = Core { ram: 0x6000_0000, rom: (0x5000_0000, 64 << 20), ..MMU };
static CORES: [Core; 10] = [
    Core { name: "dc232b", frequency: 10_000_000, ..MMU },
    Core { name: "dc233c", frequency: 10_000_000, ..MMU },
    Core { name: "de233_fpu", ..MMU },
    Core { name: "test_mmuhifi_c3", ..MMU },
    Core { name: "de212", near: &[("xtensa.instram0", 0x4000_0000, 128 << 10), ("xtensa.dataram0", 0x3ffe_0000, 128 << 10)], ..NO_MMU },
    Core {
        name: "dsp3400",
        near: &[("xtensa.instram0", 0x5ffe_0000, 64 << 10), ("xtensa.instram1", 0x5fff_0000, 64 << 10), ("xtensa.dataram0", 0x5ffd_0000, 32 << 10), ("xtensa.dataram1", 0x5ffd_8000, 32 << 10)],
        ..NO_MMU
    },
    Core {
        name: "lx106",
        near: &[
            ("xtensa.instrom0", 0x4020_0000, 1 << 20),
            ("xtensa.instram0", 0x4000_0000, 1 << 20),
            ("xtensa.instram1", 0x4010_0000, 1 << 20),
            ("xtensa.datarom0", 0x3ff4_0000, 256 << 10),
            ("xtensa.dataram0", 0x3ffc_0000, 256 << 10),
            ("xtensa.dataram1", 0x3ff8_0000, 256 << 10),
        ],
        ..NO_MMU
    },
    Core { name: "sample_controller", frequency: 10_000_000, near: &[("xtensa.instram0", 0x4000_0000, 128 << 10), ("xtensa.dataram0", 0x3ffe_0000, 128 << 10), ("xtensa.dataram1", 0x3ffc_0000, 128 << 10)], ..NO_MMU },
    Core { name: "fsf", order: Order::Big, frequency: 10_000_000, ..MMU },
    Core { name: "test_kc705_be", order: Order::Big, ..MMU },
];
const MODELS: &[&str] = &["dc232b", "dc233c", "de233_fpu", "test_mmuhifi_c3", "de212", "dsp3400", "lx106", "sample_controller"];
const MODELS_BIG: &[&str] = &["fsf", "test_kc705_be"];

/// `usual` is the model of its processor if nobody chooses, and `make` is given it.
macro_rules! board {
    ($which:ident, $name:literal, $program:literal, $order:ident, $usual:literal, $about:literal, $cpus:literal, $mib:literal, $make:expr) => {
        pub static $which: Board = Board {
            name: $name,
            about: $about,
            on: &[On { program: $program, cpu: concat!($usual, "-xtensa-cpu"), order: Order::$order, usual: $cpus == 4 }],
            models: if matches!(Order::$order, Order::Big) { MODELS_BIG } else { MODELS },
            cpus: $cpus,
            memory: $mib << 20,
            make: |w| {
                let make: fn(&Wanted, &str) -> Result<board::Made, Refused> = $make;
                make(w, $usual)
            },
            ..Board::PLAIN
        };
    };
}
board!(XTENSA_SIM, "sim", "xtensa", Little, "dc232b", "sim machine (dc232b)", 4, 128, sim);
board!(XTENSA_LX60, "lx60", "xtensa", Little, "dc232b", "lx60 EVB (dc232b)", 32, 64, |w, model| fpga(&IO, w, model));
board!(XTENSA_LX60_NOMMU, "lx60-nommu", "xtensa", Little, "de212", "lx60 noMMU EVB (de212)", 32, 64, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSA_LX200, "lx200", "xtensa", Little, "dc232b", "lx200 EVB (dc232b)", 32, 96, |w, model| fpga(&IO, w, model));
board!(XTENSA_LX200_NOMMU, "lx200-nommu", "xtensa", Little, "de212", "lx200 noMMU EVB (de212)", 32, 96, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSA_ML605, "ml605", "xtensa", Little, "dc232b", "ml605 EVB (dc232b)", 32, 384, |w, model| fpga(&IO, w, model));
board!(XTENSA_ML605_NOMMU, "ml605-nommu", "xtensa", Little, "de212", "ml605 noMMU EVB (de212)", 32, 256, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSA_KC705, "kc705", "xtensa", Little, "dc232b", "kc705 EVB (dc232b)", 32, 896, |w, model| fpga(&IO, w, model));
board!(XTENSA_KC705_NOMMU, "kc705-nommu", "xtensa", Little, "de212", "kc705 noMMU EVB (de212)", 32, 256, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSAEB_SIM, "sim", "xtensaeb", Big, "fsf", "sim machine (fsf)", 4, 128, sim);
board!(XTENSAEB_LX60, "lx60", "xtensaeb", Big, "fsf", "lx60 EVB (fsf)", 32, 64, |w, model| fpga(&IO, w, model));
board!(XTENSAEB_LX60_NOMMU, "lx60-nommu", "xtensaeb", Big, "fsf", "lx60 noMMU EVB (fsf)", 32, 64, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSAEB_LX200, "lx200", "xtensaeb", Big, "fsf", "lx200 EVB (fsf)", 32, 96, |w, model| fpga(&IO, w, model));
board!(XTENSAEB_LX200_NOMMU, "lx200-nommu", "xtensaeb", Big, "fsf", "lx200 noMMU EVB (fsf)", 32, 96, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSAEB_ML605, "ml605", "xtensaeb", Big, "fsf", "ml605 EVB (fsf)", 32, 384, |w, model| fpga(&IO, w, model));
board!(XTENSAEB_ML605_NOMMU, "ml605-nommu", "xtensaeb", Big, "fsf", "ml605 noMMU EVB (fsf)", 32, 256, |w, model| fpga(&IO_NOMMU, w, model));
board!(XTENSAEB_KC705, "kc705", "xtensaeb", Big, "fsf", "kc705 EVB (fsf)", 32, 896, |w, model| fpga(&IO, w, model));
board!(XTENSAEB_KC705_NOMMU, "kc705-nommu", "xtensaeb", Big, "fsf", "kc705 noMMU EVB (fsf)", 32, 256, |w, model| fpga(&IO_NOMMU, w, model));

/// Where the devices of a board with an FPGA are seen: without a unit of memory, at a second place too.
const IO: [u64; 1] = [0xf000_0000];
const IO_NOMMU: [u64; 2] = [0x9000_0000, 0x7000_0000];
/// Where each one is among them.
const FPGA: u64 = 0x0d02_0000;
const SERIAL: u64 = 0x0d05_0020;
/// The interrupt of the serial port, among those that enter the processor from outside.
const SERIAL_LINE: u16 = 0;

/// The memory and the processors.
fn begin(w: &Wanted, usual: &str, order: Order) -> Result<(Build, &'static Core), Refused> {
    let lacks = |what: &str| Err(Refused::new(format!("{what}: this board cannot be given one yet")));
    if w.kernel.is_some() {
        return lacks("-kernel");
    }
    let model = w.cpu.as_deref().and_then(|c| c.split(',').next()).unwrap_or(usual);
    let core = CORES.iter().find(|c| c.name == model && c.order == order).ok_or_else(|| Refused::new(format!("Invalid CPU model: {model}")))?;
    let mut memory = core.near.to_vec();
    memory.extend([("xtensa.sysrom0", core.rom.0, core.rom.1), ("xtensa.sysram0", core.ram, w.memory)]);
    let mut b = Build::with(&memory, w.held)?;
    for _ in 0..w.cpus {
        let path = b.next();
        b.processor(&path, model, "xtensa", ("", 0), &[]);
        b.thing(format!("{path}/clk-in"), "clock", Vec::new());
        // Its registers for what is outside of it have addresses of their own.
        b.region_in("", &path, "er", (0, 1 << 32), 0);
    }
    Ok((b, core))
}

fn order(w: &Wanted) -> Order {
    if w.program == "xtensaeb" { Order::Big } else { Order::Little }
}

fn sim(w: &Wanted, usual: &str) -> Result<board::Made, Refused> {
    Ok(begin(w, usual, order(w))?.0.done())
}

fn fpga(io: &[u64], w: &Wanted, usual: &str) -> Result<board::Made, Refused> {
    if w.cpus > 1 {
        return Err(Refused::new("this board cannot have more than one processor yet: how they call each other is not there"));
    }
    let order = order(w);
    let (mut b, core) = begin(w, usual, order)?;
    // What is there first after the memory.
    if let Some(at) = io.iter().filter(|at| **at >= core.ram).min()
        && w.memory > at - core.ram
    {
        return Err(Refused::new(format!("there is room for {} MiB of memory, and no more", (at - core.ram) >> 20)));
    }
    b.region(UNATTACHED, "xtfpga.io", io[0], xtfpga::DEVICES, 0);
    if let Some(cached) = io.get(1) {
        b.region(UNATTACHED, "xtfpga.io.cached", *cached, xtfpga::DEVICES, 0);
    }
    io.iter().for_each(|at| b.window(*at, xtfpga::DEVICES, (DEVICES, 0), false));
    b.enter(DEVICES, &format!("{UNATTACHED}/xtfpga.io[0]"));

    // It is no device for those who look from outside.
    let made = Made::of::<xtfpga::XtFpga>(xtfpga::Setup { frequency: core.frequency, order })?;
    let machine = b.made.machine.clone();
    let slot = machine.add("xtfpga", made)?;
    machine.place(&slot, 0, Some((DEVICES, FPGA)));
    machine.rank(&slot, 1, crate::small::UNDER);
    machine.place(&slot, 1, Some((DEVICES, 0)));
    b.region(UNATTACHED, "xtfpga.fpga", FPGA, 0x10000, 0);

    let path = b.next();
    let port = serial_mm::Setup { regshift: 2, order, port: serial::Setup::default() };
    let own = || [("baudbase", Value::Number("uint32", 115_200)), ("wakeup", Value::Yes(false)), ("chardev", Value::Text("str", String::new()))];
    let [speed, wakes, other] = own();
    // 0 is the order of the processor.
    let values = [("regshift", Value::Number("uint8", 2)), ("endianness", Value::Number("uint8", 0)), speed, wakes, other];
    let slot = b.chip(&path, Made::of::<serial_mm::SerialMm>(port)?, serial_mm::KIND.name, &[Some(SERIAL)], values)?;
    b.thing(format!("{path}/serial"), "serial", Build::on("", own()));
    b.interrupt_apart(&slot, 0, 0, SERIAL_LINE);
    b.made.serials.push(slot);
    Ok(b.done())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Reset;

    fn all() -> impl Iterator<Item = &'static &'static Board> {
        board::BOARDS.iter().filter(|b| b.is_of("xtensa") || b.is_of("xtensaeb"))
    }

    #[test]
    fn each_board_has_its_memory_and_its_devices() {
        assert_eq!(all().count(), 18);
        for b in all() {
            let of = &b.on[0];
            let w = Wanted { program: of.program, memory: b.memory, held: true, ..Wanted::default() };
            let m = b.made(&w).unwrap();
            m.machine.reset_all(Reset::On);
            let mut door = m.machine.door();
            assert_eq!((m.processors.len(), m.serials.len()), (1, usize::from(b.name != "sim")), "{}", b.name);
            let model = of.cpu.strip_suffix("-xtensa-cpu").unwrap();
            let core = CORES.iter().find(|c| c.name == model).unwrap();
            for at in [core.ram, core.ram + b.memory - 1, core.rom.0, core.rom.0 + core.rom.1 - 1] {
                door.write(Space::MEMORY, at, &[0x5a]);
                let mut one = [0];
                door.read(Space::MEMORY, at, &mut one);
                assert_eq!(one[0], 0x5a, "{} {at:#x}", b.name);
            }
            if b.name == "sim" {
                continue;
            }
            let places: &[u64] = if b.name.ends_with("-nommu") { &IO_NOMMU } else { &IO };
            for io in places {
                let mut get = |at| {
                    let mut four = [0xee; 4];
                    door.read(Space::MEMORY, io + at, &mut four);
                    of.order.number(&four)
                };
                // Its date, how quick it is, nobody, and the state of the port.
                assert_eq!([FPGA, FPGA + 4, 0, xtfpga::DEVICES - 4, SERIAL + 5 * 4].map(&mut get), [0x0927_2011, core.frequency.into(), 0, 0, 0x60], "{} {io:#x}", b.name);
            }
        }
    }

    #[test]
    fn what_it_has_not_is_refused() {
        let lx60 = all().find(|b| b.name == "lx60" && b.is_of("xtensa")).unwrap();
        let w = Wanted { program: "xtensa", memory: 64 << 20, held: true, ..Wanted::default() };
        for model in MODELS {
            assert!(lx60.made(&Wanted { cpu: Some(model.to_string()), ..w.clone() }).is_ok(), "{model}");
        }
        for bad in [Wanted { cpus: 2, ..w.clone() }, Wanted { cpus: 33, ..w.clone() }, Wanted { cpu: Some("fsf".into()), ..w.clone() }, Wanted { memory: 0xf000_0001, ..w.clone() }] {
            assert!(lx60.made(&bad).is_err());
        }
    }
}
