// Own
//! A card of trial with each kind of far end: what is sent arrives, whole and in order, and what cannot be taken waits where it was.
use oxhive_engine_base::*;
use oxhive_engine_net::socket::{Address, Dgram, Stream};
use oxhive_engine_net::{Cable, Filter, Net, Port, Spot, Turn, Verdict, Way, filter::Dump};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

state! { struct S: "card of trial", version 1 { next: Ask, sent: Vec<Ask>, hears: Option<Ask>, link: Option<Ask>, most: u16, up: bool } }

#[derive(Default)]
struct Seen {
    /// What each `Hear` brought.
    heard: Vec<Vec<Packet>>,
    went: u32,
    failed: u32,
    links: Vec<bool>,
    /// Between two threads an answer may overtake another one.
    any_order: bool,
}
struct Card(S, Arc<Mutex<Seen>>);

const SEND: u64 = 0;
/// So many in each answer, and it goes on asking; with 0 it stops.
const HEAR: u64 = 8;
/// With the number: it asks only once.
const ONCE: u64 = 1 << 16;
/// From the memory of the guest: the address and, above, the length.
const FROM: u64 = 16;

impl Card {
    fn hear(&mut self, cx: &mut Cx) {
        if self.0.most > 0 && self.0.hears.is_none() {
            let a = self.0.next.take();
            self.0.hears = Some(a);
            cx.ask(a, Request::Hear { most: self.0.most, takes: Takes::default() });
        }
    }
    fn look(&mut self, cx: &mut Cx) {
        let a = self.0.next.take();
        self.0.link = Some(a);
        cx.ask(a, Request::Link { seen: self.0.up });
    }
}
impl Device for Card {
    const NAME: &'static str = "card of trial";
    type Setup = Arc<Mutex<Seen>>;
    type State = S;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(seen: Self::Setup) -> Result<Self, Refused> {
        Ok(Card(S { next: Ask(1), sent: vec![], hears: None, link: None, most: 0, up: true }, seen))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 24).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)], ..Shape::default() }
    }
    fn state(&mut self) -> &mut S {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.look(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let bytes = match place.at {
            SEND => Frame::Own(packet(value).into()),
            FROM => Frame::Guest(vec![(value as u32 as u64, (value >> 32) as u32)].into()),
            _ => {
                self.0.most = value as u16;
                self.hear(cx);
                if value & ONCE != 0 {
                    self.0.most = 0;
                }
                return;
            }
        };
        let a = self.0.next.take();
        self.0.sent.push(a);
        cx.ask(a, Request::Transmit { bytes, work: Work::default() });
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        let seen = self.1.clone();
        let mut seen = seen.lock().unwrap();
        match answer {
            Answer::Packets(p) => {
                assert_eq!(self.0.hears.take(), Some(ask));
                seen.heard.push(p.to_vec());
                self.hear(cx);
            }
            Answer::Link(up) => {
                self.0.up = *up;
                seen.links.push(*up);
                self.look(cx);
            }
            other => {
                let at = self.0.sent.iter().position(|a| *a == ask).unwrap();
                assert!(at == 0 || seen.any_order, "they go in order");
                self.0.sent.remove(at);
                match other {
                    Answer::Done => seen.went += 1,
                    _ => seen.failed += 1,
                }
            }
        }
    }
}

/// The low half says how long it is, and the high one what it has.
fn packet(value: u64) -> Vec<u8> {
    (0..value as u32 as usize).map(|n| (value >> 32) as u8 ^ (n * 31) as u8 ^ (n >> 8) as u8).collect()
}
fn framed(p: &[u8]) -> Vec<u8> {
    [&(p.len() as u32).to_be_bytes(), p].concat()
}

