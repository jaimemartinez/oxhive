// Own
use super::bus::{Bus, BusState, News, PART, Phase, Who, who};
use super::commands::{Cdb, Way};
use super::*;
// Of this module, and not those of the base.
use super::{Place, Setup};
use crate::around::{Around, Writes};
use oxhive_engine_base::*;
use std::collections::HashMap;

/// What a carrier of these commands sees: a memory, and drives that keep what is written until it is made safe.
struct Bench {
    set: Vec<(Place, Setup)>,
    s: BusState,
    news: Vec<News>,
    world: World,
}
struct World {
    memory: Memory,
    asks: Vec<(Ask, u8, Request)>,
    told: Vec<(u8, Tell)>,
    disks: HashMap<u8, Vec<u8>>,
    safe: HashMap<u8, Vec<u8>>,
    change: u64,
    /// The drives that are only read, and how long is one that is not whole here.
    read_only: Vec<u8>,
    long: HashMap<u8, u64>,
    bad: Option<Answer>,
}
impl Around for World {
    fn memory(&mut self) -> Result<&Memory, Beyond> {
        Ok(&self.memory)
    }
    fn ask(&mut self, ask: Ask, what: Request) {
        let Request::Of { drive, what } = what else { panic!("it does not say of which drive: {what:?}") };
        self.asks.push((ask, drive, *what));
    }
    fn forget(&mut self, ask: Ask) {
        self.asks.retain(|a| a.0 != ask);
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Of { drive, what } = what {
            self.told.push((drive, *what));
        }
    }
}
impl World {
    fn serve(&mut self, drive: u8, what: &Request) -> Answer {
        if let Some(bad) = &self.bad {
            return bad.clone();
        }
        let Some(disk) = self.disks.get_mut(&drive) else { return Answer::Failed };
        let range = |at: &u64, len: u64| *at as usize..(*at + len) as usize;
        match what {
            Request::Fill { at, to } => {
                let mut at = *at;
                for (g, len) in to.iter() {
                    self.memory.write(*g, &disk[range(&at, (*len).into())]).unwrap();
                    at += u64::from(*len);
                }
            }
            Request::Drain { at, from, safe } => {
                let begins = *at;
                let mut at = *at;
                for (g, len) in from.iter() {
                    self.memory.read(*g, &mut disk[range(&at, (*len).into())]).unwrap();
                    at += u64::from(*len);
                }
                if *safe {
                    let r = range(&begins, at - begins);
                    self.safe.get_mut(&drive).unwrap()[r.clone()].copy_from_slice(&disk[r]);
                }
            }
            Request::Read { at, len } => return Answer::Bytes(disk[range(at, (*len).into())].into()),
            Request::Write { at, bytes } => disk[range(at, bytes.len() as u64)].copy_from_slice(bytes),
            Request::Zero { at, len, .. } | Request::GiveBack { at, len } => disk[range(at, *len)].fill(0),
            Request::Flush => self.safe.insert(drive, disk.clone()).map_or((), drop),
            other => panic!("nobody asks a drive for {other:?}"),
        }
        Answer::Done
    }
}

const SLOTS: usize = 8;

fn sectors(bytes: usize) -> Vec<u8> {
    (0..bytes).map(|n| if n < 65536 { (n / 512) as u8 } else { 0 }).collect()
}

