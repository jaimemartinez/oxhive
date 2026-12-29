//! The only part that mounts. It runs in a process of its own for each time, because a server that does
//! not answer can hold up whoever asks, and that one can be ended without the rest noticing.
//!
//! The kernel is told each setting apart, with its new calls, so nothing in a name or a password can
//! become another setting, and no other program or its command line has the password.

use crate::block;
use crate::proto::{Fault, Found, Result, Secret, What, Why};
use crate::wires::Wires;
use rustix::fd::{AsFd, BorrowedFd, OwnedFd};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::mount::{FsMountFlags, FsOpenFlags, MountAttrFlags, MoveMountFlags, OpenTreeFlags, UnmountFlags, fsconfig_create, fsconfig_set_flag, fsconfig_set_string, fsmount, fsopen, move_mount, open_tree, unmount};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(5);

/// It comes by the standard input, never as an argument.
#[derive(Serialize, Deserialize)]
#[serde(tag = "job", rename_all = "lowercase")]
pub enum Job {
    Mount { what: What, password: Option<Secret>, folder: PathBuf, uid: u32, gid: u32, node: String, erase: Option<String>, take: bool },
    Unmount {
        what: Option<What>,
        folder: PathBuf,
        force: bool,
        /// Those that it had when it began. If none is left at the end, what was written last may not be there: `Why::Unsure`.
        #[serde(default)]
        wires: Option<Wires>,
    },
    /// Removes the empty folder. Not in the service: if the drive is still there in the view of the files of another service,
    /// the kernel unmounts it in this call, and that waits for the server.
    Remove { folder: PathBuf },
    Examine { what: What, password: Option<Secret> },
}

/// The whole life of that process.
pub fn work() -> anyhow::Result<()> {
    let mut text = vec![];
    std::io::stdin().take(64 << 10).read_to_end(&mut text)?;
    let job: Job = serde_json::from_slice(&text)?;
    // Only one of them ever needs it, and gives it up once it has.
    if !matches!(job, Job::Unmount { force: false, .. }) {
        give_up_users()?;
    }
    let done: Result<Option<Found>> = match job {
        Job::Mount { what, password, folder, uid, gid, node: _, erase, take } if what.is_blocks() => mount_blocks(&what, password.as_ref(), &folder, (uid, gid), erase, take).map(|()| None),
        Job::Mount { what, password, folder, uid, gid, node, .. } => mount(&what, password.as_ref(), &folder, uid, gid, &node).map(|()| None),
        Job::Unmount { what, folder, force, wires } => match what.filter(What::is_blocks) {
            Some(w) => leave_blocks(&w, &folder, force, wires.as_ref()),
            None => leave(&folder, force, wires.as_ref()),
        }
        .map(|()| None),
        Job::Remove { folder } => std::fs::remove_dir(&folder).map(|()| None).map_err(|e| failed(format!("{} could not be removed: {e}", folder.display()))),
        Job::Examine { what, password } => examine(&what, password.as_ref()).map(Some),
    };
    std::io::stdout().write_all(&serde_json::to_vec(&done)?)?;
    Ok(())
}

fn failed(m: impl Into<String>) -> Fault {
    Fault::new(Why::Failed, m)
}

/// An address of the server that answers, and ours when talking to it.
fn reach(what: &What) -> Result<(SocketAddr, SocketAddr)> {
    let (server, port) = what.server();
    let found: Vec<SocketAddr> = (server, port).to_socket_addrs().map_err(|_| Fault::new(Why::Absent, format!("the name {server} does not exist, or cannot be looked up from this node")))?.collect();
    let mut why = String::from("it has no address");
    for a in found {
        match TcpStream::connect_timeout(&a, CONNECT).and_then(|s| s.local_addr()) {
            Ok(ours) => return Ok((a, ours)),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => why = format!("it refuses the connection on port {port}: its service may be off"),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => why = format!("nobody answers on port {port}"),
            Err(e) => why = e.to_string(),
        }
    }
    Err(Fault::new(Why::Absent, format!("{server} cannot be reached: {why}")))
}

fn examine(what: &What, password: Option<&Secret>) -> Result<Found> {
    what.check()?;
    let there = block::device(what);
    let dev = match &there {
        Some(d) => d.clone(),
        None => block::attach(what, password, reach(what)?.0)?,
    };
    let found = block::examine(&dev);
    if there.is_none() {
        block::detach(what)?;
    }
    found
}

