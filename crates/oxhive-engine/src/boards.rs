// Own
//! The machines that can be asked for. One more is one more line in `BOARDS`.
use oxhive_engine_base::{Machine, Memory, Order, Part, Refused, Setup, Sink};
use crate::linux::Linux;
use oxhive_engine_boards::Pc;
use std::sync::Arc;

/// What a person asks of any machine.
#[derive(Clone, Debug, Default)]
pub struct Wanted {
    /// In bytes. `None` if nothing was said.
    pub memory: Option<u64>,
    /// Its clock is moved by a test.
    pub held: bool,
    /// How many processors.
    pub cpus: u32,
    /// The program that is run first.
    pub firmware: Vec<u8>,
    /// How many serial ports.
    pub serials: Option<usize>,
    pub smm: Option<bool>,
    /// No more memory than this under 4 GiB.
    pub most_below: Option<u64>,
    /// A kernel that begins without firmware.
    pub linux: Option<Linux>,
}

/// A machine as its board leaves it.
pub struct Made {
    pub machine: Arc<Machine>,
    /// If it is a PC, that takes more devices.
    pub pc: Option<Pc>,
}
impl From<Arc<Machine>> for Made {
    fn from(machine: Arc<Machine>) -> Made {
        Made { machine, pc: None }
    }
}

/// When the kernel has the controllers of interrupts: asked for with the machine that has just been made, it gives where their lines go, each one by its number. Without it the board puts controllers of ours.
pub type Kernel<'a> = Option<&'a dyn Fn(&Arc<Machine>) -> Result<Arc<dyn Sink>, Refused>>;

pub struct Board {
    pub name: &'static str,
    pub order: Order,
    /// The machine with its devices joined and in their places. The first reset and the processors come after it.
    pub make: fn(&Wanted, Kernel<'_>) -> Result<Made, Refused>,
}

pub static BOARDS: &[Board] = &[
    Board { name: "none", order: Order::Little, make: none },
    Board { name: "q35", order: Order::Little, make: q35 },
    Board { name: "pc", order: Order::Little, make: i440fx },
];

/// The two PCs, with 128 MiB if nothing was said.
fn q35(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    pc(oxhive_engine_boards::q35, w, kernel)
}
fn i440fx(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    pc(oxhive_engine_boards::i440fx, w, kernel)
}
fn pc(make: fn(oxhive_engine_boards::Wanted) -> Result<Pc, Refused>, w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    let part = Part { start: 0, len: w.memory.unwrap_or(128 << 20), file: None, read_only: false };
    let pc = make(oxhive_engine_boards::Wanted {
        memory: vec![part],
        most_below: w.most_below,
        firmware: w.firmware.clone(),
        serials: w.serials.unwrap_or(1),
        smm: w.smm.unwrap_or(true),
        cpus: w.cpus,
        kernel: kernel.is_some(),
        held: w.held,
    })?;
    if let Some(kernel) = kernel {
        pc.interrupts(kernel(&pc.machine)?);
    }
    Ok(Made { machine: pc.machine.clone(), pc: Some(pc) })
}

/// Memory if it is asked for, and nothing else.
fn none(w: &Wanted, _: Kernel<'_>) -> Result<Made, Refused> {
    if w.cpus > 1 {
        return Err(Refused::new(format!("Invalid SMP CPUs {}. The max CPUs supported by machine 'none' is 1", w.cpus)));
    }
    let parts = w.memory.filter(|m| *m > 0).map(|len| Part { start: 0, len, file: None, read_only: false });
    Ok(Machine::new(Setup { memory: Memory::new(parts.into_iter().collect())?, held: w.held, nobody_in_ports: 0xff, nobody: 0 }).into())
}
