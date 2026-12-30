// Own
//! Runs the instructions of another processor in this one. What it is and why it is so is in docs/TRANSLATION.md; how to write an architecture, in README.md.
#![deny(unsafe_code)]

pub mod ir;
pub mod state;

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod engine;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub mod machine;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod memory;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod places;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub mod signal;
pub mod table;
pub mod watch;
pub mod x64;

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub use engine::{Code, Counts, Engine, Limits, Thread, copy};
pub use x64::Homes;

/// An architecture: how its registers are kept, and what each of its instructions does.
pub trait Guest: Send + Sync + 'static {
    const HOMES: Homes;
    /// What is not a number has no sign when an operation makes it, and x86 gives it one. With this, the operations that are not valid are not masked in the state, and who sees them turns the sign: all the others cost nothing.
    const POSITIVE: bool = false;

    /// Whether it is that of a whole machine ([`machine::Machine`]), with pages of its own, and not that of a program.
    const WHOLE: bool = false;

    /// Whether some instructions are left half way for [`Guest::exact`], with [`ir::Op::Must`] and the like.
    const BY_HAND: bool = Self::POSITIVE;

    /// Does the instruction at `pc` of the state by itself, and leaves there the next one. Only for those that asked for it, with an operation or [`ir::Why::Exact`]. Whether all that was translated is not good any more.
    fn exact(&self, _: &mut state::State, _code: &[u8]) -> bool {
        false
    }

    /// Says to `b` what the instruction at `pc` does. `code` has up to 16 bytes from there on, fewer if what follows cannot be executed.
    fn one(&self, b: &mut ir::Build, pc: u64, code: &[u8]) -> Step;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// So many bytes, and the next one follows.
    Next(u8),
    /// The block ends here: `b.end` says how.
    End(u8),
    /// Its bytes are not all there.
    Short,
}
