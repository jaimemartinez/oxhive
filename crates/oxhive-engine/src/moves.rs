// Spec: docs/engine-specs/migration.md
//! The orders with which a machine goes to another computer, and what happens in both until it is there. What goes by the way between them is of [`moving`].
//!
//! **A machine runs in one place.** The one that sends stops it, sends the rest and waits; the one that receives puts all of it in its place, says so and waits too; and only when the first one answers that it lets go
//! of the machine does the second one run it, and says that too. If the way breaks, or nobody answers for a while:
//!
//! | It breaks | The one that sends | The one that receives |
//! |---|---|---|
//! | before the second one says that it has it | goes on as if nothing had happened | ends, or stays without a machine |
//! | before the first one hears that | the same | has it, and stays stopped: it cannot know |
//! | before the second one hears that it was let go of | stays stopped: it cannot know | the same |
//! | after that | the same | runs |
//!
//! So it never runs in both. Whoever stays stopped because it cannot know says so, and `cont` has it go on: a person, or a program that can ask both, decides in which one.
//!
//! By a way that goes only one way, as a file, nobody can say anything: whoever gives the orders has to know.
//!
//! **Its drives are open in one place** too: see `drives::away`. The first one closes them before it lets go of the machine, or before its file is whole, and the second one opens them after that, and only then runs. If
//! it cannot, nothing of the machine has run there and it says so: it is of the first one again, that opens its drives and goes on. If that is not heard, the first one stays stopped, as above.
use crate::chars;
use crate::engine::{Engine, HOW};
use crate::line;
use crate::moving::{self, About, Came, Changes, In, Memories, Out};
use crate::told::tell;
use oxhive_engine_base::{Ns, Refused};
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole, yes};
use oxhive_engine_talk::qmp::{Fault, Kind, Order, orders};
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use std::collections::HashMap;
use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Something of the program, and not a device, that goes with the machine. What it has may be secret: it is never told, and its copies here are wiped.
pub trait Goes: Send + Sync {
    /// With the processors stopped, and before the state of the devices is taken: what is under way ends first. If it cannot, it stays as it was.
    fn take(&self) -> Result<Zeroizing<Vec<u8>>, String>;
    /// At the other end, when the devices and the memory are there and before anything goes on.
    fn put(&self, state: &[u8]) -> Result<(), String>;
    /// It was taken, and the machine goes on here: the move failed, or somebody said `cont` after it.
    fn goes_on(&self) -> Result<(), String>;
}
type Secrets = Vec<(String, Zeroizing<Vec<u8>>)>;

