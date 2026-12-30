//! The launcher: opens what the program cannot open by itself, gives up the rest and becomes it.

use super::options::{Wanted, hand_over};
use super::{Answer, Level, Order, Reach, Report, sys};
use anyhow::{Context, Result, ensure};
use landlock::{ABI, Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, LandlockStatus, NetPort, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, Scope};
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
/// For whoever reads an image: what it says about itself may ask for a lot. Looking for faults in one of 16 TiB takes
/// half a GiB. A machine has the ceiling of its group.
const MAX_MEMORY: u64 = 4 << 30;

/// The number of the first socket that a program is born with, as systemd gives them.
const ACTIVATED: i32 = 3;

/// Libraries and data of the system, which anyone can read.
const SYSTEM: [&str; 12] = [
    "/usr", "/lib", "/lib64", "/etc/ld.so.cache", "/etc/ssl/openssl.cnf", "/etc/localtime", "/dev/urandom", "/dev/random",
    "/sys/kernel/mm/transparent_hugepage", "/sys/devices/system/cpu", "/sys/devices/system/node",
    // QEMU looks there before it leaves a place without reserving it, and does not begin if it cannot.
    "/proc/sys/vm/overcommit_memory",
];
/// The kernel runs these to run anything else.
const LOADERS: [&str; 4] = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1", "/lib/ld-musl-x86_64.so.1", "/lib/ld-musl-aarch64.so.1"];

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
    let mut server = File::from(rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), ACTIVATED + 1)?);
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
    let Order { required, cores_apart, program, reach, sandbox, translates, keep } = order;
    let args = std::env::args_os().skip(2).map(|a| a.into_string().map_err(|a| anyhow::anyhow!("{} is not UTF-8", a.display())));
    let (mut open, mut activated) = (vec![], None);
    let mut args = hand_over(args.collect::<Result<_>>()?, &mut |w| {
        let fd = obtain(&w).with_context(|| match &w {
            Wanted::Listen(p) | Wanted::Activate(p) | Wanted::Connect(p) | Wanted::Relay(p, ..) => format!("cannot open the socket {}", p.display()),
            Wanted::Tap(name) => format!("cannot open the network interface {name}"),
        })?;
        if matches!(w, Wanted::Activate(_)) {
            let number = fd.as_raw_fd();
            activated = Some(fd);
            return Ok(number);
        }
        // Above the one of its own socket, which would take its place.
        let fd = rustix::io::fcntl_dupfd_cloexec(&fd, ACTIVATED + 1)?;
        let number = fd.as_raw_fd();
        open.push(fd);
        Ok(number)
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
    limits(&reach, sandbox.is_some())?;
    let mut apart = false;
    if cores_apart {
        // What it becomes and all its threads have the same mark, and the kernel never puts two marks on one core at once.
        match rustix::thread::create_core_scheduling_cookie(rustix::process::getpid(), rustix::thread::CoreSchedulingScope::ThreadGroup) {
            // The cores of this processor have no halves, or they are off.
            Ok(()) | Err(rustix::io::Errno::NODEV) => apart = true,
            // A kernel without it says the same whether they have halves or not.
            Err(rustix::io::Errno::INVAL) if std::fs::read_to_string("/sys/devices/system/cpu/smt/active").is_ok_and(|a| a.trim() == "0") => apart = true,
            Err(rustix::io::Errno::INVAL) => missing.push("The kernel of this node was built without what keeps two machines from sharing a core (CONFIG_SCHED_CORE). Starting the node with nosmt does it for all of them".into()),
            Err(e) => missing.push(format!("The kernel cannot keep it from sharing its cores with other machines: {e}")),
        }
    }
    rustix::thread::set_no_new_privs(true)?;
    let landlock = restrict(&program, &reach, None).context("Landlock")?;
    match landlock {
        None => missing.push("The kernel has no Landlock, or it is turned off: the files of other machines are within reach".into()),
        Some(v) if v < ENOUGH => missing.push("Landlock is older than Linux 6.2: the files of other machines cannot be read or written, but there are ways to empty them".into()),
        Some(_) => {}
    }
    for fd in &open {
        rustix::io::fcntl_setfd(fd, FdFlags::empty())?;
    }
    keep.into_iter().try_for_each(sys::leave_open)?;
    if let Err(e) = sys::filter_calls(reach.nat.is_some(), reach.usb, false, translates) {
        missing.push(format!("The kernel does not filter system calls: {e}"));
    }
    ensure!(!required || missing.is_empty(), "This node requires full confinement and cannot provide it. {}", missing.join(". "));
    let level = if missing.is_empty() { Level::Full } else { Level::Partial };
    say(server, &Answer::Ready(Report { level, landlock, missing, cores_apart: apart }))?;
    let mut cmd = Command::new(&program);
    if let Some(fd) = activated {
        // It is left where the program looks for it, open, and nobody closes it.
        std::mem::forget(sys::place(fd, ACTIVATED)?);
        cmd.env("LISTEN_FDS", "1").env("LISTEN_PID", std::process::id().to_string());
    }
    let e = cmd.args(args).exec();
    Err(e).with_context(|| format!("could not run {}", program.display()))
}

pub(crate) fn obtain(wanted: &Wanted) -> Result<OwnedFd> {
    Ok(match wanted {
        Wanted::Listen(path) | Wanted::Activate(path) => {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            let l = UnixListener::bind(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            l.into()
        }
        Wanted::Connect(path) => UnixStream::connect(path)?.into(),
        Wanted::Relay(path, wait, size) => super::relay::start(path, *wait, *size)?,
        Wanted::Tap(name) => sys::tap(name)?,
    })
}

/// A dump would hold the memory of the guest. One byte is less than any dump needs, and unlike
/// zero it also stops the ones that are piped to a program.
pub(super) fn no_dump() -> rustix::io::Result<()> {
    let most = rustix::process::getrlimit(Resource::Core).maximum.map_or(1, |m| m.min(1));
    rustix::process::setrlimit(Resource::Core, Rlimit { current: Some(most), maximum: Some(most) })
}

fn limits(reach: &Reach, qemu: bool) -> Result<()> {
    let set = |what, n: u64| {
        let most = rustix::process::getrlimit(what).maximum.map_or(n, |m| m.min(n));
        rustix::process::setrlimit(what, Rlimit { current: Some(most), maximum: Some(most) })
    };
    no_dump()?;
    set(Resource::Nofile, MAX_FILES)?;
    set(Resource::Msgqueue, 0)?;
    if !qemu {
        set(Resource::Data, MAX_MEMORY)?;
    }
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
fn restrict(program: &Path, reach: &Reach, serves: Option<&Path>) -> Result<Option<u32>> {
    use AccessFs::{Execute, IoctlDev, MakeReg, ReadDir, ReadFile, RemoveFile, ResolveUnix, Truncate, WriteFile};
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
    serves.into_iter().for_each(|p| allow(p, ResolveUnix.into()));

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

/// For a process that only keeps files in `dir`, before it has other threads: nothing else of this computer is within its reach, nor the
/// network.
pub fn stay_in(dir: &Path) -> Result<()> {
    use AccessFs::{MakeDir, MakeReg, ReadDir, ReadFile, Refer, RemoveDir, RemoveFile, Truncate, WriteFile};
    rustix::process::setrlimit(Resource::Core, Rlimit { current: Some(0), maximum: Some(0) })?;
    rustix::thread::set_no_new_privs(true)?;
    // One that does not exist yet is made inside the nearest one.
    let at = dir.ancestors().find(|p| p.is_dir()).unwrap_or(dir);
    let own = ReadFile | ReadDir | WriteFile | Truncate | MakeReg | MakeDir | RemoveFile | RemoveDir | Refer;
    // Before Linux 5.19 nothing can go from one folder to another, and a finished file does.
    let set = Ruleset::default().set_compatibility(CompatLevel::HardRequirement).handle_access(Refer).context("Landlock is older than Linux 5.19, or it is turned off");
    let walls = set.and_then(|s| {
        let s = s.set_compatibility(CompatLevel::BestEffort).handle_access(AccessFs::from_all(NEWEST))?;
        let s = s.handle_access(AccessNet::BindTcp | AccessNet::ConnectTcp)?.scope(Scope::from_all(NEWEST))?.create()?;
        s.add_rule(PathBeneath::new(PathFd::new(at)?, own))?.restrict_self()?;
        Ok(())
    });
    sys::filter_calls(false, false, false, false).context("the kernel does not filter system calls")?;
    walls
}

/// The same for one that stands between a machine and another program, with what it needs already open. `serves`: the socket to which it may
/// connect later, if any.
pub fn stay_with(reach: &Reach, serves: Option<&Path>, mode: super::Mode) -> Result<()> {
    if mode == super::Mode::Off {
        return Ok(());
    }
    limits(reach, false)?;
    rustix::thread::set_no_new_privs(true)?;
    let mut missing = vec![];
    match restrict(Path::new("/proc/self/exe"), reach, serves).context("Landlock")? {
        Some(v) if v >= ENOUGH => {}
        _ => missing.push("Landlock is older than Linux 6.2, or it is turned off".to_string()),
    }
    if let Err(e) = sys::filter_calls(false, false, serves.is_some(), false) {
        missing.push(format!("the kernel does not filter system calls: {e}"));
    }
    if !missing.is_empty() {
        let why = format!("it is not fully confined: {}", missing.join(". "));
        ensure!(mode != super::Mode::Required, "{why}");
        eprintln!("Warning: {why}");
    }
    Ok(())
}

/// Libraries and data of a program installed in a folder of its own.
fn beside(program: &Path) -> Vec<PathBuf> {
    let Some(dir) = std::fs::canonicalize(program).ok().and_then(|p| Some(p.parent()?.to_path_buf())) else { return vec![] };
    ["share", "../share", "../lib", "../lib64"].iter().map(|d| dir.join(d)).filter(|d| d.is_dir()).collect()
}
