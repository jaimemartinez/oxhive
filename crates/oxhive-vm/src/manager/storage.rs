//! Storage locations: folders, usually on other drives, where disks can be.
//!
//! The folder of a drive that is not mounted looks just like an empty one. That is why a location
//! has a mark with its identity, checked before every use, and a folder for disks that is created
//! only when the location is added: without the drive there is nowhere to write by mistake.
//!
//! A network drive may stop answering, and whoever asks it something then waits forever. So it is
//! only asked from threads that nobody waits for beyond a limit, one at a time for each location.

use super::*;
use crate::model::{Place, is_safe_name};
use crate::qemu::Drive;
use futures_util::future::join_all;
use oxhive_keys::{DiskKey, Tag};
use std::collections::HashMap;
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

mod lapse;
mod locks;
mod safely;
pub(crate) mod third;
pub(super) mod replicated;
mod volumes;
pub(crate) use replicated::{file_options, is_replicated};
pub(super) use replicated::{file_of, is_fixed, is_open_as};
pub(crate) use volumes::is_volume;
pub(super) use lapse::UNLOCKED;
pub(super) use locks::Held as HeldThere;
pub(crate) use volumes::driver_of;
pub(super) use volumes::note_widest;
#[cfg(all(test, unix, target_arch = "x86_64"))]
pub(super) use volumes::tests::labs;

const FOLDER: &str = "oxhive-disks";
const MARK: &str = "oxhive-location.json";
pub(super) const PATIENCE: Duration = Duration::from_secs(15);
/// Templates of templates of templates…
const MAX_CHAIN: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Spec {
    name: String,
    path: PathBuf,
    /// The one in its mark.
    id: String,
    /// It is not a folder of files, but of links to volumes of this pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pool: Option<oxhive_volumes::proto::Pool>,
    #[serde(default, skip_serializing_if = "SafeWrites::is_unknown")]
    safe_writes: SafeWrites,
    /// Since when its disks have to keep each write before it is confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    safely: Option<u64>,
    /// It is in several nodes, and this is what their stores call it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replicated: Option<String>,
}

/// Whether the server of a network drive says that something is written only once it would survive its own power cut.
/// It cannot be seen from here, so it is what a person answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SafeWrites {
    Yes,
    No,
    #[default]
    Unknown,
}

impl SafeWrites {
    fn is_unknown(&self) -> bool {
        *self == Self::Unknown
    }

    /// For NFS, where it was measured: with `async`, a power cut of the server took everything that was already confirmed.
    fn warning(self) -> Option<&'static str> {
        match self {
            Self::Yes => None,
            Self::No => Some("Its server confirms writes before they are on its drive (async). If it loses its power, machines lose what they had already saved, and their disks can be damaged. Change its export to sync"),
            Self::Unknown => Some("Nobody has said whether its server confirms writes only when they are on its drive (sync). If it does not, a power cut there loses what machines had already saved"),
        }
    }

    /// For the other ones, where it was measured too. What is lost is what was between a write and its flush, so it is little, and
    /// nobody gets an error.
    pub(super) fn warning_of_a_cache(self) -> Option<&'static str> {
        match self {
            Self::Yes => None,
            Self::No => Some("Its server confirms writes that are only in its memory. If it loses its power, the last thing that machines had saved can be missing without any error, and their disks can be damaged. A server with a battery for its cache, or with its cache off, does not lose it"),
            Self::Unknown => Some("Nobody has said whether its server loses in a power cut what it had confirmed. If it does, the last thing that machines had saved can be missing without any error"),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Mark {
    id: String,
}

/// A location, or the data folder, which has no name.
pub(super) struct Site {
    spec: Spec,
    /// The one of `spec` is only that of the beginning.
    safe_writes: Mutex<SafeWrites>,
    safely: Mutex<Option<u64>>,
    /// Held by whoever is asking it something, even if nobody waits for the answer any more.
    turn: Arc<tokio::sync::Mutex<()>>,
    stuck: AtomicBool,
    /// The last time that it did not answer or was not there, in seconds since 1970. 0 if it never happened.
    trouble: AtomicU64,
    /// Our folder in it is ours alone while this file is open.
    lock: Mutex<Option<File>>,
    /// Its server has not said yet whether that lock is ours.
    locking: AtomicBool,
    /// Its file system does not know about locks.
    loose: AtomicBool,
    /// Whether the locks of the other nodes are seen here.
    proof: Mutex<locks::Proof>,
    lapse: lapse::Lapse,
    volumes: volumes::Access,
    #[cfg(test)]
    pub(super) stall: Mutex<()>,
}

/// A disk file, in terms that do not depend on where things are mounted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Spot {
    pub(super) location: Option<String>,
    /// For the data folder, starting there.
    pub(super) file: String,
}

#[derive(Clone, Default)]
struct Space {
    free: u64,
    total: u64,
    /// See `files_left`.
    left: Option<(u64, u64)>,
    /// What each file takes up; none if it is not there.
    files: Vec<Option<u64>>,
    /// Only in pools: what is wrong with them, and every volume.
    notes: Vec<String>,
    volumes: Vec<oxhive_volumes::proto::Volume>,
    /// Only in replicated ones: what the page tells of the location.
    several: Option<Value>,
}

pub(super) struct Storage {
    /// Tells this server from others that use the same location.
    server: String,
    sites: RwLock<Vec<Arc<Site>>>,
    /// Files that belong to no machine unless its configuration says so, and how many operations
    /// under way use each one. Written down before the file exists, so nothing is ever lost track of.
    leftovers: Mutex<Vec<(Spot, usize)>>,
    /// Those that are a disk as it was before it was encrypted, with its machine: whoever has them has to know.
    open_copies: Mutex<Vec<(u32, Spot)>>,
    cleaning: tokio::sync::Mutex<()>,
    /// What the last periodic look found.
    seen: Mutex<Vec<Value>>,
    /// Where systemd lets this service write, if it says so, and when it was asked.
    given: Mutex<Option<(Instant, Option<Vec<PathBuf>>)>>,
    /// Why nothing can be written in the data folder.
    unwritable: Mutex<Option<String>>,
    /// Where the volumes module is.
    socket: volumes::Socket,
    sessions: replicated::Sessions,
}

/// While it exists its files are not cleaned. Afterwards only those of a machine stay.
pub(super) struct Held(Arc<Manager>, Vec<Spot>);

impl Drop for Held {
    fn drop(&mut self) {
        for (spot, uses) in self.0.storage.leftovers.lock().unwrap().iter_mut() {
            *uses -= usize::from(self.1.contains(spot));
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let m = self.0.clone();
            rt.spawn(async move { m.clean_leftovers().await });
        }
    }
}

/// A disk about to be created. Unless a machine ends up with it, it is deleted.
pub(super) struct NewFile {
    pub(super) path: PathBuf,
    pub(super) place: Option<Place>,
    _held: Held,
}

/// Runs something that may never end, without waiting for it more than `limit`. In a thread of
/// its own: the server waits for those of tokio before closing.
pub(crate) async fn aside<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || drop(tx.send(f())));
    tokio::time::timeout(limit, rx).await.ok()?.ok()
}

/// When to empty a file that is deleted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum When {
    /// For one that is written down as no longer needed: if we die in between, an empty one is left, and it is cleaned.
    Before,
    /// For one that has only its name to say what it is: it is never seen empty.
    After,
    Never,
}

/// Deletes a file and has its space back at once. The kernel keeps the files that a confined program was allowed
/// to touch for as long as it runs, also after it closes them and they have no name: so they are emptied.
/// Only if this is its one name and nobody has it open. Otherwise it is only deleted, as always.
pub(crate) fn discard(file: &Path, empty: When) -> std::io::Result<()> {
    let last = Some(empty).filter(|w| *w != When::Never).and_then(|_| last_name(file));
    if empty == When::Before {
        last.iter().for_each(|f| clear(f, 1));
    }
    std::fs::remove_file(file)?;
    last.iter().for_each(|f| clear(f, 0));
    Ok(())
}

/// The same for a folder with disks. Those that stay without a name are emptied.
pub(super) fn remove_folder(dir: &Path) -> std::io::Result<()> {
    let disks: Vec<File> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path())
        .filter(|f| f.extension().is_some_and(|x| x == "qcow2")).filter_map(|f| last_name(&f)).collect();
    let done = std::fs::remove_dir_all(dir);
    disks.iter().for_each(|f| clear(f, 0));
    done
}

/// Open, if it is a file with no other name and the one that is there.
#[cfg(target_os = "linux")]
fn last_name(file: &Path) -> Option<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = File::options().read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file).ok()?;
    let (is, there) = (f.metadata().ok()?, std::fs::symlink_metadata(file).ok()?);
    (is.is_file() && is.nlink() == 1 && (is.dev(), is.ino()) == (there.dev(), there.ino())).then_some(f)
}

#[cfg(not(target_os = "linux"))]
fn last_name(_: &Path) -> Option<File> {
    None
}

/// Unless it has another number of names, or somebody has it open.
#[cfg(target_os = "linux")]
fn clear(file: &File, names: u64) {
    use std::os::unix::fs::MetadataExt;
    if file.metadata().is_ok_and(|m| m.nlink() == names && m.len() > 0) && crate::confine::sys::hold_alone(file).is_ok() {
        let _ = file.set_len(0);
    }
}

#[cfg(not(target_os = "linux"))]
fn clear(_: &File, _: u64) {}

/// A disk that no QEMU has. The device of a volume may be another one by now, and then it is not opened.
pub(super) fn open_disk(path: &Path, write: bool) -> anyhow::Result<File> {
    let mut o = File::options();
    o.read(true).write(write);
    #[cfg(target_os = "linux")]
    if is_volume(path) {
        return crate::confine::sys::open_volume(path, &o);
    }
    o.open(path).with_context(|| format!("cannot open {}", path.display()))
}

/// Free and total bytes for us in the file system of `path`.
pub(super) fn space(path: &Path) -> anyhow::Result<(u64, u64)> {
    #[cfg(unix)]
    {
        let s = rustix::fs::statvfs(path)?;
        Ok((s.f_bavail.saturating_mul(s.f_frsize), s.f_blocks.saturating_mul(s.f_frsize)))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (mut free, mut total) = (0, 0);
        // SAFETY: the path ends in zero and the results outlive the call; the last one is optional.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
        };
        anyhow::ensure!(ok != 0, std::io::Error::last_os_error());
        Ok((free, total))
    }
}

/// How many more files its file system takes, and in all. None where only the space limits them.
pub(crate) fn files_left(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        rustix::fs::statvfs(path).ok().map(|s| (s.f_favail, s.f_files)).filter(|(_, all)| *all > 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

pub fn free_space(path: &Path) -> anyhow::Result<u64> {
    Ok(space(path)?.0)
}

pub(super) fn allocated(file: &Path) -> std::io::Result<u64> {
    let m = std::fs::metadata(file)?;
    #[cfg(unix)]
    return Ok(std::os::unix::fs::MetadataExt::blocks(&m) * 512);
    #[cfg(not(unix))]
    Ok(m.len())
}

/// An image, wherever it is.
pub(super) enum Image {
    File(File),
    #[cfg(unix)]
    Replicated(oxhive_store::client::Device<std::os::unix::net::UnixStream>),
}

pub(super) fn read_image(path: &Path) -> std::io::Result<Image> {
    #[cfg(unix)]
    if is_replicated(path) {
        return oxhive_store::client::open(path).map(Image::Replicated);
    }
    File::open(path).map(Image::File)
}

/// To fill it. A file must not exist, and the rest must.
pub(super) fn write_image(path: &Path) -> std::io::Result<Image> {
    if is_replicated(path) {
        return read_image(path);
    }
    let mut o = File::options();
    o.read(true).write(true);
    if is_volume(path) { o.open(path) } else { o.create_new(true).open(path) }.map(Image::File)
}

impl Image {
    /// Files have the length of what is in them.
    pub(super) fn room(&self, len: u64) -> std::io::Result<()> {
        match self {
            Self::File(f) if f.metadata()?.is_file() => f.set_len(len),
            _ => Ok(()),
        }
    }

    pub(super) fn sync(&self) -> std::io::Result<()> {
        if let Self::File(f) = self { f.sync_all() } else { Ok(()) }
    }

    /// So that it is read from the drive, and not from what is still in memory.
    pub(super) fn forget(&self) {
        #[cfg(target_os = "linux")]
        if let Self::File(f) = self {
            let _ = rustix::fs::fadvise(f, 0, None, rustix::fs::Advice::DontNeed);
        }
    }
}

macro_rules! either {
    ($me:expr, $d:ident => $what:expr) => {
        match $me {
            Image::File($d) => $what,
            #[cfg(unix)]
            Image::Replicated($d) => $what,
        }
    };
}

impl std::io::Read for Image {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        either!(self, d => d.read(buf))
    }
}

impl std::io::Write for Image {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        either!(self, d => d.write(buf))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        either!(self, d => d.flush())
    }
}

impl std::io::Seek for Image {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        either!(self, d => d.seek(to))
    }
}

/// Makes sure that a file just created or renamed is still there after a power cut.
pub(crate) fn sync_folder(file: &Path) -> std::io::Result<()> {
    if is_replicated(file) {
        return Ok(());
    }
    #[cfg(unix)]
    File::open(file.parent().unwrap_or(Path::new("/")))?.sync_all()?;
    // Windows has no such thing; writing out the file also writes out the journal of the drive.
    #[cfg(not(unix))]
    let _ = File::options().write(true).open(file).and_then(|f| f.sync_all());
    #[cfg(test)]
    super::migrate::tests::power::folder(file.parent().unwrap_or(Path::new("/")));
    Ok(())
}

/// A disk that another program is going to write, open since before it does: the system tells an error of the drive only to
/// who has it open. qemu-img does not say it either: 8.2 ends well also if the drive refuses the last of what it wrote.
pub(super) struct Heard(Option<File>);

/// With `new` it makes the file.
pub(super) async fn hear(disk: &Path, new: bool) -> Result<Heard> {
    // On Windows an open file could stop the other program from opening it. A replicated disk is not a file: its store
    // answers a write when its nodes have it.
    if cfg!(not(unix)) || is_replicated(disk) {
        return Ok(Heard(None));
    }
    let path = disk.to_path_buf();
    let open = move || File::options().write(true).create(new && !is_volume(&path)).truncate(false).open(path);
    Ok(Heard(Some(aside(PATIENCE, open).await.context("the storage location does not answer")??)))
}