/// How the machine is moved, and how far it is.
#[derive(Default)]
pub struct Moves {
    now: Mutex<Move>,
    bell: Condvar,
    with: Mutex<Vec<(&'static str, Arc<dyn Goes>)>>,
    /// Those that were taken and are not here until they go on.
    taken: Mutex<Vec<Arc<dyn Goes>>>,
}

#[derive(Default)]
struct Move {
    status: Option<&'static str>,
    /// The first thing that went wrong.
    error: Option<String>,
    /// Which of the capabilities are on.
    on: Vec<String>,
    /// Which of the parameters are other than at the start.
    how: Object,
    /// Somebody wants it to end without moving.
    cancel: bool,
    /// The other computer has it: it is late for that.
    past: bool,
    /// Somebody said that it may go on after waiting before the change of side.
    go_on: bool,
    way: Option<Arc<File>>,
    count: Count,
    /// Of whoever waits for a machine: `true` once it does.
    comes: Option<bool>,
}

#[derive(Default, Clone)]
struct Count {
    began: Option<Instant>,
    /// What each part took, in thousandths of a second.
    setup: u64,
    total: Option<u64>,
    down: Option<u64>,
    expected: Option<u64>,
    sent: u64,
    /// Before the machine stopped.
    sent_running: Option<u64>,
    all: u64,
    left: u64,
    rounds: u32,
    /// Bytes each second, in the last round.
    speed: u64,
    /// How many pages the guest writes in each second.
    written: u64,
    held: u8,
}

/// As long as it is one of these, a machine is being sent.
const UNDER_WAY: &[&str] = &["setup", "active", "pre-switchover", "device", "cancelling"];
/// Those that this program can have on.
const CAN: &[&str] = &["events", "pause-before-switchover", "auto-converge", "return-path", "late-block-activate"];
/// A part of a second, by which the speed is held.
const PIECE: Duration = Duration::from_millis(100);
/// What they say to each other at the end: it has all of it; it does not take it, and why; it lets go of it; it runs it.
const HERE: u8 = b'+';
const FAILED: u8 = b'-';
const LET_GO: u8 = b'!';
const RUNS: u8 = b'>';
/// It could not open the drives, and why: it does not have the machine any more, and never ran it.
const BACK: u8 = b'<';
/// Who sends does not wait more than this for an answer, nor for something to be taken.
const SILENT: Duration = Duration::from_secs(30);
/// How much bigger the state of a device may be than the one that it has here.
const MORE: usize = 4 << 20;
/// How long the drives have to end what they had under way.
const DRIVES: Duration = Duration::from_secs(30);

const NO_ADDRESS: &str = "need either 'uri' or 'channels' argument";

fn text_of(e: Refused) -> String {
    e.to_string()
}

impl Moves {
    fn now(&self) -> MutexGuard<'_, Move> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn wait<'a>(&self, now: MutexGuard<'a, Move>, most: Duration) -> MutexGuard<'a, Move> {
        self.bell.wait_timeout(now, most).unwrap_or_else(|e| e.into_inner()).0
    }
    fn with(&self) -> Vec<(&'static str, Arc<dyn Goes>)> {
        self.with.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    /// From now on it goes with the machine. Each name is of one. The first one will be the TPM.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn add(&self, name: &'static str, one: Arc<dyn Goes>) {
        let mut with = self.with.lock().unwrap_or_else(PoisonError::into_inner);
        with.retain(|(n, _)| *n != name);
        with.push((name, one));
    }
    /// All of them, or none: those that were taken before one that cannot be stay in the list of [`Moves::goes_on`].
    fn take(&self) -> Result<Secrets, String> {
        self.with()
            .into_iter()
            .map(|(name, one)| {
                let state = one.take().map_err(|e| format!("the {name}: {e}"))?;
                self.taken.lock().unwrap_or_else(PoisonError::into_inner).push(one);
                Ok((name.to_string(), state))
            })
            .collect()
    }
    /// The machine goes on here after all. One that cannot is tried again by the next `cont`.
    pub fn goes_on(&self) -> Result<(), String> {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        while let Some(one) = taken.last() {
            one.goes_on()?;
            taken.pop();
        }
        Ok(())
    }
    /// `-incoming`: the machine that is made waits for another one.
    pub fn will_come(&self) {
        self.now().comes = Some(false);
    }
    fn number(&self, name: &str) -> u64 {
        let now = self.now();
        whole(&now.how, name).or_else(|| whole(at_the_start().object()?, name)).unwrap_or(0)
    }
    fn is_on(&self, name: &str) -> bool {
        self.now().on.iter().any(|n| n == name)
    }
}

impl Move {
    fn moves(&self) -> bool {
        self.status.is_some_and(|s| UNDER_WAY.contains(&s))
    }
}

// -------------------------------------------------------------------- the way between both

/// Where the other one is.
enum Place {
    Unix(String),
    Tcp(String, String),
    /// Already open.
    File(File),
    New(File, Beside),
}

/// A file that has its name only when it is whole.
struct Beside {
    new: PathBuf,
    to: PathBuf,
    named: bool,
}
impl Beside {
    fn open(to: &Path) -> io::Result<(File, Beside)> {
        let mut new = to.as_os_str().to_owned();
        new.push(".new");
        let new = PathBuf::from(new);
        // The memory of a guest has its secrets.
        let file = File::options().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
        Ok((file, Beside { new, to: to.into(), named: false }))
    }
    /// All of it is there, also after a power cut.
    fn whole(&mut self, file: &File) -> io::Result<()> {
        file.sync_all()?;
        std::fs::rename(&self.new, &self.to)?;
        self.named = true;
        let folder = self.to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        File::open(folder).and_then(|f| f.sync_all()).inspect_err(|_| {
            // The machine goes on here, and it may not be in two places.
            let _ = std::fs::remove_file(&self.to);
        })
    }
}
impl Drop for Beside {
    fn drop(&mut self) {
        if !self.named {
            let _ = std::fs::remove_file(&self.new);
        }
    }
}

impl Place {
    /// `out`: it is to send.
    fn read(uri: &str, out: bool) -> Result<Place, String> {
        let (kind, rest) = uri.split_once(':').ok_or_else(|| format!("unknown migration protocol: {uri}"))?;
        match kind {
            "unix" => Ok(Place::Unix(rest.into())),
            "tcp" => {
                let (host, port) = rest.rsplit_once(':').ok_or_else(|| format!("error parsing address '{rest}'"))?;
                Ok(Place::Tcp(host.into(), port.split(',').next().unwrap_or_default().into()))
            }
            "fd" => Ok(Place::File(chars::given(rest)?.into())),
            "file" => {
                let (path, from) = rest.split_once(",offset=").map_or(Ok((rest, 0)), |(p, n)| line::size(n, 1).map(|n| (p, n)).ok_or_else(|| format!("file URI has bad offset {n}")))?;
                let bad = |e: io::Error| format!("Could not open '{path}': {}", chars::plain(&e));
                if out && from == 0 {
                    return Beside::open(Path::new(path)).map(|(f, b)| Place::New(f, b)).map_err(bad);
                }
                let mut how = File::options();
                // What is before that place stays, and is of whoever put it there.
                let how = if out { how.write(true).create(true).truncate(false).mode(0o600) } else { how.read(true) };
                let mut file = how.open(path).map_err(bad)?;
                if out {
                    file.set_len(from).map_err(bad)?;
                }
                file.seek(SeekFrom::Start(from)).map_err(bad)?;
                Ok(Place::File(file))
            }
            "exec" | "rdma" | "vsock" => Err(format!("moving a machine by {kind}: is not there yet")),
            _ => Err(format!("unknown migration protocol: {uri}")),
        }
    }
    fn call(self) -> Result<(File, Option<Beside>), String> {
        let way = match self {
            Place::Unix(path) => UnixStream::connect(&path).map(|s| OwnedFd::from(s).into()).map_err(|e| format!("Failed to connect to '{path}': {}", chars::plain(&e))),
            Place::Tcp(host, port) => {
                let at = chars::addresses(&host, &port, None, false)?;
                let s = TcpStream::connect(&at[..]).map_err(|e| format!("Failed to connect to '{host}:{port}': {}", chars::plain(&e)))?;
                let _ = s.set_nodelay(true);
                Ok(OwnedFd::from(s).into())
            }
            Place::File(f) => Ok(f),
            Place::New(f, b) => return Ok((f, Some(b))),
        };
        way.map(|f| (f, None))
    }
    fn listen(self) -> Result<Ear, String> {
        match self {
            Place::Unix(path) => {
                let _ = std::fs::remove_file(&path);
                UnixListener::bind(&path).map(Ear::Unix).map_err(|e| format!("Failed to bind socket to {path}: {}", chars::plain(&e)))
            }
            Place::Tcp(host, port) => TcpListener::bind(&chars::addresses(&host, &port, None, true)?[..]).map(Ear::Tcp).map_err(|e| format!("Failed to bind socket: {}", chars::plain(&e))),
            Place::File(f) | Place::New(f, _) => Ok(Ear::File(f)),
        }
    }
}

/// Whoever waits to be called.
enum Ear {
    Unix(UnixListener),
    Tcp(TcpListener),
    File(File),
}
impl Ear {
    /// Only one is taken, and nobody else is heard after it.
    fn hear(self) -> io::Result<File> {
        match self {
            Ear::Unix(l) => Ok(OwnedFd::from(l.accept()?.0).into()),
            Ear::Tcp(l) => {
                let s = l.accept()?.0;
                let _ = s.set_nodelay(true);
                Ok(OwnedFd::from(s).into())
            }
            Ear::File(f) => Ok(f),
        }
    }
}

/// The other end can answer by it.
fn answers(way: &File) -> bool {
    rustix::net::getsockname(way).is_ok()
}

/// With one that is gone without a word this ends some time: it is asked whether it is still there.
fn watched(way: &File) {
    use rustix::net::sockopt;
    // Only those of TCP know it, and the others tell by themselves.
    let _ = sockopt::set_socket_keepalive(way, true);
    let _ = sockopt::set_tcp_keepidle(way, SILENT);
    let _ = sockopt::set_tcp_keepintvl(way, Duration::from_secs(10));
    let _ = sockopt::set_tcp_keepcnt(way, 3);
}
fn why_not(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::WouldBlock { format!("nobody answers for {} seconds", SILENT.as_secs()) } else { chars::plain(e) }
}

/// What is sent goes no faster than it was told, and stops when somebody does not want it any more.
struct Paced<'a> {
    way: Arc<File>,
    moves: &'a Moves,
    piece: Instant,
    in_piece: u64,
}

impl Write for Paced<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let most = loop {
            let most = self.moves.number("max-bandwidth") / 10;
            let now = self.moves.now();
            if now.cancel {
                return Err(io::Error::other("it was cancelled"));
            }
            // With the machine stopped nothing is waited for.
            if most == 0 || now.count.sent_running.is_some() {
                break bytes.len();
            }
            let gone = self.piece.elapsed();
            if gone >= PIECE {
                (self.piece, self.in_piece) = (Instant::now(), 0);
            }
            if self.in_piece < most {
                break bytes.len().min((most - self.in_piece) as usize);
            }
            drop(self.moves.wait(now, PIECE.saturating_sub(gone)));
        };
        let n = (&*self.way).write(&bytes[..most]).map_err(|e| if e.kind() == io::ErrorKind::WouldBlock { io::Error::other(why_not(&e)) } else { e })?;
        self.in_piece += n as u64;
        self.moves.now().count.sent += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self.way).flush()
    }
}

// -------------------------------------------------------------------- both

fn tell(e: &Engine, status: &'static str) {
    let told = {
        let mut now = e.moves.now();
        now.status = Some(status);
        now.on.iter().any(|n| n == "events")
    };
    e.moves.bell.notify_all();
    if told {
        e.events.tell("MIGRATION", Some(object([("status", status.into())])));
    }
}

