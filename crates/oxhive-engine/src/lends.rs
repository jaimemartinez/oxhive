// Spec: docs/engine-specs/vhost-user-front.md
//! The devices whose queues another process serves (`-device vhost-user-*-pci,chardev=ID`): how each one is made, and when its queues have to be back.
//!
//! The memory of the machine has to be in a file that is shared (`memory-backend-memfd`). Only that is given to the other process: never the firmware, nor what a device brings.
//! Whoever begins the machine again or writes its state stops here if one of them does not give its queues back, because somebody could still be writing in that memory.
use crate::boards::Piece;
use crate::chars::Char;
use crate::told::tell;
use oxhive_engine_base::{Kind, Machine, Options, Slot};
use oxhive_engine_boards::Pc;
use oxhive_engine_lend::{Front, Lender, Room, Setup, What};
use std::fmt::Write;
use std::io::{ErrorKind, Result as Io};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long the other process has for each answer, to be there at the beginning, and to give the queues back when the machine stops.
const ANSWER: Duration = Duration::from_secs(10);
const COMES: Duration = Duration::from_secs(10);
pub const STOPS: Duration = Duration::from_secs(30);
/// Where the memory goes on that does not fit under it.
const FOUR: u64 = 1 << 32;

/// The kinds that there are.
struct Sort {
    name: &'static str,
    /// What says how many queues it has, and how many more there are.
    queues: Option<(&'static str, u16)>,
    otherwise: u16,
    /// How long its configuration is, if the other process has it.
    config: u32,
    /// Why a machine with it cannot be moved.
    stays: Option<&'static str>,
}
const SORTS: &[Sort] = &[
    Sort { name: "vhost-user-blk", queues: Some(("num-queues", 0)), otherwise: 1, config: 60, stays: None },
    Sort { name: "vhost-user-fs", queues: Some(("num-request-queues", 1)), otherwise: 2, config: 0, stays: Some("what the process that serves the folder has open cannot go with the machine yet") },
    Sort { name: "vhost-user-gpio", queues: None, otherwise: 2, config: 8, stays: Some("this kind of device has nothing with which it could be moved") },
];
fn sort(kind: &Kind) -> Option<&'static Sort> {
    SORTS.iter().find(|s| kind.name.strip_prefix(s.name).is_some_and(|rest| rest.starts_with("-pci")))
}
pub fn is_lent(kind: &Kind) -> bool {
    sort(kind).is_some()
}