impl Bench {
    /// Each one by its words, with so many bytes in its drive.
    fn new(units: &[(&str, Option<usize>)]) -> Bench {
        let words = Options(vec![("units".into(), units.iter().map(|u| u.0).collect::<Vec<_>>().join("/"))]);
        let set = setups(&words, 256, 16384).unwrap();
        let disks: HashMap<_, _> = units.iter().enumerate().filter_map(|(n, u)| Some((n as u8, sectors(u.1?)))).collect();
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 22, file: None, read_only: false }]).unwrap();
        let s = BusState::new(&set, SLOTS);
        let mut b = Bench { s, set, news: vec![], world: World { memory, asks: vec![], told: vec![], safe: disks.clone(), disks, change: 1, read_only: vec![], long: HashMap::new(), bad: None } };
        b.begins();
        b
    }
    fn begins(&mut self) {
        self.with(|b| b.anew());
        self.go();
    }
    fn with<R>(&mut self, call: impl FnOnce(&mut Bus<'_, World>) -> R) -> R {
        let mut writes = Writes::default();
        let r = call(&mut Bus { set: &self.set, s: &mut self.s, cx: &mut self.world, writes: &mut writes, news: &mut self.news });
        writes.done(&mut self.world);
        self.s.check(&self.set, SLOTS).unwrap();
        // It goes to another engine and comes back the same.
        let bytes = self.s.to_bytes();
        assert_eq!(BusState::from_bytes(&bytes).unwrap(), self.s);
        r
    }
    fn answer(&mut self, n: usize) {
        let (ask, drive, what) = self.world.asks.remove(n);
        let answer = self.world.serve(drive, &what);
        assert!(self.with(|b| b.answered(ask, &answer)));
    }
    /// Until nothing is asked but what there is in each drive, which is said if it is another one.
    fn go(&mut self) {
        for _ in 0..100_000 {
            let change = self.world.change;
            let Some(n) = self.world.asks.iter().position(|a| !matches!(a.2, Request::Medium { seen } if seen == change)) else { return };
            if matches!(self.world.asks[n].2, Request::Medium { .. }) {
                let (ask, drive, _) = self.world.asks.remove(n);
                let bytes = self.world.disks.get(&drive).map(|d| self.world.long.get(&drive).copied().unwrap_or(d.len() as u64));
                let answer = Answer::Medium { change, bytes, read_only: self.world.read_only.contains(&drive) };
                assert!(self.with(|b| b.answered(ask, &answer)));
            } else {
                self.answer(n);
            }
        }
        panic!("it never ends");
    }
    /// A command with all its data, in portions of so many bytes, through the memory or by the controller. How it ended, and what it gave.
    fn does(&mut self, unit: (u16, u16), cdb: &[u8], given: &[u8], portion: usize, own: bool) -> (u8, Sense, Vec<u8>) {
        const AT: u64 = 0x10003;
        let mut whole: Cdb = [0; 16];
        whole[..cdb.len()].copy_from_slice(cdb);
        let (mut out, mut went) = (Vec::new(), 0);
        self.with(|b| b.begin(3, unit.0, unit.1, whole));
        loop {
            self.go();
            self.news.clear();
            match self.s.phase(3) {
                Phase::ToGuest(left) => {
                    let len = portion.min(left as usize);
                    if own {
                        assert!(self.with(|b| b.fetch(3, len as u32)));
                        self.go();
                        let bytes = self.news.iter().find_map(|n| if let News::Moved { slot: 3, bytes } = n { bytes.clone() } else { None }).unwrap();
                        assert_eq!(bytes.len(), len);
                        out.extend(bytes);
                    } else {
                        // Twice the same length apart, so that whatever goes further is seen.
                        self.world.memory.write(AT, &vec![0xcc; len + 1]).unwrap();
                        let first = len / 3;
                        assert!(self.with(|b| b.pass(3, vec![(AT, first as u32), (AT + first as u64, (len - first) as u32)].into())));
                        self.go();
                        let mut bytes = vec![0; len + 1];
                        self.world.memory.read(AT, &mut bytes).unwrap();
                        assert_eq!(bytes.pop(), Some(0xcc));
                        out.extend(bytes);
                    }
                }
                Phase::FromGuest(left) => {
                    let bytes = &given[went..went + portion.min(left as usize)];
                    went += bytes.len();
                    if own {
                        assert!(self.with(|b| b.give(3, bytes)));
                    } else {
                        self.world.memory.write(AT, bytes).unwrap();
                        let first = bytes.len() / 2;
                        assert!(self.with(|b| b.pass(3, vec![(AT, first as u32), (AT + first as u64, (bytes.len() - first) as u32)].into())));
                    }
                }
                Phase::Ended { .. } => break,
                other => panic!("{cdb:x?} is {other:?}"),
            }
        }
        let (status, sense) = self.with(|b| b.take(3)).unwrap();
        // Whoever tells the sense with the end.
        if let Who::Unit(n) = who(&self.set, unit.0, unit.1) {
            self.with(|b| b.told(n));
        }
        (status, sense, out)
    }
    fn good(&mut self, cdb: &[u8], given: &[u8]) -> Vec<u8> {
        let (status, sense, out) = self.does((0, 0), cdb, given, 1 << 20, false);
        assert_eq!((status, sense), (0, why::NONE), "{cdb:x?}");
        out
    }
    fn wrong(&mut self, cdb: &[u8]) -> Sense {
        let (status, sense, out) = self.does((0, 0), cdb, &[], 1 << 20, false);
        assert_eq!((status, out.len()), (2, 0), "{cdb:x?}");
        sense
    }
    fn power_cut(&mut self) {
        self.world.disks = self.world.safe.clone();
    }
}

