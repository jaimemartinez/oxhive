//! Disks that keep each write before it is confirmed, although the server of their location only has it in its memory.
//!
//! A server like that loses in a power cut what it had confirmed, and the kernel of the node connects to it again without telling
//! anybody. What cures it from here is that each write asks to be kept (FUA). That is what the kernel does with a file marked as
//! synchronous, but only if nothing else has to be written for it: a disk that still gets its blocks as it is written lost something
//! in the trials. So such a disk has all its blocks, was written once from end to end, and has the mark. It costs its whole
//! size, and speed: see "Write safely" in docs/STORAGE.md.
//!
//! The mark is only given to a disk that is whole. What takes that away later is a snapshot, whose disk grows again and
//! which is seen in the disk itself, and growing it while its machine runs, which takes away the mark.

use super::*;
use crate::manager::backup::Busy;
use crate::manager::template::Copy;

const GROWS: &str = "it does not have all its blocks yet";

/// What a disk is, without reading more than its beginning.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::manager) enum Kept {
    Each,
    /// It has snapshots, so it gets new blocks when it is written.
    Snapshots,
    /// It only has what differs from the disk of a template.
    Linked,
    /// Its blocks are those of an encrypted disk, and nobody has tried to make them all at once.
    Locked,
    No,
}

impl Kept {
    fn why(self) -> Option<&'static str> {
        match self {
            Self::Each => None,
            Self::Snapshots => Some("it has snapshots. Delete them first"),
            Self::Linked => Some("it only has what differs from the disk of its template. Separate the machine from it first"),
            Self::Locked => Some("it is encrypted"),
            Self::No => Some(GROWS),
        }
    }
}

#[cfg(target_os = "linux")]
fn is_marked(file: &File) -> std::io::Result<bool> {
    match rustix::fs::ioctl_getflags(file) {
        Ok(f) => Ok(f.contains(rustix::fs::IFlags::SYNC)),
        // A file system without marks has none marked.
        Err(rustix::io::Errno::NOTTY | rustix::io::Errno::OPNOTSUPP | rustix::io::Errno::INVAL) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Whoever has it open already goes on as it was.
#[cfg(target_os = "linux")]
fn mark(file: &Path, on: bool) -> std::io::Result<()> {
    let f = File::open(file)?;
    if is_marked(&f)? == on {
        return Ok(());
    }
    let mut flags = rustix::fs::ioctl_getflags(&f)?;
    flags.set(rustix::fs::IFlags::SYNC, on);
    rustix::fs::ioctl_setflags(&f, flags)?;
    f.sync_all()
}

#[cfg(not(target_os = "linux"))]
fn is_marked(_: &File) -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(not(target_os = "linux"))]
fn mark(_: &Path, on: bool) -> std::io::Result<()> {
    if on { Err(std::io::ErrorKind::Unsupported.into()) } else { Ok(()) }
}

pub(super) fn look(disk: &Path) -> std::io::Result<Kept> {
    if is_volume(disk) {
        return Ok(Kept::No);
    }
    let mut f = File::open(disk)?;
    let mut head = [0; 64];
    std::io::Read::read_exact(&mut f, &mut head)?;
    let number = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().unwrap());
    Ok(if number(8) | number(12) != 0 {
        Kept::Linked
    } else if number(32) != 0 {
        Kept::Locked
    } else if number(60) != 0 {
        Kept::Snapshots
    } else if is_marked(&f)? {
        Kept::Each
    } else {
        Kept::No
    })
}

/// Whether the mark is there, whatever else: such a disk is not told to let go of its blocks.
pub(super) fn has_mark(disk: &Path) -> bool {
    !is_volume(disk) && File::open(disk).and_then(|f| is_marked(&f)).unwrap_or(false)
}

async fn unless_cancelled<T>(busy: &Busy, f: impl Future<Output = T>) -> Result<T> {
    let mut f = std::pin::pin!(f);
    loop {
        tokio::select! {
            r = &mut f => return Ok(r),
            _ = tokio::time::sleep(Duration::from_millis(300)) => if busy.cancelled() { return Err(Error::conflict("Move cancelled")) },
        }
    }
}

impl Site {
    /// Since when its disks have to keep each write.
    pub(in crate::manager) fn safely(&self) -> Option<u64> {
        *self.safely.lock().unwrap()
    }
}

impl Manager {
    /// How large its machine sees it, which may not be a whole number of GiB.
    pub(in crate::manager) async fn inside(&self, disk: &Path) -> Result<u64> {
        let f = disk.to_path_buf();
        let read = move || {
            let mut head = [0; 32];
            std::io::Read::read_exact(&mut File::open(f)?, &mut head)?;
            std::io::Result::Ok(u64::from_be_bytes(head[24..].try_into().unwrap()))
        };
        Ok(aside(PATIENCE, read).await.context("the storage location does not answer")??)
    }

