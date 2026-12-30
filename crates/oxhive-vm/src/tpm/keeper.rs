//! What stands between QEMU and the `swtpm` of a machine, so that nothing is told to be kept before it is: see
//! docs/design/tpm.md. Like them, it outlives the server.
//!
//! It is two processes. The first one passes what QEMU and `swtpm` say to each other, without looking at it, and
//! before each answer asks the second one whether the state is kept. `swtpm` writes its state before it answers, so what
//! changed is there by then. The second one compares the state with the last one, and writes it in its volume. If it
//! fails, another one is started and asked again: to ask twice changes nothing.

use super::volume::{Medium, SIZE, Volume};
pub use super::Place;
use crate::confine::{Mode, Reach, launcher, sys};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// First argument of this executable when it is this.
pub const KEEPER: &str = "tpm-keeper";

/// Its second argument. The paths are from the folder of the machine, where it is started.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    /// Where QEMU looks for its TPM.
    pub listen: PathBuf,
    /// Written once it listens.
    pub pid: PathBuf,
    /// Where its guard ties it to itself, and the server moves the volume from one node to another.
    pub ask: PathBuf,
    /// The control socket of `swtpm`, which nobody has used yet.
    pub swtpm: PathBuf,
    /// The file where `swtpm` has the state.
    pub state: PathBuf,
    pub volume: Place,
    pub identity: String,
    /// What makes the state, with its version.
    pub by: String,
    pub confine: Mode,
    /// The machine is on its way here, with its TPM, and another node has the volume until `TAKE`.
    #[serde(default)]
    pub waits: bool,
}

impl Order {
    fn folder(&self) -> &Path {
        self.state.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
    }

    fn mark(&self) -> PathBuf {
        self.folder().join(RUNS)
    }

    /// From here on, only the folder of its `swtpm` and its volume are within reach.
    fn stay(&self) -> Result<()> {
        let (file, socket) = match &self.volume {
            Place::File(p) => (Some(p.clone()), None),
            Place::Store { socket, .. } => (None, Some(socket.as_path())),
        };
        let reach = Reach { own: vec![self.folder().into()], write: file.into_iter().collect(), ..Default::default() };
        launcher::stay_with(&reach, socket, self.confine)
    }
}

impl Place {
    pub fn open(&self) -> Result<Box<dyn Medium>> {
        Ok(match self {
            Place::File(p) => {
                let f = File::options().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(p).with_context(|| format!("cannot open {}", p.display()))?;
                ensure!(f.metadata()?.len() == SIZE, "{} is not the volume of a TPM", p.display());
                f.try_lock().map_err(|e| match e {
                    std::fs::TryLockError::WouldBlock => anyhow::anyhow!("another process has the TPM of this machine"),
                    std::fs::TryLockError::Error(e) => anyhow::Error::new(e).context(format!("cannot lock {}", p.display())),
                })?;
                Box::new(f)
            }
            Place::Store { socket, session } => Box::new(oxhive_backup::nbd::Client::connect(&oxhive_backup::nbd::Address::Unix(socket.clone()), session)?),
        })
    }
}

impl Medium for Box<dyn Medium> {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<()> {
        (**self).read_at(at, buf)
    }

    fn write_at(&mut self, at: u64, data: &[u8]) -> Result<()> {
        (**self).write_at(at, data)
    }

    fn flush(&mut self) -> Result<()> {
        (**self).flush()
    }
}

impl Medium for File {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<()> {
        Ok(self.read_exact_at(buf, at)?)
    }

    fn write_at(&mut self, at: u64, data: &[u8]) -> Result<()> {
        Ok(self.write_all_at(data, at)?)
    }

    fn flush(&mut self) -> Result<()> {
        Ok(self.sync_data()?)
    }
}

impl Medium for oxhive_backup::nbd::Client {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<()> {
        self.read(at, buf)
    }

    fn write_at(&mut self, at: u64, data: &[u8]) -> Result<()> {
        self.write(at, data)
    }

    fn flush(&mut self) -> Result<()> {
        oxhive_backup::nbd::Client::flush(self)
    }
}

// ---- The second process ----

/// In the folder of `swtpm` while what is there may not be kept: after a cut, only the volume is good.
pub const RUNS: &str = "running";

/// Leaves in the folder of `swtpm` the state that is kept.
const BEGIN: u8 = b'b';
/// Answers once the state that `swtpm` has now is kept.
const KEEP: u8 = b'k';
const DONE: u8 = b'.';

struct Writer<'a> {
    order: &'a Order,
    volume: Volume<Box<dyn Medium>>,
    last: Vec<u8>,
}

impl<'a> Writer<'a> {
    fn new(order: &'a Order, open: Option<Box<dyn Medium>>) -> Result<Self> {
        let (volume, was) = Volume::open(open.map_or_else(|| order.volume.open(), Ok)?, &order.identity)?;
        Ok(Self { order, volume, last: was.bytes })
    }

