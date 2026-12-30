//! The disk of a container or a volume: an ext4 file system in a file, so that its size is a limit
//! that holds, and all of it can be copied at one instant.
//!
//! Between the file and the file system there is a device of the kernel that does nothing until a
//! copy is made: then it sets aside what the container overwrites. What is on it are the users of the
//! container as it sees them (root is 0); the mount turns them into users of the node that are nobody.

use crate::config::{Config, RANGE};
use crate::proto::{GIB, Result, busy, failed};
use crate::run::{LONG, SHORT, lock_within, output, tool, tool_with};
use rustix::fs::CWD;
use rustix::mount::{MoveMountFlags, OpenTreeFlags};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

const PIECE: usize = 1 << 20;
/// Of the kernel, for `mount_setattr`.
const IDMAP: u64 = 0x10_0000;
const NODEV: u64 = 4;
const NOSUID: u64 = 2;

#[repr(C)]
struct MountAttr {
    set: u64,
    clear: u64,
    propagation: u64,
    users: u64,
}

pub fn make_dir(path: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(mode).create(path)?;
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode))
}

/// Afterwards there is either the old file or the whole new one, even after a power cut.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let new = path.with_extension("new");
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    f.write_all(data)?;
    f.sync_all()?;
    std::fs::rename(&new, path)?;
    sync_dir(path.parent().unwrap_or(Path::new("/")))
}

pub fn sync_dir(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}

fn text(p: &Path) -> Result<&str> {
    p.to_str().ok_or_else(|| failed("a path of this node is not valid text"))
}

pub fn taken(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.blocks() * 512)
}

/// Free and total.
pub fn room(path: &Path) -> std::io::Result<(u64, u64)> {
    let s = rustix::fs::statvfs(path)?;
    Ok((s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize))
}

/// A new file for a disk.
pub fn new_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?)
}

pub fn create(c: &Config, image: &Path, gib: u64) -> Result<()> {
    let f = new_file(image)?;
    f.set_len(gib * GIB)?;
    drop(f);
    // Nothing kept for root: the root of the container is nobody and could not use it.
    tool(c, "mkfs.ext4", &["-q", "-F", "-m", "0", "-E", "lazy_itable_init=1,lazy_journal_init=1,root_owner=0:0", text(image)?], LONG)?;
    Ok(())
}

/// Puts right what a cut left halfway, and makes it as large as it should be. Never smaller.
pub fn prepare(c: &Config, image: &Path, gib: u64) -> Result<()> {
    let path = text(image)?;
    let size = std::fs::metadata(image)?.len();
    let grows = gib * GIB > size;
    let check = output(c, "e2fsck", &[if grows { "-fp" } else { "-p" }, path], "", LONG)?;
    if !matches!(check.code, Some(0 | 1)) {
        return Err(failed(format!("the file system is damaged and was left as it is. {}", check.out.trim().chars().take(300).collect::<String>())));
    }
    if grows {
        OpenOptions::new().write(true).open(image)?.set_len(gib * GIB)?;
        tool(c, "resize2fs", &[path], LONG)?;
    }
    Ok(())
}

/// The devices of ours that exist, by name.
pub fn devices(c: &Config) -> Result<Vec<String>> {
    let all = tool(c, "dmsetup", &["info", "-c", "--noheadings", "-o", "name"], SHORT)?;
    Ok(all.lines().map(|l| l.trim().to_string()).filter(|n| n.starts_with(&format!("{}-", c.prefix))).collect())
}

fn exists(name: &str) -> bool {
    Path::new("/dev/mapper").join(name).exists()
}

pub fn device(name: &str) -> PathBuf {
    Path::new("/dev/mapper").join(name)
}

/// Whether what is written there goes to the drive without being kept once more in memory. The kernel does not fail if it
/// cannot: it only says it here.
fn direct(dev: &str) -> bool {
    std::fs::read_to_string(format!("/sys/block/{}/loop/dio", dev.trim_start_matches("/dev/"))).is_ok_and(|s| s.trim() == "1")
}

