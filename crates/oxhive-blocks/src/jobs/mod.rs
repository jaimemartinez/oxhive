// Spec: docs/engine-specs/JOBS.md
//! Long work over disks. An engine moves the bytes and keeps the order that a power cut asks for; who asked for it says through [`Control`] when to
//! wait, when to stop and what to do with an error. The states of a job, its verbs and its events are in [`job`].
//!
//! **What holds for all of them**
//! - `Ok(End::Done)` is said only after what was copied has been flushed, and that flush did not fail.
//! - A piece that was left out because of an error never ends in `Done`: the work goes to the end, and gives that error.
//! - An engine changes no graph.

/// What does not matter to who stands before a disk.
macro_rules! as_the_disk {
    () => {
        fn format(&self) -> &'static str {
            self.disk.format()
        }
        fn len(&self) -> u64 {
            self.disk.len()
        }
        fn writable(&self) -> bool {
            self.disk.writable()
        }
        fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
            self.disk.read(at, into)
        }
        fn flush(&self) -> Result<()> {
            self.disk.flush()
        }
        fn close(&self) -> Result<()> {
            self.disk.close()
        }
        fn let_go(&self, how: crate::door::Leave) -> Result<()> {
            self.disk.let_go(how)
        }
        fn resize(&self, _len: u64, _preallocation: Preallocation) -> Result<()> {
            Err(crate::Error::new(crate::error::code::ENOTSUP, "The disk cannot be resized while a job or a bitmap uses it"))
        }
        fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
            self.disk.read_state(at, into)
        }
        fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
            self.disk.write_state(at, from)
        }
        fn state_at(&self) -> Option<u64> {
            self.disk.state_at()
        }
        fn status(&self, at: u64, len: u64) -> Result<Status> {
            self.disk.status(at, len)
        }
        fn backing(&self) -> Option<std::sync::Arc<dyn Node>> {
            self.disk.backing()
        }
        fn file(&self) -> &std::sync::Arc<dyn Bytes> {
            self.disk.file()
        }
        fn cluster_size(&self) -> Option<u64> {
            self.disk.cluster_size()
        }
    };
}

mod backup;
mod bitmap;
mod commit;
mod control;
mod copy;
mod front;
pub mod job;
mod mirror;
mod notes;
mod ranges;
#[cfg(test)]
mod sim;
mod stream;
#[cfg(test)]
mod real;
#[cfg(test)]
mod tests;

pub use backup::{Backup, Broken, Filter, Moment, Series, Shield, Tracked, Wish, backup, unit_for};
pub use bitmap::{Advance, Bits, Track};
pub use commit::{Commit, commit};
pub use control::{Answer, Control, Free, Reins, Side};
pub use front::Front;
pub use mirror::{Echo, Mirror, Start, mirror};
pub use notes::{Bitmap, Lent, Noted, Notes};
pub use stream::{Stream, relink, stream};

use crate::Result;

/// One step that is not a piece.
fn alone(control: &dyn Control, step: impl FnOnce() -> Result<()>) -> Result<End> {
    if !control.begin() {
        return Ok(End::Stopped);
    }
    let done = step();
    control.end();
    done.map(|()| End::Done)
}

/// How a work ended, when it did not fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum End {
    Done,
    /// It was told to stop. What it promised is not there.
    Stopped,
}