    fn begin(&self) -> Result<()> {
        let mark = self.order.mark();
        File::create(&mark)?.sync_all()?;
        File::open(self.order.folder())?.sync_all()?;
        match std::fs::remove_file(&self.order.state) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).context("cannot prepare the folder of the TPM"),
            _ => {}
        }
        if self.last.is_empty() {
            return Ok(());
        }
        let mut f = File::options().write(true).create_new(true).mode(0o600).open(&self.order.state)?;
        Ok(f.write_all(&self.last)?)
    }

    fn keep(&mut self) -> Result<()> {
        // Compared whole: its date can be the same for two changes.
        let now = match crate::manager::read_up_to(&self.order.state, super::LARGEST) {
            Ok(b) => b,
            // It writes it for the first time when it is switched on.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.last.is_empty() => return Ok(()),
            Err(e) => return Err(e).context("cannot read what swtpm wrote"),
        };
        if now != self.last {
            self.volume.save(&self.order.by, &now)?;
            self.last = now;
        }
        Ok(())
    }
}

/// Until the first process goes.
fn write_all_it_says(order: &Order, open: Option<Box<dyn Medium>>, mut s: UnixStream) -> Result<()> {
    if open.is_some() && order.confine != Mode::Off {
        // Where this is missing, the first process has said it already.
        let _ = sys::filter_calls(false, false, false, false);
    }
    let mut w = Writer::new(order, open)?;
    let mut b = [0];
    loop {
        if s.read(&mut b)? == 0 {
            return Ok(());
        }
        point("asked");
        match b[0] {
            BEGIN => w.begin()?,
            _ => w.keep()?,
        }
        point("kept");
        s.write_all(&[DONE])?;
        // Nobody waits for this one, unless there is another change at once.
        w.volume.settle()?;
        point("settled");
    }
}

/// Where the tests end this process: `POINT` the first time that it passes by there after the file was written.
fn point(name: &str) {
    if cfg!(debug_assertions)
        && std::fs::read_to_string("tpm-stop").is_ok_and(|t| t.trim() == name)
        && std::fs::remove_file("tpm-stop").is_ok()
    {
        // SAFETY: it ends without doing anything else.
        unsafe { libc::_exit(9) };
    }
}

// ---- The first one ----

/// The second process, seen from the first one.
struct Second {
    pid: libc::pid_t,
    s: UnixStream,
}

impl Second {
    /// The first process has a single thread, so what it leaves to its child is whole.
    fn start(order: &Order, not_its: &[RawFd]) -> Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        // The one that writes cannot connect anywhere by itself.
        let open = match &order.volume {
            Place::Store { .. } => Some(order.volume.open()?),
            Place::File(_) => None,
        };
        let me = std::process::id();
        // SAFETY: there are no other threads, and the child never returns from here.
        let pid = unsafe { libc::fork() };
        ensure!(pid >= 0, "cannot start the process that keeps the TPM: {}", std::io::Error::last_os_error());
        if pid > 0 {
            return Ok(Self { pid, s: ours });
        }
        drop(ours);
        // SAFETY: what is closed is not used again in this process, which ends below without letting go of anything.
        unsafe {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            for fd in not_its {
                libc::close(*fd);
            }
            if libc::getppid() as u32 != me {
                libc::_exit(1);
            }
        }
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write_all_it_says(order, open, theirs)));
        if let Ok(Err(e)) = &done {
            eprintln!("The state of the TPM: {e:#}");
        }
        // SAFETY: it ends here.
        unsafe { libc::_exit(i32::from(!matches!(done, Ok(Ok(()))))) }
    }

    fn ask(&mut self, what: u8) -> std::io::Result<()> {
        self.s.write_all(&[what])?;
        let mut b = [0];
        self.s.read_exact(&mut b)
    }

    /// It has let go of its volume when this returns.
    fn end(self) {
        drop(self.s);
        // SAFETY: it is a child of this process that nobody else waits for.
        unsafe { libc::waitpid(self.pid, std::ptr::null_mut(), 0) };
    }
}

struct Keeper<'a> {
    order: &'a Order,
    second: Option<Second>,
    /// The connections, which are only of the first process.
    held: Vec<RawFd>,
    asks: UnixListener,
    /// Another node has the volume, or is about to. The machine does not run meanwhile, so nothing changes that it is told.
    away: bool,
    /// What its guard gave it: when the guard ends, the kernel ends this process.
    leash: Option<OwnedFd>,
}

