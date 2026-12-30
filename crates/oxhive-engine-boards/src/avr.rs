// Spec: docs/engine-specs/avr.md
// Public: data sheets of ATmega168, ATmega328P and ATmega640/1280/1281/2560/2561
//! The four Arduino boards. All that they have is in their chip: a processor, its memory, serial ports and clocks.
//!
//! **Not done**, and there only by their name: the clocks of 8 bits, the pins, the converter, SPI, TWI, the kept memory, the outer memory and the watchdog.
use crate::board::{self, Board, Firmware, On, Processor, Value, Wanted};
use crate::program;
use crate::small::{Build, UNATTACHED, UNDER};
use oxhive_engine_base::{Made, Order, Part, Refused, Slot};
use oxhive_engine_chips::{avr_power, avr_timer16, avr_usart};
use std::sync::Arc;

/// Where the processor sees its data. What it sees as program begins at 0.
const DATA: u64 = 0x80_0000;
/// The crystal of the board.
const SPEED: u64 = 16_000_000;
/// AVR, as an ELF file says it.
const AVR: u16 = 83;
/// The kinds of processor that such a file can say (`EF_AVR_MACH`).
const KINDS: [u32; 18] = [1, 2, 25, 3, 31, 35, 4, 5, 51, 6, 100, 101, 102, 103, 104, 105, 106, 107];

struct Chip {
    name: &'static str,
    model: &'static str,
    /// Its kind of processor, as an ELF file says it.
    kind: u32,
    flash: u64,
    ram: u64,
    /// It has the parts of the larger ones.
    big: bool,
}
static DUEMILANOVE: Chip = Chip { name: "ATmega168", model: "avr5", kind: 5, flash: 16 << 10, ram: 1 << 10, big: false };
static UNO: Chip = Chip { name: "ATmega328", model: "avr5", kind: 5, flash: 32 << 10, ram: 2 << 10, big: false };
static MEGA: Chip = Chip { name: "ATmega1280", model: "avr51", kind: 51, flash: 128 << 10, ram: 8 << 10, big: true };
static MEGA_2560: Chip = Chip { name: "ATmega2560", model: "avr6", kind: 6, flash: 256 << 10, ram: 8 << 10, big: true };

const fn on(cpu: &'static str) -> [On; 1] {
    [On { program: "avr", cpu, order: Order::Little, usual: false }]
}
static AVR5: [On; 1] = on("avr5-avr-cpu");
static AVR51: [On; 1] = on("avr51-avr-cpu");
static AVR6: [On; 1] = on("avr6-avr-cpu");
/// How much memory is asked for changes nothing: it is in the chip.
pub static BOARDS: [Board; 4] = [
    Board { name: "arduino-duemilanove", aliases: &["2009"], about: "Arduino Duemilanove (ATmega168)", on: &AVR5, make: |w| make(&DUEMILANOVE, w), ..Board::PLAIN },
    Board { name: "arduino-uno", aliases: &["uno"], about: "Arduino UNO (ATmega328P)", on: &AVR5, make: |w| make(&UNO, w), ..Board::PLAIN },
    Board { name: "arduino-mega", aliases: &["mega"], about: "Arduino Mega (ATmega1280)", on: &AVR51, make: |w| make(&MEGA, w), ..Board::PLAIN },
    Board { name: "arduino-mega-2560-v3", aliases: &["mega2560"], about: "Arduino Mega 2560 (ATmega2560)", on: &AVR6, make: |w| make(&MEGA_2560, w), ..Board::PLAIN },
];
/// The longest file of a program: one for its chip has 256 KiB, and an ELF one may have besides what serves to look for faults.
const FILE: u64 = 16 << 20;

fn make(chip: &Chip, w: &Wanted) -> Result<board::Made, Refused> {
    match &w.firmware {
        Firmware::Usual | Firmware::Nothing => avr(chip, None, w.held),
        Firmware::Given(file) => avr(chip, Some(&program::whole(file.as_ref(), FILE)?), w.held),
    }
}

