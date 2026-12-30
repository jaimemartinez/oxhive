//! What runs in the guard. It has a single thread and hardly any memory, and after `ready` it
//! only wakes up to be asked something: what matters is done by the kernel.

use super::{Ask, Told};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, IoSlice, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

/// From `asm-generic/fcntl.h`: `libc` does not have them for every system.
const F_SETSIG: libc::c_int = 10;
const F_GETSIG: libc::c_int = 11;

fn ok(r: libc::c_int) -> std::io::Result<libc::c_int> {
    if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(r) }
}

pub fn now() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` outlives the call. With this clock it cannot fail.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) };
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

/// Kills this very process at an instant. The kernel does it, also if it is stopped.
struct Fuse(libc::timer_t);

impl Fuse {
    fn new() -> Result<Self> {
        // SAFETY: all zeros is a valid sigevent, and both outlive the call.
        unsafe {
            let mut e: libc::sigevent = std::mem::zeroed();
            (e.sigev_notify, e.sigev_signo) = (libc::SIGEV_SIGNAL, libc::SIGKILL);
            let mut t: libc::timer_t = std::mem::zeroed();
            ok(libc::timer_create(libc::CLOCK_BOOTTIME, &mut e, &mut t)).context("no timers")?;
            Ok(Self(t))
        }
    }

    /// Zero puts it out.
    fn set(&self, until: u64) -> Result<()> {
        let at = libc::timespec { tv_sec: (until / 1000) as _, tv_nsec: (until % 1000 * 1_000_000) as _ };
        let spec = libc::itimerspec { it_interval: libc::timespec { tv_sec: 0, tv_nsec: 0 }, it_value: at };
        // SAFETY: the timer is ours and `spec` outlives the call.
        ok(unsafe { libc::timer_settime(self.0, libc::TIMER_ABSTIME, &spec, std::ptr::null_mut()) }).context("cannot set the timer")?;
        Ok(())
    }
}

fn fcntl(fd: &OwnedFd, cmd: libc::c_int, arg: libc::c_int) -> std::io::Result<libc::c_int> {
    // SAFETY: the descriptor is ours, and none of the commands used here takes a pointer.
    ok(unsafe { libc::fcntl(fd.as_raw_fd(), cmd, arg) })
}

/// The pipe whose end QEMU holds.
struct Leash {
    /// The same open file that QEMU has: what is set here counts for both.
    theirs: OwnedFd,
    _ours: OwnedFd,
}

impl Leash {
    fn new() -> Result<Self> {
        let mut fds: [RawFd; 2] = [0; 2];
        // SAFETY: there is room for two, and once it succeeds they are only ours.
        unsafe {
            ok(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC))?;
            Ok(Self { theirs: OwnedFd::from_raw_fd(fds[0]), _ours: OwnedFd::from_raw_fd(fds[1]) })
        }
    }

    /// From here on, if this process ends, `pid` does.
    fn tie(&self, pid: u32) -> Result<()> {
        let f = &self.theirs;
        fcntl(f, libc::F_SETOWN, pid as _)?;
        fcntl(f, F_SETSIG, libc::SIGKILL)?;
        let flags = fcntl(f, libc::F_GETFL, 0)?;
        fcntl(f, libc::F_SETFL, flags | libc::O_ASYNC)?;
        let set = fcntl(f, libc::F_GETOWN, 0)? == pid as i32 && fcntl(f, F_GETSIG, 0)? == libc::SIGKILL && fcntl(f, libc::F_GETFL, 0)? & libc::O_ASYNC != 0;
        ensure!(set, "the kernel did not tie the machine to its guard");
        Ok(())
    }

    fn untie(&self) -> Result<()> {
        let flags = fcntl(&self.theirs, libc::F_GETFL, 0)?;
        fcntl(&self.theirs, libc::F_SETFL, flags & !libc::O_ASYNC)?;
        ensure!(fcntl(&self.theirs, libc::F_GETFL, 0)? & libc::O_ASYNC == 0, "the kernel did not let the machine go");
        Ok(())
    }
}

/// Of the process at the other end of a socket: its number and its user.
fn peer(s: &UnixStream) -> Result<(u32, u32)> {
    // SAFETY: plain data, with its size, which outlives the call.
    unsafe {
        let mut c: libc::ucred = std::mem::zeroed();
        let mut len = size_of::<libc::ucred>() as libc::socklen_t;
        ok(libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &mut len))?;
        Ok((c.pid as u32, c.uid))
    }
}

/// `text`, together with an open file.
pub fn send_with(s: &UnixStream, text: &[u8], fd: RawFd) -> Result<()> {
    let io = [IoSlice::new(text)];
    // SAFETY: the buffer has room and alignment for one header with one descriptor, and
    // everything it points at outlives the call.
    unsafe {
        let mut space = [0u64; 4];
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen) = (io.as_ptr() as *mut _, 1);
        (m.msg_control, m.msg_controllen) = (space.as_mut_ptr().cast(), libc::CMSG_SPACE(size_of::<RawFd>() as _) as _);
        let c = libc::CMSG_FIRSTHDR(&m);
        ((*c).cmsg_level, (*c).cmsg_type, (*c).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(size_of::<RawFd>() as _) as _);
        libc::CMSG_DATA(c).cast::<RawFd>().write_unaligned(fd);
        let sent = libc::sendmsg(s.as_raw_fd(), &m, libc::MSG_NOSIGNAL);
        ensure!(sent == text.len() as isize, "could not hand over the pipe: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// The next message of QEMU that is what is waited for. It also tells its events, and the answers to
/// questions of somebody who left before having them.
fn until(r: &mut impl BufRead, wanted: impl Fn(&Value) -> bool) -> Result<Value> {
    loop {
        let mut line = String::new();
        ensure!(r.read_line(&mut line)? > 0, "QEMU closed the connection");
        let v: Value = serde_json::from_str(&line)?;
        if wanted(&v) {
            return Ok(v);
        }
    }
}

/// With an open file, if there is one.
fn ask_qemu(mut s: &UnixStream, r: &mut impl BufRead, cmd: &str, with: Option<(Value, RawFd)>) -> Result<Value> {
    let mut b = [0; 8];
    getrandom::fill(&mut b).ok().context("there are no random numbers")?;
    let id = format!("guard-{:x}", u64::from_ne_bytes(b));
    let mut order = json!({ "execute": cmd, "id": id });
    match with {
        Some((args, fd)) => {
            order["arguments"] = args;
            send_with(s, format!("{order}\n").as_bytes(), fd)?;
        }
        None => s.write_all(format!("{order}\n").as_bytes())?,
    }
    let mut v = until(r, |v| v["id"] == id)?;
    ensure!(v.get("error").is_none(), "QEMU: {}", v["error"]["desc"]);
    Ok(v["return"].take())
}

fn hand_over(name: &str, pid: u32, leash: &Leash) -> Result<()> {
    let s = UnixStream::connect("qmp.sock").context("QEMU does not listen")?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    ensure!(peer(&s)?.0 == pid, "another process answers in the place of QEMU");
    let mut r = BufReader::new(s.try_clone()?);
    until(&mut r, |v| v.get("QMP").is_some())?;
    ask_qemu(&s, &mut r, "qmp_capabilities", None)?;
    ensure!(ask_qemu(&s, &mut r, "query-name", None)?["name"] == name, "that is another machine");
    // Kept by QEMU until it ends, or until another guard hands over its own.
    ask_qemu(&s, &mut r, "getfd", Some((json!({ "fdname": "oxhive-guard" }), leash.theirs.as_raw_fd())))?;
    Ok(())
}

/// What keeps the TPM of the machine writes beside its disks, so it ends with it. `None` if there is none.
fn hand_over_tpm(leash: &Leash) -> Result<Option<u32>> {
    let mut s = match UnixStream::connect(crate::tpm::ASKS) {
        Ok(s) => s,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => return Ok(None),
        Err(e) => return Err(e).context("what keeps the TPM does not listen"),
    };
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (pid, user) = peer(&s)?;
    // SAFETY: no preconditions.
    ensure!(user == unsafe { libc::geteuid() }, "another user keeps the TPM");
    send_with(&s, crate::tpm::keeper::TIE, leash.theirs.as_raw_fd())?;
    let mut b = [0];
    s.read_exact(&mut b).context("what keeps the TPM does not answer")?;
    ensure!(b == crate::tpm::keeper::YES, "what keeps the TPM does not take the pipe");
    Ok(Some(pid))
}

/// What it did and why, so that it is known afterwards. Nothing depends on it, and nothing is written each time that it is renewed.
struct Notes(Option<std::fs::File>);

impl Notes {
    fn open() -> Self {
        let small = std::fs::metadata(super::LOG).is_ok_and(|m| m.len() < 64 << 10);
        Self(std::fs::File::options().create(true).append(small).write(true).truncate(!small).open(super::LOG).ok())
    }

    fn add(&mut self, text: &str) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let s = t.as_secs();
        let line = format!("{:02}:{:02}:{:02}.{:03} UTC, guard {}: {text}\n", s / 3600 % 24, s / 60 % 60, s % 60, t.subsec_millis(), std::process::id());
        if let Some(f) = &mut self.0 {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// How long before the deadline it is written that it is about to pass. At the deadline itself the kernel ends this process.
const LAST_WORD: u64 = 200;

struct Guard {
    pid: u32,
    until: u64,
    /// When it was given that deadline.
    renewed: u64,
    /// It is written already that this deadline is about to pass.
    warned: bool,
    notes: Notes,
    fuse: Fuse,
    leash: Leash,
    /// That of what keeps its TPM.
    tpm: Option<Leash>,
    listener: UnixListener,
    /// Readable once QEMU ends.
    qemu: OwnedFd,
}

impl Guard {
    fn new(name: &str, pid: u32, until: u64) -> Result<Self> {
        // SAFETY: it only gives back a new descriptor, or an error.
        let qemu = unsafe { OwnedFd::from_raw_fd(ok(libc::syscall(libc::SYS_pidfd_open, pid, 0) as _).context("QEMU is not there")?) };
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))?;
        ensure!(comm.starts_with("qemu-system"), "process {pid} is not QEMU");
        let fuse = Fuse::new()?;
        let leash = Leash::new()?;
        hand_over(name, pid, &leash)?;
        let tpm = Leash::new()?;
        let keeper = hand_over_tpm(&tpm)?;
        // A guard that ended without cleaning leaves its own.
        let _ = std::fs::remove_file("guard.sock");
        let listener = UnixListener::bind("guard.sock").context("cannot listen")?;
        // Until the last line a failure leaves the machine as it was.
        fuse.set(until)?;
        if let Some(keeper) = keeper {
            tpm.tie(keeper)?;
        }
        if let Err(e) = leash.tie(pid) {
            tpm.untie()?;
            return Err(e);
        }
        super::forget_release(std::path::Path::new("."));
        let mut notes = Notes::open();
        notes.add(&format!("it guards process {pid}, which ends in {} ms unless its deadline is moved", until.saturating_sub(now())));
        Ok(Self { pid, until, renewed: now(), warned: false, notes, fuse, leash, tpm: keeper.map(|_| tpm), listener, qemu })
    }

    fn left(&self) -> u64 {
        self.until.saturating_sub(now())
    }

    fn serve(mut self) -> Result<()> {
        loop {
            let fd = |fd: RawFd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let mut fds = [fd(self.qemu.as_raw_fd()), fd(self.listener.as_raw_fd())];
            let wait = if self.warned { -1 } else { self.left().saturating_sub(LAST_WORD).min(i32::MAX as u64) as i32 };
            // SAFETY: two elements, as it says.
            match unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) } {
                ..0 => continue,
                0 => {
                    if self.left() <= LAST_WORD {
                        self.warned = true;
                        self.notes.add(&format!("nobody has moved its deadline for {} ms: process {} ends in {} ms", now().saturating_sub(self.renewed), self.pid, self.left()));
                    }
                    continue;
                }
                _ => {}
            }
            if fds[0].revents != 0 {
                self.notes.add(&format!("process {} ended, and not because of its deadline: it had {} ms left", self.pid, self.left()));
                let _ = std::fs::remove_file("guard.sock");
                return Ok(());
            }
            if let Ok((s, _)) = self.listener.accept()
                && self.attend(s).unwrap_or(false)
            {
                return Ok(());
            }
        }
    }

    /// Whether there is nothing left to guard.
    fn attend(&mut self, mut s: UnixStream) -> Result<bool> {
        // SAFETY: no preconditions.
        ensure!(peer(&s)?.1 == unsafe { libc::geteuid() }, "another user");
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        s.set_write_timeout(Some(Duration::from_secs(1)))?;
        let mut line = String::new();
        BufReader::new(s.try_clone()?).take(4096).read_line(&mut line)?;
        let ask: Ask = serde_json::from_str(&line)?;
        match ask {
            Ask::Status => {}
            Ask::Extend { until } => {
                if until > self.until {
                    self.fuse.set(until)?;
                    (self.until, self.renewed) = (until, now());
                    if std::mem::take(&mut self.warned) {
                        self.notes.add(&format!("its deadline was moved at the last moment: it has {} ms", self.left()));
                    }
                }
            }
            Ask::Release => {
                self.notes.add(&format!("it is asked to let go of process {}, with {} ms left", self.pid, self.left()));
                // Before, so that a server that ends without hearing it does not take the machine for one that has lost its guard.
                std::fs::write(super::LET_GO, self.pid.to_string())?;
                self.leash.untie()?;
                self.tpm.as_ref().map_or(Ok(()), Leash::untie)?;
                self.fuse.set(0)?;
                self.notes.add(&format!("it let go of process {}, which goes on without a deadline", self.pid));
                let _ = std::fs::remove_file("guard.sock");
            }
        }
        let told = Told { pid: self.pid, until: self.until };
        let _ = s.write_all(format!("{}\n", serde_json::to_string(&told)?).as_bytes());
        Ok(matches!(ask, Ask::Release))
    }
}

/// `oxhive-vm guard NAME PID UNTIL`, in the folder of the machine. It answers `ready`, or why not.
pub fn run() -> ! {
    // SAFETY: before there are other threads, and without pointers. The signals with which a
    // terminal or systemd ends a whole group are not for it: QEMU gets its own.
    unsafe {
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGQUIT, libc::SIGPIPE] {
            libc::signal(s, libc::SIG_IGN);
        }
        // If it is not allowed, nothing is lost: what matters does not need its memory.
        libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE | libc::MCL_ONFAULT);
    }
    let args: Vec<String> = std::env::args().skip(2).collect();
    let made = (|| {
        let [name, pid, until] = args.as_slice() else { anyhow::bail!("this is only for Oxhive") };
        Guard::new(name, pid.parse()?, until.parse()?)
    })();
    let done = match made {
        Ok(g) => {
            println!("ready");
            close_output();
            g.serve()
        }
        Err(e) => {
            println!("{e:#}");
            Err(e)
        }
    };
    std::process::exit(i32::from(done.is_err()));
}

/// Whoever started it reads until the end.
fn close_output() {
    let _ = std::io::stdout().flush();
    if let Ok(null) = std::fs::File::options().write(true).open("/dev/null") {
        // SAFETY: both are open and ours.
        unsafe { libc::dup2(null.as_raw_fd(), 1) };
    }
}
