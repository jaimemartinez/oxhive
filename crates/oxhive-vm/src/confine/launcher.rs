//! The launcher: opens what the program cannot open by itself, gives up the rest and becomes it.

use super::options::{Wanted, hand_over};
use super::{Answer, Level, Order, Reach, Report, sys};
use anyhow::{Context, Result, ensure};
use landlock::{ABI, Access, AccessFs, AccessNet, BitFlags, LandlockStatus, NetPort, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, Scope};
use rustix::io::FdFlags;
use rustix::process::{Resource, Rlimit};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The newest version of Landlock that this code knows how to use.
const NEWEST: ABI = ABI::V10;
/// Before version 3 a file that cannot be written can still be emptied.
const ENOUGH: u32 = 3;
const SANDBOX: &str = "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny";
const MAX_FILES: u64 = 65536;
/// What Linux gives to any program.
const MAX_LOCKED: u64 = 8 << 20;

/// Libraries and data of the system, which anyone can read.
const SYSTEM: [&str; 11] = [
    "/usr", "/lib", "/lib64", "/etc/ld.so.cache", "/etc/ssl/openssl.cnf", "/etc/localtime", "/dev/urandom", "/dev/random",
    "/sys/kernel/mm/transparent_hugepage", "/sys/devices/system/cpu", "/sys/devices/system/node",
];
/// The kernel runs these to run anything else.
const LOADERS: [&str; 4] = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1", "/lib/ld-musl-x86_64.so.1", "/lib/ld-musl-aarch64.so.1"];
const BRIDGE_HELPERS: [&str; 3] = ["/usr/lib/qemu/qemu-bridge-helper", "/usr/libexec/qemu-bridge-helper", "/usr/lib/qemu-bridge-helper"];

/// Does not return: it becomes the program or ends. The order comes through its input, which
/// nobody types.
pub fn run() -> ! {
    if let Err(e) = start() {
        eprintln!("The launcher of Oxhive is not meant to be run by hand: {e:#}");
    }
    std::process::exit(1)
}

fn start() -> Result<()> {
    sys::close_on_exec()?;
    let mut server = File::from(rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), 3)?);
    let mut text = vec![];
    server.read_to_end(&mut text)?;
    let order: Order = serde_json::from_slice(&text)?;
    rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
    let Err(e) = become_it(order, &mut server);
    say(&mut server, &Answer::Failed(format!("{e:#}")))
}

fn say(server: &mut File, answer: &Answer) -> Result<()> {
    Ok(server.write_all(format!("{}\n", serde_json::to_string(answer)?).as_bytes())?)
}

fn become_it(order: Order, server: &mut File) -> Result<std::convert::Infallible> {
    let Order { required, program, reach, sandbox } = order;
    let args = std::env::args_os().skip(2).map(|a| a.into_string().map_err(|a| anyhow::anyhow!("{} is not UTF-8", a.display())));
    let mut open = vec![];
    let mut args = hand_over(args.collect::<Result<_>>()?, &mut |w| {
        let fd = obtain(&w).with_context(|| match &w {
            Wanted::Listen(p) | Wanted::Connect(p) | Wanted::Relay(p, _) => format!("cannot open the socket {}", p.display()),
            Wanted::Tap(name) => format!("cannot open the network interface {name}"),
            Wanted::Bridge(name) => format!("cannot connect to the bridge {name}"),
        })?;
        open.push(fd);
        Ok(open[open.len() - 1].as_raw_fd())
    })?;
    for file in &reach.new {
        // A volume is there already.
        if !crate::manager::is_volume(file) && !file.exists() {
            File::options().append(true).create(true).open(file).with_context(|| format!("cannot create {}", file.display()))?;
        }
    }

    let mut missing = vec![];
    match sandbox {
        Some(true) => args.extend(["-sandbox".into(), SANDBOX.into()]),
        Some(false) => missing.push("This QEMU was built without its own filter of system calls".into()),
        None => {}
    }
    limits(&reach)?;
    rustix::thread::set_no_new_privs(true)?;
    let landlock = restrict(&program, &reach).context("Landlock")?;
    match landlock {
        None => missing.push("The kernel has no Landlock, or it is turned off: the files of other machines are within reach".into()),
        Some(v) if v < ENOUGH => missing.push("Landlock is older than Linux 6.2: the files of other machines cannot be read or written, but there are ways to empty them".into()),
        Some(_) => {}
    }
    for fd in &open {
        rustix::io::fcntl_setfd(fd, FdFlags::empty())?;
    }
    if let Err(e) = sys::filter_calls(reach.nat.is_some(), reach.usb) {
        missing.push(format!("The kernel does not filter system calls: {e}"));
    }
    ensure!(!required || missing.is_empty(), "This node requires full confinement and cannot provide it. {}", missing.join(". "));
    let level = if missing.is_empty() { Level::Full } else { Level::Partial };
    say(server, &Answer::Ready(Report { level, landlock, missing }))?;
    let e = Command::new(&program).args(args).exec();
    Err(e).with_context(|| format!("could not run {}", program.display()))
}

