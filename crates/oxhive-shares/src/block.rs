//! Drives of blocks: iSCSI and NVMe over TCP. Unlike a shared folder, here the file system is ours, and only one
//! node can have it mounted. It is ext4 with its protection against being mounted twice (MMP), which is written in the drive
//! itself, so another node that sees the same drive is refused by the kernel and not by an agreement.
//!
//! It runs in the process of each time (`mount.rs`), so whatever hangs here hangs alone.

use crate::proto::{Fault, Found, Holds, Result, Secret, What, Why};
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LABEL: &str = "oxhive";
/// Up to here a new drive is written whole, some 9 GiB at most.
const WHOLE: u64 = 4 << 40;
const MIB: u64 = 1 << 20;
const TOOLS: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

fn failed(m: impl Into<String>) -> Fault {
    Fault::new(Why::Failed, m)
}

fn tool(name: &str, args: &[&str]) -> Result<String> {
    let out = Command::new("/usr/bin/env").args(["-i", &format!("PATH={TOOLS}"), "LC_ALL=C", name]).args(args).stdin(Stdio::null()).output().map_err(|e| failed(format!("{name} could not begin: {e}")))?;
    match out.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Some(127) => Err(failed(format!("{name} is not installed on this node"))),
        _ => Err(failed(format!("{name}: {}", why(&String::from_utf8_lossy(&out.stderr))))),
    }
}

/// `iscsiadm` gives the reason in one line and then another one that only says that it failed.
fn why(said: &str) -> &str {
    let lines = || said.trim().lines();
    lines().find(|l| l.contains("reported error")).or(lines().last()).unwrap_or("it failed")
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn names(dir: impl AsRef<Path>) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect()
}

/// The session of iSCSI with a target. There can be one without drives, if its server was gone when it was left.
fn session(target: &str) -> Option<PathBuf> {
    Some(names("/sys/class/iscsi_session").into_iter().find(|(_, p)| read(p.join("targetname")).as_deref() == Some(target))?.1)
}

/// The devices that come with the same connection, each one with its number: a target can have several drives.
fn units(what: &What) -> Vec<(u64, PathBuf)> {
    match what {
        What::Iscsi { target, .. } => {
            let targets = session(target).into_iter().flat_map(|s| names(s.join("device"))).filter(|(n, _)| n.starts_with("target"));
            let units = targets.flat_map(|(_, t)| names(t)).filter(|(n, _)| n.matches(':').count() == 3);
            units.filter_map(|(n, u)| Some((n.rsplit(':').next()?.parse().ok()?, Path::new("/dev").join(&names(u.join("block")).first()?.0)))).collect()
        }
        What::Nvme { nqn, .. } => names("/sys/block").into_iter().filter(|(n, p)| {
            n.starts_with("nvme") && read(p.join("hidden")).as_deref() != Some("1") && read(p.join("device/subsysnqn")).as_ref() == Some(nqn)
        }).filter_map(|(n, p)| Some((read(p.join("nsid"))?.parse().ok()?, Path::new("/dev").join(n)))).collect(),
        _ => vec![],
    }
}

/// The device of a drive that is connected, by what the kernel says and not by its name.
pub fn device(what: &What) -> Option<PathBuf> {
    let number = match what {
        What::Iscsi { lun, .. } => u64::from(*lun),
        What::Nvme { space, .. } => u64::from(*space),
        _ => return None,
    };
    units(what).into_iter().find(|(n, _)| *n == number).map(|(_, d)| d)
}

/// The server that the kernel is connected to, which may not be the one of the name any more.
pub fn far(what: &What) -> Option<SocketAddr> {
    let (address, port) = match what {
        What::Iscsi { target, .. } => {
            let id = session(target)?.file_name()?.to_str()?.strip_prefix("session")?.to_string();
            let wire = names("/sys/class/iscsi_connection").into_iter().find(|(n, _)| n.strip_prefix("connection").and_then(|n| n.split(':').next()) == Some(&id))?.1;
            (read(wire.join("address"))?, read(wire.join("port"))?)
        }
        What::Nvme { nqn, .. } => {
            let all = read(controllers(nqn).first()?.join("address"))?;
            let get = |k: &str| all.split(',').find_map(|o| o.trim().strip_prefix(k)).map(String::from);
            (get("traddr=")?, get("trsvcid=")?)
        }
        _ => return None,
    };
    Some(SocketAddr::new(address.trim_matches(['[', ']']).parse().ok()?, port.parse().ok()?))
}

