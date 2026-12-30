// Own
//! Where the bytes of an image are. Everything that an image does to a drive goes through [`Bytes`], so that the tests can cut the power at any point.

use crate::Result;
use crate::again::Again;
use crate::node::Node;
use std::sync::Arc;

/// What a stretch of a file has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stretch {
    Data,
    /// Nothing is stored: it reads as zeros.
    Hole,
}

/// How zeros are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Zeros {
    /// The room may be given back.
    pub unmap: bool,
    /// ENOTSUP, with nothing done, if they would have to be written one by one.
    pub fast: bool,
}

pub(crate) use crate::door::gone;

/// Many threads may call at once. Two calls that touch the same bytes at the same time have no order between them.
pub trait Bytes: Send + Sync {
    fn len(&self) -> Result<u64>;
    fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }
    /// Fills `into`. What is beyond the end reads as zeros, and is no error.
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()>;
    /// Writes all of it, and makes the file longer if needed.
    fn write(&self, at: u64, from: &[u8]) -> Result<()>;
    /// The same as one `write` of all of them, one after another, without joining them in memory.
    fn write_all(&self, mut at: u64, from: &[&[u8]]) -> Result<()> {
        for part in from {
            self.write(at, part)?;
            at += part.len() as u64;
        }
        Ok(())
    }
    /// They read as zeros after it. Beyond the end it makes the file longer.
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()>;
    /// They are no longer wanted. It may do nothing.
    fn discard(&self, at: u64, len: u64) -> Result<()>;
    /// Longer (with zeros) or shorter.
    fn set_len(&self, len: u64) -> Result<()>;
    /// Longer until `len`, with its room set apart from `from`: with `written`, by writing zeros.
    fn reserve(&self, from: u64, len: u64, written: bool) -> Result<()>;
    /// After it, what was written before it was called survives a power cut, also the length.
    /// **An error is for ever**: what was not kept is not known, so every later call has to fail too.
    fn sync(&self) -> Result<()>;
    /// What is at `at`, and for how long, at most `len`. Whoever does not know says data.
    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)>;
    /// The same for a map: whether something is stored there, and whether it reads as zeros. Another server can say any mix of the two.
    fn status(&self, at: u64, len: u64) -> Result<(bool, bool, u64)> {
        self.stretch(at, len).map(|(what, len)| (what == Stretch::Data, what == Stretch::Hole, len))
    }
    /// The room that it takes up on its drive, if it is known.
    fn stored(&self) -> Option<u64>;
    /// Its name, for the messages.
    fn name(&self) -> &str;
    fn protocol(&self) -> &'static str {
        "file"
    }
    /// What opens it again.
    fn again(&self) -> Again {
        Again::of_name(self.name(), self.protocol())
    }
    /// The disk that it is, when it is a format or something else above a file.
    fn node(&self) -> Option<&Arc<dyn Node>> {
        None
    }
    /// The file that it is above, when it only makes faults.
    fn image(&self) -> Option<&Arc<dyn Bytes>> {
        None
    }
    /// The file, if these bytes are its own and nothing else, and what it wants of offsets and lengths, and of memory.
    #[cfg(target_os = "linux")]
    fn descriptor(&self) -> Option<(std::os::fd::BorrowedFd<'_>, u32, u32)> {
        None
    }
    /// Before a request is given to the system by the descriptor, when it does not go through the memory of the system. False: not now, or never, and then it has to be
    /// asked in the usual way. It does not wait. If not, [`Self::end_straight`] says that it ended, whatever came of it.
    fn begin_straight(&self, _write: bool) -> bool {
        false
    }
    fn end_straight(&self, _write: bool) {}
    /// All of it reads as zeros, what is written is lost, and nobody ever waits for it.
    fn keeps_nothing(&self) -> bool {
        false
    }
    /// Nobody else may use them meanwhile, not even to read: `true` asks for it, and `false` gives it back. If somebody is in the way it is an error, and nothing
    /// has changed. What nobody else can open has nothing to do.
    fn alone(&self, _yes: bool) -> Result<()> {
        Ok(())
    }
    /// Whether its lock also keeps out whoever opens it in another computer. No: only in this one, or it has none. None: it cannot be told.
    fn locks_reach(&self) -> Option<bool> {
        None
    }
    /// A lock that kept other computers out went away by itself, as when the server of the file was not heard for too long. From then on whatever is asked of it is an error,
    /// and nothing more is written: another one may have it.
    fn lost(&self) -> bool {
        false
    }
    /// Something was changed by the descriptor, so the next `sync` has to wait for the drive.
    fn wrote(&self) {}
    /// Another one may take it from now on, though this one is not dropped yet: its locks are given up, and whatever is asked of it is an error. All that was written has been flushed before.
    fn let_go(&self, _how: crate::door::Leave) -> Result<()> {
        Err(crate::Error::code(crate::error::code::ENOTSUP))
    }
    /// Another way of using it from now on; `tables`: a format keeps its tables there. Who calls has seen to it that nothing is under way. All of it changes
    /// or nothing.
    fn reopen(&self, _how: crate::file::Access, _tables: bool) -> Result<()> {
        Err(crate::Error::code(crate::error::code::ENOTSUP))
    }
    /// If it makes faults on purpose, whoever makes them.
    fn debug(&self) -> Option<&crate::debug::Debug> {
        None
    }
    /// If it makes the file longer than what is asked for, whoever does it.
    fn ahead(&self) -> Option<&crate::ahead::Ahead> {
        None
    }
    /// A format says where in its work it is, just before it does it. Only a place that makes faults on purpose listens.
    fn event(&self, _what: &'static str) -> Result<()> {
        Ok(())
    }
}
