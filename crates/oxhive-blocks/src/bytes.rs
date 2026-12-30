// Own
//! Where the bytes of an image are. Everything that an image does to a drive goes through [`Bytes`], so that the tests can cut the power at any point.

use crate::Result;

/// What a stretch of a file has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stretch {
    Data,
    /// Nothing is stored: it reads as zeros.
    Hole,
}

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
    /// They read as zeros after it. With `unmap` the room may be given back. Beyond the end it makes the file longer.
    fn zero(&self, at: u64, len: u64, unmap: bool) -> Result<()>;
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
    /// The room that it takes up on its drive, if it is known.
    fn stored(&self) -> Option<u64>;
    /// Its name, for the messages.
    fn name(&self) -> &str;
}