/// `saves` is which bit of which saving register turns it off; `irq`, the number of its first interrupt in the data sheet of the larger ones.
struct Serial {
    saves: (usize, u16),
    at: u64,
    irq: u16,
}
struct Clock {
    name: u8,
    saves: (usize, u16),
    /// Its registers, what is asked for, and what happened.
    at: [u64; 3],
    irq: u16,
}
const SERIALS: [Serial; 4] = [Serial { saves: (0, 1), at: 0xc0, irq: 26 }, Serial { saves: (1, 0), at: 0xc8, irq: 37 }, Serial { saves: (1, 1), at: 0xd0, irq: 52 }, Serial { saves: (1, 2), at: 0x130, irq: 55 }];
const CLOCKS: [Clock; 4] = [
    Clock { name: 1, saves: (0, 3), at: [0x80, 0x6f, 0x36], irq: 17 },
    Clock { name: 3, saves: (1, 3), at: [0x90, 0x71, 0x38], irq: 32 },
    Clock { name: 4, saves: (1, 4), at: [0xa0, 0x72, 0x39], irq: 42 },
    Clock { name: 5, saves: (1, 5), at: [0x120, 0x73, 0x3a], irq: 47 },
];
/// In the small ones, the first interrupt of the serial port, and those of the clock: they have no third place to compare with.
const SMALL_SERIAL: u16 = 19;
const SMALL_CLOCK: [Option<u16>; 5] = [Some(11), Some(12), Some(13), None, Some(14)];
const PINS: [(char, u64); 11] = [('a', 0x20), ('b', 0x23), ('c', 0x26), ('d', 0x29), ('e', 0x2c), ('f', 0x2f), ('g', 0x32), ('h', 0x100), ('j', 0x103), ('k', 0x106), ('l', 0x109)];

/// `file` is what the program memory has: ELF, or its bytes from 0 on.
fn avr(chip: &Chip, file: Option<&[u8]>, held: bool) -> Result<board::Made, Refused> {
    let ram = DATA + if chip.big { 0x200 } else { 0x100 };
    let mut b = Build::new(vec![Part { start: ram, len: chip.ram, file: None, read_only: false }], held)?;
    b.thing("/machine/mcu", chip.name, Build::device([("xtal-frequency-hz", Value::Number("uint64", SPEED))]));
    processor(&mut b, chip, ram);
    load(&mut b, chip, ram, file)?;
    b.region("/machine/mcu", "flash", 0, chip.flash, 0);
    b.region("/machine/mcu", "sram", ram, chip.ram, 0);

    b.absent("I/O", DATA, ram - DATA, -1234)?;
    let mut powers = Vec::new();
    for n in 0..=u64::from(chip.big) {
        powers.push(b.plain(&format!("/machine/mcu/power{n}"), &avr_power::KIND, &[Some(DATA + 0x64 + n)], [])?);
    }
    let saves = |b: &mut Build, (register, bit): (usize, u16), slot: &Arc<Slot>| {
        if let Some(p) = powers.get(register) {
            b.join(p, bit, slot, 0);
        }
    };
    for (name, at) in PINS {
        if chip.big || matches!(name, 'b'..='d') {
            b.absent(&format!("atmega-gpio-{name}"), DATA + at, 3, UNDER)?;
        }
    }
    let has = if chip.big { 4 } else { 1 };
    for (n, s) in SERIALS.iter().enumerate().take(has) {
        let slot = b.plain(&format!("/machine/mcu/usart{n}"), &avr_usart::KIND, &[Some(DATA + s.at)], [("chardev", Value::Text("str", String::new()))])?;
        saves(&mut b, s.saves, &slot);
        let first = if chip.big { s.irq } else { SMALL_SERIAL };
        for line in 0..3 {
            b.interrupt(&slot, line, 0, first - 1 + line);
        }
        b.made.serials.push(slot);
    }
    clock_of_8(&mut b, [0x44, 0x6e, 0x35])?;
    for c in CLOCKS.iter().take(has) {
        let made = Made::of::<avr_timer16::Timer>(avr_timer16::Setup { frequency: SPEED })?;
        let values = [("id", Value::Number("uint8", 0)), ("cpu-frequency-hz", Value::Number("uint64", SPEED))];
        let slot = b.chip(&format!("/machine/mcu/timer{}", c.name), made, avr_timer16::KIND.name, &c.at.map(|at| Some(DATA + at)), values)?;
        saves(&mut b, c.saves, &slot);
        for (line, small) in (0..).zip(SMALL_CLOCK) {
            if let Some(irq) = if chip.big { Some(c.irq + line) } else { small } {
                b.interrupt(&slot, line, 0, irq - 1);
            }
        }
    }
    clock_of_8(&mut b, [0xb0, 0x70, 0x37])?;
    for (name, at, size) in [("avr-twi", 0xb8, 6), ("avr-adc", 0x78, 8), ("avr-ext-mem-ctrl", 0x74, 2), ("avr-watchdog", 0x60, 1), ("avr-spi", 0x4c, 3), ("avr-eeprom", 0x3f, 3)] {
        b.absent(name, DATA + at, size, UNDER)?;
    }
    Ok(b.made)
}