/// Written directly if there is a way. What goes through the memory once more counts as memory of the container, and nothing
/// holds it back. A drive with sectors of 4 KiB asks for a device with the same, and not all kernels see to it by themselves.
fn attach(c: &Config, image: &Path) -> Result<String> {
    let image = text(image)?;
    let open = |more: &[&str]| tool(c, "losetup", &[&["--find", "--show"][..], more, &[image]].concat(), SHORT).map(|d| d.trim().to_string());
    for more in [&["--direct-io=on"][..], &["--direct-io=on", "--sector-size", "4096"]] {
        if let Ok(dev) = open(more) {
            if direct(&dev) {
                return Ok(dev);
            }
            tool(c, "losetup", &["-d", &dev], SHORT)?;
        }
    }
    open(&[])
}

/// Whether the disks that are made in that folder are written directly, tried with one.
pub fn writes_directly(c: &Config, folder: &Path) -> Result<bool> {
    let file = folder.join("try-direct.img");
    let _ = std::fs::remove_file(&file);
    let done = new_file(&file).and_then(|f| Ok(f.set_len(1 << 20)?)).and_then(|()| {
        let mut yes = false;
        looped(c, &file, |dev| { yes = direct(dev); Ok(()) })?;
        Ok(yes)
    });
    let _ = std::fs::remove_file(&file);
    done
}

/// A loop device that goes away by itself with its last user, even if we die.
fn looped(c: &Config, image: &Path, then: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    let dev = attach(c, image)?;
    let done = then(&dev);
    let _ = tool(c, "losetup", &["-d", &dev], SHORT);
    done
}

/// Loops of our files that a death of ours left without a user.
pub fn forget_loops(c: &Config) {
    for l in tool(c, "losetup", &["-l", "-n", "-O", "NAME,BACK-FILE"], SHORT).unwrap_or_default().lines() {
        if let Some((dev, file)) = l.trim().split_once(char::is_whitespace)
            && Path::new(file.trim()).starts_with(&c.data)
        {
            let _ = tool(c, "losetup", &["-d", dev], SHORT);
        }
    }
}

pub fn open(c: &Config, image: &Path, name: &str) -> Result<()> {
    if exists(name) {
        return Ok(());
    }
    let sectors = std::fs::metadata(image)?.len() / 512;
    looped(c, image, |dev| tool(c, "dmsetup", &["create", name, "--table", &format!("0 {sectors} linear {dev} 0")], SHORT).map(drop))
}

/// Whoever writes to that device is held back in time, by what may wait in the memory of its container and not in that of the node.
///
/// Without this, some kernels let a program that writes fast fill the memory of its container with what is not written yet,
/// and end it. The kernel lets a part of the memory wait, `vm.dirty_ratio`, and counts it also for each group. `max_ratio` is how
/// much of that part one device may take, so it is never a number of bytes: the kernel would make it a part of the
/// memory of the node, take the same part of what the container may have, and almost nothing would be left to write with (tests/writing.sh).
/// One before 6.2 does not have it, and goes on as it was.
pub fn hold_back(name: &str) {
    let Ok(m) = std::fs::metadata(device(name)) else { return };
    let all = PathBuf::from(format!("/sys/class/bdi/{}:{}", rustix::fs::major(m.rdev()), rustix::fs::minor(m.rdev())));
    let set = |f: &str, v: &str| std::fs::write(all.join(f), v).is_ok();
    set("max_ratio", &share(may_wait()).to_string());
    set("strict_limit", "1");
}

/// How much of the memory this node lets wait to be written, in percent. Somebody may have said it in bytes.
fn may_wait() -> u64 {
    let number = |f: &str| std::fs::read_to_string(f).ok()?.trim().parse::<u64>().ok();
    let free = || std::fs::read_to_string("/proc/meminfo").ok()?.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.trim_end_matches("kB").trim().parse::<u64>().ok();
    match number("/proc/sys/vm/dirty_bytes") {
        Some(bytes) if bytes > 0 => (bytes / 1024 * 100).div_ceil(free().unwrap_or(1).max(1)),
        _ => number("/proc/sys/vm/dirty_ratio").unwrap_or(20),
    }
}