const HD: &str = "0.0:hd:serial=S123";
const READY: [u8; 6] = [0; 6];

fn disk() -> Bench {
    let mut b = Bench::new(&[(HD, Some(1 << 24))]);
    assert_eq!(b.wrong(&READY), why::RESET);
    b
}
/// A read or a write of blocks: which one, from where and how many.
fn moves(code: u8, flags: u8, at: u32, count: u16) -> [u8; 10] {
    let (a, c) = (at.to_be_bytes(), count.to_be_bytes());
    [code, flags, a[0], a[1], a[2], a[3], 0, c[0], c[1], 0]
}

#[test]
fn in_portions_of_any_length() {
    let mut b = disk();
    for own in [false, true] {
        for portion in [1, 7, 100, 511, 512, 513, 1024, 5000, 1 << 20] {
            let portion = if own { portion.min(PART as usize) } else { portion };
            let data: Vec<u8> = (0..4096 + 512).map(|n| (n * 7 / 5 + portion) as u8).collect();
            assert_eq!(b.does((0, 0), &moves(0x2a, 0, 300, 9), &data, portion, own).0, 0);
            assert_eq!(b.world.disks[&0][300 * 512..309 * 512], data);
            assert_eq!(b.world.disks[&0][309 * 512..310 * 512], [0; 512]);
            let (status, _, out) = b.does((0, 0), &moves(0x28, 0, 300, 9), &[], portion, own);
            assert_eq!((status, out == data), (0, true), "{portion} {own}");
        }
    }
}

/// What was to be safe is there after a power cut, and what was not is not. Also what a guest wrote with the cache off, after its machine moves.
#[test]
fn a_power_cut() {
    let data = |n: usize| vec![n as u8 + 1; 512];
    let there = |b: &Bench| (0..100).filter(|n| b.world.disks[&0][n * 4096..n * 4096 + 512] == data(*n)[..]).count();
    let fresh = || {
        let mut b = disk();
        b.world.disks.get_mut(&0).unwrap().fill(0);
        b.world.safe = b.world.disks.clone();
        b
    };
    // The way, whether it is to be there, and how many flushes are asked for by the guest.
    for (code, flags, after, off, all) in [(0x2a, 8, false, false, true), (0x2e, 0, false, false, true), (0x2a, 0, true, false, true), (0x2a, 0, false, true, true), (0x2a, 0, false, false, false)] {
        for portion in [512, 100] {
            let mut b = fresh();
            if off {
                b.good(&[0x15, 0x10, 0, 0, 24, 0], &[&[0, 0, 0, 0, 8, 0x12][..], &[0; 18]].concat());
                // It moves: another bus takes its state.
                let state = BusState::from_bytes(&b.s.to_bytes()).unwrap();
                b.s = state;
                b.world.asks.clear();
                b.with(|b| b.resume());
                assert_eq!(b.good(&[0x1a, 8, 8, 0, 24, 0], &[])[6], 0);
            }
            for n in 0..100 {
                assert_eq!(b.does((0, 0), &moves(code, flags, n as u32 * 8, 1), &data(n), portion, portion == 100).0, 0);
                if after {
                    b.good(&moves(0x35, 0, 0, 0), &[]);
                }
            }
            assert_eq!(there(&b), 100);
            b.power_cut();
            assert_eq!(there(&b), if all { 100 } else { 0 }, "{code:x} {flags} {after} {off} {portion}");
        }
    }
}

