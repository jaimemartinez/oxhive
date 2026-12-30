// Own
//! The rules of docs/engine-specs/must-not.md with each device of here: what a guest that wants to do harm would try. What only one device has is in its own tests.
use crate::testing::{Drive, Guest, MEMORY, WAYS, Way};
use crate::{Virtio, balloon::Balloon, blk, crypto::Crypto, input::{KEYBOARD, Person}, iommu::Iommu, lent::{self, Lent}, mem::{self, Mem}, net::Net, pmem::Pmem, rng::Rng, serial::{self, Serial}, share::Share};
use oxhive_engine_base::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

state! {
    struct WitnessState: "witness", version 1 {
        none: bool,
    }
}
/// Registers that nobody but a processor should touch. It counts who does.
struct Witness(WitnessState, Arc<AtomicU64>);
impl Device for Witness {
    const NAME: &'static str = "witness";
    type Setup = Arc<AtomicU64>;
    type State = WitnessState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(seen: Self::Setup) -> Result<Self, Refused> {
        Ok(Witness(WitnessState { none: false }, seen))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("witness", 0x10000)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut WitnessState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.1.fetch_add(1, Relaxed);
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {
        self.1.fetch_add(1, Relaxed);
    }
}
const REGISTERS: u64 = 0xfd00_0000;
/// Far from the queues and from the rooms of `Guest`.
const DATA: u64 = 0x30_0000;

/// As each one is tried here.
trait Tried: Virtio {
    fn made() -> Self::Setup;
}
macro_rules! tried {
    ($($device:ty: $setup:expr),*) => {
        $(impl Tried for $device {
            fn made() -> Self::Setup {
                $setup
            }
        })*
    };
}
tried!(blk::Blk: blk::Setup::default(), Net: Default::default(), Rng: Default::default(), Serial: serial::Setup { most: 2, ..Default::default() }, Balloon: Default::default(), Share: Default::default(), Iommu: Default::default(), Lent<{ lent::BLK }>: lent::Setup { queues: 2, offers: u64::MAX, config: vec![0; 60], ..Default::default() }, Person<KEYBOARD>: Default::default(), Crypto: Default::default(), Pmem: Default::default(), Mem: mem::Setup { at: 4 << 30, size: 1 << 30, wanted: 1 << 28, ..Default::default() });

struct Watched {
    g: Guest,
    witness: Arc<Slot>,
    touched: Arc<AtomicU64>,
}

fn watched<D: Tried>(way: Way, slow: bool) -> Watched {
    let g = Guest::new::<D>(way, D::made(), Drive { bytes: vec![0; 8 << 20], slow, ..Drive::default() });
    let touched: Arc<AtomicU64> = Arc::default();
    let witness = g.machine.add("witness", Made::of::<Witness>(touched.clone()).unwrap()).unwrap();
    let w = Watched { g, witness, touched };
    w.at(REGISTERS);
    w
}
impl Watched {
    fn at(&self, at: u64) {
        self.g.machine.place(&self.witness, 0, Some((Space::MEMORY, at)));
    }
    fn good(&self, what: &str) {
        assert_eq!(self.touched.load(Relaxed), 0, "{what}: somebody was in the registers");
        assert_eq!(self.g.slot.spent().failures, 0, "{what}: it failed inside");
    }
    /// Puts the same in all its queues, and rings by the register and by the line.
    fn all(&mut self, pieces: &[(u64, u32, bool)], apart: bool) {
        for n in 0..self.g.queues() {
            self.g.put(n, pieces, apart);
            self.g.ring(n);
            self.g.machine.message(&self.g.slot, n as u16, 0, 0);
        }
    }
    /// After what was wrong it can begin again and works.
    fn goes_on(&mut self, what: &str) {
        self.g.elsewhere = None;
        self.g.start(0);
        self.all(&[(DATA, 64, false), (DATA + 0x1000, 64, true)], false);
        self.good(what);
        assert_eq!(self.g.read(0x70) & 7, 7, "{what}");
    }
}

/// A test with each device, as each guest speaks with it.
macro_rules! each {
    ($test:ident) => {
        for way in WAYS {
            $test::<blk::Blk>(way);
            $test::<Net>(way);
            $test::<Rng>(way);
            $test::<Serial>(way);
            $test::<Balloon>(way);
            $test::<Share>(way);
            $test::<Lent<{ lent::BLK }>>(way);
            // They have only the new interface.
            if !way.old() {
                $test::<Person<KEYBOARD>>(way);
                $test::<Iommu>(way);
                $test::<Crypto>(way);
                $test::<Pmem>(way);
                $test::<Mem>(way);
            }
        }
    };
}

/// Rules 1 and 10.
fn registers<D: Tried>(way: Way) {
    let mut w = watched::<D>(way, false);
    // Its own registers, those of another, the edge of the memory, where there is nothing, and the last address of all.
    for to in [crate::testing::AT, REGISTERS, MEMORY - 16, 0x8000_0000, !0xfff] {
        // The table, what the guest writes, what the device writes, and a table apart.
        for which in 0..4 {
            let what = format!("{} {way:?}, the ring {which} in {to:#x}", D::NAME);
            w.g.elsewhere = Some((which, to));
            w.g.start(0);
            w.all(&[(DATA, 64, false), (DATA + 0x1000, 64, true)], which == 3);
            w.good(&what);
            w.goes_on(&what);
        }
        for pieces in [
            vec![(to, 16, false), (DATA, 512, true)],
            vec![(DATA, 16, false), (to, 512, true)],
            vec![(DATA, 16, false), (DATA, 512, true), (to, 1, true)],
            vec![(to, 64, false)],
            vec![(to, 64, true)],
            // It begins in the memory and ends out of it.
            vec![(DATA, 16, false), (MEMORY - 8, 512, true)],
        ] {
            let what = format!("{} {way:?}, {pieces:x?}", D::NAME);
            w.g.start(0);
            w.all(&pieces, false);
            w.good(&what);
            w.goes_on(&what);
        }
    }
}
#[test]
fn no_register_is_written_by_a_device() {
    each!(registers);
}

/// Rule 2: the same registers, put over the rings and the buffers after the device was told where they are, and what is written there begun by an answer, a message and a timer.
fn covered<D: Tried>(way: Way) {
    let mut w = watched::<D>(way, true);
    w.g.start(0);
    let mut over = vec![DATA, DATA + 0x10000];
    over.extend(w.g.rings(0));
    for at in over {
        let what = format!("{} {way:?}, registers over {at:#x}", D::NAME);
        w.g.start(0);
        w.all(&[(DATA, 16, false), (DATA + 0x10000, 512, true), (DATA + 0x20000, 1, true)], false);
        w.at(at & !0xffff);
        let mut b = [0; 1];
        w.g.machine.door().read(Space::MEMORY, at & !0xffff, &mut b);
        assert_eq!(w.touched.swap(0, Relaxed), 1, "they are over the memory");
        while w.g.waiting() > 0 {
            w.g.answer(0);
        }
        for n in 0..w.g.queues() {
            w.g.ring(n);
            w.g.machine.message(&w.g.slot, n as u16, 0, 0);
        }
        let now = w.g.machine.clock.now();
        w.g.machine.step(now.after(2_000_000_000)).unwrap();
        w.good(&what);
        w.at(REGISTERS);
        w.g.write(0x70, 0);
        while w.g.waiting() > 0 {
            w.g.answer(0);
        }
        w.goes_on(&what);
    }
}
#[test]
fn registers_come_over_the_memory_while_it_works() {
    each!(covered);
}

/// Rules 7, 8 and 12: pieces of every length that is near of one that means something, with zeros and with all ones; and nothing is written out of them.
fn lengths<D: Tried>(way: Way) {
    let mut w = watched::<D>(way, false);
    let (from, into) = (DATA + 0x1000, DATA + 0x4000);
    for with in [0, 0xff] {
        for out in [0, 1, 2, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 31, 32, 33] {
            for room in [0, 1, 2, 3, 7, 8, 11, 12, 13, 19, 20, 21, 511, 513] {
                w.g.memory.write(from, &[with; 64]).unwrap();
                w.g.memory.write(into, &[0xa5; 1024]).unwrap();
                let pieces: Vec<_> = [(from, out, false), (into, room, true)].into_iter().filter(|p| p.1 > 0).collect();
                if pieces.is_empty() {
                    continue;
                }
                w.g.start(0);
                w.all(&pieces, false);
                w.good(&format!("{} {way:?}, {out} bytes and room for {room}, of {with:#x}", D::NAME));
                let mut b = [0; 1024];
                w.g.memory.read(into, &mut b).unwrap();
                assert!(b[room as usize..].iter().all(|b| *b == 0xa5), "{} {way:?}: more than the {room} that there were", D::NAME);
            }
        }
    }
    // Queues and lines that there are not.
    for n in [w.g.queues() as u32, 0x3ff, 0x400, 0x7fff, 0x8000, 0xffff] {
        w.g.start(0);
        w.g.write(0x30, n);
        assert_eq!(w.g.read(0x34), 0);
        for at in [0x38, 0x3c, 0x40, 0x44, 0x80, 0x90, 0xa0, 0xc0] {
            w.g.write(at, 0xffff_ffff);
        }
        w.g.ring(n as usize);
        for line in [n as u16, 1 << 15 | n as u16] {
            w.g.machine.message(&w.g.slot, line, u64::MAX, u64::MAX);
        }
        w.good(&format!("{} {way:?}, the queue {n}", D::NAME));
    }
}
#[test]
fn lengths_and_numbers_that_are_not_right() {
    each!(lengths);
}

/// Rule 9: what is in the memory changes without rest while it is used.
fn changing<D: Tried>(way: Way) {
    let mut w = watched::<D>(way, false);
    w.g.start(0);
    let rings: Vec<[u64; 3]> = (0..w.g.queues()).map(|n| w.g.rings(n)).collect();
    let (memory, end) = (w.g.memory.clone(), AtomicBool::new(false));
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut odd = 0x9e37_79b9_7f4a_7c15u64;
            while !end.load(Relaxed) {
                odd = odd.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
                let r = odd >> 20;
                let [table, driver, _] = rings[r as usize % rings.len()];
                // Good and bad by turns, in the first places of the table and in what a buffer says.
                let at = [DATA, DATA + 0x1000, REGISTERS, crate::testing::AT, MEMORY - 4, u64::MAX][(r >> 8) as usize % 6];
                let len = [1, 12, 16, 20, 512, 4096, 0, u32::MAX][(r >> 12) as usize % 8];
                let flags = (r >> 16) as u16 & 0x8087;
                let place = table + 16 * (r >> 32 & 7);
                memory.write(place, &at.to_le_bytes()).unwrap();
                memory.write(place + 8, &len.to_le_bytes()).unwrap();
                memory.store_u16(place + 12, flags).unwrap();
                memory.store_u16(place + 14, if way.packed() { flags } else { (r >> 36) as u16 & 7 }).unwrap();
                if !way.packed() {
                    memory.store_u16(driver + 4 + 2 * (r >> 40 & 7), (r >> 44) as u16 & 7).unwrap();
                    memory.store_u16(driver + 2, (r >> 48) as u16 & 15).unwrap();
                }
                memory.write(DATA + (r >> 24 & 15), &[r as u8]).unwrap();
            }
        });
        for _ in 0..60 {
            w.g.start(0);
            for _ in 0..20 {
                (0..rings.len()).for_each(|n| w.g.ring(n));
            }
        }
        end.store(true, Relaxed);
    });
    w.good(&format!("{} {way:?}", D::NAME));
    w.goes_on(D::NAME);
}
#[test]
fn what_changes_while_it_is_read_is_believed_once() {
    each!(changing);
}

