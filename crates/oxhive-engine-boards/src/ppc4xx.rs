// Spec: docs/engine-specs/ppc4xx-boards.md
// Public: AMCC, "PowerPC 440EP Embedded Processor User's Manual"
//! The boards with a 4xx PowerPC: `bamboo`, with a 440EP, and `sam460ex`.
//!
//! Its registers of device control are in a space of their own, [`DEVICE_CONTROL`], four bytes for each one: the processor reaches them with its own instructions.
use crate::board::{self, Board, On, Processor, Value, Wanted};
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Made, Memory, Order, Part, Refused, Slot, Space};
use oxhive_engine_chips::ppc_uic::{self, PpcUic};
use oxhive_engine_chips::ppc4xx_sdram::{self, Ppc4xxSdram};
use oxhive_engine_chips::serial::{self, Serial};
use oxhive_engine_pci::host::RAM;
use oxhive_engine_pci::ppc4xx_pci::{self, Ppc4xxPci};
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::sync::Arc;

mod sam460ex;
pub use sam460ex::SAM460EX;

pub const DEVICE_CONTROL: Space = Space(5);

pub static BAMBOO: Board = Board {
    name: "bamboo",
    about: "bamboo",
    on: &[
        On { program: "ppc", cpu: "440epb-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "440epb-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    ram: Some("ppc4xx.sdram"),
    make: bamboo,
    ..Board::PLAIN
};

mod dcr {
    pub const SDRAM: u64 = 0x10;
    pub const UIC: u64 = 0xc0;
}
/// The inputs of the interrupt controller.
mod input {
    pub const SERIAL: [u16; 2] = [0, 1];
    pub const MEMORY: u16 = 14;
    /// The four lines of PCI.
    pub const PCI: [u16; 4] = [28, 27, 26, 25];
}
const SERIAL: [u64; 2] = [0xef60_0300, 0xef60_0400];
/// The interrupts of a processor: the ordinary one and the critical one.
const ORDINARY: u16 = 4;
const CRITICAL: u16 = 3;

/// The only processor.
fn processor(b: &mut Build, w: &Wanted, usual: &str) {
    let model = w.cpu.clone().unwrap_or_else(|| usual.into());
    let kind = format!("{}-{}-cpu", model.split(',').next().unwrap_or_default(), if w.program == "ppc" { "powerpc" } else { "powerpc64" });
    let path = b.unnamed();
    b.thing(&path, kind, Build::device([]));
    for n in 0..7 {
        b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
    }
    b.made.processors.push(Processor { path, model, options: Vec::new(), lines: Vec::new() });
}
/// A controller of interrupts, with its registers at this one of device control.
fn uic(b: &mut Build, at: u64) -> Result<Arc<Slot>, Refused> {
    let path = b.unnamed();
    let uic = b.chip(&path, Made::of::<PpcUic>(ppc_uic::Setup { vectors: true })?, "ppc-uic", &[], [("dcr-base", Value::Number("uint32", at)), ("use-vectors", Value::Yes(true))])?;
    b.made.machine.place(&uic, 0, Some((DEVICE_CONTROL, at * 4)));
    Ok(uic)
}

fn bamboo(w: &Wanted) -> Result<board::Made, Refused> {
    let banks = ppc4xx_sdram::banks(w.memory).ok_or_else(|| {
        let sizes: Vec<String> = ppc4xx_sdram::SIZES.iter().map(|s| (s >> 20).to_string()).collect();
        Refused::new(format!("Invalid SDRAM banks: at most {} banks of {} MiB", ppc4xx_sdram::BANKS, sizes.join(", ")))
    })?;
    if w.kernel.is_some() {
        return Err(Refused::new("-kernel is not there yet in this board"));
    }
    let mut b = Build::new(Vec::new(), w.held)?;
    let machine = b.made.machine.clone();
    // The memory is seen through its controller.
    machine.set_memory_of(RAM, Memory::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }])?);

    processor(&mut b, w, "440epb");
    let uic = uic(&mut b, dcr::UIC)?;
    b.interrupt(&uic, ppc_uic::ORDINARY, 0, ORDINARY);
    b.interrupt(&uic, ppc_uic::CRITICAL, 0, CRITICAL);

    let path = b.unnamed();
    let sdram = b.chip(&path, Made::of::<Ppc4xxSdram>(ppc4xx_sdram::Setup { banks, space: RAM })?, "ppc4xx-sdram-ddr", &[], [("nbanks", Value::Number("uint32", ppc4xx_sdram::BANKS as u64))])?;
    machine.place(&sdram, 0, Some((DEVICE_CONTROL, dcr::SDRAM * 4)));
    b.join(&sdram, 0, &uic, input::MEMORY);

    let host = b.unnamed();
    b.thing(&host, "ppc4xx-pci-host", Build::device([]));
    b.thing(format!("{host}/pci.0"), "PCI", Vec::new());
    let seat = Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };
    let setup = ppc4xx_pci::Setup { config: 0xeec0_0000, registers: 0xef40_0000, ports: 0xe800_0000 };
    let path = b.unnamed();
    let bridge = b.chip(&path, Made::of::<Pci<Ppc4xxPci>>((seat, setup))?, "ppc4xx-host-bridge", &[], [])?;
    let first = crate::pc::line(&bridge.shape().lines_out, "sysbus-irq")?;
    for (n, enters) in (first..).zip(input::PCI) {
        b.join(&bridge, n, &uic, enters);
    }

    for (at, enters) in SERIAL.into_iter().zip(input::SERIAL).take(w.serials.unwrap_or(1)) {
        let path = b.unnamed();
        let made = Made::of::<Serial>(serial::Setup { baudbase: 399_193, ..serial::Setup::default() })?;
        let slot = b.chip(&path, made, "serial-mm", &[Some(at)], [("regshift", Value::Number("uint8", 0)), ("endianness", Value::Number("uint8", 1))])?;
        b.join(&slot, 0, &uic, enters);
        b.made.serials.push(slot);
    }
    b.made.buses = Some(Box::new(Root::new(&machine, &bridge, Link::Pci)?.with_zero().having(seat, &bridge)));
    Ok(b.made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Buses;
    use oxhive_engine_base::{Options, Reset};
    use oxhive_engine_pci::sample;

    fn made(memory: u64) -> board::Made {
        let made = BAMBOO.made(&Wanted { program: "ppc", memory, serials: Some(2), held: true, ..Wanted::default() }).unwrap();
        made.machine.reset_all(Reset::On);
        made
    }

    #[test]
    fn it_answers_as_the_original() {
        crate::said::says(&BAMBOO, &Wanted { program: "ppc", memory: 128 << 20, held: true, ..Wanted::default() }, include_str!("ppc4xx/said/bamboo.txt"));
    }

    #[test]
    fn what_is_in_each_place() {
        let mut made = made(128 << 20);
        let buses: &mut Box<dyn Buses> = made.buses.as_mut().unwrap();
        buses.add("card", &sample::KIND, Options::default()).unwrap();
        made.machine.reset_all(Reset::On);
        let mut door = made.machine.door();
        let mut b = [0; 4];
        // The line of a serial port that is free to send, and the first card, in the slot 1.
        door.read(Space::MEMORY, SERIAL[1] + 5, &mut b[..1]);
        assert_eq!(b[0], 0x60);
        door.write(Space::MEMORY, 0xeec0_0000, &0x8000_0800u32.to_le_bytes());
        door.read(Space::MEMORY, 0xeec0_0004, &mut b);
        assert_eq!(u32::from_le_bytes(b), 0x10ff_1af4);
        door.write(Space::MEMORY, (128 << 20) - 4, &[1, 2, 3, 4]);
        door.read(Space::MEMORY, (128 << 20) - 4, &mut b);
        assert_eq!(b, [1, 2, 3, 4]);
        door.read(Space::MEMORY, 128 << 20, &mut b);
        assert_eq!(b, [0; 4]);
    }

    #[test]
    fn the_interrupts_reach_the_processor() {
        let made = made(4 << 20);
        let mut door = made.machine.door();
        let mut b = [0; 4];
        // Those of the first port are let through, and it says that it can send.
        door.write(DEVICE_CONTROL, (dcr::UIC + 2) * 4, &0x8000_0000u32.to_be_bytes());
        door.write(Space::MEMORY, SERIAL[0] + 1, &[2]);
        door.read(DEVICE_CONTROL, (dcr::UIC + 6) * 4, &mut b);
        assert_eq!(u32::from_be_bytes(b), 0x8000_0000);
        let (uic, line, enters) = &made.processors[0].lines[0];
        assert_eq!((uic.holds().0[usize::from(*line)], *enters), (true, ORDINARY));
    }

    #[test]
    fn memory_that_cannot_be_is_refused() {
        for memory in [2 << 30, 5 << 20, 0] {
            assert!(BAMBOO.made(&Wanted { program: "ppc", memory, ..Wanted::default() }).is_err());
        }
    }
}
