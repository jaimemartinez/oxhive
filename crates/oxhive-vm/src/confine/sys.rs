//! The calls to the kernel that no library covers. Everything `unsafe` of the launcher is here.

use anyhow::{Context, Result, ensure};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;

/// Whatever was inherited, other than the standard three, is closed when the program starts.
pub(super) fn close_on_exec() -> Result<()> {
    // SAFETY: only sets a flag of our own descriptors.
    let r = unsafe { libc::syscall(libc::SYS_close_range, 3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) };
    if r == 0 {
        return Ok(());
    }
    // Before Linux 5.11.
    for f in std::fs::read_dir("/proc/self/fd").context("cannot see the open files")? {
        let Some(fd) = f?.file_name().to_str().and_then(|n| n.parse::<i32>().ok()).filter(|fd| *fd > 2) else { continue };
        // SAFETY: the same.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok(())
}

/// Whether nobody else has this file open, in any process. While it stays open here nobody else can open it.
/// What a confined program may touch does not count, and many file systems of the network cannot tell.
pub(crate) fn hold_alone(file: &File) -> io::Result<()> {
    const F_SETSIG: libc::c_int = 10;
    let set = |what, to: libc::c_int| {
        // SAFETY: a number for a descriptor that is open.
        if unsafe { libc::fcntl(file.as_raw_fd(), what, to) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    };
    // Whoever wants to open it meanwhile makes the kernel send us a signal, and the usual one would end us.
    set(F_SETSIG, libc::SIGURG)?;
    // Somebody may be reading it for a moment.
    for _ in 0..10 {
        match set(libc::F_SETLEASE, libc::F_WRLCK) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(20)),
            done => return done,
        }
    }
    Err(io::ErrorKind::WouldBlock.into())
}

/// The same file with this number, which the program that follows inherits. Nobody else may have it.
pub(super) fn place(fd: OwnedFd, number: i32) -> io::Result<OwnedFd> {
    if fd.as_raw_fd() == number {
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty())?;
        return Ok(fd);
    }
    // SAFETY: what had that number, if anything, is ours and is not used again.
    if unsafe { libc::dup2(fd.as_raw_fd(), number) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: it was just made, and has no other owner.
    Ok(unsafe { OwnedFd::from_raw_fd(number) })
}

/// For the program, of what was inherited.
pub(super) fn leave_open(fd: i32) -> Result<()> {
    // SAFETY: the same.
    ensure!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } == 0, io::Error::last_os_error());
    Ok(())
}

/// Opens an interface that already exists and belongs to us, as QEMU would.
pub(super) fn tap(name: &str) -> Result<OwnedFd> {
    ensure!(!name.is_empty() && name.len() < libc::IFNAMSIZ && !name.contains('%'), "invalid interface name");
    let f = File::options().read(true).write(true).open("/dev/net/tun").context("/dev/net/tun")?;
    // SAFETY: a plain structure for which zeros are valid.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    for (to, from) in request.ifr_name.iter_mut().zip(name.bytes()) {
        *to = from as libc::c_char;
    }
    request.ifr_ifru.ifru_flags = (libc::IFF_TAP | libc::IFF_NO_PI | libc::IFF_VNET_HDR) as libc::c_short;
    // SAFETY: the kernel reads and writes that structure, which outlives the call.
    let r = unsafe { libc::ioctl(f.as_raw_fd(), libc::TUNSETIFF as _, &mut request) };
    ensure!(r == 0, io::Error::last_os_error());
    Ok(f.into())
}