/// In the middle of anything it goes on in another engine, with the same asked for again.
#[test]
fn it_moves_in_the_middle() {
    let mut b = disk();
    let data: Vec<u8> = (0..2048).map(|n| n as u8 ^ 0x5a).collect();
    b.world.memory.write(0x1000, &data).unwrap();
    let mut cdb = [0; 16];
    cdb[..10].copy_from_slice(&moves(0x2a, 8, 64, 4));
    b.with(|b| b.begin(0, 0, 0, cdb));
    assert_eq!(b.s.phase(0), Phase::FromGuest(2048));
    let mut from = 0;
    for len in [700u32, 1024, 324] {
        assert!(b.with(|b| b.pass(0, vec![(0x1000 + u64::from(from), len)].into())));
        from += len;
        while b.s.phase(0) == Phase::Busy {
            let asked: Vec<_> = b.world.asks.drain(..).collect();
            b.with(|b| b.resume());
            assert_eq!(b.world.asks, asked);
            let n = b.world.asks.iter().position(|a| !matches!(a.2, Request::Medium { .. })).unwrap();
            b.answer(n);
        }
    }
    assert_eq!(b.with(|b| b.take(0)), Some((0, why::NONE)));
    assert_eq!(b.world.safe[&0][64 * 512..68 * 512], data);
}

#[test]
fn given_up() {
    let mut b = disk();
    let mut cdb = [0; 16];
    cdb[..10].copy_from_slice(&moves(0x28, 0, 0, 1));
    b.with(|b| b.begin(0, 0, 0, cdb));
    assert!(b.with(|b| b.abort(0)), "it waited for the guest, and nothing was asked of the drive");
    assert_eq!(b.s.phase(0), Phase::Free);
    b.with(|b| b.begin(0, 0, 0, cdb));
    b.with(|b| b.pass(0, vec![(0x1000, 512)].into()));
    b.news.clear();
    assert!(!b.with(|b| b.abort(0)), "the drive may still write in the memory of the guest");
    assert_eq!((b.s.phase(0), b.news.len()), (Phase::Busy, 0));
    b.go();
    assert_eq!((b.s.phase(0), &b.news[..]), (Phase::Free, &[News::Left { slot: 0 }][..]));
    assert!(b.s.idle());
}

/// Also of blocks that are larger than what is written at once.
#[test]
fn the_same_block_over_and_over() {
    for (words, size) in [(HD, 512), ("0.0:hd:logical_block_size=1048576", 1 << 20)] {
        let mut b = Bench::new(&[(words, Some(1 << 24))]);
        assert_eq!(b.wrong(&READY), why::RESET);
        let count = (1 << 23) / size;
        let block: Vec<u8> = (0..size).map(|n| (n % 253) as u8).collect();
        b.good(&moves(0x41, 0, 1, count as u16), &block);
        let disk = &b.world.disks[&0];
        assert!(disk[size..size * (count + 1)].chunks(size).all(|c| c == block) && disk[size * (count + 1)..].iter().all(|n| *n == 0), "{size}");
        b.good(&moves(0x41, 0, 1, count as u16), &vec![0; size]);
        assert!(b.world.disks[&0][size..].iter().all(|n| *n == 0), "{size}");
    }
}