/// What the server told the kernel, that is, whether a flush is sent at all.
pub fn cache(dev: &Path) -> Option<bool> {
    match read(Path::new("/sys/class/block").join(dev.file_name()?).join("queue/write_cache"))?.as_str() {
        "write back" => Some(true),
        "write through" => Some(false),
        _ => None,
    }
}

/// Opens it for oneself, which the kernel refuses while it is mounted or part of something in any place.
fn alone(dev: &Path) -> std::io::Result<Option<File>> {
    match File::options().read(true).custom_flags(rustix::fs::OFlags::EXCL.bits() as i32).open(dev) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::BUSY.raw_os_error()) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Signs in and waits for the device. It is left alone if it was already there.
pub fn attach(what: &What, password: Option<&Secret>, theirs: SocketAddr) -> Result<PathBuf> {
    if let Some(d) = device(what) {
        return Ok(d);
    }
    match what {
        What::Iscsi { target, .. } if session(target).is_some() => {
            let s = session(target).unwrap_or_default();
            if read(s.join("state")).as_deref() != Some("LOGGED_IN") {
                return Err(Fault::new(Why::Absent, "this node still has a connection from before with that server, and it does not answer yet"));
            }
            let id = s.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("session")).unwrap_or_default().to_string();
            tool("iscsiadm", &["-m", "session", "-r", &id, "--rescan"])?;
        }
        What::Iscsi { target, user, .. } => {
            let portal = theirs.to_string();
            let node = |more: &[&str]| tool("iscsiadm", &[&["-m", "node", "-T", target, "-p", &portal], more].concat());
            let _ = node(&["-o", "delete"]);
            node(&["-o", "new"])?;
            // Without an end: with one, a pause of the network would become an error in the disks.
            for (k, v) in [("node.startup", "manual"), ("node.session.timeo.replacement_timeout", "-1")] {
                node(&["-o", "update", "-n", k, "-v", v])?;
            }
            if let (false, Some(p)) = (user.is_empty(), password) {
                chap(target, theirs, user, p)?;
            }
            node(&["--login"]).map_err(|e| {
                let _ = node(&["-o", "delete"]);
                let m = &e.message;
                if m.contains("authorization") || m.contains("24") && m.contains("login") {
                    failed("the server does not accept that user and password, or does not let this node in: its name there is the one in /etc/iscsi/initiatorname.iscsi")
                } else if m.contains("not found") || m.contains("19 -") {
                    failed(format!("the server does not have {target}"))
                } else {
                    e
                }
            })?;
        }
        What::Nvme { nqn, .. } => {
            // With a new one beside it, the drive of before would go on, with what was held in it.
            if controllers(nqn).iter().any(|p| read(p.join("state")).is_none_or(|s| s.starts_with("deleting"))) {
                return Err(Fault::new(Why::Absent, "the kernel of this node is still closing its connection from before with that server, which can take some minutes. Try again then"));
            }
            let ways = controllers(nqn);
            if !ways.is_empty() {
                // Connected, and without that drive: its server took it away, or gave it another identity, and the kernel looks at what
                // there is only when it is told.
                if !ways.iter().any(|p| read(p.join("state")).as_deref() == Some("live")) {
                    return Err(Fault::new(Why::Absent, "this node still has a connection from before with that server, and it does not answer yet"));
                }
                for p in ways {
                    std::fs::write(p.join("rescan_controller"), "1").map_err(|e| failed(format!("its drives could not be looked at again: {e}")))?;
                }
                return appears(what);
            }
            let line = format!("transport=tcp,traddr={},trsvcid={},nqn={nqn},hostnqn={},hostid={},ctrl_loss_tmo=-1,reconnect_delay=3,keep_alive_tmo=10", theirs.ip(), theirs.port(), host_nqn()?, host_id()?);
            let mut f = File::options().read(true).write(true).open("/dev/nvme-fabrics").map_err(|_| failed(NO_NVME))?;
            f.write_all(line.as_bytes()).map_err(|e| failed(match e.raw_os_error() {
                Some(22) if !Path::new("/sys/module/nvme_tcp").exists() => NO_NVME.to_string(),
                Some(22) => "the kernel of this node refuses that drive, and says why in the system log".to_string(),
                _ => format!("the server does not have that drive, or does not let this node in as {}: {e}", host_nqn().unwrap_or_default()),
            }))?;
        }
        _ => return Err(failed("it is not a drive of blocks")),
    }
    appears(what)
}