/// Rule 3: a request that has no answer yet, and all the ways in which its device can go away meanwhile. When the answer comes at last nothing of the guest changes.
#[test]
fn nothing_comes_back_to_a_device_that_is_not_there() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Goes {
        Out,
        Machine,
        Bus,
        ByItself,
        Moved,
    }
    let whole = |g: &Guest| {
        let mut b = vec![0; MEMORY as usize];
        g.memory.read(0, &mut b).unwrap();
        b
    };
    for way in WAYS {
        // Reading, writing, flushing, giving room back and zeros.
        for kind in [0u32, 1, 4, 11, 13] {
            for goes in [Goes::Out, Goes::Machine, Goes::Bus, Goes::ByItself, Goes::Moved] {
                let what = format!("{way:?}, a request {kind}, {goes:?}");
                let mut g = Guest::new::<blk::Blk>(way, blk::Setup::default(), Drive { bytes: vec![7; 1 << 20], slow: true, ..Drive::default() });
                g.start(0);
                let (head, data, answer) = (DATA, DATA + 0x1000, DATA + 0x2000);
                g.memory.write(head, &u128::from(kind).to_le_bytes()).unwrap();
                g.memory.write(data, &(8u128 << 64).to_le_bytes()).unwrap();
                g.memory.write(answer, &[0xaa]).unwrap();
                g.put(0, &[(head, 16, false), (data, if kind > 10 { 16 } else { 512 }, kind == 0), (answer, 1, true)], false);
                g.ring(0);
                assert_eq!(g.waiting(), 1, "{what}");
                let token = g.end.drive.lock().unwrap().waiting[0].0;
                let before = whole(&g);
                match goes {
                    Goes::Out => g.machine.remove(&g.slot),
                    Goes::Machine => g.machine.reset(&g.slot, Reset::Machine),
                    Goes::Bus => g.machine.reset(&g.slot, Reset::Bus),
                    Goes::ByItself => {
                        // This one waits, and the guest knows: until then its memory is lent.
                        g.write(0x70, 0);
                        assert_eq!((g.read(0x70), g.waiting()), (0x40, 1), "{what}");
                        g.answer(0);
                        assert_eq!(g.read(0x70), 0, "{what}");
                        let mut after = whole(&g);
                        if kind == 0 {
                            after[data as usize..][..512].copy_from_slice(&before[data as usize..][..512]);
                        }
                        assert!(after == before, "{what}: neither the queue nor the answer");
                        continue;
                    }
                    Goes::Moved => {
                        g = g.moved::<blk::Blk>(blk::Setup::default());
                        assert_eq!(g.waiting(), 1, "{what}: it is asked again, once");
                        g.answer(0);
                        assert_eq!(g.back(0).len(), 1, "{what}");
                        let done = whole(&g);
                        g.tell(token, Answer::Done);
                        assert!(whole(&g) == done, "{what}: and the answer of before does nothing");
                        continue;
                    }
                }
                assert_eq!(g.waiting(), 0, "{what}: nobody wants it");
                g.tell(token, Answer::Done);
                g.tell(token, Answer::Failed);
                assert!(whole(&g) == before, "{what}");
                assert_eq!(g.slot.spent().failures, 0, "{what}");
            }
        }
    }
}

