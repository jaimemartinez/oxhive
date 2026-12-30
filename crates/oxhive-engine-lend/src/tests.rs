// Spec: docs/engine-specs/vhost-user-front.md
//! With a server of its own, that is another process when what is tried is who writes where. It reaches the memory of the guest through its file, so it needs nothing that is not safe.
use crate::front::Room;
use crate::wire::{Body, Broken, Message, NOTES, PROTOCOL, Reading, Wire, ask, can};
use crate::{Door, Lender, Setup, What};
use oxhive_engine_base::{Door as Bus, Machine, Made, Memory, Part, Reset, Slot, Space};
use oxhive_engine_virtio::lent::{self, BLK, Lent};
use oxhive_engine_virtio::{Common, Mmio, mmio};
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use rustix::io::{pread, pwrite};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MEMORY: u64 = 1 << 20;
const AT: u64 = 0x1000_0000;
const TABLE: u64 = 0x1000;
const DRIVER: u64 = 0x2000;
const DEVICE: u64 = 0x3000;
const DATA: u64 = 0x10000;
const PLACES: u16 = 8;
const VERSION_1: u64 = 1 << 32;
const SOON: Duration = Duration::from_secs(10);

/// How the server behaves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Good,
    /// It ends when it has taken this many buffers, and the last one has no answer. It notes what is under way, as the protocol says.
    Ends(u16),
    /// The same, without noting it.
    EndsAlone(u16),
    /// It does not give the queues back, nor listens any more, but it is there.
    Deaf,
    /// It cannot say what it writes.
    NoLog,
}

