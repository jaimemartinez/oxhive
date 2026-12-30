// Spec: docs/engine-specs/virtio-9p.md
//! What is behind a share: files and folders, by where they are from its root. Nothing here knows how they are asked for.
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// The number of an error, that of Linux in most architectures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Errno(pub u32);

pub mod code {
    use super::Errno;
    pub const EPERM: Errno = Errno(1);
    pub const ENOENT: Errno = Errno(2);
    /// It ended because nobody wants it any more.
    pub const EINTR: Errno = Errno(4);
    pub const EIO: Errno = Errno(5);
    pub const E2BIG: Errno = Errno(7);
    pub const EBADF: Errno = Errno(9);
    pub const EACCES: Errno = Errno(13);
    pub const EBUSY: Errno = Errno(16);
    pub const EEXIST: Errno = Errno(17);
    pub const ENODEV: Errno = Errno(19);
    pub const ENOTDIR: Errno = Errno(20);
    pub const EISDIR: Errno = Errno(21);
    pub const EINVAL: Errno = Errno(22);
    pub const ENFILE: Errno = Errno(23);
    pub const ENOSPC: Errno = Errno(28);
    pub const EROFS: Errno = Errno(30);
    pub const ENAMETOOLONG: Errno = Errno(36);
    pub const ENOTEMPTY: Errno = Errno(39);
    pub const ENODATA: Errno = Errno(61);
    pub const EMSGSIZE: Errno = Errno(90);
    pub const EOPNOTSUPP: Errno = Errno(95);
}

pub type Done<T> = Result<T, Errno>;

struct Step {
    up: Place,
    name: Box<[u8]>,
    deep: u32,
}

/// Where something is, from the root of the share: the names, one inside another. It is a value: when something is moved, whoever had its place still has the old one.
#[derive(Clone, Default)]
pub struct Place(Option<Arc<Step>>);

impl Place {
    /// Deeper than this there is nothing. A guest chooses how far it goes.
    const DEEPEST: u32 = 1 << 16;

    pub fn root() -> Place {
        Place(None)
    }
    pub fn is_root(&self) -> bool {
        self.0.is_none()
    }
    pub fn deep(&self) -> u32 {
        self.0.as_ref().map_or(0, |s| s.deep)
    }
    pub fn name(&self) -> &[u8] {
        self.0.as_ref().map_or(&[], |s| &s.name)
    }
    /// The root is in itself.
    pub fn up(&self) -> Place {
        self.0.as_ref().map_or(Place(None), |s| s.up.clone())
    }
    /// A name that may be of something: neither empty, nor of two, nor one of those that mean another place.
    pub fn with(&self, name: &[u8]) -> Done<Place> {
        if name.is_empty() || name.contains(&b'/') || name.contains(&0) || name == b"." || name == b".." {
            return Err(code::ENOENT);
        }
        let deep = self.deep() + 1;
        if deep > Self::DEEPEST {
            return Err(code::ENAMETOOLONG);
        }
        Ok(Place(Some(Arc::new(Step { up: self.clone(), name: name.into(), deep }))))
    }
    /// The names, from the root on.
    pub fn names(&self) -> Vec<&[u8]> {
        let mut all = Vec::with_capacity(self.deep() as usize);
        let mut at = self;
        while let Some(s) = &at.0 {
            all.push(&*s.name);
            at = &s.up;
        }
        all.reverse();
        all
    }
    /// Where this one is when what was at `from` is at `to`. `None` if it is not that nor inside of it.
    pub fn moved(&self, from: &Place, to: &Place) -> Option<Done<Place>> {
        let inside = self.deep().checked_sub(from.deep())?;
        let mut names = Vec::new();
        let mut at = self;
        for _ in 0..inside {
            let s = at.0.as_ref()?;
            names.push(&s.name);
            at = &s.up;
        }
        if at != from {
            return None;
        }
        Some(names.into_iter().rev().try_fold(to.clone(), |p, name| p.with(name)))
    }
}
impl PartialEq for Place {
    fn eq(&self, other: &Place) -> bool {
        let (mut a, mut b) = (&self.0, &other.0);
        if self.deep() != other.deep() {
            return false;
        }
        while let (Some(x), Some(y)) = (a, b) {
            if Arc::ptr_eq(x, y) {
                return true;
            }
            if x.name != y.name {
                return false;
            }
            (a, b) = (&x.up.0, &y.up.0);
        }
        true
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        // One after another: one inside another, as many as a guest wants, would not fit in the stack.
        let mut at = self.0.take();
        while let Some(mut step) = at.and_then(Arc::into_inner) {
            at = step.up.0.take();
        }
    }
}
impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for name in self.names() {
            write!(f, "/{}", name.escape_ascii())?;
        }
        if self.is_root() { f.write_str("/") } else { Ok(()) }
    }
}

/// The kinds, in the mode of a file.
pub mod kind {
    pub const ALL: u32 = 0o170000;
    pub const FOLDER: u32 = 0o040000;
    pub const FILE: u32 = 0o100000;
    pub const LINK: u32 = 0o120000;
}