    async fn how_kept(&self, file: &Path) -> Result<Kept> {
        let f = file.to_path_buf();
        Ok(aside(PATIENCE, move || look(&f)).await.context("the storage location does not answer")??)
    }

    /// Whether this disk has to be written whole when it goes to a location, or to the one where it already is.
    pub(in crate::manager) async fn goes_whole(&self, source: &Path, to: &Site) -> Result<bool> {
        Ok(to.safely().is_some() && self.how_kept(source).await? == Kept::No)
    }

    async fn mark_disk(&self, file: &Path, on: bool) -> Result<()> {
        let f = file.to_path_buf();
        aside(PATIENCE, move || mark(&f, on)).await.context("the storage location does not answer")?.map_err(|e| Error::conflict(format!("The disk cannot be marked so that each write is kept: {e}")))
    }

    /// Before a disk gets blocks that it did not have. Its machine goes on as it was until it is started again.
    pub(in crate::manager) async fn no_longer_whole(&self, file: &Path) -> Result<()> {
        if is_volume(file) { Ok(()) } else { self.mark_disk(file, false).await }
    }

    /// Makes a disk with all its blocks: empty, or as `from`, which nobody is writing to. If the server goes away meanwhile, what was
    /// confirmed of it may be missing, and it does not count.
    pub(in crate::manager) async fn create_whole(&self, to: &Path, bytes: u64, from: Option<&Path>, dir: &Path, busy: &Busy) -> Result<()> {
        let site = self.storage.site_of(to);
        let before = self.when_it_broke(&site).await?;
        if let Some(from) = from {
            let source = format!("driver=qcow2,file.driver={},file.filename={}", driver_of(from), qemu::esc(from));
            let copy = [Copy { to: to.into(), source, size: bytes, whole: true, opens: None, key: None }];
            self.copy_images(&copy, dir, busy).await?;
            self.compare_images(&copy, dir, busy).await?;
        } else {
            let size = bytes.to_string();
            let args = ["create", "-q", "-f", "qcow2", "-o", "preallocation=full"].map(AsRef::<std::ffi::OsStr>::as_ref);
            let held = hear(to, true).await?;
            unless_cancelled(busy, qemu::img(&self.tools, args.into_iter().chain([to.as_os_str(), size.as_ref()]))).await??;
            super::kept(held, to).await?;
        }
        if self.when_it_broke(&site).await? != before {
            return Err(Error::conflict(format!("The server of {} went away while the disk was being written there, and part of it may be missing. Try again", site.words())));
        }
        self.mark_disk(to, true).await
    }

    /// Turns it on or off in a location. The disks that are there are written again by `write_disks_safely`.
    pub(in crate::manager) async fn keep_each_write(&self, site: &Arc<Site>, on: bool) -> Result<()> {
        if on == site.safely().is_some() {
            return Ok(());
        }
        {
            // Nobody else may write the list meanwhile.
            #[allow(clippy::readonly_write_lock)]
            let sites = self.storage.sites.write().unwrap();
            let before = std::mem::replace(&mut *site.safely.lock().unwrap(), on.then(now));
            if let Err(e) = self.save_locations(&sites) {
                *site.safely.lock().unwrap() = before;
                return Err(e.into());
            }
        }
        if !on {
            for (.., file) in self.disks_in(site) {
                if self.how_kept(&file).await.is_ok_and(|k| k != Kept::Linked) {
                    self.mark_disk(&file, false).await?;
                }
            }
        }
        Ok(())
    }

    fn disks_in(&self, site: &Site) -> Vec<(Vm, usize, PathBuf)> {
        let mut out = vec![];
        for vm in self.entries().iter().map(|e| e.vm()) {
            for (n, d) in vm.every_disk() {
                if d.place.as_ref().map(|p| p.location.as_str()) == site.name() && let Ok(f) = self.file_of(vm.id, n, d) {
                    out.push((vm.clone(), n, f));
                }
            }
        }
        out
    }

    /// Those that can still lose something, each with why. Nothing if it is not asked of that location.
    pub(super) async fn left_unsafe(&self, site: &Site) -> Vec<Value> {
        let mut out = vec![];
        if site.safely().is_none() {
            return out;
        }
        for (vm, n, file) in self.disks_in(site) {
            let attached = vm.position(n).is_ok();
            let why = match self.how_kept(&file).await {
                Ok(Kept::No) if !attached => Some("it is not attached. Attach it first".into()),
                Ok(k) => k.why().map(String::from),
                Err(e) => Some(format!("it could not be looked at: {}", e.message)),
            };
            if let Some(why) = why {
                out.push(json!({ "machine": vm.id, "name": vm.settings.name, "disk": n, "why": why }));
            }
        }
        out
    }

