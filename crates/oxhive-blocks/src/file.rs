// From: block/file-posix.c, util/osdep.c, block.c
// Copyright (c) 2003, 2006 Fabrice Bellard
// Copyright (c) 2020 Virtuozzo International GmbH.
// The whole notices are in NOTICES.md.
//! A file or a drive of the system.
//!
//! Who uses a file says so with locks on some of its bytes, as QEMU does, so that either sees the other: byte 100 + n is held by whoever does what
//! the bit n of [`perm`] says, and byte 200 + n by whoever does not let others do it. They belong to the open file (OFD), so they go with it.

use crate::bytes::{Bytes, Stretch, Zeros};
use crate::node::Preallocation;
use crate::{Error, Result};

pub use sys::FileBytes;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use sys::{Trial, reach_of, set_trial};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cache {
    #[default]
    Writeback,
    None,
    /// The file does not wait for the drive after each write: a disk that is opened by its name does (`open`), once for all that a write touches.
    Writethrough,
    Directsync,
    Unsafe,
}

impl Cache {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "writeback" => Self::Writeback,
            "none" | "off" => Self::None,
            "writethrough" => Self::Writethrough,
            "directsync" => Self::Directsync,
            "unsafe" => Self::Unsafe,
            _ => return None,
        })
    }

    /// Without the memory of the system in between.
    pub fn direct(self) -> bool {
        matches!(self, Self::None | Self::Directsync)
    }

    /// Each write waits for the drive.
    pub fn through(self) -> bool {
        matches!(self, Self::Writethrough | Self::Directsync)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Access {
    pub write: bool,
    pub resize: bool,
    /// Others may be writing in it.
    pub share: bool,
    /// Nobody may write in it meanwhile, not even in a raw one: to copy it.
    pub still: bool,
    pub cache: Cache,
    /// Discarding gives the room back. If not, it does nothing.
    pub unmap: bool,
    /// No format is guessed. One that nobody says is an error in what can be written and in what is behind a disk; what is only read is raw, or an error if it
    /// looks like anything else. For the disks of a machine, whose guest writes the bytes from which it would be guessed.
    pub said: bool,
    /// Only to look at it for now, whatever the options say: it is not written nor locked. Another computer has it.
    pub look: bool,
    /// Nobody is kept out of the file, and it is not looked whether somebody else has it: `locking=off`.
    pub unguarded: bool,
    /// Another computer had it until now, so nothing that the system remembers of it is good.
    pub fresh: bool,
}

/// What somebody does with a file, or lets others do.
pub(crate) mod perm {
    pub const READ: u8 = 1;
    pub const WRITE: u8 = 2;
    /// Writing what was already there.
    pub const UNCHANGED: u8 = 4;
    pub const RESIZE: u8 = 8;
    pub const ALL: u8 = 15;
    /// What is let to others by whoever counts on it not changing.
    pub const STILL: u8 = READ | UNCHANGED;

    pub fn name(bit: u8) -> &'static str {
        match bit {
            READ => "consistent read",
            WRITE => "write",
            UNCHANGED => "write unchanged",
            _ => "resize",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Driver {
    File,
    Device,
    /// A drive whose disk can be taken out. It is used as any other device.
    Cdrom,
}

impl Driver {
    pub fn text(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Device => "host_device",
            Self::Cdrom => "host_cdrom",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::File, Self::Device, Self::Cdrom].into_iter().find(|d| d.text() == text)
    }

    /// Of a path that is taken as it is.
    pub fn of(path: &str) -> Self {
        if path.starts_with("/dev/cdrom") || sys::is_device(path) { Self::Device } else { Self::File }
    }
}

/// Whether it begins with `protocol:`.
pub(crate) fn has_protocol(name: &str) -> bool {
    name.find([':', '/']).is_some_and(|at| name.as_bytes()[at] == b':')
}

/// The path of a name that may begin with `file:` or `host_device:`.
pub(crate) fn place(name: &str) -> Result<(String, Driver)> {
    // Before the protocol: names of devices with a colon in them are common.
    if Driver::of(name) == Driver::Device {
        return Ok((name.to_string(), Driver::Device));
    }
    if !has_protocol(name) {
        return Ok((name.to_string(), Driver::File));
    }
    let (protocol, rest) = name.split_once(':').expect("it has one");
    let Some(driver) = Driver::parse(protocol) else {
        // Those that are opened without coming here.
        if ["null-co", "null-aio", "blkdebug"].contains(&protocol) {
            return Err(Error::new(crate::error::code::ENOTSUP, format!("Protocol driver '{protocol}' does not support image creation")));
        }
        let short: String = protocol.chars().take(127).collect();
        return Err(Error::invalid(format!("Unknown protocol '{short}'")));
    };
    // What is left may look as if it had another protocol, and it has not.
    Ok((if has_protocol(rest) { format!("./{rest}") } else { rest.to_string() }, driver))
}

/// What is done with a file that is used like that, and what others may do meanwhile. `tables`: they cannot change under whoever reads them.
pub(crate) fn needs(how: Access, tables: bool) -> (u8, u8) {
    let mut does = perm::READ;
    if how.write {
        does |= perm::WRITE;
        if tables || how.resize {
            does |= perm::RESIZE;
        }
    }
    let still = (tables || how.still) && !how.share;
    (does, if still { perm::STILL } else { perm::ALL })
}

fn needs_name(driver: Driver) -> Error {
    Error::invalid(format!("The '{}' block driver requires a file name", driver.text()))
}

impl FileBytes {
    /// With the locks of whoever uses all of it as it is.
    pub fn open(name: &str, how: Access) -> Result<Self> {
        let (path, driver) = place(name)?;
        let file = Self::open_unlocked(&path, driver, how)?;
        let mut does = perm::READ;
        if how.write {
            does |= perm::WRITE;
            if how.resize {
                does |= perm::RESIZE;
            }
        }
        file.lock(does, if how.still && !how.share { perm::STILL } else { perm::ALL })?;
        Ok(file)
    }

    /// Empties the file, or makes it, and leaves it with that length up to the next sector. A drive has to be there, and be as long.
    pub fn create(name: &str, len: u64, preallocation: Preallocation) -> Result<()> {
        let (path, driver) = place(name)?;
        let len = len.checked_next_multiple_of(512).filter(|&n| n <= i64::MAX as u64).ok_or(Error::code(crate::error::code::EFBIG))?;
        match driver {
            Driver::File => Self::create_file(&path, len, preallocation),
            _ => Self::create_on_device(&path, len, preallocation),
        }
    }

    fn create_on_device(path: &str, len: u64, preallocation: Preallocation) -> Result<()> {
        if preallocation != Preallocation::Off {
            return Err(Error::new(crate::error::code::ENOTSUP, format!("Unsupported preallocation mode '{}'", preallocation.text())));
        }
        let how = Access { write: true, resize: true, unmap: true, ..Access::default() };
        let file = Self::open_unlocked(path, Driver::Device, how)
            .and_then(|f| f.lock(perm::READ | perm::WRITE | perm::RESIZE, perm::ALL).map(|()| f))
            .map_err(|e| {
                e.before(
                    "Protocol driver 'host_device' does not support creating new images, so an existing image must be selected as the target; \
                     however, opening the given target as an existing image failed: ",
                )
            })?;
        let there = file.len()?;
        if len > there {
            return Err(Error::invalid("Cannot grow device files"));
        }
        // What was there before could be taken for an image.
        file.zero(0, there.min(512), Zeros { unmap: true, fast: false }).map_err(|e| e.at("Failed to clear the new image's first sector"))
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use crate::door::{Door, In, Leave};
    use crate::aligned::Room;
    use crate::error::code::*;
    use crate::error::strerror;
    use rustix::fs::{AtFlags, FallocateFlags, SeekFrom, StatxFlags, fallocate, fstatfs, seek, statx};
    use rustix::io::Errno;
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, IoSlice};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    /// How long a lock of somebody else is waited for.
    const ENDING: Duration = Duration::from_millis(50);
    /// The most that is copied at once.
    const CHUNK: usize = 1 << 20;
    const EROFS: i32 = 30;
    const NFS: i128 = 0x6969;

    pub struct FileBytes {
        file: File,
        name: String,
        device: bool,
        /// Offsets, lengths and memory have to be multiples of these.
        direct: AtomicU64,
        flushes: AtomicBool,
        unmap: AtomicBool,
        /// Whoever keeps a disk inside says what may go, whatever was asked for of that disk.
        judged: AtomicBool,
        /// What was locked last: what is done with it, and what others may do.
        held: Mutex<Option<(u8, u8)>>,
        /// And before nobody else was let in.
        before: Mutex<Option<(u8, u8)>>,
        lacks: Lacks,
        /// Whoever rewrites a block to change a part of it is alone (only with `direct`).
        blocks: Door,
        spare: Mutex<Vec<Room>>,
        /// Goes up after each change.
        changes: AtomicU64,
        syncs: Mutex<Syncs>,
        synced: Condvar,
        /// The last stretch that was seen to be data: to ask less, because some systems go over the whole file for it.
        data: Mutex<(u64, u64)>,
        /// It is one that somebody else opened.
        set: Option<std::sync::Arc<crate::sets::Used>>,
        /// What the system remembers of it is to be forgotten when it is locked.
        fresh: AtomicBool,
        unguarded: bool,
        /// Another one has it now.
        gone: AtomicBool,
        /// Its lock went away.
        lost: AtomicBool,
    }

    #[derive(Clone, Copy, Debug)]
    struct Alignment {
        offset: usize,
        memory: usize,
    }

    /// What this file was seen not to know.
    #[derive(Default)]
    struct Lacks {
        zero_range: AtomicBool,
        punch: AtomicBool,
        seek: AtomicBool,
    }

    #[derive(Default)]
    struct Syncs {
        /// The changes that are on the drive for sure.
        kept: u64,
        busy: bool,
        failed: Option<i32>,
    }

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn aligned(bytes: &[u8], to: usize) -> bool {
        (bytes.as_ptr() as usize).is_multiple_of(to)
    }

    fn code_of(e: &std::io::Error) -> i32 {
        e.raw_os_error().unwrap_or(EIO)
    }

    fn error(e: Errno) -> Error {
        Error::code(e.raw_os_error())
    }

    /// The end, if the system can say it.
    fn end_of(at: u64, len: u64) -> Result<u64> {
        at.checked_add(len).filter(|&end| end <= i64::MAX as u64).ok_or(Error::code(EINVAL))
    }

    pub(super) fn is_device(path: &str) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.file_type().is_block_device() || m.file_type().is_char_device())
    }

    fn ioctl<T>(file: &File, request: u32, with: &mut T) -> std::io::Result<()> {
        // SAFETY: each caller gives the type that its request reads or writes, and it lives until the call ends.
        let r = unsafe { libc::ioctl(file.as_raw_fd(), request as _, with as *mut T) };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    const BLKROGET: u32 = 0x125e;
    const BLKDISCARD: u32 = 0x1277;
    const FS_IOC_FSGETXATTR: u32 = 0x801c_581f;
    const FS_IOC_FSSETXATTR: u32 = 0x401c_5820;
    const FS_XFLAG_EXTSIZE: u32 = 0x800;

    #[repr(C)]
    #[derive(Default)]
    struct Fsxattr {
        xflags: u32,
        extsize: u32,
        nextents: u32,
        projid: u32,
        cowextsize: u32,
        pad: [u8; 8],
    }

    /// One byte of the file: `F_RDLCK`, `F_WRLCK`, `F_UNLCK`. With `ask`, whether it could be taken.
    fn lock_byte(file: &File, at: i64, kind: i32, ask: bool) -> std::result::Result<(), i32> {
        let mut l = libc::flock { l_type: kind as _, l_whence: libc::SEEK_SET as _, l_start: at, l_len: 1, l_pid: 0 };
        let what = if ask { libc::F_OFD_GETLK } else { libc::F_OFD_SETLK };
        loop {
            // SAFETY: the descriptor is open, and the system reads and writes only `l`, which is of the type that these two ask for.
            if unsafe { libc::fcntl(file.as_raw_fd(), what, &mut l) } != -1 {
                return if ask && l.l_type != libc::F_UNLCK as libc::c_short { Err(EAGAIN) } else { Ok(()) };
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != ErrorKind::Interrupted {
                return Err(code_of(&e));
            }
        }
    }

    /// These locks and no other, without a look at those of others.
    fn only(file: &File, (does, lets): (u8, u8)) -> Result<()> {
        for (base, mask) in [(100, does), (200, !lets)] {
            for n in 0..4 {
                let kind = if mask & 1 << n != 0 { libc::F_RDLCK } else { libc::F_UNLCK };
                match lock_byte(file, base + n, kind, false) {
                    Ok(()) => {}
                    Err(EINVAL) => return Ok(()),
                    Err(e) => return Err(lock_error(e, format!("Failed to lock byte {}", base + n))),
                }
            }
        }
        Ok(())
    }

    /// `mounts`: what the system says of them in `mountinfo`. `mount`: the number of the one where the file is. `again`: what the system says of
    /// whether NFS takes a lock again by itself after it was lost: then another one may have had the file in between, and nobody is told.
    pub(crate) fn reach_of(mounts: &str, mount: u64, again: Option<&str>) -> Option<bool> {
        let line = mounts.lines().find(|l| l.split(' ').next().and_then(|n| n.parse().ok()) == Some(mount))?;
        let mut words = line.split_once(" - ")?.1.split(' ');
        let (kind, options) = (words.next()?, words.nth(1)?);
        let has = |o: &str| options.split(',').any(|x| x == o);
        match kind {
            "nfs4" if again.is_none() => None,
            "nfs4" if again.is_some_and(|a| a.trim() != "N") => Some(false),
            // Nobody else has the drive of these, or it would be broken whatever the locks say.
            "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "zfs" | "f2fs" | "vfat" | "exfat" | "tmpfs" | "ramfs" => Some(false),
            // The system writes it always. `flock` is of the other kind of locks, that are not used here.
            "nfs" | "nfs4" if has("local_lock=none") || has("local_lock=flock") => Some(!has("nolock")),
            "nfs" | "nfs4" if has("local_lock=all") || has("local_lock=posix") => Some(false),
            // In those of several computers it depends on what they are mounted with and on the programs that keep them together.
            _ => None,
        }
    }

    /// For the tests, a file as if it were of a server, by its name.
    #[cfg(test)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Trial {
        Well,
        /// Nothing can be written, and it reads.
        Fails,
        /// Its lock is not there any more.
        Lost,
    }
    #[cfg(test)]
    static TRIALS: Mutex<Vec<(String, Trial)>> = Mutex::new(Vec::new());
    #[cfg(test)]
    pub(crate) fn set_trial(name: &str, how: Trial) {
        let mut t = lock(&TRIALS);
        t.retain(|(n, _)| n != name);
        t.push((name.into(), how));
    }
    #[cfg(test)]
    fn trial(name: &str) -> Option<Trial> {
        lock(&TRIALS).iter().find(|(n, _)| n == name).map(|(_, t)| *t)
    }

    fn lock_error(code: i32, message: String) -> Error {
        // The hint says what it is, and "Resource temporarily unavailable" would not.
        if code == EAGAIN || code == EACCES { Error::new(code, message) } else { Error::code(code).at(message) }
    }

    impl FileBytes {
        /// Nobody knows yet that it is in use: to look at what it is.
        pub(crate) fn open_unlocked(path: &str, driver: Driver, how: Access) -> Result<Self> {
            if path.is_empty() {
                return Err(needs_name(driver));
            }
            if how.write && how.share {
                return Err(Error::invalid("force-share=on can only be used with read-only images"));
            }
            let regular = || Error::invalid(format!("'file' driver requires '{path}' to be a regular file"));
            // It would wait until somebody opened the other end.
            if std::fs::metadata(path).is_ok_and(|m| m.file_type().is_fifo()) {
                return Err(regular());
            }
            let direct = how.cache.direct();
            let open = |flags| OpenOptions::new().read(true).write(how.write).custom_flags(flags).open(path);
            let given = crate::sets::open(path, how.write, direct, how.look).transpose()?;
            let (file, set) = given.map_or((None, None), |(f, set)| (Some(f), Some(set)));
            let file = file.map_or_else(|| open(if direct { libc::O_DIRECT } else { 0 }).map_err(|e| {
                let code = code_of(&e);
                if code == EINVAL && direct && open(0).is_ok() {
                    return Error::invalid(format!("Could not open '{path}': filesystem does not support O_DIRECT"));
                }
                Error::new(if code == EROFS { EACCES } else { code }, format!("Could not open '{path}': {}", strerror(code)))
            }), Ok)?;
            let kind = file.metadata().map_err(|e| Error::from(e).at("Could not stat file"))?.file_type();
            if how.write && kind.is_block_device() {
                let mut only_read: libc::c_int = 0;
                let said = ioctl(&file, BLKROGET, &mut only_read).map_err(Error::from);
                said.and(if only_read != 0 { Err(Error::code(EACCES)) } else { Ok(()) }).map_err(|e| e.at("The device is not writable"))?;
            }
            match driver {
                Driver::File if !kind.is_file() => return Err(regular()),
                Driver::Device | Driver::Cdrom if !kind.is_block_device() && !kind.is_char_device() => {
                    return Err(Error::invalid(format!("'{}' driver requires '{path}' to be either a character or block device", driver.text())));
                }
                _ => {}
            }
            let mut f = Self::of(file, path, driver != Driver::File);
            f.set = set;
            f.fresh = AtomicBool::new(how.fresh);
            f.unguarded = how.unguarded;
            let a = if direct { Self::alignment(&f.file, f.device)? } else { None };
            f.used_as(how, a);
            Ok(f)
        }

        fn of(file: File, name: &str, device: bool) -> Self {
            Self {
                file,
                name: name.to_string(),
                device,
                direct: AtomicU64::new(0),
                flushes: AtomicBool::new(true),
                unmap: AtomicBool::new(true),
                judged: AtomicBool::new(false),
                held: Mutex::default(),
                before: Mutex::default(),
                lacks: Lacks::default(),
                blocks: Door::default(),
                spare: Mutex::default(),
                changes: AtomicU64::new(1),
                syncs: Mutex::default(),
                synced: Condvar::new(),
                data: Mutex::new((0, 0)),
                set: None,
                fresh: AtomicBool::new(false),
                unguarded: false,
                gone: AtomicBool::new(false),
                lost: AtomicBool::new(false),
            }
        }

        /// What tells it apart from any other file, whatever its name.
        #[allow(dead_code)]
        pub(crate) fn id(&self) -> Result<(u64, u64)> {
            let m = self.file.metadata()?;
            Ok(if self.device { (u64::MAX, m.rdev()) } else { (m.dev(), m.ino()) })
        }

        fn used_as(&self, how: Access, direct: Option<Alignment>) {
            self.direct.store(direct.map_or(0, |a| (a.offset as u64) << 32 | a.memory as u64), Release);
            self.flushes.store(how.cache != Cache::Unsafe, Release);
            self.unmap.store(how.unmap || self.judged.load(Acquire), Release);
        }

        /// From now on a format decides what is let go of the file: also what a disk that ignores the discards of its guest no longer uses.
        pub(crate) fn judged(&self) {
            self.judged.store(true, Release);
            self.unmap.store(true, Release);
        }

        /// Whether a flush now has nothing to wait for.
        #[cfg(test)]
        pub(crate) fn kept(&self) -> bool {
            lock(&self.syncs).kept >= self.changes.load(Acquire)
        }

        fn direct(&self) -> Option<Alignment> {
            let a = self.direct.load(Acquire);
            (a != 0).then_some(Alignment { offset: (a >> 32) as usize, memory: a as u32 as usize })
        }

        /// `does` and `lets` are of [`perm`]. If somebody else is in the way, it is not to be used.
        pub(crate) fn lock(&self, does: u8, lets: u8) -> Result<()> {
            if !self.unguarded {
                let mut held = lock(&self.held);
                let mut before = lock(&self.before);
                // Whoever has it alone goes on having it, and gives back what is asked for now.
                let now = if before.is_some() { 0 } else { lets };
                if let Err(e) = self.take(*held, does, now) {
                    // To close it would not be enough: whoever opened it has it open.
                    if self.set.is_some() {
                        _ = only(&self.file, held.unwrap_or((0, perm::ALL)));
                    }
                    return Err(e);
                }
                *held = Some((does, now));
                if before.is_some() {
                    *before = Some((does, lets));
                }
            }
            if self.fresh.swap(false, AcqRel) {
                // Of a disk that several computers share, the system does not know that another one wrote it.
                rustix::fs::fadvise(&self.file, 0, None, rustix::fs::Advice::DontNeed).map_err(|e| error(e).at("Failed to invalidate the page cache"))?;
            }
            Ok(())
        }

        /// `now`: what is held. After an error some more may be.
        fn take(&self, now: Option<(u8, u8)>, does: u8, lets: u8) -> Result<()> {
            let begun = Instant::now();
            while let Err(e) = self.lock_file(does, lets) {
                // A program that has just been stopped has them until the system has ended it. What was taken here meanwhile would be in the way of others.
                let wait = matches!(e.code, EAGAIN | EACCES) && begun.elapsed() < ENDING;
                if !wait || only(&self.file, now.unwrap_or((0, perm::ALL))).is_err() {
                    return Err(e);
                }
                std::thread::sleep(ENDING / 5);
            }
            Ok(())
        }

        /// Whether it is still ours.
        fn ours(&self) -> Result<()> {
            if self.gone.load(Acquire) {
                return Err(crate::bytes::gone());
            }
            if self.lost.load(Acquire) { Err(crate::door::lost()) } else { Ok(()) }
        }

        /// Of an error of the system, whether it is because the lock is not ours any more. To ask for the lock says nothing: the system answers what it remembers, or takes a new one
        /// after somebody else has had the file. But one that lost it cannot read either. If it is not known, it is taken for lost.
        fn why(&self, e: Error) -> Error {
            if e.code != EIO || lock(&self.held).is_none() || self.locks_reach() != Some(true) {
                return e;
            }
            if self.lost.load(Acquire) || self.reads().is_err() {
                self.lost.store(true, Release);
                return crate::door::lost();
            }
            e
        }

        /// The first block, from the drive and not from the memory of the system.
        fn reads(&self) -> std::io::Result<()> {
            use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
            #[cfg(test)]
            if trial(&self.name) == Some(Trial::Lost) {
                return Err(std::io::Error::from_raw_os_error(EIO));
            }
            static ONE: Mutex<()> = Mutex::new(());
            let _one = lock(&ONE);
            let flags = fcntl_getfl(&self.file)?;
            fcntl_setfl(&self.file, flags | OFlags::DIRECT)?;
            let mut room = Room::new(4096, 4096);
            let read = self.file.read_at(&mut room[..4096], 0);
            fcntl_setfl(&self.file, flags)?;
            read.map(drop)
        }

        fn unlock(&self) -> Result<()> {
            let mut held = lock(&self.held);
            if held.is_some() {
                only(&self.file, (0, perm::ALL))?;
                (*held, *lock(&self.before)) = (None, None);
            }
            Ok(())
        }

        fn lock_file(&self, does: u8, lets: u8) -> Result<()> {
            let bits = || (0..4).map(|n| (n as i64, 1u8 << n));
            // All of them before looking: of two that come at once, at least one sees the other.
            for (base, mask) in [(100, does), (200, !lets)] {
                for (n, _) in bits().filter(|(_, bit)| mask & bit != 0) {
                    match lock_byte(&self.file, base + n, libc::F_RDLCK, false) {
                        Ok(()) => {}
                        // A system without these locks.
                        Err(EINVAL) => return Ok(()),
                        Err(e) => return Err(lock_error(e, format!("Failed to lock byte {}", base + n))),
                    }
                }
            }
            for (base, mask, shared) in [(200, does, ""), (100, !lets, "shared ")] {
                for (n, bit) in bits().filter(|(_, bit)| mask & bit != 0) {
                    lock_byte(&self.file, base + n, libc::F_WRLCK, true).map_err(|e| {
                        lock_error(e, format!("Failed to get {shared}\"{}\" lock", perm::name(bit)))
                            .hint(format!("Is another process using the image [{}]?\n", self.name))
                    })?;
                }
            }
            Ok(())
        }

        pub(super) fn create_file(path: &str, len: u64, preallocation: Preallocation) -> Result<()> {
            let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o644).open(path).map_err(|e| {
                let code = code_of(&e);
                Error::new(code, format!("Could not create '{path}': {}", strerror(code)))
            })?;
            let file = Self::of(file, path, false);
            file.lock(perm::WRITE | perm::RESIZE, perm::ALL & !perm::RESIZE)?;
            file.set_len(0)?;
            // Pieces of 1 MiB, for the systems that would break it in many small ones. Whoever does not know it, does without.
            let mut a = Fsxattr::default();
            if ioctl(&file.file, FS_IOC_FSGETXATTR, &mut a).is_ok() {
                a.xflags |= FS_XFLAG_EXTSIZE;
                a.extsize = 1 << 20;
                let _ = ioctl(&file.file, FS_IOC_FSSETXATTR, &mut a);
            }
            match preallocation {
                Preallocation::Off => file.set_len(len),
                Preallocation::Metadata => Err(Error::new(ENOTSUP, "Unsupported preallocation mode: metadata")),
                Preallocation::Falloc => file.reserve(0, len, false),
                Preallocation::Full => file.reserve(0, len, true),
            }
        }

        /// None: any will do.
        fn alignment(file: &File, device: bool) -> Result<Option<Alignment>> {
            if fstatfs(file).is_ok_and(|s| i128::from(s.f_type) == NFS) {
                return Ok(None);
            }
            let (mut offset, mut memory) = (0, 0);
            if let Ok(s) = statx(file, "", AtFlags::EMPTY_PATH, StatxFlags::DIOALIGN)
                && s.stx_mask & StatxFlags::DIOALIGN.bits() != 0
            {
                (offset, memory) = (s.stx_dio_offset_align as usize, s.stx_dio_mem_align as usize);
            }
            if offset == 0 && device {
                offset = rustix::fs::ioctl_blksszget(file).unwrap_or(0) as usize;
            }
            // Nobody says it, so it is tried. If one byte can be read alone, trying says nothing, and 4096 is right everywhere.
            const TRY: [usize; 5] = [1, 512, 1024, 2048, 4096];
            let mut room = Room::new(8192, 4096);
            let mut can = |from: usize, len: usize| {
                !matches!(file.read_at(&mut room[from..from + len], 0), Err(e) if e.raw_os_error() == Some(EINVAL))
            };
            if offset == 0 {
                offset = TRY.into_iter().find(|&n| can(0, n)).map_or(0, |n| if n == 1 { 4096 } else { n });
            }
            if memory == 0 {
                memory = TRY.into_iter().find(|&n| can(n, 4096)).map_or(0, |n| if n == 1 { offset } else { n });
            }
            if !offset.is_power_of_two() || !memory.is_power_of_two() || offset.max(memory) > CHUNK {
                return Err(Error::invalid("Could not find working O_DIRECT alignment").hint("Try cache.direct=off\n"));
            }
            Ok(Some(Alignment { offset, memory }))
        }

        fn room(&self, len: usize, a: Alignment) -> Room {
            let mut spare = lock(&self.spare);
            match spare.iter().position(|r| r.len() >= len) {
                Some(n) => spare.swap_remove(n),
                None => Room::new(len, a.memory),
            }
        }

        fn give_back(&self, room: Room) {
            let mut spare = lock(&self.spare);
            if spare.len() >= 4 {
                spare.remove(0);
            }
            spare.push(room);
        }

        fn shared(&self) -> Option<In<'_>> {
            self.direct().and_then(|_| self.blocks.enter().ok())
        }

        fn changed(&self) {
            self.changes.fetch_add(1, AcqRel);
        }

        /// How much there was. The rest is filled with zeros.
        fn read_plain(&self, at: u64, into: &mut [u8]) -> Result<usize> {
            let mut done = 0;
            while done < into.len() {
                match self.file.read_at(&mut into[done..], at + done as u64) {
                    Ok(0) => break,
                    Ok(n) => {
                        done += n;
                        // Without the memory of the system only the end is short, and asking from there would be refused.
                        if self.direct().is_some_and(|a| !n.is_multiple_of(a.offset)) {
                            break;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(self.why(e.into())),
                }
            }
            into[done..].fill(0);
            Ok(done)
        }

        fn read_direct(&self, a: Alignment, mut at: u64, mut into: &mut [u8]) -> Result<()> {
            while !into.is_empty() {
                let skip = at as usize % a.offset;
                let whole = into.len() - into.len() % a.offset;
                let n = if skip == 0 && whole > 0 && aligned(into, a.memory) {
                    self.read_plain(at, &mut into[..whole])?;
                    whole
                } else {
                    let mut n = into.len().min(CHUNK - skip);
                    // After the first block the rest may go without copying it.
                    let first = a.offset - skip;
                    if n > 2 * a.offset && aligned(&into[first..], a.memory) {
                        n = first;
                    }
                    let len = (skip + n).next_multiple_of(a.offset);
                    let mut room = self.room(len, a);
                    let read = self.read_plain(at - skip as u64, &mut room[..len]);
                    into[..n].copy_from_slice(&room[skip..skip + n]);
                    self.give_back(room);
                    read?;
                    n
                };
                at += n as u64;
                into = &mut into[n..];
            }
            Ok(())
        }

        fn write_plain(&self, mut at: u64, mut from: &[u8]) -> Result<()> {
            #[cfg(test)]
            if trial(&self.name).is_some_and(|t| t != Trial::Well) {
                return Err(self.why(Error::code(EIO)));
            }
            while !from.is_empty() {
                match self.file.write_at(from, at) {
                    Ok(0) => return Err(Error::code(EINVAL)),
                    Ok(n) => {
                        at += n as u64;
                        from = &from[n..];
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(self.why(e.into())),
                }
            }
            Ok(())
        }

        fn write_direct(&self, a: Alignment, mut at: u64, mut from: &[u8]) -> Result<()> {
            while !from.is_empty() {
                let skip = at as usize % a.offset;
                let whole = from.len() - from.len() % a.offset;
                let n = if skip != 0 || whole == 0 {
                    let n = from.len().min(a.offset - skip);
                    self.change_block(a, at - skip as u64, skip, &from[..n])?;
                    n
                } else if aligned(from, a.memory) {
                    let _shared = self.shared();
                    self.write_plain(at, &from[..whole])?;
                    whole
                } else {
                    let n = whole.min(CHUNK);
                    let mut room = self.room(n, a);
                    room[..n].copy_from_slice(&from[..n]);
                    let shared = self.shared();
                    let done = self.write_plain(at, &room[..n]);
                    drop(shared);
                    self.give_back(room);
                    done?;
                    n
                };
                at += n as u64;
                from = &from[n..];
            }
            Ok(())
        }

        /// Writes a part of one block. The file is not left longer than what was asked.
        fn change_block(&self, a: Alignment, at: u64, skip: usize, from: &[u8]) -> Result<()> {
            let mut room = self.room(a.offset, a);
            let b = &mut room[..a.offset];
            let alone = self.blocks.alone()?;
            let done = (|| {
                let there = self.read_plain(at, b)?;
                b[skip..skip + from.len()].copy_from_slice(from);
                self.write_plain(at, b)?;
                let there = there.max(skip + from.len());
                if there < a.offset && !self.device {
                    self.file.set_len(at + there as u64)?;
                }
                Ok(())
            })();
            drop(alone);
            self.give_back(room);
            done
        }

        fn write_parts(&self, mut at: u64, from: &[&[u8]]) -> Result<()> {
            #[cfg(test)]
            if trial(&self.name).is_some_and(|t| t != Trial::Well) {
                return Err(self.why(Error::code(EIO)));
            }
            let mut slices: Vec<IoSlice> = from.iter().filter(|p| !p.is_empty()).map(|p| IoSlice::new(p)).collect();
            let mut left = &mut slices[..];
            while !left.is_empty() {
                match rustix::io::pwritev(&self.file, &left[..left.len().min(1024)], at) {
                    Ok(0) => return Err(Error::code(EINVAL)),
                    Ok(n) => {
                        at += n as u64;
                        IoSlice::advance_slices(&mut left, n);
                    }
                    Err(Errno::INTR) => {}
                    Err(e) => return Err(self.why(error(e))),
                }
            }
            Ok(())
        }

        fn fallocate(&self, mode: FallocateFlags, at: u64, len: u64) -> std::result::Result<(), i32> {
            let _shared = self.shared();
            loop {
                match fallocate(&self.file, mode, at, len) {
                    Ok(()) => return Ok(()),
                    Err(Errno::INTR) => {}
                    Err(Errno::NODEV | Errno::NOSYS | Errno::OPNOTSUPP | Errno::NOTTY) => return Err(ENOTSUP),
                    Err(e) => return Err(self.why(error(e)).code),
                }
            }
        }

        fn punch(&self, at: u64, len: u64) -> std::result::Result<(), i32> {
            if self.lacks.punch.load(Relaxed) {
                return Err(ENOTSUP);
            }
            let r = self.fallocate(FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE, at, len);
            if r == Err(ENOTSUP) {
                self.lacks.punch.store(true, Relaxed);
            }
            r
        }

        fn zero_range(&self, at: u64, len: u64) -> std::result::Result<(), i32> {
            if self.lacks.zero_range.load(Relaxed) {
                return Err(ENOTSUP);
            }
            let mode = if self.device { FallocateFlags::ZERO_RANGE | FallocateFlags::KEEP_SIZE } else { FallocateFlags::ZERO_RANGE };
            let r = self.fallocate(mode, at, len);
            if r == Err(ENOTSUP) {
                self.lacks.zero_range.store(true, Relaxed);
            }
            r
        }

        /// At least until `end`. Never by setting the length, which would cut off what somebody else writes beyond it at the same time.
        fn grow(&self, end: u64) -> Result<()> {
            if self.len()? < end { self.write(end - 1, &[0]) } else { Ok(()) }
        }

        fn write_zeros(&self, mut at: u64, end: u64) -> Result<()> {
            let a = self.direct().unwrap_or(Alignment { offset: 4096, memory: 4096 });
            let most = (end - at).min(CHUNK as u64) as usize;
            let mut room = self.room(most, a);
            room[..most].fill(0);
            let mut done = Ok(());
            while at < end && done.is_ok() {
                // The next ones begin where a block does.
                let n = (most as u64 - at % a.offset.min(most) as u64).min(end - at);
                done = self.write(at, &room[..n as usize]);
                at += n;
            }
            self.give_back(room);
            done
        }

        fn sector(&self) -> u64 {
            u64::from(rustix::fs::ioctl_blksszget(&self.file).unwrap_or(512)).max(512)
        }

        fn zero_device(&self, at: u64, end: u64, how: Zeros) -> Result<()> {
            let sector = self.sector();
            let (from, to) = (at.next_multiple_of(sector).min(end), end - end % sector);
            if how.fast && (at, end) != (from, to) {
                return Err(Error::code(ENOTSUP));
            }
            if from >= to {
                return self.write_zeros(at, end);
            }
            if at < from {
                self.write_zeros(at, from)?;
            }
            let done = (how.unmap && self.punch(from, to - from).is_ok()) || self.zero_range(from, to - from).is_ok();
            if !done {
                if how.fast {
                    return Err(Error::code(ENOTSUP));
                }
                self.write_zeros(from, to)?;
            }
            if to < end { self.write_zeros(to, end) } else { Ok(()) }
        }

        fn zero_file(&self, at: u64, end: u64, how: Zeros) -> Result<()> {
            let len = end - at;
            if how.unmap {
                match self.punch(at, len) {
                    Ok(()) => return self.grow(end),
                    Err(ENOTSUP | EINVAL | libc::EBUSY) => {}
                    Err(e) => return Err(Error::code(e)),
                }
            }
            match self.zero_range(at, len) {
                Ok(()) => return Ok(()),
                // Some systems refuse what does not begin or end with a block.
                Err(ENOTSUP | EINVAL) => {}
                Err(e) => return Err(Error::code(e)),
            }
            match self.punch(at, len) {
                Ok(()) => match self.fallocate(FallocateFlags::empty(), at, len) {
                    Ok(()) => return Ok(()),
                    Err(ENOTSUP) => return self.grow(end),
                    Err(e) => return Err(Error::code(e)),
                },
                Err(ENOTSUP | EINVAL) => {}
                Err(e) => return Err(Error::code(e)),
            }
            if how.fast { Err(Error::code(ENOTSUP)) } else { self.write_zeros(at, end) }
        }

        /// The first block of a file that was empty is written, because where nothing is written a drive does not say how it wants to be read.
        fn first_block(&self, len: u64) {
            let n = if len < 4096 { 512 } else { 4096 };
            if len >= n {
                let _ = self.write_zeros(0, n);
            }
        }

        fn reserve_file(&self, from: u64, old: u64, len: u64, written: bool) -> Result<()> {
            let fresh = from.max(old);
            if written {
                // Knowing the whole length from the beginning, the system breaks it in fewer pieces.
                self.file.set_len(len).map_err(|e| Error::from(e).at("Could not resize file"))?;
                if from < old {
                    let _ = self.fallocate(FallocateFlags::KEEP_SIZE, from, old - from);
                }
                self.write_zeros(fresh, len).map_err(|e| e.at("Could not write zeros for preallocation"))?;
                return self.file.sync_all().map_err(|e| Error::from(e).at("Could not flush file to disk"));
            }
            match self.fallocate(FallocateFlags::empty(), from, len - from) {
                Err(ENOTSUP) => self.write_zeros(fresh, len),
                r => r.map_err(Error::code),
            }
            .map_err(|e| e.at("Could not preallocate new data"))?;
            if old == 0 {
                self.first_block(len);
            }
            Ok(())
        }
    }

    /// Of a set, somebody else has it open too, and would go on having it locked.
    impl Drop for FileBytes {
        fn drop(&mut self) {
            if self.set.is_some() {
                _ = self.unlock();
            }
        }
    }

    impl Bytes for FileBytes {
        fn len(&self) -> Result<u64> {
            seek(&self.file, SeekFrom::End(0)).map_err(error)
        }

        fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
            self.ours()?;
            end_of(at, into.len() as u64)?;
            match self.direct() {
                None => self.read_plain(at, into).map(|_| ()),
                Some(a) => self.read_direct(a, at, into),
            }
        }

        fn write(&self, at: u64, from: &[u8]) -> Result<()> {
            self.ours()?;
            end_of(at, from.len() as u64)?;
            let done = match self.direct() {
                None => self.write_plain(at, from),
                Some(a) => self.write_direct(a, at, from),
            };
            self.changed();
            done
        }

        fn write_all(&self, mut at: u64, from: &[&[u8]]) -> Result<()> {
            self.ours()?;
            let len = from.iter().map(|p| p.len() as u64).sum();
            end_of(at, len)?;
            let fits = self.direct().is_none_or(|a| {
                at.is_multiple_of(a.offset as u64) && from.iter().all(|p| p.len().is_multiple_of(a.offset) && aligned(p, a.memory))
            });
            if fits {
                let _shared = self.shared();
                let done = self.write_parts(at, from);
                self.changed();
                return done;
            }
            let a = self.direct().expect("without it everything fits");
            // Joined, a block that has the end of one and the beginning of the next is written once.
            let most = len.min(CHUNK as u64) as usize;
            let mut room = self.room(most, a);
            let mut have = 0;
            let mut done = Ok(());
            for part in from {
                let mut part = *part;
                while !part.is_empty() && done.is_ok() {
                    let n = part.len().min(most - have);
                    room[have..have + n].copy_from_slice(&part[..n]);
                    part = &part[n..];
                    have += n;
                    if have == most {
                        done = self.write(at, &room[..most]);
                        at += have as u64;
                        have = 0;
                    }
                }
            }
            if have > 0 && done.is_ok() {
                done = self.write(at, &room[..have]);
            }
            self.give_back(room);
            done
        }

        fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
            self.ours()?;
            let end = end_of(at, len)?;
            if len == 0 {
                return Ok(());
            }
            let how = Zeros { unmap: how.unmap && self.unmap.load(Acquire), ..how };
            let done = if self.device { self.zero_device(at, end, how) } else { self.zero_file(at, end, how) };
            *lock(&self.data) = (0, 0);
            self.changed();
            done
        }

        fn discard(&self, at: u64, len: u64) -> Result<()> {
            self.ours()?;
            let end = end_of(at, len)?;
            if !self.unmap.load(Acquire) || len == 0 || self.lacks.punch.load(Relaxed) {
                return Ok(());
            }
            let done = if self.device {
                let sector = self.sector();
                let (from, to) = (at.next_multiple_of(sector), end - end % sector);
                if from >= to {
                    return Ok(());
                }
                let _shared = self.shared();
                ioctl(&self.file, BLKDISCARD, &mut [from, to - from]).map_err(|e| code_of(&e))
            } else {
                self.punch(at, len)
            };
            *lock(&self.data) = (0, 0);
            self.changed();
            match done {
                // It was a favour, and it is not done.
                Ok(()) | Err(ENOTSUP | EINVAL | libc::EBUSY | libc::ENOTTY) => Ok(()),
                Err(e) => Err(Error::code(e)),
            }
        }

        fn set_len(&self, len: u64) -> Result<()> {
            self.ours()?;
            if self.device {
                // Whoever makes itself shorter leaves the end of a drive as it is.
                return if len > self.len()? { Err(Error::new(ENOTSUP, "Cannot resize device files")) } else { Ok(()) };
            }
            let old = self.len()?;
            let shared = self.shared();
            let done = self.file.set_len(len);
            drop(shared);
            *lock(&self.data) = (0, 0);
            self.changed();
            done.map_err(|e| self.why(e.into()).at("Could not resize file"))?;
            if old == 0 {
                self.first_block(len);
            }
            Ok(())
        }

        fn reserve(&self, from: u64, len: u64, written: bool) -> Result<()> {
            self.ours()?;
            if self.device {
                let mode = if written { "full" } else { "falloc" };
                return Err(Error::new(ENOTSUP, format!("Preallocation mode '{mode}' unsupported for this non-regular file")));
            }
            end_of(len, 0)?;
            let old = self.len()?;
            if from >= len {
                return if len > old { self.set_len(len) } else { Ok(()) };
            }
            let done = self.reserve_file(from, old, len.max(old), written);
            if done.is_err() && len > old {
                let _ = self.file.set_len(old);
            }
            self.changed();
            done
        }

        /// Those that come while one is under way share the next one.
        fn sync(&self) -> Result<()> {
            self.ours()?;
            if !self.flushes.load(Acquire) {
                return Ok(());
            }
            let mine = self.changes.load(Acquire);
            let mut s = lock(&self.syncs);
            loop {
                if let Some(code) = s.failed {
                    return Err(Error::code(code));
                }
                if s.kept >= mine {
                    return Ok(());
                }
                if !s.busy {
                    break;
                }
                s = self.synced.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            s.busy = true;
            let covers = self.changes.load(Acquire);
            drop(s);
            let done = self.file.sync_data();
            let mut s = lock(&self.syncs);
            s.busy = false;
            let done = match done {
                // Some devices cannot be flushed at all. That is no error while nothing has been written here.
                Err(e) if covers == 1 && code_of(&e) == EINVAL => Ok(()),
                Ok(()) => {
                    s.kept = covers;
                    Ok(())
                }
                // The system says it once, forgets what it could not write, and would say yes to the next.
                Err(e) => {
                    s.failed = Some(code_of(&e));
                    Err(e.into())
                }
            };
            drop(s);
            self.synced.notify_all();
            done.map_err(|e| self.why(e))
        }

        fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
            self.ours()?;
            let end = end_of(at, len)?;
            let (from, to) = *lock(&self.data);
            if (from..to).contains(&at) {
                return Ok((Stretch::Data, len.min(to - at)));
            }
            if self.lacks.seek.load(Relaxed) {
                return Ok((Stretch::Data, len));
            }
            Ok(match seek(&self.file, SeekFrom::Data(at)) {
                Ok(data) if data > at => (Stretch::Hole, data.min(end) - at),
                Ok(data) if data == at => match seek(&self.file, SeekFrom::Hole(at)) {
                    Ok(hole) if hole > at => {
                        // Without the memory of the system, whole blocks are read, also the one that the file ends in.
                        let hole = self.direct().map_or(hole, |a| hole.next_multiple_of(a.offset as u64));
                        *lock(&self.data) = (at, hole);
                        (Stretch::Data, hole.min(end) - at)
                    }
                    _ => (Stretch::Data, len),
                },
                // Nothing from there to the end.
                Err(Errno::NXIO) => (Stretch::Hole, len),
                Err(Errno::INVAL | Errno::OPNOTSUPP) => {
                    self.lacks.seek.store(true, Relaxed);
                    (Stretch::Data, len)
                }
                _ => (Stretch::Data, len),
            })
        }

        /// The new way takes the place of the old one under the same number, so that nobody has to look which one it is.
        fn reopen(&self, how: Access, tables: bool) -> Result<()> {
            let wrong = |e: std::io::Error| Error::from(e).at(format!("Could not reopen file '{}'", self.name));
            let direct = how.cache.direct();
            let flags = if direct { libc::O_DIRECT } else { 0 };
            let path = format!("/proc/self/fd/{}", self.file.as_raw_fd());
            self.ours()?;
            let new = match (&self.set, crate::sets::open(&self.name, how.write, direct, false)) {
                (Some(_), Some(given)) => given?.0,
                _ => OpenOptions::new().read(true).write(how.write).custom_flags(flags).open(path).map_err(wrong)?,
            };
            let a = if direct { Self::alignment(&new, self.device)? } else { None };
            let old = *lock(&self.held);
            let wanted = needs(how, tables);
            if let Some(old) = old {
                // Both at once for a moment, so that nobody comes in between.
                let both = (old.0 | wanted.0, old.1 & wanted.1);
                let all = self.lock_file(both.0, both.1).and_then(|()| only(&new, wanted));
                if let Err(e) = all {
                    let _ = only(&self.file, old);
                    return Err(e);
                }
            }
            // SAFETY: both numbers are open files of ours, and the old one stays the property of `self.file`.
            if unsafe { libc::dup3(new.as_raw_fd(), self.file.as_raw_fd(), libc::O_CLOEXEC) } == -1 {
                let e = wrong(std::io::Error::last_os_error());
                if let Some(old) = old {
                    let _ = only(&self.file, old);
                }
                return Err(e);
            }
            self.used_as(how, a);
            if old.is_some() {
                *lock(&self.held) = Some(wanted);
            }
            Ok(())
        }

        /// Whoever is above has waited for what is under way.
        fn let_go(&self, how: Leave) -> Result<()> {
            match how {
                // With `Unsafe` nobody wanted to wait for the drive, but whoever takes it next may be another computer.
                Leave::Wait(_) if !self.flushes.load(Acquire) && self.changes.load(Acquire) > 1 && !self.gone.load(Acquire) => self.file.sync_data().map_err(Error::from),
                // What was written may not be there.
                Leave::Wait(_) if self.lost() && !self.gone.load(Acquire) => Err(crate::door::lost()),
                Leave::Shut(_) | Leave::Wait(_) | Leave::Back => Ok(()),
                Leave::Go => {
                    self.gone.store(true, Release);
                    self.unlock()
                }
            }
        }

        fn descriptor(&self) -> Option<(std::os::fd::BorrowedFd<'_>, u32, u32)> {
            self.ours().ok()?;
            let a = self.direct().unwrap_or(Alignment { offset: 1, memory: 1 });
            Some((std::os::fd::AsFd::as_fd(&self.file), a.offset as u32, a.memory as u32))
        }

        fn lost(&self) -> bool {
            self.lost.load(Acquire)
        }

        fn locks_reach(&self) -> Option<bool> {
            #[cfg(test)]
            if trial(&self.name).is_some() {
                return Some(true);
            }
            if self.unguarded || self.device {
                return Some(false);
            }
            // Since Linux 5.8.
            let s = statx(&self.file, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID).ok().filter(|s| s.stx_mask & StatxFlags::MNT_ID.bits() != 0)?;
            let again = std::fs::read_to_string("/sys/module/nfs/parameters/recover_lost_locks").ok();
            reach_of(&std::fs::read_to_string("/proc/self/mountinfo").ok()?, s.stx_mnt_id, again.as_deref())
        }

        fn alone(&self, yes: bool) -> Result<()> {
            self.ours()?;
            let mut held = lock(&self.held);
            let mut before = lock(&self.before);
            // Without locks, nobody is kept out.
            let Some(now) = *held else { return Ok(()) };
            if !yes {
                if let Some(old) = before.take() {
                    *held = Some(old);
                    only(&self.file, old)?;
                }
            } else if before.is_none() {
                if let Err(e) = self.take(Some(now), now.0, 0) {
                    only(&self.file, now)?;
                    return Err(e);
                }
                (*before, *held) = (Some(now), Some((now.0, 0)));
            }
            Ok(())
        }

        fn begin_straight(&self, write: bool) -> bool {
            // A write of a part of a block reads the rest of it and writes it all: nobody may write the same block meanwhile.
            self.ours().is_ok() && self.direct().is_some() && (!write || self.blocks.try_begin(1))
        }

        fn end_straight(&self, write: bool) {
            if write {
                self.changed();
                self.blocks.end(1);
            }
        }

        fn wrote(&self) {
            self.changes.fetch_add(1, AcqRel);
        }

        fn stored(&self) -> Option<u64> {
            self.file.metadata().ok().map(|m| m.blocks() * 512)
        }

        fn name(&self) -> &str {
            &self.name
        }
    }
}