pub fn memories(e: &Engine) -> Result<Memories, Refused> {
    let machine = e.machine().ok_or_else(|| Refused::new("the machine is not made yet"))?;
    let of = |(space, memory): (oxhive_engine_base::Space, _)| (space.0, memory);
    Ok(machine.memories().into_iter().map(of).collect())
}
/// Where each one is in this program: another one with the same shape is not the same.
pub fn places(all: &Memories) -> Vec<(u16, u64, usize, usize)> {
    all.iter().flat_map(|(n, m)| m.pieces().map(|(start, lent, _)| (*n, start, lent.address() as usize, lent.len()))).collect()
}

/// Whether the machine still has those. It is looked at with the machine stopped: the guest waits for it.
pub fn the_same(e: &Engine, is: &[(u16, u64, usize, usize)]) -> Result<bool, Refused> {
    Ok(places(&memories(e)?) == is)
}

/// What has to be the same in both.
fn about(e: &Engine) -> Result<About, Refused> {
    let mut all: About = vec![("the type of machine".into(), e.board.name.into())];
    for (n, m) in memories(e)? {
        let is: Vec<_> = m.pieces().map(|(start, lent, read_only)| format!("{:#x} bytes at {start:#x}{}", lent.len(), if read_only { " only to read" } else { "" })).collect();
        all.push((format!("the memory {n}"), is.join(", ")));
    }
    // Also what was put in later: the other one has to begin with it, in the same place.
    let (seats, plugged) = e.places();
    all.push(("where its devices are".into(), seats.join(", ")));
    all.push(("the buses where ACPI plugs, in their order".into(), plugged));
    if let Some(p) = e.processors.get() {
        all.extend(p.about()?);
    }
    Ok(all)
}

const MARKS: &str = "the bitmaps of the drives";
/// The state of all the machine, that is stopped, without what is secret.
/// `last`: nothing enters in a device any more until `Machine::goes_on`, so the memory that is copied after this is that of these states.
fn states(e: &Engine, was: &str, last: bool) -> Result<Vec<(String, Vec<u8>)>, Refused> {
    let machine = e.machine().ok_or_else(|| Refused::new("there is no machine yet"))?;
    let mut all = vec![("clock".to_string(), machine.clock.now().0.to_le_bytes().to_vec()), ("was".to_string(), was.as_bytes().to_vec()), (MARKS.to_string(), e.drives.marks())];
    // First the devices: what one of them says to a chip of the kernel is in it before that one is asked.
    let devices = if last { machine.take_last()? } else { machine.take() };
    all.extend(devices.into_iter().map(|(n, s)| (format!("device {n}"), s)));
    if let Some(p) = e.processors.get() {
        all.extend(p.take()?.into_iter().map(|(n, s)| (format!("processor {n}"), s)));
    }
    Ok(all)
}
/// Puts them in a machine that never ran, and says how the other one was.
fn put(e: &Engine, all: Vec<(String, Vec<u8>)>, secrets: &Secrets) -> Result<String, Refused> {
    let machine = e.machine().ok_or_else(|| Refused::new("there is no machine yet"))?;
    let (mut devices, mut processors, mut clock, mut was) = (Vec::new(), Vec::new(), None, None);
    for (name, bytes) in all {
        if let Some(n) = name.strip_prefix("device ") {
            devices.push((n.to_string(), bytes));
        } else if let Some(n) = name.strip_prefix("processor ") {
            processors.push((n.to_string(), bytes));
        } else if name == MARKS {
            e.drives.marks_came(&bytes).map_err(Refused::new)?;
        } else if name == "clock" {
            clock = <[u8; 8]>::try_from(bytes).ok().map(u64::from_le_bytes);
        } else if name == "was" {
            was = String::from_utf8(bytes).ok();
        } else {
            return Err(Refused::new(format!("there is a state of {name:?}, that this engine does not know")));
        }
    }
    let (Some(clock), Some(was)) = (clock, was) else { return Err(Refused::new("the machine that came does not say its time, or how it was")) };
    if was != "running" && !HOW.contains(&&*was) {
        return Err(Refused::new(format!("the machine was {was:?}, and that is not known here")));
    }
    machine.clock.set(Ns(clock))?;
    machine.put(&devices)?;
    if let Some(p) = e.processors.get() {
        p.put(&processors)?;
    }
    for (name, one) in e.moves.with() {
        if let Some((_, state)) = secrets.iter().find(|(n, _)| *n == name) {
            one.put(state).map_err(|e| Refused::new(format!("the {name}: {e}")))?;
        }
    }
    Ok(was)
}

// -------------------------------------------------------------------- the one that sends

/// Without processors only the devices write, and the memory itself says where.
struct Log<'a> {
    of: Option<&'a crate::processors::Processors>,
    /// Nobody asked yet: all of it goes.
    first: Cell<bool>,
}
impl<'a> Log<'a> {
    fn begin(of: Option<&'a crate::processors::Processors>, all: &Memories) -> Result<Log<'a>, Refused> {
        match of {
            Some(p) => p.log(&all.iter().map(|(_, m)| m).collect::<Vec<_>>(), true)?,
            None => all.iter().try_for_each(|(_, m)| m.log(true))?,
        }
        Ok(Log { of, first: Cell::new(true) })
    }
}
impl Changes for Log<'_> {
    fn changed(&self, of: &Memories) -> Result<Vec<Vec<moving::Pages>>, Refused> {
        if let Some(p) = self.of {
            return p.changed(&of.iter().map(|(_, m)| m).collect::<Vec<_>>());
        }
        let mut all: Vec<_> = of.iter().map(|(_, m)| m.changed()).collect();
        if self.first.replace(false) {
            all.iter_mut().flatten().for_each(|(_, bits)| bits.fill(u64::MAX));
        }
        Ok(all)
    }
    fn forget(&self, of: &oxhive_engine_base::Memory, pages: &moving::Pages) -> Result<(), Refused> {
        self.of.map_or(Ok(()), |p| p.forget(of, pages))
    }
}
/// Nobody writes down what changes any more.
fn no_more(e: &Engine) {
    let done = memories(e).and_then(|all| match e.processors.get() {
        Some(p) => p.log(&all.iter().map(|(_, m)| m).collect::<Vec<_>>(), false),
        None => all.iter().try_for_each(|(_, m)| m.log(false)),
    });
    if let Err(why) = done {
        tell!("{why}");
    }
}

/// While it is there the processors rest a part of the time.
struct Slower<'a> {
    e: &'a Engine,
    bad: u32,
    last: Option<(Instant, u64)>,
}
impl Slower<'_> {
    /// At the end of a round, with what the guest wrote in it and what went.
    fn look(&mut self, written: u64, sent: u64) {
        let moves = &self.e.moves;
        if !moves.is_on("auto-converge") {
            return;
        }
        let Some((since, before)) = self.last else {
            self.last = Some((Instant::now(), sent));
            return;
        };
        if since.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last = Some((Instant::now(), sent));
        if u128::from(written) * 100 <= u128::from(sent - before) * u128::from(moves.number("throttle-trigger-threshold")) {
            return;
        }
        self.bad += 1;
        if self.bad < 2 {
            return;
        }
        self.bad = 0;
        let held = u64::from(moves.now().count.held);
        let next = if held == 0 { moves.number("cpu-throttle-initial") } else { held + moves.number("cpu-throttle-increment") };
        moves.now().count.held = next.min(moves.number("max-cpu-throttle")).min(99) as u8;
        moves.bell.notify_all();
    }
}
/// Each processor works 10 ms and rests what makes that part of the time, until `over`.
fn slow(e: &Engine, over: &std::sync::mpsc::Receiver<()>) {
    const WORKS: Duration = Duration::from_millis(10);
    loop {
        let held = u32::from(e.moves.now().count.held);
        let rests = if held == 0 { Duration::ZERO } else { WORKS * held / (100 - held) };
        if !rests.is_zero()
            && let Some(p) = e.processors.get()
        {
            p.rest(rests);
        }
        if over.recv_timeout(rests + if held == 0 { PIECE } else { WORKS }) != Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            return;
        }
    }
}