struct Server {
    wire: Wire,
    how: How,
    memory: Option<OwnedFd>,
    log: Option<OwnedFd>,
    bells: [Option<OwnedFd>; 2],
    /// Its table, what the guest writes and what the device does.
    at: [u64; 3],
    next: u16,
    taken: u16,
    noted: bool,
}
impl Server {
    fn new(stream: UnixStream, how: How) -> Server {
        Server { wire: Wire::new(stream), how, memory: None, log: None, bells: [None, None], at: [0; 3], next: 0, taken: 0, noted: false }
    }
    fn number(&self, at: u64) -> u64 {
        let mut b = [0; 8];
        pread(self.memory.as_ref().unwrap(), &mut b, at).unwrap();
        u64::from_le_bytes(b)
    }
    fn write(&self, at: u64, bytes: &[u8]) {
        pwrite(self.memory.as_ref().unwrap(), bytes, at).unwrap();
        if let Some(log) = &self.log {
            let (page, mut b) = (at / 4096, [0]);
            pread(log, &mut b, page / 8).unwrap();
            pwrite(log, &[b[0] | 1 << (page % 8)], page / 8).unwrap();
        }
    }
    /// Each buffer gets its number in the count of the queue. False when it has to end.
    fn serve(&mut self) -> bool {
        let Some(gave) = &self.bells[1] else { return true };
        if self.memory.is_none() {
            return true;
        }
        while self.number(self.at[1]) >> 16 & 0xffff != u64::from(self.next) {
            let place = u64::from(self.next % PLACES);
            let head = self.number(self.at[1] + 4 + 2 * place) & 0xffff;
            self.taken += 1;
            if matches!(self.how, How::Ends(n) | How::EndsAlone(n) if n == self.taken) {
                return false;
            }
            self.write(self.number(self.at[0] + 16 * head), &self.next.to_le_bytes());
            self.write(self.at[2] + 4 + 8 * place, &(head | 2 << 32).to_le_bytes());
            self.next = self.next.wrapping_add(1);
            self.write(self.at[2] + 2, &self.next.to_le_bytes());
            rustix::io::write(gave, &1u64.to_ne_bytes()).unwrap();
        }
        true
    }
    fn said(&mut self, m: Message) -> Result<(), Broken> {
        let far = Instant::now() + SOON;
        let mut r = Reading(&m.body);
        let answer = |body: Body| self.wire.send(m.kind, true, false, &body, &[], far);
        let mut protocol = can::QUEUES | can::ANSWERS | can::CONFIG | can::LOG | can::UNDER_WAY;
        let mut features = VERSION_1 | PROTOCOL | NOTES;
        match self.how {
            How::EndsAlone(_) => protocol &= !can::UNDER_WAY,
            How::NoLog => features &= !NOTES,
            _ => {}
        }
        match m.kind {
            ask::GET_FEATURES => return answer(Body::default().u64(features)),
            ask::GET_PROTOCOL_FEATURES => return answer(Body::default().u64(protocol | 1 << 14 | 1 << 17)),
            ask::SET_PROTOCOL_FEATURES => assert_eq!(r.u64()?, protocol, "only what both have"),
            ask::GET_QUEUE_NUM => return answer(Body::default().u64(4)),
            ask::GET_CONFIG => {
                let (at, len) = (r.u32()?, r.u32()?);
                return answer(Body::default().u32(at).u32(len).u32(0).bytes(&vec![9; len as usize]));
            }
            ask::GET_INFLIGHT_FD => {
                let file = memfd_create("under-way", MemfdFlags::CLOEXEC).unwrap();
                ftruncate(&file, 4096).unwrap();
                return self.wire.send(m.kind, true, false, &Body::default().u64(4096).u64(0).u16(1).u16(PLACES).u32(0), &[file.as_fd()], far);
            }
            ask::SET_INFLIGHT_FD => self.noted = true,
            ask::SET_MEM_TABLE => {
                assert_eq!((r.u32()?, r.u32()?), (1, 0));
                assert_eq!([r.u64()?, r.u64()?, r.u64()?, r.u64()?], [0, MEMORY, 0, 0]);
                self.memory = m.files.into_iter().next();
            }
            ask::SET_LOG_BASE => {
                self.log = m.files.into_iter().next();
                return self.wire.send(m.kind, true, false, &Body::default().u64(0), &[], far);
            }
            ask::SET_FEATURES => {
                if r.u64()? & NOTES == 0 {
                    self.log = None;
                }
            }
            ask::SET_VRING_BASE => self.next = (r.u32()?, r.u32()?).1 as u16,
            ask::SET_VRING_ADDR => {
                r.u64()?;
                let (table, device, driver) = (r.u64()?, r.u64()?, r.u64()?);
                self.at = [table, driver, device];
            }
            ask::SET_VRING_CALL => self.bells[1] = m.files.into_iter().next(),
            ask::SET_VRING_KICK => self.bells[0] = m.files.into_iter().next(),
            ask::GET_VRING_BASE => {
                self.serve();
                self.bells = [None, None];
                return self.wire.send(m.kind, true, false, &Body::default().u32(0).u32(self.next.into()), &[], far);
            }
            _ => {}
        }
        if m.flags & 8 != 0 { self.wire.send(m.kind, true, false, &Body::default().u64(0), &[], far) } else { Ok(()) }
    }
    fn run(mut self) {
        loop {
            let files: Vec<_> = [Some(self.wire.as_fd()), self.bells[0].as_ref().map(|b| b.as_fd())].into_iter().flatten().collect();
            let there = crate::wire::wait(&files, None).unwrap();
            if there[0] {
                let Ok(m) = self.wire.take(Instant::now() + SOON) else { return };
                if self.how == How::Deaf && m.kind == ask::GET_VRING_BASE {
                    // Until the other end is shut, and somewhat more.
                    while self.wire.take(Instant::now() + SOON).is_ok() {}
                    return std::thread::sleep(Duration::from_millis(1500));
                }
                if self.said(m).is_err() {
                    return;
                }
            }
            if there.get(1) == Some(&true) {
                let _ = rustix::io::read(self.bells[0].as_ref().unwrap(), &mut [0; 8]);
                if !self.serve() {
                    return;
                }
            }
        }
    }
}

const PATH: &str = "OXHIVE_LEND_SERVES";
/// Nothing by itself. It is the other process of those that ask for one.
#[test]
fn another_process() {
    let Some(path) = std::env::var_os(PATH) else { return };
    let (stream, _) = UnixListener::bind(PathBuf::from(path)).unwrap().accept().unwrap();
    Server::new(stream, How::Good).run();
}

