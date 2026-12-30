// Own
//! A disk as whoever uses it sees it.

use crate::again::Again;
use crate::bytes::Bytes;
pub use crate::bytes::Zeros;
pub use crate::door::Leave;
#[cfg(target_os = "linux")]
use crate::door::Door;
use crate::error::code::ENOTSUP;
use crate::options::Object;
pub use crate::qcow2::{Fix, Report};
use crate::{Error, Result};
use std::sync::Arc;

/// What is known of a stretch of a disk, without reading it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// How long, from where it was asked: never 0.
    pub len: u64,
    /// This layer decides what is read there. If not, whatever is behind does, or zeros if there is nothing.
    pub allocated: bool,
    /// Something is stored there. It may read as zeros too: room that was set apart and never written.
    pub data: bool,
    /// It reads as zeros.
    pub zero: bool,
    pub compressed: bool,
    /// Where it is in the file, when it can be read there as it is.
    pub at: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preallocation {
    #[default]
    Off,
    Metadata,
    Falloc,
    Full,
}

impl Preallocation {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "off" => Self::Off,
            "metadata" => Self::Metadata,
            "falloc" => Self::Falloc,
            "full" => Self::Full,
            _ => return None,
        })
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Metadata => "metadata",
            Self::Falloc => "falloc",
            Self::Full => "full",
        }
    }
}

/// A disk that is a part of a file, byte by byte.
///
/// The file stays open, and locked, while this lives. It is right until the disk is closed, resized, reopened or changed: before any of them, whoever has it
/// ends what is under way and lets go of it, and asks again after. What is flushed is flushed by the [`Node`], which knows of errors that the system says only once.
/// Of two requests on the same block of the drive, one by here and one by the node, the first has to end before the other begins: to write a part of a block,
/// the node writes all of it.
#[cfg(target_os = "linux")]
#[derive(Clone)]
pub struct Plain {
    file: Arc<dyn Bytes>,
    door: Arc<Door>,
    /// Where the disk begins in the file.
    pub at: u64,
    pub len: u64,
    /// Offsets in the file and lengths are multiples of the first, and memory of the second. Both are 1 if the memory of the system is used.
    pub align_offset: u32,
    pub align_memory: u32,
    pub writable: bool,
}

#[cfg(target_os = "linux")]
impl Plain {
    pub(crate) fn new(file: &Arc<dyn Bytes>, door: &Arc<Door>, at: u64, len: u64, writable: bool) -> Option<Self> {
        let (_, align_offset, align_memory) = file.descriptor()?;
        Some(Self { file: file.clone(), door: door.clone(), at, len, align_offset, align_memory, writable })
    }

    /// Always there, as it was when this was made.
    pub fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.file.descriptor().map(|d| d.0)
    }

    /// Before giving the system requests, how many. It waits while somebody wants to let go of the disk, and once that is done it is an error: then none may
    /// be given. Each one says [`Self::end`] when it has really ended, also a cancelled one, and after [`Self::wrote`].
    pub fn begin(&self, n: u64) -> Result<()> {
        self.door.begin(n)
    }

    /// The same for who may not wait, such as a thread of the guest. False: nothing was begun, and they are asked of the node, which waits or says why not.
    pub fn try_begin(&self, n: u64) -> bool {
        self.door.try_begin(n)
    }

    pub fn end(&self, n: u64) {
        self.door.end(n);
    }

    /// After each write, zeroing or discard, also one that failed, and before anybody is told that it ended. Without it, a flush of the node may not wait for
    /// the drive.
    pub fn wrote(&self) {
        self.file.wrote();
    }
}

/// Where in a file a request may go straight, with what has to stay as it is until it has ended. It says so when it is dropped.
#[cfg(target_os = "linux")]
pub struct Straight {
    file: Arc<dyn Bytes>,
    door: Arc<Door>,
    /// Of a format that must not give away meanwhile what is there.
    _held: Option<crate::door::Count>,
    at: u64,
    write: bool,
    number: i32,
    align: (u32, u32),
}

#[cfg(target_os = "linux")]
impl Straight {
    /// Who calls has begun at that door, and this ends it, also if it cannot be.
    pub(crate) fn begin(file: &Arc<dyn Bytes>, door: &Arc<Door>, held: Option<crate::door::Count>, at: u64, write: bool) -> Way {
        use std::os::fd::AsRawFd;
        let place = file.descriptor().map(|(fd, a, b)| (fd.as_raw_fd(), (a, b)));
        if let Some((number, align)) = place
            && file.begin_straight(write)
        {
            return Way::File(Self { file: file.clone(), door: door.clone(), _held: held, at, write, number, align });
        }
        drop(held);
        door.end(1);
        Way::Usual
    }