#[test]
fn errors_reach_the_guest() {
    let mut b = disk();
    for (answer, read, write) in [(Answer::Failed, why::UNREADABLE, why::FAILED), (Answer::NoRoom, why::FULL, why::FULL)] {
        b.world.bad = Some(answer);
        assert_eq!(b.wrong(&moves(0x28, 0, 0, 1)), read);
        let given = [1; 1024];
        for cdb in [moves(0x2a, 0, 0, 2), moves(0x41, 0, 0, 9), moves(0x35, 0, 0, 0)] {
            assert_eq!(b.does((0, 0), &cdb, &given, 300, false).1, write, "{cdb:x?}");
        }
    }
    b.world.bad = None;
    // Without whoever tells it by itself, it stays until it is asked for.
    let mut cdb = [0; 16];
    cdb[0] = 0xff;
    b.with(|b| b.begin(0, 0, 0, cdb));
    assert_eq!(b.with(|b| b.take(0)), Some((2, why::COMMAND)));
    let asks = [3, 0, 0, 0, 18, 0];
    assert_eq!(b.good(&asks, &[]), fixed(why::COMMAND));
    assert_eq!(b.good(&asks, &[]), fixed(why::NONE));
}

#[test]
fn a_disc_is_changed() {
    let mut b = Bench::new(&[("0.0:cd", Some(1 << 20))]);
    assert_eq!(b.wrong(&READY), why::RESET);
    b.good(&READY, &[]);
    let events = [0x4a, 1, 0, 0, 0x10, 0, 0, 0, 8, 0];
    assert_eq!(b.good(&events, &[]), [0, 4, 4, 0x10, 0, 2, 0, 0]);
    b.world.disks.insert(0, sectors(1 << 21));
    b.world.change += 1;
    b.go();
    assert_eq!((b.wrong(&READY), b.wrong(&READY)), (why::TAKEN_OUT, why::CHANGED));
    b.good(&READY, &[]);
    assert_eq!(b.good(&events, &[])[4..6], [2, 2]);
    assert_eq!(b.good(&moves(0x25, 0, 0, 0), &[]), [0, 0, 3, 0xff, 0, 0, 8, 0]);
    // It is taken out.
    b.world.disks.clear();
    b.world.change += 1;
    b.go();
    assert_eq!((b.wrong(&READY), b.wrong(&READY), b.wrong(&READY)), (why::TAKEN_OUT, why::EMPTY, why::EMPTY));
    assert_eq!(b.good(&events, &[])[4..6], [0, 1]);
}

/// A disk grew: its new part is of use when the guest has asked how long it is.
#[test]
fn a_disk_grows() {
    let mut b = disk();
    b.world.disks.insert(0, sectors(1 << 25));
    b.world.change += 1;
    b.go();
    assert_eq!(b.news.pop(), Some(News::Unit { unit: 0, what: why::GREW }));
    assert_eq!(b.wrong(&READY), why::GREW);
    assert_eq!(b.wrong(&moves(0x28, 0, 1 << 15, 1)), why::BEYOND);
    b.good(&moves(0x25, 0, 0, 0), &[]);
    b.good(&moves(0x28, 0, 1 << 15, 1), &[]);
}

