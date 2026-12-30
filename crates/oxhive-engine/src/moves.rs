// Spec: docs/engine-specs/qmp.md
//! The machine to a file, and out of it in another program: `migrate` with `file:PATH`, and `-incoming`. The simplest move that is true: it stops, all of it is written, and it goes on somewhere else. Any other way is refused.
//!
//! **Two never have it.** Whoever gave it away has it stopped and its images locked until it ends or somebody says `cont`, so the other one cannot open them before. The file has its name only when it is
//! whole, and is read only by a machine that is the same one.
//!
//! What goes with it and is not of a device (the keys of a TPM, that another process has) is a [`Goes`]. It is at the end of the file, after the memory, and only its owner and what wipes it have it here.
use crate::engine::{Engine, For};
use crate::heard::What;
use crate::processors::Processors;
use oxhive_engine_base::{Machine, Memory, Ns};
use oxhive_engine_pci::host::RAM;
use oxhive_engine_talk::json::{Json, Object, nothing, object, text};
use oxhive_engine_talk::qmp::{Order, orders};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Take, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

const MARK: &[u8; 16] = b"Oxhive machine 1";
/// The mark, how long the file is, and where its end begins.
const HEAD: usize = 32;
/// A state longer than this is of nobody.
const LONGEST: u32 = 64 << 20;
const MOST_STATES: u32 = 4096;
const PIECE: usize = 1 << 20;
const PAGE: usize = 4096;
/// How long the drives have to end what they had under way.
const DRIVES: Duration = Duration::from_secs(30);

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

/// How the last one went.
#[derive(Default)]
struct Now {
    status: Option<&'static str>,
    text: String,
    total: Duration,
    stopped: Duration,
}

#[derive(Default)]
pub struct Moves {
    now: Mutex<Now>,
    /// Where it comes from: `defer` until an order says it. `None` if this machine begins here.
    pub from: Option<String>,
    with: Mutex<Vec<(&'static str, Arc<dyn Goes>)>>,
    /// Those that were taken and are not here until they go on.
    taken: Mutex<Vec<Arc<dyn Goes>>>,
}

type States = Vec<(String, Vec<u8>)>;

/// Only a file, and all of it.
pub fn path(uri: &str) -> Result<PathBuf, String> {
    match uri.strip_prefix("file:").filter(|p| !p.is_empty()) {
        Some(p) if p.contains(",offset=") => Err("only from the beginning of the file: an offset is not there yet".into()),
        Some(p) => Ok(p.into()),
        None => Err(format!("a move by '{uri}' is not there yet: only file:PATH")),
    }
}

fn plain(e: std::io::Error) -> String {
    crate::chars::plain(&e)
}

// ---------------------------------------------------------------- the file

struct Out(BufWriter<File>);
impl Out {
    fn bytes(&mut self, b: &[u8]) -> Result<(), String> {
        self.0.write_all(b).map_err(plain)
    }
    fn number(&mut self, n: u64) -> Result<(), String> {
        self.bytes(&n.to_le_bytes())
    }
    fn text(&mut self, b: &[u8]) -> Result<(), String> {
        self.number(b.len() as u64)?;
        self.bytes(b)
    }
    fn states(&mut self, all: &States) -> Result<(), String> {
        self.number(all.len() as u64)?;
        all.iter().try_for_each(|(name, state)| {
            self.text(name.as_bytes())?;
            self.text(state)
        })
    }
}

struct In(BufReader<Take<File>>);
impl In {
    fn number(&mut self) -> Result<u64, String> {
        let mut b = [0; 8];
        self.0.read_exact(&mut b).map_err(plain)?;
        Ok(u64::from_le_bytes(b))
    }
    fn bytes(&mut self, most: u32) -> Result<Vec<u8>, String> {
        let n = self.number()?;
        if n > most.into() {
            return Err("it has something longer than it may be".into());
        }
        let mut b = vec![0; n as usize];
        self.0.read_exact(&mut b).map_err(plain)?;
        Ok(b)
    }
    fn text(&mut self) -> Result<String, String> {
        String::from_utf8(self.bytes(4096)?).map_err(|_| "it has a name that is none".into())
    }
    fn states(&mut self) -> Result<States, String> {
        let n = self.number()?;
        if n > MOST_STATES.into() {
            return Err("it has more states than a machine".into());
        }
        (0..n).map(|_| Ok((self.text()?, self.bytes(LONGEST)?))).collect()
    }
}

/// The end of the file. It does not go by a [`BufReader`] or a [`BufWriter`], whose copies nobody wipes.
fn write_end(file: &mut File, all: &Secrets) -> Result<(), String> {
    file.write_all(&(all.len() as u64).to_le_bytes()).map_err(plain)?;
    for (name, state) in all {
        for b in [name.as_bytes(), state.as_slice()] {
            file.write_all(&(b.len() as u64).to_le_bytes()).and_then(|()| file.write_all(b)).map_err(plain)?;
        }
    }
    Ok(())
}
fn read_end(file: &File, mut at: u64, len: u64) -> Result<Secrets, String> {
    let mut piece = |n: u64| {
        if n > u64::from(LONGEST).min(len.saturating_sub(at)) {
            return Err("it has something longer than it may be".to_string());
        }
        let mut b = Zeroizing::new(vec![0; n as usize]);
        file.read_exact_at(&mut b, at).map_err(plain)?;
        at += n;
        Ok(b)
    };
    let number = |b: Zeroizing<Vec<u8>>| b.first_chunk().map_or(0, |b| u64::from_le_bytes(*b));
    let mut all = Secrets::new();
    for _ in 0..number(piece(8)?).min(MOST_STATES.into()) {
        let n = number(piece(8)?);
        let name = String::from_utf8(piece(n)?.to_vec()).map_err(|_| "it has a name that is none")?;
        let n = number(piece(8)?);
        all.push((name, piece(n)?));
    }
    if at != len {
        return Err("it has more than a machine".into());
    }
    Ok(all)
}

/// What has to be the same at both ends. The names of the devices are looked at with their states.
fn same(e: &Engine, memory: &Memory) -> Vec<(&'static str, String)> {
    let pieces: Vec<String> = memory.pieces().map(|(at, p, _)| format!("{at:x}+{:x}", p.len())).collect();
    let mut all = vec![("machine", e.board.name.into()), ("processors", e.wanted.cpus.to_string()), ("memory", pieces.join(" "))];
    // Also what was put in later: the other one has to begin with it, in the same place.
    let (seats, plugged) = e.places();
    all.push(("number of devices in its buses", seats.len().to_string()));
    all.extend(seats.into_iter().map(|s| ("device in its buses", s)));
    all.push(("order of the buses where ACPI plugs", plugged));
    all
}
fn whole(machine: &Machine) -> Memory {
    // That of a PC is in a space of its own: in the one of the processors some of it is hidden.
    let ram = machine.memory_of(RAM);
    if ram.pieces().next().is_some() { ram } else { machine.memory() }
}
fn since_1970() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
}

