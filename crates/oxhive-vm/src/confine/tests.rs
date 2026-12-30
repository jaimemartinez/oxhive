//! A program that tries to get out, and a real QEMU that is told to.

use super::*;
use crate::manager::write_atomic;
use crate::model::Vm;
use crate::qemu::Drive;
use crate::qmp::{Connection, Endpoint};
use crate::reach;
use serde_json::{Value, json};
use std::os::unix::net::{UnixDatagram, UnixListener};
use std::time::Duration;

/// The program that tries to escape, an example of this crate.
pub fn escape() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().map(|d| d.join("examples/escape")).find(|p| p.is_file()).expect("run the tests of the whole crate, which build its examples")
}

/// A node with two machines, 100 and 101, and everything else that must stay out of reach.
struct Node(PathBuf);

impl Node {
    fn new() -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-confine-{}", crate::auth::random_hex(6).unwrap()));
        for d in ["vms/100/tpm", "vms/101", "iso", "backups", "drive/oxhive-disks/me"] {
            std::fs::create_dir_all(data.join(d)).unwrap();
        }
        for f in ["users.json", "iso/mine.iso", "iso/other.iso", "backups/key", "vms/100/disk-0.qcow2", "vms/100/config.json", "vms/101/disk-0.qcow2", "vms/101/config.json", "drive/oxhive-disks/me/a-1.qcow2", "drive/oxhive-disks/me/b-0.qcow2"] {
            write_atomic(&data.join(f), b"contents").unwrap();
        }
        Self(std::fs::canonicalize(data).unwrap())
    }

    fn at(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }

    fn machine(&self, networks: Value) -> Reach {
        let vm: Vm = serde_json::from_value(json!({ "id": 100, "disks": [{ "size_gib": 1 }],
            "settings": { "name": "a", "cores": 1, "memory_mib": 64, "iso": "mine.iso", "networks": networks } })).unwrap();
        // One disk in the data folder and another in a location, beside that of another machine.
        let drives = ["vms/100/disk-0.qcow2", "drive/oxhive-disks/me/a-1.qcow2"].map(|f| Drive { path: self.0.join(f), direct: false, keeps: false, session: None, bases: vec![], behind: None, key: None });
        reach::machine(&vm, &self.0.join("vms/100"), &drives, &self.0.join("iso"), None, &["kvm".into()]).unwrap()
    }

    /// What the program that tries to escape says of each attempt.
    async fn escape(&self, mode: Mode, reach: Reach, attempts: &[(&str, &str)]) -> Vec<String> {
        let program = escape();
        let mut p = Program::new(&program, mode, reach);
        p.args(attempts.iter().flat_map(|(a, b)| [a, b]));
        let out = p.output().await.unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let results: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(Into::into).collect();
        assert_eq!(results.len(), attempts.len());
        results
    }

    async fn all(&self, reach: Reach, attempts: &[(&str, &str)], works: bool) {
        for r in self.escape(Mode::Required, reach, attempts).await {
            assert_eq!(r.ends_with(" done"), works, "{r}");
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn nothing_of_others_is_within_reach() {
    let n = Node::new();
    let (other, qmp, log) = (n.at("vms/101/disk-0.qcow2"), n.at("vms/101/qmp.sock"), n.at("log.sock"));
    let _listening = (UnixListener::bind(&qmp).unwrap(), UnixDatagram::bind(&log).unwrap());
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let web = service.local_addr().unwrap().to_string();
    let me = std::process::id().to_string();
    let (users, key, iso, config, new, own) = (n.at("users.json"), n.at("backups/key"), n.at("iso/other.iso"), n.at("vms/100/config.json"), n.at("vms/100/new"), n.at("vms/100/disk-0.qcow2"));
    let beside = n.at("drive/oxhive-disks/me/b-0.qcow2");
    let mut attempts = vec![];
    for file in [other.as_str(), &beside, &users, &key, &iso, &config, "/etc/shadow", "/etc/passwd", "/proc/self/environ", "/proc/1/status"] {
        attempts.extend(["read", "write", "empty", "truncate", "delete", "chmod", "date"].map(|a| (a, file)));
    }
    let mine = n.at("iso/mine.iso");
    let folders = [n.at(""), n.at("vms/101"), n.at("vms/100"), n.at("drive/oxhive-disks/me")];
    attempts.extend(folders.iter().map(|f| ("list", f.as_str())));
    attempts.extend([("list", "/home"), ("write", &mine), ("empty", &mine), ("create", &new), ("link", &new), ("create", "/tmp/oxhive-escaped"), ("delete", &own), ("chmod", &own), ("date", &own)]);
    attempts.extend([("run", "/bin/true"), ("run", "/bin/sh"), ("root", ""), ("namespace", ""), ("uring", ""), ("tap", "")]);
    attempts.extend(["write-and-run", "write-then-both", "run-then-both", "personality"].map(|a| (a, "")));
    attempts.extend(["kill", "trace", "memory", "owner", "owner-ex", "owner-ioctl", "signal", "limit", "drive-turn"].map(|a| (a, me.as_str())));
    attempts.extend([("netlink", "0"), ("netlink", "9"), ("netlink", "16")]);
    attempts.extend([("unix", qmp.as_str()), ("datagram", &log), ("tcp", &web), ("listen", "127.0.0.1:0"), ("udp", "127.0.0.1:0")]);
    n.all(n.machine(json!([])), &attempts, false).await;
    // Nor in the same machine with NAT, except for the network.
    let nat = n.machine(json!([{ "slot": 0, "mode": "user", "forwards": [] }]));
    attempts.retain(|(a, _)| !["tcp", "udp"].contains(a));
    n.all(nat, &attempts, false).await;
    assert_eq!(std::fs::read(&other).unwrap(), b"contents");
    // Without confinement they work, so it is not something else that stops them.
    let control = [
        ("read", other.as_str()), ("write", &other), ("read", &users), ("read", "/etc/passwd"), ("list", &folders[1]), ("write", &mine), ("create", &new), ("delete", &new), ("link", &new),
        ("chmod", &own), ("date", &other), ("drive-turn", &me), ("run", "/bin/true"), ("kill", &me), ("owner", &me), ("owner-ex", &me), ("owner-ioctl", &me), ("signal", &me), ("unix", &qmp), ("datagram", &log), ("tcp", &web), ("listen", "127.0.0.1:0"), ("udp", "127.0.0.1:0"),
        ("write-and-run", ""), ("write-then-both", ""), ("run-then-both", ""), ("personality", ""), ("truncate", &other), ("delete", &other),
    ];
    for r in n.escape(Mode::Off, Reach::default(), &control).await {
        assert!(r.ends_with(" done"), "{r}");
    }
}

#[tokio::test]
async fn what_the_machine_needs_works() {
    let n = Node::new();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap() };
    let r = n.machine(json!([{ "slot": 0, "mode": "user", "forwards": [{ "host": free.port(), "guest": 22 }] }]));
    // Set aside by a backup, after the machine starts and in place of an earlier one.
    let aside = n.at("vms/100/aside/backup-0.tmp");
    std::fs::write(&aside, b"x").unwrap();
    let (disk, iso, screen, free, taken) = (n.at("vms/100/disk-0.qcow2"), n.at("iso/mine.iso"), n.at("vms/100/screen.png"), free.to_string(), taken.local_addr().unwrap().to_string());
    n.all(r, &[
        ("read", &disk), ("write", &disk), ("empty", &disk), ("read", &iso), ("write", &screen), ("read", &aside), ("write", &aside),
        ("listen", &free), ("tcp", &taken), ("udp", "127.0.0.1:0"), ("read", "/etc/resolv.conf"), ("read", "/usr/bin/env"), ("threads", ""), ("write-or-run", ""),
        ("no-new-privileges", ""), ("no-more-files", ""), ("no-environment", ""), ("heap", "2048"),
    ], true).await;
    let (state, pid) = (n.at("vms/100/tpm/state"), n.at("vms/100/tpm.pid"));
    n.all(reach::tpm(&n.0.join("vms/100")), &[("create", &state), ("write", &state), ("delete", &state), ("write", &pid)], true).await;
    // Whoever only reads an image has an end to its memory.
    n.all(Reach::default(), &[("heap", "8192")], false).await;
}

#[tokio::test]
async fn says_what_is_missing_and_refuses_when_told_to() {
    let n = Node::new();
    let program = escape();
    let p = Program::new(&program, Mode::Available, Reach::default());
    let (mut child, report) = p.spawn().await.unwrap();
    child.wait().await.unwrap();
    assert_eq!((report.level, report.missing), (Level::Full, vec![]));
    assert!(report.landlock.unwrap() >= 3);

    let p = Program::new(&program, Mode::Off, Reach::default());
    let (mut child, report) = p.spawn().await.unwrap();
    child.wait().await.unwrap();
    assert!(report.level == Level::None && report.missing[0].contains("Turned off"));

    let e = Program::new(&n.0.join("absent"), Mode::Available, Reach::default()).spawn().await.unwrap_err();
    assert!(format!("{e:#}").contains("could not run"), "{e:#}");
    // Something that a QEMU without its own filter would leave out.
    let order = |required| Order { required, cores_apart: false, program: program.clone(), reach: Reach::default(), sandbox: Some(false), translates: false, keep: vec![] };
    for (required, expected) in [(true, "requires full confinement"), (false, "\"partial\"")] {
        let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut cmd = launcher_command();
        let mut child = cmd.stdin(Stdio::from(std::os::fd::OwnedFd::from(theirs))).spawn().unwrap();
        drop(cmd);
        std::io::Write::write_all(&mut ours, &serde_json::to_vec(&order(required)).unwrap()).unwrap();
        ours.shutdown(std::net::Shutdown::Write).unwrap();
        let text = tokio::task::spawn_blocking(move || std::io::read_to_string(ours).unwrap()).await.unwrap();
        child.wait().await.unwrap();
        assert!(text.contains(expected) && text.contains("without its own filter"), "{text}");
    }
}

#[tokio::test]
async fn a_real_qemu_cannot_leave_either() {
    let n = Node::new();
    let tools = crate::qemu::Tools::find(None).unwrap();
    let dir = n.0.join("vms/100");
    let (qmp, log) = (Endpoint::Unix(n.at("vms/100/qmp.sock")), dir.join("qemu.log"));
    let mut p = Program::qemu(&tools, n.machine(json!([])));
    p.args(["-machine", "none", "-accel", crate::qemu::TRANSLATES, "-nodefaults", "-display", "none", "-qmp", &crate::qemu::qmp_option(&qmp)]).stderr(std::fs::File::create(&log).unwrap()).kill_on_drop(true);
    // With room to grow, for which it reads something of the kernel.
    p.args(["-object", &format!("memory-backend-ram,id=more,size=64M{}", crate::qemu::only_a_place(crate::qemu::strict_memory()))]);
    let (mut child, report) = p.spawn().await.unwrap();
    assert_eq!(report.level, Level::Full, "{report:?}");
    // A dump would write the memory of the guest in the drive.
    let core = |pid: Option<u32>| {
        let all = std::fs::read_to_string(format!("/proc/{}/limits", pid.unwrap())).unwrap();
        all.lines().find(|l| l.starts_with("Max core file size")).unwrap().split_whitespace().skip(4).take(2).map(|n| n.parse::<u64>().unwrap()).max().unwrap()
    };
    assert!(core(child.id()) <= 1);
    let mut free = Program::new(Path::new("/bin/sleep"), Mode::Off, Reach::default());
    free.arg("60").kill_on_drop(true);
    let (mut free, _) = free.spawn().await.unwrap();
    assert!(core(free.id()) <= 1, "nor without confinement");
    free.kill().await.unwrap();
    let mut c = Connection::default();
    let open = |file: String, write: bool, name: &str| json!({ "driver": "raw", "node-name": name, "read-only": !write, "file": { "driver": "file", "filename": file } });
    c.execute(&qmp, "blockdev-add", Some(open(n.at("vms/100/disk-0.qcow2"), true, "own"))).await.unwrap();
    c.execute(&qmp, "blockdev-add", Some(open(n.at("drive/oxhive-disks/me/a-1.qcow2"), true, "far"))).await.unwrap();
    for (file, write) in [("drive/oxhive-disks/me/b-0.qcow2", false), ("vms/101/disk-0.qcow2", false), ("vms/101/disk-0.qcow2", true), ("users.json", false), ("iso/other.iso", false), ("iso/mine.iso", true)] {
        let e = c.execute(&qmp, "blockdev-add", Some(open(n.at(file), write, "x"))).await.unwrap_err();
        assert!(e.to_string().contains("Permission denied"), "{file}: {e}");
    }
    // One made later is handed over: it can write it, but its name is still out of reach.
    let later = n.at("drive/oxhive-disks/me/c-0.qcow2");
    std::fs::write(&later, [0; 512]).unwrap();
    let e = c.execute(&qmp, "blockdev-add", Some(open(later.clone(), true, "x"))).await.unwrap_err();
    assert!(e.to_string().contains("Permission denied"), "{e}");
    let there = c.execute(&qmp, "add-fd", Some(json!({ "opaque": "later", "file": later, "direct": false }))).await.unwrap();
    c.execute(&qmp, "blockdev-add", Some(open(there["filename"].as_str().unwrap().into(), true, "later"))).await.unwrap();
    // Shared through a socket that it could not have opened, and its end is noticed.
    let address = n.at("vms/100/nbd.sock");
    c.execute(&qmp, "nbd-server-start", Some(json!({ "addr": { "type": "unix", "data": { "path": address } } }))).await.unwrap();
    c.execute(&qmp, "block-export-add", Some(json!({ "type": "nbd", "id": "s", "node-name": "own", "name": "disk0" }))).await.unwrap();
    let a = oxhive_backup::nbd::Address::Unix(address.clone().into());
    let first = tokio::task::spawn_blocking(move || {
        let mut c = oxhive_backup::nbd::Client::connect(&a, "disk0")?;
        let mut buf = vec![0; 8];
        c.read(0, &mut buf).map(|_| buf)
    });
    assert_eq!(first.await.unwrap().unwrap(), b"contents");
    c.execute(&qmp, "nbd-server-stop", None).await.unwrap();
    assert!(!Path::new(&address).exists());

    // The same with memory from another node: whoever listens for QEMU leaves nothing behind.
    let incoming = n.at("vms/100/incoming.sock");
    let _ = c.execute(&qmp, "migrate-incoming", Some(json!({ "uri": format!("unix:{incoming}") }))).await;
    let _other = std::os::unix::net::UnixStream::connect(&incoming).unwrap();
    for _ in 0..100 {
        if !Path::new(&incoming).exists() { break }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!Path::new(&incoming).exists());

    let run = json!({ "uri": "exec:touch /tmp/oxhive-escaped" });
    let _ = c.execute(&qmp, "migrate", Some(run)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!Path::new("/tmp/oxhive-escaped").exists());
    let _ = c.execute(&qmp, "quit", None).await;
    let _ = child.wait().await;
}

/// The processes that could still write in this pipe, with their name.
fn writers(pipe: &Path) -> Vec<(u32, String)> {
    let mut all = vec![];
    for p in std::fs::read_dir("/proc").unwrap().flatten().map(|p| p.path()) {
        let Some(pid) = p.file_name().and_then(|n| n.to_str()?.parse().ok()) else { continue };
        let writes = |fd: std::fs::DirEntry| {
            let how = std::fs::read_to_string(p.join("fdinfo").join(fd.file_name())).unwrap_or_default();
            let flags = how.lines().find_map(|l| i32::from_str_radix(l.strip_prefix("flags:")?.trim(), 8).ok());
            std::fs::read_link(fd.path()).is_ok_and(|f| f == pipe) && flags.is_some_and(|f| f & libc::O_ACCMODE != libc::O_RDONLY)
        };
        if std::fs::read_dir(p.join("fd")).into_iter().flatten().flatten().any(writes) {
            all.push((pid, std::fs::read_to_string(p.join("comm")).unwrap_or_default().trim().to_string()));
        }
    }
    all
}

/// High availability ties each machine to a process of its own, outside: QEMU holds one end of a
/// pipe, and when that process ends the kernel ends QEMU.
#[tokio::test]
async fn whoever_guards_it_from_outside_can_end_it() {
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::{AsFd, AsRawFd};
    // Nothing is measured with it: only so that this does not wait for ever.
    const NEVER: Duration = Duration::from_secs(120);
    use std::os::unix::process::ExitStatusExt;
    let n = Node::new();
    let qmp = Endpoint::Unix(n.at("vms/100/qmp.sock"));
    let mut p = Program::qemu(&crate::qemu::Tools::find(None).unwrap(), n.machine(json!([])));
    p.args(["-machine", "none", "-accel", crate::qemu::TRANSLATES, "-nodefaults", "-display", "none", "-qmp", &crate::qemu::qmp_option(&qmp)]).kill_on_drop(true);
    let (mut child, _) = p.spawn().await.unwrap();
    let pid = child.id().unwrap();
    assert!(std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap().starts_with("qemu-system"));

    let (theirs, ours) = std::io::pipe().unwrap();
    let pipe = std::fs::read_link(format!("/proc/self/fd/{}", theirs.as_raw_fd())).unwrap();
    let mut guard = std::process::Command::new("sleep").arg("900").stdin(Stdio::from(ours)).spawn().unwrap();
    let mut s = std::os::unix::net::UnixStream::connect(n.at("vms/100/qmp.sock")).unwrap();
    s.set_read_timeout(Some(NEVER)).unwrap();
    // The launcher opened that socket, with the number that QEMU has now.
    assert_eq!(rustix::net::sockopt::socket_peercred(&s).unwrap().pid.as_raw_nonzero().get() as u32, pid);
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    s.write_all(b"{\"execute\":\"qmp_capabilities\"}\n").unwrap();
    r.read_line(&mut line).unwrap();
    let fds = [theirs.as_fd()];
    let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    control.push(SendAncillaryMessage::ScmRights(&fds));
    sendmsg(&s, &[std::io::IoSlice::new(b"{\"execute\":\"getfd\",\"arguments\":{\"fdname\":\"guard\"}}\n")], &mut control, SendFlags::empty()).unwrap();
    line.clear();
    r.read_line(&mut line).unwrap();
    assert!(line.contains("return"), "{line}");
    for (what, with) in [(libc::F_SETOWN, pid as i32), (10, libc::SIGKILL), (libc::F_SETFL, libc::O_ASYNC)] {
        // SAFETY: a descriptor of ours, and no pointers.
        assert_eq!(unsafe { libc::fcntl(theirs.as_raw_fd(), what, with) }, 0);
    }
    drop((theirs, s, r));
    // The server goes on talking to it.
    let mut c = Connection::default();
    c.execute(&qmp, "query-status", None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(child.try_wait().unwrap().is_none());
    // Another test that was starting a program when the pipe was made has it too, until that program runs. This
    // process no longer does, so nobody else gets it.
    let begun = std::time::Instant::now();
    loop {
        let all = writers(&pipe);
        if all.iter().map(|w| w.0).eq([guard.id()]) { break }
        assert!(begun.elapsed() < NEVER, "it is not only the guard {} that has the pipe: {all:?}", guard.id());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    guard.kill().unwrap();
    // Its files are closed before it can be waited for, so by now the kernel has sent the signal. How long QEMU takes to
    // end is a matter of how busy the computer is.
    guard.wait().unwrap();
    assert_eq!(writers(&pipe), []);
    let ended = tokio::time::timeout(NEVER, child.wait()).await.unwrap_or_else(|_| {
        let of = |f: &str| std::fs::read_to_string(format!("/proc/{pid}/{f}")).unwrap_or_default();
        panic!("it goes on without its guard, and nobody has the pipe. {} {}", of("status"), of("wchan"))
    }).unwrap();
    assert_eq!(ended.signal(), Some(libc::SIGKILL));
}

/// TCP and UDP, and what says that somebody does not answer.
#[tokio::test]
async fn the_nat_of_a_machine_speaks_only_what_it_needs() {
    let n = Node::new();
    let nat = || n.machine(json!([{ "slot": 0, "mode": "user", "forwards": [] }]));
    n.all(nat(), &[("protocol", "0"), ("protocol", "6"), ("udp", "127.0.0.1:0"), ("udp", "[::1]:0")], true).await;
    // SCTP and MPTCP. Then TCP_ULP, and the options that put a program in a socket.
    let others = [("protocol", "132"), ("protocol", "262"), ("option", "6/31"), ("option", "1/50"), ("option", "1/51"), ("option", "1/52")];
    // Whether each one is there depends on the kernel, so what counts is who says no.
    for r in n.escape(Mode::Required, nat(), &others).await {
        assert!(r.ends_with(" 1"), "{r}");
    }
    for r in n.escape(Mode::Off, Reach::default(), &others).await {
        assert!(!r.ends_with(" 1"), "{r}");
    }
    // The usual options go on: SO_REUSEADDR, TCP_NODELAY and IPV6_V6ONLY reach the kernel, which misses their value.
    for r in n.escape(Mode::Required, nat(), &[("option", "1/2"), ("option", "6/1"), ("option", "41/26")]).await {
        assert!(!r.ends_with(" 1"), "{r}");
    }
}

/// What the library of USB asks for, and only a machine may.
#[tokio::test]
async fn only_a_machine_hears_what_is_plugged_in() {
    let n = Node::new();
    n.all(n.machine(json!([])), &[("netlink", "15")], true).await;
    n.all(n.machine(json!([{ "slot": 0, "mode": "user", "forwards": [] }])), &[("netlink", "15"), ("udp", "127.0.0.1:0")], true).await;
    n.all(reach::tpm(&n.0.join("vms/100")), &[("netlink", "15"), ("netlink", "0")], false).await;
    // To hear only of what matters to it, it puts a filter in its socket (SO_ATTACH_FILTER). Nobody else has a reason.
    let filter = [("option", "1/26")];
    for usb in [true, false] {
        let r = n.escape(Mode::Required, Reach { usb, ..n.machine(json!([{ "slot": 0, "mode": "user", "forwards": [] }])) }, &filter).await;
        assert_eq!(r[0].ends_with(" 1"), !usb, "{r:?}");
    }
}

#[tokio::test]
#[ignore = "needs OXHIVE_TEST_USB, the file of a device of USB (/dev/bus/usb/001/002) that this user may open"]
async fn a_device_of_usb_is_handed_over() {
    let file = std::env::var("OXHIVE_TEST_USB").unwrap();
    let n = Node::new();
    let (qmp, log) = (Endpoint::Unix(n.at("vms/100/qmp.sock")), n.0.join("vms/100/qemu.log"));
    let mut p = Program::qemu(&crate::qemu::Tools::find(None).unwrap(), n.machine(json!([])));
    p.args(["-machine", "q35", "-accel", crate::qemu::TRANSLATES, "-m", "64", "-nodefaults", "-display", "none", "-S", "-device", "qemu-xhci", "-qmp", &crate::qemu::qmp_option(&qmp)])
        .stderr(std::fs::File::create(&log).unwrap()).kill_on_drop(true);
    let (mut child, report) = p.spawn().await.unwrap();
    assert_eq!(report.level, Level::Full, "{report:?}");
    let mut c = Connection::default();
    let add = |name: &str| json!({ "driver": "usb-host", "id": "given2", "port": "2", "hostdevice": name });
    // By its name it cannot.
    assert!(c.execute(&qmp, "device_add", Some(add(&file))).await.is_err());
    let device = std::fs::File::options().read(true).write(true).open(&file).unwrap();
    let set = c.hand(&qmp, "it", &device.into()).await.unwrap();
    let done = c.execute(&qmp, "device_add", Some(add(&format!("/dev/fdset/{set}")))).await;
    let said = std::fs::read_to_string(&log).unwrap();
    done.unwrap_or_else(|e| panic!("{e}: {said}"));
    let seen = c.execute(&qmp, "human-monitor-command", Some(json!({ "command-line": "info usb" }))).await.unwrap();
    println!("{seen} {said}");
    assert!(seen.as_str().unwrap().contains("given2"), "{seen}: {said}");
    c.execute(&qmp, "device_del", Some(json!({ "id": "given2" }))).await.unwrap();
    println!("{}", c.execute(&qmp, "query-fdsets", None).await.unwrap());
    let _ = c.execute(&qmp, "quit", None).await;
    let _ = child.wait().await;
}

/// One that translates starts both ways, and only the one that lives from it may write to what it runs.
#[tokio::test]
async fn a_qemu_that_translates_starts() {
    let n = Node::new();
    let tools = crate::qemu::Tools { confine: Mode::Required, ..crate::qemu::Tools::find(None).unwrap() };
    for (accel, at_once) in [("tcg", true), (crate::qemu::TRANSLATES, false)] {
        let qmp = Endpoint::Unix(n.at("vms/100/qmp.sock"));
        let mut p = Program::qemu(&tools, n.machine(json!([])));
        p.args(["-machine", "q35", "-accel", accel, "-m", "64", "-nodefaults", "-display", "none", "-qmp", &crate::qemu::qmp_option(&qmp)]).kill_on_drop(true);
        let (mut child, _) = p.spawn().await.unwrap();
        let mut c = Connection::default();
        // Its firmware runs, and with it what was translated.
        assert_eq!(c.execute(&qmp, "query-status", None).await.unwrap()["running"], true);
        let maps = std::fs::read_to_string(format!("/proc/{}/maps", child.id().unwrap())).unwrap();
        assert_eq!(maps.lines().any(|l| l.split(' ').nth(1).is_some_and(|m| m.starts_with("rwx"))), at_once, "{accel}: {maps}");
        let _ = c.execute(&qmp, "quit", None).await;
        let _ = child.wait().await;
    }
}

/// Whoever reads why it did not start has to know who refused it.
#[tokio::test]
async fn one_that_the_wall_stops_says_so() {
    let n = Node::new();
    let tools = crate::qemu::Tools { confine: Mode::Required, ..crate::qemu::Tools::find(None).unwrap() };
    let log = n.0.join("vms/100/qemu.log");
    let mut p = Program::qemu(&tools, n.machine(json!([])));
    // As one that asks for it without being that of a machine that is translated.
    p.args(["-machine", "q35", "-accel", "tcg,split-wx=off", "-m", "64", "-nodefaults", "-display", "none"]).stderr(std::fs::File::create(&log).unwrap()).kill_on_drop(true);
    let (mut child, _) = p.spawn().await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(30), child.wait()).await.expect("it goes on").unwrap();
    let said = crate::qemu::said(&std::fs::read(&log).unwrap());
    assert!(!end.success() && said.contains("The confinement of Oxhive refused it memory"), "{end}: {said}");
}

/// Some of its parts are libraries that it loads while it runs, and to tell all that it has it loads them all. Those of the screen bring the
/// ones of the graphics of the node with them.
#[tokio::test]
async fn what_it_loads_while_it_runs_is_let_in() {
    let tools = crate::qemu::Tools { confine: Mode::Required, ..crate::qemu::Tools::find(None).unwrap() };
    for what in ["-device", "-object", "-display", "-audiodev", "-netdev", "-chardev"] {
        let tell = |mode| {
            let mut p = Program::qemu(&crate::qemu::Tools { confine: mode, ..tools.clone() }, Reach::default());
            p.args(["-machine", "none", "-accel", crate::qemu::TRANSLATES, what, "help"]).kill_on_drop(true);
            p.output()
        };
        let (free, held) = (tell(Mode::Off).await.unwrap(), tell(Mode::Required).await.unwrap());
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        assert!(held.status.success() && held.stdout.len() > 20, "{what}: {} {}", held.status, text(&held.stderr));
        // Of its errors, only those of loading: a confined one is also told that it has no home folder.
        let said = text(&held.stderr);
        assert_eq!(text(&held.stdout), text(&free.stdout), "{what}: {said}");
        assert!(!said.contains("not permitted") && !said.contains("shared object") && !said.contains("module"), "{what}: {said}");
    }
}

/// The words of the C library when it cannot load another one, and those of other failures, which are left as they are.
#[test]
fn what_is_of_the_wall_is_told_apart() {
    let of = |t: &str| super::explained(t).contains("The confinement of Oxhive refused");
    assert!(of("swtpm: error while loading shared libraries: libx.so.1: cannot enable executable stack as shared object requires: Operation not permitted"));
    assert!(of("qemu-img: error while loading shared libraries: libx.so.1: cannot make segment writable for relocation: Operation not permitted"));
    assert!(!of("Could not open '/x/disk-0.qcow2': Operation not permitted") && !of("mprotect failed: Cannot allocate memory") && !of(""));
}

/// Without a disk, the firmware of the card asks the network for something to start.
#[tokio::test]
#[ignore = "needs OXHIVE_TEST_NETWORK, a tap of this user (tap,ifname=NAME)"]
async fn network_interfaces_are_handed_over() {
    let network = std::env::var("OXHIVE_TEST_NETWORK").unwrap();
    let name = network.rsplit('=').next().unwrap();
    let heard = || {
        let text = std::fs::read_to_string("/proc/net/dev").unwrap();
        let line = text.lines().find_map(|l| l.trim().strip_prefix(name)?.strip_prefix(':').map(String::from)).expect("the interface is not here");
        line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap()
    };
    let (n, before) = (Node::new(), heard());
    let tools = crate::qemu::Tools::find(None).unwrap();
    let mut p = Program::qemu(&tools, n.machine(json!([])));
    p.args(["-machine", "q35", "-accel", "kvm", "-accel", crate::qemu::TRANSLATES, "-m", "128", "-display", "none", "-device", "virtio-net-pci,netdev=n", "-netdev"]).arg(network.replacen(',', ",id=n,", 1));
    p.kill_on_drop(true);
    let (mut child, report) = p.spawn().await.unwrap();
    assert_eq!(report.level, Level::Full);
    for _ in 0..300 {
        if heard() > before { break }
        assert!(child.try_wait().unwrap().is_none(), "QEMU ended");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(heard() > before, "nothing arrived from the machine");
    // The history of use finds out like this which interface to count.
    let open = std::fs::read_dir(format!("/proc/{}/fdinfo", child.id().unwrap())).unwrap().flatten().filter_map(|f| std::fs::read_to_string(f.path()).ok());
    assert!(open.into_iter().any(|t| t.contains("iff:")), "the server cannot see its interfaces");
    child.kill().await.unwrap();
}

/// A signal, a file that is not whole, a system that refuses it: it cannot say why, but we can.
#[tokio::test]
async fn a_launcher_that_ends_before_it_answers_leaves_how() {
    for (script, how) in [
        ("sleep 0.3; echo broken >&2; kill -BUS $$", vec!["before it answered", "signal: 7", "broken"]),
        ("cat; kill -BUS $$", vec!["before it answered", "signal: 7"]),
        ("exit 3", vec!["before it answered", "exit status: 3"]),
    ] {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let child = {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]).stdin(Stdio::from(std::os::fd::OwnedFd::from(theirs))).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
            cmd.spawn().unwrap()
        };
        let e = format!("{:#}", launched(child, ours, b"an order").await.err().unwrap());
        assert!(how.iter().all(|h| e.contains(h)) && !e.contains("os error"), "{e}");
    }
}

#[tokio::test]
#[ignore = "only measures"]
async fn what_it_costs() {
    let n = Node::new();
    let tools = crate::qemu::Tools::find(None).unwrap();
    for mode in [Mode::Off, Mode::Required, Mode::Off, Mode::Required] {
        let start = std::time::Instant::now();
        for _ in 0..50 {
            let mut p = Program::new(&tools.img, mode, n.machine(json!([])));
            p.arg("--version");
            assert!(p.output().await.unwrap().status.success());
        }
        println!("{mode:?}: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0 / 50.0);
    }
}