/// Whether the drive has all that was written to it since then, and its name.
pub(super) async fn kept(held: Heard, disk: &Path) -> Result<()> {
    if is_replicated(disk) {
        return Ok(());
    }
    // All that qemu-img makes here comes by.
    #[cfg(test)]
    assert!(!qcow2::is_lazy(disk), "{}", disk.display());
    let path = disk.to_path_buf();
    let wait = move || {
        match held.0 {
            Some(f) => f.sync_all()?,
            None => File::options().write(true).open(&path)?.sync_all()?,
        }
        if is_volume(&path) { Ok(()) } else { sync_folder(&path) }
    };
    Ok(aside(PATIENCE * 6, wait).await.context("the storage location does not answer")?.context("the drive did not keep what was written to it")?)
}

/// The next one who reads it gets what the drive has, and not what the system still has in memory.
pub(super) async fn read_again(disk: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    if !is_replicated(disk) {
        let path = disk.to_path_buf();
        let forget = move || Ok::<_, std::io::Error>(rustix::fs::fadvise(File::open(path)?, 0, None, rustix::fs::Advice::DontNeed)?);
        aside(Duration::from_secs(60), forget).await.context("the storage location does not answer")??;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = disk;
    Ok(())
}

/// Whether the file can be read past the cache of the host.
fn direct(file: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        File::options().read(true).custom_flags(rustix::fs::OFlags::DIRECT.bits() as i32).open(file).is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        false
    }
}

/// Something that only the drive can answer. The rest may come from memory while the drive hangs, and QEMU says
/// then that the machine runs. Its errors are for QEMU to tell.
fn read_past_the_cache(file: &Path) {
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        #[repr(align(4096))]
        struct Block([u8; 4096]);
        if let Ok(mut f) = File::options().read(true).custom_flags(rustix::fs::OFlags::DIRECT.bits() as i32).open(file) {
            let _ = f.read(&mut Block([0; 4096]).0);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = file;
}

/// Resolves `..` without looking at the disk.
pub(crate) fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => drop(out.pop()),
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The disk that `file` was made from.
pub(super) async fn made_from(file: &Path) -> Result<Option<PathBuf>> {
    let path = file.to_path_buf();
    let base = aside(PATIENCE, move || template::backing(&path)).await.context("the storage location does not answer")??;
    Ok(base.map(|b| normal(&b)))
}

/// Type and options of the file system that `path` is in, from the contents of `mountinfo`.
pub(crate) fn mount_of(mounts: &str, path: &Path) -> Option<(String, String)> {
    let mut best: Option<(usize, String, String)> = None;
    for line in mounts.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let left: Vec<&str> = left.split(' ').collect();
        let right: Vec<&str> = right.split(' ').collect();
        let (Some(point), Some(kind)) = (left.get(4), right.first()) else { continue };
        let point = point.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
        // Of two on the same folder, the last one hides the other.
        if path.starts_with(&point) && best.as_ref().is_none_or(|b| point.len() >= b.0) {
            best = Some((point.len(), kind.to_string(), right.get(2).unwrap_or(&"").to_string()));
        }
    }
    best.map(|(_, kind, options)| (kind, options))
}

/// Whether its locks are kept by a server or by several nodes, and one that fails may leave its own there for a while.
pub(super) fn locked_by_others_too(path: &Path) -> bool {
    std::fs::read_to_string("/proc/self/mountinfo").is_ok_and(|m| mount_of(&m, path).is_some_and(|(kind, options)| keeps_locks(&kind, &options)))
}

/// Whether nobody has a lock on any part of a file, as the server that keeps them says. QEMU has some on each disk that it uses.
#[cfg(unix)]
pub(super) fn is_unlocked(file: &Path) -> std::io::Result<bool> {
    use rustix::process::{Flock, FlockOffsetType, FlockType, fcntl_getlk};
    let whole = Flock { start: 0, length: 0, pid: None, typ: FlockType::WriteLock, offset_type: FlockOffsetType::Set };
    Ok(fcntl_getlk(std::fs::File::open(file)?, &whole)?.is_none())
}

#[cfg(not(unix))]
pub(super) fn is_unlocked(_: &Path) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn keeps_locks(kind: &str, options: &str) -> bool {
    ["nfs", "nfs4", "cifs", "smb3", "ceph", "fuse.glusterfs", "ocfs2", "gfs2"].contains(&kind) && !private_locks(kind, options)
}

/// Locks that stay in this computer: another one would not see them.
fn private_locks(kind: &str, options: &str) -> bool {
    kind.starts_with("nfs") && options.split(',').any(|o| ["nolock", "local_lock=all", "local_lock=posix"].contains(&o))
}

/// Why no other node may use a location, after its name.
pub(super) const NFS3: &str = "is mounted with NFS 3: its server may not say that another node has a disk open, and two nodes could write to it at once. Mount it with NFS 4, or connect it from Storage as a network drive";

/// What is left for a machine that was protected in one like that.
pub(super) const ONLY_DEADLINE: &str = "They are still started on another node if theirs fails, and only the deadline that ends them on the node that is cut off keeps two copies apart";

/// The same for one whose locks no other node sees, or that has none.
pub(super) const NO_LOCKS: &str = "has no locks that other nodes see, so nothing there stops two of them from writing to a disk at once. If it is NFS, mount it without nolock or local_lock. If not, use a location with locks, such as one of NFS 4";

/// Also by a link. It may take as long as the drive.
fn is_nfs3(path: &Path) -> bool {
    crate::nfs::is_on_nfs3(path) || std::fs::canonicalize(path).is_ok_and(|p| crate::nfs::is_on_nfs3(&p))
}

pub(super) async fn on_nfs3(path: &Path) -> bool {
    let path = path.to_path_buf();
    // One that does not answer says so by itself.
    aside(PATIENCE, move || is_nfs3(&path)).await.unwrap_or(false)
}

/// Two nodes could use the same disk of a folder at once.
pub(super) async fn has_no_locks(site: &Site) -> bool {
    if site.is_pool() || site.is_replicated() {
        return false;
    }
    let path = site.root().to_path_buf();
    #[cfg(test)]
    if path.join("is-loose").exists() {
        return true;
    }
    let private = move || {
        let real = std::fs::canonicalize(&path).unwrap_or(path);
        std::fs::read_to_string("/proc/self/mountinfo").is_ok_and(|m| mount_of(&m, &real).is_some_and(|(kind, options)| private_locks(&kind, &options)))
    };
    let unseen = site.proof.lock().unwrap().is_unseen();
    unseen || site.loose.load(Ordering::Relaxed) || aside(PATIENCE, private).await.unwrap_or(false)
}

/// Another Oxhive has its folder in one of NFS 3.
fn alone(path: &Path, server: &str) -> anyhow::Result<()> {
    if !is_nfs3(path) {
        return Ok(());
    }
    let inside = path.join(FOLDER);
    let all = match std::fs::read_dir(&inside) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        r => r.and_then(|l| l.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<_>>>()),
    };
    // Not to see who else is there is not to be alone.
    let all = all.with_context(|| format!("that folder {NFS3}. Whether another Oxhive uses it is not known, because {} cannot be read", inside.display()))?;
    if let Some(o) = all.iter().find(|p| p.is_dir() && p.file_name().is_some_and(|n| n != server)) {
        anyhow::bail!("another Oxhive already has its disks in that folder, which {NFS3}. If that Oxhive does not exist any more and nobody needs those disks, delete {}", o.display());
    }
    Ok(())
}

/// What was asked for disk `i`: one for each, one for all, or nothing.
pub(super) fn choice(locations: &[Option<String>], i: usize) -> Option<&Option<String>> {
    if locations.len() == 1 { locations.first() } else { locations.get(i) }
}

pub(super) fn check_choice(locations: &[Option<String>], disks: usize) -> Result<()> {
    if locations.len() > 1 && locations.len() != disks {
        return Err(Error::bad(format!("Say one location for all the disks, or one for each of the {disks}")));
    }
    Ok(())
}

fn in_words(location: Option<&str>) -> String {
    location.map_or("the data folder".into(), |l| format!("location {l}"))
}

/// Why QEMU paused a machine by itself, from its answer to `query-block`.
pub(super) struct Fault {
    pub(super) text: String,
    /// A drive gave an error that is not a lack of space: the machine is not resumed (`failed.rs`).
    pub(super) failed: bool,
    /// The same as far as is known, but nobody heard why it was: a person may have it go on.
    pub(super) unknown: bool,
    /// They are replicated, and everything that was answered is there whatever happened after: once their location works, a person may have it go on
    /// where it was (`resume_away`).
    pub(super) away: bool,
    /// Numbers of the disks on that drive.
    pub(super) disks: Vec<usize>,
    /// Numbers of the disks that were moved while it was paused: what QEMU says of them is of where they were.
    pub(super) moved: Vec<usize>,
}

impl Fault {
    /// Its drive may have forgotten something, so the machine never goes on where it was.
    pub(super) fn is_drive(&self) -> bool {
        self.failed && !self.unknown && !self.away
    }
}

/// `protected`: high availability starts it again by itself. `errors`: what QEMU said when it paused it. Its `query-block` tells the first error of each disk, and takes a quota for a drive that fails.
/// `noted`: the disks of which it was heard before.
pub(super) fn fault(vm: &Vm, blocks: &Value, errors: &crate::qmp::Errors, moved: Vec<usize>, protected: bool, noted: &BTreeSet<usize>) -> Option<Fault> {
    let status = |i: usize| blocks.as_array()?.iter().find(|b| b["device"] == qemu::disk_name(vm, i))?["io-status"].as_str();
    let seen = |i: usize| errors.get(&qemu::disk_name(vm, i)).copied().unwrap_or_default();
    let bad = |i: usize| seen(i).other || status(i) == Some("failed") && !seen(i).full && !seen(i).reader;
    let full = |i: usize| !bad(i) && (status(i) == Some("nospace") || seen(i).full);
    let which = |f: &dyn Fn(usize) -> bool| (0..vm.disks.len()).filter(|i| f(*i)).map(|i| (vm.number(i), &vm.disks[i])).collect::<Vec<_>>();
    let place = |d: &Disk| in_words(d.place.as_ref().map(|p| p.location.as_str()));
    // First, because more space does not cure it. Moving the disk does not either: what was lost is not in the copy.
    let failed = which(&bad);
    let kept = |n: &usize, d: &Disk| !noted.contains(n) && !moved.contains(n) && d.place.as_ref().is_some_and(|p| replicated::is_replicated(Path::new(&p.file)));
    if let Some((n, d)) = failed.first().filter(|_| !protected && failed.iter().all(|(n, d)| kept(n, d))) {
        let text = format!("Paused: disk {n}, in {}, did not answer for more than 5 minutes, or gave an error. Nothing was lost: what the machine had saved is in the nodes of that location, and what it was saving is still asked for. When the storage page says that the location works again, resume the machine and it goes on where it was", place(d));
        return Some(Fault { text, failed: true, unknown: false, away: true, disks: failed.iter().map(|(n, _)| *n).collect(), moved });
    }
    let heard = |n: &usize| noted.contains(n) || (0..vm.disks.len()).any(|i| vm.number(i) == *n && seen(i).other);
    if let Some((n, d)) = failed.first().filter(|_| !protected && !failed.iter().any(|(n, _)| heard(n))) {
        let at = if moved.contains(n) { format!("Disk {n} is already in its new place, {}, and it failed where it was", place(d)) } else { format!("Look at the drive of disk {n}, in {}, at its space and at its connection", place(d)) };
        let text = format!("Paused: disk {n} gave an error, and it is not known which one, because Oxhive was not listening at that moment. It may have been a lack of space or the drive itself. {at}. If it was only a lack of space, make some and resume the machine: nothing was lost. If it was the drive, or if you do not know, stop the machine by force and start it: its disk is checked first, and only what its system was saving in the last moments may be lost, as in a power cut");
        return Some(Fault { text, failed: true, unknown: true, away: false, disks: failed.iter().map(|(n, _)| *n).collect(), moved });
    }
    if let Some((n, d)) = failed.first() {
        let what = if moved.contains(n) { format!("the drive where disk {n} was returned an error. That disk is already in its new place, {}", place(d)) } else { format!("the drive of disk {n}, in {}, returned an error. Check that drive and its connection", place(d)) };
        let then = if protected { "As soon as it answers, the machine is stopped by force and started without asking anybody" } else { "Then stop the machine by force and start it" };
        let text = format!("Paused: {what}. {then}. What its system was saving in the last moments may be lost, as in a power cut. What is already on the drive stays. It is not resumed, because the drive may have forgotten something that its system believes saved, and nobody would tell it");
        return Some(Fault { text, failed: true, unknown: false, away: false, disks: failed.iter().map(|(n, _)| *n).collect(), moved });
    }
    let full = which(&full);
    let text = if let Some((n, d)) = full.iter().find(|(n, _)| !moved.contains(n)) {
        format!("Paused: there is no space left in {} for disk {n}. Nothing was lost. Free some space there, or move the disk to another location, and then resume the machine", place(d))
    } else if let Some((n, d)) = full.first() {
        format!("Paused: disk {n} is already in its new place, {}. Nothing was lost. Resume the machine and it goes on", place(d))
    } else {
        // Its CD, which is only read.
        "Paused: one of its drives returned an error. Nothing is lost while it is paused. Check that drive and its connection, and then resume the machine: it tries again".into()
    };
    Some(Fault { text, failed: false, unknown: false, away: false, disks: vec![], moved })
}

impl Site {
    fn new(spec: Spec, socket: &volumes::Socket) -> Arc<Self> {
        Arc::new(Self {
            safe_writes: spec.safe_writes.into(),
            safely: spec.safely.into(),
            spec,
            volumes: volumes::Access::new(socket),
            turn: Default::default(),
            stuck: Default::default(),
            trouble: Default::default(),
            locking: Default::default(),
            lock: Default::default(),
            loose: Default::default(),
            proof: Default::default(),
            lapse: Default::default(),
            #[cfg(test)]
            stall: Default::default(),
        })
    }

    pub(super) fn name(&self) -> Option<&str> {
        Some(self.spec.name.as_str()).filter(|n| !n.is_empty())
    }

    /// Its identity, the same for every node that uses it.
    pub(super) fn mark(&self) -> &str {
        &self.spec.id
    }

    pub(super) fn is_pool(&self) -> bool {
        self.spec.pool.is_some()
    }

    /// In several nodes, by `oxhive-store`.
    pub(super) fn is_replicated(&self) -> bool {
        self.spec.replicated.is_some()
    }

    /// Each node would need the key that opens it, and those are beside the disks, in a folder that this does not have.
    pub(super) fn no_keys(&self) -> Error {
        Error::conflict(format!("{} is kept in several nodes, and there disks cannot be encrypted yet: choose another location, or do not encrypt it", capital(&self.words())))
    }