    /// To do it in the usual way after all, without anybody coming in between who wanted that nothing were under way.
    pub fn pass(&self) -> crate::door::Pass {
        self.door.another()
    }
    pub fn at(&self) -> u64 {
        self.at
    }
    /// The file, for as long as this lives. It is given to the system and nothing else: whoever writes there without this is not seen by a flush.
    pub fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        // SAFETY: `file` is open, and it does not close it nor give it another number while somebody has it.
        unsafe { std::os::fd::BorrowedFd::borrow_raw(self.number) }
    }
    /// What the place and the length, and the memory, have to be multiples of.
    pub fn align(&self) -> (u32, u32) {
        self.align
    }
    pub(crate) fn number(&self) -> i32 {
        self.number
    }
    /// Whether the drive takes that memory as it is, there.
    pub(crate) fn takes(&self, memory: &[u8]) -> bool {
        let (offset, align) = (u64::from(self.align.0), self.align.1 as usize);
        !memory.is_empty() && self.at.is_multiple_of(offset) && (memory.len() as u64).is_multiple_of(offset) && (memory.as_ptr() as usize).is_multiple_of(align)
    }
}

#[cfg(target_os = "linux")]
impl Drop for Straight {
    fn drop(&mut self) {
        self.file.end_straight(self.write);
        self._held = None;
        self.door.end(1);
    }
}

/// How a request may go.
#[cfg(target_os = "linux")]
pub enum Way {
    File(Straight),
    /// All of it reads as zeros, and nobody has to be asked.
    Zeros,
    /// By `read` and `write`, which also say what is wrong.
    Usual,
    /// Of a write that has nothing to do: it has ended.
    Nothing,
}