fn mount_blocks(what: &What, password: Option<&Secret>, folder: &Path, owner: (u32, u32), erase: Option<String>, take: bool) -> Result<()> {
    what.check()?;
    let dev = block::attach(what, password, reach(what)?.0)?;
    let done = || {
        if let Some(seal) = &erase {
            block::format(&dev, seal)?;
        }
        let wait = block::may_mount(&dev, take)?;
        if wait > 0 {
            // Whoever began this process waits for as long. The answer comes after this line.
            println!("{wait}");
        }
        let e = |e: Errno, said: String| match e {
            Errno::BUSY => Fault::new(Why::Refused, "another node has it mounted now"),
            e if said.is_empty() => failed(format!("its file system could not be mounted: {e}")),
            e => failed(format!("its file system could not be mounted: {e} ({said})")),
        };
        let fs = fsopen("ext4", FsOpenFlags::FSOPEN_CLOEXEC).map_err(|x| e(x, String::new()))?;
        // With an error it stops writing, instead of going on over what is damaged.
        fsconfig_set_string(fs.as_fd(), "source", &*dev.to_string_lossy()).and_then(|()| fsconfig_set_string(fs.as_fd(), "errors", "remount-ro"))
            // One that was prepared before may have places that the kernel would finish now by itself, and that holds the drive.
            .and_then(|()| fsconfig_set_flag(fs.as_fd(), "noinit_itable")).and_then(|()| fsconfig_create(fs.as_fd())).map_err(|x| e(x, messages(fs.as_fd())))?;
        let m = fsmount(fs.as_fd(), FsMountFlags::FSMOUNT_CLOEXEC, MountAttrFlags::MOUNT_ATTR_NOSUID | MountAttrFlags::MOUNT_ATTR_NODEV | MountAttrFlags::MOUNT_ATTR_NOEXEC).map_err(|x| e(x, String::new()))?;
        // It belongs to the VM manager, as the folder of a server would.
let (uid, gid) = (rustix::fs::Uid::from_raw(owner.0), rustix::fs::Gid::from_raw(owner.1));
        rustix::fs::chownat(m.as_fd(), "", Some(uid), Some(gid), rustix::fs::AtFlags::EMPTY_PATH).map_err(|x| e(x, String::new()))?;
        move_mount(m.as_fd(), "", rustix::fs::CWD, folder, MoveMountFlags::MOVE_MOUNT_F_EMPTY_PATH).map_err(|x| e(x, String::new()))
    };
    // It may have been there from before, with somebody else using it.
    done().inspect_err(|_| drop(block::released(what, Duration::from_secs(1)).and_then(|()| block::detach(what))))
}

/// The servers of NFS 4 know a node by its host name. Two with the same one would be a single node for them, and each
/// would take away the locks of the other. The kernel lets it be told apart, before its first drive.
fn identify(node: &str) {
    const FILE: &str = "/sys/fs/nfs/net/nfs_client/identifier";
    // One that the administrator wrote is respected.
    if std::fs::read_to_string(FILE).is_ok_and(|now| ["", "(null)"].contains(&now.trim()))
        && let Err(e) = std::fs::write(FILE, node)
    {
        eprintln!("Warning: this node could not be told apart from another one with the same name: {e}");
    }
}

fn mount(what: &What, password: Option<&Secret>, folder: &Path, uid: u32, gid: u32, node: &str) -> Result<()> {
    what.check()?;
    let (theirs, ours) = reach(what)?;
    let (kind, versions): (_, &[&str]) = match what {
        What::Nfs { .. } => ("nfs4", &["4.2", "4.1", "4.0"]),
        What::Smb { .. } => ("cifs", &["3.1.1", "3.0"]),
        _ => return Err(failed("it is a drive of blocks")),
    };
    let mut last = Errno::INVAL;
    let mut said = String::new();
    for version in versions {
        let fs = fsopen(kind, FsOpenFlags::FSOPEN_CLOEXEC).map_err(|e| failed(match e {
            Errno::NODEV => format!("the kernel of this node does not have {}", if kind == "cifs" { "SMB (cifs)" } else { "NFS 4" }),
            e => format!("the kernel of this node does not let it be mounted: {e}"),
        }))?;
        // Not before: what it writes to comes with the module.
        if kind == "nfs4" {
            identify(node);
        }
        match settle(fs.as_fd(), what, password, version, theirs, ours, uid, gid).and_then(|()| fsconfig_create(fs.as_fd())) {
            Ok(()) => {
                let attributes = MountAttrFlags::MOUNT_ATTR_NOSUID | MountAttrFlags::MOUNT_ATTR_NODEV | MountAttrFlags::MOUNT_ATTR_NOEXEC;
                let m = fsmount(fs.as_fd(), FsMountFlags::FSMOUNT_CLOEXEC, attributes).map_err(|e| failed(format!("it could not be mounted: {e}")))?;
                return move_mount(m.as_fd(), "", rustix::fs::CWD, folder, MoveMountFlags::MOVE_MOUNT_F_EMPTY_PATH).map_err(|e| failed(format!("it could not be mounted in {}: {e}", folder.display())));
            }
            Err(e) => {
                last = e;
                said = messages(fs.as_fd());
                // Another version may be what it speaks.
                if ![Errno::PROTONOSUPPORT, Errno::OPNOTSUPP, Errno::INVAL, Errno::PROTO].contains(&e) {
                    break;
                }
            }
        }
    }
    Err(in_words(what, last, &said))
}