pub(crate) fn obtain(wanted: &Wanted) -> Result<OwnedFd> {
    Ok(match wanted {
        Wanted::Listen(path) => {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            let l = UnixListener::bind(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            l.into()
        }
        Wanted::Connect(path) => UnixStream::connect(path)?.into(),
        Wanted::Relay(path, wait) => super::relay::start(path, *wait)?,
        Wanted::Tap(name) => sys::tap(name)?,
        Wanted::Bridge(name) => bridge(name)?,
    })
}

/// Asks for an interface to the program of QEMU that is allowed to create it.
fn bridge(name: &str) -> Result<OwnedFd> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    let helper = BRIDGE_HELPERS.iter().find(|p| Path::new(p).is_file()).context("qemu-bridge-helper is not installed")?;
    let (ours, theirs) = UnixStream::pair()?;
    rustix::io::fcntl_setfd(&theirs, FdFlags::empty())?;
    let out = Command::new(helper).args(["--use-vnet", &format!("--fd={}", theirs.as_raw_fd()), &format!("--br={name}")]).output()?;
    drop(theirs);
    ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr).trim());
    let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    recvmsg(&ours, &mut [std::io::IoSliceMut::new(&mut [0])], &mut control, RecvFlags::CMSG_CLOEXEC)?;
    let fd = control.drain().find_map(|m| match m {
        RecvAncillaryMessage::ScmRights(mut fds) => fds.next(),
        _ => None,
    });
    fd.context("qemu-bridge-helper gave no interface")
}

fn limits(reach: &Reach) -> Result<()> {
    let set = |what, n: u64| {
        let most = rustix::process::getrlimit(what).maximum.map_or(n, |m| m.min(n));
        rustix::process::setrlimit(what, Rlimit { current: Some(most), maximum: Some(most) })
    };
    // A dump would hold the memory of the guest. One byte is less than any dump needs, and unlike
    // zero it also stops the ones that are piped to a program.
    set(Resource::Core, 1)?;
    set(Resource::Nofile, MAX_FILES)?;
    set(Resource::Msgqueue, 0)?;
    // The server may keep all the memory in its place, for the machines that need it.
    if reach.cards.is_empty() {
        set(Resource::Memlock, MAX_LOCKED)?;
    } else {
        let most = rustix::process::getrlimit(Resource::Memlock).maximum;
        rustix::process::setrlimit(Resource::Memlock, Rlimit { current: most, maximum: most })?;
    }
    Ok(())
}