struct One {
    name: String,
    sort: &'static Sort,
    lender: Lender,
}
#[derive(Default)]
pub struct Lends {
    all: Mutex<Vec<One>>,
    /// For the tests: somebody that does not end until this does.
    #[cfg(test)]
    pub late: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

/// The other process, before the device is made.
pub struct Met {
    sort: &'static Sort,
    front: Front,
    door: Box<dyn FnMut() -> Io<UnixStream> + Send>,
    rooms: Vec<Room>,
    queues: u16,
}

/// What of the memory of the guest can be shared, and where the guest has it: all of it, or none is any use.
fn rooms(pieces: &[Piece], below: u64) -> Result<Vec<Room>, String> {
    const NOT: &str = "Failed initializing vhost-user memory map, consider using -object memory-backend-file share=on";
    let (mut all, mut at) = (Vec::new(), 0);
    for p in pieces {
        let file = p.file.as_ref().ok_or(NOT)?;
        let file = Arc::new(file.try_clone().map_err(|e| e.to_string())?.into());
        let (first, end) = (at, at + p.len);
        for (from, to, above) in [(first, end.min(below), 0), (first.max(below), end, FOUR.saturating_sub(below))] {
            if from < to {
                all.push(Room { start: from + above, len: to - from, file: Arc::clone(&file), from: from - first });
            }
        }
        at = end;
    }
    if all.is_empty() { Err(NOT.into()) } else { Ok(all) }
}

/// Waits for the other process, asks it what it can, and puts that in the options of the device.
pub fn meet(kind: &Kind, char: Option<Arc<Char>>, options: &mut Options, pieces: &[Piece], pc: &Pc) -> Result<Met, String> {
    let sort = sort(kind).ok_or("it is not served by another process")?;
    let queues = match sort.queues {
        // One that is wrong is said by the device.
        Some((key, more)) => options.fitting::<u16>(key).ok().flatten().map_or(sort.otherwise, |n| n.saturating_add(more)),
        None => sort.otherwise,
    };
    let rooms = rooms(pieces, pc.below)?;
    let mut door = Box::new(char.ok_or("missing chardev")?.streams()?);
    let end = Instant::now() + COMES;
    let stream = loop {
        match door() {
            Ok(s) => break s,
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < end => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Err("nobody has come to serve it".into()),
            Err(e) => return Err(format!("nobody serves it: {e}")),
        }
    };
    let mut front = Front::new(stream, queues, ANSWER).map_err(|e| e.to_string())?;
    options.0.push(("backend-features".into(), front.features.to_string()));
    if sort.config > 0 {
        let config = front.config(sort.config).map_err(|e| e.to_string())?;
        let config = config.ok_or("vhost-user device expecting VHOST_USER_PROTOCOL_F_CONFIG but the vhost-user backend does not support it.")?;
        let hex = config.iter().fold(String::new(), |mut t, b| {
            let _ = write!(t, "{b:02x}");
            t
        });
        options.0.push(("backend-config".into(), hex));
    }
    Ok(Met { sort, front, door, rooms, queues })
}

impl Lends {
    fn all(&self) -> MutexGuard<'_, Vec<One>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn join(&self, name: &str, met: Met, machine: &Arc<Machine>, slot: &Arc<Slot>) -> Result<(), String> {
        let who = name.to_string();
        let told = move |what: &What| match what {
            What::Here => tell!("{who}: whoever serves it is there"),
            What::Gone(why) => tell!("{who}: whoever serves it is gone: {why}"),
        };
        let setup = Setup { queues: met.queues, config: met.sort.config, features: met.front.features, rooms: met.rooms, time: ANSWER, first: Some(met.front) };
        let lender = Lender::new(setup, machine.memory(), met.door, Box::new(told)).map_err(|e| e.to_string())?;
        lender.join(machine, slot);
        self.all().push(One { name: name.into(), sort: met.sort, lender });
        Ok(())
    }
    pub fn go(&self) {
        self.all().iter().for_each(|o| o.lender.go());
    }
    /// The processors are stopped: nobody else writes in the memory of the guest when this ends well.
    pub fn hold(&self, limit: Duration) -> Result<(), String> {
        #[cfg(test)]
        if let Some(late) = &*self.late.lock().unwrap() {
            let _ = late.recv_timeout(limit);
        }
        let all = self.all();
        // All of them begin to stop now, and each one has its time.
        std::thread::scope(|s| {
            let each: Vec<_> = all.iter().map(|o| (o, s.spawn(|| o.lender.hold(limit)))).collect();
            each.into_iter().try_for_each(|(o, done)| done.join().unwrap_or_else(|_| Err("it could not be stopped".into())).map_err(|e| format!("{}: {e}", o.name)))
        })
    }
    /// The device goes, and with it what the other process has of the memory. What is given turns true when it has nothing of it any more, or has not answered in its time.
    pub fn leave(&self, name: &str) -> Arc<AtomicBool> {
        let one = self.all().extract_if(.., |o| o.name == name).next();
        let quiet = Arc::new(AtomicBool::new(one.is_none()));
        if let Some(one) = one {
            let done = quiet.clone();
            let end = move || {
                if let Err(why) = one.lender.hold(STOPS) {
                    tell!("{}: {why}", one.name);
                }
                done.store(true, SeqCst);
            };
            if std::thread::Builder::new().name("lent ends".into()).spawn(end).is_err() {
                quiet.store(true, SeqCst);
            }
        }
        quiet
    }
    /// Why the machine cannot go to another one.
    pub fn stays(&self) -> Option<String> {
        self.all().iter().find_map(|o| o.sort.stays.or_else(|| o.lender.stays()).map(|why| format!("{}: {why}", o.name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    /// Two memories, and the second one goes on over 4 GiB.
    #[test]
    fn each_piece_is_where_the_guest_has_it() {
        const MIB: u64 = 1 << 20;
        let piece = |mib: u64, shared: bool| Piece { len: mib * MIB, file: shared.then(|| Arc::new(File::open("/dev/null").unwrap())) };
        let at = |pieces: &[Piece], below: u64| rooms(pieces, below * MIB).map(|all| all.iter().map(|r| [r.start / MIB, r.len / MIB, r.from / MIB]).collect::<Vec<_>>());
        assert_eq!(at(&[piece(512, true)], 512), Ok(vec![[0, 512, 0]]));
        assert_eq!(at(&[piece(1024, true), piece(4096, true)], 3072), Ok(vec![[0, 1024, 0], [1024, 2048, 0], [4096, 2048, 2048]]));
        assert_eq!(at(&[piece(3072, true), piece(1024, true)], 3072), Ok(vec![[0, 3072, 0], [4096, 1024, 0]]));
        for none in [&[][..], &[piece(512, false)], &[piece(512, true), piece(512, false)]] {
            assert!(at(none, 512).unwrap_err().contains("share=on"));
        }
    }
}
