//! Between the helper, which is root, and `virtiofsd`: this same program, started again, takes away
//! everything but the folder and then becomes it, with the same process number. It is a program of
//! its own because between `fork` and `exec` hardly anything is allowed in a process with threads.

use anyhow::{Context, Result, ensure};
use landlock::{ABI, Access, AccessFs, BitFlags, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, Scope};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, ResolveFlags, StatxFlags};
use rustix::io::FdFlags;
use rustix::mount::{MountFlags, MountPropagationFlags, UnmountFlags};
use rustix::process::{Resource, Rlimit};
use rustix::thread::UnshareFlags;
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs::File;
use std::io::{Error, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Serialize, Deserialize)]
pub struct Order {
    pub program: PathBuf,
    pub path: PathBuf,
    pub write: bool,
    /// An empty folder where the new root is put together.
    pub stage: PathBuf,
    pub user: String,
    pub uid: u32,
    pub gid: u32,
}

/// Where the socket is handed over.
pub const DOOR: i32 = 3;
/// The only name that the folder has for it.
pub const HERE: &str = "/folder";
const NEWEST: ABI = ABI::V10;
/// It keeps open each file that the guest knows about.
const MAX_FILES: u64 = 1 << 20;

/// Does not return. The order comes through its input, and through there goes back why it failed: if
/// it closes without a word, it has become `virtiofsd`.
pub fn run() -> ! {
    if let Err(e) = start() {
        eprintln!("This is used by oxhive-folders for itself: {e:#}");
    }
    std::process::exit(1)
}

fn start() -> Result<()> {
    let mut helper = File::from(rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), 10)?);
    let mut text = vec![];
    helper.read_to_end(&mut text)?;
    let order: Order = serde_json::from_slice(&text)?;
    rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
    let Err(e) = become_it(&order);
    Ok(helper.write_all(format!("{e:#}").as_bytes())?)
}

fn become_it(o: &Order) -> Result<std::convert::Infallible> {
    // Nothing of ours or of the service goes on open, except the door.
    // SAFETY: only sets a flag of our own descriptors.
    ensure!(unsafe { libc::syscall(libc::SYS_close_range, 3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) } == 0, "close_range: {}", Error::last_os_error());
    // SAFETY: nobody else in this process has threads or uses these names.
    unsafe { rustix::thread::unshare_unsafe(UnshareFlags::NEWNS | UnshareFlags::NEWNET | UnshareFlags::NEWIPC | UnshareFlags::NEWUTS) }.context("cannot be set apart")?;
    rustix::mount::mount_change("/", MountPropagationFlags::PRIVATE | MountPropagationFlags::REC).context("mounts of its own")?;
    // Its list stays outside the new root.
    let groups = groups_of(&o.user, &std::fs::read_to_string("/etc/group").context("cannot read /etc/group")?);
    new_root(o)?;
    rustix::process::umask(Mode::empty());
    let set = |what, n: u64| {
        let most = rustix::process::getrlimit(what).maximum.map_or(n, |m| m.min(n));
        rustix::process::setrlimit(what, Rlimit { current: Some(most), maximum: Some(most) })
    };
    // One byte also stops the dumps that are piped to a program.
    set(Resource::Core, 1)?;
    set(Resource::Nofile, MAX_FILES)?;
    set(Resource::Msgqueue, 0)?;
    become_user(o, &groups)?;
    // With the permissions that it is going to have, so that it is said now and not to the guest.
    let who = &o.user;
    std::fs::read_dir(HERE).with_context(|| format!("the user {who} cannot open {}: give it permission", o.path.display()))?;
    if o.write {
        rustix::fs::accessat(CWD, HERE, rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK, AtFlags::EACCESS)
            .with_context(|| format!("the user {who} cannot write to {}: give it permission, or share it only to be read", o.path.display()))?;
    }
    rustix::thread::set_no_new_privs(true)?;
    restrict(o.write).context("Landlock")?;
    // SAFETY: the helper always hands it over there.
    let door = unsafe { std::os::fd::BorrowedFd::borrow_raw(DOOR) };
    rustix::io::fcntl_setfd(door, FdFlags::empty()).context("without a socket")?;
    let mut cmd = Command::new(&o.program);
    cmd.env_clear().env("PATH", "/usr/bin:/bin").args([
        &format!("--fd={DOOR}"), &format!("--shared-dir={HERE}"),
        // Everything that its own sandbox does is done already, and it cannot do it without root.
        "--sandbox=none", "--seccomp=kill", "--inode-file-handles=never", "--rlimit-nofile=0", "--cache=auto", "--log-level=error",
    ]);
    Err(cmd.exec()).with_context(|| format!("could not run {}", o.program.display()))
}

