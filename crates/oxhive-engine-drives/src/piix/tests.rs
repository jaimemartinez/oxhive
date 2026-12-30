// Own
use super::knows::*;
use super::*;
use crate::testing::{Shared, filled};
use oxhive_engine_pci::{Bus, Pci, regs};
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Three>>(&(SEAT, setup()));
    trial::laws::<Pci<PiixIde<true>>>(&(SEAT, setup()));
}

/// Those laws hardly ever find a command by chance: here most of what is written is one.
#[test]
fn it_keeps_the_laws_with_a_guest_that_knows_it() {
    trial::laws::<Pci<Knows>>(&(SEAT, setup()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Three>>(&(SEAT, setup()), &[include_str!("../piix3ide/states/1.hex")]);
    trial::old_states::<Pci<PiixIde<true>>>(&(SEAT, setup()), &[include_str!("../piix4ide/states/1.hex")]);
}

#[derive(Default)]
struct Irqs(Mutex<[bool; 2]>);
impl Sink for Irqs {
    fn line(&self, n: u16, high: bool) {
        self.0.lock().unwrap()[usize::from(n)] = high;
    }
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    irqs: Arc<Irqs>,
    drives: Shared,
}

const MASTER_AT: u64 = 0xc000;
const TABLE: u64 = 0x1000;
const DATA: u64 = 0x100000;

fn machine() -> (Arc<Machine>, Arc<Slot>, Arc<Irqs>) {
    let memory = Memory::new(vec![Part { start: 0, len: 0x400000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("ide", Made::of::<Pci<Three>>((SEAT, setup())).unwrap()).unwrap();
    let irqs = Arc::new(Irqs::default());
    for n in 0..2 {
        machine.join_sink(&slot, n, irqs.clone(), n);
    }
    (machine, slot, irqs)
}

fn bench() -> Bench {
    begun(false)
}
/// If `late`, its drives do not say yet what they have.
fn begun(late: bool) -> Bench {
    let (machine, slot, irqs) = machine();
    let drives = Shared::join(&machine, &slot, [(0, filled(2048)), (2, filled(128))]);
    drives.with(|d| d.late = late);
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    for (at, value) in [(regs::BARS + 16, MASTER_AT as u32), (regs::COMMAND, 7)] {
        door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at as u64, &value.to_le_bytes());
    }
    Bench { door, machine, slot, irqs, drives }
}

impl Bench {
    fn get(&mut self, at: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, at, &mut b);
        b[0]
    }
    fn set(&mut self, at: u64, value: u8) {
        self.door.write(Space::PORTS, at, &[value]);
    }
    /// The one that is there, and whether it was called for.
    fn irq(&mut self, n: usize) -> bool {
        self.irqs.0.lock().unwrap()[n]
    }
    fn give(&mut self, base: u64, registers: [u8; 6], code: u8) {
        for (at, value) in (1..).zip(registers) {
            self.set(base + at, value);
        }
        self.set(base + 7, code);
    }
    fn take(&mut self, base: u64, len: usize) -> Vec<u8> {
        let mut all = vec![0; len];
        all.chunks_mut(2).for_each(|w| self.door.read(Space::PORTS, base, w));
        all
    }
    fn put(&mut self, base: u64, bytes: &[u8]) {
        bytes.chunks(4).for_each(|w| self.door.write(Space::PORTS, base, w));
    }
    fn packet(&mut self, dma: bool, limit: u16, packet: [u8; 12]) {
        self.give(0x170, [dma.into(), 0, 0, limit as u8, (limit >> 8) as u8, 0], 0xa0);
        assert_eq!((self.get(0x177) & 0x89, self.get(0x172)), (8, 1));
        self.put(0x170, &packet);
    }
    fn table(&mut self, cable: u64, pieces: &[(u64, u32)]) {
        let m = self.machine.memory();
        for (n, (at, len)) in pieces.iter().enumerate() {
            let last = if n + 1 == pieces.len() { 1u32 << 31 } else { 0 };
            m.write(TABLE + n as u64 * 8, &(*at as u32).to_le_bytes()).unwrap();
            m.write(TABLE + n as u64 * 8 + 4, &(len & 0xffff | last).to_le_bytes()).unwrap();
        }
        self.door.write(Space::PORTS, MASTER_AT + cable * 8 + 4, &(TABLE as u32).to_le_bytes());
    }
    fn memory(&self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at, &mut b).unwrap();
        b
    }
}

#[test]
fn a_guest_finds_them() {
    let mut b = bench();
    for (base, low, high) in [(0x1f0, 0, 0), (0x170, 0x14, 0xeb)] {
        b.set(base + 0x206, 4);
        b.set(base + 0x206, 0);
        assert_eq!((b.get(base + 4), b.get(base + 5), b.get(base + 1)), (low, high, 1));
        b.set(base + 6, 0xb0);
        assert_eq!((b.get(base + 7), b.get(base + 0x206)), (0, 0));
        b.set(base + 6, 0xa0);
    }
    assert_eq!((b.get(0x1f7), b.get(0x177)), (0x50, 0));
    b.give(0x1f0, [0, 0, 0, 0, 0, 0], 0xec);
    assert_eq!((b.irq(0), b.get(0x3f6), b.irq(0), b.get(0x1f7), b.irq(0)), (true, 0x58, true, 0x58, false));
    let id = b.take(0x1f0, 512);
    assert_eq!((&id[20..28], &id[120..124], b.get(0x1f7)), (&b"MQ0000 1"[..], &2048u32.to_le_bytes()[..], 0x50));
    b.give(0x170, [0, 0, 0, 0, 0, 0], 0xec);
    assert_eq!((b.get(0x177), b.get(0x171), b.get(0x174), b.get(0x175)), (0x41, 4, 0x14, 0xeb));
    b.give(0x170, [0, 0, 0, 0, 0, 0], 0xa1);
    assert_eq!(b.take(0x170, 512)[..2], [0xc0, 0x85]);
}

/// Until a drive says what it has it is there and busy, also after a reset, and it takes no command.
#[test]
fn a_drive_that_answers_late() {
    let mut b = begun(true);
    assert_eq!((b.get(0x1f7) & 0x80, b.get(0x177) & 0x80), (0x80, 0x80));
    for control in [4, 0] {
        b.set(0x3f6, control);
    }
    b.give(0x1f0, [0, 1, 3, 0, 0, 0xe0], 0x20);
    assert_eq!((b.get(0x1f7) & 0x81, b.drives.done().len()), (0x80, 0));
    let what = b.drives.with(|d| {
        d.late = false;
        d.medium(0)
    });
    b.drives.say(0, what);
    assert_eq!((b.get(0x1f7), b.get(0x177) & 0x80), (0x50, 0x80));
    b.give(0x1f0, [0, 1, 3, 0, 0, 0xe0], 0x20);
    assert!(b.take(0x1f0, 512) == filled(4)[1536..]);
}

#[test]
fn by_program() {
    let mut b = bench();
    let disk = filled(2048);
    // One by one, and in blocks of 4 with the last one short.
    b.give(0x1f0, [0, 4, 0, 0, 0, 0xa0], 0xc6);
    for (code, block) in [(0x20, 1), (0xc4, 4)] {
        b.give(0x1f0, [0, 6, 10, 0, 0, 0xe0], code);
        let mut all = Vec::new();
        while all.len() < 6 * 512 {
            assert!(b.irq(0));
            assert_eq!(b.get(0x1f7), 0x58);
            let n = (6 * 512 - all.len()).min(block * 512);
            all.extend(b.take(0x1f0, n));
        }
        assert_eq!((all == disk[5120..8192], b.get(0x1f7), b.irq(0), b.get(0x1f3)), (true, 0x50, false, 16));
    }
    b.drives.done();
    for code in [0x30, 0xc5] {
        b.give(0x1f0, [0, 5, 100, 0, 0, 0xe0], code);
        assert!(!b.irq(0));
        b.put(0x1f0, &disk[..5 * 512]);
        assert_eq!((b.irq(0), b.get(0x1f7)), (true, 0x50));
        b.drives.with(|d| assert_eq!(d.all[&0][51200..53760], disk[..2560]));
    }
    assert_eq!(b.drives.done().len(), 5 + 2);
    // Without a cache, each piece is made safe before the guest hears of it.
    b.give(0x1f0, [0x82, 0, 0, 0, 0, 0xa0], 0xef);
    b.drives.done();
    b.give(0x1f0, [0, 1, 100, 0, 0, 0xe0], 0x30);
    b.put(0x1f0, &disk[..512]);
    assert!(matches!(b.drives.done()[..], [(0, Request::Write { .. }), (0, Request::Flush)]));
    // By cylinder, head and sector: the 1st of head 1 is that of 63.
    b.give(0x1f0, [0, 1, 1, 0, 0, 0xa1], 0x20);
    assert_eq!(b.take(0x1f0, 512), disk[63 * 512..64 * 512]);
}

/// What the guest was told that is safe is there after a power cut, also if it turned the cache off before a move.
#[test]
fn a_power_cut_after_a_move() {
    for (feature, code, safe) in [(0x82, 0x30, 100), (0x82, 0xca, 100), (2, 0xca, 0)] {
        let mut b = bench();
        b.give(0x1f0, [feature, 0, 0, 0, 0, 0xa0], 0xef);
        b.drives.with(|d| d.loses());
        let states = b.machine.take();
        let (machine, slot, irqs) = machine();
        machine.set_memory(b.machine.memory());
        b.drives.go_on(&machine, &slot);
        machine.put(&states).unwrap();
        let mut b = Bench { door: machine.door(), machine, slot, irqs, ..b };
        for n in 0..100u8 {
            b.machine.memory().write(DATA, &[n + 1; 512]).unwrap();
            b.table(0, &[(DATA, 512)]);
            b.give(0x1f0, [0, 1, n * 2, 0, 0, 0xe0], code);
            if code == 0x30 {
                b.put(0x1f0, &[n + 1; 512]);
            } else {
                b.set(MASTER_AT, 1);
                b.set(MASTER_AT, 0);
                b.set(MASTER_AT + 2, 4);
            }
            assert_eq!(b.get(0x1f7), 0x50);
        }
        b.drives.with(|d| d.power_cut());
        let there = b.drives.with(|d| (0..100).filter(|n| d.all[&0][n * 1024..][..512] == [*n as u8 + 1; 512]).count());
        assert_eq!(there, safe, "{feature:x} {code:x}");
    }
}

/// A command may ask for more than 4 GiB of a disc, and the machine moves in the middle of it.
#[test]
fn a_very_long_read_moves() {
    let mut b = begun(true);
    b.drives.say(2, Answer::Medium { change: 1, bytes: Some(10 << 30), read_only: true });
    // It tells first that there is a disc.
    b.packet(false, 2048, [0; 12]);
    b.packet(false, 2048, [0; 12]);
    b.drives.hold(true);
    b.packet(false, 2048, [0xa8, 0, 0, 0, 0, 0, 0, 0x40, 0, 0, 0, 0]);
    assert_eq!(b.drives.with(|d| d.held.len()), 1);
    let states = b.machine.take();
    let (machine, slot, _) = machine();
    b.drives.go_on(&machine, &slot);
    machine.put(&states).unwrap();
    assert_eq!(b.drives.with(|d| d.held.iter().map(|h| h.1.clone()).collect::<Vec<_>>()), [Request::Of { drive: 2, what: Box::new(Request::Read { at: 0, len: 2048 }) }]);
}

/// The last sector that has an address, in a disk that has more.
#[test]
fn the_farthest_sector_moves() {
    let mut b = begun(true);
    b.drives.say(0, Answer::Medium { change: 1, bytes: Some(1 << 60), read_only: false });
    b.drives.hold(true);
    for registers in [[0, 0, 0xff, 0xff, 0xff, 0xe0], [0, 1, 0xff, 0xff, 0xff, 0xe0]] {
        b.give(0x1f0, registers, 0);
    }
    b.set(0x1f7, 0x24);
    let states = b.machine.take();
    let (machine, slot, _) = machine();
    b.drives.go_on(&machine, &slot);
    machine.put(&states).unwrap();
    assert_eq!(b.drives.with(|d| d.held.iter().map(|h| h.1.clone()).collect::<Vec<_>>()), [Request::Of { drive: 0, what: Box::new(Request::Read { at: ((1 << 48) - 1) * 512, len: 512 }) }]);
}

#[test]
fn by_bus_master() {
    let mut b = bench();
    let disk = filled(2048);
    b.table(0, &[(DATA, 1024), (DATA + 8192, 3072)]);
    b.give(0x1f0, [0, 8, 10, 0, 0, 0xe0], 0xc8);
    assert_eq!((b.get(0x1f7), b.get(MASTER_AT + 2)), (0x58, 0));
    b.set(MASTER_AT, 9);
    assert_eq!((b.irq(0), b.get(MASTER_AT + 2), b.get(0x1f7)), (true, 4, 0x50));
    b.set(MASTER_AT, 0);
    b.set(MASTER_AT + 2, 4);
    assert_eq!((b.get(MASTER_AT + 2), b.memory(DATA, 1024) == disk[5120..6144], b.memory(DATA + 8192, 3072) == disk[6144..9216]), (0, true, true));
    // More room than what is needed: it stays active until it is stopped. Less: nobody calls.
    for (count, status, irq) in [(4, 5, true), (9, 0, false)] {
        b.give(0x1f0, [0, count, 10, 0, 0, 0xe0], 0xca);
        b.set(MASTER_AT, 1);
        assert_eq!((b.get(MASTER_AT + 2), b.irq(0)), (status, irq));
        b.set(MASTER_AT, 0);
        b.set(MASTER_AT + 2, 4);
        assert_eq!((b.get(MASTER_AT + 2), b.get(0x1f7)), (0, 0x50));
    }
    b.drives.with(|d| d.bad = Some((512, Answer::Failed)));
    b.give(0x1f0, [0, 1, 1, 0, 0, 0xe0], 0xc8);
    b.set(MASTER_AT, 9);
    assert_eq!((b.irq(0), b.get(MASTER_AT + 2), b.get(0x1f7), b.get(0x1f1)), (true, 4, 0x41, 4));
}

#[test]
fn a_reset_waits_for_what_is_under_way() {
    let mut b = bench();
    b.drives.hold(true);
    b.table(0, &[(DATA, 512)]);
    b.give(0x1f0, [0, 1, 1, 0, 0, 0xe0], 0xca);
    b.set(MASTER_AT, 1);
    // It cannot be cut.
    b.set(MASTER_AT, 0);
    assert_eq!(b.get(MASTER_AT + 2) & 1, 1);
    b.set(0x3f6, 4);
    b.set(0x3f6, 0);
    assert_eq!(b.get(0x3f6) & 0x80, 0x80);
    b.give(0x1f0, [0, 1, 1, 0, 0, 0xe0], 0xec);
    assert_eq!(b.get(0x3f6) & 0x80, 0x80);
    b.drives.let_go(0);
    assert_eq!((b.get(0x1f7), b.get(0x1f1), b.get(MASTER_AT + 2) & 1), (0x50, 1, 0));

    // And in another engine.
    b.give(0x1f0, [0, 1, 7, 0, 0, 0xe0], 0x20);
    b.set(0x3f6, 4);
    b.give(0x170, [0, 0, 0, 0, 8, 0], 0xa0);
    b.put(0x170, &[0x28, 0, 0, 0, 0, 3, 0, 0, 1, 0, 0, 0]);
    let asked = |b: &Bench| b.drives.with(|d| d.held.iter().map(|h| h.1.clone()).collect::<Vec<_>>());
    let before = asked(&b);
    assert_eq!(before.len(), 2);
    let states = b.machine.take();
    let (machine, slot, irqs) = machine();
    machine.set_memory(b.machine.memory());
    b.drives.go_on(&machine, &slot);
    machine.put(&states).unwrap();
    let mut b = Bench { door: machine.door(), machine, slot, irqs, ..b };
    assert_eq!(asked(&b), before);
    b.drives.let_go(0);
    b.drives.let_go(0);
    assert_eq!((b.get(0x1f7), b.get(0x1f1)), (0x50, 1));
    assert_eq!(b.take(0x170, 2048), filled(128)[6144..8192]);
    assert_eq!(b.slot.spent().failures, 0);
}

#[test]
fn a_disc() {
    let mut b = bench();
    let disc = filled(128);
    // By program, in pieces that do not end where the sectors do.
    b.packet(false, 3000, [0x28, 0, 0, 0, 0, 4, 0, 0, 3, 0, 0, 0]);
    let mut all = Vec::new();
    for n in [3000, 3000, 144] {
        assert_eq!((b.irq(1), b.get(0x172), b.get(0x174), b.get(0x175)), (true, 2, n as u8, (n >> 8) as u8));
        assert_eq!(b.get(0x177), 0x58);
        all.extend(b.take(0x170, n));
    }
    assert_eq!((all == disc[8192..14336], b.irq(1), b.get(0x172), b.get(0x177)), (true, true, 3, 0x50));
    b.packet(false, 0xffff, [0xbe, 0, 0, 0, 0, 1, 0, 0, 2, 0xf8, 0, 0]);
    let raw = b.take(0x170, 4704);
    assert_eq!((&raw[2364..2368], raw[2368..4416] == disc[4096..6144]), (&[0, 2, 2, 1][..], true));
    // A reply of an odd length.
    b.packet(false, 0xfffe, [0x12, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!((b.get(0x174), b.take(0x170, 6), b.get(0x177)), (5, vec![5, 0x80, 0, 0x21, 31, 0], 0x50));
    // By bus master.
    b.table(1, &[(DATA, 4096)]);
    b.packet(true, 0, [0x28, 0, 0, 0, 0, 4, 0, 0, 2, 0, 0, 0]);
    b.set(MASTER_AT + 8, 9);
    assert_eq!((b.irq(1), b.get(MASTER_AT + 10), b.get(0x172), b.memory(DATA, 4096) == disc[8192..12288]), (true, 4, 3, true));
    b.set(MASTER_AT + 8, 0);
    b.packet(true, 0, [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    b.table(1, &[(DATA, 8)]);
    b.set(MASTER_AT + 8, 9);
    assert_eq!((b.memory(DATA, 8), b.get(0x177)), (vec![0, 0, 0, 31, 0, 0, 8, 0], 0x50));
}

/// Its table, and where the bytes go, in registers and in no memory. Rules 1 and 2 of docs/engine-specs/must-not.md.
#[test]
fn it_does_not_reach_registers() {
    // There is no memory from here on: registers are there in a machine.
    for bad in [0x3f_fffcu32, 0x40_0000, 0xe000_0000, 0xffff_fffc] {
        for (table, code) in [(false, 0xc8), (true, 0xc8), (false, 0xca), (true, 0xca), (false, 6), (true, 6)] {
            let mut b = begun(false);
            b.table(0, &[(if table { DATA } else { bad.into() }, 512)]);
            if table {
                b.door.write(Space::PORTS, MASTER_AT + 4, &bad.to_le_bytes());
            }
            b.give(0x1f0, [code & 1, 1, 8, 0, 0, 0xe0], code);
            let before = b.memory(0, 0x3f_f000);
            b.set(MASTER_AT, if code == 0xc8 { 9 } else { 1 });
            assert!(b.memory(0, 0x3f_f000) == before);
            assert_eq!(b.slot.spent().failures, 0);
            // It is of use again.
            b.set(MASTER_AT, 0);
            b.set(MASTER_AT + 2, 6);
            b.set(0x3f6, 4);
            b.set(0x3f6, 0);
            b.table(0, &[(DATA, 512)]);
            b.give(0x1f0, [0, 1, 8, 0, 0, 0xe0], 0xc8);
            b.set(MASTER_AT, 9);
            assert!(b.memory(DATA, 512) == filled(9)[4096..], "{bad:#x} {table} {code:#x}");
        }
    }
}

/// With each kind of request that has no answer yet, each way of not wanting it any more. Rule 3.
#[test]
fn what_nobody_wants_any_more() {
    for code in [0xc8, 0xca, 0x20, 0xe7, 6] {
        for way in 0..5 {
            let mut b = bench();
            b.machine.memory().write(DATA, &[1, 0, 0, 0, 0, 0, 1, 0]).unwrap();
            b.table(0, &[(DATA, 512)]);
            b.drives.hold(true);
            // What was in the count goes to its high half, for those of 48 bits.
            b.set(0x1f2, 0);
            b.give(0x1f0, [1, 1, 8, 0, 0, 0xe0], code);
            b.set(MASTER_AT, if code == 0xc8 { 9 } else { 1 });
            let (back, token) = b.drives.with(|d| (d.back(), d.held.first().unwrap_or_else(|| panic!("{code:#x} asks for nothing")).0));
            let memory = b.memory(0, 0x40_0000);
            match way {
                0 => b.machine.reset_all(Reset::Machine),
                1 => b.machine.reset(&b.slot, Reset::Bus),
                2 => b.machine.remove(&b.slot),
                3 => b.set(0x3f6, 4),
                _ => b.set(MASTER_AT, 0),
            }
            let answer = if code == 0x20 { Answer::Bytes(vec![7; 512].into()) } else { Answer::Done };
            back.answer(token, answer);
            assert!(b.memory(0, 0x40_0000) == memory, "{code:#x}, way {way}: its answer wrote in the memory");
            if way == 2 {
                continue;
            }
            assert_eq!(b.slot.spent().failures, 0);
            b.drives.with(|d| d.held.clear());
            b.drives.hold(false);
            b.set(0x3f6, 4);
            b.set(0x3f6, 0);
            b.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | (regs::BARS + 16) as u64, &(MASTER_AT as u32).to_le_bytes());
            b.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | regs::COMMAND as u64, &7u32.to_le_bytes());
            b.set(MASTER_AT, 0);
            b.set(MASTER_AT + 2, 6);
            b.table(0, &[(DATA, 512)]);
            b.give(0x1f0, [0, 1, 8, 0, 0, 0xe0], 0xc8);
            b.set(MASTER_AT, 9);
            assert!(b.memory(DATA, 512) == filled(9)[4096..], "{code:#x}, way {way}");
        }
    }
}

/// The guest changes its table while the drive works. Rule 9.
#[test]
fn the_table_is_read_once() {
    let mut b = bench();
    b.drives.hold(true);
    b.table(0, &[(DATA, 256), (DATA + 4096, 768)]);
    b.give(0x1f0, [0, 2, 8, 0, 0, 0xe0], 0xc8);
    b.set(MASTER_AT, 9);
    b.machine.memory().write(TABLE, &[0xff; 16]).unwrap();
    b.drives.let_go(0);
    let mut got = b.memory(DATA, 256);
    got.extend(b.memory(DATA + 4096, 768));
    assert!(got == filled(10)[4096..]);
}

/// Less room than a sector, in odd pieces, and pieces that go round 64 KiB. Rules 7, 8 and 12.
#[test]
fn any_room_for_an_answer() {
    for code in [0xc8, 0xca, 6] {
        for pieces in [&[(DATA, 2)][..], &[(DATA, 510)], &[(DATA, 510), (DATA + 1024, 2)], &[(DATA, 0x1_0000)], &[(DATA + 0xfffe, 0x1_0000)], &[(DATA, 2), (DATA, 2), (DATA, 2)]] {
            let mut b = bench();
            b.table(0, pieces);
            b.give(0x1f0, [1, 255, 8, 0, 0, 0xe0], code);
            b.set(MASTER_AT, if code == 0xc8 { 9 } else { 1 });
            b.set(MASTER_AT, 0);
            assert_eq!(b.slot.spent().failures, 0, "{code:#x} {pieces:x?}");
            b.set(0x3f6, 4);
            b.set(0x3f6, 0);
            assert_eq!((b.get(0x1f7), b.get(0x1f1)), (0x50, 1), "{code:#x} {pieces:x?}");
        }
    }
}