/// The part of that for one device, in percent, so that never more than a quarter of the memory of a container waits for it.
fn share(may_wait: u64) -> u64 {
    (25 * 100 / may_wait.max(1)).clamp(1, 100)
}

pub fn close(c: &Config, name: &str) -> Result<()> {
    close_within(c, name, Duration::from_secs(60))
}

pub fn close_within(c: &Config, name: &str, limit: Duration) -> Result<()> {
    if !exists(name) {
        return Ok(());
    }
    unshadow(c, name)?;
    // After unmounting, the kernel may still be writing what was left, or another program that began
    // meanwhile may have had it in its own view of the file system.
    let since = Instant::now();
    loop {
        match tool(c, "dmsetup", &["remove", name], SHORT) {
            Err(_) if since.elapsed() < limit => {
                // One that waits keeps its file system, also after it is unmounted.
                let _ = tool(c, "dmsetup", &["resume", name], SHORT);
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) if exists(name) => return Err(e),
            _ => return Ok(()),
        }
    }
}

/// Where things are mounted now.
pub fn mounts() -> Vec<PathBuf> {
    let all = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    all.lines().filter_map(|l| l.split(' ').nth(4)).map(|p| PathBuf::from(p.replace("\\040", " "))).collect()
}

/// Where only root reaches.
pub fn mount_raw(c: &Config, name: &str, raw: &Path) -> Result<()> {
    if !mounts().iter().any(|m| m == raw) {
        make_dir(raw, 0o700)?;
        tool(c, "mount", &["-t", "ext4", "-o", "nodev,nosuid,noatime,errors=remount-ro", text(&device(name))?, text(raw)?], SHORT)?;
    }
    Ok(())
}

/// Two mounts: `raw`, which only root reaches, and `at`, where users are those of the container.
pub fn mount(c: &Config, name: &str, raw: &Path, at: &Path, owner: u32) -> Result<()> {
    mount_raw(c, name, raw)?;
    let there = mounts();
    if there.iter().any(|m| m == at) {
        return Ok(());
    }
    std::fs::create_dir_all(at)?;
    let users = Users::new(c, owner)?;
    let tree = rustix::mount::open_tree(CWD, raw, OpenTreeFlags::OPEN_TREE_CLONE | OpenTreeFlags::OPEN_TREE_CLOEXEC).map_err(std::io::Error::from)?;
    let attr = MountAttr {
        set: IDMAP | NODEV,
        // Whoever becomes another user in there is still nobody outside.
        clear: NOSUID,
        propagation: libc::MS_PRIVATE,
        users: users.ns.as_raw_fd() as u64,
    };
    // SAFETY: the descriptor, the empty text and the structure are alive during the call, and its size goes with it.
    let r = unsafe { libc::syscall(libc::SYS_mount_setattr, tree.as_raw_fd(), c"".as_ptr(), libc::AT_EMPTY_PATH, &attr, size_of::<MountAttr>()) };
    if r != 0 {
        return Err(failed(format!("this kernel cannot give the files of a container users of its own: {}", std::io::Error::last_os_error())));
    }
    rustix::mount::move_mount(tree.as_fd(), "", CWD, at, MoveMountFlags::MOVE_MOUNT_F_EMPTY_PATH).map_err(std::io::Error::from)?;
    Ok(())
}

