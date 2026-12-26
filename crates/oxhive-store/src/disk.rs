//! File access. Everything goes through a trait so faults can be simulated at every operation.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
#[cfg(not(unix))]
use std::io::Read;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub trait Disk: Send {
    fn list(&mut self) -> io::Result<Vec<String>>;
    fn len(&mut self, name: &str) -> io::Result<u64>;
    /// Fills `buf` entirely or fails.
    fn read(&mut self, name: &str, off: u64, buf: &mut [u8]) -> io::Result<()>;
    /// Fails if it already exists.
    fn create(&mut self, name: &str) -> io::Result<()>;
    fn write(&mut self, name: &str, off: u64, data: &[u8]) -> io::Result<()>;
    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()>;
    fn sync(&mut self, name: &str) -> io::Result<()>;
    fn remove(&mut self, name: &str) -> io::Result<()>;
    /// Settles file creations and removals.
    fn sync_dir(&mut self) -> io::Result<()>;
    fn random(&mut self) -> io::Result<u64>;
    /// Free bytes, if known. Running out for real takes the engine out of service.
    fn free(&mut self) -> u64 {
        u64::MAX
    }
}

const MAX_READERS: usize = 32;

/// A real directory, locked so that two processes cannot use it.
pub struct FileDisk {
    dir: PathBuf,
    /// The last two used, the latest at the end: a segment and what says how much of it is confirmed.
    /// An error of the drive is only told to who had the file open.
    writers: Vec<(String, File)>,
    readers: BTreeMap<String, File>,
    _lock: File,
}

impl FileDisk {
    pub fn open(dir: &Path) -> io::Result<Self> {
        make_folder(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let lock = File::create(dir.join("lock"))?;
        lock.try_lock().map_err(|_| io::Error::other("another process is already using this data directory"))?;
        Ok(Self { dir: dir.into(), writers: Vec::new(), readers: BTreeMap::new(), _lock: lock })
    }

    fn reader(&mut self, name: &str) -> io::Result<&mut File> {
        if self.readers.len() >= MAX_READERS && !self.readers.contains_key(name) {
            self.readers.clear();
        }
        Ok(match self.readers.entry(name.into()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(File::open(self.dir.join(name))?),
        })
    }

    fn writer(&mut self, name: &str) -> io::Result<&mut File> {
        let w = match self.writers.iter().position(|(n, _)| n == name) {
            Some(i) => self.writers.remove(i),
            None => (name.into(), OpenOptions::new().read(true).write(true).open(self.dir.join(name))?),
        };
        Ok(self.keep(w))
    }

    fn keep(&mut self, w: (String, File)) -> &mut File {
        if self.writers.len() == 2 {
            self.writers.remove(0);
        }
        self.writers.push(w);
        &mut self.writers.last_mut().expect("just added").1
    }
}

impl Disk for FileDisk {
    fn list(&mut self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for e in std::fs::read_dir(&self.dir)? {
            names.extend(e?.file_name().into_string());
        }
        Ok(names)
    }

    fn len(&mut self, name: &str) -> io::Result<u64> {
        Ok(std::fs::metadata(self.dir.join(name))?.len())
    }

    fn read(&mut self, name: &str, off: u64, buf: &mut [u8]) -> io::Result<()> {
        let f = self.reader(name)?;
        #[cfg(unix)]
        return std::os::unix::fs::FileExt::read_exact_at(f, buf, off);
        #[cfg(not(unix))]
        {
            f.seek(SeekFrom::Start(off))?;
            f.read_exact(buf)
        }
    }

    fn create(&mut self, name: &str) -> io::Result<()> {
        let f = OpenOptions::new().read(true).write(true).create_new(true).open(self.dir.join(name))?;
        self.keep((name.into(), f));
        Ok(())
    }

    fn write(&mut self, name: &str, off: u64, data: &[u8]) -> io::Result<()> {
        let f = self.writer(name)?;
        f.seek(SeekFrom::Start(off))?;
        f.write_all(data)
    }

    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()> {
        self.writer(name)?.set_len(len)
    }

    fn sync(&mut self, name: &str) -> io::Result<()> {
        // Includes the length, which is all that matters besides the data.
        self.writer(name)?.sync_data()
    }

    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.readers.remove(name);
        self.writers.retain(|(n, _)| n != name);
        std::fs::remove_file(self.dir.join(name))
    }

    fn sync_dir(&mut self) -> io::Result<()> {
        sync_directory(&self.dir)
    }

    fn random(&mut self) -> io::Result<u64> {
        crate::random()
    }

    #[cfg(unix)]
    fn free(&mut self) -> u64 {
        rustix::fs::statvfs(&self.dir).map_or(u64::MAX, |s| s.f_bavail.saturating_mul(s.f_frsize))
    }
}

/// With those above it, all of them on disk when it returns. One whose name may not be there is not left: the next
/// attempt would find it and say that it is.
pub fn make_folder(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let dir = std::path::absolute(dir)?;
    let Some(parent) = dir.parent() else { return Err(io::ErrorKind::NotFound.into()) };
    make_folder(parent)?;
    match std::fs::create_dir(&dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => return Ok(()),
        r => r?,
    }
    sync_directory(parent).inspect_err(|_| _ = std::fs::remove_dir(&dir))
}

#[cfg(windows)]
fn sync_directory(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    OpenOptions::new().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir)?.sync_all()
}

#[cfg(not(windows))]
fn sync_directory(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}