/// A root with the libraries of the system, the folder, and its own processes.
fn new_root(o: &Order) -> Result<()> {
    let folder = open_folder(&o.path)?;
    let none = c"";
    let quiet = MountFlags::NOSUID | MountFlags::NODEV;
    let text = |s: &str| CString::new(s).unwrap_or_default();
    rustix::mount::mount("oxhive", &o.stage, "tmpfs", quiet | MountFlags::NOEXEC, Some(text("size=64k,mode=755").as_c_str())).context("a root of its own")?;
    let put = |from: &Path, to: &Path, flags: MountFlags| -> Result<()> {
        rustix::mount::mount_bind(from, to).with_context(|| format!("cannot put {} in its root", from.display()))?;
        // What was mounted inside stays out: only then does this hold for everything that is seen.
        rustix::mount::mount_remount(to, MountFlags::BIND | quiet | flags, none).with_context(|| format!("cannot close {} in its root", from.display()))
    };
    for name in ["usr", "lib", "lib64", "lib32", "bin"] {
        let (from, to) = (Path::new("/").join(name), o.stage.join(name));
        match std::fs::symlink_metadata(&from) {
            Err(_) => {}
            Ok(m) if m.is_symlink() => std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?,
            Ok(_) => {
                std::fs::create_dir(&to)?;
                put(&from, &to, MountFlags::RDONLY)?;
            }
        }
    }
    let cache = Path::new("/etc/ld.so.cache");
    if cache.exists() {
        std::fs::create_dir(o.stage.join("etc"))?;
        let to = o.stage.join("etc/ld.so.cache");
        File::create(&to)?;
        put(cache, &to, MountFlags::RDONLY | MountFlags::NOEXEC)?;
    }
    let here = o.stage.join(&HERE[1..]);
    std::fs::create_dir(&here)?;
    // Through what is open: its name could lead somewhere else by now.
    put(Path::new(&format!("/proc/self/fd/{}", folder.as_raw_fd())), &here, MountFlags::NOEXEC | if o.write { MountFlags::empty() } else { MountFlags::RDONLY })?;
    let (a, b) = (which(&folder, Path::new(""))?, which(CWD, &here)?);
    ensure!(a == b, "{} has been replaced", o.path.display());
    drop(folder);
    // virtiofsd looks for itself in /proc, and does not start without one number of the kernel, whatever its
    // limit is. A /proc with that number would have everything else of the node too: it gets the number, written.
    let all = o.stage.join("processes");
    std::fs::create_dir(&all)?;
    rustix::mount::mount("proc", &all, "proc", quiet | MountFlags::NOEXEC, Some(text("subset=pid,hidepid=invisible").as_c_str())).context("its own /proc, which needs Linux 5.8")?;
    let proc = o.stage.join("proc");
    std::fs::create_dir_all(proc.join("sys/fs"))?;
    std::fs::write(proc.join("sys/fs/nr_open"), std::fs::read("/proc/sys/fs/nr_open")?)?;
    for name in ["self".to_string(), std::process::id().to_string()] {
        std::os::unix::fs::symlink(format!("/processes/{name}"), proc.join(name))?;
    }
    std::env::set_current_dir(&o.stage)?;
    rustix::process::pivot_root(".", ".").context("cannot change its root")?;
    rustix::mount::unmount(".", UnmountFlags::DETACH)?;
    std::env::set_current_dir("/")?;
    Ok(rustix::mount::mount_remount("/", MountFlags::BIND | MountFlags::RDONLY | quiet | MountFlags::NOEXEC, none)?)
}

/// Without following a link anywhere in its path: whoever can write in a folder above cannot make it
/// lead to another one.
fn open_folder(path: &Path) -> Result<OwnedFd> {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let how = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    rustix::fs::openat2(CWD, path, flags, Mode::empty(), how).map_err(|e| match e {
        rustix::io::Errno::LOOP => anyhow::anyhow!("there is a link in the path {}: write where it leads", path.display()),
        rustix::io::Errno::NOENT => anyhow::anyhow!("there is no folder {}", path.display()),
        rustix::io::Errno::NOTDIR => anyhow::anyhow!("{} is not a folder", path.display()),
        // Never without it: another way of opening would follow the links.
        rustix::io::Errno::NOSYS => anyhow::anyhow!("cannot open {}: it needs openat2, of Linux 5.6, and this system does not have it or its unit forbids it (RestrictSUIDSGID)", path.display()),
        e => anyhow::anyhow!("cannot open {}: {e}", path.display()),
    })
}