/// Why the machine cannot be moved now, if it cannot.
fn forbids(e: &Engine) -> Option<String> {
    let all = memories(e).ok()?;
    if oxhive_engine_base::Memory::is_of_a_file_twice(all.iter().map(|(_, m)| m)) {
        return Some("two of its memories are the same part of a file, and what is written by one of them is not seen in the other".into());
    }
    if let Some((name, why)) = e.machine().and_then(|m| m.stays().into_iter().next()) {
        return Some(format!("the device {name} does not let it: {why}"));
    }
    if let Some(path) = e.leaves() {
        return Some(format!("the device {path} is going away, and its drive has not ended"));
    }
    e.drives.may_go(false).err()
}

/// `migrate`.
fn begin(e: &Arc<Engine>, uri: &str) -> Result<(), String> {
    let status = e.now().status;
    {
        let mut now = e.moves.now();
        if now.moves() {
            return Err("There's a migration process in progress".into());
        }
        match status {
            "inmigrate" => return Err("Guest is waiting for an incoming migration".into()),
            "postmigrate" => return Err("Can't migrate the vm that was paused due to previous migration".into()),
            _ => {}
        }
        if let Some(why) = forbids(e) {
            return Err(why);
        }
        e.drives.must_be_here()?;
        // One that came may go on to another place: from here on it is one that goes.
        (now.comes, now.error, now.cancel, now.past, now.go_on, now.way) = (None, None, false, false, false, None);
        now.count = Count { began: Some(Instant::now()), ..Count::default() };
        // Nobody else begins one from here on.
        now.status = Some("setup");
    }
    tell(e, "setup");
    let place = Place::read(uri, true).inspect_err(|why| failed(e, why, None))?;
    let its = e.clone();
    let thread = std::thread::Builder::new().name("move".into()).spawn(move || {
        let e = &*its;
        let mut stopped = None;
        // A panic leaves the machine as if the move had failed, and not stopped for ever.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| place.call().and_then(|(way, mut new)| {
            let way = Arc::new(way);
            send(e, &way, &mut new, &mut stopped).map_err(|why| theirs(&way).unwrap_or(why))
        })));
        match done.unwrap_or_else(|_| Err("the move failed inside".into())) {
            Ok(()) => tell(e, "completed"),
            Err(why) => failed(e, &why, stopped),
        }
    });
    thread.map(|_| ()).map_err(|why| {
        let why = format!("the thread of the move cannot begin: {why}");
        failed(e, &why, None);
        why
    })
}

/// It did not move: the machine goes on as it was. `stopped`: how it was before it was stopped for this.
fn failed(e: &Engine, why: &str, stopped: Option<&'static str>) {
    no_more(e);
    let cancelled = {
        let mut now = e.moves.now();
        now.way = None;
        now.count.held = 0;
        if !now.cancel {
            now.error.get_or_insert_with(|| why.to_string());
        }
        now.cancel
    };
    if !cancelled {
        tell!("the move of the machine: {why}");
        tell(e, "failed");
    }
    if let Some(was) = stopped {
        e.stays(was);
    }
    if cancelled {
        tell(e, "cancelled");
    }
}

fn send(e: &Engine, way: &Arc<File>, new: &mut Option<Beside>, stopped: &mut Option<&'static str>) -> Result<(), String> {
    {
        let mut now = e.moves.now();
        now.way = Some(way.clone());
        now.count.setup = now.count.began.map_or(0, |b| b.elapsed().as_millis() as u64);
        if now.cancel {
            return Err("it was cancelled".into());
        }
    }
    let both = answers(way);
    if both {
        watched(way);
        for wait in [Timeout::Recv, Timeout::Send] {
            set_socket_timeout(way, wait, Some(SILENT)).map_err(|e| format!("the way to the other computer: {e}"))?;
        }
    }
    tell(e, "active");
    let of = memories(e).map_err(text_of)?;
    let is = places(&of);
    e.moves.now().count.all = is.iter().map(|p| p.3 as u64).sum();
    let log = Log::begin(e.processors.get(), &of).map_err(text_of)?;
    let paced = Paced { way: way.clone(), moves: &e.moves, piece: Instant::now(), in_piece: 0 };
    let said = about(e).map_err(text_of)?;
    let mut out = Out::new(paced, &said).map_err(text_of)?;
    let left = std::thread::scope(|s| {
        let (over, ends) = std::sync::mpsc::channel();
        s.spawn(move || slow(e, &ends));
        let mut slower = Slower { e, bad: 0, last: None };
        let (mut since, mut before) = (Instant::now(), 0);
        let left = out.rounds(&of, &log, |round, bytes| {
            let took = since.elapsed().as_secs_f64().max(1e-6);
            let sent = e.moves.now().count.sent;
            if round > 0 {
                slower.look(bytes, sent);
            }
            let given = e.moves.number("avail-switchover-bandwidth");
            let most = e.moves.number("downtime-limit");
            let speed = if given > 0 { given } else { ((sent - before) as f64 / took) as u64 };
            (since, before) = (Instant::now(), sent);
            {
                let c = &mut e.moves.now().count;
                (c.rounds, c.left, c.speed, c.written) = (round + 1, bytes, speed, (bytes as f64 / 4096.0 / took) as u64);
                c.expected = Some(bytes.saturating_mul(1000).checked_div(speed).unwrap_or(most));
            }
            if round > 0 && (bytes == 0 || u128::from(bytes) * 1000 <= u128::from(speed) * u128::from(most)) {
                return true;
            }
            if e.moves.is_on("events") {
                e.events.tell("MIGRATION_PASS", Some(object([("pass", (round + 1).into())])));
            }
            false
        });
        // Only when the machine is stopped may they be let go of: if not they would write faster in the last moment.
        let was = left.and_then(|left| Ok((left, e.stops().map_err(Refused::new)?)));
        e.moves.now().count.held = 0;
        drop(over);
        was
    });
    let (left, was) = left.map_err(text_of)?;
    *stopped = Some(was);
    let down = Instant::now();
    if e.moves.is_on("pause-before-switchover") {
        tell(e, "pre-switchover");
        let mut now = e.moves.now();
        while !now.go_on && !now.cancel {
            now = e.moves.wait(now, Duration::from_secs(1));
        }
        if now.cancel {
            return Err("it was cancelled".into());
        }
    }
    tell(e, "device");
    {
        let c = &mut e.moves.now().count;
        c.sent_running = Some(c.sent);
    }
    // The guest may have changed it since the beginning.
    if let Some(why) = forbids(e) {
        return Err(why);
    }
    e.drives.may_go(true)?;
    e.wanted.firmware.settle(|name| e.machine()?.slot(name));
    let late = e.drives.hold(DRIVES);
    if !late.is_empty() {
        return Err(format!("the drive {} does not end what it had under way", late.join(" and the drive ")));
    }
    e.drives.flush()?;
    let secrets = e.moves.take()?;
    // Before the last of the memory: some of them write in it when they are asked.
    let all = states(e, was, true).map_err(text_of)?;
    if !the_same(e, &is).map_err(text_of)? {
        return Err("a device with memory came or went while the machine moved".into());
    }
    if about(e).map_err(text_of)? != said {
        return Err("a device came or went while the machine moved".into());
    }
    out.rest(&of, &log, left).map_err(text_of)?;
    for (name, bytes) in &all {
        out.state(name, bytes).map_err(text_of)?;
    }
    for (name, bytes) in &secrets {
        out.secret(name, bytes).map_err(text_of)?;
    }
    drop(secrets);
    let out = if both {
        // Before the drives go: with one that does not take the machine they are not touched.
        out.end().map_err(text_of)?;
        there(way)?;
        None
    } else {
        Some(out)
    };
    {
        let mut now = e.moves.now();
        if now.cancel {
            return Err("it was cancelled".into());
        }
        now.past = true;
    }
    e.drives.go_away(DRIVES)?;
    if let Some(out) = out {
        // Whoever reads it may open them as soon as it sees the end.
        out.end().map_err(text_of)?;
    }
    if let Some(new) = new {
        new.whole(way).map_err(|e| format!("{}: {}", new.to.display(), chars::plain(&e)))?;
    } else if !both {
        // A pipe has nothing to wait for.
        let _ = way.sync_all();
    }
    if both {
        // If this does not go, the other one never runs it.
        (&**way).write_all(&[LET_GO]).map_err(|e| format!("the way to the other computer: {}", why_not(&e)))?;
    }
    // It is of the other one: whatever fails from here on, it does not go on here by itself.
    *stopped = None;
    e.went();
    let runs = if both { runs(way) } else { Ok(()) };
    let runs = runs.map_err(|(why, back)| {
        if back && e.is_back() {
            *stopped = Some(was);
        }
        if back { why } else { why + &e.drives.may_be_in_both() }
    });
    if stopped.is_some() {
        return runs;
    }
    no_more(e);
    let mut now = e.moves.now();
    now.way = None;
    let c = &mut now.count;
    (c.down, c.left, c.written, c.total) = (Some(down.elapsed().as_millis() as u64), 0, 0, c.began.map(|b| b.elapsed().as_millis() as u64));
    runs
}

