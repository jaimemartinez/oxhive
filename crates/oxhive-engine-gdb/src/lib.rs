// Spec: docs/engine-specs/gdb.md
// Public: GDB's manual, appendix "Remote Protocol"
//! The door of a debugger: what GDB says and hears when it joins a machine. Whoever has the machine gives [`Machine`], and whoever has the socket moves the
//! bytes: nothing here waits, opens anything or has a thread, so a machine that nobody asked to debug has none of it.

pub mod door;
pub mod machine;
pub mod packet;
pub mod place;
#[cfg(any(test, feature = "trials"))]
pub mod trials;
pub mod xml;

pub use door::Door;
pub use machine::{Kind, Machine, Move, Processor, Refused, Stop, Watched};
