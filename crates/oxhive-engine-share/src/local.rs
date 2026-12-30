// Spec: docs/engine-specs/virtio-9p.md
// Public: Linux manual pages openat2(2), proc_pid_fd(5), xattr(7), utimensat(2), linkat(2)
//! A folder of the host.
//!
//! - A link of the host is never followed, whoever put it there and whenever: the system refuses it while it looks for the place, from the folder of the share on and never out of it.
//! - What was found is open, and all that is done to it is done to that, and not to its name: it does not matter what others put in its place meanwhile.
//! - Only plain files and folders are opened. A device or a pipe that a guest made in a folder of the host is never opened by the host.
pub use crate::options::{Model, Several, Setup};
use crate::tree::{Change, Done, Entry, Errno, File, Files, Folder, New, Place, Space, Stat, Wanted, When, code, flag, kind};
use rustix::fs::{AtFlags, FileType, Gid, Mode, OFlags, RawDir, ResolveFlags, Timespec, Timestamps, UTIME_NOW, UTIME_OMIT, Uid, XattrFlags};
use std::collections::HashMap;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex, PoisonError};

impl From<rustix::io::Errno> for Errno {
    fn from(e: rustix::io::Errno) -> Errno {
        Errno(e.raw_os_error() as u32)
    }
}

const BESIDE: &[u8] = b".virtfs_metadata";
const BESIDE_ROOT: &[u8] = b".virtfs_metadata_root";
const HIDDEN: &[u8] = b"user.virtfs.";
const LISTS: [&[u8]; 2] = [b"system.posix_acl_access", b"system.posix_acl_default"];
/// The longest path that is given to the system in one go.
const PATH: usize = 4000;

type Tell = Box<dyn Fn(&str) + Send + Sync>;

/// The numbers of the files of several file systems: 16 bits for each of them and of the parts of those that use more than 48.
#[derive(Default)]
struct Numbers {
    prefixes: HashMap<(u64, u64), u64>,
    first: Option<u64>,
    told: bool,
}

struct Inner {
    root: OwnedFd,
    setup: Setup,
    numbers: Mutex<Numbers>,
    /// The folders beside are read and written by one at a time.
    beside: Mutex<()>,
    tell: Tell,
}
pub struct Local(Arc<Inner>);