/// Until the other one has all of it in its place.
fn there(mut way: &File) -> Result<(), String> {
    let mut one = [0];
    way.read_exact(&mut one).map_err(|e| format!("the other computer did not say that it has the machine: {}", why_not(&e)))?;
    if one[0] == HERE {
        return Ok(());
    }
    let mut why = Vec::new();
    let _ = way.take(4096).read_to_end(&mut why);
    Err(refuses(&why))
}
/// Until the other one says that it runs it. If not, why, and whether the machine is of this one again.
fn runs(mut way: &File) -> Result<(), (String, bool)> {
    let mut one = [0];
    let why = match way.read_exact(&mut one) {
        Ok(()) if one[0] == RUNS => return Ok(()),
        Ok(()) => {
            let mut why = Vec::new();
            let _ = way.take(4096).read_to_end(&mut why);
            if one[0] == BACK {
                return Err((refuses(&why), true));
            }
            refuses(&why)
        }
        Err(e) => format!("it was let go of, and the other computer did not say that it runs: {}", why_not(&e)),
    };
    Err((format!("{why}. The machine stays stopped here, as it may be running there: if it is not, cont has it go on here"), false))
}
/// What it says is of somebody else: only text.
fn refuses(why: &[u8]) -> String {
    let why: String = String::from_utf8_lossy(why).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("the other computer does not take the machine: {why}")
}
/// If the way broke because the other one refused the machine, why it did.
fn theirs(way: &File) -> Option<String> {
    let mut all = [0; 4096];
    let n = rustix::net::recv(way, &mut all[..], rustix::net::RecvFlags::DONTWAIT).ok()?.0;
    let (first, why) = all[..n].split_first()?;
    (*first == FAILED).then(|| refuses(why))
}

// -------------------------------------------------------------------- the one that receives

/// `-incoming`, and `migrate-incoming`. It listens when this comes back.
pub fn wait_for(e: &Arc<Engine>, uri: &str, ends: bool) -> Result<(), String> {
    {
        let mut now = e.moves.now();
        match now.comes {
            None => return Err("'-incoming' was not specified on the command line".into()),
            Some(true) => return Err("The incoming migration has already been started".into()),
            Some(false) => {}
        }
        if let Some(why) = forbids(e) {
            return Err(why);
        }
        now.comes = Some(true);
        now.count.began = Some(Instant::now());
    }
    // One that could not listen may be tried again.
    let ear = Place::read(uri, false).and_then(Place::listen).inspect_err(|_| e.moves.now().comes = Some(false))?;
    tell(e, "setup");
    let its = e.clone();
    let thread = std::thread::Builder::new().name("move".into()).spawn(move || {
        let e = &*its;
        let came = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let way = ear.hear().map_err(|e| Lost::Nothing(chars::plain(&e)))?;
            tell(e, "active");
            receive(e, &way)
        }));
        let (why, has) = match came.unwrap_or_else(|_| Err(Lost::Nothing("it failed inside".into()))) {
            Ok(()) => return tell(e, "completed"),
            Err(Lost::Nothing(why)) => (why, false),
            Err(Lost::Unsure(why)) => (why, true),
        };
        let why = format!("load of migration failed: {why}");
        tell!("{why}");
        e.moves.now().error.get_or_insert(why);
        tell(e, "failed");
        // One that has the whole machine keeps it, also if it was told to end: it may be the only one.
        if ends && !has {
            e.fails();
        }
    });
    thread.map(|_| ()).map_err(|e| format!("the thread of the move cannot begin: {e}"))
}

/// How the one that receives is left.
enum Lost {
    /// Without a machine.
    Nothing(String),
    /// It has all of it, stopped, and does not know whether it still is of the other one.
    Unsure(String),
}

fn receive(e: &Engine, way: &File) -> Result<(), Lost> {
    let both = answers(way);
    if both {
        watched(way);
    }
    // The other one may be gone, and then nobody has to know.
    let refuse = |why: String| {
        if both {
            let _ = (&*way).write_all(&[&[FAILED], why.as_bytes()].concat());
        }
        Lost::Nothing(why)
    };
    let was = take(e, way).map_err(refuse)?;
    if !both {
        if let Err(why) = drives(e, &was) {
            // It is here whole, and nobody else can say what to do with it.
            e.came(&was, false).map_err(Lost::Nothing)?;
            return Err(Lost::Unsure(format!("{why}. The machine is here whole, and stopped: cont tries it again")));
        }
        return e.came(&was, true).map_err(Lost::Nothing);
    }
    let mut one = [0];
    if let Err(why) = (&*way).write_all(&[HERE]).and_then(|()| (&*way).read_exact(&mut one)) {
        e.came(&was, false).map_err(Lost::Nothing)?;
        let (why, both) = (chars::plain(&why), e.drives.may_be_in_both());
        return Err(Lost::Unsure(format!("the other computer did not say that it lets go of the machine: {why}. It is here whole, and stopped, as it may be running there: if it is not, cont has it go on here{both}")));
    }
    if one[0] != LET_GO {
        return Err(Lost::Nothing("the other computer did not let go of the machine".into()));
    }
    if let Err(why) = drives(e, &was) {
        // Nothing of it ran here, and nothing will: whoever sent it hears this and goes on, or somebody has it go on there.
        let _ = (&*way).write_all(&[&[BACK], why.as_bytes()].concat());
        return Err(Lost::Nothing(why));
    }
    e.came(&was, true).map_err(refuse)?;
    // It runs, whether the other one hears this or not.
    let _ = (&*way).write_all(&[RUNS]);
    Ok(())
}