/// The drive and the number of a folder. Only what this system knows: the server of a folder that comes by NFS takes root for
/// nobody, and may refuse it even this.
fn which(at: impl AsFd, path: &Path) -> Result<(u32, u32, u64)> {
    let s = rustix::fs::statx(at, path, AtFlags::EMPTY_PATH | AtFlags::STATX_DONT_SYNC, StatxFlags::INO).context("cannot see which folder it is")?;
    Ok((s.stx_dev_major, s.stx_dev_minor, s.stx_ino))
}

fn groups_of(user: &str, list: &str) -> Vec<u32> {
    let of = |l: &str| {
        let f: Vec<_> = l.split(':').collect();
        f.get(3)?.split(',').any(|u| u.trim() == user).then(|| f[2].parse().ok())?
    };
    list.lines().filter_map(of).collect()
}

/// With the groups that the administrator put it in, and without a way back.
fn become_user(o: &Order, groups: &[u32]) -> Result<()> {
    let ok = |r: i32, what: &str| { ensure!(r == 0, "{what}: {}", Error::last_os_error()); Ok(()) };
    ensure!(!groups.contains(&0), "the user {} is in the group of root", o.user);
    // SAFETY: plain calls with values of this function, in a process with a single thread.
    unsafe {
        ok(libc::setgroups(groups.len(), groups.as_ptr()), "groups")?;
        ok(libc::setresgid(o.gid, o.gid, o.gid), "group")?;
        ok(libc::setresuid(o.uid, o.uid, o.uid), "user")?;
    }
    // SAFETY: the same.
    ensure!(unsafe { libc::setuid(0) } != 0, "it goes on being root");
    Ok(())
}

/// A second wall behind the root of its own, where the kernel has it.
fn restrict(write: bool) -> Result<()> {
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let never = AccessFs::Execute | AccessFs::MakeChar | AccessFs::MakeBlock | AccessFs::IoctlDev;
    let inside: BitFlags<AccessFs> = if write { AccessFs::from_all(NEWEST) & !never } else { read };
    let mut set = Ruleset::default().handle_access(AccessFs::from_all(NEWEST))?.scope(Scope::from_all(NEWEST))?.create()?;
    for (path, to) in [("/usr", read | AccessFs::Execute), ("/lib", read | AccessFs::Execute), ("/lib64", read | AccessFs::Execute), ("/etc/ld.so.cache", AccessFs::ReadFile.into()), ("/proc", read), ("/processes", read), (HERE, inside)] {
        if let Ok(fd) = PathFd::new(path) {
            set = set.add_rule(PathBeneath::new(fd.as_fd(), to))?;
        }
    }
    set.restrict_self()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_its_groups() {
        let list = "root:x:0:\nmedia:x:1001:ana,oxhive-folders\nother:x:1002:oxhive-folders-2\nbroken\nlast:x:1003:oxhive-folders\n";
        assert_eq!(groups_of("oxhive-folders", list), [1001, 1003]);
        assert!(groups_of("nobody", list).is_empty());
    }

    #[test]
    fn its_unit_leaves_it_what_it_needs() {
        let unit = include_str!("../../../packaging/systemd/oxhive-folders.service");
        assert!(!unit.lines().any(|l| ["RestrictSUIDSGID=", "RestrictNamespaces=", "SystemCallFilter="].iter().any(|k| l.starts_with(k))), "it needs openat2 and namespaces");
    }

    #[test]
    fn a_link_in_the_path_is_not_followed() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("oxhive-folders-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real/in")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        std::fs::write(dir.join("file"), "x").unwrap();
        assert!(open_folder(&dir.join("real/in")).is_ok());
        for (path, why) in [("link", "link"), ("link/in", "link"), ("none", "no folder"), ("file", "not a folder")] {
            let e = open_folder(&dir.join(path)).unwrap_err().to_string();
            assert!(e.contains(why), "{path}: {e}");
        }
        let known = |p: &str| which(CWD, &dir.join(p)).unwrap();
        assert_eq!(which(open_folder(&dir.join("real/in")).unwrap(), Path::new("")).unwrap(), known("real/in"));
        assert_ne!(known("real/in"), known("real"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