    pub(super) fn root(&self) -> &Path {
        &self.spec.path
    }

    /// Where each server has its folder for disks.
    pub(super) fn disks(&self) -> PathBuf {
        self.spec.path.join(FOLDER)
    }

    pub(super) fn trouble(&self) -> Option<u64> {
        Some(self.trouble.load(Ordering::Relaxed)).filter(|t| *t > 0)
    }

    pub(super) fn words(&self) -> String {
        in_words(self.name())
    }

    /// The only one of a kind for its folder.
    fn claim(&self, folder: &Path) -> anyhow::Result<()> {
        self.claim_in(&mut self.lock.lock().unwrap(), folder)
    }

    /// Whether our lock is there, for somebody else. Nothing if it is being looked at.
    fn still_holds(&self, folder: &Path) -> Option<bool> {
        let mut lock = self.lock.try_lock().ok()?;
        Some(lock.is_some() && self.claim_in(&mut lock, folder).is_ok() && !self.loose.load(Ordering::Relaxed))
    }

    fn claim_in(&self, lock: &mut Option<File>, folder: &Path) -> anyhow::Result<()> {
        let mut tries = 20;
        if let Some(held) = &*lock {
            if !lapse::is_forgotten(held, &folder.join("lock"), &self.spec.path)? {
                return Ok(());
            }
            self.lapse.renewed(true);
            // Closed first: this computer still believes that it is locked. And another node may be trying it right now.
            *lock = None;
            tries = 200;
        }
        let file = File::options().create(true).truncate(false).write(true).open(folder.join("lock"))?;
        self.locking.store(true, Ordering::Relaxed);
        // As a server that gives no locks yet.
        #[cfg(test)]
        while self.spec.path.join("no-locks").exists() {
            std::thread::sleep(Duration::from_millis(50));
        }
        // Whoever has just let it go may be starting a program, which holds a copy of the lock for an instant.
        let mut taken = file.try_lock();
        for _ in 0..tries {
            if !matches!(taken, Err(std::fs::TryLockError::WouldBlock)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            taken = file.try_lock();
        }
        self.locking.store(false, Ordering::Relaxed);
        match taken {
            Ok(()) => self.loose.store(false, Ordering::Relaxed),
            Err(std::fs::TryLockError::WouldBlock) => {
                anyhow::bail!("{} is in use by another Oxhive with a copy of this data folder: both would write to the same disks", self.words())
            }
            Err(std::fs::TryLockError::Error(_)) => self.loose.store(true, Ordering::Relaxed),
        }
        // The machines that were running before may have lost theirs with the one of another time.
        if lapse::is_nfs(&self.spec.path) {
            self.lapse.renewed(false);
        }
        *lock = Some(file);
        Ok(())
    }

    /// Blocks for as long as the drive likes.
    fn look(&self, server: &str, files: &[PathBuf]) -> anyhow::Result<Space> {
        #[cfg(test)]
        drop(self.stall.lock());
        if let Some(pool) = &self.spec.pool {
            return self.look_at_pool(pool, server, files);
        }
        if self.spec.replicated.is_some() {
            return self.look_at_store(files);
        }
        let path = &self.spec.path;
        if self.name().is_some() {
            let id = std::fs::read(path.join(MARK)).ok().and_then(|b| serde_json::from_slice::<Mark>(&b).ok()).map(|m| m.id);
            if id.as_ref() != Some(&self.spec.id) {
                // Whatever is there now, our lock was on something else.
                *self.lock.lock().unwrap() = None;
                let why = if id.is_some() { "another one is there" } else { "its mark is not there" };
                anyhow::bail!("{} is not connected: it is expected in {}, and {why}. Mount its drive and try again", self.words(), path.display());
            }
            let own = path.join(FOLDER).join(server);
            anyhow::ensure!(own.is_dir(), "{} has lost its folder for disks, {}", self.words(), own.display());
            // The server is another one, as when it was restored from a copy: our lock was on what it had before.
            let mut lock = self.lock.lock().unwrap();
            if lock.as_ref().is_some_and(|f| is_gone(f, &own.join("lock"))) {
                *lock = None;
            }
            drop(lock);
            self.claim(&own)?;
        }
        let (free, total) = space(path)?;
        Ok(Space { free, total, left: files_left(path), files: files.iter().map(|f| allocated(f).ok()).collect(), ..Default::default() })
    }

    /// Closing a file of a network drive that does not answer waits for it, even if the process is
    /// ending. A thread apart is the exception: the end of the process interrupts it.
    async fn unlock(self: Arc<Self>) {
        aside(Duration::from_secs(2), move || drop(self.lock.lock().unwrap().take())).await;
    }

    async fn probe(self: &Arc<Self>, server: &str, files: Vec<PathBuf>) -> anyhow::Result<Space> {
        let (this, server) = (self.clone(), server.to_string());
        let seen = self.ask(move || this.look(&server, &files)).await.and_then(|r| r);
        if seen.is_err() {
            self.trouble.store(crate::tasks::now(), Ordering::Relaxed);
        }
        seen
    }

    /// One question at a time.
    async fn ask<T: Send + 'static>(&self, question: impl FnOnce() -> T + Send + 'static) -> anyhow::Result<T> {
        let silent = || match self.locking.load(Ordering::Relaxed) {
            true => anyhow::anyhow!("{} answers, but its server gives no locks yet. An NFS server that has just started gives none for up to 90 seconds", self.words()),
            false => anyhow::anyhow!("{} does not answer. If it is a network drive, check the connection and the server that shares it", self.words()),
        };
        let turn = if self.stuck.load(Ordering::Relaxed) {
            self.turn.clone().try_lock_owned().ok()
        } else {
            tokio::time::timeout(PATIENCE, self.turn.clone().lock_owned()).await.ok()
        };
        let turn = turn.ok_or_else(silent)?;
        let seen = aside(PATIENCE, move || {
            let _turn = turn;
            question()
        });
        let seen = seen.await;
        self.stuck.store(seen.is_none(), Ordering::Relaxed);
        seen.ok_or_else(silent)
    }
}

impl Storage {
    /// Tells this server apart from others that use the same places.
    pub(super) fn server_id(&self) -> &str {
        &self.server
    }

