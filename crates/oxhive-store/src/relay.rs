//! For a QEMU that is not allowed to connect to anything: it is born with one end of a connection
//! that never breaks, and this small process has the other. If the store ends, it waits for the
//! next one and asks again for whatever had no answer.

use crate::export::{Finish, Outcome, Served};
use crate::{BLOCK, client, nbd};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long the first connection is tried.
const FIRST: Duration = Duration::from_secs(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What can be at the other end when it comes back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    /// With another size it is another disk.
    #[default]
    Exact,
    /// A snapshot is given with the size that its disk has when it is opened, which may have grown.
    /// QEMU goes on with the first one.
    AtLeast,
}

impl Size {
    fn fits(self, first: u64, now: u64) -> bool {
        now == first || self == Size::AtLeast && now > first
    }
}

/// Attends QEMU at `s` until it ends. `patience` is how long it can be without store before the
/// guest gets errors, which pause its machine.
pub fn run(disk: &Path, s: UnixStream, patience: Duration, size: Size) -> io::Result<()> {
    let (r, end) = (io::BufReader::with_capacity(256 << 10, s.try_clone()?), s.try_clone()?);
    let open = |name: &str| Remote::new(disk, name, patience, size).map(|r| r as Arc<dyn Served>).map_err(|e| e.to_string());
    nbd::serve(r, s, open, move || _ = end.shutdown(Shutdown::Both))
}

struct Pending {
    kind: u8,
    at: u64,
    len: u32,
    data: Arc<Vec<u8>>,
    finish: Finish,
}

struct Remote {
    disk: PathBuf,
    name: String,
    blocks: u64,
    patience: Duration,
    size: Size,
    /// Only whoever has it sends, so no request goes twice through a connection: the second one
    /// could undo what another wrote in between.
    to: Mutex<To>,
    pending: Mutex<BTreeMap<u64, Pending>>,
}

struct To {
    s: Option<UnixStream>,
    next: u64,
    /// Since when there is no store.
    alone: Instant,
}

fn dial(disk: &Path, name: &str) -> io::Result<(UnixStream, u64)> {
    let mut s = UnixStream::connect(disk)?;
    let len = client::greet(&mut s, name)?;
    Ok((s, len / BLOCK as u64))
}