/// What the program of Debian 13 (10.0.13) said to each of these commands, one after another: `packaging/engine/scsi.py` asks it.
#[test]
fn as_that_one_answers() {
    fn bytes(text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let of = |t: &str| u8::from_str_radix(t, 16).unwrap();
            if let Some(r) = rest.strip_prefix('(') {
                let (one, r) = r.split_once(')').unwrap();
                let (b, n) = one.split_once('*').unwrap();
                out.extend(std::iter::repeat_n(of(b), n.parse().unwrap()));
                rest = r;
            } else {
                out.push(of(&rest[..2]));
                rest = &rest[2..];
            }
        }
        out
    }
    let (mut b, mut wrong, mut count) = (None, String::new(), 0);
    for line in include_str!("qemu.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(what) = line.strip_prefix("= ") {
            const HERE: u64 = 1 << 24;
            let words: Vec<(&str, &str)> = what.split(' ').map(|w| w.split_once(',').unwrap()).collect();
            let long = |n: &str| n.trim_end_matches('r').parse::<u64>().ok();
            let units: Vec<_> = words.iter().map(|(w, n)| (*w, long(n).map(|n| n.min(HERE) as usize))).collect();
            let mut new = Bench::new(&units);
            new.world.read_only = (0..).zip(&words).filter(|(_, w)| w.1.ends_with('r')).map(|(n, _)| n).collect();
            new.world.long = (0..).zip(&words).filter_map(|(n, w)| Some((n, long(w.1)?))).collect();
            // As if it began with them.
            new.s = BusState::new(&new.set, SLOTS);
            new.world.asks.clear();
            new.begins();
            b = Some(new);
            continue;
        }
        let b = b.as_mut().unwrap();
        // See that program for what each word is.
        let w: Vec<&str> = line.split(' ').collect();
        let (target, unit) = w[0].split_once('.').unwrap();
        let unit = (target.parse().unwrap(), unit.parse().unwrap());
        let cdb = bytes(w[1]);
        let (room, given) = match w[2].split_at(1) {
            ("<", n) => (n.parse().unwrap(), vec![]),
            (">", b) => (0, bytes(b)),
            _ => (0, vec![]),
        };
        count += 1;
        let mut whole = [0; 16];
        whole[..cdb.len()].copy_from_slice(&cdb);
        let fits = match b.with(|b| b.way(who(b.set, unit.0, unit.1), &whole)) {
            Way::None => true,
            Way::ToGuest(n) => n <= room,
            Way::FromGuest(n) => n <= given.len() as u64,
        };
        let ours = if fits {
            let (status, sense, out) = b.does(unit, &cdb, &given, 1 << 20, false);
            (0, status, sense, out)
        } else {
            (1, 0, why::NONE, vec![])
        };
        let theirs = (w[3].parse::<u8>().unwrap(), w[4].parse::<u8>().unwrap(), bytes(w[5].trim_matches('-')), bytes(w[6].trim_matches(['-', '?'])));
        // Only its first ones are written there.
        let same = (ours.0, ours.1) == (theirs.0, theirs.1) && (theirs.2.is_empty() && ours.2 == why::NONE || theirs.2 == ours.2) && ours.3.get(..theirs.3.len()) == Some(&theirs.3) && (w[6] == "?" || theirs.3.len() == 300 || ours.3.len() == theirs.3.len());
        if !same {
            wrong += &format!("{line}\n    ours: {} {} {:02x?} {:02x?}\n", ours.0, ours.1, ours.2, &ours.3[..ours.3.len().min(80)]);
        }
    }
    assert!(wrong.is_empty(), "of {count}:\n{wrong}");
    assert!(count > 2000, "only {count}");
}