/// What a guard says, with its pipe, which is held from the answer on.
pub const TIE: &[u8] = b"tie";
/// The machine is stopped and goes to another node: once it is answered, that one can take the volume.
pub const LET_GO: &[u8] = b"let go";
/// This node has the machine: once it is answered, the state that it came with is kept in the volume. It can be asked twice.
pub const TAKE: &[u8] = b"take";
/// The answer, or anything else that says why not.
pub const YES: &[u8] = b".";

impl Keeper<'_> {
    /// Whoever asks does not make the machine wait for more than a moment, nor ends anything if it does it wrong.
    fn attend(&mut self) {
        let done = (|| -> Result<()> {
            let (mut s, _) = self.asks.accept()?;
            s.set_read_timeout(Some(Duration::from_secs(1)))?;
            s.set_write_timeout(Some(Duration::from_secs(1)))?;
            let mut b = [0; 16];
            let (n, fd) = receive(&s, &mut b)?;
            let did = match &b[..n] {
                TIE => fd.context("there is no pipe").map(|fd| self.leash = Some(fd)),
                LET_GO => self.let_go(),
                TAKE => self.take(),
                _ => Err(anyhow::anyhow!("it is not known what is asked")),
            };
            match did {
                Ok(()) => s.write_all(YES)?,
                Err(e) => s.write_all(format!("{e:#}").as_bytes())?,
            }
            Ok(())
        })();
        if let Err(e) = done {
            eprintln!("What was asked of the TPM: {e:#}");
        }
    }

    fn let_go(&mut self) -> Result<()> {
        if !self.away {
            ensure!(self.keep(|tries| tries < 3), "the state of the TPM could not be kept");
            if let Some(s) = self.second.take() {
                s.end();
            }
            self.away = true;
        }
        Ok(())
    }

    fn take(&mut self) -> Result<()> {
        if self.away {
            let mut s = Second::start(self.order, &self.held)?;
            if s.ask(KEEP).is_err() {
                s.end();
                anyhow::bail!("the state of the TPM could not be taken: its log says why");
            }
            (self.second, self.away) = (Some(s), false);
        }
        Ok(())
    }

    /// False if it could not be, and nobody waits for it any more. If the drive does not answer, the machine is waiting for its
    /// disks too, and may last as long.
    fn keep(&mut self, is_wanted: impl Fn(u32) -> bool) -> bool {
        if self.away {
            return true;
        }
        let mut pause = Duration::from_millis(20);
        let mut tries = 0;
        loop {
            if tries > 0 {
                if !is_wanted(tries) {
                    return false;
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_secs(2));
            }
            tries += 1;
            let mut s = match self.second.take().map_or_else(|| Second::start(self.order, &self.held), Ok) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e:#}");
                    continue;
                }
            };
            if s.ask(KEEP).is_ok() {
                self.second = Some(s);
                return true;
            }
            s.end();
        }
    }
}