/// A guest with one queue of a disk.
struct Guest {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Bus,
    memory: Memory,
    file: Arc<OwnedFd>,
    lender: Lender,
    told: Arc<Mutex<Vec<What>>>,
    given: u16,
}
fn setup() -> lent::Setup {
    lent::Setup { queues: 1, places: PLACES, offers: VERSION_1, config: vec![0; 60], ..Default::default() }
}
impl Guest {
    fn over(door: Door, file: Arc<OwnedFd>, time: Duration) -> Guest {
        let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: Some((file.try_clone().unwrap(), 0)), read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let slot = machine.add("disk", Made::of::<Mmio<Lent<BLK>>>(mmio::Setup { legacy: false, common: Common::default(), device: setup() }).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, AT)));
        let rooms = vec![Room { start: 0, len: MEMORY, file: file.clone(), from: 0 }];
        let told: Arc<Mutex<Vec<What>>> = Arc::default();
        let to = told.clone();
        let lender = Lender::new(Setup { queues: 1, config: 60, features: VERSION_1, rooms, time, first: None }, memory.clone(), door, Box::new(move |w| to.lock().unwrap().push(w.clone()))).unwrap();
        lender.join(&machine, &slot);
        machine.reset(&slot, Reset::On);
        lender.go();
        Guest { door: machine.door(), machine, slot, memory, file, lender, told, given: 0 }
    }
    fn new(hows: &[How]) -> Guest {
        let mut hows = hows.to_vec().into_iter();
        let door = move || {
            let how = hows.next().ok_or(std::io::ErrorKind::ConnectionRefused)?;
            let (ours, theirs) = UnixStream::pair()?;
            std::thread::spawn(move || Server::new(theirs, how).run());
            Ok(ours)
        };
        Guest::over(Box::new(door), shared(), Duration::from_secs(5))
    }
    fn write(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, AT + at, &(value as u32).to_le_bytes());
    }
    fn read(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn start(&mut self) {
        for (at, value) in [(0x70, 0), (0x70, 3), (0x24, 1), (0x20, 1), (0x70, 0xb), (0x30, 0), (0x38, PLACES.into())] {
            self.write(at, value);
        }
        self.memory.write(TABLE, &[0; 0x3000]).unwrap();
        self.given = 0;
        for (at, to) in [(0x80, TABLE), (0x90, DRIVER), (0xa0, DEVICE)] {
            self.write(at, to);
            self.write(at + 4, 0);
        }
        self.write(0x44, 1);
        self.write(0x70, 0xf);
    }
    /// One more buffer, of two bytes in a page of its own.
    fn put(&mut self) {
        let place = u64::from(self.given % PLACES);
        let at = DATA + place * 4096;
        // By the file, because it is the guest and not one of our devices who writes it.
        let write = |at: u64, bytes: &[u8]| assert_eq!(pwrite(&self.file, bytes, at), Ok(bytes.len()));
        write(at, &[0xff; 2]);
        write(TABLE + 16 * place, &(u128::from(at) | 2 << 64 | 2 << 96).to_le_bytes());
        write(DRIVER + 4 + 2 * place, &(place as u16).to_le_bytes());
        self.given = self.given.wrapping_add(1);
        write(DRIVER + 2, &self.given.to_le_bytes());
        self.write(0x50, 0);
    }
    /// All that was given came back, and each one with its number.
    fn all_back(&mut self) {
        until(|| self.memory.load_u16(DEVICE + 2) == Ok(self.given));
        for n in self.given.saturating_sub(PLACES)..self.given {
            assert_eq!(self.memory.load_u16(DATA + u64::from(n % PLACES) * 4096), Ok(n));
        }
    }
    /// What each device wrote since the last time.
    fn pages(&self) -> Vec<u64> {
        self.lender.gather();
        let all = self.memory.changed();
        all.iter().flat_map(|(at, bits)| (0..bits.len() as u64 * 64).filter(|n| bits[(n / 64) as usize] >> (n % 64) & 1 == 1).map(move |n| at / 4096 + n)).collect()
    }
}
fn shared() -> Arc<OwnedFd> {
    let file = memfd_create("guest", MemfdFlags::CLOEXEC).unwrap();
    ftruncate(&file, MEMORY).unwrap();
    Arc::new(file)
}
fn until(mut good: impl FnMut() -> bool) {
    let end = Instant::now() + 2 * SOON;
    while !good() {
        assert!(Instant::now() < end, "it does not come");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn it_serves_stops_and_goes_on() {
    let mut g = Guest::new(&[How::Good]);
    g.start();
    for round in 0..30 {
        for _ in 0..1 + round % 8 {
            g.put();
        }
        g.all_back();
        until(|| g.read(0x60) & 1 == 1);
        g.write(0x64, 1);
        if round % 3 == 0 {
            assert_eq!(g.lender.hold(SOON), Ok(()));
            // What comes while it is stopped waits.
            let before = g.memory.load_u16(DEVICE + 2);
            g.put();
            std::thread::sleep(Duration::from_millis(5));
            assert_eq!(g.memory.load_u16(DEVICE + 2), before);
            g.lender.go();
            g.all_back();
        }
    }
    assert_eq!(g.read(0x100), 0x0909_0909, "its configuration is that of the other one");
    // The guest begins again, and then the machine does.
    g.write(0x70, 0);
    until(|| g.read(0x70) == 0);
    g.start();
    g.put();
    g.all_back();
    g.lender.hold(SOON).unwrap();
    g.machine.reset(&g.slot, Reset::Machine);
    g.lender.go();
    g.start();
    g.put();
    g.all_back();
    assert_eq!(*g.told.lock().unwrap(), [What::Here]);
}

/// What a move needs: what another process writes is known, also when it is begun to be noted with the queues away, and when it stops.
#[test]
fn what_another_process_writes_is_noted() {
    static N: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!("oxhive-lend-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
    struct Ends(Child, PathBuf);
    impl Drop for Ends {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_file(&self.1);
        }
    }
    let child = Command::new(std::env::current_exe().unwrap()).args(["tests::another_process", "--exact"]).env(PATH, &path).spawn().unwrap();
    let _ends = Ends(child, path.clone());
    let mut g = Guest::over(Box::new(move || UnixStream::connect(&path)), shared(), Duration::from_secs(5));
    g.start();
    g.put();
    g.all_back();
    g.memory.log(true).unwrap();
    g.lender.log(true, SOON).unwrap();
    g.pages();
    assert!(g.pages().is_empty());
    // A page for each buffer, and that of what it gives back. The bell of the guest writes nothing.
    g.put();
    g.put();
    g.all_back();
    let [data, device] = [DATA / 4096, DEVICE / 4096];
    until(|| g.lender.hold(SOON) == Ok(()));
    assert_eq!(g.pages(), [device, data + 1, data + 2]);
    assert!(g.pages().is_empty(), "each one once");
    g.lender.go();
    g.put();
    g.all_back();
    g.lender.log(false, SOON).unwrap();
    g.lender.go();
    g.put();
    g.all_back();
}

#[test]
fn one_that_ends_leaves_what_it_had_to_the_next_one() {
    let mut g = Guest::new(&[How::Ends(3), How::Good]);
    g.start();
    (0..5).for_each(|_| g.put());
    g.all_back();
    assert_eq!(g.read(0x70), 0xf, "the guest noticed nothing");
    let told = g.told.lock().unwrap().clone();
    assert!(matches!(told[..], [What::Here, What::Gone(_), What::Here]), "{told:?}");
}
#[test]
fn if_nobody_knows_what_it_had_the_guest_begins_again() {
    let mut g = Guest::new(&[How::EndsAlone(3), How::Good]);
    g.start();
    (0..5).for_each(|_| g.put());
    until(|| g.read(0x70) == 0x4f);
    g.start();
    (0..5).for_each(|_| g.put());
    g.all_back();
}

/// It may still write: nobody begins the machine again, and no other one gets the queues, until it has closed its end.
#[test]
fn one_that_does_not_stop_is_not_believed_to_have_stopped() {
    let mut g = Guest::new(&[How::Deaf, How::Good]);
    g.start();
    g.put();
    g.all_back();
    let began = Instant::now();
    assert!(g.lender.hold(Duration::from_millis(200)).is_err());
    assert!(began.elapsed() < Duration::from_secs(5), "it is said in its time");
    assert!(g.lender.stays().is_some());
    assert!(g.lender.hold(Duration::from_millis(200)).is_err(), "and it goes on being so");
    until(|| g.lender.hold(Duration::from_millis(200)).is_ok());
    g.machine.reset(&g.slot, Reset::Machine);
    g.lender.go();
    g.start();
    g.put();
    g.all_back();
}

#[test]
fn without_a_log_the_machine_stays() {
    let mut g = Guest::new(&[How::NoLog]);
    g.start();
    g.put();
    g.all_back();
    assert!(g.lender.stays().is_some_and(|w| w.contains("LOG_SHMFD")));
    assert!(g.lender.log(true, SOON).is_err());
}

/// The guest says that its queue is where there is no memory of its own, or goes out of it.
#[test]
fn a_queue_out_of_the_memory_is_lent_to_nobody() {
    let file = shared();
    let (ours, theirs) = UnixStream::pair().unwrap();
    std::thread::spawn(move || Server::new(theirs, How::Good).run());
    let mut f = crate::front::Front::new(ours, 1, SOON).unwrap();
    let bells = [crate::front::Bells::new().unwrap()];
    let rooms = [Room { start: 0, len: MEMORY, file, from: 0 }];
    let good = oxhive_engine_base::Shared { number: 0, size: PLACES, table: TABLE, driver: DRIVER, device: DEVICE, next: 0 };
    for bad in [
        oxhive_engine_base::Shared { table: MEMORY - 16, ..good },
        oxhive_engine_base::Shared { table: u64::MAX - 15, ..good },
        oxhive_engine_base::Shared { table: TABLE + 1, ..good },
        oxhive_engine_base::Shared { driver: MEMORY - 6, ..good },
        oxhive_engine_base::Shared { device: MEMORY, ..good },
        oxhive_engine_base::Shared { number: 1, ..good },
        oxhive_engine_base::Shared { size: 0, ..good },
    ] {
        assert!(matches!(f.start(VERSION_1, &[bad], &bells, &rooms, None, &mut None), Err(Broken::Wrong(_))), "{bad:?}");
        assert!(!f.runs());
    }
    f.start(VERSION_1, &[good], &bells, &rooms, None, &mut None).unwrap();
    assert_eq!(f.stop(SOON).unwrap(), [0]);
}

/// What another process says is looked at.
#[test]
fn words_that_are_not_right() {
    let far = || Instant::now() + SOON;
    for (bytes, why) in [
        (Body::default().u32(1).u32(0).u32(0), "Flags 0x0 instead of 0x5"),
        (Body::default().u32(1).u32(5).u32(1 << 20), "bad msg size"),
        (Body::default().u32(1).u32(5).u32(4).u32(7), "bad msg size"),
        (Body::default().u32(2).u32(5).u32(8).u64(0), "Expected 1 received 2"),
        (Body::default().u32(1).u32(1).u32(8).u64(0), "instead of 0x5"),
    ] {
        let (ours, theirs) = UnixStream::pair().unwrap();
        std::io::Write::write_all(&mut &theirs, &bytes.0).unwrap();
        let e = crate::front::Front::new(ours, 1, SOON).err().unwrap().to_string();
        assert!(e.contains(why), "{e}");
    }
    // It says nothing: it has its time and no more.
    let (ours, theirs) = UnixStream::pair().unwrap();
    assert!(matches!(crate::front::Front::new(ours, 1, Duration::from_millis(50)), Err(Broken::Late)));
    drop(theirs);
    // A message in pieces is one message.
    let (ours, theirs) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        for b in Body::default().u32(1).u32(5).u32(8).u64(77).0 {
            std::io::Write::write_all(&mut &theirs, &[b]).unwrap();
        }
    });
    let m = Wire::new(ours).take(far()).unwrap();
    assert_eq!((m.kind, m.is_answer(), Reading(&m.body).u64().unwrap()), (1, true, 77));
}