/// The version of Landlock that was applied, if there is any.
fn restrict(program: &Path, reach: &Reach) -> Result<Option<u32>> {
    use AccessFs::{Execute, IoctlDev, MakeReg, ReadDir, ReadFile, RemoveFile, Truncate, WriteFile};
    let change: BitFlags<AccessFs> = ReadFile | WriteFile | Truncate;
    let mut rules: Vec<(PathBuf, BitFlags<AccessFs>)> = vec![];
    let mut allow = |path: &Path, to: BitFlags<AccessFs>| rules.push((path.into(), to));
    for p in SYSTEM.iter().map(Path::new).chain(beside(program).iter().map(PathBuf::as_path)) {
        allow(p, ReadFile | ReadDir);
    }
    for p in LOADERS.iter().map(Path::new).chain([program]) {
        allow(p, Execute | ReadFile);
    }
    allow(Path::new("/dev/null"), ReadFile | WriteFile);
    if reach.kvm {
        allow(Path::new("/dev/kvm"), ReadFile | WriteFile | IoctlDev);
    }
    if reach.usb {
        // Only their numbers: the devices are handed over open. The library of QEMU ends if it cannot look here.
        allow(Path::new("/dev/bus/usb"), ReadDir.into());
    }
    if !reach.cards.is_empty() {
        // QEMU can only open them by their name. The kernel does not let two have the same one.
        for n in reach.cards.iter().map(u32::to_string).chain(["vfio".into()]) {
            allow(&Path::new("/dev/vfio").join(n), ReadFile | WriteFile | IoctlDev);
        }
    }
    if reach.nat.is_some() {
        // The guest asks for names through us. The file is replaced when the network changes, so
        // what counts is its folder, unless that is /etc itself.
        let real = std::fs::canonicalize("/etc/resolv.conf").unwrap_or_default();
        allow(real.parent().filter(|d| *d != Path::new("/etc")).unwrap_or(&real), ReadFile.into());
    }
    reach.read.iter().for_each(|p| allow(p, ReadFile | ReadDir));
    reach.write.iter().chain(&reach.new).for_each(|p| allow(p, change));
    reach.own.iter().for_each(|p| allow(p, change | ReadDir | MakeReg | RemoveFile));

    // Whatever is handled and not allowed below is forbidden. What the kernel does not know is
    // left out, and the answer says which version it has.
    let mut set = Ruleset::default().handle_access(AccessFs::from_all(NEWEST))?.handle_access(AccessNet::BindTcp)?.scope(Scope::from_all(NEWEST))?;
    if reach.nat.is_none() {
        set = set.handle_access(AccessNet::ConnectTcp)?;
    }
    let mut set = set.create()?;
    // Open until the end, so that none becomes another meanwhile.
    let mut devices = vec![];
    for (path, to) in rules {
        // The kernel refuses rights over folders on something that is not one.
        let to = if path.is_dir() { to } else { to & AccessFs::from_file(NEWEST) };
        if crate::manager::is_volume(&path) {
            // The rule is for this node, which goes away with its volume: if the number is used
            // again, it is with another node.
            let device = sys::open_volume(&path, File::options().read(true).custom_flags(libc::O_NONBLOCK))?;
            // Its size, its limits and freeing blocks are asked for in this way.
            set = set.add_rule(PathBeneath::new(&device, to | IoctlDev))?;
            devices.push(device);
            continue;
        }
        match PathFd::new(&path) {
            Ok(fd) => set = set.add_rule(PathBeneath::new(fd, to))?,
            // The program says it better if it does need it.
            Err(_) if !path.exists() => {}
            Err(e) => return Err(e.into()),
        }
    }
    for port in reach.nat.iter().flatten() {
        set = set.add_rule(NetPort::new(*port, AccessNet::BindTcp))?;
    }
    let done = set.restrict_self()?;
    Ok(match done.landlock {
        LandlockStatus::Available { effective_abi, .. } => Some(effective_abi as u32),
        LandlockStatus::NotEnabled | LandlockStatus::NotImplemented => None,
    })
}

/// Libraries and data of a program installed in a folder of its own.
fn beside(program: &Path) -> Vec<PathBuf> {
    let Some(dir) = std::fs::canonicalize(program).ok().and_then(|p| Some(p.parent()?.to_path_buf())) else { return vec![] };
    ["share", "../share", "../lib", "../lib64"].iter().map(|d| dir.join(d)).filter(|d| d.is_dir()).collect()
}
