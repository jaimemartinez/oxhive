// Own
//! The machines that can be asked for. One more is one more line in `BOARDS`.
use oxhive_engine_base::{Machine, Memory, Order, Part, Refused, Setup, Sink};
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
}

/// When the kernel has the controllers of interrupts: asked for with the machine that has just been made, it gives where their lines go, each one by its number. Without it the board puts controllers of ours.
pub type Kernel<'a> = Option<&'a dyn Fn(&Arc<Machine>) -> Result<Arc<dyn Sink>, Refused>>;

pub struct Board {
    pub name: &'static str,
    pub order: Order,
    /// The machine with its devices joined and in their places. The first reset and the processors come after it.
    pub make: fn(&Wanted, Kernel<'_>) -> Result<Arc<Machine>, Refused>,
}

pub static BOARDS: &[Board] = &[Board { name: "none", order: Order::Little, make: none }];

/// Memory if it is asked for, and nothing else.
fn none(w: &Wanted, _: Kernel<'_>) -> Result<Arc<Machine>, Refused> {
    let parts = w.memory.filter(|m| *m > 0).map(|len| Part { start: 0, len, file: None, read_only: false });
    Ok(Machine::new(Setup { memory: Memory::new(parts.into_iter().collect())?, held: w.held, nobody_in_ports: 0xff, nobody: 0 }))
}