/// Seconds and nanoseconds since 1970. Before it the seconds are those of a negative number.
pub type Time = (u64, u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stat {
    /// Another number for each file of the share.
    pub id: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub links: u64,
    pub rdev: u64,
    pub size: u64,
    pub block: u32,
    pub blocks: u64,
    pub accessed: Time,
    pub modified: Time,
    pub changed: Time,
}
impl Stat {
    pub fn is_folder(&self) -> bool {
        self.mode & kind::ALL == kind::FOLDER
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub kind: u32,
    pub block: u32,
    pub blocks: u64,
    pub free: u64,
    pub left: u64,
    pub files: u64,
    pub files_free: u64,
    pub id: u64,
    pub longest: u32,
}

/// Whose something new is, and with which permissions.
#[derive(Clone, Copy, Debug)]
pub struct New {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Now,
    At(Time),
}
/// What is to be changed. It is done in this order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub mode: Option<u32>,
    pub accessed: Option<When>,
    pub modified: Option<When>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// Nothing else, but it was changed now.
    pub touched: bool,
    pub size: Option<u64>,
}

/// One of those of a folder. `at` is where the list goes on after it.
pub struct Entry<'a> {
    pub id: u64,
    /// As in the entries of a folder of Linux: 4 a folder, 8 a file, 10 a link, 0 unknown.
    pub kind: u8,
    pub at: u64,
    pub name: &'a [u8],
}

/// Whether somebody still wants a request.
#[derive(Default)]
pub struct Wanted {
    not: Mutex<bool>,
    told: Condvar,
}
impl Wanted {
    pub fn is(&self) -> bool {
        !*self.not.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn no_more(&self) {
        *self.not.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.told.notify_all();
    }
    /// Waits for so long, or until nobody does. Whether somebody does.
    pub fn wait(&self, most: Duration) -> bool {
        let not = self.not.lock().unwrap_or_else(PoisonError::into_inner);
        let (not, _) = self.told.wait_timeout_while(not, most, |not| !*not).unwrap_or_else(PoisonError::into_inner);
        !*not
    }
}

/// The flags to open with, those of Linux in x86.
pub mod flag {
    pub const HOW: u32 = 3;
    pub const WRITE: u32 = 1;
    pub const BOTH: u32 = 2;
    pub const CREATE: u32 = 0o100;
    pub const ONLY_NEW: u32 = 0o200;
    pub const NO_TERMINAL: u32 = 0o400;
    pub const EMPTY: u32 = 0o1000;
    pub const APPEND: u32 = 0o2000;
    pub const TELL: u32 = 0o20000;
    pub const DIRECT: u32 = 0o40000;
}

/// A file that is open. It is still there when its name is not any more.
pub trait File: Send + Sync {
    fn read(&self, at: u64, to: &mut [u8]) -> Done<usize>;
    fn write(&self, at: u64, from: &[u8], wanted: &Wanted) -> Done<usize>;
    fn sync(&self, only_data: bool) -> Done<()>;
    fn stat(&self) -> Done<Stat>;
    fn change(&self, what: &Change) -> Done<()>;
}
/// A folder that is open.
pub trait Folder: Send + Sync {
    /// Gives those from there on, until there are no more or `give` says that it has enough. 0 is the first one.
    fn list(&self, from: u64, give: &mut dyn FnMut(&Entry<'_>) -> bool) -> Done<()>;
    fn sync(&self, only_data: bool) -> Done<()>;
}

/// All that a share can do. Names have been looked at: see [`Place::with`].
pub trait Files: Send + Sync {
    fn stat(&self, at: &Place) -> Done<Stat>;
    /// The number that changes when another file takes the place of one, in the systems that have it.
    fn generation(&self, _at: &Place) -> Option<u64> {
        None
    }
    fn open(&self, at: &Place, flags: u32) -> Done<Box<dyn File>>;
    fn open_folder(&self, at: &Place) -> Done<Box<dyn Folder>>;
    /// Makes it if it is not there, and opens it.
    fn make_file(&self, at: &Place, flags: u32, new: &New) -> Done<Box<dyn File>>;
    fn make_folder(&self, at: &Place, new: &New) -> Done<()>;
    /// A device, a pipe or a file, as `new.mode` says.
    fn make_node(&self, at: &Place, rdev: (u32, u32), new: &New) -> Done<()>;
    fn make_link(&self, at: &Place, target: &[u8], new: &New) -> Done<()>;
    /// Another name for the same file.
    fn name_too(&self, old: &Place, new: &Place) -> Done<()>;
    fn rename(&self, from: &Place, to: &Place) -> Done<()>;
    fn remove(&self, at: &Place, folder: bool) -> Done<()>;
    fn target(&self, at: &Place) -> Done<Vec<u8>>;
    fn change(&self, at: &Place, what: &Change) -> Done<()>;
    fn space(&self, at: &Place) -> Done<Space>;
    /// The names of its extended attributes, each one with a zero at its end.
    fn attributes(&self, at: &Place) -> Done<Vec<u8>>;
    fn attribute(&self, at: &Place, name: &[u8]) -> Done<Vec<u8>>;
    /// `flags`: 1, only if it is not there; 2, only if it is.
    fn set_attribute(&self, at: &Place, name: &[u8], value: &[u8], flags: u32) -> Done<()>;
    fn remove_attribute(&self, at: &Place, name: &[u8]) -> Done<()>;
}