/// Opens them, as the other one has closed them. With `late-block-activate` a machine that is not to run yet waits for its `cont`.
fn drives(e: &Engine, was: &str) -> Result<(), String> {
    let runs = was == "running" && e.now().after != Some("paused");
    if runs || !e.moves.is_on("late-block-activate") { e.drives.come_back() } else { Ok(()) }
}

fn take(e: &Engine, way: &File) -> Result<String, String> {
    let (mut from, theirs) = In::new(way).map_err(text_of)?;
    if let Some(why) = moving::differs(&about(e).map_err(text_of)?, &theirs) {
        return Err(why);
    }
    let to = memories(e).map_err(text_of)?;
    // Only what this machine has, once, and not much bigger than it is here.
    let mut has: HashMap<String, usize> = states(e, "", false).map_err(text_of)?.into_iter().map(|(n, s)| (n, s.len())).collect();
    let mut not_yet: Vec<&str> = e.moves.with().into_iter().map(|(n, _)| n).collect();
    let (mut all, mut secrets) = (Vec::new(), Secrets::new());
    loop {
        match from.take(&to).map_err(text_of)? {
            Came::Memory => {}
            Came::Round(n) => e.moves.now().count.rounds = n.saturating_add(1),
            Came::State(name, bytes) => {
                let len = has.remove(&name).ok_or_else(|| format!("there came a state of {name:?}, that this machine does not have or had already come"))?;
                // Those are looked at one by one, and no program has any yet when it receives.
                if bytes.len() > len + MORE && name != MARKS {
                    return Err(format!("the state of {name:?} has {} bytes, and here it has {len}", bytes.len()));
                }
                all.push((name, bytes));
            }
            Came::Secret(name, bytes) => {
                let n = not_yet.iter().position(|n| *n == name).ok_or_else(|| format!("it has a {name}, and this machine has none"))?;
                not_yet.swap_remove(n);
                secrets.push((name, bytes));
            }
            Came::End => {
                if let Some(name) = not_yet.first() {
                    return Err(format!("it has no {name}, and this machine has"));
                }
                if let Some(name) = has.keys().min() {
                    return Err(format!("the state of {name:?} did not come"));
                }
                return put(e, all, &secrets).map_err(text_of);
            }
        }
    }
}

// -------------------------------------------------------------------- the orders

/// How a machine is moved if nobody says otherwise. The times are in thousandths of a second, the amounts in bytes, and what is held back in hundredths.
fn at_the_start() -> &'static Json {
    static IS: std::sync::OnceLock<Json> = std::sync::OnceLock::new();
    IS.get_or_init(|| {
        object([
            ("mode", "normal".into()),
            ("max-bandwidth", (128u64 << 20).into()),
            ("max-postcopy-bandwidth", 0.into()),
            ("avail-switchover-bandwidth", 0.into()),
            ("downtime-limit", 300.into()),
            ("xbzrle-cache-size", (64u64 << 20).into()),
            ("direct-io", false.into()),
            ("zero-page-detection", "multifd".into()),
            ("multifd-channels", 2.into()),
            ("multifd-compression", "none".into()),
            ("multifd-zlib-level", 1.into()),
            ("multifd-zstd-level", 1.into()),
            ("multifd-qatzip-level", 1.into()),
            ("tls-creds", "".into()),
            ("tls-hostname", "".into()),
            ("tls-authz", "".into()),
            ("announce-initial", 50.into()),
            ("announce-step", 100.into()),
            ("announce-max", 550.into()),
            ("announce-rounds", 5.into()),
            ("throttle-trigger-threshold", 50.into()),
            ("cpu-throttle-initial", 20.into()),
            ("cpu-throttle-increment", 10.into()),
            ("cpu-throttle-tailslow", false.into()),
            ("max-cpu-throttle", 99.into()),
            ("vcpu-dirty-limit", 1.into()),
            ("x-vcpu-dirty-limit-period", 1000.into()),
            ("x-checkpoint-delay", 20000.into()),
        ])
    })
}

/// The most of a number of bytes in this computer.
const HOST: u64 = i64::MAX as u64;
/// Name, from, to, and of what. Without that it is the other form of the fault.
const LIMITS: &[(&str, u64, u64, Option<&str>)] = &[
    ("throttle-trigger-threshold", 1, 100, Some("")),
    ("cpu-throttle-initial", 1, 99, Some("")),
    ("cpu-throttle-increment", 1, 99, Some("")),
    ("max-bandwidth", 0, HOST, Some(" bytes/second")),
    ("avail-switchover-bandwidth", 0, HOST, Some(" bytes/second")),
    ("downtime-limit", 0, 2_000_000, Some(" ms")),
    ("announce-initial", 0, 100_000, None),
    ("announce-max", 0, 100_000, None),
    ("announce-rounds", 0, 1000, None),
    ("announce-step", 1, 10_000, None),
    ("multifd-channels", 1, 255, None),
    ("multifd-zlib-level", 0, 9, None),
    ("multifd-qatzip-level", 1, 9, None),
    ("multifd-zstd-level", 0, 20, None),
    ("x-vcpu-dirty-limit-period", 1, 1000, None),
];

/// All of them are looked at before any is changed.
fn set(e: &Engine, asked: &Object) -> Result<(), String> {
    let mut now = e.moves.now();
    let mut next = now.how.clone();
    for (name, value) in asked.iter() {
        let value = match value {
            Json::Null => "".into(),
            v => v.clone(),
        };
        let start = at_the_start().get(name);
        let same = start == Some(&value);
        if matches!(name, "tls-creds" | "tls-hostname" | "tls-authz" | "mode" | "multifd-compression" | "direct-io" | "block-bitmap-mapping" | "cpu-throttle-tailslow") && !same {
            return Err(format!("moving a machine with {name} is not there yet"));
        }
        next.set(name, value);
    }
    let of = |name: &str| whole::<u64>(&next, name).or_else(|| whole(at_the_start().object()?, name)).unwrap_or(0);
    let expects = |name: &str, what: String| Err(format!("Parameter '{}' expects {what}", name.replace('-', "_")));
    for (name, from, to, unit) in LIMITS {
        if !(*from..=*to).contains(&of(name)) {
            return expects(name, unit.map_or_else(|| format!("a value between {from} and {to}"), |u| format!("an integer in the range of {from} to {to}{u}")));
        }
    }
    let (first, most) = (of("cpu-throttle-initial"), of("max-cpu-throttle"));
    if !(first..=99).contains(&most) {
        return expects("max-cpu-throttle", "an integer in the range of cpu_throttle_initial to 99".into());
    }
    if of("xbzrle-cache-size") < 4096 || !of("xbzrle-cache-size").is_power_of_two() {
        return expects("xbzrle-cache-size", "a power of two no less than the target page size".into());
    }
    if of("vcpu-dirty-limit") < 1 {
        return Err("Parameter 'vcpu_dirty_limit' must be greater than 1 MB/s".into());
    }
    now.how = next;
    drop(now);
    e.moves.bell.notify_all();
    Ok(())
}