impl Remote {
    fn new(disk: &Path, name: &str, patience: Duration, size: Size) -> io::Result<Arc<Self>> {
        let start = Instant::now();
        let (s, blocks) = loop {
            match dial(disk, name) {
                Ok(s) => break s,
                Err(e) if start.elapsed() > FIRST => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        let to = To { s: None, next: 0, alone: Instant::now() };
        let r = Arc::new(Self { disk: disk.into(), name: name.into(), blocks, patience, size, to: Mutex::new(to), pending: Default::default() });
        let me = r.clone();
        std::thread::spawn(move || me.follow(s));
        Ok(r)
    }

    /// Without connection it stays written down for the next one.
    fn submit(&self, kind: u8, block: u64, count: u64, data: Vec<u8>, finish: Finish) {
        let mut to = lock(&self.to);
        if to.s.is_none() && to.alone.elapsed() > self.patience {
            return finish(Outcome::Lost, vec![]);
        }
        let (id, at, len, data) = (to.next, block * BLOCK as u64, (count * BLOCK as u64) as u32, Arc::new(data));
        to.next += 1;
        lock(&self.pending).insert(id, Pending { kind, at, len, data: data.clone(), finish });
        if let Some(s) = &mut to.s
            && client::request(s, kind, id, at, len, &data).is_err()
        {
            to.cut();
        }
    }

    /// One connection after another.
    fn follow(self: Arc<Self>, first: UnixStream) {
        let mut next = Some(first);
        loop {
            if let Some(s) = next.take().or_else(|| dial(&self.disk, &self.name).ok().filter(|d| self.size.fits(self.blocks, d.1)).map(|d| d.0))
                && let (Ok(from), Ok(ours)) = (s.try_clone(), s.try_clone())
            {
                // The answers are read while everything is asked again, or both ends could be waiting to write.
                let me = self.clone();
                let answers = std::thread::spawn(move || me.answers(from));
                self.ask_again(ours);
                let _ = answers.join();
                lock(&self.to).cut();
            }
            std::thread::sleep(Duration::from_millis(100));
            if lock(&self.to).alone.elapsed() > self.patience {
                let old = std::mem::take(&mut *lock(&self.pending));
                old.into_values().for_each(|p| (p.finish)(Outcome::Lost, vec![]));
            }
        }
    }

    fn ask_again(&self, mut s: UnixStream) {
        let mut to = lock(&self.to);
        let ids: Vec<u64> = lock(&self.pending).keys().copied().collect();
        for id in ids {
            let p = lock(&self.pending).get(&id).map(|p| (p.kind, p.at, p.len, p.data.clone()));
            let Some((kind, at, len, data)) = p else { continue };
            if client::request(&mut s, kind, id, at, len, &data).is_err() {
                let _ = s.shutdown(Shutdown::Both);
                return;
            }
        }
        to.s = Some(s);
    }

    fn answers(&self, s: UnixStream) -> io::Result<()> {
        let mut r = io::BufReader::with_capacity(256 << 10, &s);
        let done = loop {
            let mut head = [0; 16];
            if let Err(e) = r.read_exact(&mut head) {
                break Err(e);
            }
            let error = u32::from_be_bytes(head[4..8].try_into().expect("4 bytes"));
            let id = u64::from_be_bytes(head[8..].try_into().expect("8 bytes"));
            let Some((kind, len)) = lock(&self.pending).get(&id).map(|p| (p.kind, p.len)) else { break Err(io::Error::other("lost in the conversation")) };
            let mut data = vec![0; if error == 0 && kind == 0 { len as usize } else { 0 }];
            if let Err(e) = r.read_exact(&mut data) {
                break Err(e);
            }
            let Some(p) = lock(&self.pending).remove(&id) else { continue };
            (p.finish)(match error {
                0 => Outcome::Done,
                28 => Outcome::NoSpace,
                // The number has to reach QEMU as it is: a machine that is paused by it goes on by itself later.
                nbd::ESHUTDOWN => Outcome::Away,
                _ => Outcome::Lost,
            }, data);
        };
        // Whoever is sending finds out too.
        let _ = s.shutdown(Shutdown::Both);
        done
    }
}

impl To {
    fn cut(&mut self) {
        if let Some(s) = self.s.take() {
            let _ = s.shutdown(Shutdown::Both);
            self.alone = Instant::now();
        }
    }
}

impl Served for Remote {
    fn blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&self, block: u64, count: usize, finish: Finish) {
        self.submit(0, block, count as u64, vec![], finish);
    }

    fn write(&self, block: u64, data: &[u8], finish: Finish) {
        self.submit(1, block, (data.len() / BLOCK) as u64, data.to_vec(), finish);
    }

    fn zero(&self, block: u64, count: u64, finish: Finish) {
        self.submit(6, block, count, vec![], finish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// With this byte, it cannot be read now.
    const AWAY: u8 = 255;

    /// Everything in it is the same byte, also what is beyond.
    struct Same(u64, u8);

    impl Served for Same {
        fn blocks(&self) -> u64 {
            self.0
        }

        fn read(&self, _: u64, count: usize, finish: Finish) {
            if self.1 == AWAY {
                return finish(Outcome::Away, vec![]);
            }
            finish(Outcome::Done, vec![self.1; count * BLOCK]);
        }

        fn write(&self, _: u64, _: &[u8], finish: Finish) {
            finish(Outcome::Lost, vec![]);
        }

        fn zero(&self, _: u64, _: u64, finish: Finish) {
            finish(Outcome::Lost, vec![]);
        }
    }

    /// Gives a disk to whoever comes, until what it answers with is called.
    fn give(at: &Path, blocks: u64, byte: u8) -> impl FnOnce() + use<> {
        let _ = std::fs::remove_file(at);
        let l = UnixListener::bind(at).unwrap();
        let (over, open) = (Arc::new(Mutex::new(false)), Arc::new(Mutex::new(Vec::<UnixStream>::new())));
        let (o, all) = (over.clone(), open.clone());
        std::thread::spawn(move || {
            for s in l.incoming().map_while(Result::ok) {
                let mut open = lock(&all);
                if *lock(&o) {
                    return;
                }
                open.push(s.try_clone().unwrap());
                std::thread::spawn(move || nbd::serve(s.try_clone().unwrap(), s, |_| Ok(Arc::new(Same(blocks, byte)) as Arc<dyn Served>), || ()));
            }
        });
        let at = at.to_path_buf();
        move || {
            *lock(&over) = true;
            let _ = UnixStream::connect(&at);
            std::fs::remove_file(&at).unwrap();
            lock(&open).iter().for_each(|s| _ = s.shutdown(Shutdown::Both));
        }
    }

    /// What is read of a disk of 8 blocks once it comes back with others, and the size that is told.
    fn comes_back(size: Size, blocks: u64) -> (io::Result<u8>, u64) {
        let at = std::env::temp_dir().join(format!("oxhive-relay-{}-{size:?}-{blocks}", std::process::id()));
        let end = give(&at, 8, 1);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let disk = at.clone();
        std::thread::spawn(move || run(&disk, theirs, Duration::from_secs(1), size));
        let mut d = client::Device::greet(ours).unwrap();
        let mut one = [0];
        d.read_exact(&mut one).unwrap();
        assert_eq!(one, [1]);
        end();
        let end = give(&at, blocks, 2);
        let read = d.read_exact(&mut one).map(|()| one[0]);
        let mut rest = vec![];
        let all = if read.is_ok() { 2 + d.read_to_end(&mut rest).unwrap() as u64 } else { 0 };
        end();
        (read, all)
    }

    #[test]
    fn a_disk_that_comes_back_with_another_size_is_another_disk() {
        assert_eq!(comes_back(Size::Exact, 8).0.unwrap(), 2);
        for other in [7, 9] {
            assert!(comes_back(Size::Exact, other).0.is_err(), "{other}");
        }
    }

    #[test]
    fn what_cannot_be_read_now_is_told_apart_from_what_is_lost() {
        let at = std::env::temp_dir().join(format!("oxhive-relay-{}-away", std::process::id()));
        let end = give(&at, 8, AWAY);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let disk = at.clone();
        std::thread::spawn(move || run(&disk, theirs, Duration::from_secs(1), Size::Exact));
        let mut s = ours;
        client::greet(&mut s, "disk").unwrap();
        for (kind, number) in [(0, 108), (6, 5)] {
            client::request(&mut s, kind, 7, 0, BLOCK as u32, &[]).unwrap();
            let mut head = [0; 16];
            s.read_exact(&mut head).unwrap();
            assert_eq!(u32::from_be_bytes(head[4..8].try_into().unwrap()), number);
        }
        end();
    }

    #[test]
    fn a_snapshot_whose_disk_grew_is_the_same_and_what_is_beyond_is_not_read() {
        for blocks in [8, 9, 800] {
            let (read, all) = comes_back(Size::AtLeast, blocks);
            assert_eq!((read.unwrap(), all), (2, 8 * BLOCK as u64), "{blocks}");
        }
        assert!(comes_back(Size::AtLeast, 7).0.is_err(), "it cannot be the same with less");
    }
}