/// The same with each of the others: whatever it had asked for and in every way in which it goes, any answer that comes later does nothing.
fn gone<D: Tried>(way: Way) {
    for goes in 0..4 {
        let what = format!("{} {way:?}, the way {goes}", D::NAME);
        let mut w = watched::<D>(way, true);
        w.g.memory.write(DATA, &[0; 64]).unwrap();
        w.g.start(0);
        w.all(&[(DATA, 64, false), (DATA + 0x1000, 64, true)], false);
        let tokens: Vec<Token> = {
            let d = w.g.end.drive.lock().unwrap();
            let some = d.waiting.iter().map(|x| x.0).chain(d.hears.iter().map(|x| x.0)).chain(d.receives.iter().map(|x| x.0)).chain(d.links.values().copied());
            some.chain(d.inputs.iter().map(|x| x.0)).chain(d.link).chain(d.medium).collect()
        };
        // The table of a translation asks nobody for anything, and all the memory of a guest that begins is its own.
        assert!(!tokens.is_empty() || [Iommu::NAME, Balloon::NAME].contains(&D::NAME), "{what}: it asked for nothing");
        match goes {
            0 => w.g.machine.remove(&w.g.slot),
            1 => w.g.machine.reset(&w.g.slot, Reset::Machine),
            2 => w.g.machine.reset(&w.g.slot, Reset::Bus),
            _ => w.g = w.g.moved::<D>(D::made()),
        }
        let whole = |g: &Guest| {
            let mut b = vec![0; MEMORY as usize];
            g.memory.read(0, &mut b).unwrap();
            b
        };
        let before = whole(&w.g);
        for token in tokens {
            let packet = Packet { bytes: vec![0xff; 60].into(), work: packet::Rest::default() };
            for answer in [Answer::Done, Answer::Failed, Answer::Unknown, Answer::Filled(8), Answer::Bytes(vec![0xff; 8].into()), Answer::Packets(vec![packet].into()), Answer::Link(false), Answer::Places(vec![1, 1].into())] {
                w.g.tell(token, answer);
            }
        }
        assert!(whole(&w.g) == before, "{what}");
        assert_eq!(w.g.slot.spent().failures, 0, "{what}");
    }
}
#[test]
fn what_each_one_had_asked_for_comes_too_late() {
    each!(gone);
}