/// More files than any message has: it is refused, and none of them stays open.
#[test]
fn too_many_files_in_a_message() {
    let far = || Instant::now() + SOON;
    let one = shared();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let theirs = Wire::new(theirs);
    assert!(matches!(theirs.send(1, false, false, &Body::default(), &[one.as_fd(); 9], far()), Err(Broken::Wrong(_))));
    // Now by one who does not look: ten in one message with its head.
    let (first, second) = UnixStream::pair().unwrap();
    let mut room = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(10))];
    let mut with = rustix::net::SendAncillaryBuffer::new(&mut room);
    let all = [one.as_fd(); 10];
    assert!(with.push(rustix::net::SendAncillaryMessage::ScmRights(&all)));
    let head = Body::default().u32(1).u32(1).u32(0);
    rustix::net::sendmsg(&first, &[std::io::IoSlice::new(&head.0)], &mut with, rustix::net::SendFlags::empty()).unwrap();
    let open = |of: &OwnedFd| {
        let is = rustix::fs::fstat(of).unwrap();
        std::fs::read_dir("/proc/self/fd").unwrap().flatten().filter(|f| std::fs::metadata(f.path()).is_ok_and(|m| std::os::unix::fs::MetadataExt::ino(&m) == is.st_ino)).count()
    };
    assert!(matches!(Wire::new(second).take(far()), Err(Broken::Wrong(_))));
    assert_eq!(open(&one), 1);
    // Eight are taken, and are those.
    theirs.send(1, false, false, &Body::default(), &[one.as_fd(); 8], far()).unwrap();
    let m = Wire::new(ours).take(far()).unwrap();
    assert_eq!((m.files.len(), open(&one)), (8, 9));
}