state! {
    pub struct ToyState: "toy", version 1 {
        bus: BusState,
        /// How many bytes were given to the guest by the controller, so that they are seen.
        sum: u64,
    }
}
/// A controller of nothing: a write of 8 bytes gives a command or a portion of its data.
struct Toy {
    set: Vec<(Place, Setup)>,
    s: ToyState,
}
impl Toy {
    fn with(&mut self, cx: &mut Cx<'_>, call: impl FnOnce(&mut Bus<'_, Cx<'_>>)) {
        let (mut writes, mut news) = (Writes::default(), Vec::new());
        call(&mut Bus { set: &self.set, s: &mut self.s.bus, cx, writes: &mut writes, news: &mut news });
        for n in news {
            if let News::Moved { bytes: Some(b), .. } = n {
                self.s.sum = b.iter().fold(self.s.sum, |s, b| s.wrapping_mul(31).wrapping_add((*b).into()));
            }
        }
        writes.done(cx);
    }
}
impl Device for Toy {
    const NAME: &'static str = "toy-scsi";
    type Setup = Vec<(Place, Setup)>;
    type State = ToyState;
    const OPTIONS: &'static [Opt] = OPTIONS;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        setups(options, 8, 8)
    }
    fn new(set: Self::Setup) -> Result<Self, Refused> {
        Ok(Toy { s: ToyState { bus: BusState::new(&set, SLOTS), sum: 0 }, set })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 16)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut ToyState {
        &mut self.s
    }
    fn check(&self, s: &ToyState) -> Result<(), Refused> {
        s.bus.check(&self.set, SLOTS)
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.with(cx, |b| b.resume());
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx<'_>) {
        self.s.sum = 0;
        self.with(cx, |b| b.anew());
    }
    fn read(&mut self, place: oxhive_engine_base::Place, _: Size, _: &mut Cx<'_>) -> u64 {
        match self.s.bus.phase(place.at as usize % SLOTS) {
            Phase::Free => self.s.sum,
            Phase::Busy => 1,
            Phase::ToGuest(n) => 2 | n << 8,
            Phase::FromGuest(n) => 3 | n << 8,
            Phase::Ended { status, sense } => u64::from_le_bytes([4, status, sense[0], sense[1], sense[2], 0, 0, 0]),
        }
    }
    fn write(&mut self, place: oxhive_engine_base::Place, _: Size, v: u64, cx: &mut Cx<'_>) {
        let bits = |from: u32, len: u32| v >> from & ((1 << len) - 1);
        let slot = bits(0, 3) as usize;
        self.with(cx, |b| match (b.s.phase(slot), place.at) {
            (Phase::Free, _) => {
                const CODES: [u8; 32] = [0, 3, 0x12, 0x1a, 0x15, 0x1b, 0x1e, 0x25, 0x9e, 0x28, 0x28, 0x2a, 0x2a, 0x2e, 0x35, 0x41, 0x41, 0x93, 0x42, 0x42, 0xa0, 0x43, 0x46, 0x4a, 0x51, 0x5a, 0xad, 0xbd, 0x88, 0x8a, 0x08, 0x0a];
                let mut p = [0; 16];
                p[0] = CODES[bits(8, 5) as usize];
                p[1] = [0, 8, 1, 0x10][bits(13, 2) as usize];
                p[2] = if p[0] < 0x20 || p[0] == 0x5a { bits(16, 8) as u8 } else { 0 };
                let long = p[0] >= 0x80 && p[0] < 0xa0;
                p[if long { 9 } else { 5 }] = bits(24, 6) as u8;
                p[4] = if p[0] < 0x20 { bits(30, 6) as u8 } else { bits(30, 1) as u8 };
                p[if long { 13 } else { 8 }] = bits(36, 5) as u8;
                b.begin(slot, bits(3, 2) as u16 % 3, bits(5, 2) as u16 / 3, p);
            }
            (Phase::Ended { .. }, _) if v & 0x80 != 0 => {
                b.take(slot);
            }
            _ if bits(8, 5) == 0 => {
                b.abort(slot);
            }
            (Phase::ToGuest(n) | Phase::FromGuest(n), at) => {
                let len = if bits(13, 1) == 0 { n } else { bits(14, 11).min(n) } as u32;
                match b.s.phase(slot) {
                    Phase::ToGuest(_) if at >= 8 => b.fetch(slot, len.min(PART)),
                    Phase::FromGuest(_) if at >= 8 => b.give(slot, &vec![bits(32, 1) as u8 * 0x11; len.min(4096) as usize]),
                    _ => b.pass(slot, vec![(bits(32, 16), len / 2), (0x4000 + bits(48, 14), len - len / 2)].into()),
                };
            }
            _ => {}
        });
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) {
        self.with(cx, |b| {
            b.answered(ask, answer);
        });
    }
}

#[test]
fn it_keeps_the_laws() {
    let words = "0.0:hd:serial=A1/0.1:hd:logical_block_size=4096:write-cache=off/1.0:cd";
    trial::laws::<Toy>(&Toy::setup(&Options(vec![("units".into(), words.into())])).unwrap());
}