fn appears(what: &What) -> Result<PathBuf> {
    let since = Instant::now();
    loop {
        // Its node in /dev comes a moment later than the device.
        if let Some(d) = device(what).filter(|d| d.exists() && size(d).is_ok_and(|s| s > 0)) {
            return Ok(d);
        }
        if since.elapsed() > Duration::from_secs(10) {
            let _ = detach(what);
            return Err(failed("the server lets this node in, but there is no drive with that number"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// In the file that `iscsiadm` keeps for each target, which only root reads. As an argument, everybody would see it.
fn chap(target: &str, theirs: SocketAddr, user: &str, password: &Secret) -> Result<()> {
    let start = format!("{},{},", theirs.ip(), theirs.port());
    let found = ["/etc/iscsi/nodes", "/var/lib/iscsi/nodes"].iter().flat_map(|d| names(Path::new(d).join(target))).find(|(n, _)| n.starts_with(&start) || *n == start.trim_end_matches(','));
    let (_, mut path) = found.ok_or_else(|| failed("iscsiadm did not write down the drive"))?;
    if path.is_dir() {
        path = path.join("default");
    }
    let old = std::fs::read_to_string(&path).map_err(|e| failed(e.to_string()))?;
    let mut lines: Vec<String> = old.lines().filter(|l| !l.starts_with("node.session.auth.") && !l.starts_with("# END")).map(Into::into).collect();
    lines.extend(["node.session.auth.authmethod = CHAP".into(), format!("node.session.auth.username = {user}"), format!("node.session.auth.password = {}", password.0), "# END RECORD".into(), String::new()]);
    let new = path.with_extension("oxhive");
    let write = || {
        let mut f = File::options().create(true).truncate(true).write(true).mode(0o600).open(&new)?;
        f.write_all(lines.join("\n").as_bytes())?;
        std::fs::rename(&new, &path)
    };
    write().map_err(|e| failed(format!("the password could not be handed over: {e}")))
}

const NO_NVME: &str = "the kernel of this node does not have NVMe over TCP: the module nvme_tcp is missing or is not loaded";

/// The number that goes with that name. The kernel does not accept one of them with two different others, and has its own if none is given.
fn host_id() -> Result<String> {
    let name = host_nqn()?;
    let is_uuid = |t: &str| t.len() == 36 && t.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if let Some(id) = read("/etc/nvme/hostid").filter(|i| is_uuid(i) && Path::new("/etc/nvme/hostnqn").exists()) {
        return Ok(id);
    }
    if let Some(id) = name.rsplit(':').next().filter(|i| is_uuid(i)) {
        return Ok(id.into());
    }
    let n = [0u8, 1].map(|s| format!("{:016x}", seal_of(&[name.as_bytes(), &[s]].concat())));
    let h = n.concat();
    Ok(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

/// The name of this node for the servers of NVMe. The usual file, if somebody made it.
fn host_nqn() -> Result<String> {
    if let Some(n) = read("/etc/nvme/hostnqn").filter(|n| n.starts_with("nqn.") && !n.contains(',')) {
        return Ok(n);
    }
    let id = read("/etc/machine-id").filter(|i| i.len() == 32).ok_or_else(|| failed("this node has no /etc/machine-id"))?;
    // Not that number itself, which is not to be shown outside.
    let n = [0u64, 1].map(|s| seal_of(&[id.as_bytes(), &[s as u8]].concat()));
    let h = format!("{:016x}{:016x}", n[0], n[1]);
    Ok(format!("nqn.2014-08.org.nvmexpress:uuid:{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

/// Unmounted here, it can still be mounted in the private view of another process. If its device went away then, the kernel
/// would drop what is not written. A device that is in use anywhere cannot be opened for oneself.
pub fn released(what: &What, limit: Duration) -> Result<()> {
    let Some(dev) = device(what) else { return Ok(()) };
    let since = Instant::now();
    loop {
        match alone(&dev) {
            Ok(Some(f)) => return f.sync_all().map_err(|e| failed(format!("not everything could be written: {e}"))),
            Ok(None) => {}
            Err(e) => return Err(failed(format!("it cannot be known if somebody uses it: {e}"))),
        }
        if since.elapsed() > limit {
            let who = users(&dev);
            let who = if who.is_empty() { "something else in this node".into() } else { who.join(", ") };
            return Err(Fault::new(Why::Refused, format!("{who} still has it in use, and what it wrote could be lost. It stays connected")));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Who has a device: what is built on it, and the programs that see it mounted.
fn users(dev: &Path) -> Vec<String> {
    let Some(name) = dev.file_name() else { return vec![] };
    let sys = Path::new("/sys/class/block").join(name);
    let mut out: Vec<String> = names(sys.join("holders")).into_iter().map(|(n, _)| n).collect();
    let Some(number) = read(sys.join("dev")) else { return out };
    for (pid, p) in names("/proc").into_iter().filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit())) {
        if out.len() < 3 && read(p.join("mountinfo")).is_some_and(|m| m.lines().any(|l| l.split(' ').nth(2) == Some(&number))) {
            let comm: String = read(p.join("comm")).unwrap_or_default().chars().filter(|c| !c.is_control()).collect();
            out.push(format!("{comm} (process {pid})"));
        }
    }
    out
}

/// Whether another drive of the same target is in use here: they share the connection.
fn others_in_use(what: &What) -> bool {
    let mine = device(what);
    units(what).iter().any(|(_, d)| Some(d) != mine.as_ref() && matches!(alone(d), Ok(None)))
}

fn controllers(nqn: &str) -> Vec<PathBuf> {
    names("/sys/class/nvme").into_iter().map(|(_, p)| p).filter(|p| read(p.join("subsysnqn")).as_deref() == Some(nqn)).collect()
}

/// Only when nobody uses any of the drives that came with it.
pub fn detach(what: &What) -> Result<()> {
    if others_in_use(what) {
        return Ok(());
    }
    match what {
        What::Iscsi { target, .. } => {
            let out = tool("iscsiadm", &["-m", "node", "-T", target, "--logout"]);
            let _ = tool("iscsiadm", &["-m", "node", "-T", target, "-o", "delete"]);
            if device(what).is_some() { out.map(drop) } else { Ok(()) }
        }
        What::Nvme { nqn, .. } => {
            for p in controllers(nqn) {
                std::fs::write(p.join("delete_controller"), "1").map_err(|e| failed(format!("it could not be disconnected: {e}")))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The most that the kernel takes to notice that a server of NVMe left: twice the time after which it asks (`keep_alive_tmo`), and some more.
pub const NOTICE: Duration = Duration::from_secs(25);

/// Deleted while it still takes its server for alive, the kernel waits minutes for the last requests, and once it never ended. Once
/// it has noticed, it ends at once. One that answers has nothing to notice.
fn let_notice(ways: &[PathBuf], answers: bool) {
    let since = Instant::now();
    while !answers && since.elapsed() < NOTICE && ways.iter().any(|p| read(p.join("state")).as_deref() == Some("live")) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Its server is gone: what waits for it ends with an error. `iscsid` does not close a session while it tries to connect it again,
/// so without this the file system could never go away.
pub fn give_up(what: &What, answers: bool) -> Result<()> {
    let (stop, gone) = match what {
        What::Iscsi { .. } => match device(what).as_ref().and_then(|d| d.file_name()) {
            Some(n) => (vec![Path::new("/sys/class/block").join(n).join("device/delete")], vec![Path::new("/sys/class/block").join(n)]),
            None => return Ok(()),
        },
        // The kernel keeps what waits for a drive of NVMe for as long as it tries to connect again, and only this ends it, with an
        // error for whoever waits. It takes all the drives of that target, so not while another one is in use.
        What::Nvme { nqn, .. } if !others_in_use(what) => {
            let all = controllers(nqn);
            let_notice(&all, answers);
            (all.iter().map(|p| p.join("delete_controller")).collect(), all)
        }
        _ => return Ok(()),
    };
    // It can take minutes: the kernel first waits for the last requests, or for the connection that it was trying to make.
    std::thread::spawn(move || stop.iter().for_each(|p| drop(std::fs::write(p, "1"))));
    let since = Instant::now();
    while gone.iter().any(|p| p.exists()) && since.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// What the kernel has of a drive that is here, to ask later whether it let go of it: then its device may no longer be found.
pub fn traces(what: &What) -> Vec<PathBuf> {
    let fs = device(what).and_then(|d| Some(Path::new("/sys/fs/ext4").join(d.file_name()?)));
    let ways = if let What::Nvme { nqn, .. } = what && !others_in_use(what) { controllers(nqn) } else { vec![] };
    fs.into_iter().chain(ways).filter(|p| p.exists()).collect()
}

fn size(dev: &Path) -> std::io::Result<u64> {
    File::open(dev)?.seek(SeekFrom::End(0))
}

fn seal_of(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3))
}

/// The node that has it mounted, or that did not leave it well.
#[derive(Debug, PartialEq)]
pub struct Holder {
    pub node: String,
    /// For how many seconds the kernel will look at whether that node writes, before it mounts it.
    pub wait: u64,
}

/// Until the first zero. After it there can be the end of a longer name from before.
fn text(field: &[u8]) -> String {
    String::from_utf8_lossy(field.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
}

/// From the superblock of ext4: whether it is one of ours, and who had it.
pub fn superblock(dev: &File) -> std::io::Result<Option<Option<Holder>>> {
    let mut sb = [0u8; 1024];
    dev.read_exact_at(&mut sb, 1024)?;
    let u32_at = |at: usize| u32::from_le_bytes(sb[at..at + 4].try_into().unwrap());
    let label = text(&sb[0x78..0x88]);
    let mmp = u32_at(0x60) & 0x100 != 0;
    if sb[0x38..0x3a] != [0x53, 0xef] || label != LABEL || !mmp {
        return Ok(None);
    }
    let block = u64::from_le_bytes(sb[0x168..0x170].try_into().unwrap());
    let mut m = [0u8; 128];
    dev.read_exact_at(&mut m, block << (10 + u32_at(0x18).min(6)))?;
    let word = |at: usize| u32::from_le_bytes(m[at..at + 4].try_into().unwrap());
    // As the kernel does. A node with a slow network leaves a longer time there than the 5 seconds from the beginning.
    let half = |a: &[u8]| u64::from(u16::from_le_bytes([a[0], a[1]]));
    let every = half(&m[112..]).max(half(&sb[0x166..])).max(5);
    let wait = 2 * (2 * every + 1).min(every + 60);
    const CLEAN: u32 = 0xff4d_4d50;
    Ok(Some((word(0) == 0x004d_4d50 && word(4) != CLEAN).then(|| Holder { node: text(&m[16..80]), wait })))
}

/// Without the cache of this node, which could be from before another one wrote.
fn open(dev: &Path) -> std::io::Result<File> {
    let f = File::options().read(true).open(dev)?;
    let _ = rustix::fs::fadvise(&f, 0, None, rustix::fs::Advice::DontNeed);
    Ok(f)
}

/// What there is in it. It only reads.
pub fn examine(dev: &Path) -> Result<Found> {
    let look = || -> std::io::Result<Found> {
        let f = open(dev)?;
        let bytes = size(dev)?;
        let mut seen = bytes.to_le_bytes().to_vec();
        // Both ends, where everything has its marks, and some places in between.
        let mut at: Vec<(u64, u64)> = vec![(0, 4 * MIB), (bytes.saturating_sub(MIB), MIB)];
        at.extend((1..32).map(|i| (bytes / 32 * i / 4096 * 4096, 65536)));
        let mut empty = true;
        for (from, len) in at {
            let mut b = vec![0; len.min(bytes.saturating_sub(from)) as usize];
            f.read_exact_at(&mut b, from)?;
            empty &= b.iter().all(|b| *b == 0);
            seen.extend(b);
        }
        let holds = match superblock(&f)? {
            Some(holder) => Holds::Ours { wait: holder.as_ref().map_or(0, |h| h.wait), node: holder.map(|h| h.node) },
            None if empty => Holds::Nothing {},
            None => Holds::Other { what: signature(dev) },
        };
        Ok(Found { bytes, holds, cache: cache(dev), seal: format!("{:016x}", seal_of(&seen)) })
    };
    look().map_err(|e| failed(format!("it cannot be read: {e}")))
}

fn signature(dev: &Path) -> String {
    let out = tool("blkid", &["-p", "-o", "export", &dev.to_string_lossy()]).unwrap_or_default();
    let value = |k: &str| out.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(|v| v.chars().filter(|c| !c.is_control()).take(64).collect::<String>());
    match (value("TYPE"), value("PTTYPE"), value("LABEL")) {
        (Some(t), _, Some(l)) => format!("a file system or volume ({t}) called {l}"),
        (Some(t), _, None) => format!("a file system or volume ({t})"),
        (None, Some(t), _) => format!("a table of partitions ({t})"),
        _ => "something that is not known, but it is not empty".into(),
    }
}

/// The only thing here that erases. `seal` is the one that `examine` gave with what somebody saw and agreed to lose.
pub fn format(dev: &Path, seal: &str) -> Result<()> {
    let now = examine(dev)?;
    if now.seal != seal {
        return Err(Fault::new(Why::Refused, "what is in that drive changed since it was looked at: look again"));
    }
    if let Holds::Ours { node: Some(n), .. } = now.holds {
        return Err(Fault::new(Why::Refused, format!("the node {n} has it mounted, or did not leave it well")));
    }
    // There may be backups in it, a file for each piece of 1 MiB before it is compressed: some 300 KiB each in the disk of a system. With
    // room for one in each 128 KiB, its tables are 2 GiB in each TiB.
    // They are written now, so that the kernel has nothing to finish later. In a very large one that would take too long, and then
    // they stay as they are: the sums of the groups say which were never used, and it is mounted without that work.
    let later = if size(dev).map_err(|e| failed(e.to_string()))? > WHOLE { 1 } else { 0 };
    let how = format!("mmp_update_interval=5,lazy_itable_init={later},lazy_journal_init={later}");
    // It refuses by itself one that is in use here.
    tool("mkfs.ext4", &["-q", "-F", "-L", LABEL, "-m", "0", "-i", "131072", "-O", "has_journal,extent,64bit,metadata_csum,mmp", "-E", &how, &dev.to_string_lossy()]).map(drop)
}

/// Before mounting: whether it is ours to mount, and how long the kernel will look at whether another one writes there. It does,
/// whatever is said here.
pub fn may_mount(dev: &Path, take: bool) -> Result<u64> {
    let holder = open(dev).and_then(|f| superblock(&f)).map_err(|e| failed(format!("it cannot be read: {e}")))?;
    let me = rustix::system::uname().nodename().to_string_lossy().into_owned();
    match holder {
        None => Err(Fault::new(Why::Refused, "it was not prepared by Oxhive")),
        Some(Some(Holder { node: n, .. })) if n != me && !take => Err(Fault::new(Why::Refused, format!("the node {n} has it mounted, or did not leave it well. Make sure that {n} is off before using it from here"))),
        // Already mounted here in another view: it is the same one, and nobody waits.
        Some(Some(h)) => Ok(if matches!(alone(dev), Ok(None)) { 0 } else { h.wait }),
        Some(None) => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_only_for_a_connection_that_takes_its_server_for_alive() {
        let dir = std::env::temp_dir().join(format!("oxhive-notice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ways, state) = ([dir.clone()], |s: &str| std::fs::write(dir.join("state"), format!("{s}\n")).unwrap());
        let took = |answers| { let t = Instant::now(); let_notice(&ways, answers); t.elapsed() };
        state("live");
        assert!(took(true) < Duration::from_millis(90));
        std::thread::scope(|s| {
            s.spawn(|| { std::thread::sleep(Duration::from_millis(400)); state("connecting") });
            let t = took(false);
            assert!(t >= Duration::from_millis(300) && t < Duration::from_secs(10), "{t:?}");
        });
        assert!(took(false) < Duration::from_millis(90));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(took(false) < Duration::from_millis(90), "it is no longer there");
    }

    #[test]
    fn the_reason_is_not_the_last_line() {
        let said = "iscsiadm: Could not login to [iface: default].\niscsiadm: initiator reported error (24 - iSCSI login failed due to authorization failure)\niscsiadm: Could not log into all portals\n";
        assert!(why(said).contains("authorization"));
        assert_eq!(why("one\ntwo\n"), "two");
        assert_eq!(why(""), "it failed");
    }

    #[test]
    fn nothing_is_formatted_but_what_was_seen() {
        let path = std::env::temp_dir().join(format!("oxhive-shares-{}.img", std::process::id()));
        let f = File::options().create(true).truncate(true).read(true).write(true).open(&path).unwrap();
        f.set_len(64 * MIB).unwrap();
        let empty = examine(&path).unwrap();
        assert_eq!((empty.bytes, &empty.holds), (64 * MIB, &Holds::Nothing {}));
        // Something is written between the look and the yes.
        f.write_all_at(b"somebody's data", 2 * MIB).unwrap();
        assert!(format(&path, &empty.seal).unwrap_err().message.contains("changed"));
        let other = examine(&path).unwrap();
        assert!(matches!(&other.holds, Holds::Other { what } if what.contains("not empty")), "{other:?}");
        assert!(may_mount(&path, true).is_err());

        format(&path, &other.seal).unwrap();
        let ours = examine(&path).unwrap();
        assert_eq!(ours.holds, Holds::Ours { node: None, wait: 0 });
        may_mount(&path, false).unwrap();

        // As another node leaves it while it has it, or when it is switched off.
        let mut sb = [0; 1024];
        f.read_exact_at(&mut sb, 1024).unwrap();
        let at = u64::from_le_bytes(sb[0x168..0x170].try_into().unwrap()) << (10 + u32::from_le_bytes(sb[0x18..0x1c].try_into().unwrap()));
        f.write_all_at(&7u32.to_le_bytes(), at + 4).unwrap();
        // Over a longer name.
        f.write_all_at(&[b'x'; 64], at + 16).unwrap();
        f.write_all_at(b"node-b\0", at + 16).unwrap();
        let held = examine(&path).unwrap();
        assert_eq!(held.holds, Holds::Ours { node: Some("node-b".into()), wait: 22 });
        // After its network was slow, which is where the kernel waited 256 seconds.
        f.write_all_at(&68u16.to_le_bytes(), at + 112).unwrap();
        assert!(matches!(examine(&path).unwrap().holds, Holds::Ours { wait: 256, .. }));
        f.write_all_at(&5u16.to_le_bytes(), at + 112).unwrap();
        assert!(may_mount(&path, false).unwrap_err().message.contains("node-b"));
        may_mount(&path, true).unwrap();
        assert!(format(&path, &held.seal).unwrap_err().message.contains("node-b"));
        std::fs::remove_file(&path).unwrap();
    }
}
