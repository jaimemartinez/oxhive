//! Who this node is for the servers of NFS 4. Its locks are of that name, and they only have what the kernel tells them: the host
//! name, and another text if somebody wrote it. Two nodes that say the same are one for the server, and each takes away the locks of
//! the other: both can open the disk of a running machine, and the first one can no longer write.

use crate::manager::storage::mount_of;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "/sys/fs/nfs/net/nfs_client/identifier";

/// Two nodes with the same one must not use the same drive. If they differ, that is only certain for what was mounted after it was
/// written.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub host: String,
    /// Besides the host name.
    pub own: Option<String>,
}

/// Whether it is in a drive of NFS 4, whoever mounted it. The drive is not asked, so links in the path are not followed.
pub fn is_on_nfs(path: &Path) -> bool {
    std::fs::read_to_string("/proc/self/mountinfo").is_ok_and(|m| mount_of(&m, path).is_some_and(|(kind, _)| kind == "nfs4"))
}

/// While one of these exists in the folder of the disks of this node, somebody is giving one back.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
const SECOND: &str = ".known";
const EMPTY: &str = ".empty";

/// Makes the server know who has a disk open. A server of Linux lets the node that wrote a file go on alone with it, and then the
/// locks of QEMU are only known to this node: if it is cut off for a while, the server forgets them as soon as anybody asks for the
/// size of the file, and the machine cannot write any more. The node gives that right back when it replaces a file by another, so
/// a second name of the disk is replaced; its own name is never touched. QEMU opens without asking for the right again.
pub fn give_back(disk: &Path) -> std::io::Result<()> {
    let (Some(folder), Some(name)) = (disk.parent(), disk.file_name().and_then(|n| n.to_str())) else { return Ok(()) };
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // Nobody takes them for a disk: those end in .qcow2 and do not start with a dot.
    let (second, empty) = (folder.join(format!(".{name}{SECOND}")), folder.join(format!(".{name}{EMPTY}")));
    let clean = || [&second, &empty].into_iter().try_for_each(|f| std::fs::remove_file(f).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }));
    clean()?;
    let done = std::fs::hard_link(disk, &second).and_then(|_| std::fs::File::create_new(&empty)).and_then(|_| std::fs::rename(&empty, &second));
    clean().and(done)
}

/// What a node that was switched off half way left in its folder: a second name would keep the space of a deleted disk.
pub fn clean(folder: &Path) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = f.file_name();
        if name.to_str().is_some_and(|n| n.starts_with('.') && (n.ends_with(SECOND) || n.ends_with(EMPTY))) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Reads a file that another node may replace. Read as any other, the server would let this node keep it for a while, and the node
/// that replaces it would make the server forget all the locks of this one if it is cut off at that moment.
pub fn read(file: &Path) -> std::io::Result<Vec<u8>> {
    let mut all = vec![];
    std::io::Read::read_to_end(&mut open_to_read(file)?, &mut all)?;
    Ok(all)
}

pub fn open_to_read(file: &Path) -> std::io::Result<std::fs::File> {
    without_keeping(file, std::fs::File::options().read(true))
}

/// Opens the disk of a machine that another node may start later, and that would then have to wait for this one to give it back.
pub fn open_to_write(file: &Path) -> std::io::Result<std::fs::File> {
    without_keeping(file, std::fs::File::options().read(true).write(true))
}

/// The kernel does not ask for the right to keep a file that is opened past its cache.
fn without_keeping(file: &Path, how: &mut std::fs::OpenOptions) -> std::io::Result<std::fs::File> {
    #[cfg(target_os = "linux")]
    if is_on_nfs(file) {
        std::os::unix::fs::OpenOptionsExt::custom_flags(how, rustix::fs::OFlags::DIRECT.bits() as i32);
    }
    how.open(file)
}

/// Nothing if this node has not used NFS.
pub fn identity() -> Option<Identity> {
    let own = std::fs::read_to_string(FILE).ok()?;
    Some(understood(&sysinfo::System::host_name()?, &own))
}

fn understood(host: &str, own: &str) -> Identity {
    Identity { host: host.trim().into(), own: Some(own.trim()).filter(|t| !t.is_empty() && *t != "(null)").map(String::from) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn giving_a_disk_back_leaves_it_as_it_was() {
        let dir = std::env::temp_dir().join(format!("oxhive-back-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let disk = dir.join("one.qcow2");
        std::fs::write(&disk, "its data").unwrap();
        // What a node that was switched off half way may leave.
        std::fs::hard_link(&disk, dir.join(".one.qcow2.known")).unwrap();
        std::fs::write(dir.join(".one.qcow2.empty"), "").unwrap();
        #[cfg(unix)]
        let who = || std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&disk).unwrap());
        #[cfg(unix)]
        let before = who();
        for _ in 0..2 {
            give_back(&disk).unwrap();
            assert_eq!(std::fs::read_to_string(&disk).unwrap(), "its data");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
            #[cfg(unix)]
            assert_eq!((who(), std::os::unix::fs::MetadataExt::nlink(&std::fs::metadata(&disk).unwrap())), (before, 1));
        }
        // The disk was deleted or moved before the node came back.
        std::fs::hard_link(&disk, dir.join(".gone.qcow2.known")).unwrap();
        std::fs::write(dir.join(".gone.qcow2.empty"), "").unwrap();
        clean(&dir);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(&disk).unwrap(), "its data");
        assert!(give_back(&dir.join("missing.qcow2")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn knows_when_two_nodes_are_the_same_one() {
        assert_eq!(understood("debian\n", "(null)\n"), understood("debian", ""));
        assert_eq!(understood("debian", "(null)\n").own, None);
        assert_ne!(understood("debian", "one\n"), understood("debian", "two\n"));
        assert_ne!(understood("debian", "one"), understood("debian", "(null)"));
        assert_ne!(understood("a", "(null)"), understood("b", "(null)"));
        assert!(!is_on_nfs(&std::env::temp_dir()));
    }
}