/// Offsets and lengths are in bytes, of any alignment, and inside of the disk: who calls has checked it. Many threads may call at once.
/// Of two writes under way on the same place, any order may win, and each stretch of 512 bytes is of one of them.
pub trait Node: Send + Sync {
    /// `raw`, `qcow2`...
    fn format(&self) -> &'static str;
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn writable(&self) -> bool;
    /// What a guest reads: also what is behind, where this layer has nothing.
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()>;
    fn write(&self, at: u64, from: &[u8]) -> Result<()>;
    /// One whole cluster, or the end of the disk. ENOTSUP if the format has no compression. EINVAL if something is already written there.
    fn write_compressed(&self, _at: u64, _from: &[u8]) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    /// The same, and it survives a power cut when it returns. The cache modes that ask for it do it here, above the formats, and never in the file: so
    /// a format can order its own tables.
    fn write_through(&self, at: u64, from: &[u8]) -> Result<()> {
        self.write(at, from)?;
        self.flush()
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()>;
    fn discard(&self, at: u64, len: u64) -> Result<()>;
    /// Everything that was answered before it was called survives a power cut.
    fn flush(&self) -> Result<()>;
    /// The last thing that is done with it: all is on the drive, and the image says that it was left well.
    fn close(&self) -> Result<()> {
        self.flush()
    }
    /// Whether [`Self::straight`] is worth asking.
    #[cfg(target_os = "linux")]
    fn goes_straight(&self) -> bool {
        false
    }
    /// The place of a request that will be asked later in the usual way, so that whoever wants that nothing is under way waits for it too. None: there is no such place, or nobody else may
    /// come in now.
    fn pass(&self) -> Option<crate::door::Pass> {
        None
    }
    /// Where in the file a read or a write of data that has its place already can go by itself, without waiting for the drive to know it. All that `read` and `write`
    /// check is checked here too.
    #[cfg(target_os = "linux")]
    fn straight(&self, _at: u64, _len: u64, _write: bool) -> Way {
        Way::Usual
    }
    /// The one that has the data, if [`Self::file`] only says where they are, or the other way round.
    fn other_file(&self) -> Option<&Arc<dyn Bytes>> {
        self.below().and_then(|(_, n)| n.other_file())
    }
    /// Of a file of it, or of what is behind: see [`Bytes::lost`]. A machine that has it cannot go on as it was, because what its system remembers of the disk may not be there any
    /// more.
    fn lost(&self) -> bool {
        if let Some((_, below)) = self.below() {
            return below.lost();
        }
        self.file().lost() || self.other_file().is_some_and(|f| f.lost()) || self.several().iter().any(|(_, n)| n.lost()) || self.backing().is_some_and(|n| n.lost())
    }
    /// All the files of it and of what is behind, step by step: see [`Leave`] and `away`. After the last one all that can fail says so in the same way, also
    /// what would not need the file; only `close` may say yes. A format of its own waits here for its requests, with a [`crate::door::Door`].
    fn let_go(&self, how: Leave) -> Result<()> {
        if let Some((_, below)) = self.below() {
            return below.let_go(how);
        }
        let several = self.several();
        if several.is_empty() {
            if matches!(how, Leave::Shut(_)) {
                return Ok(());
            }
            return self.file().let_go(how).and(self.backing().map_or(Ok(()), |b| b.let_go(how)));
        }
        // All of them, also after one that could not.
        let mut done = Ok(());
        for (_, n) in several {
            done = done.and(n.let_go(how));
        }
        done
    }
    /// What is new reads as zeros, also where something longer is behind, and also after a power cut in the middle.
    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()>;
    /// Another way of using it from now on. Either all of it changes, or it fails and all stays as it was.
    fn reopen(&self, _how: crate::file::Access) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    /// Takes the options that it knows out of `o`, and does as they say from now on. If any is left, somebody else has to know it, and nothing changes.
    fn change(&self, _o: &mut crate::options::Flat) -> Result<()> {
        Ok(())
    }
    /// The state of a machine that is kept beside the disk, at an offset of its own.
    fn read_state(&self, _at: u64, _into: &mut [u8]) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    fn write_state(&self, _at: u64, _from: &[u8]) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    /// Where that state begins, as offset of the disk beyond its end.
    fn state_at(&self) -> Option<u64> {
        None
    }
    /// Of this layer alone.
    fn status(&self, at: u64, len: u64) -> Result<Status>;
    /// The one that is read where this one has nothing.
    fn backing(&self) -> Option<Arc<dyn Node>> {
        None
    }
    /// Another one behind it from now on. Only what is in memory changes, and who calls has seen to it that a guest reads the same.
    fn set_behind(&self, _backing: Option<Arc<dyn Node>>) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    /// What the image itself says is behind it: name and format. It survives a power cut when it returns.
    fn set_backing(&self, _name: Option<&str>, _format: Option<&str>) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    /// Nothing of this layer is allocated after it, so all is read from behind, and it survives a power cut when it returns. A cut in the middle leaves each
    /// cluster as it was or not allocated.
    fn empty(&self) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    /// Whether the tables of the image agree, and their repair. ENOTSUP, with nothing said, if the format has nothing to check.
    fn check(&self, _fix: Fix, _say: &mut dyn FnMut(&str)) -> Result<Report> {
        Err(Error::code(ENOTSUP))
    }
    /// What opens it again.
    fn again(&self) -> Again {
        Again::of_format(self.format(), Object::new(), &self.file().again())
    }
    /// The whole disk that it is above, and how that is called, when it is not a file.
    fn below(&self) -> Option<(&'static str, &Arc<dyn Node>)> {
        None
    }
    /// Those that it is above, when they are more than one, and how each is called.
    fn several(&self) -> Vec<(String, Arc<dyn Node>)> {
        Vec::new()
    }
    /// Whoever makes faults on purpose under this disk.
    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.file().debug()
    }
    /// The file that `Status::at` speaks of.
    fn file(&self) -> &Arc<dyn Bytes>;
    /// The way straight to the file, for whoever has a quicker one than ours. `None` if anything stands between the disk and its file.
    #[cfg(target_os = "linux")]
    fn plain(&self) -> Option<Plain> {
        None
    }
    fn cluster_size(&self) -> Option<u64> {
        None
    }
    /// For the tools, when it is of that format.
    fn qcow2(&self) -> Option<&crate::qcow2::Image> {
        None
    }
    fn luks(&self) -> Option<&crate::crypto::Luks> {
        None
    }
    /// What keeps a moment of the disk that is below, if this is that.
    fn shield(&self) -> Option<&Arc<crate::jobs::Shield>> {
        None
    }
    /// The bitmaps that there are of it in memory.
    fn notes(&self) -> Option<&crate::jobs::Notes> {
        None
    }
}

/// The status over the whole chain down to `base`, which is not counted: the depth of who decides, and what it says. Where nobody has anything, `allocated` is no.
/// A layer that is shorter than the one above reads as zeros beyond its end.
pub fn status_above(top: &Arc<dyn Node>, base: Option<&Arc<dyn Node>>, at: u64, mut len: u64) -> Result<(usize, Status, Arc<dyn Node>)> {
    let (mut node, mut depth) = (top.clone(), 0);
    loop {
        let size = node.len();
        if at >= size {
            // Only below the first one: who asks does not go beyond the end of that.
            let zeros = Status { len, allocated: true, zero: true, ..Status::default() };
            return Ok((depth, zeros, node));
        }
        let s = node.status(at, len.min(size - at))?;
        let next = node.backing().filter(|b| base.is_none_or(|base| !Arc::ptr_eq(b, base)));
        match next {
            Some(b) if !s.allocated => {
                len = s.len;
                node = b;
                depth += 1;
            }
            _ => return Ok((depth, s, node)),
        }
    }
}