#[allow(clippy::too_many_arguments)]
fn settle(fs: BorrowedFd, what: &What, password: Option<&Secret>, version: &str, theirs: SocketAddr, ours: SocketAddr, uid: u32, gid: u32) -> rustix::io::Result<()> {
    let set = |k: &str, v: &str| fsconfig_set_string(fs, k, v);
    set("source", &what.source())?;
    set("vers", version)?;
    // With `soft` a pause in the network would become an error in the disk of a machine.
    fsconfig_set_flag(fs, "hard")?;
    match what {
        What::Nfs { .. } => {
            set("addr", &theirs.ip().to_string())?;
            set("clientaddr", &ours.ip().to_string())?;
            set("proto", if theirs.is_ipv6() { "tcp6" } else { "tcp" })
        }
        What::Smb { user, domain, .. } => {
            set("ip", &theirs.ip().to_string())?;
            set("username", user)?;
            if !domain.is_empty() {
                set("domain", domain)?;
            }
            if let Some(p) = password {
                set("password", &p.0)?;
            }
            // The server knows only its own user. Here everything there is of the VM manager.
            for (k, v) in [("uid", uid), ("gid", gid)] {
                set(k, &v.to_string())?;
            }
            for k in ["forceuid", "forcegid"] {
                fsconfig_set_flag(fs, k)?;
            }
            set("file_mode", "0600")?;
            set("dir_mode", "0700")
        }
        _ => Err(Errno::INVAL),
    }
}

/// What the kernel says of its own error, if it says anything.
fn messages(fs: BorrowedFd) -> String {
    let mut out: Vec<String> = vec![];
    let mut buf = [0u8; 1024];
    while let Ok(n) = rustix::io::read(fs, &mut buf) {
        let line = String::from_utf8_lossy(&buf[..n]).trim().trim_start_matches(['e', 'w', 'i']).trim().to_string();
        if n == 0 || out.len() > 8 {
            break;
        }
        out.push(line);
    }
    out.join("; ")
}

fn in_words(what: &What, e: Errno, said: &str) -> Fault {
    let (server, _) = what.server();
    let smb = matches!(what, What::Smb { .. });
    let text = match e {
        Errno::NXIO | Errno::NODEV | Errno::NOENT if smb => format!("{server} does not have a shared folder with that name"),
        Errno::NOENT => format!("{server} does not share {}", match what { What::Nfs { path, .. } => path, _ => "that" }),
        Errno::ACCESS | Errno::PERM if smb => format!("{server} does not accept that user and password, or does not let them use that folder"),
        Errno::ACCESS | Errno::PERM => format!("{server} does not let this node use that folder: add the address of this node to those allowed there"),
        Errno::KEYREJECTED | Errno::NOKEY | Errno::KEYEXPIRED => format!("{server} does not accept that user and password"),
        Errno::PROTONOSUPPORT | Errno::OPNOTSUPP | Errno::PROTO if smb => format!("{server} does not speak SMB 3, and older versions are not safe"),
        Errno::PROTONOSUPPORT | Errno::OPNOTSUPP | Errno::PROTO => format!("{server} does not speak NFS 4. With NFS 3 two computers could write to the same disk without noticing"),
        Errno::HOSTDOWN | Errno::TIMEDOUT | Errno::CONNREFUSED | Errno::HOSTUNREACH | Errno::NETUNREACH | Errno::CONNRESET => return Fault::new(Why::Absent, format!("{server} stopped answering: {e}")),
        e if said.is_empty() => format!("{server} could not be connected: {e}"),
        e => format!("{server} could not be connected: {e} ({said})"),
    };
    failed(text)
}