fn turn_on(e: &Engine, all: &[Json]) -> Result<(), String> {
    let mut now = e.moves.now();
    if now.moves() || now.comes == Some(true) && now.status == Some("active") {
        return Err("There's a migration process in progress".into());
    }
    let mut next = now.on.clone();
    for one in all.iter().filter_map(Json::object) {
        let name = text(one, "capability");
        next.retain(|n| n != name);
        if yes(one, "state") == Some(true) {
            if !CAN.contains(&name) {
                return Err(format!("moving a machine with {name} is not there yet"));
            }
            next.push(name.into());
        }
    }
    now.on = next;
    Ok(())
}

/// The names of all of them, as the table of the order has them.
fn capabilities() -> Vec<&'static str> {
    let Kind::List(of) = orders::QUERY_MIGRATE_CAPABILITIES[0].gives else { return Vec::new() };
    let Kind::Object(of) = of.kind() else { return Vec::new() };
    of.members.iter().find_map(|m| if let Kind::Word(all) = m.kind { Some(all.all()) } else { None }).unwrap_or_default().iter().map(|w| w.name.text()).collect()
}

fn told(e: &Engine) -> Json {
    let why = forbids(e).filter(|_| !e.board.is_bare());
    let now = e.moves.now();
    let mut out = Object::new();
    if let Some(why) = why {
        out.set("blocked-reasons", Json::List(vec![why.as_str().into()]));
    }
    let Some(status) = now.status else { return out.into() };
    out.set("status", status.into());
    if let Some(why) = &now.error {
        out.set("error-desc", why.as_str().into());
    }
    let c = &now.count;
    if now.comes.is_some() || !matches!(status, "active" | "pre-switchover" | "device" | "completed" | "cancelling") {
        return out.into();
    }
    let normal = c.sent / 4096;
    let after = c.sent_running.map_or(0, |n| c.sent - n);
    let ram = [
        ("transferred", c.sent.into()),
        ("remaining", c.left.into()),
        ("total", c.all.into()),
        ("duplicate", (c.all / 4096).saturating_sub(normal).into()),
        ("normal", normal.into()),
        ("normal-bytes", (normal * 4096).into()),
        ("dirty-pages-rate", c.written.into()),
        ("mbps", (c.speed as f64 * 8.0 / 1e6).into()),
        ("dirty-sync-count", c.rounds.into()),
        ("postcopy-requests", 0.into()),
        ("page-size", 4096.into()),
        ("multifd-bytes", 0.into()),
        ("pages-per-second", (c.speed / 4096).into()),
        ("precopy-bytes", (c.sent - after).into()),
        ("downtime-bytes", after.into()),
        ("postcopy-bytes", 0.into()),
        ("dirty-sync-missed-zero-copy", 0.into()),
    ];
    out.set("ram", object(ram));
    out.set("setup-time", c.setup.into());
    out.set("total-time", c.total.or_else(|| Some(c.began?.elapsed().as_millis() as u64)).unwrap_or(0).into());
    match (c.down, c.expected) {
        (Some(ms), _) => drop(out.set("downtime", ms.into())),
        (None, Some(ms)) => drop(out.set("expected-downtime", ms.into())),
        _ => {}
    }
    if c.held > 0 {
        out.set("cpu-throttle-percentage", u32::from(c.held).into());
    }
    out.into()
}

/// The address, of either of the two forms.
fn uri(a: &Object) -> Result<String, Fault> {
    match (a.get("uri").and_then(Json::text), a.get("channels").and_then(Json::list)) {
        (Some(uri), None) => Ok(uri.into()),
        (None, Some(_)) => Err("moving a machine by channels is not there yet: give its uri".into()),
        _ => Err(NO_ADDRESS.into()),
    }
}