/// The machine is stopped, and nothing of it is under way.
fn write(e: &Engine, machine: &Machine, processors: Option<&Processors>, more: &Secrets, to: &Path) -> Result<(), String> {
    // Beside it, so that giving it its name is only that.
    let mut beside = to.as_os_str().to_owned();
    beside.push(".new");
    let beside = PathBuf::from(beside);
    let done = (|| {
        // The memory of a guest has its secrets.
        use std::os::unix::fs::OpenOptionsExt;
        let file = File::options().write(true).create(true).truncate(true).mode(0o600).open(&beside).map_err(plain)?;
        let mut out = Out(BufWriter::with_capacity(PIECE, file));
        let memory = whole(machine);
        out.bytes(MARK)?;
        // How long it is and where its end begins, once they are known.
        out.number(0)?;
        out.number(0)?;
        for (_, value) in same(e, &memory) {
            out.text(value.as_bytes())?;
        }
        out.number(machine.clock.now().0)?;
        out.number(since_1970())?;
        out.states(&machine.take())?;
        out.states(&processors.map_or(Ok(Vec::new()), Processors::take).map_err(|e| e.to_string())?)?;
        let mut room = vec![0; PIECE];
        for (at, piece, _) in memory.pieces() {
            let len = piece.len();
            for from in (0..len).step_by(PIECE) {
                let now = &mut room[..PIECE.min(len - from)];
                memory.read(at + from as u64, now).map_err(|_| "its memory cannot be read")?;
                // Runs of pages that have something.
                let mut n = 0;
                while n < now.len() {
                    let end = |n: usize| (n + PAGE).min(now.len());
                    let is_empty = |n: usize| now[n..end(n)].iter().all(|b| *b == 0);
                    if is_empty(n) {
                        n = end(n);
                        continue;
                    }
                    let first = n;
                    while n < now.len() && !is_empty(n) {
                        n = end(n);
                    }
                    out.number(at + (from + first) as u64)?;
                    out.text(&now[first..n])?;
                }
            }
        }
        out.number(u64::MAX)?;
        let mut file = out.0.into_inner().map_err(|e| plain(e.into_error()))?;
        let end = file.stream_position().map_err(plain)?;
        write_end(&mut file, more)?;
        let len = file.stream_position().map_err(plain)?;
        file.seek(SeekFrom::Start(MARK.len() as u64)).map_err(plain)?;
        [len, end].iter().try_for_each(|n| file.write_all(&n.to_le_bytes())).and_then(|()| file.sync_all()).map_err(plain)?;
        std::fs::rename(&beside, to).map_err(plain)?;
        // The name too is there after a power cut.
        let folder = to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        File::open(folder).and_then(|f| f.sync_all()).map_err(plain)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done.map_err(|e| format!("{}: {e}", to.display()))
}

/// Into a machine that has just been made and does not run.
fn bring(e: &Engine, machine: &Arc<Machine>, processors: Option<&Processors>, path: &Path) -> Result<(), String> {
    let mut file = File::open(path).map_err(plain)?;
    let len = file.metadata().map_err(plain)?.len();
    let mut head = [0; HEAD];
    file.read_exact(&mut head).map_err(|_| "it is not a machine")?;
    let (mark, rest) = head.split_at(MARK.len());
    if mark != MARK {
        return Err("it is not a machine".into());
    }
    let [said, end] = [0, 8].map(|n| rest[n..].first_chunk().map_or(0, |b| u64::from_le_bytes(*b)));
    if said != len || !(HEAD as u64..=len).contains(&end) {
        return Err("it is not whole".into());
    }
    let more = read_end(&file, end, len)?;
    let mut from = In(BufReader::with_capacity(PIECE, file.take(end - HEAD as u64)));
    let memory = whole(machine);
    for (what, ours) in same(e, &memory) {
        let its = from.text()?;
        if its != ours {
            return Err(format!("it is of a machine with another {what}: {its}, and here it is {ours}"));
        }
    }
    let (clock, _) = (Ns(from.number()?), from.number()?);
    let (devices, cpus) = (from.states()?, from.states()?);
    if let Some((name, _)) = devices.iter().find(|(n, _)| machine.slot(n).is_none()) {
        return Err(format!("it has a {name}, and this machine has none"));
    }
    if let Some(s) = machine.slots().iter().find(|s| !devices.iter().any(|(n, _)| n == s.name())) {
        return Err(format!("it has no {}, and this machine has", s.name()));
    }
    let here = e.moves.with();
    if let Some((name, _)) = more.iter().find(|(n, _)| !here.iter().any(|(h, _)| h == n)) {
        return Err(format!("it has a {name}, and this machine has none"));
    }
    if let Some((name, _)) = here.iter().find(|(h, _)| more.iter().filter(|(n, _)| h == n).count() != 1) {
        return Err(format!("it has not one {name}, and this machine has"));
    }
    // From here on it changes. The devices look at the memory when they have their state.
    loop {
        let at = from.number()?;
        if at == u64::MAX {
            break;
        }
        memory.write(at, &from.bytes(PIECE as u32)?).map_err(|_| "it has more memory than this machine")?;
    }
    machine.clock.set(clock).map_err(|e| e.to_string())?;
    machine.put(&devices).map_err(|e| e.to_string())?;
    if let Some(p) = processors {
        p.put(&cpus).map_err(|e| e.to_string())?;
    }
    for (name, one) in &here {
        if let Some((_, state)) = more.iter().find(|(n, _)| n == name) {
            one.put(state).map_err(|e| format!("the {name}: {e}"))?;
        }
    }
    // It is not read again, and the kernel does not have to keep it.
    let _ = rustix::fs::fadvise(from.0.get_ref().get_ref().as_fd(), 0, None, rustix::fs::Advice::DontNeed);
    Ok(())
}

// ---------------------------------------------------------------- the orders

impl Moves {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn set(&self, status: &'static str) {
        self.now().status = Some(status);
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
}

impl Engine {
    /// The machine comes from a file, and is left stopped.
    pub fn bring(&self, uri: &str) -> Result<(), String> {
        let path = path(uri)?;
        self.moves.set("active");
        let began = Instant::now();
        let machine = self.machine().ok_or("there is no machine yet")?;
        let done = bring(self, machine, self.processors.get(), &path).map_err(|e| format!("{}: {e}", path.display()));
        let mut now = self.moves.now();
        now.total = began.elapsed();
        now.status = Some(if done.is_ok() { "completed" } else { "failed" });
        now.text = done.as_ref().err().cloned().unwrap_or_default();
        done
    }
    /// Gives it to a file. If it cannot, it goes on as it was.
    pub fn give(&self, to: &Path) {
        let Ok(hand) = self.takes(For::Move) else { return };
        let was = self.now().status;
        let began = Instant::now();
        let done = (|| {
            if !matches!(was, "running" | "paused" | "prelaunch") {
                return Err(format!("a machine that is '{was}' cannot be moved"));
            }
            let machine = self.machine().ok_or("there is no machine yet")?;
            if let Some(why) = self.lends.stays() {
                return Err(why);
            }
            self.moves.set("active");
            if was == "running" {
                self.turn(false)?;
            }
            let late = self.drives.hold(DRIVES);
            if !late.is_empty() {
                return Err(format!("the drive {} does not end what it had under way", late.join(" and the drive ")));
            }
            self.still()?;
            self.drives.flush()?;
            write(self, machine, self.processors.get(), &self.moves.take()?, to)
        })();
        let stopped = began.elapsed();
        match &done {
            Ok(()) => {
                self.now().status = "postmigrate";
                if was == "running" {
                    self.says("STOP", None);
                }
            }
            Err(why) => {
                eprintln!("migrate: {why}");
                if let Err(why) = self.moves.goes_on().and_then(|()| if was == "running" { self.turn(true) } else { Ok(()) }) {
                    self.broken(&hand, &why);
                }
            }
        }
        let mut m = self.moves.now();
        (m.total, m.stopped) = (stopped, stopped);
        m.text = done.as_ref().err().cloned().unwrap_or_default();
        m.status = Some(if done.is_ok() { "completed" } else { "failed" });
    }
}

fn uri(a: &Object) -> Result<&str, String> {
    if a.get("channels").is_some() {
        return Err("'channels' are not there yet: say 'uri'".into());
    }
    if a.get("uri").is_none() {
        return Err("need either 'uri' or 'channels' argument".into());
    }
    Ok(text(a, "uri"))
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::MIGRATE, "only to a file, with the machine stopped", |e, a| {
        let to = path(uri(a)?)?;
        if a.get("resume") == Some(&Json::Bool(true)) {
            return Err("no move of this program can be resumed".into());
        }
        {
            let mut now = e.moves.now();
            if matches!(now.status, Some("setup" | "active")) {
                return Err("There's a migration process in progress".into());
            }
            *now = Now { status: Some("setup"), ..Now::default() };
        }
        e.heard().say(What::Move(to));
        Ok(nothing())
    }),
    Order::lacking(orders::MIGRATE_INCOMING, "only from a file", |e, a| {
        let uri = uri(a)?;
        {
            let _hand = e.takes(For::Order)?;
            if e.now().status != "inmigrate" {
                return Err("'-incoming' was not specified on the command line".into());
            }
            e.bring(uri)?;
            e.now().status = "paused";
        }
        if !e.waits() {
            e.go(true)?;
        }
        Ok(nothing())
    }),
    Order::new(orders::QUERY_MIGRATE, |e, _| {
        let now = e.moves.now();
        let Some(status) = now.status else { return Ok(nothing()) };
        let ms = |d: Duration| Json::from(d.as_millis() as u64);
        let mut out = vec![("status", status.into())];
        match status {
            "completed" => out.extend([("total-time", ms(now.total)), ("downtime", ms(now.stopped))]),
            "failed" => out.push(("error-desc", now.text.as_str().into())),
            _ => {}
        }
        Ok(object(out))
    }),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards::{BOARDS, Wanted};

    fn machine(size: u64) -> Engine {
        let board = BOARDS.iter().find(|b| b.is("q35")).unwrap();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&[0xf4; 0x10000]).unwrap();
        let mut firmware = crate::flash::Firmware::default();
        firmware.rom(file.path().to_str().unwrap()).unwrap();
        let e = Engine::new(board, Wanted { cpus: 1, held: true, memory: Some(size), firmware, ..Wanted::default() }, None, true, None, Vec::new());
        e.make().unwrap();
        e
    }

    #[test]
    fn a_machine_goes_to_a_file_and_comes_back() {
        let at = tempfile::tempdir().unwrap();
        let file = at.path().join("m");
        let one = machine(4 << 20);
        let ram = whole(one.machine().unwrap());
        // Something at the end of a piece and at the beginning of the next one, and in what a processor does not see.
        for (at, b) in [(0u64, 1u8), ((1 << 20) - 1, 2), (1 << 20, 3), (0xb_8000, 4), ((4 << 20) - 1, 5)] {
            ram.write(at, &[b]).unwrap();
        }
        one.machine().unwrap().clock.set(Ns(12345)).unwrap();
        one.give(&file);
        assert_eq!(one.moves.now().text, "");
        assert_eq!(one.now().status, "postmigrate");
        assert!(!at.path().join("m.new").exists());

        let two = machine(4 << 20);
        let uri = format!("file:{}", file.display());
        two.bring(&uri).unwrap();
        let ram = whole(two.machine().unwrap());
        let mut b = [0; 2];
        ram.read((1 << 20) - 1, &mut b).unwrap();
        assert_eq!(b, [2, 3]);
        ram.read(0xb_8000, &mut b).unwrap();
        assert_eq!(b, [4, 0]);
        assert_eq!(two.machine().unwrap().clock.now(), Ns(12345));
        assert_eq!(one.machine().unwrap().take(), two.machine().unwrap().take());

        // Of another machine, cut, or of nobody.
        let bad = |e: &Engine| e.bring(&uri).unwrap_err();
        assert!(bad(&machine(8 << 20)).contains("with another memory"));
        let all = std::fs::read(&file).unwrap();
        for cut in [0, 10, 20, 100, all.len() / 2, all.len() - 1] {
            std::fs::write(&file, &all[..cut]).unwrap();
            let e = machine(4 << 20);
            let said = bad(&e);
            assert!(said.contains("is not") || said.contains("whole buffer"), "{cut}: {said}");
            let mut b = [1];
            whole(e.machine().unwrap()).read(0, &mut b).unwrap();
            assert_eq!(b, [0]);
        }
        assert!(path("tcp:1:2").unwrap_err().contains("only file:PATH") && path("file:").is_err() && path("file:/x,offset=1").is_err());
    }

    /// Something with a secret, and what it was told.
    #[derive(Default)]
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
        use std::os::unix::fs::PermissionsExt;
        let at = tempfile::tempdir().unwrap();
        let file = at.path().join("m");
        let uri = format!("file:{}", file.display());
        let told = |k: &Key| std::mem::take(&mut k.0.lock().unwrap().1);

        let one = machine(1 << 20);
        let (a, b) = (key(&one, "tpm", b"a key"), key(&one, "other", &[7; 5000]));
        one.give(&file);
        assert_eq!((one.moves.now().text.as_str(), told(&a), told(&b)), ("", vec!["take"], vec!["take"]));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        let two = machine(1 << 20);
        let (c, d) = (key(&two, "tpm", &[]), key(&two, "other", &[]));
        two.bring(&uri).unwrap();
        assert_eq!((c.0.lock().unwrap().0.as_slice(), d.0.lock().unwrap().0.as_slice()), (&b"a key"[..], &[7; 5000][..]));
        // Here it goes on only when somebody says so.
        one.go(true).unwrap();
        assert_eq!((told(&a), told(&b)), (vec!["goes on"], vec!["goes on"]));

        // One too many, or too few: nothing changes.
        for names in [&["tpm"][..], &["tpm", "other", "third"], &["tpm", "third"]] {
            let e = machine(1 << 20);
            let all: Vec<_> = names.iter().map(|n| key(&e, n, &[])).collect();
            let said = e.bring(&uri).unwrap_err();
            assert!(said.contains("it has "), "{said}");
            assert!(all.iter().all(|k| told(k).is_empty()));
        }
        // One that cannot be taken: the other one goes on, and there is no file.
        let e = machine(1 << 20);
        let (a, b) = (key(&e, "tpm", b"a key"), key(&e, "other", &[]));
        let none = at.path().join("none");
        e.give(&none);
        assert_eq!((e.moves.now().text.as_str(), told(&a), told(&b), none.exists()), ("the other: it does not answer", vec!["take", "goes on"], vec!["take"], false));
        // Neither if it cannot be written.
        let e = machine(1 << 20);
        let a = key(&e, "tpm", b"a key");
        e.give(Path::new("/nowhere/m"));
        assert_eq!(told(&a), ["take", "goes on"]);
    }

    #[test]
    fn one_that_cannot_be_written_goes_on() {
        let e = machine(1 << 20);
        e.give(Path::new("/nowhere/m"));
        assert_eq!((e.now().status, e.moves.now().status), ("prelaunch", Some("failed")));
        assert!(e.moves.now().text.starts_with("/nowhere/m: No such file"));
    }
}