fn leave_blocks(what: &What, folder: &Path, force: bool, wires: Option<&Wires>) -> Result<()> {
    if force {
        block::give_up(what, matches!(what, What::Nvme { .. }) && reach(what).is_ok())?;
        leave(folder, true, None)?;
        // While its server does not answer the session cannot be closed. It has no drives, and ends with the node.
        let _ = block::detach(what);
        return Ok(());
    }
    let left = leave(folder, false, wires);
    if left.as_ref().is_err_and(|e| e.why != Why::Unsure) {
        return left;
    }
    block::released(what, Duration::from_secs(3))?;
    block::detach(what)?;
    left
}

fn leave(folder: &Path, force: bool, wires: Option<&Wires>) -> Result<()> {
    if !force {
        return leave_whole(folder, wires);
    }
    match unmount(folder, UnmountFlags::FORCE | UnmountFlags::DETACH | UnmountFlags::NOFOLLOW) {
        // It was not mounted.
        Ok(()) | Err(Errno::INVAL | Errno::NOENT) => Ok(()),
        Err(e) => Err(failed(format!("it could not be disconnected: {e}"))),
    }
}

/// The service does not use the permission to be another user. It only has it to hand it over: what it starts cannot have more than it.
pub fn lower() -> std::io::Result<()> {
    without_users(false)
}

/// Nothing gives it back to this process. Nor to the programs that it runs, since its unit has NoNewPrivileges.
fn give_up_users() -> std::io::Result<()> {
    without_users(true)
}

fn without_users(for_ever: bool) -> std::io::Result<()> {
    use rustix::thread::{CapabilitySet, capabilities, set_capabilities};
    let mut now = capabilities(None)?;
    now.effective -= CapabilitySet::SETUID;
    now.inheritable -= CapabilitySet::SETUID;
    if for_ever {
        now.permitted -= CapabilitySet::SETUID;
    }
    Ok(set_capabilities(None, now)?)
}

/// Does something as the user whose folder it is, and is root again.
fn as_owner<T>(folder: &OwnedFd, f: impl FnOnce() -> rustix::io::Result<T>) -> rustix::io::Result<T> {
    use rustix::{process::Uid, thread::set_thread_res_uid};
    let owner = Uid::from_raw(rustix::fs::fstat(folder)?.st_uid);
    set_thread_res_uid(None, owner, None)?;
    let r = f();
    set_thread_res_uid(None, Uid::ROOT, None)?;
    r
}

/// Everything is written first, and it leaves its folder only if nobody touched it since. The other way round, as the kernel does
/// it, what was written last would wait for the server when the drive is no longer in its folder.
fn leave_whole(folder: &Path, wires: Option<&Wires>) -> Result<()> {
    // Asked of the list of the kernel and not of the server.
    if !crate::serve::is_mounted(folder) {
        return Ok(());
    }
    let wrong = |e: Errno| failed(format!("not everything could be written: {e}"));
    // Another way in, that is in no folder: to use the one of the folder would count as touching it.
    let aside = open_tree(rustix::fs::CWD, folder, OpenTreeFlags::OPEN_TREE_CLONE | OpenTreeFlags::OPEN_TREE_CLOEXEC | OpenTreeFlags::AT_SYMLINK_NOFOLLOW).map_err(wrong)?;
    let open = || rustix::fs::openat(&aside, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty());
    let all = match open() {
        // Its folder is only for the VM manager, and the root of this service may not pass over that. Nor may any root, for many servers.
        Err(Errno::ACCESS) => as_owner(&aside, open),
        r => r,
    };
    give_up_users().map_err(|e| failed(e.to_string()))?;
    let all = all.map_err(wrong)?;
    // The first call only marks it, and says so with this error. Whoever opens something takes the mark away.
    let mut left = unmount(folder, UnmountFlags::EXPIRE | UnmountFlags::NOFOLLOW);
    for _ in 0..10 {
        if left != Err(Errno::AGAIN) {
            break;
        }
        rustix::fs::syncfs(&all).map_err(wrong)?;
        left = unmount(folder, UnmountFlags::EXPIRE | UnmountFlags::NOFOLLOW);
    }
    match left {
        Ok(()) | Err(Errno::INVAL | Errno::NOENT) => {}
        Err(Errno::BUSY | Errno::AGAIN) => return Err(Fault::new(Why::Busy, "something has files open there: stop the machines that use it")),
        Err(e) => return Err(failed(format!("it could not be disconnected: {e}"))),
    }
    // What came by the view of the files of another service, which has no mark.
    rustix::fs::syncfs(&all).map_err(wrong)?;
    // While `aside` is open the connection stays.
    if wires.is_some_and(Wires::cut) { Err(Fault::new(Why::Unsure, "its server went away and came back")) } else { Ok(()) }
}
