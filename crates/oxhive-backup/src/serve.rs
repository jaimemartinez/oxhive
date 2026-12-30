//! Shares the disks of a backup, only to be read, with a QEMU that starts from them (NBD).
//!
//! Whoever reads gets checked data or an error, and always one of the two within `PATIENCE`:
//! a request without an answer would hold up all of QEMU, while an error only pauses the machine.
//! With several repositories, the next one is asked for what the first cannot give.

use crate::Reader;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const OPTION: u64 = 0x4948_4156_454F_5054; // "IHAVEOPT"
const REPLY: u64 = 0x0003_e889_0455_65a9;
/// Has flags, read only, and several connections see the same.
const FLAGS: u16 = 1 | 1 << 1 | 1 << 8;
/// Longest request, which is what QEMU sends at most.
const LONGEST: u32 = 32 << 20;
/// How long a request waits for a repository that fails or does not answer.
const PATIENCE: Duration = Duration::from_secs(12);
const RETRY: Duration = Duration::from_millis(500);
const WORKERS: usize = 6;
/// What cannot be read from the backups. Not the usual one (5, EIO): QEMU repeats this number when it pauses the machine, and that one is
/// what the drive of the machine would say.
const AWAY: u32 = 108; // ESHUTDOWN
const EPERM: u32 = 1;
const EINVAL: u32 = 22;

pub trait Conn: Read + Write + Send + 'static {
    fn twin(&self) -> std::io::Result<Box<dyn Conn>>;
}

impl Conn for std::net::TcpStream {
    fn twin(&self) -> std::io::Result<Box<dyn Conn>> {
        Ok(Box::new(self.try_clone()?))
    }
}

#[cfg(unix)]
impl Conn for std::os::unix::net::UnixStream {
    fn twin(&self) -> std::io::Result<Box<dyn Conn>> {
        Ok(Box::new(self.try_clone()?))
    }
}

/// Where a disk is read from.
pub trait Disk: Send + Sync {
    fn size(&self) -> u64;
    /// All of it and right, or an error.
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()>;
    /// Where to try whether it can be read again, if it is not known what failed.
    fn first_data(&self) -> Option<u64> {
        Some(0)
    }
    /// For one that keeps pieces, which say nothing of where they came from: whether that answers now.
    fn answers(&self) -> bool {
        true
    }
}

impl Disk for Reader {
    fn size(&self) -> u64 {
        self.size
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        Reader::read(self, at, buf)
    }

    fn first_data(&self) -> Option<u64> {
        Reader::first_data(self)
    }
}

/// One disk and the places that have it, best first.
pub struct Export {
    size: u64,
    from: Vec<Box<dyn Disk>>,
}

impl Export {
    pub fn new(from: Vec<Reader>) -> Result<Self> {
        Self::of(from.into_iter().map(|r| Box::new(r) as Box<dyn Disk>).collect())
    }

    pub fn of(from: Vec<Box<dyn Disk>>) -> Result<Self> {
        let size = from.first().context("nowhere to read the disk from")?.size();
        ensure!(from.iter().all(|r| r.size() == size), "the copies of the disk differ in size");
        Ok(Self { size, from })
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        let mut first = None;
        for r in &self.from {
            match r.read(at, buf) {
                Ok(()) => return Ok(()),
                Err(e) => first = first.or(Some(e)),
            }
        }
        Err(first.expect("there is at least one"))
    }
}

#[derive(Clone, Debug)]
struct Trouble {
    why: String,
    export: String,
    at: u64,
}

type Out = Arc<Mutex<Box<dyn Conn>>>;

/// A request without an answer yet.
struct Waiting {
    since: Instant,
    out: Out,
    handle: [u8; 8],
}

pub struct Server {
    exports: HashMap<String, Export>,
    /// Whoever takes one out answers it.
    open: Mutex<BTreeMap<u64, Waiting>>,
    trouble: Mutex<Option<Trouble>>,
    next: AtomicU64,
    /// Requests that ended with an error.
    failures: AtomicU64,
    under_way: Mutex<UnderWay>,
    patience: Duration,
    /// What does not answer, for people.
    what: String,
}

