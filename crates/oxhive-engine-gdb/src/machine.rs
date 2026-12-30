// Own
//! What a debugger needs of the machine. The number of a processor is its place in [`Machine::processors`], which does not change while somebody debugs: one
//! that comes goes at the end, and one that goes leaves its place empty.
//!
//! While [`Machine::is_running`], only `processors`, `step_bits` and `stop` are asked.

use crate::xml::Description;

pub struct Processor {
    /// The processes are the clusters of the board, from 1. In most machines there is one, and it is 1. 0: this one has gone, and nothing more is asked of it.
    pub process: u32,
    pub model: String,
    pub name: String,
    pub halted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Program,
    Hardware,
    Write,
    Read,
    Access,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It has none of that kind. GDB goes another way.
    Unknown,
    /// It has them, and this one cannot be: all are taken, it does not fit, or there is no memory where it can be put.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Stay,
    Go,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watched {
    Write,
    Read,
    Access,
}

/// Why the machine stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// A breakpoint or a step of this processor.
    Break(usize),
    Watch(usize, Watched, u64),
    /// Somebody asked for it.
    Asked,
    PoweredOff,
    Disk,
    Watchdog,
    Fault,
    Moving,
    /// It is being saved or loaded: nobody is told.
    Saving,
    Other,
}

/// Which parts of a step are left out: as `ENABLE`, `NOIRQ` and `NOTIMER` of `qqemu.sstepbits`.
pub const STEP: u8 = 1;
pub const NO_INTERRUPTS: u8 = 2;
pub const NO_TIME: u8 = 4;

pub trait Machine {
    fn processors(&self) -> Vec<Processor>;
    /// The registers of this processor. The first part is what goes whole in one packet.
    fn description(&self, processor: usize) -> &Description;
    /// Puts the register in the order of the bytes of the guest. `into` is as long as its description says. False: it cannot be read.
    fn register(&mut self, processor: usize, number: usize, into: &mut [u8]) -> bool;
    fn set_register(&mut self, processor: usize, number: usize, from: &[u8]) -> bool;
    fn go_from(&mut self, processor: usize, at: u64);
    /// As that processor sees its memory, or without its tables if `physical`. A device is read as the guest would, and answers what it has.
    /// False: there is nothing at some of it. The end does not go past the last address.
    fn read(&mut self, processor: usize, physical: bool, at: u64, into: &mut [u8]) -> bool;
    /// If it cannot be done whole, what was written before that stays.
    fn write(&mut self, processor: usize, physical: bool, at: u64, from: &[u8]) -> bool;
    /// It stops all the processors. The address is as this processor sees it now.
    fn set_break(&mut self, processor: usize, kind: Kind, at: u64, len: u64) -> Result<(), Refused>;
    /// The one that was put with these, though the address is of another place by now.
    fn clear_break(&mut self, kind: Kind, at: u64, len: u64) -> Result<(), Refused>;
    fn clear_breaks(&mut self);
    /// What a step may leave out with this accelerator.
    fn step_bits(&self) -> u8;
    fn is_running(&self) -> bool;
    /// Only asks for it. Whoever has the machine calls [`crate::Door::stopped`] when it has stopped, and never from inside of one of these.
    fn stop(&mut self);
    /// One move for each processor. `how`: how the steps are made. A step whose instruction makes an exception stops before the first one of its
    /// handler, and so does one in which an interrupt enters. One that goes stops at a breakpoint before its instruction, also if it begins there: GDB
    /// takes it out, steps and puts it back. A step does not look at them: it does the instruction, and stops at the next one.
    ///
    /// They may not begin at the same instant: whoever steps over a breakpoint that is written in the memory may do it alone first.
    ///
    /// It does not wait. A step may last for ever, as that of a processor that waits for an interrupt, until `stop`. If two stop at once, one is told, and the
    /// other one after the next `go`, unless its breakpoint is not there any more.
    fn go(&mut self, moves: &[Move], how: u8);
    /// Whether a recording is being played, so that it can go back.
    fn goes_back(&self) -> bool {
        false
    }
    /// One instruction back, or to the breakpoint before if `far`. False: there is nothing before.
    fn back(&mut self, _far: bool) -> bool {
        false
    }
    /// An order for the monitor of people, and what it says.
    fn order(&mut self, text: &str) -> String;
    /// The debugger wants the program to end.
    fn end(&mut self);
    /// What came of a request for a file: what it gave, or an error with its number of GDB. The machine goes on afterwards, unless the person stopped it.
    fn file_done(&mut self, _result: i64, _error: Option<u32>) {}
}