/// What a device of ZFS says it is.
fn zfs_name(device: &File) -> io::Result<String> {
    // _IOR(0x12, 125, char[256])
    const BLKZNAME: u32 = 0x8100_127d;
    let mut name = [0u8; 256];
    // SAFETY: the kernel writes at most that many bytes, in an array that outlives the call.
    match unsafe { libc::ioctl(device.as_raw_fd(), BLKZNAME as _, name.as_mut_ptr()) } {
        0 => Ok(String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or_default()).into_owned()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Opens the device of a volume and makes sure that it is that one. The system may take away the
/// name of a new device for an instant, when it is late in handling the one that had its number.
pub(crate) fn open_volume(link: &Path, options: &std::fs::OpenOptions) -> Result<File> {
    let since = std::time::Instant::now();
    let device = loop {
        match options.open(link) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && link.is_symlink() && since.elapsed().as_secs() < 5 => std::thread::sleep(std::time::Duration::from_millis(20)),
            f => break f.with_context(|| format!("cannot open {}", link.display()))?,
        }
    };
    check_volume(link, &device)?;
    Ok(device)
}

/// Whether an open device is the volume that `link` leads to. The numbers of the devices are used
/// again, so the link alone does not say it; while it is open, its number is its own.
pub(crate) fn check_volume(link: &Path, device: &File) -> Result<()> {
    let meta = device.metadata()?;
    ensure!(meta.file_type().is_block_device(), "{} is not a device", link.display());
    let to = std::fs::read_link(link).with_context(|| format!("{} is not a link", link.display()))?;
    let part = |p: Option<&OsStr>| p.and_then(OsStr::to_str).unwrap_or_default().replace('-', "--");
    let is_it = if let Ok(name) = to.strip_prefix("/dev/zvol") {
        zfs_name(device).with_context(|| format!("cannot ask {}", link.display()))? == name.to_string_lossy()
    } else {
        // /dev/GROUP/VOLUME, and the kernel calls it GROUP-VOLUME, doubling the hyphens of each one.
        let number = meta.rdev();
        let name = std::fs::read_to_string(format!("/sys/dev/block/{}:{}/dm/name", libc::major(number), libc::minor(number))).unwrap_or_default();
        name.trim() == format!("{}-{}", part(to.parent().and_then(Path::file_name)), part(to.file_name()))
    };
    ensure!(is_it, "{} leads to another volume", link.display());
    Ok(())
}

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;

const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
const DENY: u32 = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
/// As if the kernel did not have it, so that whoever asks has another way.
const ABSENT: u32 = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;

const NAMESPACES: u32 = (libc::CLONE_NEWNS | libc::CLONE_NEWCGROUP | libc::CLONE_NEWUTS | libc::CLONE_NEWIPC | libc::CLONE_NEWUSER | libc::CLONE_NEWPID | libc::CLONE_NEWNET) as u32;

/// Same number on every architecture; some are newer than the library.
const NEW_CALLS: [i64; 15] = [
    424, // pidfd_send_signal
    428, 429, 430, 431, 432, 433, // open_tree, move_mount, fsopen, fsconfig, fsmount, fspick
    434, 438, // pidfd_open, pidfd_getfd
    442, // mount_setattr
    452, // fchmodat2
    463, 466, // setxattrat, removexattrat
    467, 469, // open_tree_attr, file_setattr
];

/// Never needed by a program that is already running, or able to reach other processes and
/// files in ways that Landlock does not cover.
#[rustfmt::skip]
const DENIED: &[i64] = &[
    libc::SYS_tkill, libc::SYS_rt_sigqueueinfo, libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_ptrace, libc::SYS_process_vm_readv, libc::SYS_process_vm_writev, libc::SYS_kcmp, libc::SYS_migrate_pages, libc::SYS_move_pages,
    libc::SYS_execveat, libc::SYS_unshare, libc::SYS_setns, libc::SYS_mount, libc::SYS_umount2, libc::SYS_pivot_root, libc::SYS_chroot,
    libc::SYS_truncate, libc::SYS_fchmodat, libc::SYS_fchownat, libc::SYS_setxattr, libc::SYS_lsetxattr, libc::SYS_removexattr, libc::SYS_lremovexattr,
    libc::SYS_bpf, libc::SYS_perf_event_open, libc::SYS_userfaultfd, libc::SYS_keyctl, libc::SYS_add_key, libc::SYS_request_key,
    libc::SYS_init_module, libc::SYS_finit_module, libc::SYS_delete_module, libc::SYS_kexec_load, libc::SYS_reboot, libc::SYS_swapon, libc::SYS_swapoff,
    libc::SYS_name_to_handle_at, libc::SYS_open_by_handle_at, libc::SYS_quotactl, libc::SYS_acct, libc::SYS_syslog,
    // Other ways to have memory that is written to and run: one gives it, and with the other all that can be read can be run.
    libc::SYS_shmat, libc::SYS_personality,
    // The dates of a file, which say here whether it changed, and which process goes first at the drive.
    libc::SYS_utimensat, libc::SYS_ioprio_set, #[cfg(target_arch = "x86_64")] libc::SYS_utime, #[cfg(target_arch = "x86_64")] libc::SYS_utimes, #[cfg(target_arch = "x86_64")] libc::SYS_futimesat,
    #[cfg(target_arch = "x86_64")] libc::SYS_chmod, #[cfg(target_arch = "x86_64")] libc::SYS_chown, #[cfg(target_arch = "x86_64")] libc::SYS_lchown,
];

const HIDDEN: [i64; 4] = [libc::SYS_io_uring_setup, libc::SYS_io_uring_enter, libc::SYS_io_uring_register, libc::SYS_clone3];

fn step(code: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code: code as u16, jt, jf, k }
}