    /// Writes again, one by one, the disks that do not keep each write yet, where it was asked: all those of a location, or of a machine.
    /// Those that cannot be are said by the location itself.
    pub async fn write_disks_safely(self: &Arc<Self>, location: Option<&str>, id: Option<u32>) -> Result<()> {
        let mut failed = vec![];
        for site in self.storage.sites().into_iter().filter(|s| s.safely().is_some() && location.is_none_or(|l| s.name() == Some(l))) {
            for (vm, n, file) in self.disks_in(&site) {
                if id.is_some_and(|i| i != vm.id) || vm.position(n).is_err() || self.how_kept(&file).await? != Kept::No {
                    continue;
                }
                if let Err(e) = self.move_disk(vm.id, n, site.name().map(Into::into)).await {
                    failed.push(format!("disk {n} of {}: {}", vm.settings.name, e.message));
                    if e.message.contains("cancelled") {
                        break;
                    }
                }
            }
        }
        if failed.is_empty() {
            return Ok(());
        }
        Err(Error::conflict(format!("Some disks can still lose what was saved just before a power cut of their server, as before. {}", failed.join(". "))))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::tests::{Drives, message};
    use super::*;

    impl Drives {
        fn kept(&self, id: u32, n: usize) -> Kept {
            look(&self.lab.0.disk_file(&self.lab.0.entry(id).unwrap().vm(), n).unwrap()).unwrap()
        }

        async fn left(&self) -> Vec<Value> {
            self.lab.0.left_unsafe(&self.lab.0.storage.site(Some("a")).unwrap()).await
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_disks_that_are_there_are_written_again_and_those_that_cannot_are_said() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        let site = m.storage.site(Some("a")).unwrap();
        m.move_disk(100, 0, Some("a".into())).await.unwrap();
        let other = d.machine("other", &[Some("a")]).await;
        m.snapshot_create(other, "one").await.unwrap();
        m.start(100).await.unwrap();
        d.lab.guest(0, "write -P 7 300M 1M").await;
        assert!(d.left().await.is_empty(), "nobody asked for it");
        m.keep_each_write(&site, true).await.unwrap();
        assert_eq!(d.left().await.len(), 2);

        // Running and stopped, and what is in them stays.
        m.write_disks_safely(Some("a"), None).await.unwrap();
        assert_eq!((d.kept(100, 0), d.kept(other, 0)), (Kept::Each, Kept::Snapshots));
        let left = d.left().await;
        assert!(left.len() == 1 && left[0]["machine"] == other && left[0]["why"].as_str().unwrap().contains("snapshots"), "{left:?}");
        let file = m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap();
        assert!(allocated(&file).unwrap() >= 1 << 30, "it has all its blocks");
        // Nor does its system give them back.
        d.lab.guest(0, "discard 0 512M").await;
        d.lab.guest(0, "write -P 8 600M 1M").await;
        m.stop(100).await.unwrap();
        assert!(allocated(&file).unwrap() >= 1 << 30, "it still has them");
        m.start(100).await.unwrap();
        d.lab.guest(0, "read -P 7 300M 1M").await;
        d.lab.guest(0, "read -P 8 600M 1M").await;
        d.lab.guest(0, "discard 0 512M").await;
        // Growing while it runs leaves a part without blocks. Stopped, it does not.
        m.resize_disk(100, 0, 2).await.unwrap();
        assert_eq!(d.kept(100, 0), Kept::No);
        m.stop(100).await.unwrap();
        m.write_disks_safely(None, Some(100)).await.unwrap();
        m.resize_disk(100, 0, 3).await.unwrap();
        let file = m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap();
        assert!(d.kept(100, 0) == Kept::Each && allocated(&file).unwrap() >= 3 << 30);

        m.snapshot_delete(other, "one").await.unwrap();
        m.write_disks_safely(Some("a"), None).await.unwrap();
        assert!(d.left().await.is_empty());
        // Once more there is nothing to do, and it is refused as always.
        assert!(message(m.move_disk(other, 0, Some("a".into()))).await.contains("already there"));
        assert_eq!(d.count("a").await, 2, "nothing is left of those from before");

        m.keep_each_write(&site, false).await.unwrap();
        assert_eq!((d.kept(100, 0), d.kept(other, 0)), (Kept::No, Kept::No));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_goes_there_is_written_whole_and_one_that_leaves_is_not() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        m.keep_each_write(&m.storage.site(Some("a")).unwrap(), true).await.unwrap();
        m.move_disk(100, 0, Some("a".into())).await.unwrap();
        assert_eq!(d.kept(100, 0), Kept::Each);
        m.start(100).await.unwrap();
        m.move_disk(100, 0, Some("b".into())).await.unwrap();
        assert_eq!(d.kept(100, 0), Kept::No);
        m.move_disk(100, 0, Some("a".into())).await.unwrap();
        assert_eq!(d.kept(100, 0), Kept::Each);
        m.stop(100).await.unwrap();
        // It is remembered.
        assert!(std::fs::read_to_string(m.data.join("locations.json")).unwrap().contains("safely"));
    }
}