/// Rule 13: a guest that asks without rest a drive that does not answer, also beginning again each time.
#[test]
fn what_waits_has_an_end() {
    for way in WAYS {
        let mut g = Guest::new::<blk::Blk>(way, blk::Setup::default(), Drive { bytes: vec![0; 1 << 20], slow: true, ..Drive::default() });
        let places = usize::from(blk::Setup::default().places);
        let mut most = 0;
        for _ in 0..5 {
            g.start(0);
            for _ in 0..places {
                g.put(0, &[(DATA, 16, false), (DATA + 0x1000, 512, true), (DATA + 0x2000, 1, true)], true);
                g.ring(0);
            }
            assert_eq!(g.waiting(), places, "{way:?}: those of the first time, and no more");
            let state = g.machine.take().iter().map(|(_, s)| s.len()).sum::<usize>();
            assert!(most == 0 || state <= most + 64, "{way:?}: its state grew from {most} to {state}");
            most = most.max(state);
        }
        for _ in 0..places {
            g.answer(0);
        }
        let now = g.machine.clock.now();
        g.machine.step(now.after(1)).unwrap();
        assert_eq!(g.waiting(), places, "{way:?}: now the last ones");
        for _ in 0..places {
            g.answer(0);
        }
        assert_eq!(g.back(0).len(), places, "{way:?}");
    }
}
