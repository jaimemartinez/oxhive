// From: hw/ppc/virtex_ml507.c
// Public: Xilinx, UG347 "ML505/ML506/ML507 Evaluation Platform User Guide"
//
// Release 10.0.16 of QEMU.
//
// Model of Xilinx Virtex5 ML507 PPC-440 refdesign.
//
// Copyright (c) 2010 Edgar E. Iglesias.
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
//! `virtex-ml507`: a board of Xilinx with a 440 inside of its chip, a flash, a serial port and two timers.
use crate::board::{self, Board, Contents, On, Processor, Value, Wanted};
use crate::ppc4xx::DEVICE_CONTROL;
use crate::small::Build;
use oxhive_engine_base::{Made, Memory, Order, Part, Refused, Space};
use oxhive_engine_boot::flash::{Chips, Flash, Seen, Setup as FlashSetup};
use oxhive_engine_chips::ppc_uic::{self, PpcUic};
use oxhive_engine_chips::serial_mm::{SerialMm, Setup as SerialSetup};
use oxhive_engine_chips::xps_intc::{self, XpsIntc};
use oxhive_engine_chips::xps_timer::{self, XpsTimer};
use oxhive_engine_chips::serial;

pub static VIRTEX_ML507: Board = Board {
    name: "virtex-ml507",
    about: "Xilinx Virtex ML507 reference design",
    on: &[
        On { program: "ppc", cpu: "440-xilinx-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "440-xilinx-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    ram: Some("ram"),
    make,
    ..Board::PLAIN
};

mod map {
    pub const INTC: u64 = 0x8180_0000;
    pub const TIMER: u64 = 0x83c0_0000;
    pub const SERIAL: u64 = 0x83e0_1003;
    pub const FLASH: u64 = 0xfc00_0000;
}
const FLASH_LEN: u64 = 16 << 20;
/// Bytes of one of its blocks.
const BLOCK: u32 = 64 << 10;
/// Where what the flash holds is kept.
const FLASH: Space = Space(6);
const TIMER_IRQ: u16 = 3;
const SERIAL_IRQ: u16 = 9;
/// Where the controller of device control is, for a processor that looks for it: nothing enters it in this board.
const UIC: u64 = 0xc0;

fn make(w: &Wanted) -> Result<board::Made, Refused> {
    if w.kernel.is_some() {
        return Err(Refused::new("-kernel is not there yet in this board"));
    }
    let mut b = Build::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }], w.held)?;
    let machine = b.made.machine.clone();
    let number = |kind, n: u64| Value::Number(kind, n);

    let model = w.cpu.clone().unwrap_or_else(|| "440-xilinx".into());
    let kind = format!("{}-{}-cpu", model.split(',').next().unwrap_or_default(), if w.program == "ppc" { "powerpc" } else { "powerpc64" });
    let path = b.unnamed();
    b.thing(&path, kind, Build::device([]));
    for n in 0..7 {
        b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
    }
    b.made.processors.push(Processor { path, model, options: Vec::new(), lines: Vec::new() });

    let path = b.unnamed();
    let uic = b.chip(&path, Made::of::<PpcUic>(ppc_uic::Setup { vectors: true })?, "ppc-uic", &[], [("dcr-base", number("uint32", UIC)), ("use-vectors", Value::Yes(true))])?;
    machine.place(&uic, 0, Some((DEVICE_CONTROL, UIC * 4)));

    let path = b.unnamed();
    let (contents, writable) = match w.flashes.first().and_then(Option::as_ref) {
        Some(Contents { memory, len: FLASH_LEN, writable }) => (memory.clone(), *writable),
        Some(c) => return Err(Refused::new(format!("device 'cfi.pflash01' requires {FLASH_LEN} bytes, pflash0 block backend provides {} bytes", c.len))),
        // Without a drive it has zeros, and what is written lasts as long as the machine.
        None => (Memory::new(vec![Part { start: 0, len: FLASH_LEN, file: None, read_only: false }])?, true),
    };
    machine.set_memory_of(FLASH, contents.clone());
    let orders = Some(Seen { space: Space::MEMORY, at: map::FLASH, rank: 0 });
    let setup = FlashSetup { contents, space: FLASH, len: FLASH_LEN as u32, writable, chips: Chips::Alone { block: BLOCK }, orders, reads: None };
    let values = [
        ("num-blocks", number("uint32", FLASH_LEN / u64::from(BLOCK))),
        ("sector-length", number("uint64", BLOCK.into())),
        ("width", number("uint8", 1)),
        ("big-endian", Value::Yes(true)),
        ("id0", number("uint16", 0x89)),
        ("id1", number("uint16", 0x18)),
        ("name", Value::Text("str", "virtex.flash".into())),
    ];
    let slot = b.chip(&path, Made::of::<Flash>(setup)?, "cfi.pflash01", &[], values)?;
    b.region(&path, "virtex.flash", map::FLASH, FLASH_LEN, 0);
    b.made.flashes.push(slot);

    let path = b.unnamed();
    let intc = b.chip(&path, Made::of::<XpsIntc>(xps_intc::Setup { order: Order::Big, edge: 0 })?, "xlnx.xps-intc", &[Some(map::INTC)], [("kind-of-intr", number("uint32", 0))])?;
    b.interrupt(&intc, 0, 0, 4);

    let path = b.unnamed();
    let setup = SerialSetup { regshift: 2, order: Order::Little, port: serial::Setup::default() };
    let port = b.chip(&path, Made::of::<SerialMm>(setup)?, "serial-mm", &[Some(map::SERIAL)], [("regshift", number("uint8", 2)), ("endianness", number("uint8", 2))])?;
    b.join(&port, 0, &intc, SERIAL_IRQ);
    b.made.serials.push(port);

    let path = b.unnamed();
    let frequency = 62_000_000;
    let timer = b.chip(&path, Made::of::<XpsTimer>(xps_timer::Setup { order: Order::Big, frequency, timers: 2 })?, "xlnx.xps-timer", &[Some(map::TIMER)], [("clock-frequency", number("uint32", frequency.into())), ("one-timer-only", number("uint8", 0))])?;
    b.join(&timer, 0, &intc, TIMER_IRQ);
    Ok(b.made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Reset;

    #[test]
    fn what_is_in_each_place() {
        let made = VIRTEX_ML507.made(&Wanted { program: "ppc", memory: 128 << 20, held: true, ..Wanted::default() }).unwrap();
        made.machine.reset_all(Reset::On);
        let mut door = made.machine.door();
        let mut b = [0; 4];
        // The flash says who made it.
        door.write(Space::MEMORY, map::FLASH, &[0x90]);
        door.read(Space::MEMORY, map::FLASH, &mut b[..1]);
        assert_eq!(b[0], 0x89);
        // The line of the serial port, whose registers are four bytes apart.
        door.read(Space::MEMORY, map::SERIAL + 5 * 4, &mut b[..1]);
        assert_eq!(b[0], 0x60);
        // Its interrupt goes in by its own input.
        door.write(Space::MEMORY, map::INTC + 7 * 4, &3u32.to_be_bytes());
        door.write(Space::MEMORY, map::SERIAL + 4, &[2]);
        door.read(Space::MEMORY, map::INTC, &mut b);
        assert_eq!(u32::from_be_bytes(b), 1 << SERIAL_IRQ);
    }

    #[test]
    fn a_flash_of_another_size_is_refused() {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
        let flashes = vec![Some(Contents { memory, len: 1 << 20, writable: true })];
        let why = VIRTEX_ML507.made(&Wanted { program: "ppc", flashes, ..Wanted::default() }).err().unwrap().to_string();
        assert!(why.contains("requires 16777216 bytes"), "{why}");
    }
}