fn reply(out: &Out, handle: [u8; 8], error: u32, data: &[u8]) -> Result<()> {
    let mut m = Vec::with_capacity(16 + data.len());
    m.extend(0x6744_6698u32.to_be_bytes());
    m.extend(error.to_be_bytes());
    m.extend(handle);
    m.extend(data);
    Ok(out.lock().unwrap().write_all(&m)?)
}

fn take<const N: usize>(s: &mut dyn Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    s.read_exact(&mut b)?;
    Ok(b)
}

/// QEMU may ask for one thing in several pieces, and says that it failed once it has the answer to them all: maybe long after the first error.
#[derive(Default)]
struct UnderWay {
    requests: BTreeSet<u64>,
    /// Errors in all by then, and the first request that came later.
    failed: VecDeque<(u64, u64)>,
    settled: u64,
}

impl UnderWay {
    fn settled(&mut self) -> u64 {
        let first = self.requests.first().copied().unwrap_or(u64::MAX);
        while let Some(f) = self.failed.pop_front_if(|f| f.1 <= first) {
            self.settled = f.0;
        }
        self.settled
    }
}

struct Ask {
    number: u64,
    at: u64,
    len: u32,
}

impl Server {
    pub fn new(exports: HashMap<String, Export>) -> Arc<Self> {
        Self::with_patience(exports, PATIENCE, "the repository of the backups")
    }

    /// Of something that is not a repository.
    pub fn of(exports: HashMap<String, Export>, what: &str) -> Arc<Self> {
        Self::with_patience(exports, PATIENCE, what)
    }

    fn with_patience(exports: HashMap<String, Export>, patience: Duration, what: &str) -> Arc<Self> {
        let s = Arc::new(Self { what: what.into(), exports, open: Default::default(), trouble: Default::default(), next: Default::default(), failures: Default::default(), under_way: Default::default(), patience });
        let weak = Arc::downgrade(&s);
        std::thread::spawn(move || {
            while let Some(s) = weak.upgrade() {
                s.give_up();
                drop(s);
                std::thread::sleep(RETRY);
            }
        });
        let weak = Arc::downgrade(&s);
        std::thread::spawn(move || {
            while let Some(s) = weak.upgrade() {
                s.ask_again();
                drop(s);
                std::thread::sleep(RETRY * 2);
            }
        });
        s
    }