    /// Does not look at any location: they may be absent, and that is not a reason not to start.
    pub(super) fn load(data: &Path) -> anyhow::Result<Self> {
        fn read<T: serde::de::DeserializeOwned + Default>(file: PathBuf) -> anyhow::Result<T> {
            match std::fs::read(&file) {
                Ok(b) => serde_json::from_slice(&b).with_context(|| format!("damaged file: {}", file.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
                Err(e) => Err(e).with_context(|| format!("could not read {}", file.display())),
            }
        }
        let mut server: String = read(data.join("server-id.json"))?;
        if server.is_empty() {
            server = crate::auth::random_hex(6)?;
            write_atomic(&data.join("server-id.json"), &serde_json::to_vec(&server)?)?;
        }
        anyhow::ensure!(is_safe_name(&server, 64), "damaged file: server-id.json");
        let mut specs = vec![Spec { name: String::new(), path: data.join("vms"), id: String::new(), pool: None, safe_writes: Default::default(), safely: None, replicated: None }];
        specs.extend(read::<Vec<Spec>>(data.join("locations.json"))?);
        // It only says what could be deleted: without it, some disk that nobody uses stays.
        let leftovers = read::<Vec<Spot>>(data.join("leftovers.json")).unwrap_or_else(|e| {
            eprintln!("Warning: {e:#}. It is put aside, and disks that were left over stay until they are deleted by hand");
            let _ = std::fs::rename(data.join("leftovers.json"), data.join("leftovers.json.damaged"));
            vec![]
        });
        let open_copies = read::<Vec<(u32, Spot)>>(data.join(OPEN_COPIES)).unwrap_or_else(|e| {
            eprintln!("Warning: {e:#}. It is put aside: if a machine was being encrypted, look for the copy without encryption by hand");
            let _ = std::fs::rename(data.join(OPEN_COPIES), data.join("open-copies.json.damaged"));
            vec![]
        });
        // These are not forgotten even if the other list was lost.
        let mut leftovers = leftovers;
        for (_, s) in &open_copies {
            if !leftovers.contains(s) {
                leftovers.push(s.clone());
            }
        }
        let socket = volumes::Socket::default();
        Ok(Self {
            server,
            sites: RwLock::new(specs.into_iter().map(|s| Site::new(s, &socket)).collect()),
            socket,
            sessions: Default::default(),
            leftovers: Mutex::new(leftovers.into_iter().map(|s| (s, 0)).collect()),
            open_copies: Mutex::new(open_copies),
            cleaning: Default::default(),
            seen: Default::default(),
            given: Default::default(),
            unwritable: Default::default(),
        })
    }

    pub(super) fn sites(&self) -> Vec<Arc<Site>> {
        self.sites.read().unwrap().clone()
    }

    pub(super) fn server(&self) -> &str {
        &self.server
    }

    /// The folders that other nodes may also have: neither the data folder nor the pools of volumes.
    pub(super) fn common(&self) -> Vec<Arc<Site>> {
        self.sites().into_iter().skip(1).filter(|s| !s.is_pool()).collect()
    }

    pub(super) fn site(&self, name: Option<&str>) -> Result<Arc<Site>> {
        // What follows is how the disks of a replicated one have to be.
        let name = name.map(|n| replicated::split(n).0);
        let found = self.sites().into_iter().find(|s| s.name() == name);
        found.ok_or_else(|| Error::bad(format!("There is no storage location called {}", name.unwrap_or_default().escape_debug())))
    }

    pub(super) fn is_replicated(&self, name: &str) -> bool {
        self.site(Some(name)).is_ok_and(|s| s.is_replicated())
    }

    /// The location a file is in, by its path alone.
    pub(super) fn site_of(&self, file: &Path) -> Arc<Site> {
        let sites = self.sites();
        sites.iter().skip(1).find(|s| file.starts_with(&s.spec.path)).unwrap_or(&sites[0]).clone()
    }

    pub(super) fn forget(&self, data: &Path, vm: &Vm) -> anyhow::Result<()> {
        let mut list = self.leftovers.lock().unwrap();
        let mut new = list.clone();
        for s in Manager::spots_of(vm).filter(|s| s.location.is_some()) {
            if !new.iter().any(|(l, _)| *l == s) {
                new.push((s, 0));
            }
        }
        save_leftovers(data, &new)?;
        *list = new;
        Ok(())
    }

    pub(super) fn roots(&self) -> Vec<PathBuf> {
        self.sites.read().unwrap().iter().map(|s| s.root().to_path_buf()).collect()
    }

    pub(super) async fn unlock(&self) {
        join_all(self.sites().into_iter().map(Site::unlock)).await;
    }
}

impl Manager {
    fn save_locations(&self, sites: &[Arc<Site>]) -> anyhow::Result<()> {
        let specs: Vec<Spec> = sites.iter().skip(1).map(|s| Spec { safe_writes: *s.safe_writes.lock().unwrap(), safely: s.safely(), ..s.spec.clone() }).collect();
        write_atomic(&self.data.join("locations.json"), &serde_json::to_vec_pretty(&specs)?)
    }

    // ---- Where each disk is ----

    /// The files, without looking whether they are there.
    pub(super) fn disk_files(&self, vm: &Vm) -> Result<Vec<PathBuf>> {
        (0..vm.disks.len()).map(|i| self.disk_file(vm, i)).collect()
    }

    pub(super) fn disk_file(&self, vm: &Vm, index: usize) -> Result<PathBuf> {
        let disk = vm.disks.get(index).ok_or_else(|| Error::not_found("That disk does not exist"))?;
        self.file_of(vm.id, vm.number(index), disk)
    }

    /// The same for one that may be detached.
    pub(super) fn file_of(&self, id: u32, number: usize, disk: &Disk) -> Result<PathBuf> {
        match &disk.place {
            None => Ok(self.vm_dir(id).join(qemu::disk_file(number, disk.encrypted))),
            Some(p) => {
                let site = self.storage.site(Some(&p.location)).map_err(|_| Error::conflict(format!("Disk {number} is in location {}, which is not among those of this server", p.location)))?;
                Ok(site.file(&p.file))
            }
        }
    }

    pub(super) fn spot(id: u32, index: usize, place: &Option<Place>, encrypted: bool) -> Spot {
        match place {
            None => Spot { location: None, file: format!("vms/{id}/{}", qemu::disk_file(index, encrypted)) },
            Some(p) => Spot { location: Some(p.location.clone()), file: p.file.clone() },
        }
    }

    pub(super) fn spots_of(vm: &Vm) -> impl Iterator<Item = Spot> {
        let tpm = vm.tpm_place.iter().map(|p| Spot { location: Some(p.location.clone()), file: p.file.clone() });
        vm.every_disk().map(|(n, d)| Self::spot(vm.id, n, &d.place, d.encrypted)).chain(tpm)
    }

    /// The machine that a disk file belongs to.
    pub(super) fn owner_of(&self, file: &Path) -> Option<u32> {
        let file = normal(file);
        if let Ok(rest) = file.strip_prefix(self.data.join("vms")) {
            return rest.components().next()?.as_os_str().to_str()?.parse().ok();
        }
        let has = |v: &Vm| v.every_disk().any(|(n, d)| self.file_of(v.id, n, d).is_ok_and(|f| f == file)) || self.tpm_file(v).is_ok_and(|f| f.as_ref() == Some(&file));
        self.entries().iter().map(|e| e.vm()).find(has).map(|v| v.id)
    }

    /// Whether a file is a disk of a template.
    pub(super) fn is_of_template(&self, file: &Path) -> bool {
        let file = normal(file);
        let vm = self.owner_of(&file).and_then(|id| self.entry(id).ok()).map(|e| e.vm());
        vm.is_some_and(|v| v.template && self.disk_files(&v).is_ok_and(|all| all.contains(&file)))
    }

    /// Whether a file is in a location that may be absent, by its path alone.
    pub(super) fn is_elsewhere(&self, file: &Path) -> bool {
        self.storage.site_of(file).name().is_some()
    }

    /// How a disk in `to` names the one it is made from: relative if they travel together.
    pub(super) fn base_name(&self, base: &Path, to: &Path) -> String {
        let vms = self.data.join("vms");
        let name = |p: Option<&Path>| p.and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        if base.parent() == to.parent() {
            name(Some(base))
        } else if base.starts_with(&vms) && to.starts_with(&vms) {
            format!("../{}/{}", name(base.parent()), name(Some(base)))
        } else {
            base.to_string_lossy().into_owned()
        }
    }

    /// The location, once it is certain that it is there.
    pub(super) async fn ready(&self, location: Option<&str>) -> Result<Arc<Site>> {
        let site = self.storage.site(location)?;
        self.free_in(&site).await?;
        Ok(site)
    }

    /// Free space in a location, if it is there.
    pub(super) async fn free_in(&self, site: &Arc<Site>) -> Result<u64> {
        Ok(site.probe(&self.storage.server, vec![]).await.map_err(|e| Error::conflict(capital(&format!("{e:#}"))))?.free)
    }

    /// The same for the location of a file.
    pub(super) async fn free_beside(&self, file: &Path) -> Result<u64> {
        let site = self.storage.site_of(file);
        match site.recent_free() {
            Some(free) => Ok(free),
            None => self.free_in(&site).await,
        }
    }

    /// The first location of its disks that is filling up, what is free there and what is missing for it not to be.
    pub(super) async fn tight(&self, vm: &Vm) -> Result<Option<(String, u64, u64)>> {
        for file in self.disk_files(vm)? {
            let site = self.storage.site_of(&file);
            let s = site.probe(&self.storage.server, vec![]).await.map_err(|e| Error::conflict(capital(&format!("{e:#}"))))?;
            if is_low(&s) {
                return Ok(Some((site.words(), s.free, enough(&s) - s.free)));
            }
        }
        Ok(None)
    }

    /// Free space beside a file, and whether its location is filling up.
    pub(super) async fn room_beside(&self, file: &Path) -> Result<(u64, bool)> {
        let s = self.storage.site_of(file).probe(&self.storage.server, vec![]).await.map_err(|e| Error::conflict(capital(&format!("{e:#}"))))?;
        Ok((s.free, is_low(&s)))
    }

    pub(super) fn words_of(&self, file: &Path) -> String {
        self.storage.site_of(file).words()
    }

    /// The disks of a machine, after checking that they are there with everything they are made from.
    pub(super) async fn drives(&self, vm: &Vm) -> Result<Vec<Drive>> {
        self.drives_from(vm, vec![None; vm.disks.len()]).await
    }

    /// `behind` has what gives each disk the parts that have not arrived from its backup.
    pub(super) async fn drives_from(&self, vm: &Vm, behind: Vec<Option<Value>>) -> Result<Vec<Drive>> {
        let mut out = vec![];
        for (i, (path, behind)) in self.disk_files(vm)?.into_iter().zip(behind).enumerate() {
            let drive = self.drive_from(vm.number(i), path, behind).await?;
            self.check_encrypted(vm.number(i), &vm.disks[i], &drive)?;
            out.push(drive);
        }
        Ok(out)
    }

    pub(super) async fn drive(&self, index: usize, path: PathBuf) -> Result<Drive> {
        self.drive_from(index, path, None).await
    }

    async fn drive_from(&self, index: usize, path: PathBuf, behind: Option<Value>) -> Result<Drive> {
        let (mut file, mut all_direct, mut keeps, mut bases, mut key) = (path.clone(), true, false, vec![], None);
        if is_replicated(&path) {
            // It depends on no other, and looking inside is taking it from whoever has it. None of them is encrypted: see `allot`.
            self.free_in(&self.storage.site_of(&path)).await?;
            return Ok(Drive { session: self.session_of(&path), path, direct: false, keeps, bases, behind, key });
        }
        for depth in 0..MAX_CHAIN {
            let site = self.storage.site_of(&file);
            self.free_in(&site).await?;
            let f = file.clone();
            let seen = match site.open(&file).await {
                Ok(()) => aside(PATIENCE, move || Ok((template::backing(&f)?, direct(&f), safely::has_mark(&f), keys::head(&f)?))).await,
                Err(e) => Some(Err(e)),
            };
            match seen {
                None => return Err(Error::conflict(format!("{} does not answer", capital(&site.words())))),
                Some(Err(e)) if depth == 0 => {
                    let why = if e.kind() == std::io::ErrorKind::NotFound { "is missing".into() } else { format!("cannot be opened ({e})") };
                    return Err(Error::conflict(format!("Disk {index} {why}. It was expected at {}", file.display())));
                }
                Some(Err(e)) => {
                    // The path would tell which machine is the template.
                    eprintln!("Warning: {} needs {}, which cannot be opened: {e}", path.display(), file.display());
                    return Err(Error::conflict(format!("Disk {index} needs the disk of its template, which is missing; the server log says where it was expected")));
                }
                Some(Ok((base, direct, marked, head))) => {
                    keeps |= marked && depth == 0;
                    all_direct &= direct;
                    match self.key_of(index, head)? {
                        // What is written in the one of above would be readable, or the other way round.
                        k if depth > 0 && k.is_some() => return Err(Error::conflict(format!("Disk {index} is made from an encrypted one"))),
                        k => key = key.or(k),
                    }
                    match base {
                        None if behind.is_some() => return Err(Error::conflict(format!("Disk {index} does not say that it is arriving from a backup"))),
                        None => return Ok(Drive { path, direct: all_direct, keeps, session: None, bases, behind, key }),
                        Some(b) if b.ends_with(arrive::MARK) => return match behind {
                            Some(_) => Ok(Drive { path, direct: all_direct, keeps, session: None, bases, behind, key }),
                            None => Err(Error::conflict(format!("Disk {index} is still arriving from a backup: wait until it is here"))),
                        },
                        Some(b) => {
                            file = normal(&b);
                            // Any other is out of reach: whoever controls a QEMU can write any name in its disk.
                            // Nor what is behind it: without it in between, that would be other data.
                            bases.extend(Some(file.clone()).filter(|f| bases.len() == depth && self.is_of_template(f)));
                        }
                    }
                }
            }
        }
        Err(Error::conflict(format!("Disk {index} depends on too many others")))
    }

    // ---- New files and those no longer needed ----

    fn save_leftovers(&self, list: &[(Spot, usize)]) -> anyhow::Result<()> {
        save_leftovers(&self.data, list)
    }

    /// From now on, whatever happens, these files last only as long as a machine has them.
    pub(super) fn hold(self: &Arc<Self>, spots: Vec<Spot>) -> Result<Held> {
        let mut list = self.storage.leftovers.lock().unwrap();
        let mut new = list.clone();
        for s in &spots {
            match new.iter_mut().find(|(l, _)| l == s) {
                Some((_, uses)) => *uses += 1,
                None => new.push((s.clone(), 1)),
            }
        }
        self.save_leftovers(&new)?;
        *list = new;
        Ok(Held(self.clone(), spots))
    }

    /// From now on this file, which somebody already holds, is told until it is deleted or is the disk after all.
    pub(super) fn note_open_copy(&self, id: u32, spot: Spot) -> Result<()> {
        let mut list = self.storage.open_copies.lock().unwrap();
        let mut new = list.clone();
        if !new.iter().any(|(_, s)| *s == spot) {
            new.push((id, spot));
        }
        save_open_copies(&self.data, &new)?;
        *list = new;
        Ok(())
    }

    /// Forgets those that nobody has to delete any more.
    fn settle_open_copies(&self) {
        let left = self.storage.leftovers.lock().unwrap();
        let mut list = self.storage.open_copies.lock().unwrap();
        let new: Vec<_> = list.iter().filter(|(_, o)| left.iter().any(|(s, _)| s == o)).cloned().collect();
        if new.len() == list.len() {
            return;
        }
        match save_open_copies(&self.data, &new) {
            Ok(()) => *list = new,
            Err(e) => eprintln!("Warning: {e:#}"),
        }
    }

    /// Those of a location, to give them back if it is not removed after all.
    pub(super) fn open_copies_in(&self, location: &str) -> Vec<(u32, Spot)> {
        self.storage.open_copies.lock().unwrap().iter().filter(|(_, s)| s.location.as_deref() == Some(location)).cloned().collect()
    }

    pub(super) fn return_open_copies(self: &Arc<Self>, list: Vec<(u32, Spot)>) -> Result<()> {
        let _held = self.hold(list.iter().map(|(_, s)| s.clone()).collect())?;
        list.into_iter().try_for_each(|(id, s)| self.note_open_copy(id, s))
    }

    /// What encrypted machines were before, and is still there.
    pub(super) fn open_copies(&self) -> Vec<(u32, Option<String>, PathBuf)> {
        let list = self.storage.open_copies.lock().unwrap().clone();
        let disks: Vec<Spot> = self.entries().iter().flat_map(|e| Self::spots_of(&e.vm()).collect::<Vec<_>>()).collect();
        list.into_iter()
            .filter(|(_, s)| !disks.contains(s))
            .map(|(id, s)| {
                let file = match &s.location {
                    None => self.data.join(&s.file),
                    Some(l) => self.storage.site(Some(l)).map_or_else(|_| (&s.file).into(), |site| site.file(&s.file)),
                };
                (id, s.location, file)
            })
            .collect()
    }

    /// The disks of a machine that is no longer here. Those of the data folder go with it.
    pub(super) fn forget_disks(&self, vm: &Vm) -> Result<()> {
        Ok(self.storage.forget(&self.data, vm)?)
    }

    /// The disks of a machine that is another node's now are never cleaned from here.
    pub(super) fn disown(&self, vm: &Vm) -> Result<()> {
        let mut list = self.storage.leftovers.lock().unwrap();
        let theirs = |s: &Spot| Self::spots_of(vm).any(|v| v == *s);
        if list.iter().any(|(s, uses)| *uses > 0 && theirs(s)) {
            return Err(Error::conflict("Something is being done with its disks"));
        }
        let mut new = list.clone();
        new.retain(|(s, _)| !theirs(s));
        self.save_leftovers(&new)?;
        *list = new;
        Ok(())
    }

    /// One that is about to be created there, in a folder.
    pub(super) fn new_file(self: &Arc<Self>, path: PathBuf, place: Place) -> Result<NewFile> {
        let held = self.hold(vec![Self::spot(0, 0, &Some(place.clone()), false)])?;
        Ok(NewFile { path, place: Some(place), _held: held })
    }

    /// Nobody cleans the disks of a machine that is about to be on the list, or off it.
    pub(super) fn hold_disks(self: &Arc<Self>, vm: &Vm) -> Result<Held> {
        self.hold(Self::spots_of(vm).collect())
    }

    /// Chooses the file for disk `index` of the machine in `dir`, which will be called `name`. The
    /// size only matters to volumes, which exist from this moment.
    pub(super) async fn allot(self: &Arc<Self>, dir: &Path, index: usize, name: &str, size_gib: u64, location: Option<&str>, encrypted: bool) -> Result<NewFile> {
        let site = self.ready(location).await?;
        let wanted = location.and_then(|l| replicated::split(l).1);
        if wanted.is_some() && site.spec.replicated.is_none() {
            return Err(Error::bad("Only replicated locations have copies"));
        }
        let Some(location) = site.name() else {
            let path = dir.join(qemu::disk_file(index, encrypted));
            if path.exists() {
                self.clean_leftovers().await;
            }
            if path.exists() {
                return Err(Error::conflict(format!("{} already exists", path.display())));
            }
            let machine = dir.file_name().unwrap_or_default().to_string_lossy();
            let held = self.hold(vec![Spot { location: None, file: format!("vms/{machine}/{}", qemu::disk_file(index, encrypted)) }])?;
            return Ok(NewFile { path, place: None, _held: held });
        };
        if site.spec.pool.is_some() {
            return self.allot_volume(&site, index, name, size_gib).await;
        }
        if site.spec.replicated.is_some() {
            if encrypted {
                return Err(site.no_keys());
            }
            return self.allot_replicated(&site, index, name, size_gib, wanted).await;
        }
        let (server, tail) = (&self.storage.server, crate::auth::random_hex(6)?);
        let place = Place { location: location.into(), file: format!("{server}/{name}-{index}-{tail}.qcow2"), ..Default::default() };
        let path = site.spec.path.join(FOLDER).join(server).join(format!("{name}-{index}-{tail}.qcow2"));
        let held = self.hold(vec![Self::spot(0, index, &Some(place.clone()), encrypted)])?;
        Ok(NewFile { path, place: Some(place), _held: held })
    }

    /// Creates an empty disk or, with `base`, one that only stores what differs from it. With a key,
    /// encrypted, and then without a base.
    pub(super) async fn create_image(&self, path: &Path, bytes: Option<u64>, base: Option<&str>, key: Option<(DiskKey, Tag)>) -> Result<()> {
        let mut args: Vec<std::ffi::OsString> = ["create", "-q", "-f", "qcow2"].map(Into::into).into();
        if let Some(b) = base {
            args.extend(["-F", "qcow2", "-b", b].map(Into::into));
        }
        if key.is_some() {
            args.extend(["-o", qemu::ENCRYPTED].map(Into::into));
        }
        args.push(path.into());
        args.extend(bytes.map(|b| b.to_string().into()));
        let keys: Vec<_> = key.iter().map(|k| ("key", &k.0)).collect();
        let held = hear(path, true).await?;
        let made = match qemu::img_with(&self.tools, &keys, args).await {
            Ok(_) => match kept(held, path).await {
                Ok(()) => self.settle_image(path, key.map(|k| k.1)).await,
                e => e,
            },
            Err(e) => Err(e.into()),
        };
        if made.is_err() && !is_fixed(path) {
            let path = path.to_path_buf();
            aside(Duration::from_secs(5), move || drop(std::fs::remove_file(path))).await;
        }
        made
    }

    /// Leaves in a new disk what opens it, and makes sure that it stays there.
    pub(super) async fn settle_image(&self, path: &Path, tag: Option<Tag>) -> Result<()> {
        let path = path.to_path_buf();
        let whole = move || {
            // Without it nobody could open the disk ever again, and until now nobody has.
            if let Some(tag) = &tag {
                oxhive_keys::tag::write_to(&open_disk(&path, true)?, tag)?;
            }
            anyhow::Ok(sync_folder(&path)?)
        };
        aside(PATIENCE * 6, whole).await.context("the storage location does not answer")??;
        Ok(())
    }

    /// What qemu-img changes in a disk that is there already, once the drive has it. Its path is one of the arguments.
    pub(super) async fn img_kept<S: AsRef<std::ffi::OsStr>>(&self, disk: &qemu::Drive, args: impl IntoIterator<Item = S>) -> Result<()> {
        let held = hear(&disk.path, false).await?;
        qemu::img_of(&self.tools, disk, args).await?;
        kept(held, &disk.path).await
    }

    /// Whether some disk of a machine is made from this file. Nothing if it cannot be known now.
    async fn is_base(&self, file: &Path) -> Option<bool> {
        if self.unsure_of_disks().is_some() {
            return None;
        }
        let mut disks = vec![];
        for e in self.entries() {
            let vm = e.vm();
            for (n, d) in vm.every_disk() {
                // In a location it is written down whether it is linked, and there it may be absent.
                let linked = d.place.as_ref().map(|p| p.base.is_some());
                if linked != Some(false) {
                    disks.push((self.file_of(vm.id, n, d).ok()?, linked.is_some()));
                }
            }
        }
        let file = normal(file);
        aside(PATIENCE, move || {
            let mut sure = true;
            for (disk, elsewhere) in disks {
                match template::backing(&disk) {
                    Ok(b) if b.as_ref().is_some_and(|b| normal(b) == file) => return Some(true),
                    Err(e) if elsewhere || e.kind() != std::io::ErrorKind::NotFound => sure = false,
                    _ => {}
                }
            }
            sure.then_some(false)
        }).await.flatten()
    }

    /// When to empty a file that no machine has. Nothing if it has to stay.
    async fn emptied(&self, file: &Path) -> Option<When> {
        match self.is_base(file).await {
            Some(true) => {
                eprintln!("Warning: {} is not deleted: the disk of another machine is made from it", file.display());
                None
            }
            Some(false) => Some(When::Before),
            None => Some(When::Never),
        }
    }

    /// Deletes the files that no machine has and nobody is using. What cannot be deleted now
    /// stays on the list.
    pub(super) async fn clean_leftovers(&self) {
        let _one = self.storage.cleaning.lock().await;
        let free: Vec<Spot> = self.storage.leftovers.lock().unwrap().iter().filter(|(_, uses)| *uses == 0).map(|(s, _)| s.clone()).collect();
        let (mut done, unsure) = (vec![], self.unsure_of_disks().is_some());
        for spot in free {
            // This node never writes one that goes out of its folder.
            if spot.file.split('/').any(|x| ["", ".", ".."].contains(&x) || x.contains('\\')) {
                eprintln!("Warning: {} is not the name of a disk, so it is not deleted", spot.file);
                done.push(spot);
                continue;
            }
            // Nor what may be of a machine that nobody can read now.
            let folder = |e: &Arc<Entry>| spot.location.is_none() && spot.file.starts_with(&format!("vms/{}/", e.vm().id));
            if spot.location.is_some() && unsure || self.entries().iter().any(|e| e.unread().is_some() && folder(e)) {
                continue;
            }
            // QEMU may still have open either of the two files of a move that is not settled.
            let moving = || self.entries().iter().any(|e| self.in_disk_move(e.vm().id, &spot)) || self.being_given().contains(&spot) || self.is_awaited(&spot);
            if moving() {
                continue;
            }
            let has = |v: Vm| Self::spots_of(&v).any(|s| s == spot);
            let taken = || self.entries().iter().any(|e| has(e.vm()));
            // If it does not end well, it has to be deleted after all.
            let awaited = || self.arriving().into_iter().chain(self.set_aside()).any(has);
            let Some(location) = &spot.location else {
                let file = self.data.join(spot.file.split('/').collect::<PathBuf>());
                // Nothing to look for if a machine has it: it only goes off the list.
                let Some(empty) = (if taken() { Some(When::Never) } else { self.emptied(&file).await }) else { continue };
                // It was some time ago.
                if moving() {
                    continue;
                }
                // These names are used again, so nobody may take this one while it is deleted.
                let list = self.storage.leftovers.lock().unwrap();
                if list.iter().any(|(s, uses)| *s == spot && *uses > 0) || !taken() && awaited() {
                    continue;
                }
                match if taken() { Ok(()) } else { discard(&file, empty) } {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("Warning: could not delete {}, which is no longer needed: {e}", spot.file),
                    _ => done.push(spot),
                }
                continue;
            };
            if taken() {
                done.push(spot);
                continue;
            }
            if awaited() {
                continue;
            }
            let Ok(site) = self.ready(Some(location)).await else { continue };
            let file = site.file(&spot.file);
            let shown = file.display().to_string();
            let Some(empty) = (if is_fixed(&file) { Some(When::Never) } else { self.emptied(&file).await }) else { continue };
            // It was some time ago.
            if moving() || taken() || awaited() {
                continue;
            }
            match site.remove(file, empty).await {
                Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("Warning: could not delete {shown}, which is no longer needed: {e}"),
                Some(_) => done.push(spot),
                None => {}
            }
        }
        if !done.is_empty() {
            let mut list = self.storage.leftovers.lock().unwrap();
            list.retain(|(s, uses)| *uses > 0 || !done.contains(s));
            if let Err(e) = self.save_leftovers(&list) {
                eprintln!("Warning: {e:#}");
            }
        }
        self.settle_open_copies();
    }

    // ---- Locations ----

    pub async fn add_location(&self, name: &str, path: &str) -> Result<()> {
        check_name(name)?;
        let path = PathBuf::from(path);
        let plain = path.to_str().is_some_and(|p| p.len() <= 1000 && !p.contains(char::is_control));
        if !plain || !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err(Error::bad("Write the complete path of the folder"));
        }
        let path = normal(&path);
        let _one = self.create.lock().await;
        let sites = self.storage.sites();
        if sites.iter().any(|s| s.spec.name.eq_ignore_ascii_case(name)) {
            return Err(Error::conflict(format!("There is already a location called {name}")));
        }
        let part_of = |name: &str| Err(Error::conflict(format!("That folder is already part of location {name}")));
        if let Some(s) = sites.iter().skip(1).find(|s| s.spec.path.starts_with(&path) || path.starts_with(&s.spec.path)) {
            return part_of(&s.spec.name);
        }
        let data = std::fs::canonicalize(&self.data)?;
        let (folder, server) = (path.clone(), self.storage.server.clone());
        self.given_for_ever(&path).await?;
        let marked = aside(PATIENCE * 2, move || alone(&folder, &server).and_then(|()| mark(&folder, &server, &data))).await;
        let id = marked.ok_or_else(|| Error::conflict("That folder does not answer. If it is a network drive, check the connection"))?.map_err(|e| Error::bad(capital(&format!("{e:#}"))))?;
        // The same drive, mounted somewhere else.
        if let Some(s) = sites.iter().find(|s| s.spec.id == id) {
            return part_of(&s.spec.name);
        }
        let proof = self.prove_locks(&path, &id, &locks::Proof::Untried).await;
        if let Some(why) = locks::refusal(&proof) {
            // Only if it is empty: it was made just now.
            let own = path.join(FOLDER).join(&self.storage.server);
            aside(PATIENCE, move || drop(std::fs::remove_dir(own))).await;
            return Err(Error::conflict(why));
        }
        self.keep_location(Spec { name: name.into(), path, id, pool: None, safe_writes: Default::default(), safely: None, replicated: None }).await?;
        if let Ok(s) = self.storage.site(Some(name)) {
            *s.proof.lock().unwrap() = proof;
        }
        Ok(())
    }

    /// It could be written now, and not after this node starts again.
    async fn given_for_ever(&self, path: &Path) -> Result<()> {
        let given = crate::confined::given().await;
        *self.storage.given.lock().unwrap() = Some((Instant::now(), given.clone()));
        if is_left_out(given, path).await {
            return Err(Error::conflict(format!("The service of Oxhive may not write in that folder once it starts again, so its machines would stop working. {}. Then add the location again. A network drive that is connected from this page does not need it", missing_line(path))));
        }
        Ok(())
    }

    async fn keep_location(&self, spec: Spec) -> Result<()> {
        let site = Site::new(spec, &self.storage.socket);
        site.probe(&self.storage.server, vec![]).await.map_err(|e| Error::conflict(capital(&format!("{e:#}"))))?;
        let mut sites = self.storage.sites.write().unwrap();
        let mut new = sites.clone();
        new.push(site);
        self.save_locations(&new)?;
        *sites = new;
        Ok(())
    }

    /// Forgets a location without disks. What is in the folder stays.
    pub async fn remove_location(&self, name: &str) -> Result<()> {
        let site = self.storage.site(Some(name)).map_err(|e| Error::not_found(e.message))?;
        if site.is_replicated() {
            return Err(Error::conflict(format!("{name} is kept in several nodes: this node has to leave it, which takes an administrator of everything")));
        }
        self.forget_location(name).await
    }

    pub(super) async fn forget_location(&self, name: &str) -> Result<()> {
        let site = self.storage.site(Some(name)).map_err(|e| Error::not_found(e.message))?;
        self.clean_leftovers().await;
        // Of a drive that is never coming back nothing can be deleted, and then it is only told.
        let open: Vec<_> = self.open_copies().into_iter().filter(|(_, l, _)| l.as_deref() == Some(name)).collect();
        if let Some((id, _, file)) = open.first()
            && self.ready(Some(name)).await.is_ok()
        {
            return Err(Error::conflict(format!("The copy without encryption of machine {id} is still there and could not be deleted: {}", file.display())));
        }
        let _one = self.create.lock().await;
        if let Some(why) = self.unsure_of_disks() {
            return Err(Error::conflict(format!("{why}: there may be one in {name}")));
        }
        let here = |s: &Spot| s.location.as_deref() == Some(name);
        {
            let mut left = self.storage.leftovers.lock().unwrap();
            let used = self.entries().iter().map(|e| Self::spots_of(&e.vm()).filter(&here).count()).sum::<usize>();
            if used > 0 {
                return Err(Error::conflict(format!("There are {used} disks in {name}: move them to another location first")));
            }
            if left.iter().any(|(s, uses)| here(s) && *uses > 0) {
                return Err(Error::conflict("A disk is being created or moved there: wait for it"));
            }
            let mut sites = self.storage.sites.write().unwrap();
            let mut new = sites.clone();
            new.retain(|s| !Arc::ptr_eq(s, &site));
            self.save_locations(&new)?;
            *sites = new;
            for (s, _) in left.iter().filter(|(s, _)| here(s)) {
                let what = if open.iter().any(|(_, _, f)| *f == site.file(&s.file)) { ", which is a disk without encryption," } else { "" };
                eprintln!("Warning: {}{what} is no longer needed and stays in {}", s.file, site.spec.path.display());
            }
            left.retain(|(s, _)| !here(s));
            self.save_leftovers(&left)?;
        }
        site.unlock().await;
        Ok(())
    }

    /// What somebody answered of the server of a location.
    pub(super) fn safe_writes(&self, name: &str) -> SafeWrites {
        self.storage.site(Some(name)).map(|s| *s.safe_writes.lock().unwrap()).unwrap_or_default()
    }

    // Nobody may change the list while it is written down.
    #[allow(clippy::readonly_write_lock)]
    pub fn set_safe_writes(&self, name: &str, answer: SafeWrites) -> Result<()> {
        let site = self.storage.site(Some(name)).map_err(|e| Error::not_found(e.message))?;
        let sites = self.storage.sites.write().unwrap();
        let before = std::mem::replace(&mut *site.safe_writes.lock().unwrap(), answer);
        if let Err(e) = self.save_locations(&sites) {
            *site.safe_writes.lock().unwrap() = before;
            return Err(e.into());
        }
        Ok(())
    }

    /// Back in the list as it was, although its drive does not answer.
    pub(super) fn return_location(&self, site: Arc<Site>) -> Result<()> {
        let mut sites = self.storage.sites.write().unwrap();
        let mut new = sites.clone();
        new.push(site);
        self.save_locations(&new)?;
        *sites = new;
        Ok(())
    }

    /// Lets go of the folder for a moment. The next look takes it again.
    pub(super) async fn unhand(&self, site: Arc<Site>) {
        site.unlock().await;
    }

    /// Every location with its space, its disks and what is wrong with it.
    pub async fn storage(&self) -> Vec<Value> {
        let mut all = self.storage_as_found().await;
        self.name_shares(&mut all).await;
        all
    }

    async fn storage_as_found(&self) -> Vec<Value> {
        let vms: Vec<Vm> = self.entries().iter().map(|e| e.vm()).collect();
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        join_all(self.storage.sites().iter().map(|site| self.describe_site(site, &vms, &mounts))).await
    }

    /// The same at most a minute ago, without asking any drive.
    pub fn storage_seen(&self) -> Vec<Value> {
        self.storage.seen.lock().unwrap().clone()
    }

    /// The same, and what is found is remembered.
    pub(super) async fn look_at_storage(&self) -> Vec<Value> {
        let all = self.storage().await;
        *self.storage.seen.lock().unwrap() = all.clone();
        all
    }

    async fn given_lately(&self) -> Option<Vec<PathBuf>> {
        if let Some((_, g)) = self.storage.given.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(30)) {
            return g.clone();
        }
        let given = crate::confined::given().await;
        *self.storage.given.lock().unwrap() = Some((Instant::now(), given.clone()));
        given
    }