struct Trial {
    machine: Arc<Machine>,
    card: Arc<Slot>,
    seen: Arc<Mutex<Seen>>,
    port: Port,
    turn: Arc<Turn>,
    net: Arc<Net>,
}
impl Trial {
    fn new() -> Trial {
        Self::with(|c| c)
    }
    fn with(how: fn(Cable) -> Cable) -> Trial {
        let turn = Turn::new().unwrap();
        let net = Net::new(&turn);
        let memory = Memory::new(vec![Part { start: 0x10000, len: 0x10000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
        let seen = Arc::<Mutex<Seen>>::default();
        let card = machine.add("card", Made::of::<Card>(seen.clone()).unwrap()).unwrap();
        machine.place(&card, 0, Some((Space::MEMORY, 0x1000)));
        let mut port = None;
        machine.set_outside(&card, |back| {
            let p = net.add_card(back);
            port = Some(p.clone());
            Box::new(how(Cable::new(vec![p], Arc::new(Mutex::new(memory)))))
        });
        machine.reset(&card, Reset::On);
        Trial { machine, card, seen, port: port.unwrap(), turn, net }
    }
    fn write(&self, at: u64, value: u64) {
        self.machine.door().write(Space::MEMORY, 0x1000 + at, &value.to_le_bytes());
    }
    fn heard(&self) -> Vec<Vec<u8>> {
        self.seen.lock().unwrap().heard.iter().flatten().map(|p| p.bytes.to_vec()).collect()
    }
    fn went(&self) -> u32 {
        self.seen.lock().unwrap().went
    }
}
#[track_caller]
fn until(mut what: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !what() {
        assert!(begun.elapsed() < Duration::from_secs(20), "it never happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}
/// Time enough for what must not happen.
fn a_while() {
    std::thread::sleep(Duration::from_millis(100));
}
fn place(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("oxhive-net-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

#[test]
fn a_stream_both_ways() {
    let t = Trial::new();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    t.net.add_far(Box::new(Stream::given(ours.into()).unwrap()));
    t.write(SEND, 7 << 32 | 100);
    let mut got = vec![0; 104];
    theirs.read_exact(&mut got).unwrap();
    assert_eq!(got, framed(&packet(7 << 32 | 100)));
    until(|| t.went() == 1);

    // Nobody hears: it stays there. Then it comes in order, in answers of two, and what is short is filled.
    let all: Vec<_> = (0..5).map(|n| packet(n << 32 | (n * 50 + 40))).collect();
    // In pieces that have nothing to do with the packets.
    for part in all.iter().flat_map(|p| framed(p)).collect::<Vec<_>>().chunks(33) {
        theirs.write_all(part).unwrap();
    }
    a_while();
    assert!(t.heard().is_empty());
    t.write(HEAR, 2);
    until(|| t.heard().len() == 5);
    let mut first = all[0].clone();
    first.resize(60, 0);
    assert_eq!(t.heard()[0], first);
    assert_eq!(t.heard()[1..], all[1..]);
    assert!(t.seen.lock().unwrap().heard.iter().all(|h| h.len() <= 2));
}

#[test]
fn a_far_end_that_does_not_read() {
    let t = Trial::new();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    t.net.add_far(Box::new(Stream::given(ours.into()).unwrap()));
    const COUNT: u64 = 64;
    for n in 0..COUNT {
        t.write(SEND, n << 32 | 60_000);
    }
    a_while();
    let went = t.went();
    assert!(went > 0 && u64::from(went) < COUNT, "{went} of them");
    let mut got = vec![0; 60_004];
    for n in 0..COUNT {
        theirs.read_exact(&mut got).unwrap();
        assert!(got == framed(&packet(n << 32 | 60_000)), "the one number {n}");
    }
    until(|| u64::from(t.went()) == COUNT);
}

#[test]
fn a_length_that_no_packet_has() {
    let t = Trial::new();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    t.net.add_far(Box::new(Stream::given(ours.into()).unwrap()));
    t.write(HEAR, 8);
    theirs.write_all(&framed(&packet(100))).unwrap();
    theirs.write_all(&[0xff; 8]).unwrap();
    until(|| t.heard().len() == 1);
    // It is not heard any more.
    let mut one = [0];
    theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    match theirs.read(&mut one) {
        Ok(0) => {}
        Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
        other => panic!("{other:?}"),
    }
    // What is sent now is lost, and nobody waits for it.
    t.write(SEND, 100);
    until(|| t.went() == 1);
}

#[test]
fn a_hub() {
    let t = Trial::new();
    let far: Vec<_> = (0..3)
        .map(|_| {
            let (ours, theirs) = UnixDatagram::pair().unwrap();
            t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
            theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            theirs
        })
        .collect();
    t.write(HEAR, 16);
    let mut got = [0; 2000];
    t.write(SEND, 3 << 32 | 90);
    for f in &far {
        assert_eq!(f.recv(&mut got).unwrap(), 90);
        assert_eq!(got[..90], packet(3 << 32 | 90));
    }
    far[1].send(&packet(4 << 32 | 80)).unwrap();
    until(|| t.heard() == [packet(4 << 32 | 80)]);
    for n in [0, 2] {
        assert_eq!(far[n].recv(&mut got).unwrap(), 80);
    }
    // Not to whoever sent it.
    far[1].set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    assert!(far[1].recv(&mut got).is_err());
}

#[test]
fn one_that_calls_and_one_that_listens() {
    let at = place("calls");
    let t = Trial::new();
    t.write(HEAR, 16);
    // Nobody is there yet.
    let far = Stream::connect(Address::Unix(at.clone()), Some(Duration::from_millis(20))).unwrap();
    t.net.add_far(Box::new(far));
    t.write(SEND, 70);
    until(|| t.went() == 1);
    let there = UnixListener::bind(&at).unwrap();
    for n in 1..4 {
        let (mut s, _) = there.accept().unwrap();
        s.write_all(&framed(&packet(n << 32 | 70))).unwrap();
        until(|| t.heard().last() == Some(&packet(n << 32 | 70)));
        // It ends, and is called again.
    }
    assert_eq!(t.heard().len(), 3);

    let at = place("listens");
    let t = Trial::new();
    t.write(HEAR, 16);
    let times = Arc::new(Mutex::new(vec![]));
    let told = times.clone();
    let far = Stream::listen(Address::Unix(at.clone())).unwrap().told(Arc::new(move |a| told.lock().unwrap().push(a.is_some())));
    t.net.add_far(Box::new(far));
    for n in 1..4 {
        let mut s = UnixStream::connect(&at).unwrap();
        s.write_all(&framed(&packet(n << 32 | 70))).unwrap();
        until(|| t.heard().last() == Some(&packet(n << 32 | 70)));
    }
    until(|| times.lock().unwrap().len() == 6);
    assert_eq!(*times.lock().unwrap(), [true, false, true, false, true, false]);
}

#[test]
fn messages_by_udp() {
    // Two that the system says are free, and nobody else asks for in between.
    let free = || std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (a, b) = (free(), free());
    let (here, there) = (a.local_addr().unwrap(), b.local_addr().unwrap());
    drop(a);
    let t = Trial::new();
    t.write(HEAR, 16);
    t.net.add_far(Box::new(Dgram::between(&Address::Inet(here), &Address::Inet(there)).unwrap()));
    t.write(SEND, 5 << 32 | 1400);
    let mut got = [0; 2000];
    b.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    assert_eq!(b.recv(&mut got).unwrap(), 1400);
    assert_eq!(got[..1400], packet(5 << 32 | 1400));
    b.send_to(&packet(6 << 32 | 1300), here).unwrap();
    until(|| t.heard() == [packet(6 << 32 | 1300)]);
}

#[test]
fn the_cable_and_the_stop() {
    let t = Trial::new();
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    theirs.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    t.port.set_link(false);
    until(|| t.seen.lock().unwrap().links == [false]);
    // It goes nowhere, and the guest does not wait.
    t.write(SEND, 70);
    until(|| t.went() == 1);
    assert!(theirs.recv(&mut [0; 100]).is_err());
    t.port.set_link(true);
    until(|| t.seen.lock().unwrap().links == [false, true]);

    // While the machine does not run nothing comes, and nothing is lost.
    t.net.hold(true);
    t.write(HEAR, 16);
    theirs.send(&packet(80)).unwrap();
    a_while();
    assert!(t.heard().is_empty());
    t.net.hold(false);
    until(|| t.heard() == [packet(80)]);
}

/// Another thread does the work, until it lets go of it.
#[test]
fn the_thread_of_another() {
    let t = Trial::new();
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    t.write(HEAR, 8);
    theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    for turn in 0..3 {
        let (file, does) = t.port.lend_thread().unwrap();
        assert!(t.port.lend_thread().is_none());
        let before = t.heard().len();
        theirs.send(&packet(80 + turn)).unwrap();
        a_while();
        assert_eq!(t.heard().len(), before, "ours is not to do it");
        let mut one = [rustix::event::PollFd::new(&file, rustix::event::PollFlags::IN)];
        assert_eq!(rustix::event::poll(&mut one, None).unwrap(), 1);
        assert!(does(), "it says that there was something");
        assert_eq!(t.heard().last(), Some(&packet(80 + turn)));
        t.write(SEND, 70);
        assert_eq!(theirs.recv(&mut [0; 200]).unwrap(), 70);
        drop(does);
        theirs.send(&packet(90 + turn)).unwrap();
        until(|| t.heard().last() == Some(&packet(90 + turn)));
    }
}

/// A guest makes room and looks at once: what was in the file before is there when its order ends.
#[test]
fn what_waits_comes_in_the_same_call() {
    let t = Trial::new();
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    theirs.send(&packet(80)).unwrap();
    a_while();
    assert!(t.heard().is_empty());
    t.write(HEAR, 8);
    assert_eq!(t.heard(), [packet(80)]);
}

#[test]
fn a_short_one() {
    for short in [false, true] {
        let t = Trial::new();
        let (ours, theirs) = UnixDatagram::pair().unwrap();
        t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
        if short {
            t.port.take_short();
        }
        theirs.send(b"12345").unwrap();
        t.write(HEAR, 8);
        let mut whole = b"12345".to_vec();
        if !short {
            whole.resize(60, 0);
        }
        until(|| t.heard() == [whole.clone()]);
    }
}

#[test]
fn from_the_memory_of_the_guest() {
    let t = Trial::new();
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    t.machine.door().write(Space::MEMORY, 0x10100, &packet(9 << 32 | 64));
    t.write(FROM, 64 << 32 | 0x10100);
    let mut got = [0; 2000];
    assert_eq!(theirs.recv(&mut got).unwrap(), 64);
    assert_eq!(got[..64], packet(9 << 32 | 64));
    // Out of it, and longer than any.
    t.write(FROM, 64 << 32 | 0x1fff0);
    t.write(FROM, 0xffff_ffff << 32 | 0x10000);
    until(|| t.seen.lock().unwrap().failed == 2);
}

/// Many without rest are sent by the thread. The order stays, each one has its answer, and a bad one is only itself.
#[test]
fn many_one_behind_another() {
    let t = Trial::with(Cable::in_bursts);
    t.seen.lock().unwrap().any_order = true;
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    t.net.add_far(Box::new(Stream::given(ours.into()).unwrap()));
    theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    const ALL: u64 = 900;
    let one = |n: u64| packet(n % 251 << 32 | 64);
    for n in 0..ALL {
        t.machine.door().write(Space::MEMORY, 0x10000 + 64 * n, &one(n));
    }
    for n in 0..ALL {
        t.write(FROM, 64 << 32 | (0x10000 + 64 * n));
        if n % 100 == 0 {
            t.write(FROM, 64 << 32 | 0x1fff0);
        }
    }
    for n in 0..ALL {
        let mut got = [0; 68];
        theirs.read_exact(&mut got).unwrap();
        assert_eq!(got[..], framed(&one(n)), "{n}");
    }
    until(|| t.went() == ALL as u32 && t.seen.lock().unwrap().failed == 9);
}

/// The cable or the other side goes while there are some on their way: the card has an answer for each one, and for the last with none after it.
#[test]
fn each_one_that_is_left_is_answered() {
    let t = Trial::with(Cable::in_bursts);
    t.seen.lock().unwrap().any_order = true;
    let (ours, theirs) = UnixStream::pair().unwrap();
    let far = t.net.add_far(Box::new(Stream::given(ours.into()).unwrap()));
    // Nobody reads them, so there are always some that wait.
    let _theirs = theirs;
    t.machine.door().write(Space::MEMORY, 0x10000, &packet(64));
    let answered = || {
        let s = t.seen.lock().unwrap();
        s.went + s.failed
    };
    let mut given = 0;
    let mut give = |n: u32| {
        for _ in 0..n {
            t.write(FROM, 64 << 32 | 0x10000);
        }
        given += n;
        given
    };
    give(50);
    t.port.set_link(false);
    let n = give(50);
    until(|| answered() == n);
    t.port.set_link(true);
    give(50);
    far.remove();
    let n = give(50);
    until(|| answered() == n);
    let n = give(1);
    until(|| answered() == n);
}

#[test]
fn filters_and_a_record() {
    /// It takes those that begin with this.
    struct Takes(u8, Way);
    impl Filter for Takes {
        fn see(&mut self, p: &Packet, way: Way) -> Verdict {
            if way == self.1 && p.bytes[0] == self.0 { Verdict::Taken } else { Verdict::Pass }
        }
    }
    let at = place("record");
    let t = Trial::new();
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    let far = t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    far.add_filter(1, Box::new(Dump::new(&at, 70, Box::new(|| (5, 7))).unwrap()), Spot::Last);
    far.add_filter(2, Box::new(Takes(1, Way::In)), Spot::First);
    let mut got = [0; 2000];
    for n in [1, 2] {
        t.write(SEND, n << 32 | 80);
    }
    until(|| t.went() == 2);
    assert_eq!(theirs.recv(&mut got).unwrap(), 80);
    assert_eq!(got[0], 2);
    far.remove_filter(1);
    let mut want = Vec::new();
    for n in [0xa1b2_c3d4u32, 4 << 16 | 2, 0, 0, 70, 1] {
        want.extend(n.to_ne_bytes());
    }
    // What goes in is seen the other way around: the record first, and then the one that takes.
    for n in [1, 2] {
        for n in [5u32, 7, 70, 80] {
            want.extend(n.to_ne_bytes());
        }
        want.extend(&packet(n << 32 | 80)[..70]);
    }
    assert_eq!(std::fs::read(&at).unwrap(), want);
}

#[test]
fn a_card_that_goes() {
    let t = Trial::new();
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    let far = t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    t.write(HEAR, 16);
    t.machine.remove(&t.card);
    t.port.remove();
    theirs.send(&packet(80)).unwrap();
    a_while();
    assert!(t.heard().is_empty());
    far.remove();
    assert!(theirs.send(&packet(80)).is_err(), "nobody has the other end any more");
    // The number is of the next one.
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    t.net.add_far(Box::new(Dgram::given(ours.into(), None).unwrap()));
    drop((theirs, t.turn));
}

/// A card whose guest has no driver yet: whoever is at the other end says something short and goes. It is seen by the filters, it is known that they went, and the card finds the packet later.
#[test]
fn who_goes_before_anybody_hears() {
    struct Sees(Arc<Mutex<Vec<Vec<u8>>>>);
    impl Filter for Sees {
        fn see(&mut self, p: &Packet, _: Way) -> Verdict {
            self.0.lock().unwrap().push(p.bytes.to_vec());
            Verdict::Pass
        }
    }
    for said in [&b""[..], b"8 bytes.", b"and these are 22 bytes"] {
        let t = Trial::new();
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (seen, told) = (Arc::<Mutex<Vec<_>>>::default(), Arc::<Mutex<Vec<bool>>>::default());
        let tells = told.clone();
        let far = t.net.add_far(Box::new(Stream::given(ours.into()).unwrap().told(Arc::new(move |who| tells.lock().unwrap().push(who.is_some())))));
        far.add_filter(1, Box::new(Sees(seen.clone())), Spot::Last);
        if !said.is_empty() {
            theirs.write_all(&framed(said)).unwrap();
        }
        drop(theirs);
        if said.is_empty() {
            until(|| *told.lock().unwrap() == [true, false]);
            continue;
        }
        until(|| *seen.lock().unwrap() == [said]);
        assert!(t.heard().is_empty());
        t.write(HEAR, 8);
        until(|| *told.lock().unwrap() == [true, false]);
        let mut whole = said.to_vec();
        whole.resize(60, 0);
        assert_eq!(t.heard(), [whole]);
    }
}

/// Many times in a row what was in the file before the guest made room is there when its order ends.
#[test]
fn what_waits_comes_in_the_same_call_every_time() {
    let t = Trial::new();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    t.net.add_far(Box::new(Stream::given(ours.into()).unwrap()));
    for n in 0..200 {
        theirs.write_all(&framed(&packet(n << 32 | 70))).unwrap();
        std::thread::sleep(REST);
        t.write(HEAR, ONCE | 1);
        assert_eq!(t.heard().last(), Some(&packet(n << 32 | 70)), "{n}");
    }
}
/// Between two orders of a guest that is looked at from outside there is more than this.
const REST: Duration = Duration::from_micros(100);