/// Something that was found.
struct It {
    fd: OwnedFd,
    /// The folder where it is and its name there. The root has none.
    up: Option<(OwnedFd, Vec<u8>)>,
}
impl It {
    /// By this path the system goes to what is open, whatever its name is now.
    fn path(&self) -> String {
        format!("/proc/self/fd/{}", self.fd.as_raw_fd())
    }
    /// One of its extended attributes.
    fn attribute(&self, name: &[u8]) -> Done<Option<Vec<u8>>> {
        let path = self.path();
        loop {
            let len = match rustix::fs::getxattr_query(&path, name) {
                Err(rustix::io::Errno::NODATA) => return Ok(None),
                other => other?,
            };
            let mut value = vec![0; len];
            match rustix::fs::getxattr(&path, name, &mut value[..]) {
                Ok(n) => {
                    value.truncate(n);
                    return Ok(Some(value));
                }
                Err(rustix::io::Errno::NODATA) => return Ok(None),
                // It has grown meanwhile.
                Err(rustix::io::Errno::RANGE) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// What a mapped model says instead of the host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Own {
    uid: Option<u32>,
    gid: Option<u32>,
    mode: Option<u32>,
    rdev: Option<u64>,
}

fn mode(bits: u32) -> Mode {
    Mode::from_bits_truncate(bits & 0o7777)
}
fn owner(uid: Option<u32>, gid: Option<u32>) -> (Option<Uid>, Option<Gid>) {
    // The highest number means nobody, also for the system.
    (uid.filter(|n| *n != u32::MAX).map(Uid::from_raw), gid.filter(|n| *n != u32::MAX).map(Gid::from_raw))
}

impl Inner {
    fn is_kept(&self, name: &[u8]) -> bool {
        self.setup.model == Model::Folder && (name == BESIDE || name == BESIDE_ROOT)
    }
    /// Looks for something, from the root and by its names, without following a link.
    fn reach(&self, names: &[&[u8]], how: OFlags) -> Done<OwnedFd> {
        if names.iter().any(|n| self.is_kept(n)) {
            return Err(code::EINVAL);
        }
        let open = |at: &OwnedFd, path: &[u8], how: OFlags| -> Done<OwnedFd> {
            Ok(rustix::fs::openat2(at, path, how | OFlags::PATH | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS)?)
        };
        let mut at: Option<OwnedFd> = None;
        let mut path = Vec::new();
        for name in names {
            if path.len() + name.len() > PATH {
                at = Some(open(at.as_ref().unwrap_or(&self.root), &path, OFlags::DIRECTORY)?);
                path.clear();
            }
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend(*name);
        }
        if path.is_empty() {
            path.push(b'.');
        }
        open(at.as_ref().unwrap_or(&self.root), &path, how)
    }
    /// The folder where something is or will be, and its name.
    fn up(&self, at: &Place) -> Done<(OwnedFd, Vec<u8>)> {
        let names = at.names();
        let Some((last, before)) = names.split_last() else { return Err(code::EBUSY) };
        if self.is_kept(last) {
            return Err(code::EINVAL);
        }
        Ok((self.reach(before, OFlags::DIRECTORY)?, last.to_vec()))
    }
    fn find(&self, at: &Place) -> Done<It> {
        // Only this model has to know where it is.
        let up = if self.setup.model == Model::Folder && !at.is_root() { Some(self.up(at)?) } else { None };
        let fd = match &up {
            Some((up, name)) => rustix::fs::openat(up, name, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?,
            None => self.reach(&at.names(), OFlags::NOFOLLOW)?,
        };
        Ok(It { fd, up })
    }

    // ---------------------------------------------------------------- whose it is, in a mapped model

    /// The file beside, for one of these: read, written or taken away.
    fn beside(up: Option<(&OwnedFd, &[u8])>, root: &OwnedFd, how: OFlags) -> Done<Option<OwnedFd>> {
        let (at, name) = match up {
            None => (None, BESIDE_ROOT),
            Some((up, name)) => {
                if how.contains(OFlags::CREATE)
                    && let Err(e) = rustix::fs::mkdirat(up, BESIDE, mode(0o700))
                    && e != rustix::io::Errno::EXIST
                {
                    return Err(e.into());
                }
                match rustix::fs::openat(up, BESIDE, OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) {
                    Err(rustix::io::Errno::NOENT) => return Ok(None),
                    at => (Some(at?), name),
                }
            }
        };
        match rustix::fs::openat(at.as_ref().unwrap_or(root), name, how | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, mode(0o600)) {
            Err(rustix::io::Errno::NOENT) => Ok(None),
            file => Ok(Some(file?)),
        }
    }
    fn read_beside(&self, it: &It) -> Done<Own> {
        let up = it.up.as_ref().map(|(up, name)| (up, &name[..]));
        let Some(file) = Self::beside(up, &self.root, OFlags::RDONLY)? else { return Ok(Own::default()) };
        // Four lines of a number each. What is longer was not written by this.
        let mut text = [0; 512];
        let n = rustix::io::pread(&file, &mut text, 0)?;
        let mut own = Own::default();
        for line in text[..n].split(|b| *b == b'\n').filter_map(|l| std::str::from_utf8(l).ok()) {
            let Some((name, value)) = line.split_once('=') else { continue };
            let Ok(value) = value.trim().parse::<u64>() else { continue };
            let short = u32::try_from(value).ok();
            match name {
                "virtfs.uid" => own.uid = short,
                "virtfs.gid" => own.gid = short,
                "virtfs.mode" => own.mode = short,
                "virtfs.rdev" => own.rdev = Some(value),
                _ => {}
            }
        }
        Ok(own)
    }
    fn own(&self, it: &It) -> Done<Own> {
        match self.setup.model {
            Model::Attributes => {
                let get = |name: &str| match it.attribute(name.as_bytes()) {
                    // Here nothing was ever written.
                    Err(code::EOPNOTSUPP) => Ok(None),
                    other => other,
                };
                let short = |name: &str| get(name).map(|v| v.and_then(|v| v.try_into().ok()).map(u32::from_le_bytes));
                let rdev = get("user.virtfs.rdev")?.and_then(|v| v.try_into().ok()).map(u64::from_le_bytes);
                Ok(Own { uid: short("user.virtfs.uid")?, gid: short("user.virtfs.gid")?, mode: short("user.virtfs.mode")?, rdev })
            }
            Model::Folder => {
                let _one = self.beside.lock().unwrap_or_else(PoisonError::into_inner);
                self.read_beside(it)
            }
            _ => Ok(Own::default()),
        }
    }
    /// Those that are said, and the rest stays.
    fn set_own(&self, it: &It, new: &Own) -> Done<()> {
        if self.setup.model == Model::Attributes {
            let path = it.path();
            let set = |name: &str, value: &[u8]| rustix::fs::setxattr(&path, name, value, XattrFlags::empty());
            for (name, value) in [("user.virtfs.uid", new.uid), ("user.virtfs.gid", new.gid), ("user.virtfs.mode", new.mode)] {
                if let Some(value) = value {
                    set(name, &value.to_le_bytes())?;
                }
            }
            if let Some(rdev) = new.rdev {
                set("user.virtfs.rdev", &rdev.to_le_bytes())?;
            }
            return Ok(());
        }
        let _one = self.beside.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.read_beside(it)?;
        let all = [("uid", new.uid.or(old.uid).map(u64::from)), ("gid", new.gid.or(old.gid).map(u64::from)), ("mode", new.mode.or(old.mode).map(u64::from)), ("rdev", new.rdev.or(old.rdev))];
        let text: String = all.iter().filter_map(|(name, value)| value.map(|v| format!("virtfs.{name}={v}\n"))).collect();
        let up = it.up.as_ref().map(|(up, name)| (up, &name[..]));
        let file = Self::beside(up, &self.root, OFlags::WRONLY | OFlags::CREATE)?.ok_or(code::ENOENT)?;
        let mut done = 0;
        while done < text.len() {
            done += rustix::io::pwrite(&file, &text.as_bytes()[done..], done as u64)?;
        }
        rustix::fs::ftruncate(&file, text.len() as u64)?;
        Ok(())
    }
    /// What was beside something that has gone goes too.
    fn leave_beside(&self, up: &OwnedFd, name: &[u8]) {
        if let Ok(at) = rustix::fs::openat(up, BESIDE, OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) {
            let _ = rustix::fs::unlinkat(at, name, AtFlags::empty());
        }
    }

    // ---------------------------------------------------------------- what is seen

    /// A number of a file that no other one has.
    fn number(&self, device: u64, inode: u64) -> Done<u64> {
        let mut n = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        let first = *n.first.get_or_insert(device);
        if device != first && self.setup.several != Several::Remap {
            let told = std::mem::replace(&mut n.told, true);
            drop(n);
            let forbids = self.setup.several == Several::Forbid;
            if !told {
                (self.tell)(if forbids {
                    "9p: Multiple devices detected in same VirtFS export. Access of guest to additional devices is (partly) denied due to virtfs option 'multidevs=forbid' being effective."
                } else {
                    "9p: Multiple devices detected in same VirtFS export, which might lead to file ID collisions and severe misbehaviours on guest! You should either use a separate export for each device shared from host or use virtfs option 'multidevs=remap'!"
                });
            }
            return if forbids { Err(code::ENODEV) } else { Ok(inode) };
        }
        if self.setup.several != Several::Remap {
            return Ok(inode);
        }
        const LOW: u32 = 48;
        // Those of the first one stay as they are, as long as they are not very high.
        if n.prefixes.is_empty() {
            n.prefixes.insert((first, 0), 0);
        }
        let next = n.prefixes.len() as u64;
        let prefix = match n.prefixes.get(&(device, inode >> LOW)) {
            Some(p) => *p,
            None if next < 1 << 16 => {
                n.prefixes.insert((device, inode >> LOW), next);
                next
            }
            None => {
                let told = std::mem::replace(&mut n.told, true);
                drop(n);
                if !told {
                    (self.tell)("9p: No more prefixes available for remapping inodes from host to guest.");
                }
                return Err(code::ENFILE);
            }
        };
        Ok(prefix << LOW | inode & ((1 << LOW) - 1))
    }
    fn stat(&self, it: &It) -> Done<Stat> {
        let s = rustix::fs::fstat(&it.fd)?;
        let own = self.own(it)?;
        Ok(Stat {
            id: self.number(s.st_dev as u64, s.st_ino as u64)?,
            mode: own.mode.unwrap_or(s.st_mode as u32),
            uid: own.uid.unwrap_or(s.st_uid as u32),
            gid: own.gid.unwrap_or(s.st_gid as u32),
            links: s.st_nlink as u64,
            rdev: own.rdev.unwrap_or(s.st_rdev as u64),
            size: s.st_size as u64,
            block: s.st_blksize as u32,
            blocks: s.st_blocks as u64,
            accessed: (s.st_atime as u64, s.st_atime_nsec as u32),
            modified: (s.st_mtime as u64, s.st_mtime_nsec as u32),
            changed: (s.st_ctime as u64, s.st_ctime_nsec as u32),
        })
    }
    fn change(&self, it: &It, what: &Change, writes: Option<&OwnedFd>) -> Done<()> {
        let mapped = self.setup.model.is_mapped();
        if let Some(bits) = what.mode {
            if mapped {
                let kind = self.stat(it)?.mode & kind::ALL;
                self.set_own(it, &Own { mode: Some(kind | bits), ..Own::default() })?;
            } else {
                rustix::fs::chmod(it.path(), mode(bits))?;
            }
        }
        if what.accessed.is_some() || what.modified.is_some() {
            let time = |w: Option<When>| match w {
                None => Timespec { tv_sec: 0, tv_nsec: UTIME_OMIT },
                Some(When::Now) => Timespec { tv_sec: 0, tv_nsec: UTIME_NOW },
                Some(When::At((s, ns))) => Timespec { tv_sec: s as i64, tv_nsec: ns.into() },
            };
            let times = Timestamps { last_access: time(what.accessed), last_modification: time(what.modified) };
            rustix::fs::utimensat(rustix::fs::CWD, it.path(), &times, AtFlags::empty())?;
        }
        if what.uid.is_some() || what.gid.is_some() || what.touched {
            if mapped && !what.touched {
                self.set_own(it, &Own { uid: what.uid, gid: what.gid, ..Own::default() })?;
            } else {
                let (uid, gid) = owner(what.uid, what.gid);
                let done = rustix::fs::chownat(&it.fd, "", uid, gid, AtFlags::EMPTY_PATH);
                if self.setup.model != Model::None {
                    done?;
                }
            }
        }
        if let Some(size) = what.size {
            match writes {
                Some(fd) => rustix::fs::ftruncate(fd, size)?,
                None => rustix::fs::ftruncate(self.open_it(it, OFlags::WRONLY)?, size)?,
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------- what is opened and made

    /// Opens what was found, to read or to write in it, if it is a plain file.
    fn open_it(&self, it: &It, how: OFlags) -> Done<OwnedFd> {
        match FileType::from_raw_mode(rustix::fs::fstat(&it.fd)?.st_mode) {
            FileType::RegularFile => {}
            FileType::Directory => return Err(code::EISDIR),
            _ => return Err(code::EACCES),
        }
        // By this path the last step is not a link: it is what is open.
        Ok(rustix::fs::open(it.path(), how | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())?)
    }
    /// What has just been made is of whom it has to be. If that cannot be, it goes away.
    fn settle(&self, at: &Place, new: &New, rdev: Option<u64>, folder: bool) -> Done<It> {
        let done = self.find(at).and_then(|it| {
            if self.setup.model.is_mapped() {
                self.set_own(&it, &Own { uid: Some(new.uid), gid: Some(new.gid).filter(|g| *g != u32::MAX), mode: Some(new.mode), rdev })?;
                return Ok(it);
            }
            let (uid, gid) = owner(Some(new.uid), Some(new.gid));
            let given = rustix::fs::chownat(&it.fd, "", uid, gid, AtFlags::EMPTY_PATH);
            if self.setup.model == Model::Passthrough {
                given?;
            }
            // After the owner, because that takes some of them away. A link has none.
            if new.mode & kind::ALL != kind::LINK {
                rustix::fs::chmod(it.path(), mode(new.mode))?;
            }
            Ok(it)
        });
        if done.is_err()
            && let Ok((up, name)) = self.up(at)
        {
            let _ = rustix::fs::unlinkat(up, name, if folder { AtFlags::REMOVEDIR } else { AtFlags::empty() });
        }
        done
    }
    fn flags(flags: u32) -> OFlags {
        let mut how = match flags & flag::HOW {
            0 => OFlags::RDONLY,
            flag::WRITE => OFlags::WRONLY,
            _ => OFlags::RDWR,
        };
        if flags & flag::APPEND != 0 {
            how |= OFlags::APPEND;
        }
        if flags & flag::EMPTY != 0 {
            how |= OFlags::TRUNC;
        }
        how
    }

    /// The name that an attribute of the guest has on the host.
    fn attribute_name(&self, name: &[u8]) -> Done<Vec<u8>> {
        let list = LISTS.contains(&name);
        match self.setup.model {
            Model::None if list => Err(code::EOPNOTSUPP),
            Model::Attributes if list => Ok([HIDDEN, name].concat()),
            _ if list || name.starts_with(b"user.") => Ok(name.to_vec()),
            _ => Err(code::EOPNOTSUPP),
        }
    }
    fn is_hidden(&self, name: &[u8]) -> bool {
        self.setup.model == Model::Attributes && name.starts_with(HIDDEN)
    }
}

struct Open {
    inner: Arc<Inner>,
    /// What is open to read and write is also what was found.
    it: It,
}
impl File for Open {
    fn read(&self, at: u64, to: &mut [u8]) -> Done<usize> {
        let mut done = 0;
        while done < to.len() {
            match rustix::io::pread(&self.it.fd, &mut to[done..], at.saturating_add(done as u64)) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(rustix::io::Errno::INTR) => {}
                Err(_) if done > 0 => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(done)
    }
    fn write(&self, at: u64, from: &[u8], _: &Wanted) -> Done<usize> {
        let mut done = 0;
        while done < from.len() {
            match rustix::io::pwrite(&self.it.fd, &from[done..], at.saturating_add(done as u64)) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(rustix::io::Errno::INTR) => {}
                Err(_) if done > 0 => break,
                Err(e) => return Err(e.into()),
            }
        }
        if self.inner.setup.at_once && done > 0 {
            // The system has no safe call to begin without waiting: it is asked to take them out of its memory, and it begins to write them.
            let _ = rustix::fs::fadvise(&self.it.fd, at, std::num::NonZeroU64::new(done as u64), rustix::fs::Advice::DontNeed);
        }
        Ok(done)
    }
    fn sync(&self, only_data: bool) -> Done<()> {
        Ok(if only_data { rustix::fs::fdatasync(&self.it.fd)? } else { rustix::fs::fsync(&self.it.fd)? })
    }
    fn stat(&self) -> Done<Stat> {
        self.inner.stat(&self.it)
    }
    fn change(&self, what: &Change) -> Done<()> {
        // If it was opened only to read, its size cannot be changed by it.
        let writes = rustix::fs::fcntl_getfl(&self.it.fd).is_ok_and(|f| f.intersects(OFlags::WRONLY | OFlags::RDWR));
        self.inner.change(&self.it, what, writes.then_some(&self.it.fd))
    }
}

struct OpenFolder {
    inner: Arc<Inner>,
    /// It has one place where it goes on, that is of all.
    fd: Mutex<OwnedFd>,
    device: u64,
    is_root: bool,
}
impl Folder for OpenFolder {
    fn list(&self, from: u64, give: &mut dyn FnMut(&Entry<'_>) -> bool) -> Done<()> {
        let fd = self.fd.lock().unwrap_or_else(PoisonError::into_inner);
        rustix::fs::seek(&*fd, rustix::fs::SeekFrom::Start(from))?;
        let mut room = [MaybeUninit::uninit(); 16384];
        let mut all = RawDir::new(&*fd, &mut room);
        while let Some(e) = all.next() {
            let e = e?;
            let name = e.file_name().to_bytes();
            if self.inner.is_kept(name) {
                continue;
            }
            // Above the root there is nothing: its number would be of something that is not shared.
            let inode = if self.is_root && name == b".." { rustix::fs::fstat(&*fd)?.st_ino as u64 } else { e.ino() };
            let kind = match e.file_type() {
                // It may be anything: whoever wants to know asks for its attributes.
                FileType::RegularFile if self.inner.setup.model.is_mapped() => 0,
                FileType::RegularFile => 8,
                FileType::Directory => 4,
                FileType::Symlink => 10,
                _ => 0,
            };
            if !give(&Entry { id: self.inner.number(self.device, inode)?, kind, at: e.next_entry_cookie(), name }) {
                break;
            }
        }
        Ok(())
    }
    fn sync(&self, only_data: bool) -> Done<()> {
        let fd = self.fd.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(if only_data { rustix::fs::fdatasync(&*fd)? } else { rustix::fs::fsync(&*fd)? })
    }
}

impl Local {
    /// `tell` is given what whoever looks after the machine should know.
    pub fn new(path: &std::path::Path, setup: Setup, tell: Tell) -> io::Result<Local> {
        let root = rustix::fs::open(path, OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?;
        Ok(Local(Arc::new(Inner { root, setup, numbers: Mutex::default(), beside: Mutex::new(()), tell })))
    }
    /// Only one that is not there. Its permissions on the host, and what the guest sees of it.
    fn made(&self, at: &Place, new: &New, rdev: Option<u64>, make: impl FnOnce(&OwnedFd, &[u8]) -> rustix::io::Result<()>) -> Done<()> {
        let (up, name) = self.0.up(at)?;
        make(&up, &name)?;
        self.0.settle(at, new, rdev, new.mode & kind::ALL == kind::FOLDER).map(drop)
    }
    /// A plain file with that inside.
    fn plain(up: &OwnedFd, name: &[u8], bits: u32, bytes: &[u8]) -> rustix::io::Result<()> {
        let fd = rustix::fs::openat(up, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, mode(bits))?;
        let mut done = 0;
        while done < bytes.len() {
            done += rustix::io::pwrite(&fd, &bytes[done..], done as u64)?;
        }
        Ok(())
    }
}

impl Files for Local {
    fn stat(&self, at: &Place) -> Done<Stat> {
        self.0.stat(&self.0.find(at)?)
    }
    fn open(&self, at: &Place, flags: u32) -> Done<Box<dyn File>> {
        let it = self.0.find(at)?;
        let fd = self.0.open_it(&it, Inner::flags(flags))?;
        Ok(Box::new(Open { inner: self.0.clone(), it: It { fd, up: it.up } }))
    }
    fn open_folder(&self, at: &Place) -> Done<Box<dyn Folder>> {
        let it = self.0.find(at)?;
        let fd = rustix::fs::openat(&it.fd, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?;
        let device = rustix::fs::fstat(&fd)?.st_dev as u64;
        Ok(Box::new(OpenFolder { inner: self.0.clone(), fd: Mutex::new(fd), device, is_root: at.is_root() }))
    }
    fn make_file(&self, at: &Place, flags: u32, new: &New) -> Done<Box<dyn File>> {
        let (up, name) = self.0.up(at)?;
        let bits = if self.0.setup.model.is_mapped() { self.0.setup.files } else { 0o600 };
        match Self::plain(&up, &name, bits, &[]) {
            Ok(()) => {
                let it = self.0.settle(at, &New { mode: kind::FILE | new.mode, ..*new }, None, false)?;
                let fd = self.0.open_it(&it, Inner::flags(flags))?;
                Ok(Box::new(Open { inner: self.0.clone(), it: It { fd, up: it.up } }))
            }
            Err(rustix::io::Errno::EXIST) if flags & flag::ONLY_NEW == 0 => self.open(at, flags),
            Err(e) => Err(e.into()),
        }
    }
    fn make_folder(&self, at: &Place, new: &New) -> Done<()> {
        let bits = if self.0.setup.model.is_mapped() { self.0.setup.folders } else { 0o700 };
        self.made(at, &New { mode: kind::FOLDER | new.mode, ..*new }, None, |up, name| rustix::fs::mkdirat(up, name, mode(bits)))
    }
    fn make_node(&self, at: &Place, (major, minor): (u32, u32), new: &New) -> Done<()> {
        let new = New { mode: if new.mode & kind::ALL == 0 { kind::FILE | new.mode } else { new.mode }, ..*new };
        let rdev = rustix::fs::makedev(major, minor);
        let kind = FileType::from_raw_mode(new.mode as _);
        if matches!(kind, FileType::Directory | FileType::Symlink | FileType::Unknown) {
            return Err(code::EINVAL);
        }
        if self.0.setup.model.is_mapped() {
            let is_device = matches!(kind, FileType::BlockDevice | FileType::CharacterDevice);
            return self.made(at, &new, is_device.then_some(rdev as u64), |up, name| Self::plain(up, name, self.0.setup.files, &[]));
        }
        self.made(at, &new, None, |up, name| rustix::fs::mknodat(up, name, kind, mode(0o600), rdev))
    }
    fn make_link(&self, at: &Place, target: &[u8], new: &New) -> Done<()> {
        let new = New { mode: kind::LINK | 0o777, ..*new };
        if self.0.setup.model.is_mapped() {
            return self.made(at, &new, None, |up, name| Self::plain(up, name, self.0.setup.files, target));
        }
        self.made(at, &new, None, |up, name| rustix::fs::symlinkat(target, up, name))
    }
    fn name_too(&self, old: &Place, new: &Place) -> Done<()> {
        let it = self.0.find(old)?;
        let (up, name) = self.0.up(new)?;
        rustix::fs::linkat(rustix::fs::CWD, it.path(), &up, &name, AtFlags::SYMLINK_FOLLOW)?;
        if self.0.setup.model == Model::Folder {
            let own = self.0.own(&it)?;
            let done = self.0.find(new).and_then(|new| self.0.set_own(&new, &own));
            if done.is_err() {
                let _ = rustix::fs::unlinkat(&up, &name, AtFlags::empty());
            }
            return done;
        }
        Ok(())
    }
    fn rename(&self, from: &Place, to: &Place) -> Done<()> {
        let ((from_up, from_name), (to_up, to_name)) = (self.0.up(from)?, self.0.up(to)?);
        if self.0.setup.model != Model::Folder {
            return Ok(rustix::fs::renameat(&from_up, &from_name, &to_up, &to_name)?);
        }
        let own = self.0.own(&self.0.find(from)?)?;
        rustix::fs::renameat(&from_up, &from_name, &to_up, &to_name)?;
        {
            let _one = self.0.beside.lock().unwrap_or_else(PoisonError::into_inner);
            self.0.leave_beside(&from_up, &from_name);
            // That of the one that was there before.
            self.0.leave_beside(&to_up, &to_name);
        }
        if own == Own::default() { Ok(()) } else { self.0.set_own(&self.0.find(to)?, &own) }
    }
    fn remove(&self, at: &Place, folder: bool) -> Done<()> {
        let (up, name) = self.0.up(at)?;
        let how = if folder { AtFlags::REMOVEDIR } else { AtFlags::empty() };
        if self.0.setup.model != Model::Folder {
            return Ok(rustix::fs::unlinkat(&up, &name, how)?);
        }
        let _one = self.0.beside.lock().unwrap_or_else(PoisonError::into_inner);
        if folder {
            // If something of the guest is still in it, this one is not empty either.
            let inside = self.0.reach(&at.names(), OFlags::DIRECTORY)?;
            match rustix::fs::unlinkat(&inside, BESIDE, AtFlags::REMOVEDIR) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(e) => return Err(e.into()),
            }
        }
        rustix::fs::unlinkat(&up, &name, how)?;
        self.0.leave_beside(&up, &name);
        Ok(())
    }
    fn target(&self, at: &Place) -> Done<Vec<u8>> {
        let it = self.0.find(at)?;
        if !self.0.setup.model.is_mapped() || FileType::from_raw_mode(rustix::fs::fstat(&it.fd)?.st_mode) == FileType::Symlink {
            return Ok(rustix::fs::readlinkat(&it.fd, "", Vec::new())?.into_bytes());
        }
        if self.0.stat(&it)?.mode & kind::ALL != kind::LINK {
            return Err(code::EINVAL);
        }
        let fd = self.0.open_it(&it, OFlags::RDONLY)?;
        let mut bytes = vec![0; 4096];
        let n = rustix::io::pread(&fd, &mut bytes[..], 0)?;
        bytes.truncate(n);
        Ok(bytes)
    }
    fn change(&self, at: &Place, what: &Change) -> Done<()> {
        self.0.change(&self.0.find(at)?, what, None)
    }
    fn space(&self, at: &Place) -> Done<Space> {
        let it = self.0.find(at)?;
        let (s, v) = (rustix::fs::fstatfs(&it.fd)?, rustix::fs::fstatvfs(&it.fd)?);
        Ok(Space {
            kind: s.f_type as u32,
            block: u32::try_from(v.f_bsize).unwrap_or(4096),
            blocks: s.f_blocks as u64,
            free: s.f_bfree as u64,
            left: s.f_bavail as u64,
            files: s.f_files as u64,
            files_free: s.f_ffree as u64,
            id: v.f_fsid,
            longest: v.f_namemax as u32,
        })
    }

    fn attributes(&self, at: &Place) -> Done<Vec<u8>> {
        let path = self.0.find(at)?;
        let mut all = vec![0; 65536];
        let n = rustix::fs::listxattr(path.path(), &mut all[..])?;
        let mut names = Vec::new();
        for name in all[..n].split(|b| *b == 0).filter(|n| !n.is_empty()) {
            let own = match name.strip_prefix(HIDDEN) {
                Some(rest) if self.0.setup.model == Model::Attributes => {
                    if !LISTS.contains(&rest) {
                        continue;
                    }
                    rest
                }
                _ => name,
            };
            if self.0.attribute_name(own).is_ok() {
                names.extend(own);
                names.push(0);
            }
        }
        Ok(names)
    }
    fn attribute(&self, at: &Place, name: &[u8]) -> Done<Vec<u8>> {
        if self.0.is_hidden(name) {
            return Err(code::ENODATA);
        }
        self.0.find(at)?.attribute(&self.0.attribute_name(name)?)?.ok_or(code::ENODATA)
    }
    fn set_attribute(&self, at: &Place, name: &[u8], value: &[u8], flags: u32) -> Done<()> {
        if self.0.is_hidden(name) {
            return Err(code::EACCES);
        }
        Ok(rustix::fs::setxattr(self.0.find(at)?.path(), self.0.attribute_name(name)?, value, XattrFlags::from_bits_truncate(flags))?)
    }
    fn remove_attribute(&self, at: &Place, name: &[u8]) -> Done<()> {
        if self.0.is_hidden(name) {
            return Err(code::EACCES);
        }
        match rustix::fs::removexattr(self.0.find(at)?.path(), self.0.attribute_name(name)?) {
            // To take a list away from where there is none is no mistake.
            Err(rustix::io::Errno::NODATA) if LISTS.contains(&name) => Ok(()),
            done => Ok(done?),
        }
    }
}

#[cfg(test)]
mod tests;