fn load(at: u32) -> libc::sock_filter {
    step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, at, 0, 0)
}

fn end(with: u32) -> libc::sock_filter {
    step(libc::BPF_RET | libc::BPF_K, with, 0, 0)
}

/// Skips `jf` steps unless the loaded value is `k`.
fn equal(k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, k, jt, jf)
}

/// Lower half of an argument, on machines with the small end first.
const fn arg(n: u32) -> u32 {
    16 + 8 * n
}

/// For call `nr`, `yes` if an argument is one of `values` and `no` otherwise.
fn by_argument(f: &mut Vec<libc::sock_filter>, nr: i64, n: u32, values: &[u32], yes: u32, no: u32) {
    let count = values.len() as u8;
    f.push(equal(nr as u32, 0, count + 3));
    f.push(load(arg(n)));
    f.extend(values.iter().enumerate().map(|(i, v)| equal(*v, count - i as u8, 0)));
    f.extend([end(no), end(yes)]);
}

/// What `pid` may ask of the kernel for the rest of its life. `inet`: whether it may open
/// connections of its own to the network. `usb`: whether devices of USB may be handed to it. `local`: whether it may connect to other
/// programs of this computer, for one of ours that connects again to the one that serves it.
/// `translates`: whether it writes to the memory that it runs.
fn filter(pid: u32, inet: bool, usb: bool, local: bool, translates: bool) -> Vec<libc::sock_filter> {
    let mut f = vec![load(4), equal(ARCH, 1, 0), end(libc::SECCOMP_RET_KILL_PROCESS), load(0)];
    if cfg!(target_arch = "x86_64") {
        // The same calls with other numbers (x32).
        f.extend([step(libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K, 0x4000_0000, 0, 1), end(ABSENT)]);
    }
    // First the ones that a running machine repeats all the time. Of these, only those that send
    // signals to others: FIOSETOWN and SIOCSPGRP. And typing in a terminal, TIOCSTI.
    by_argument(&mut f, libc::SYS_ioctl, 1, &[0x8901, 0x8902, 0x5412], DENY, ALLOW);
    // F_SETOWN, F_SETSIG and F_SETOWN_EX.
    by_argument(&mut f, libc::SYS_fcntl, 1, &[8, 10, 15], DENY, ALLOW);
    // Memory to write to and to run at once, which is where whoever takes control of a program would put a program of their own.
    for nr in [libc::SYS_mmap, libc::SYS_mprotect, libc::SYS_pkey_mprotect].into_iter().filter(|_| !translates) {
        const BOTH: u32 = (libc::PROT_WRITE | libc::PROT_EXEC) as u32;
        f.extend([equal(nr as u32, 0, 5), load(arg(2)), step(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, BOTH, 0, 0), equal(BOTH, 0, 1), end(DENY), end(ALLOW)]);
    }
    // The NAT of a machine speaks these and no other: the rest would only bring more of the kernel within reach.
    let protocols: &[u32] = &[0, libc::IPPROTO_TCP as u32, libc::IPPROTO_UDP as u32, libc::IPPROTO_ICMP as u32, libc::IPPROTO_ICMPV6 as u32];
    // Without AF_UNIX: Landlock does not stop anyone from connecting to the control socket of
    // another machine before version 9. Those it needs are handed over already open.
    let other = if usb {
        // The library that QEMU uses for them does not start without this one, where the kernel says to
        // everybody what is plugged in. Nothing can be sent to the kernel through it.
        vec![equal(libc::AF_NETLINK as u32, 0, 3), load(arg(2)), equal(libc::NETLINK_KOBJECT_UEVENT as u32, 0, 1), end(ALLOW), end(DENY)]
    } else if local {
        vec![equal(libc::AF_UNIX as u32, 0, 1), end(ALLOW), end(DENY)]
    } else {
        vec![end(DENY)]
    };
    let mut socket = vec![load(arg(0))];
    if inet {
        let (skip, count) = (other.len() as u8, protocols.len() as u8);
        socket.extend([equal(libc::AF_INET as u32, skip + 1, 0), equal(libc::AF_INET6 as u32, skip, 0)]);
        socket.extend(other);
        socket.push(load(arg(2)));
        socket.extend(protocols.iter().enumerate().map(|(i, p)| equal(*p, count - i as u8, 0)));
        socket.extend([end(DENY), end(ALLOW)]);
    } else {
        socket.extend(other);
    }
    f.push(equal(libc::SYS_socket as u32, 0, socket.len() as u8));
    f.extend(socket);
    // Nor the programs that a socket may carry, nor what the kernel would do by itself with what goes through it (TCP_ULP).
    // SO_ATTACH_BPF, SO_ATTACH_REUSEPORT_CBPF, SO_ATTACH_REUSEPORT_EBPF and SO_ATTACH_FILTER. The library of USB asks for the last one,
    // to hear only of USB.
    let programs: &[u32] = if usb { &[50, 51, 52] } else { &[50, 51, 52, 26] };
    let count = programs.len() as u8;
    f.extend([
        equal(libc::SYS_setsockopt as u32, 0, 10 + count),
        load(arg(1)),
        equal(libc::IPPROTO_TCP as u32, 0, 4),
        load(arg(2)),
        equal(31, 0, 1),
        end(DENY),
        end(ALLOW),
        equal(libc::SOL_SOCKET as u32, 0, count + 2),
        load(arg(2)),
    ]);
    f.extend(programs.iter().enumerate().map(|(i, p)| equal(*p, count - 1 - i as u8, u8::from(i + 1 == programs.len()))));
    f.extend([end(DENY), end(ALLOW)]);
    by_argument(&mut f, libc::SYS_kill, 0, &[pid], ALLOW, DENY);
    by_argument(&mut f, libc::SYS_tgkill, 0, &[pid], ALLOW, DENY);
    by_argument(&mut f, libc::SYS_prlimit64, 0, &[0, pid], ALLOW, DENY);
    // Pairs of streams only: one of datagrams can be connected again somewhere else.
    f.extend([
        equal(libc::SYS_socketpair as u32, 0, 5),
        load(arg(1)),
        step(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, 0xf, 0, 0),
        equal(libc::SOCK_STREAM as u32, 0, 1),
        end(ALLOW),
        end(DENY),
    ]);
    f.extend([
        equal(libc::SYS_clone as u32, 0, 4),
        load(arg(0)),
        step(libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K, NAMESPACES, 0, 1),
        end(DENY),
        end(ALLOW),
    ]);
    for (calls, with) in [(DENIED, DENY), (&NEW_CALLS, DENY), (&HIDDEN, ABSENT)] {
        f.extend(calls.iter().flat_map(|nr| [equal(*nr as u32, 0, 1), end(with)]));
    }
    f.push(end(ALLOW));
    f
}

/// For this process and what it becomes. It needs `no_new_privs`.
pub(crate) fn filter_calls(inet: bool, usb: bool, local: bool, translates: bool) -> io::Result<()> {
    let mut f = filter(std::process::id(), inet, usb, local, translates);
    let program = libc::sock_fprog { len: f.len() as u16, filter: f.as_mut_ptr() };
    // SAFETY: the kernel copies the program, which outlives the call.
    match unsafe { libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, 0, &program) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}
