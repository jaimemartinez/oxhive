// Spec: docs/engine-specs/openrisc.md
//! The boards of OpenRISC.
//!
//! **Not done**: the board `virt`, the network card, and what is put in the memory for `-kernel` and `-initrd` with the tree that tells it what there is; it waits for the processor, and until then it is refused.
use crate::board::{self, Board, On, Value, Wanted};
use crate::small::Build;
use oxhive_engine_base::{Made, Order, Part, Refused};
use oxhive_engine_chips::{or1k_ompic, serial, serial_mm};

const ON: On = On { program: "or1k", cpu: "or1200-or1k-cpu", order: Order::Big, usual: false };
const MODELS: &[&str] = &["or1200", "any"];

pub static SIM: Board = Board { name: "or1k-sim", about: "or1k simulation", on: &[On { usual: true, ..ON }], models: MODELS, cpus: 4, make: sim, ..Board::PLAIN };

const SERIALS: u64 = 0x9000_0000;
const CALLS: u64 = 0x9800_0000;
/// The lines of the processor.
const CALLS_LINE: u16 = 1;
const SERIALS_LINE: u16 = 2;
/// All that is not memory is from here on.
const DEVICES: u64 = SERIALS;

/// The memory, the processors and how they call each other.
fn begin(w: &Wanted) -> Result<Build, Refused> {
    if w.kernel.is_some() {
        return Err(Refused::new("-kernel: this board cannot be given one yet"));
    }
    if w.memory > DEVICES {
        return Err(Refused::new(format!("there is room for {} MiB of memory, and no more", DEVICES >> 20)));
    }
    let mut b = Build::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }], w.held)?;
    let model = w.cpu.as_deref().and_then(|c| c.split(',').next()).unwrap_or("or1200");
    for _ in 0..w.cpus {
        let path = b.next();
        b.processor(&path, model, "or1k", ("IRQ", 32), &[]);
    }
    b.region(crate::small::UNATTACHED, "openrisc.ram", 0, w.memory, 0);
    if w.cpus > 1 {
        let path = b.next();
        let made = Made::of::<or1k_ompic::Ompic>(or1k_ompic::Setup { cpus: w.cpus })?;
        let slot = b.chip(&path, made, or1k_ompic::KIND.name, &[Some(CALLS)], [("num-cpus", Value::Number("uint32", w.cpus.into()))])?;
        for (line, n) in (0..).zip(0..w.cpus as usize) {
            b.interrupt(&slot, line, n, CALLS_LINE);
        }
    }
    Ok(b)
}

/// One of the serial ports.
fn serial(b: &mut Build, n: u64) -> Result<(), Refused> {
    let path = b.next();
    let setup = serial_mm::Setup { regshift: 0, order: Order::Big, port: serial::Setup::default() };
    let values = [
        ("regshift", Value::Number("uint8", 0)),
        ("endianness", Value::Number("uint8", 1)),
        ("baudbase", Value::Number("uint32", 115_200)),
        ("wakeup", Value::Yes(false)),
        ("chardev", Value::Text("str", String::new())),
    ];
    let slot = b.chip(&path, Made::of::<serial_mm::SerialMm>(setup)?, serial_mm::KIND.name, &[Some(SERIALS + 0x100 * n)], values)?;
    // The port itself, without what puts it in the memory.
    let port = Build::on("", [("baudbase", Value::Number("uint32", 115_200)), ("wakeup", Value::Yes(false)), ("chardev", Value::Text("str", String::new()))]);
    b.thing(format!("{path}/serial"), "serial", port);
    for cpu in 0..b.made.processors.len() {
        b.interrupt(&slot, 0, cpu, SERIALS_LINE);
    }
    b.made.serials.push(slot);
    Ok(())
}

fn sim(w: &Wanted) -> Result<board::Made, Refused> {
    let mut b = begin(w)?;
    (0..4).try_for_each(|n| serial(&mut b, n))?;
    Ok(b.done())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Reset, Space};

    #[test]
    fn it_has_its_memory_its_ports_and_its_calls() {
        for cpus in 1..=4 {
            let m = SIM.made(&Wanted { program: "or1k", cpus, held: true, ..Wanted::default() }).unwrap();
            m.machine.reset_all(Reset::On);
            assert_eq!((m.serials.len(), m.processors.len()), (4, cpus as usize));
            let mut door = m.machine.door();
            let mut b = [0; 4];
            // The end of the memory, and the scratch register of each port.
            door.write(Space::MEMORY, (128 << 20) - 4, &[1, 2, 3, 4]);
            door.read(Space::MEMORY, (128 << 20) - 4, &mut b);
            assert_eq!(b, [1, 2, 3, 4]);
            for n in 0..4 {
                door.write(Space::MEMORY, SERIALS + 0x100 * n + 7, &[0x50 + n as u8]);
            }
            for n in 0..4 {
                door.read(Space::MEMORY, SERIALS + 0x100 * n + 7, &mut b[..1]);
                assert_eq!(b[0], 0x50 + n as u8);
            }
            // The first processor calls the last one.
            door.write(Space::MEMORY, CALLS, &(1_u32 << 30 | (cpus - 1) << 16 | 9).to_be_bytes());
            door.read(Space::MEMORY, CALLS + u64::from(8 * (cpus - 1) + 4), &mut b);
            assert_eq!(u32::from_be_bytes(b), if cpus > 1 { 1 << 30 | 9 } else { 0 });
            // Each one hears its calls and the four ports.
            for (n, p) in m.processors.iter().enumerate() {
                let to = |line| p.lines.iter().filter(|l| l.2 == line).count();
                assert_eq!((to(CALLS_LINE), to(SERIALS_LINE)), (usize::from(cpus > 1), 4), "{n}");
            }
        }
        assert!(SIM.made(&Wanted { cpus: 5, ..Wanted::default() }).is_err());
        assert!(SIM.made(&Wanted { memory: DEVICES + 1, ..Wanted::default() }).is_err());
    }
}