    async fn describe_site(&self, site: &Arc<Site>, vms: &[Vm], mounts: &str) -> Value {
        let mine = |d: &Disk| d.place.as_ref().map(|p| p.location.as_str()) == site.name();
        let disks: Vec<(&Vm, usize, &Disk)> = vms.iter().flat_map(|v| v.every_disk().filter(|(_, d)| mine(d)).map(move |(n, d)| (v, n, d))).collect();
        let files = disks.iter().filter_map(|(v, n, d)| self.file_of(v.id, *n, d).ok()).collect();
        let mut seen = site.probe(&self.storage.server, files).await;
        let running: Vec<_> = disks.iter().filter(|(v, ..)| self.entry(v.id).is_ok_and(|e| e.runtime().is_some())).collect();
        // Only then, so as not to wake up a drive that nobody uses.
        if seen.is_ok()
            && let Some(file) = running.first().and_then(|(v, n, d)| self.file_of(v.id, *n, d).ok())
            && let Err(e) = site.ask(move || read_past_the_cache(&file)).await
        {
            seen = Err(e);
        }
        let promised: u64 = disks.iter().map(|(_, _, d)| d.size_gib << 30).sum();
        let mut machines: Vec<u32> = disks.iter().map(|(v, ..)| v.id).collect();
        machines.dedup();
        let kind = mount_of(mounts, &site.spec.path).filter(|_| site.spec.pool.is_none() && site.spec.replicated.is_none()).map(|(kind, _)| kind);
        let mut out = json!({
            "name": site.name(), "path": site.spec.path, "kind": kind, "ready": seen.is_ok(), "disks": disks.len(), "machines": machines,
            "promised": promised, "safe_writes": Value::Null, "safely": Value::Null, "share": Value::Null, "problem": Value::Null, "warnings": [], "free": Value::Null, "total": Value::Null, "files_left": Value::Null, "written": Value::Null, "missing_space": 0, "no_locks": false,
        });
        let nfs = site.name().is_some() && kind.as_ref().is_some_and(|k| k.starts_with("nfs"));
        if nfs || site.name().is_some() && kind.as_ref().is_some_and(|k| ["cifs", "smb3"].contains(&k.as_str())) {
            out["safe_writes"] = json!(*site.safe_writes.lock().unwrap());
        }
        if let Some(pool) = &site.spec.pool {
            (out["pool"], out["path"], out["kind"]) = (json!(pool.name), json!(pool.of), json!(pool.kind));
        }
        if site.spec.replicated.is_some() {
            (out["replicated"], out["path"], out["kind"]) = (json!(true), Value::Null, json!("replicated"));
        }
        let space = match seen {
            Ok(s) => s,
            Err(e) => {
                let mut why = capital(&format!("{e:#}"));
                if site.stuck.load(Ordering::Relaxed) && !running.is_empty() {
                    let mut names: Vec<_> = running.iter().map(|(v, ..)| format!("{} ({})", v.settings.name, v.id)).collect();
                    names.dedup();
                    why += &format!(". These machines have disks there and may be halted, although they say that they run: {}", names.join(", "));
                }
                out["problem"] = json!(why);
                return out;
            }
        };
        let written: u64 = space.files.iter().flatten().sum();
        // What the disks could still ask for beyond what there is.
        let short = promised.saturating_sub(written).saturating_sub(space.free);
        let mut warnings = space.notes.clone();
        if site.name().is_none() && let Some(e) = &*self.storage.unwritable.lock().unwrap() {
            warnings.push(format!("Nothing can be saved in the data folder: {e}. Until there is space, machines, settings, people and permissions cannot be changed, and what is done is not written in the audit log. The machines that are running go on until they need more disk"));
        }
        if is_low(&space) {
            warnings.push(format!("Only {} are free. When it fills up, the machines that write there are paused until there is space", size(space.free)));
            warnings.extend(self.no_room_in(&site.words()));
        }
        for ((v, i, d), _) in disks.iter().zip(&space.files).filter(|(_, f)| f.is_none()) {
            warnings.push(format!("Disk {i} of {} is missing: it was expected at {}", v.settings.name, self.file_of(v.id, *i, d).unwrap_or_default().display()));
        }
        // The data folder is of this node alone.
        if site.name().is_some() && has_no_locks(site).await {
            out["no_locks"] = json!(true);
            let seen = Some(site.proof.lock().unwrap().clone()).filter(locks::Proof::is_unseen).and_then(|p| p.warning());
            warnings.push(seen.unwrap_or_else(|| format!("It {NO_LOCKS}. Until then its machines cannot move to another node without their disks, nor start there if this one fails, unless they were already protected")));
            let mut names: Vec<_> = disks.iter().filter(|(v, ..)| self.entry(v.id).is_ok_and(|e| e.ha.is_marked())).map(|(v, ..)| v.settings.name.as_str()).collect();
            names.dedup();
            if !names.is_empty() {
                warnings.push(format!("Protected by high availability with disks here: {}. {ONLY_DEADLINE}", names.join(", ")));
            }
        } else if on_nfs3(&site.spec.path).await {
            warnings.push(format!("It {NFS3}. Until then its machines cannot move to another node without their disks, nor start there if this one fails"));
        } else {
            let seen = site.proof.lock().unwrap().warning();
            warnings.extend(seen);
        }
        warnings.extend(self.lapse_warning(site));
        if site.name().is_some() && site.spec.pool.is_none() && is_left_out(self.given_lately().await, &site.spec.path).await {
            warnings.push(format!("The service of Oxhive may not write there once it starts again, and its machines would stop working. {}", missing_line(&site.spec.path)));
        }
        if nfs {
            warnings.extend(site.safe_writes.lock().unwrap().warning().map(String::from));
        }
        (out["free"], out["total"], out["written"], out["missing_space"], out["warnings"]) = (json!(space.free), json!(space.total), json!(written), json!(short), json!(warnings));
        out["files_left"] = json!(space.left);
        if site.safely().is_some() {
            out["safely"] = json!({ "since": site.safely(), "left": self.left_unsafe(site).await });
        }
        if let Some(s) = space.several {
            out["several"] = s;
        }
        if site.spec.pool.is_some() {
            out["unused"] = json!(self.unused(site, &space.volumes));
        }
        out
    }