    /// Why the disks cannot be read now, if they cannot.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().as_ref().map(|t| t.why.clone())
    }

    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::Relaxed)
    }

    /// The errors for which all that was asked together with them has been answered too. Whoever asked may not have read it yet.
    pub fn settled(&self) -> u64 {
        self.under_way.lock().unwrap().settled()
    }

    fn failed(&self) {
        let mut u = self.under_way.lock().unwrap();
        let all = self.failures.fetch_add(1, Ordering::Relaxed) + 1;
        let next = self.next.load(Ordering::Relaxed);
        match u.failed.back_mut() {
            Some(last) if last.1 == next => *last = (all, next),
            _ => u.failed.push_back((all, next)),
        }
    }

    /// Answers with an error what has waited too long, such as with a network drive that hangs.
    fn give_up(&self) {
        let late: Vec<_> = {
            let mut open = self.open.lock().unwrap();
            // With room for the error of the repository itself, which says more.
            let late: Vec<u64> = open.iter().filter(|(_, o)| o.since.elapsed() > self.patience + RETRY * 4).map(|(n, _)| *n).collect();
            late.iter().filter_map(|n| Some((*n, open.remove(n)?))).collect()
        };
        for (n, Waiting { out, handle, .. }) in late {
            self.trouble.lock().unwrap().get_or_insert_with(|| Trouble { why: format!("{} does not answer", self.what), export: String::new(), at: 0 });
            self.failed();
            let _ = reply(&out, handle, AWAY, &[]);
            self.under_way.lock().unwrap().requests.remove(&n);
        }
    }

    /// Notices that what failed can be read again, even if nobody asks for it meanwhile.
    fn ask_again(&self) {
        let Some(t) = self.trouble.lock().unwrap().clone() else { return };
        let mut piece = [0; 512];
        let good = match self.exports.get(&t.export) {
            Some(e) => e.from.iter().any(|d| d.answers()) && e.read(t.at.min(e.size.saturating_sub(512)), &mut piece[..e.size.min(512) as usize]).is_ok(),
            // It is not known which one failed: some data of each one.
            None => self.exports.values().all(|e| e.from.iter().any(|d| d.answers()) && e.from[0].first_data().is_none_or(|at| e.read(at, &mut piece[..(e.size - at).min(512) as usize]).is_ok())),
        };
        if good {
            *self.trouble.lock().unwrap() = None;
        }
    }

    fn answer(&self, name: &str, a: &Ask) {
        let e = &self.exports[name];
        let start = Instant::now();
        let mut buf = vec![0; a.len as usize];
        let read = loop {
            match e.read(a.at, &mut buf) {
                Err(_) if start.elapsed() < self.patience && self.open.lock().unwrap().contains_key(&a.number) => std::thread::sleep(RETRY),
                done => break done,
            }
        };
        if let Err(e) = &read {
            *self.trouble.lock().unwrap() = Some(Trouble { why: format!("{e:#}"), export: name.into(), at: a.at });
        }
        // It may have been answered already as lost.
        let Some(Waiting { out, handle, .. }) = self.open.lock().unwrap().remove(&a.number) else { return };
        let _ = match read {
            Ok(()) => reply(&out, handle, 0, &buf),
            Err(_) => {
                self.failed();
                reply(&out, handle, AWAY, &[])
            }
        };
        self.under_way.lock().unwrap().requests.remove(&a.number);
    }

    /// Attends one connection until it is closed.
    pub fn attend(self: &Arc<Self>, mut s: Box<dyn Conn>) -> Result<()> {
        let name = self.negotiate(&mut *s)?;
        let size = self.exports[&name].size;
        let out: Out = Arc::new(Mutex::new(s.twin()?));
        let (tx, rx) = mpsc::channel::<Ask>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..WORKERS {
            let (this, rx, name) = (self.clone(), rx.clone(), name.clone());
            std::thread::spawn(move || {
                loop {
                    let next = rx.lock().unwrap().recv();
                    match next {
                        Ok(a) => this.answer(&name, &a),
                        Err(_) => return,
                    }
                }
            });
        }
        loop {
            let h: [u8; 28] = take(&mut s)?;
            ensure!(h[..4] == 0x2560_9513u32.to_be_bytes(), "unexpected request");
            let kind = u16::from_be_bytes(h[6..8].try_into()?);
            let handle: [u8; 8] = h[8..16].try_into()?;
            let at = u64::from_be_bytes(h[16..24].try_into()?);
            let len = u32::from_be_bytes(h[24..].try_into()?);
            match kind {
                0 if len > LONGEST || at.checked_add(len.into()).is_none_or(|end| end > size) => reply(&out, handle, EINVAL, &[])?,
                0 => {
                    let number = {
                        let mut u = self.under_way.lock().unwrap();
                        let number = self.next.fetch_add(1, Ordering::Relaxed);
                        u.requests.insert(number);
                        number
                    };
                    self.open.lock().unwrap().insert(number, Waiting { since: Instant::now(), out: out.clone(), handle });
                    tx.send(Ask { number, at, len })?;
                }
                1 => {
                    std::io::copy(&mut (&mut s).take(len.into()), &mut std::io::sink())?;
                    reply(&out, handle, EPERM, &[])?;
                }
                2 => return Ok(()),
                3 => reply(&out, handle, 0, &[])?,
                _ => reply(&out, handle, EINVAL, &[])?,
            }
        }
    }

    fn negotiate(&self, s: &mut dyn Conn) -> Result<String> {
        let mut hello = b"NBDMAGIC".to_vec();
        hello.extend(OPTION.to_be_bytes());
        hello.extend(3u16.to_be_bytes()); // fixed newstyle, without padding
        s.write_all(&hello)?;
        let flags = u32::from_be_bytes(take(s)?);
        ensure!(flags & 1 != 0, "the client is too old");
        loop {
            let h: [u8; 16] = take(s)?;
            ensure!(h[..8] == OPTION.to_be_bytes(), "unexpected option");
            let (option, len) = (u32::from_be_bytes(h[8..12].try_into()?), u32::from_be_bytes(h[12..].try_into()?));
            ensure!(len <= 8192, "option too long");
            let mut data = vec![0; len as usize];
            s.read_exact(&mut data)?;
            let mut say = |kind: u32, data: &[u8]| -> Result<()> {
                let mut m = REPLY.to_be_bytes().to_vec();
                m.extend(option.to_be_bytes());
                m.extend(kind.to_be_bytes());
                m.extend((data.len() as u32).to_be_bytes());
                m.extend(data);
                Ok(s.write_all(&m)?)
            };
            match option {
                2 => {
                    say(1, &[])?;
                    bail!("the client left");
                }
                // Information about a disk (6), and the same to go on with it (7).
                6 | 7 => {
                    let named = data.get(..4).map(|l| u32::from_be_bytes(l.try_into().expect("four")) as usize);
                    let name = named.and_then(|l| data.get(4..4 + l)).and_then(|n| std::str::from_utf8(n).ok()).unwrap_or_default().to_string();
                    let Some(e) = self.exports.get(&name) else {
                        say(1 << 31 | 6, b"there is no such disk")?;
                        continue;
                    };
                    let mut info = 0u16.to_be_bytes().to_vec();
                    info.extend(e.size.to_be_bytes());
                    info.extend(FLAGS.to_be_bytes());
                    say(3, &info)?;
                    let mut sizes = 3u16.to_be_bytes().to_vec();
                    [1, 65536, LONGEST].iter().for_each(|n| sizes.extend(n.to_be_bytes()));
                    say(3, &sizes)?;
                    say(1, &[])?;
                    if option == 7 {
                        return Ok(name);
                    }
                }
                _ => say(1 << 31 | 1, &[])?,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbd::{Address, Client};
    use crate::{Meta, Repo, Source};
    use std::path::{Path, PathBuf};

    const MIB: usize = 1 << 20;

    /// Three pieces of data, a hole, and half a piece.
    #[test]
    fn an_error_is_settled_once_all_that_was_asked_with_it_is_answered() {
        let mut u = UnderWay { requests: [3, 4, 7].into(), ..Default::default() };
        // Request 3 fails when 7 was the last one, and 4 goes well much later.
        u.failed.push_back((1, 8));
        u.requests.remove(&3);
        assert_eq!(u.settled(), 0);
        u.requests.insert(8);
        u.requests.remove(&4);
        assert_eq!(u.settled(), 0);
        u.requests.remove(&7);
        assert_eq!(u.settled(), 1, "the ones that came later have nothing to do with it");
        u.failed.push_back((2, 9));
        assert_eq!(u.settled(), 1);
        u.requests.clear();
        assert_eq!(u.settled(), 2);
    }

    fn content() -> Vec<u8> {
        let mut x = 7u64;
        let mut v: Vec<u8> = (0..3 * MIB).map(|_| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (x >> 33) as u8 }).collect();
        v.extend(vec![0; MIB]);
        v.extend(vec![9; MIB / 2]);
        v
    }

    fn made(dir: &Path) -> (Arc<Repo>, crate::Backup) {
        let repo = Arc::new(Repo::open(dir).unwrap());
        let data = content();
        let source = Source { name: "disk-0".into(), size: data.len() as u64, zeros: vec![], base: None, read: Box::new(move |at, buf| { buf.copy_from_slice(&data[at as usize..][..buf.len()]); Ok(()) }) };
        let meta = Meta { owner: "100".into(), label: "a".into(), automatic: false, config: Default::default() };
        let b = repo.create(meta, vec![source], &mut |_| Ok(())).unwrap();
        (repo, b)
    }

    fn folder() -> PathBuf {
        let mut r = [0; 8];
        getrandom::fill(&mut r).unwrap();
        std::env::temp_dir().join(format!("oxhive-serve-{:x}", u64::from_le_bytes(r)))
    }

    fn listen(s: &Arc<Server>) -> Address {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let s = s.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let s = s.clone();
                std::thread::spawn(move || s.attend(Box::new(c.unwrap())));
            }
        });
        Address::Tcp(port)
    }

    fn server(repos: &[(Arc<Repo>, crate::Backup)]) -> Arc<Server> {
        let from = repos.iter().map(|(r, b)| Reader::open(r, b, "disk-0").unwrap()).collect();
        Server::with_patience(HashMap::from([("one".to_string(), Export::new(from).unwrap())]), Duration::from_secs(1), "the repository")
    }

    #[test]
    fn hands_over_what_was_kept_or_an_error() {
        let dir = folder();
        let kept = made(&dir);
        let s = server(&[kept]);
        let at = listen(&s);
        assert!(Client::connect(&at, "other").is_err());
        let mut c = Client::connect(&at, "one").unwrap();
        let data = content();
        assert_eq!(c.size, data.len() as u64);
        for (from, len) in [(0, 512), (MIB - 100, 200), (0, data.len()), (3 * MIB - 5, MIB + 10), (data.len() - 1, 1)] {
            let mut buf = vec![1; len];
            c.read(from as u64, &mut buf).unwrap();
            assert!(buf == data[from..from + len], "{from} {len}");
        }
        assert!(c.read(data.len() as u64 - 1, &mut [0; 2]).is_err());
        assert!(c.write(0, &[1; 512]).is_err(), "nobody writes to a backup");
        c.read(0, &mut [0; 16]).unwrap();
        assert!(s.trouble().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_repository_that_leaves_is_told_and_noticed_when_it_returns() {
        let dir = folder();
        let kept = made(&dir);
        let s = server(&[kept]);
        let mut c = Client::connect(&listen(&s), "one").unwrap();
        let away = dir.with_extension("away");
        std::fs::rename(dir.join("chunks"), &away).unwrap();
        let start = Instant::now();
        let e = c.read(0, &mut [0; 512]).unwrap_err();
        assert_eq!(e.downcast_ref::<crate::nbd::Refused>().unwrap().0, 108, "it is told apart from an error of the drive of the machine");
        assert!(start.elapsed() < Duration::from_secs(5) && s.trouble().is_some());
        c.read(3 * MIB as u64 + 5, &mut [0; 512]).unwrap();
        std::fs::rename(&away, dir.join("chunks")).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while s.trouble().is_some() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut buf = vec![0; MIB];
        c.read(0, &mut buf).unwrap();
        assert!(buf == content()[..MIB]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The first one is damaged and the second has it whole: nobody notices. With both damaged, an error.
    #[test]
    fn what_is_damaged_comes_from_the_other_copy() {
        let (a, b) = (folder(), folder());
        let (one, two) = (made(&a), made(&b));
        let spoil = |dir: &Path| {
            for d in std::fs::read_dir(dir.join("chunks")).unwrap() {
                for f in std::fs::read_dir(d.unwrap().path()).unwrap() {
                    let f = f.unwrap().path();
                    let mut bytes = std::fs::read(&f).unwrap();
                    if bytes.len() > MIB / 2 {
                        let n = bytes.len() / 2;
                        bytes[n] ^= 1;
                        std::fs::write(&f, bytes).unwrap();
                    }
                }
            }
        };
        let s = server(&[one, two]);
        let mut c = Client::connect(&listen(&s), "one").unwrap();
        spoil(&a);
        let mut buf = vec![0; 3 * MIB];
        c.read(0, &mut buf).unwrap();
        assert!(buf == content()[..3 * MIB] && s.trouble().is_none());
        spoil(&b);
        // Not from what is kept in memory.
        drop(c);
        let s = server(&[made_again(&a), made_again(&b)]);
        let mut c = Client::connect(&listen(&s), "one").unwrap();
        assert!(c.read(0, &mut buf).is_err() && s.trouble().is_some());
        for d in [a, b] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    fn made_again(dir: &Path) -> (Arc<Repo>, crate::Backup) {
        let repo = Arc::new(Repo::open(dir).unwrap());
        let b = repo.list().unwrap().0.remove(0).backup;
        (repo, b)
    }
}