/// So that the rest can be read and checked elsewhere.
#[cfg(not(target_os = "linux"))]
mod sys {
    use super::*;
    use crate::error::code::ENOTSUP;

    pub struct FileBytes {
        never: std::convert::Infallible,
    }

    pub(super) fn is_device(_path: &str) -> bool {
        false
    }

    impl FileBytes {
        pub(crate) fn judged(&self) {
            match self.never {}
        }
        pub(crate) fn open_unlocked(path: &str, driver: Driver, _how: Access) -> Result<Self> {
            if path.is_empty() {
                return Err(needs_name(driver));
            }
            Err(Error::code(ENOTSUP))
        }
        pub(super) fn create_file(_path: &str, _len: u64, _preallocation: Preallocation) -> Result<()> {
            Err(Error::code(ENOTSUP))
        }
        pub(crate) fn id(&self) -> Result<(u64, u64)> {
            match self.never {}
        }
        pub(crate) fn lock(&self, _does: u8, _lets: u8) -> Result<()> {
            match self.never {}
        }
    }

    impl Bytes for FileBytes {
        fn len(&self) -> Result<u64> {
            match self.never {}
        }
        fn read(&self, _at: u64, _into: &mut [u8]) -> Result<()> {
            match self.never {}
        }
        fn write(&self, _at: u64, _from: &[u8]) -> Result<()> {
            match self.never {}
        }
        fn zero(&self, _at: u64, _len: u64, _how: Zeros) -> Result<()> {
            match self.never {}
        }
        fn discard(&self, _at: u64, _len: u64) -> Result<()> {
            match self.never {}
        }
        fn set_len(&self, _len: u64) -> Result<()> {
            match self.never {}
        }
        fn reserve(&self, _from: u64, _len: u64, _written: bool) -> Result<()> {
            match self.never {}
        }
        fn sync(&self) -> Result<()> {
            match self.never {}
        }
        fn stretch(&self, _at: u64, _len: u64) -> Result<(Stretch, u64)> {
            match self.never {}
        }
        fn stored(&self) -> Option<u64> {
            match self.never {}
        }
        fn name(&self) -> &str {
            match self.never {}
        }
    }
}