    /// Finishes what could not be finished before, and writes down what is wrong with the locations.
    pub async fn watch_storage(self: Arc<Self>) {
        let mut known: HashMap<String, String> = HashMap::new();
        let mut trying = None;
        let mut told = vec![];
        loop {
            // A drive that hangs has one thread waiting, not one more each minute.
            let mut one = trying.take().unwrap_or_else(|| {
                let data = self.data.clone();
                tokio::task::spawn_blocking(move || try_to_write(&data).err().map(|e| e.to_string()))
            });
            match tokio::time::timeout(Duration::from_secs(10), &mut one).await {
                Ok(r) => *self.storage.unwritable.lock().unwrap() = r.unwrap_or(None),
                Err(_) => trying = Some(one),
            }
            for e in self.entries() {
                // A busy machine takes care of itself.
                if self.has_disk_move(e.vm().id)
                    && let Ok(_op) = e.op.try_lock()
                    && e.require_idle().is_ok()
                {
                    let _ = self.settle_disk_move(&e).await;
                }
            }
            self.clean_leftovers().await;
            let open = self.open_copies();
            for (id, _, file) in open.iter().filter(|o| !told.contains(*o)) {
                eprintln!("Warning: machine {id} is encrypted, but its copy without encryption is still there: {}", file.display());
            }
            told = open;
            self.prove_all_locks().await;
            let seen = self.look_at_storage().await;
            self.settle_lapses().await;
            for s in seen {
                let name = in_words(s["name"].as_str());
                let wrong = s["problem"].as_str().map(String::from).or_else(|| Some(s["warnings"][0].as_str()?.into())).unwrap_or_default();
                // The free space is different every time.
                let kind = wrong.replace(|c: char| c.is_ascii_digit(), "");
                if known.get(&name).map_or("", String::as_str) != kind {
                    eprintln!("Storage, {name}: {}", if wrong.is_empty() { "everything is fine again" } else { &wrong });
                    known.insert(name, kind);
                }
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }
}

pub(super) fn check_name(name: &str) -> Result<()> {
    if !is_safe_name(name, 32) {
        return Err(Error::bad("Invalid name: up to 32 letters, digits, '.', '-' or '_', starting with a letter or digit"));
    }
    Ok(())
}

/// Those that a server that ended left beside this one (`migrate/stay.rs`).
pub(super) fn forget_old_proofs(beside: &Path) {
    let old = |f: &std::fs::DirEntry| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 3600));
    for f in beside.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with("move-") && old(&f) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The free space does not say it all: with a pool behind, it may be the pool that is full.
fn try_to_write(data: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let file = data.join(".room");
    let done = std::fs::File::create(&file).and_then(|mut f| f.write_all(&[b'x'; 4096]).and_then(|()| f.sync_all()));
    let _ = std::fs::remove_file(file);
    done
}

fn save_leftovers(data: &Path, list: &[(Spot, usize)]) -> anyhow::Result<()> {
    let spots: Vec<&Spot> = list.iter().map(|(s, _)| s).collect();
    write_atomic(&data.join("leftovers.json"), &serde_json::to_vec(&spots)?)
}

const OPEN_COPIES: &str = "open-copies.json";

fn save_open_copies(data: &Path, list: &[(u32, Spot)]) -> anyhow::Result<()> {
    write_atomic(&data.join(OPEN_COPIES), &serde_json::to_vec(list)?)
}

fn is_low(s: &Space) -> bool {
    s.free < enough(s)
}

fn enough(s: &Space) -> u64 {
    (s.total / 10).clamp(2 << 30, 50 << 30)
}

/// As the alerts write it.
pub(super) fn size(bytes: u64) -> String {
    let (mut n, mut unit) = (bytes as f64, 0);
    while n >= 1024.0 && unit < 4 {
        n /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(unit > 2 && n < 100.0);
    format!("{n:.digits$} {}", ["B", "KiB", "MiB", "GiB", "TiB"][unit])
}

pub(super) fn capital(text: &str) -> String {
    let mut c = text.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// With the place of its drive: with a folder inside, one that is pulled out and connected again would not be seen.
fn missing_line(path: &Path) -> String {
    crate::confined::cure(&mounts::drive_of(path).unwrap_or_else(|| path.into()))
}

async fn is_left_out(given: Option<Vec<PathBuf>>, path: &Path) -> bool {
    #[cfg(test)]
    if path.join("not-given").exists() {
        return true;
    }
    let (Some(given), path) = (given, path.to_path_buf()) else { return false };
    // One that does not answer says so by itself.
    aside(PATIENCE, move || crate::confined::is_left_out(&given, &path)).await.unwrap_or(false)
}

/// Whether that name is no longer the file that is open, or there is none.
fn is_gone(open: &File, name: &Path) -> bool {
    let (Ok(is), Ok(there)) = (open.metadata(), std::fs::metadata(name)) else { return true };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (is.dev(), is.ino()) != (there.dev(), there.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (is, there);
        false
    }
}

/// Prepares a folder as a location, or recognises one that already is. Returns its identity.
fn mark(path: &Path, server: &str, data: &Path) -> anyhow::Result<String> {
    use std::io::Write;
    let real = std::fs::canonicalize(path).context("that folder cannot be opened: mount its drive or create it first")?;
    anyhow::ensure!(real.is_dir(), "that is not a folder");
    anyhow::ensure!(!real.starts_with(data) && !data.starts_with(&real), "the location cannot contain the data folder of Oxhive nor be inside it");
    let file = path.join(MARK);
    match File::options().write(true).create_new(true).open(&file) {
        Ok(mut f) => {
            let id = serde_json::to_vec(&Mark { id: crate::auth::random_hex(12)? })?;
            // After an error the system would say later that the drive has it.
            f.write_all(&id).and_then(|_| f.sync_all()).inspect_err(|_| drop(std::fs::remove_file(&file)))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).context("nothing can be written in that folder"),
    }
    let mark: Mark = serde_json::from_slice(&std::fs::read(&file)?).with_context(|| format!("damaged file: {}", file.display()))?;
    anyhow::ensure!(!mark.id.is_empty(), "damaged file: {}", file.display());
    let own = path.join(FOLDER).join(server);
    std::fs::create_dir_all(&own).context("nothing can be written in that folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Some network drives do not have permissions.
        let _ = std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o700));
    }
    sync_folder(&file)?;
    sync_folder(&own)?;
    Ok(mark.id)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    pub struct Folder(pub PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The machine of the laboratory and two other "drives", `a` and `b`, already added.
    pub struct Drives {
        // Dropped in this order: the machines first.
        pub lab: Lab,
        pub root: Folder,
    }

    impl Drives {
        pub async fn new() -> Self {
            let lab = Lab::new().await;
            let root = Folder(lab.1.with_extension("drives"));
            for name in ["a", "b"] {
                let path = root.0.join(name);
                std::fs::create_dir_all(&path).unwrap();
                lab.0.add_location(name, path.to_str().unwrap()).await.unwrap();
            }
            Self { lab, root }
        }

        /// Disk files in a location.
        pub fn files(&self, name: &str) -> Vec<PathBuf> {
            let own = self.root.0.join(name).join(FOLDER).join(&self.lab.0.storage.server);
            std::fs::read_dir(own).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|x| x == "qcow2")).collect()
        }

        /// The same after whatever is being cleaned.
        pub async fn count(&self, name: &str) -> usize {
            self.lab.0.clean_leftovers().await;
            self.files(name).len()
        }

        pub async fn machine(&self, name: &str, locations: &[Option<&str>]) -> u32 {
            let settings = json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] });
            let disks = locations.iter().map(|l| NewDisk { size_gib: 1, location: l.map(Into::into), ..Default::default() }).collect();
            self.lab.0.create(None, serde_json::from_value(settings).unwrap(), disks).await.unwrap()
        }

        pub fn places(&self, id: u32) -> Vec<Option<String>> {
            self.lab.0.entry(id).unwrap().vm().disks.into_iter().map(|d| d.place.map(|p| p.location)).collect()
        }

        /// Swaps the folder for an empty one, like a drive that is not mounted, and back.
        async fn unplug(&self, name: &str) {
            // Windows does not rename a folder with an open file.
            self.lab.0.storage.unlock().await;
            rename(&self.root.0.join(name), &self.root.0.join("unplugged"));
            std::fs::create_dir(self.root.0.join(name)).unwrap();
        }

        fn plug(&self, name: &str) {
            std::fs::remove_dir(self.root.0.join(name)).expect("something was written there");
            std::fs::rename(self.root.0.join("unplugged"), self.root.0.join(name)).unwrap();
        }
    }

    /// Windows refuses while anything inside is open, as when something is being cleaned.
    pub fn rename(from: &Path, to: &Path) {
        for _ in 0..100 {
            if std::fs::rename(from, to).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        std::fs::rename(from, to).unwrap();
    }

    pub async fn message<T>(f: impl Future<Output = Result<T>>) -> String {
        f.await.err().expect("it must be refused").message
    }

    fn named(list: &[Value], name: &str) -> Value {
        list.iter().find(|l| l["name"] == name).unwrap().clone()
    }

    #[test]
    fn a_node_that_fails_leaves_locks_only_in_what_others_keep() {
        assert!(keeps_locks("nfs4", "rw,vers=4.2") && keeps_locks("nfs", "rw,vers=3") && keeps_locks("cifs", "rw"));
        assert!(!keeps_locks("nfs", "rw,vers=3,nolock") && !keeps_locks("ext4", "rw") && !keeps_locks("tmpfs", "rw"));
    }

    #[test]
    fn understands_the_mounts_of_linux() {
        let text = "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
            40 22 0:35 / /mnt/my\\040nas rw shared:2 master:1 - nfs4 host:/x rw,vers=4.2,hard,local_lock=none\n\
            41 22 0:36 / /mnt/old rw - nfs host:/y rw,vers=3,nolock,local_lock=all\n\
            42 22 0:37 / /mnt/old/in rw - ext4 /dev/sdb1 rw\n\
            43 42 0:38 / /mnt/old/in rw - xfs /dev/sdc1 rw\ngarbage";
        let kind = |p: &str| mount_of(text, Path::new(p)).map(|(k, o)| (k.clone(), private_locks(&k, &o)));
        assert_eq!(kind("/home/x"), Some(("ext4".into(), false)));
        assert_eq!(kind("/mnt/my nas/disks"), Some(("nfs4".into(), false)));
        assert_eq!(kind("/mnt/old/x"), Some(("nfs".into(), true)));
        assert_eq!(kind("/mnt/older"), Some(("ext4".into(), false)));
        assert_eq!(kind("/mnt/old/in/x"), Some(("xfs".into(), false)), "the last one hides the other");
        assert_eq!(mount_of("", Path::new("/x")), None);
    }

    #[test]
    fn warns_before_it_fills_up() {
        let low = |free: u64, total: u64| is_low(&Space { free: free << 30, total: total << 30, ..Default::default() });
        assert!(low(9, 100) && !low(11, 100));
        assert!(!low(60, 10_000) && low(40, 10_000), "large drives do not need a tenth free");
        assert!(low(1, 5) && !low(3, 5));
        assert_eq!([size(407 << 20), size(9 << 30)], ["407 MiB", "9.0 GiB"]);
        assert_eq!(normal(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
    }

    #[test]
    fn says_why_a_machine_is_paused() {
        let vm: Vm = serde_json::from_value(json!({ "id": 100, "settings": { "name": "a", "cores": 1, "memory_mib": 64 },
            "disks": [{ "size_gib": 1 }, { "size_gib": 1, "place": { "location": "nas", "file": "x/y.qcow2" } }] })).unwrap();
        let blocks = |a: &str, b: &str| json!([{ "device": "cd" }, { "device": "disk1", "io-status": b }, { "device": "disk0", "io-status": a }]);
        let none = crate::qmp::Errors::new();
        let said = |disk: &str, full, other| crate::qmp::Errors::from([(disk.to_string(), crate::qmp::Reasons { full, other, ..Default::default() })]);
        let heard = BTreeSet::from([0, 1]);
        let moved = |blocks: &Value, moved: &[usize]| fault(&vm, blocks, &none, moved.to_vec(), false, &heard).map(|f| (f.text, f.failed)).unwrap();
        let unheard = |blocks: &Value, errors: &crate::qmp::Errors, noted: &[usize]| fault(&vm, blocks, errors, vec![], false, &noted.iter().copied().collect()).unwrap();
        let fault = |blocks: &Value, errors: &crate::qmp::Errors| fault(&vm, blocks, errors, vec![], false, &heard).map(|f| (f.text, f.failed, f.disks)).unwrap();
        let (full, failed, _) = fault(&blocks("ok", "nospace"), &none);
        assert!(!failed && full.contains("no space left in location nas for disk 1") && full.contains("resume"), "{full}");
        let (text, failed, disks) = fault(&blocks("failed", "ok"), &none);
        assert!(failed && disks == [0] && text.contains("disk 0, in the data folder") && text.contains("stop the machine by force and start it") && text.contains("It is not resumed"), "{text}");
        assert!(!fault(&Value::Null, &none).1 && fault(&Value::Null, &none).0.contains("one of its drives"));
        // A quota is a lack of space, although `query-block` takes it for a drive that fails.
        assert!(!fault(&blocks("ok", "failed"), &said("disk1", true, false)).1);
        // What it is read from while it arrives is not its drive.
        let reader = crate::qmp::Errors::from([("disk1".to_string(), crate::qmp::Reasons { reader: true, ..Default::default() })]);
        assert!(!fault(&blocks("ok", "failed"), &reader).1);
        assert_eq!(fault(&blocks("failed", "failed"), &reader).2, [0]);
        // And the first error of a disk does not hide the next one.
        assert_eq!(fault(&blocks("ok", "nospace"), &said("disk1", true, true)).2, [1]);
        assert_eq!(fault(&blocks("nospace", "failed"), &none).2, [1], "space for the other one cures nothing");
        // QEMU says the same of a disk that was moved until it is resumed.
        let (text, failed) = moved(&blocks("ok", "nospace"), &[1]);
        assert!(!failed && text.contains("disk 1 is already in its new place, location nas") && text.contains("Resume the machine"), "{text}");
        let (text, failed) = moved(&blocks("ok", "failed"), &[1]);
        assert!(failed && text.contains("already in its new place, location nas") && text.contains("by force and start it"), "{text}");
        assert!(super::fault(&vm, &blocks("failed", "ok"), &none, vec![], true, &BTreeSet::new()).unwrap().text.contains("started without asking anybody"));
        assert!(moved(&blocks("nospace", "nospace"), &[1]).0.contains("no space left in the data folder for disk 0"), "the other one is still where it was");
        // Nobody heard why, so it is not said to be the drive.
        let f = unheard(&blocks("ok", "failed"), &none, &[]);
        assert!(f.failed && f.unknown && f.disks == [1] && f.text.contains("it is not known which one") && f.text.contains("disk 1, in location nas") && !f.text.contains("It is not resumed"), "{}", f.text);
        assert!(unheard(&blocks("failed", "ok"), &said("disk1", true, false), &[]).unknown, "what was heard is of the other one");
        for f in [unheard(&blocks("ok", "failed"), &said("disk1", false, true), &[]), unheard(&blocks("ok", "failed"), &none, &[1]), unheard(&blocks("failed", "failed"), &said("disk1", false, true), &[])] {
            assert!(f.failed && !f.unknown && f.text.contains("It is not resumed"), "{}", f.text);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn empties_only_what_nobody_else_has() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let dir = Folder(std::env::temp_dir().join(format!("oxhive-empty-{}", crate::auth::random_hex(6).unwrap())));
        std::fs::create_dir(&dir.0).unwrap();
        let (file, other) = (dir.0.join("disk-0.qcow2"), dir.0.join("other"));
        let make = || std::fs::write(&file, vec![1; 1 << 20]).unwrap();
        for when in [When::Before, When::After] {
            make();
            let seen = watched(&file);
            discard(&file, when).unwrap();
            let left = seen.metadata().unwrap();
            assert_eq!((file.exists(), left.nlink(), left.len()), (false, 0, 0), "{when:?}");
            // Another name of the same file.
            make();
            std::fs::hard_link(&file, &other).unwrap();
            discard(&file, when).unwrap();
            assert_eq!((file.exists(), std::fs::metadata(&other).unwrap().len()), (false, 1 << 20));
            // Only the link goes.
            symlink(&other, &file).unwrap();
            discard(&file, when).unwrap();
            assert_eq!((file.exists(), std::fs::metadata(&other).unwrap().len()), (false, 1 << 20));
            std::fs::remove_file(&other).unwrap();
            // Somebody has it open, even if only to read.
            make();
            let open = File::open(&file).unwrap();
            discard(&file, when).unwrap();
            assert_eq!((file.exists(), open.metadata().unwrap().len()), (false, 1 << 20));
            assert_eq!(discard(&file, when).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        }
        make();
        let seen = watched(&file);
        discard(&file, When::Never).unwrap();
        assert_eq!((file.exists(), seen.metadata().unwrap().len()), (false, 1 << 20));
        let vm = dir.0.join("100");
        std::fs::create_dir(&vm).unwrap();
        std::fs::write(vm.join("disk-0.qcow2"), vec![1; 1 << 20]).unwrap();
        let seen = watched(&vm.join("disk-0.qcow2"));
        remove_folder(&vm).unwrap();
        assert_eq!((vm.exists(), seen.metadata().unwrap().len()), (false, 0));
        assert_eq!(remove_folder(&vm).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    }

    /// To ask about a file after it has no name, without having it open for anybody else.
    #[cfg(target_os = "linux")]
    pub fn watched(file: &Path) -> File {
        std::os::unix::fs::OpenOptionsExt::custom_flags(File::options().read(true), libc::O_PATH).open(file).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_another_disk_is_made_from_is_not_deleted() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.set_template(100, true).await.unwrap();
        let id = m.clone_vm(100, serde_json::from_value(json!({ "name": "linked", "linked": true })).unwrap()).await.unwrap();
        // As if its machine did not have it any more, which nothing here does.
        let e = m.entry(100).unwrap();
        let whole = e.vm();
        e.vm.write().unwrap().disks.truncate(1);
        drop(m.hold(vec![Manager::spot(100, 1, &None, false)]).unwrap());
        m.clean_leftovers().await;
        let file = disk_path(&m.vm_dir(100), 1);
        assert!(std::fs::metadata(&file).unwrap().len() > 0);
        m.delete(id).await.unwrap();
        m.clean_leftovers().await;
        assert!(!file.exists(), "now it can go");
        *e.vm.write().unwrap() = whole;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_what_is_in_the_folder_of_the_disks_is_cleaned() {
        let d = Drives::new().await;
        let (m, id) = (&d.lab.0, d.machine("far", &[Some("a")]).await);
        let own = m.entry(id).unwrap().vm().disks[0].place.clone().unwrap().file;
        let (server, name) = own.split_once('/').unwrap();
        let outside = d.root.0.join("a").join("letter");
        std::fs::write(&outside, b"x").unwrap();
        let mut gone = m.entry(id).unwrap().vm();
        gone.id = 900;
        for file in ["../letter".to_string(), format!("./{own}"), format!("{server}//{name}"), format!("{server}/../{own}")] {
            gone.disks[0].place.as_mut().unwrap().file = file;
            m.forget_disks(&gone).unwrap();
        }
        assert_eq!(d.count("a").await, 1);
        assert!(outside.exists() && m.storage.leftovers.lock().unwrap().is_empty());
        // The same disk with its own name goes when its machine does.
        m.delete(id).await.unwrap();
        assert_eq!(d.count("a").await, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_absent_location_is_not_an_empty_folder() {
        let d = Drives::new().await;
        let m = &d.lab.0;
        let id = d.machine("far", &[None, Some("a")]).await;
        assert_eq!((d.places(id), d.files("a").len()), (vec![None, Some("a".into())], 1));
        d.unplug("a").await;
        let snapshots = async |id| m.snapshots(id).await;
        assert!(snapshots(id).await.is_ok(), "the first disk is here");
        let far = NewDisk { size_gib: 1, location: Some("a".into()), ..Default::default() };
        let copy = || serde_json::from_value::<NewClone>(json!({ "name": "x", "locations": ["a"] })).unwrap();
        for text in [
            message(m.start(id)).await,
            message(m.add_disk(100, far.clone())).await,
            message(m.resize_disk(id, 1, 2)).await,
            message(m.snapshot_create(id, "x")).await,
            message(m.backup(id, false)).await,
            message(m.clone_vm(100, copy())).await,
            message(m.move_disk(100, 0, Some("a".into()))).await,
            message(m.move_disk(id, 1, None)).await,
        ] {
            assert!(text.contains("not connected") && text.contains(d.root.0.join("a").to_str().unwrap()), "{text}");
        }
        let seen = named(&m.storage().await, "a");
        assert_eq!((&seen["ready"], &seen["free"], &seen["promised"]), (&json!(false), &Value::Null, &json!(1u64 << 30)));
        // The rest works as always, also after a restart without the drive.
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
        assert!(message(Lab::open(&d.lab.1).start(id)).await.contains("not connected"));
        // Another drive in its place is not it either.
        std::fs::write(d.root.0.join("a").join(MARK), r#"{"id":"other"}"#).unwrap();
        assert!(message(m.start(id)).await.contains("another one is there"));
        std::fs::remove_file(d.root.0.join("a").join(MARK)).unwrap();

        // Deleted without the drive: its disk goes when the drive comes back.
        m.delete(id).await.unwrap();
        assert_eq!(std::fs::read_dir(d.root.0.join("a")).unwrap().count(), 0);
        let known = Lab::open(&d.lab.1);
        assert!(known.storage.leftovers.lock().unwrap().iter().any(|(s, _)| s.location.is_some()), "a new server also knows");
        assert!(d.root.0.join("unplugged").join(FOLDER).join(&m.storage.server).read_dir().unwrap().count() == 2, "the disk and the lock");
        m.storage.unlock().await;
        d.plug("a");
        assert_eq!(d.count("a").await, 0);
        m.add_disk(100, far).await.unwrap();
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_does_not_answer_holds_up_nobody_else() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        let id = d.machine("far", &[Some("a")]).await;
        let site = m.storage.site(Some("a")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (held, ready) = tokio::sync::oneshot::channel();
        let stuck = std::thread::spawn(move || {
            let _stall = site.stall.lock().unwrap();
            held.send(()).unwrap();
            let _ = rx.recv();
        });
        ready.await.unwrap();
        let far = tokio::spawn({ let m = m.clone(); async move { m.start(id).await } });
        // Meanwhile everything about the other machine works.
        let begun = Instant::now();
        m.start(100).await.unwrap();
        m.snapshot_create(100, "x").await.unwrap();
        m.stop(100).await.unwrap();
        m.storage().await;
        // Nor does it hold up the server when it closes.
        let closing = Instant::now();
        m.disconnect().await;
        assert!(closing.elapsed() < Duration::from_secs(10));
        assert!(far.await.unwrap().unwrap_err().message.contains("does not answer"));
        assert!(begun.elapsed() < Duration::from_secs(90));
        // Once it is known, nobody waits again, and no more threads are left waiting.
        let begun = Instant::now();
        for _ in 0..20 {
            assert!(message(m.start(id)).await.contains("does not answer"));
        }
        assert_eq!(named(&m.storage().await, "a")["ready"], false);
        assert!(begun.elapsed() < PATIENCE, "{:?}", begun.elapsed());
        tx.send(()).unwrap();
        stuck.join().unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        m.start(id).await.unwrap();
        m.stop(id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_hangs_says_which_machines_it_may_halt() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        let id = d.machine("far", &[Some("a")]).await;
        d.machine("off", &[Some("a")]).await;
        m.start(id).await.unwrap();
        assert!(named(&m.storage().await, "a")["problem"].is_null());
        let site = m.storage.site(Some("a")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (held, ready) = tokio::sync::oneshot::channel();
        let stuck = std::thread::spawn(move || {
            let _stall = site.stall.lock().unwrap();
            held.send(()).unwrap();
            let _ = rx.recv();
        });
        ready.await.unwrap();
        let why = named(&m.storage().await, "a")["problem"].as_str().unwrap().to_string();
        assert!(why.contains("does not answer") && why.contains(&format!("far ({id})")) && !why.contains("off ("), "{why}");
        tx.send(()).unwrap();
        stuck.join().unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(named(&m.storage().await, "a")["problem"].is_null());
        m.stop(id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn does_not_start_without_all_its_disks() {
        let d = Drives::new().await;
        let m = &d.lab.0;
        let id = d.machine("far", &[Some("a")]).await;
        let file = d.files("a").remove(0);
        let away = file.with_extension("away");
        std::fs::rename(&file, &away).unwrap();
        let text = message(m.start(id)).await;
        assert!(text.contains("Disk 0 is missing") && text.contains(file.file_name().unwrap().to_str().unwrap()), "{text}");
        assert!(named(&m.storage().await, "a")["warnings"][0].as_str().unwrap().contains("Disk 0 of far is missing"));
        std::fs::rename(&away, &file).unwrap();
        // The one it was made from, without telling whose it is.
        m.set_template(id, true).await.unwrap();
        let linked = m.clone_vm(id, serde_json::from_value(json!({ "name": "linked", "linked": true, "locations": ["b"] })).unwrap()).await.unwrap();
        std::fs::rename(&file, &away).unwrap();
        let text = message(m.start(linked)).await;
        assert!(text.contains("template, which is missing") && !text.contains("far"), "{text}");
        std::fs::rename(&away, &file).unwrap();
        m.start(linked).await.unwrap();
        m.stop(linked).await.unwrap();
        std::fs::remove_file(disk_path(&m.vm_dir(100), 1)).unwrap();
        assert!(message(m.start(100)).await.contains("Disk 1 is missing"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_one_server_uses_the_folder() {
        let d = Drives::new().await;
        let id = d.machine("far", &[Some("a")]).await;
        // A copy of the data folder, as after restoring it in another computer.
        let second = Lab::open(&d.lab.1);
        assert!(message(second.start(id)).await.contains("another Oxhive"));
        assert_eq!(named(&second.storage().await, "a")["ready"], false);
        d.lab.0.disconnect().await;
        second.start(id).await.unwrap();
        second.stop(id).await.unwrap();
        assert!(message(d.lab.0.start(id)).await.contains("another Oxhive"));
        second.disconnect().await;

        // Another server, with machines of its own, shares the location but not the folder.
        let other = Folder(d.lab.1.with_extension("other"));
        std::fs::create_dir_all(&other.0).unwrap();
        let third = Lab::open(&other.0);
        third.add_location("shared", d.root.0.join("a").to_str().unwrap()).await.unwrap();
        d.lab.0.start(id).await.unwrap();
        third.storage().await;
        d.lab.0.stop(id).await.unwrap();
        assert_eq!(d.files("a").len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_the_service_could_not_write_after_a_restart_is_not_added() {
        let d = Drives::new().await;
        let (m, c) = (&d.lab.0, d.root.0.join("c"));
        std::fs::create_dir_all(&c).unwrap();
        std::fs::write(c.join("not-given"), "").unwrap();
        let text = message(m.add_location("c", c.to_str().unwrap())).await;
        assert!(text.contains(&missing_line(&c)) && text.contains("ReadWritePaths=-/") && text.contains("add the location again"), "{text}");
        assert!(!c.join(MARK).exists(), "nothing is left there");
        std::fs::remove_file(c.join("not-given")).unwrap();
        m.add_location("c", c.to_str().unwrap()).await.unwrap();
        // One that was there from before goes on, and it is said.
        let warned = async || named(&m.storage().await, "c")["warnings"].to_string().contains("ReadWritePaths");
        assert!(!warned().await);
        std::fs::write(c.join("not-given"), "").unwrap();
        assert!(warned().await);
        let id = d.machine("there", &[Some("c")]).await;
        m.delete(id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_of_nfs_3_is_for_one_node_alone() {
        let d = Drives::new().await;
        let (m, other, c) = (&d.lab.0, Lab::new().await, d.root.0.join("c"));
        let path = c.to_str().unwrap();
        std::fs::create_dir_all(&c).unwrap();
        std::fs::write(c.join("is-nfs3"), "").unwrap();
        m.add_location("c", path).await.unwrap();
        let text = message(other.0.add_location("c", path)).await;
        assert!(text.contains("Another Oxhive already") && text.contains("NFS 4"), "{text}");
        // Something that is not a folder cannot be read either, also for root.
        let (inside, away) = (c.join(FOLDER), c.join("away"));
        std::fs::rename(&inside, &away).unwrap();
        std::fs::write(&inside, "").unwrap();
        let text = message(other.0.add_location("c", path)).await;
        assert!(text.contains("is not known") && text.contains("NFS 3"), "{text}");
        std::fs::remove_file(&inside).unwrap();
        std::fs::rename(&away, &inside).unwrap();
        // For itself it goes on, and it is said.
        let id = d.machine("here", &[Some("c")]).await;
        assert!(named(&m.storage().await, "c")["warnings"].to_string().contains("NFS 3"));
        let vm = m.entry(id).unwrap().vm();
        let why = m.unshareable(&vm).await.unwrap();
        assert!(why.contains("location c") && why.contains("NFS 4"), "{why}");
        std::fs::remove_file(c.join("is-nfs3")).unwrap();
        assert_eq!(m.unshareable(&vm).await, None);
        // The other one sees it with NFS 3, and this one does not.
        other.0.add_location("mine", path).await.unwrap();
        let marks = BTreeMap::from([("c".to_string(), m.storage.site(Some("c")).unwrap().mark().to_string())]);
        other.0.place_here(&mut vm.clone(), &marks, "the first").await.unwrap();
        std::fs::write(c.join("is-nfs3"), "").unwrap();
        assert!(message(other.0.place_here(&mut vm.clone(), &marks, "the first")).await.contains("NFS 3"));
        m.delete(id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_cannot_be_made_or_changed_leaves_nothing() {
        let lab = Lab::new().await;
        let disk = lab.1.join("one.qcow2");
        assert!(lab.0.create_image(&disk, None, Some("missing.qcow2"), None).await.is_err());
        assert!(!disk.exists());
        let drive = qemu::Drive { path: disk.clone(), direct: false, keeps: false, session: None, bases: vec![], behind: None, key: None };
        // One that is not there is not made in passing.
        let args = ["resize".as_ref(), "-f".as_ref(), "qcow2".as_ref(), disk.as_os_str(), "2G".as_ref()];
        assert!(lab.0.img_kept(&drive, args).await.is_err());
        assert!(!disk.exists());
        lab.0.create_image(&disk, Some(1 << 30), None, None).await.unwrap();
        lab.0.img_kept(&drive, args).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_without_locks_is_for_one_node_alone() {
        let d = Drives::new().await;
        let (m, other, c) = (&d.lab.0, Lab::new().await, d.root.0.join("c"));
        std::fs::create_dir_all(&c).unwrap();
        std::fs::write(c.join("is-loose"), "").unwrap();
        m.add_location("c", c.to_str().unwrap()).await.unwrap();
        other.0.add_location("mine", c.to_str().unwrap()).await.unwrap();
        // For itself it goes on, and it is said.
        let id = d.machine("here", &[Some("c")]).await;
        let seen = named(&m.storage().await, "c").clone();
        assert!(seen["no_locks"] == true && seen["warnings"].to_string().contains("without nolock"), "{seen}");
        assert!(!seen["warnings"].to_string().contains("Protected by"), "{seen}");
        let vm = m.entry(id).unwrap().vm();
        let why = m.unshareable(&vm).await.unwrap();
        assert!(why.contains("location c, which has no locks") && why.contains("local_lock"), "{why}");
        let marks = BTreeMap::from([("c".to_string(), m.storage.site(Some("c")).unwrap().mark().to_string())]);
        assert!(message(other.0.place_here(&mut vm.clone(), &marks, "the first")).await.contains("Location mine of this node has no locks"));
        std::fs::remove_file(c.join("is-loose")).unwrap();
        assert_eq!(m.unshareable(&vm).await, None);
        other.0.place_here(&mut vm.clone(), &marks, "the first").await.unwrap();
        let seen = named(&m.storage().await, "c").clone();
        assert!(seen["no_locks"] == false && !seen["warnings"].to_string().contains("no locks"), "{seen}");
        m.delete(id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn adds_and_removes_locations() {
        let d = Drives::new().await;
        let m = &d.lab.0;
        let path = |p: &str| d.root.0.join(p).to_str().unwrap().to_string();
        std::fs::create_dir_all(d.root.0.join("a/inside")).unwrap();
        std::fs::create_dir_all(d.root.0.join("c")).unwrap();
        std::fs::write(d.root.0.join("file"), b"x").unwrap();
        let data = d.lab.1.to_str().unwrap().to_string();
        for (name, folder, why) in [
            ("../x", path("c"), "Invalid name"), ("", path("c"), "Invalid name"), ("A", path("c"), "already a location"),
            ("c", "relative".into(), "complete path"), ("c", path("c/../../x"), "complete path"), ("c", format!("{}\n", path("c")), "complete path"),
            ("c", path("gone"), "cannot be opened"), ("c", path("file"), "not a folder"),
            ("c", path("a"), "part of location a"), ("c", path("a/inside"), "part of location a"), ("c", d.root.0.to_str().unwrap().into(), "part of location"),
            ("c", data.clone(), "data folder"), ("c", format!("{data}/vms"), "data folder"),
        ] {
            let text = message(m.add_location(name, &folder)).await;
            assert!(text.contains(why), "{name} {folder}: {text}");
        }
        assert_eq!(std::fs::read_dir(d.root.0.join("a/inside")).unwrap().count(), 0);
        // The same drive under another path.
        std::fs::copy(d.root.0.join("a").join(MARK), d.root.0.join("c").join(MARK)).unwrap();
        assert!(message(m.add_location("c", &path("c"))).await.contains("part of location a"));
        std::fs::write(d.root.0.join("c").join(MARK), "{").unwrap();
        assert!(message(m.add_location("c", &path("c"))).await.contains("amaged"));

        let id = d.machine("far", &[Some("a")]).await;
        assert!(message(m.remove_location("a")).await.contains("1 disks"));
        assert!(message(m.remove_location("nope")).await.contains("no storage location"));
        m.delete(id).await.unwrap();
        m.remove_location("a").await.unwrap();
        assert!(message(m.add_disk(100, NewDisk { size_gib: 1, location: Some("a".into()), ..Default::default() })).await.contains("no storage location"));
        let names = |m: &Manager| m.storage.sites().iter().map(|s| s.name().map(String::from)).collect::<Vec<_>>();
        assert_eq!(names(&Lab::open(&d.lab.1)), [None, Some("b".into())]);
        // It can come back, with the identity it had.
        m.add_location("again", &path("a")).await.unwrap();
        assert_eq!(d.count("a").await, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn everything_works_wherever_the_disks_are() {
        let d = Drives::new().await;
        let m = &d.lab.0;
        let id = d.machine("far", &[Some("a"), None]).await;
        let io = async |id: u32, line: &str| {
            let e = m.entry(id).unwrap();
            e.qmp("human-monitor-command", Some(json!({ "command-line": format!("qemu-io disk0 \"{line}\"") }))).await.unwrap();
        };
        let same = async |a: u32, b: u32| {
            let file = |id: u32| m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap();
            qemu::img(&m.tools, ["compare".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), file(a).as_os_str(), file(b).as_os_str()]).await.unwrap();
        };
        m.start(id).await.unwrap();
        io(id, "write -P 1 0 4M").await;
        m.snapshot_create(id, "live").await.unwrap();
        m.backup(id, false).await.unwrap();
        m.stop(id).await.unwrap();
        m.backup(id, false).await.unwrap();
        let backup = d.lab.newest().await["id"].as_str().unwrap().to_string();
        m.resize_disk(id, 0, 2).await.unwrap();
        m.snapshot_rollback(id, "live").await.unwrap();
        m.snapshot_delete(id, "live").await.unwrap();

        // Restored where it was, or wherever they say.
        let where_it_was = m.restore_backup(backup.clone(), None, false, vec![]).await.unwrap();
        assert_eq!(d.places(where_it_was), [Some("a".into()), None]);
        let elsewhere = m.restore_backup(backup.clone(), None, false, vec![None, Some("b".into())]).await.unwrap();
        assert_eq!(d.places(elsewhere), [None, Some("b".into())]);
        assert!(message(m.restore_backup(backup.clone(), None, false, vec![None; 3])).await.contains("each of the 2"));
        same(id, where_it_was).await;
        same(id, elsewhere).await;

        // Copies, and linked ones across locations in both directions.
        let new = |v: Value| serde_json::from_value::<NewClone>(v).unwrap();
        let full = m.clone_vm(id, new(json!({ "name": "full", "locations": ["b"] }))).await.unwrap();
        assert_eq!(d.places(full), [Some("b".into()), Some("b".into())]);
        same(id, full).await;
        m.set_template(id, true).await.unwrap();
        let mut linked = vec![];
        for place in [json!([]), json!([null]), json!(["b"])] {
            linked.push(m.clone_vm(id, new(json!({ "name": format!("l{}", linked.len()), "linked": true, "locations": place }))).await.unwrap());
        }
        assert_eq!(linked.iter().map(|l| d.places(*l)).collect::<Vec<_>>(), [vec![Some("a".into()), None], vec![None, None], vec![Some("b".into()); 2]]);
        assert_eq!(m.links(id).await.unwrap()["machines"], json!(linked));
        for l in &linked {
            assert_eq!(m.links(*l).await.unwrap()["template"], id);
            m.start(*l).await.unwrap();
            io(*l, "write -P 2 1M 1M").await;
            m.stop(*l).await.unwrap();
        }
        same(linked[0], linked[1]).await;
        same(linked[0], linked[2]).await;
        same(id, full).await;
        // A machine linked from a location that is absent still counts, without looking at it.
        m.delete(linked.remove(0)).await.unwrap();
        m.delete(linked.remove(0)).await.unwrap();
        d.unplug("b").await;
        assert!(message(m.delete(id)).await.contains("linked"));
        assert!(message(m.move_disk(id, 0, None)).await.contains("linked"));
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
        d.plug("b");
        m.backup(linked[0], false).await.unwrap();
        for id in [linked[0], id, full, elsewhere, where_it_was] {
            m.delete(id).await.unwrap();
        }
        assert_eq!((d.count("a").await, d.count("b").await), (0, 0));

        // A backup from another server, whose locations are not here.
        m.remove_location("a").await.unwrap();
        let restored = m.restore_backup(backup, None, false, vec![]).await.unwrap();
        assert_eq!(d.places(restored), [None, None]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_dead_server_was_building_is_cleaned() {
        let d = Drives::new().await;
        let m = &d.lab.0;
        let dir = m.building().unwrap();
        let new = m.allot(&dir.0, 0, "half", 1, Some("a"), false).await.unwrap();
        m.create_image(&new.path, Some(1 << 30), None, None).await.unwrap();
        m.clean_leftovers().await;
        assert_eq!(d.files("a").len(), 1, "somebody is using it");
        std::mem::forget((new, dir));
        m.disconnect().await;
        let second = Lab::open(&d.lab.1);
        second.clean_leftovers().await;
        assert_eq!(d.files("a").len(), 0);
        assert!(second.storage.leftovers.lock().unwrap().is_empty());
        second.disconnect().await;
        // A name that is used again is not deleted because of its past.
        std::fs::write(d.lab.1.join("leftovers.json"), r#"[{"location":null,"file":"vms/100/disk-0.qcow2"}]"#).unwrap();
        Lab::open(&d.lab.1).clean_leftovers().await;
        assert!(disk_path(&m.vm_dir(100), 0).exists());
    }
}