/// Whoever was using it may be ending right now, so it does not give up at once.
pub fn unmount(c: &Config, at: &Path) -> Result<()> {
    let since = Instant::now();
    while mounts().iter().any(|m| m == at) {
        match tool(c, "umount", &[text(at)?], SHORT) {
            Err(e) if since.elapsed() > Duration::from_secs(10) => return Err(busy(e.message)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// Gives back to the node what was deleted inside.
pub fn trim(c: &Config, raw: &Path) {
    let _ = text(raw).and_then(|p| tool(c, "fstrim", &[p], LONG));
}

/// A set of users of the node for a container. It lives while its process does.
pub struct Users {
    pub ns: File,
    child: std::process::Child,
}

impl Users {
    pub fn new(c: &Config, owner: u32) -> Result<Self> {
        let mut child = std::process::Command::new(&c.exe).arg("hold").env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let ready = child.stdout.as_mut().expect("piped").read(&mut [0; 1]);
        let ns = map(child.id(), owner).and_then(|_| File::open(format!("/proc/{}/ns/user", child.id())));
        match ns {
            Ok(ns) if matches!(ready, Ok(1)) => Ok(Self { ns, child }),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                Err(failed(format!("this node cannot give a container users of its own: {}", other.err().map_or("it did not answer".into(), |e| e.to_string()))))
            }
        }
    }
}

impl Drop for Users {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Decides who the users of that process are outside. It can only be done once.
pub fn map(pid: u32, owner: u32) -> std::io::Result<()> {
    for what in ["uid_map", "gid_map"] {
        // In a single write, or the kernel refuses.
        OpenOptions::new().write(true).open(format!("/proc/{pid}/{what}"))?.write_all(format!("0 {owner} {RANGE}\n").as_bytes())?;
    }
    Ok(())
}

// ---- Larger while it is used ----

/// Nobody else changes the size of that disk while this lives, nor does what a death of ours left running.
fn alone(c: &Config, image: &Path, name: &str) -> Result<File> {
    let f = OpenOptions::new().read(true).write(true).open(image)?;
    if !lock_within(&f, LONG) {
        return Err(busy("The size of the volume is still being changed"));
    }
    // It may have been left waiting.
    let _ = tool_with(c, &f, "dmsetup", &["clear", name], SHORT);
    tool_with(c, &f, "dmsetup", &["resume", name], SHORT)?;
    Ok(f)
}

/// Whether nothing changes the size of that disk, waiting for it that long.
pub fn is_free(image: &Path, limit: Duration) -> bool {
    File::open(image).is_ok_and(|f| lock_within(&f, limit))
}

/// Lets whoever uses it go on, if a cut while it grew left it waiting.
pub fn let_go(c: &Config, image: &Path, name: &str) -> Result<()> {
    if exists(name) { alone(c, image, name).map(drop) } else { Ok(()) }
}

pub fn is_open(name: &str) -> bool {
    exists(name)
}

/// The file and its device, with no more than an instant in which nobody can write. The device is
/// never longer than the file.
fn stretch(c: &Config, image: &File, name: &str, size: u64) -> Result<()> {
    let now = table(c, name)?;
    let parts: Vec<&str> = now.split(' ').collect();
    let (had, under) = match parts[..] {
        [_, had, "linear", under, _] => (had, under),
        _ => return Err(failed("the device of the disk is not as expected")),
    };
    // By its number: it has the name of a device that is given to another file once it is free.
    let dev = std::fs::canonicalize(format!("/sys/dev/block/{under}"))?;
    let dev = Path::new("/dev").join(dev.file_name().unwrap_or_default());
    let fit = || tool_with(c, image, "losetup", &["-c", text(&dev)?], SHORT);
    if image.metadata()?.len() < size {
        image.set_len(size)?;
        image.sync_all()?;
    }
    fit()?;
    let sectors = (size / 512).to_string();
    if had != sectors {
        tool_with(c, image, "dmsetup", &["load", name, "--table", &format!("0 {sectors} linear {under} 0")], SHORT)?;
        let held = tool_with(c, image, "dmsetup", &["suspend", name], SHORT);
        tool_with(c, image, "dmsetup", &["resume", name], SHORT)?;
        held?;
    }
    if image.metadata()?.len() > size {
        image.set_len(size)?;
        image.sync_all()?;
        fit()?;
    }
    Ok(())
}

/// Makes larger one that is mounted. The kernel does it, and each of its steps is in the journal of the
/// file system. `level` has to come afterwards, whatever this says.
pub fn grow(c: &Config, image: &Path, name: &str, gib: u64) -> Result<()> {
    let f = alone(c, image, name)?;
    stretch(c, &f, name, gib * GIB)?;
    tool_with(c, &f, "resize2fs", &[text(&device(name))?], LONG).map(drop)
}

/// After growing one that is mounted, or a cut while it grew: says how large it is in the end. If its
/// file system had not begun, it goes back to `gib`. If it had, it cannot go back, and it is finished.
pub fn level(c: &Config, image: &Path, name: &str, gib: u64) -> Result<u64> {
    let f = alone(c, image, name)?;
    let whole = f.metadata()?.len();
    if whole <= gib * GIB {
        return Ok(gib);
    }
    let mut top = [0; 1024];
    File::open(device(name))?.read_exact_at(&mut top, 1024)?;
    if extent(&top)? <= gib * GIB {
        stretch(c, &f, name, gib * GIB)?;
        return Ok(gib);
    }
    stretch(c, &f, name, whole)?;
    tool_with(c, &f, "resize2fs", &[text(&device(name))?], LONG)?;
    Ok(whole.div_ceil(GIB))
}

/// How many bytes an ext4 takes, as its first block says.
fn extent(top: &[u8; 1024]) -> Result<u64> {
    let n = |at: usize| u64::from(u32::from_le_bytes(top[at..at + 4].try_into().expect("four")));
    if top[56..58] != [0x53, 0xef] || n(24) > 6 {
        return Err(failed("the disk does not have the file system that was expected"));
    }
    let high = if n(96) & 0x80 != 0 { n(336) } else { 0 };
    Ok(((high << 32) | n(4)) << (10 + n(24)))
}

// ---- The contents of an instant ----

fn table(c: &Config, name: &str) -> Result<String> {
    Ok(tool(c, "dmsetup", &["table", name], SHORT)?.trim().to_string())
}

fn is_shadowed(c: &Config, name: &str) -> Result<bool> {
    Ok(table(c, name)?.contains(" snapshot-origin "))
}

/// Everything of `shadow` that can be done before anybody waits.
pub struct Ready<'a> {
    c: &'a Config,
    name: String,
    sectors: u64,
    dev: String,
    aside: PathBuf,
}

impl<'a> Ready<'a> {
    /// What is overwritten later goes to `aside`, up to `most` bytes: beyond that the copy is lost,
    /// never the disk.
    pub fn new(c: &'a Config, name: &str, aside: &Path, most: u64) -> Result<Self> {
        unshadow(c, name)?;
        let real = format!("{name}-real");
        let below = table(c, name)?;
        let sectors: u64 = below.split(' ').nth(1).and_then(|n| n.parse().ok()).ok_or_else(|| failed("the device of the disk is not as expected"))?;
        let _ = std::fs::remove_file(aside);
        new_file(aside)?.set_len(most.next_multiple_of(1 << 20))?;
        let dev = match attach(c, aside) {
            Ok(d) => d,
            Err(e) => {
                let _ = std::fs::remove_file(aside);
                return Err(e);
            }
        };
        let this = Self { c, name: name.into(), sectors, dev, aside: aside.into() };
        tool(c, "dmsetup", &["create", &real, "--table", &below], SHORT)?;
        tool(c, "dmsetup", &["load", name, "--table", &format!("0 {sectors} snapshot-origin /dev/mapper/{real}")], SHORT)?;
        Ok(this)
    }
}

impl Drop for Ready<'_> {
    fn drop(&mut self) {
        // Whoever uses it still has it. Without a name, it frees its room whatever happens.
        let _ = tool(self.c, "losetup", &["-d", &self.dev], SHORT);
        let _ = std::fs::remove_file(&self.aside);
    }
}

/// Sets aside the contents of now: `NAME-then` has them until `unshadow`, and whoever uses the disks
/// goes on. All of them are of the same instant: none is let go before all are held, so what was
/// written after something else is never there without it. Also says how long nobody could write.
pub fn shadow(c: &Config, all: &[Ready]) -> Result<(Vec<PathBuf>, Duration)> {
    let names: Vec<&str> = all.iter().map(|r| &*r.name).collect();
    let with = |args: &[&'static str]| tool(c, "dmsetup", &[args, names.as_slice()].concat(), SHORT);
    let since = Instant::now();
    // Nobody waits here for the rest of the system to hear of a device.
    let held = with(&["suspend"]).and_then(|_| all.iter().try_for_each(|r| {
        let table = format!("0 {} snapshot /dev/mapper/{}-real {} N 32", r.sectors, r.name, r.dev);
        tool(c, "dmsetup", &["create", &format!("{}-then", r.name), "--noudevsync", "--readonly", "--table", &table], SHORT).map(drop)
    }));
    let resumed = with(&["resume", "--noudevsync"]);
    let waited = since.elapsed();
    held?;
    resumed?;
    let mut out = vec![];
    for r in all {
        let then = device(&format!("{}-then", r.name));
        while !then.exists() {
            if since.elapsed() > SHORT {
                return Err(failed("the copy of the disk does not appear"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        out.push(then);
    }
    Ok((out, waited))
}

/// Whether what `shadow` set aside is still whole.
pub fn is_whole(c: &Config, name: &str) -> bool {
    tool(c, "dmsetup", &["status", &format!("{name}-then")], SHORT).is_ok_and(|s| s.contains(" snapshot ") && s.contains('/') && !s.contains("Invalid"))
}

/// Leaves the disk as it was, from any point where `shadow` may have been cut.
pub fn unshadow(c: &Config, name: &str) -> Result<()> {
    if !exists(name) {
        return Ok(());
    }
    let (real, then) = (format!("{name}-real"), format!("{name}-then"));
    if is_shadowed(c, name)? {
        let below = table(c, &real)?;
        tool(c, "dmsetup", &["load", name, "--table", &below], SHORT)?;
        tool(c, "dmsetup", &["suspend", name], SHORT)?;
        tool(c, "dmsetup", &["resume", name], SHORT)?;
    } else {
        let _ = tool(c, "dmsetup", &["clear", name], SHORT);
        // Also when it was left waiting.
        tool(c, "dmsetup", &["resume", name], SHORT)?;
    }
    for n in [then, real] {
        if exists(&n) {
            tool(c, "dmsetup", &["remove", "--retry", &n], SHORT)?;
        }
    }
    Ok(())
}

/// Copies without writing the empty parts. `step` can stop it by failing.
pub fn copy(from: &File, to: &File, size: u64, step: &mut dyn FnMut(u64) -> Result<()>) -> Result<()> {
    if rustix::fs::ioctl_ficlone(to, from).is_ok() {
        return Ok(());
    }
    to.set_len(size)?;
    let (mut buf, mut at) = (vec![0; PIECE], 0);
    let is_file = from.metadata()?.is_file();
    while at < size {
        if is_file {
            // Straight to the next part that has something.
            match rustix::fs::seek(from, rustix::fs::SeekFrom::Data(at)) {
                Ok(next) => at = next / PIECE as u64 * PIECE as u64,
                Err(rustix::io::Errno::NXIO) => break,
                Err(_) => {}
            }
        }
        let n = PIECE.min((size - at) as usize);
        from.read_exact_at(&mut buf[..n], at)?;
        if buf[..n].iter().any(|b| *b != 0) {
            to.write_all_at(&buf[..n], at)?;
        }
        at += n as u64;
        step(at)?;
    }
    to.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_of_a_file_system_is_read_from_its_first_block() {
        let mut b = [0; 1024];
        assert!(extent(&b).is_err());
        b[56..58].copy_from_slice(&[0x53, 0xef]);
        // 262144 blocks of 4 KiB.
        b[4..8].copy_from_slice(&262_144u32.to_le_bytes());
        b[24] = 2;
        assert_eq!(extent(&b).unwrap(), GIB);
        // The high part counts only if the file system says that it has one.
        b[336] = 1;
        assert_eq!(extent(&b).unwrap(), GIB);
        b[96] = 0x80;
        assert_eq!(extent(&b).unwrap(), GIB + (1 << 44));
        b[24] = 60;
        assert!(extent(&b).is_err());
    }

    #[test]
    fn never_more_than_a_quarter_of_the_memory_waits_for_a_device() {
        // As the kernel comes, a fifth may wait, and all of it may be for one device.
        assert_eq!((share(20), share(25), share(40), share(80), share(100)), (100, 100, 62, 31, 25));
        assert!((26..=100).all(|n| share(n) * n <= 2500));
        assert_eq!((share(0), share(5000)), (100, 1));
        assert!(may_wait() > 0);
    }
}