/// What came, and an open file if there was one with it. Nothing if the other end is closed.
pub fn receive(s: &UnixStream, buf: &mut [u8]) -> std::io::Result<(usize, Option<OwnedFd>)> {
    // SAFETY: the buffers have room and alignment and outlive the call, and the descriptor that comes is only ours.
    unsafe {
        let mut io = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
        let mut space = [0u64; 4];
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen) = (&mut io, 1);
        (m.msg_control, m.msg_controllen) = (space.as_mut_ptr().cast(), libc::CMSG_SPACE(size_of::<RawFd>() as _) as _);
        let n = loop {
            let n = libc::recvmsg(s.as_raw_fd(), &mut m, libc::MSG_CMSG_CLOEXEC);
            if n >= 0 {
                break n as usize;
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        };
        let c = libc::CMSG_FIRSTHDR(&m);
        let has = !c.is_null() && (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS;
        Ok((n, has.then(|| OwnedFd::from_raw_fd(libc::CMSG_DATA(c).cast::<RawFd>().read_unaligned()))))
    }
}

fn is_closed(s: &UnixStream) -> bool {
    let mut p = libc::pollfd { fd: s.as_raw_fd(), events: 0, revents: 0 };
    // SAFETY: there is one, which is ours.
    unsafe { libc::poll(&mut p, 1, 0) > 0 }
}

/// Which of them have something to read or were closed.
fn wait(all: &[Option<RawFd>]) -> std::io::Result<Vec<bool>> {
    // A negative number is not looked at.
    let mut p: Vec<libc::pollfd> = all.iter().map(|s| libc::pollfd { fd: s.unwrap_or(-1), events: libc::POLLIN, revents: 0 }).collect();
    loop {
        // SAFETY: the list is ours and has that length.
        if unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, -1) } >= 0 {
            return Ok(p.iter().map(|p| p.revents != 0).collect());
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// The connection for commands comes through the one for control: `swtpm` gets one of ours in its place.
struct Pair {
    qemu: UnixStream,
    swtpm: UnixStream,
}

fn pass(k: &mut Keeper, control: &Pair) -> Result<()> {
    let mut data: Option<Pair> = None;
    let mut buf = vec![0; 64 << 10];
    loop {
        let of = |s: &UnixStream| s.as_raw_fd();
        let has = wait(&[Some(of(&control.swtpm)), data.as_ref().map(|d| of(&d.swtpm)), Some(of(&control.qemu)), data.as_ref().map(|d| of(&d.qemu)), Some(k.asks.as_raw_fd())])?;
        if has[4] {
            k.attend();
        }
        // First the answers.
        for (_, pair) in [&Some(control), &data.as_ref()].into_iter().enumerate().filter(|(i, _)| has[*i]) {
            let Some(mut pair) = pair.map(|p| (&p.swtpm, &p.qemu)) else { continue };
            let n = pair.0.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            // Unless it is kept, QEMU is not told anything.
            if !k.keep(|_| !is_closed(&control.qemu)) {
                return Ok(());
            }
            pair.1.write_all(&buf[..n])?;
        }
        if has[3] && let Some(d) = &data {
            let n = (&d.qemu).read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            (&d.swtpm).write_all(&buf[..n])?;
        }
        if has[2] {
            let (n, with) = receive(&control.qemu, &mut buf)?;
            if n == 0 {
                return Ok(());
            }
            let Some(fd) = with else {
                (&control.swtpm).write_all(&buf[..n])?;
                continue;
            };
            let (ours, theirs) = UnixStream::pair()?;
            crate::guard::process::send_with(&control.swtpm, &buf[..n], theirs.as_raw_fd())?;
            let new = Pair { qemu: UnixStream::from(fd), swtpm: ours };
            k.held.extend([new.qemu.as_raw_fd(), new.swtpm.as_raw_fd()]);
            // The second process that there is now does not have them.
            data = Some(new);
        }
    }
}

fn serve(order: &Order) -> Result<()> {
    // SAFETY: it only changes with which permissions this process creates files.
    unsafe { libc::umask(0o077) };
    let listener = UnixListener::bind(&order.listen).context("cannot listen for QEMU")?;
    let asks = UnixListener::bind(&order.ask).context("cannot listen for the guard")?;
    let mut pid = File::create(&order.pid)?;
    let swtpm = UnixStream::connect(&order.swtpm).context("swtpm does not listen")?;
    order.stay()?;
    let mut k = Keeper { order, second: None, held: vec![listener.as_raw_fd(), swtpm.as_raw_fd(), asks.as_raw_fd()], asks, away: order.waits, leash: None };
    if !order.waits {
        let mut second = Second::start(order, &k.held)?;
        // It has already said why.
        second.ask(BEGIN).ok().context("the state of the TPM could not be taken")?;
        k.second = Some(second);
    }
    write!(pid, "{}", std::process::id())?;
    let swtpm_ended = loop {
        let has = wait(&[Some(listener.as_raw_fd()), Some(swtpm.as_raw_fd()), Some(k.asks.as_raw_fd())])?;
        if has[2] {
            k.attend();
        }
        if has[0] || has[1] {
            break has[1];
        }
    };
    let done = if !swtpm_ended {
        let (qemu, _) = listener.accept()?;
        k.held.push(qemu.as_raw_fd());
        pass(&mut k, &Pair { qemu, swtpm })
    } else {
        Ok(())
    };
    // What it did last, although nobody was told.
    if k.keep(|tries| tries < 3) {
        // One that came from another node never had it.
        let _ = std::fs::remove_file(order.mark());
    }
    if let Some(s) = k.second.take() {
        s.end();
    }
    done
}

/// Does not return.
pub fn run() -> ! {
    let done = std::env::args().nth(2).context("no order").and_then(|a| Ok(serde_json::from_str(&a)?)).and_then(|o| serve(&o));
    if let Err(e) = &done {
        eprintln!("The TPM: {e:#}");
    }
    std::process::exit(i32::from(done.is_err()))
}

/// In the background, from the folder of the machine. It has begun once it has written its number.
pub(super) fn start(dir: &Path, order: &Order, log: File) -> Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let mut cmd = crate::confine::ourselves();
    cmd.arg(KEEPER).arg(serde_json::to_string(order)?).current_dir(dir).stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log);
    // It outlives the server, like the machine.
    cmd.process_group(0);
    cmd.spawn().context("could not run the process that keeps the TPM")
}

/// A new volume in a file, with a state that may be empty. There is none until it is whole.
pub fn create(path: &Path, identity: &str, by: &str, state: &[u8]) -> Result<()> {
    let new = path.with_extension("new");
    let f = File::options().read(true).write(true).create(true).truncate(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&new)?;
    f.set_len(SIZE)?;
    drop(Volume::create(f, identity, by, state)?);
    std::fs::rename(&new, path)?;
    File::open(path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?.sync_all()?;
    Ok(())
}