fn clock_of_8(b: &mut Build, at: [u64; 3]) -> Result<(), Refused> {
    for ((name, size), at) in [("avr-timer8", 5), ("avr-timer8-intmask", 1), ("avr-timer8-intflag", 1)].into_iter().zip(at) {
        b.absent(name, DATA + at, size, UNDER)?;
    }
    Ok(())
}

fn processor(b: &mut Build, chip: &Chip, ram: u64) {
    let path = "/machine/mcu/cpu";
    // The stack goes down from the last byte of the memory.
    let last = ram - DATA + chip.ram - 1;
    let values = [("memory", Value::Link("memory-region", format!("{UNATTACHED}/system[0]"))), ("start-powered-off", Value::Yes(false)), ("init-sp", Value::Number("uint32", last))];
    b.thing(path, format!("{}-avr-cpu", chip.model), Build::device(values));
    for n in 0..64 {
        b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
    }
    b.made.processors.push(Processor { path: path.into(), model: chip.model.into(), options: vec![("init-sp", last)], ..Processor::default() });
}

/// Puts the program in its memory.
fn load(b: &mut Build, chip: &Chip, ram: u64, file: Option<&[u8]>) -> Result<(), Refused> {
    let Some(file) = file else { return b.rom(0, chip.flash, &[]) };
    if !program::is_elf(file) {
        return b.rom(0, chip.flash, &[(0, file)]);
    }
    let e = program::elf(file)?;
    if e.machine != AVR || e.order != Order::Little || e.wide {
        return Err(Refused::new("the program is of another processor, and this one is AVR"));
    }
    if e.entry != 0 {
        return Err(Refused::new(format!("the program begins at {:#x}, and this processor always at 0", e.entry)));
    }
    let kind = e.flags & 0x7f;
    if !KINDS.contains(&kind) {
        eprintln!("the program does not say for which AVR it is: it is taken as one for {}", chip.model);
    } else if kind != chip.kind {
        return Err(Refused::new(format!("the program is for avr{kind}, and the processor of an {} is {}", chip.name, chip.model)));
    }
    let mut flash = Vec::new();
    for p in &e.pieces {
        if p.at < DATA {
            // The zeros after it are already there.
            flash.push((p.at, p.bytes));
            if p.at + p.len > chip.flash {
                return Err(Refused::new(format!("the program goes up to {:#x}, and the {} has {} bytes for it", p.at + p.len, chip.name, chip.flash)));
            }
        } else if p.at >= ram && p.at + p.len <= ram + chip.ram {
            // The guest writes there, so it is put again at each reset. It fits, so its length is a small number.
            let mut all = p.bytes.to_vec();
            all.resize(p.len as usize, 0);
            b.made.begins.push((p.at, all.into()));
        } else {
            return Err(Refused::new(format!("{} bytes of the program at {:#x} do not fit in the memory", p.len, p.at)));
        }
    }
    b.rom(0, chip.flash, &flash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::tests::made;
    use oxhive_engine_base::{Machine, Reset, Space};

    const ALL: [&Chip; 4] = [&DUEMILANOVE, &UNO, &MEGA, &MEGA_2560];

    fn get(m: &Arc<Machine>, at: u64) -> u8 {
        let mut b = [0xee];
        m.door().read(Space::MEMORY, at, &mut b);
        b[0]
    }
    fn set(m: &Arc<Machine>, at: u64, value: u8) {
        m.door().write(Space::MEMORY, at, &[value]);
    }

    #[test]
    fn each_board_has_its_memory_and_its_registers() {
        for chip in ALL {
            let s = avr(chip, Some(&[1, 2, 3]), true).unwrap();
            let m = &s.machine;
            m.reset_all(Reset::On);
            // The program, the end of its memory, and the serial port.
            assert_eq!([0, 2, chip.flash - 1, DATA + 0xc0, DATA + 0xc2].map(|at| get(m, at)), [1, 3, 0, 0x20, 6], "{}", chip.name);
            let ram = DATA + if chip.big { 0x200 } else { 0x100 };
            for (at, stays) in [(0, false), (chip.flash - 1, false), (ram, true), (ram + chip.ram - 1, true), (ram + chip.ram, false)] {
                set(m, at, 0x5a);
                assert_eq!(get(m, at) == 0x5a, stays, "{} {at:#x}", chip.name);
            }
            assert_eq!(s.serials.len(), if chip.big { 4 } else { 1 });
        }
    }

    #[test]
    fn a_program_is_of_its_chip() {
        let elf = |machine, flags, entry| made(Order::Little, machine, flags, entry, &[(0, b"abcd", 4), (0x80_0100, b"xy", 10)]);
        let s = avr(&UNO, Some(&elf(83, 0x85, 0)), true).unwrap();
        assert_eq!([0, 1, 2, 3].map(|at| get(&s.machine, at)), *b"abcd");
        assert_eq!(s.begins, [(0x80_0100, b"xy\0\0\0\0\0\0\0\0"[..].into())]);
        assert!(avr(&UNO, Some(&elf(83, 0, 0)), true).is_ok());
        let one = |order, at, bytes, len| made(order, 83, 5, 0, &[(at, bytes, len)]);
        let little = Order::Little;
        for bad in [elf(62, 5, 0), elf(83, 6, 0), elf(83, 5, 2), one(Order::Big, 0, b"a", 1), one(little, 0x7fff, b"ab", 2), one(little, 0x7fff, b"a", 2), one(little, 0x80_08ff, b"a", 2), one(little, 0x80_00ff, b"a", 1), one(little, u32::MAX, b"a", 1)] {
            assert!(avr(&UNO, Some(&bad), true).is_err());
        }
        assert!(avr(&UNO, Some(&vec![0; (32 << 10) + 1]), true).is_err() && avr(&UNO, Some(&vec![0; 32 << 10]), true).is_ok());
    }

    #[test]
    fn the_program_offers_them_and_puts_the_file_that_is_given() {
        let file: Vec<u8> = vec![7; 300];
        for b in &BOARDS {
            assert!(board::BOARDS.iter().any(|o| o.name == b.name) && b.is_of("avr") && !b.is_of("x86_64"));
            let w = |firmware| Wanted { program: "avr", firmware, held: true, ..Wanted::default() };
            assert_eq!(get(&b.made(&w(Firmware::Given(Arc::new(file.clone())))).unwrap().machine, 299), 7, "{}", b.name);
            assert_eq!(get(&b.made(&w(Firmware::Usual)).unwrap().machine, 299), 0);
            let long: Vec<u8> = vec![0; FILE as usize + 1];
            assert!(b.made(&w(Firmware::Given(Arc::new(long)))).is_err());
            assert!(b.made(&Wanted { cpus: 2, ..w(Firmware::Usual) }).is_err());
        }
    }

    #[test]
    fn saving_turns_its_part_off() {
        let s = avr(&MEGA_2560, None, true).unwrap();
        s.machine.reset_all(Reset::On);
        let state = || [0xc0, 0xc8, 0xd0, 0x130].map(|at| get(&s.machine, DATA + at));
        assert_eq!(state(), [0x20; 4]);
        set(&s.machine, DATA + 0x64, 0x02);
        set(&s.machine, DATA + 0x65, 0x04);
        assert_eq!(state(), [0, 0x20, 0x20, 0]);
    }

    #[test]
    fn each_thing_has_one_name_and_its_place() {
        for chip in ALL {
            let s = avr(chip, None, true).unwrap();
            let paths: Vec<&str> = s.things.iter().map(|t| t.path.as_str()).collect();
            for (n, path) in paths.iter().enumerate() {
                assert!(!paths[..n].contains(path), "{path} is twice");
                let (above, _) = path.rsplit_once('/').unwrap();
                assert!(["/machine", UNATTACHED].contains(&above) || paths[..n].contains(&above), "{path} has nobody above");
            }
            // Three of each serial port and five of each clock, or four in the small ones.
            assert_eq!(s.processors[0].lines.len(), if chip.big { 4 * 8 } else { 7 });
            assert!(s.processors[0].lines.iter().all(|l| l.2 < 64));
        }
    }
}