const ONE_WAY: &str = "not by channels, exec:, vsock: nor rdma:, and one with a drive that can be written in only by file:";

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::MIGRATE, ONE_WAY, |e, a| {
        if yes(a, "resume") == Some(true) {
            return Err("Cannot resume if there is no paused migration".into());
        }
        begin(&e.whole()?, &uri(a)?)?;
        Ok(nothing())
    }),
    Order::lacking(orders::MIGRATE_INCOMING, ONE_WAY, |e, a| {
        wait_for(&e.whole()?, &uri(a)?, yes(a, "exit-on-error") != Some(false))?;
        Ok(nothing())
    }),
    Order::new(orders::MIGRATE_CANCEL, |e, _| {
        let way = {
            let mut now = e.moves.now();
            if now.comes.is_some() || !now.moves() || now.past || std::mem::replace(&mut now.cancel, true) {
                return Ok(nothing());
            }
            now.way.clone()
        };
        tell(e, "cancelling");
        // Whoever waits to write in it or for its answer goes on.
        if let Some(way) = way {
            let _ = rustix::net::shutdown(&*way, rustix::net::Shutdown::Both);
        }
        Ok(nothing())
    }),
    Order::new(orders::MIGRATE_CONTINUE, |e, a| {
        let mut now = e.moves.now();
        let status = now.status.unwrap_or("none");
        if status != text(a, "state") || status != "pre-switchover" {
            return Err(format!("Migration not in expected state: {status}").into());
        }
        now.go_on = true;
        drop(now);
        e.moves.bell.notify_all();
        Ok(nothing())
    }),
    Order::lacking(orders::MIGRATE_SET_CAPABILITIES, "only events, pause-before-switchover, auto-converge, return-path and late-block-activate", |e, a| {
        turn_on(e, a.get("capabilities").and_then(Json::list).unwrap_or_default())?;
        Ok(nothing())
    }),
    Order::lacking(orders::MIGRATE_SET_PARAMETERS, "not TLS, compression, bitmaps, direct-io nor cpu-throttle-tailslow", |e, a| {
        set(e, a)?;
        Ok(nothing())
    }),
    Order::new(orders::QUERY_MIGRATE, |e, _| Ok(told(e))),
    Order::new(orders::QUERY_MIGRATE_CAPABILITIES, |e, _| {
        let now = e.moves.now();
        Ok(Json::List(capabilities().into_iter().map(|n| object([("capability", n.into()), ("state", now.on.iter().any(|o| o == n).into())])).collect()))
    }),
    Order::new(orders::QUERY_MIGRATE_PARAMETERS, |e, _| {
        let mut all = at_the_start().object().cloned().unwrap_or_default();
        e.moves.now().how.iter().for_each(|(name, value)| drop(all.set(name, value.clone())));
        Ok(all.into())
    }),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards::{BOARDS, Wanted};
    use std::os::unix::fs::PermissionsExt;

    /// One without processors: only its devices and whoever talks with it write in its memory.
    fn machine(size: u64, from: Option<&str>) -> Arc<Engine> {
        let board = BOARDS.iter().find(|b| b.is("q35")).unwrap();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&[0xf4; 0x10000]).unwrap();
        let mut firmware = crate::flash::Firmware::default();
        firmware.rom(file.path().to_str().unwrap()).unwrap();
        let mut e = Engine::new(board, Wanted { cpus: 1, held: true, memory: Some(size), firmware, ..Wanted::default() }, None, true, None, Vec::new());
        e.incoming = from.map(String::from);
        let e = e.shared();
        e.make().unwrap();
        e
    }
    /// How a move ended, and why if it did not end well.
    fn ends(e: &Engine) -> (&'static str, String) {
        for _ in 0..2000 {
            let now = e.moves.now();
            let is = now.status.filter(|s| matches!(*s, "completed" | "failed")).map(|s| (s, now.error.clone().unwrap_or_default()));
            drop(now);
            // It is told before the machine goes on as it was.
            if let Some(is) = is.filter(|_| e.now().status != "finish-migrate") {
                return is;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the move does not end");
    }
    fn gives(e: &Arc<Engine>, uri: &str) -> (&'static str, String) {
        begin(e, uri).unwrap();
        ends(e)
    }
    fn comes(e: &Arc<Engine>, uri: &str) -> (&'static str, String) {
        wait_for(e, uri, false).unwrap();
        ends(e)
    }
    fn ram(e: &Engine) -> oxhive_engine_base::Memory {
        e.machine().unwrap().memory_of(oxhive_engine_pci::host::RAM)
    }

    #[test]
    fn one_without_processors_goes_to_a_file_and_comes_back() {
        let at = tempfile::tempdir().unwrap();
        let file = at.path().join("m");
        let uri = format!("file:{}", file.display());
        let one = machine(4 << 20, None);
        // Something at the end of a piece and at the beginning of the next one, and in what a processor does not see.
        for (at, b) in [(0u64, 1u8), ((1 << 20) - 1, 2), (1 << 20, 3), (0xb_8000, 4), ((4 << 20) - 1, 5)] {
            ram(&one).write(at, &[b]).unwrap();
        }
        one.machine().unwrap().clock.set(Ns(12345)).unwrap();
        assert_eq!(gives(&one, &uri), ("completed", String::new()));
        assert_eq!(one.now().status, "postmigrate");
        assert!(!at.path().join("m.new").exists());
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        let two = machine(4 << 20, Some("defer"));
        assert_eq!(comes(&two, &uri).0, "completed");
        let mut b = [0; 2];
        ram(&two).read((1 << 20) - 1, &mut b).unwrap();
        assert_eq!(b, [2, 3]);
        ram(&two).read(0xb_8000, &mut b).unwrap();
        assert_eq!(b, [4, 0]);
        assert_eq!(two.machine().unwrap().clock.now(), Ns(12345));
        assert_eq!(one.machine().unwrap().take(), two.machine().unwrap().take());

        // Of another machine, cut, or of nobody.
        let bad = |size| {
            let e = machine(size, Some("defer"));
            let (status, why) = comes(&e, &uri);
            assert_eq!((status, e.now().status), ("failed", "inmigrate"), "{why}");
            why
        };
        let why = bad(8 << 20);
        assert!(why.contains("the memory") && why.contains("this one has"), "{why}");
        let all = std::fs::read(&file).unwrap();
        for cut in [0, 10, 20, 100, all.len() / 2, all.len() - 1] {
            std::fs::write(&file, &all[..cut]).unwrap();
            bad(4 << 20);
        }
    }

    /// Something with a secret, and what it was told.
    struct Key(Mutex<(Vec<u8>, Vec<&'static str>)>);
    impl Goes for Key {
        fn take(&self) -> Result<Zeroizing<Vec<u8>>, String> {
            let mut k = self.0.lock().unwrap();
            k.1.push("take");
            if k.0.is_empty() { Err("it does not answer".into()) } else { Ok(Zeroizing::new(k.0.clone())) }
        }
        fn put(&self, state: &[u8]) -> Result<(), String> {
            let mut k = self.0.lock().unwrap();
            k.1.push("put");
            k.0 = state.to_vec();
            Ok(())
        }
        fn goes_on(&self) -> Result<(), String> {
            self.0.lock().unwrap().1.push("goes on");
            Ok(())
        }
    }
    fn key(e: &Engine, name: &'static str, secret: &[u8]) -> Arc<Key> {
        let k = Arc::new(Key(Mutex::new((secret.to_vec(), Vec::new()))));
        e.moves.add(name, k.clone());
        k
    }

    #[test]
    fn what_is_of_no_device_goes_too() {
        let at = tempfile::tempdir().unwrap();
        let uri = format!("file:{}", at.path().join("m").display());
        let told = |k: &Key| std::mem::take(&mut k.0.lock().unwrap().1);

        let one = machine(1 << 20, None);
        let (a, b) = (key(&one, "tpm", b"a key"), key(&one, "other", &[7; 5000]));
        assert_eq!((gives(&one, &uri).1.as_str(), told(&a), told(&b)), ("", vec!["take"], vec!["take"]));

        let two = machine(1 << 20, Some("defer"));
        let (c, d) = (key(&two, "tpm", &[]), key(&two, "other", &[]));
        assert_eq!(comes(&two, &uri).0, "completed");
        assert_eq!((c.0.lock().unwrap().0.as_slice(), d.0.lock().unwrap().0.as_slice()), (&b"a key"[..], &[7; 5000][..]));
        // Here it goes on only when somebody says so.
        one.go(true).unwrap();
        assert_eq!((told(&a), told(&b)), (vec!["goes on"], vec!["goes on"]));

        // One too many, or too few: none of them is touched.
        for names in [&["tpm"][..], &["tpm", "other", "third"], &["tpm", "third"]] {
            let e = machine(1 << 20, Some("defer"));
            let all: Vec<_> = names.iter().map(|n| key(&e, n, &[])).collect();
            let (status, said) = comes(&e, &uri);
            assert!(status == "failed" && (said.contains("it has a ") || said.contains("it has no ")), "{said}");
            assert!(all.iter().all(|k| told(k).is_empty()));
        }
        // One that cannot be taken: the other one goes on, and there is no file.
        let e = machine(1 << 20, None);
        let (a, b) = (key(&e, "tpm", b"a key"), key(&e, "other", &[]));
        let none = at.path().join("none");
        let (_, why) = gives(&e, &format!("file:{}", none.display()));
        assert_eq!((why.as_str(), told(&a), told(&b), none.exists(), at.path().join("none.new").exists()), ("the other: it does not answer", vec!["take", "goes on"], vec!["take"], false, false));
        assert_eq!(e.now().status, "prelaunch");
    }

    #[test]
    fn one_that_cannot_be_written_goes_on() {
        let e = machine(1 << 20, None);
        let a = key(&e, "tpm", b"a key");
        let why = begin(&e, "file:/nowhere/m").unwrap_err();
        assert!(why.contains("/nowhere/m': No such file"), "{why}");
        assert_eq!((e.now().status, e.moves.now().status), ("prelaunch", Some("failed")));
        // Its place is a folder: that is seen only when all of it was written.
        let at = tempfile::tempdir().unwrap();
        std::fs::create_dir(at.path().join("m")).unwrap();
        std::fs::write(at.path().join("m/one"), b"x").unwrap();
        let (status, why) = gives(&e, &format!("file:{}", at.path().join("m").display()));
        assert_eq!((status, e.now().status), ("failed", "prelaunch"), "{why}");
        assert!(at.path().join("m/one").exists() && !at.path().join("m.new").exists());
        assert_eq!(a.0.lock().unwrap().1, ["take", "goes on"]);
    }
}
