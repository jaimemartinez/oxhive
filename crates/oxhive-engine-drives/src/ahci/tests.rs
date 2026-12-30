// Own
use super::knows::*;
use super::*;
use crate::testing::{Shared, filled};
use oxhive_engine_pci::{Bus, regs};
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Ahci>>(&(SEAT, setup()));
}

/// Those laws hardly ever find a command by chance: here the guest writes whole ones, and other things in between.
#[test]
fn it_keeps_the_laws_with_a_guest_that_knows_it() {
    trial::laws::<Pci<Knows>>(&(SEAT, setup()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Ahci>>(&(SEAT, setup()), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Pin(Mutex<bool>);
impl Sink for Pin {
    fn line(&self, _: u16, high: bool) {
        *self.0.lock().unwrap() = high;
    }
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    pin: Arc<Pin>,
    drives: Shared,
}

const REGISTERS: u64 = 0xe000_0000;
const LIST: u64 = 0x10000;
const RECEIVED: u64 = 0x18000;
const TABLES: u64 = 0x20000;
const DATA: u64 = 0x100000;

fn machine() -> (Arc<Machine>, Arc<Slot>, Arc<Pin>) {
    let memory = Memory::new(vec![Part { start: 0, len: 0x400000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
    let slot = machine.add("ahci", Made::of::<Pci<Ahci>>((SEAT, setup())).unwrap()).unwrap();
    let pin = Arc::new(Pin::default());
    machine.join_sink(&slot, oxhive_engine_pci::FunctionLines::of(slot.shape()).unwrap().out, pin.clone(), 0);
    (machine, slot, pin)
}

/// A disk of 1 MiB in port 0 and a disc of 64 KiB in port 2, with the ports running as a driver leaves them.
fn bench() -> Bench {
    let mut b = asleep(false);
    for port in [0, 2] {
        b.start(port);
        assert_eq!(b.said(port), 1);
    }
    b
}
/// The same before a driver touches the ports. If `late`, its drives do not say yet what they have.
fn asleep(late: bool) -> Bench {
    let (machine, slot, pin) = machine();
    let drives = Shared::join(&machine, &slot, [(0, filled(2048)), (2, filled(128))]);
    drives.with(|d| d.late = late);
    machine.reset(&slot, Reset::On);
    let mut b = Bench { door: machine.door(), machine, slot, pin, drives };
    b.config(regs::BARS + 20, REGISTERS as u32);
    b.config(regs::COMMAND, 7);
    b.set(4, 1);
    b.set(4, 2);
    b
}

impl Bench {
    fn config(&mut self, at: usize, value: u32) {
        self.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at as u64, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, REGISTERS + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, REGISTERS + at, &value.to_le_bytes());
    }
    fn port(&mut self, port: u64, at: u64) -> u32 {
        self.get(0x100 + 0x80 * port + at)
    }
    fn set_port(&mut self, port: u64, at: u64, value: u32) {
        self.set(0x100 + 0x80 * port + at, value);
    }
    fn start(&mut self, port: u64) {
        self.set_port(port, 0, (LIST + port * 0x400) as u32);
        self.set_port(port, 8, (RECEIVED + port * 0x100) as u32);
        self.set_port(port, 0x14, u32::MAX);
        self.set_port(port, 0x18, 0x10);
        self.set_port(port, 0x18, 0x11);
    }
    fn memory(&self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at, &mut b).unwrap();
        b
    }
    /// Writes a command in a slot, with its pieces, and does not give it yet.
    fn write(&mut self, port: u64, slot: u64, fis: &[u8], packet: &[u8], pieces: &[(u64, u32)]) {
        let m = self.machine.memory();
        let table = TABLES + port * 0x10000 + slot * 0x400;
        let mut head = vec![5, 0, pieces.len() as u8, 0, 0, 0, 0, 0];
        head.extend(table.to_le_bytes());
        m.write(LIST + port * 0x400 + slot * 32, &head).unwrap();
        m.write(table, &[0; 0x80]).unwrap();
        m.write(table, fis).unwrap();
        m.write(table + 0x40, packet).unwrap();
        for (n, (at, len)) in pieces.iter().enumerate() {
            let mut e = at.to_le_bytes().to_vec();
            e.extend([0; 4]);
            e.extend((len - 1).to_le_bytes());
            m.write(table + 0x80 + n as u64 * 16, &e).unwrap();
        }
    }
    fn run(&mut self, port: u64, fis: &[u8], packet: &[u8], pieces: &[(u64, u32)]) {
        self.write(port, 0, fis, packet, pieces);
        self.set_port(port, 0x38, 1);
    }
    fn moved(&self, port: u64, slot: u64) -> u32 {
        u32::from_le_bytes(self.memory(LIST + port * 0x400 + slot * 32 + 4, 4).try_into().unwrap())
    }
    /// What it said, and it is cleared.
    fn said(&mut self, port: u64) -> u32 {
        let is = self.port(port, 0x10);
        self.set_port(port, 0x10, is);
        self.set(8, 1 << port);
        is
    }
}

/// A command with an address of 48 bits.
fn wide(code: u8, at: u64, count: u16) -> [u8; 20] {
    let (a, n) = (at.to_le_bytes(), count.to_le_bytes());
    [0x27, 0x80, code, 0, a[0], a[1], a[2], 0x40, a[3], a[4], a[5], 0, n[0], n[1], 0, 0, 0, 0, 0, 0]
}
/// One of the queue.
fn queued(write: bool, tag: u8, at: u64, count: u16, safe: bool) -> [u8; 20] {
    let mut f = wide(0x60 | u8::from(write), at, 0);
    (f[3], f[11], f[12]) = (count as u8, (count >> 8) as u8, tag << 3);
    f[7] |= if safe { 0x80 } else { 0 };
    f
}

#[test]
fn what_it_is() {
    let mut b = bench();
    assert_eq!((b.get(0), b.get(4), b.get(0xc), b.get(0x10)), (0xc014_1f05, 0x8000_0002, 0x3f, 0x10000));
    assert_eq!((b.port(0, 0x24), b.port(2, 0x24), b.port(1, 0x24)), (0x101, 0xeb14_0101, u32::MAX));
    assert_eq!((b.port(0, 0x28), b.port(1, 0x28), b.port(1, 0x20)), (0x113, 0, 0x7f));
    assert_eq!((b.port(0, 0x20), b.port(2, 0x20)), (0x130, 0x170));
    assert_eq!(b.port(0, 0x18) & 0xc017, 0xc017);
    // By the pair of ports.
    b.config(regs::BARS + 16, 0xc000);
    b.door.write(Space::PORTS, 0xc010, &0x124u32.to_le_bytes());
    let mut v = [0; 4];
    b.door.read(Space::PORTS, 0xc014, &mut v);
    assert_eq!(u32::from_le_bytes(v), 0x101);
}

/// A drive that is far away takes its time to say what it has: until then it is there and busy, and what the guest gives it meanwhile waits.
#[test]
fn a_drive_that_answers_late() {
    let mut b = asleep(true);
    b.start(0);
    assert_eq!((b.port(0, 0x28), b.port(0, 0x20) & 0x80 != 0 || b.port(0, 0x24) == u32::MAX, b.said(0)), (0x113, true, 0));
    b.run(0, &wide(0x25, 3, 1), &[], &[(DATA, 512)]);
    assert_eq!((b.port(0, 0x38), b.said(0), b.drives.done().len()), (1, 0, 0));
    // The driver gives up and resets the port: it is as before.
    for control in [1, 0] {
        b.set_port(0, 0x2c, control);
    }
    b.run(0, &wide(0x25, 3, 1), &[], &[(DATA, 512)]);
    assert_eq!((b.port(0, 0x28), b.said(0) & 1), (0x113, 0));
    let what = b.drives.with(|d| {
        d.late = false;
        d.medium(0)
    });
    b.drives.say(0, what);
    assert_eq!((b.port(0, 0x24), b.port(0, 0x38), b.port(0, 0x20) & 0xff, b.said(0) & 1), (0x101, 0, 0x50, 1));
    assert_eq!(b.memory(DATA, 512), filled(4)[1536..]);
}

#[test]
fn a_disk_says_what_it_is() {
    let mut b = bench();
    b.run(0, &wide(0xec, 0, 0), &[], &[(DATA, 100), (DATA + 0x1000, 412)]);
    assert_eq!((b.port(0, 0x38), b.moved(0, 0), b.port(0, 0x20) & 0xff), (0, 512, 0x50));
    let mut id = b.memory(DATA, 100);
    id.extend(b.memory(DATA + 0x1000, 412));
    assert_eq!((&id[20..40], &id[200..208]), (&b"MQ0000 1            "[..], &2048u64.to_le_bytes()[..]));
    assert!(*b.pin.0.lock().unwrap());
    assert_eq!((b.get(8), b.said(0)), (1, 3));
    assert!(!*b.pin.0.lock().unwrap());
    assert_eq!(b.memory(RECEIVED + 0x20, 3), [0x5f, 0x40, 0x58]);
}

#[test]
fn it_reads_and_writes() {
    let mut b = bench();
    let disk = filled(2048);
    for code in [0x25, 0x24, 0x29] {
        b.run(0, &wide(code, 3, 5), &[], &[(DATA, 1000), (DATA + 2000, 4000)]);
        assert_eq!((b.port(0, 0x38), b.moved(0, 0)), (0, 2560));
        assert_eq!(b.memory(DATA, 1000), disk[1536..2536]);
        assert_eq!(b.memory(DATA + 2000, 1560), disk[2536..4096]);
        assert_eq!(b.said(0), if code == 0x25 { 1 } else { 3 });
    }
    b.drives.done();
    b.run(0, &wide(0x35, 100, 2), &[], &[(DATA, 1024)]);
    b.run(0, &wide(0x3d, 102, 2), &[], &[(DATA, 1024)]);
    b.drives.with(|d| assert_eq!(d.all[&0][51200..52224], d.all[&0][52224..53248]));
    let safe: Vec<bool> = b.drives.done().iter().map(|(_, r)| matches!(r, Request::Drain { safe: true, .. })).collect();
    assert_eq!(safe, [false, true]);
    b.run(0, &wide(0xea, 0, 0), &[], &[]);
    assert_eq!(b.drives.done(), [(0, Request::Flush)]);
    // Without a cache every write is safe before it ends.
    let mut off = wide(0xef, 0, 0);
    off[3] = 0x82;
    b.run(0, &off, &[], &[]);
    b.run(0, &wide(0x35, 100, 2), &[], &[(DATA, 1024)]);
    assert!(matches!(b.drives.done()[..], [(0, Request::Flush), (0, Request::Drain { safe: true, .. })]));
}

#[test]
fn what_is_given_back() {
    let mut b = bench();
    let entries: Vec<u8> = [(8u64, 8u64), (16, 8), (40, 1)].iter().flat_map(|(at, n)| (at | n << 48).to_le_bytes()).collect();
    b.machine.memory().write(DATA, &[0; 512]).unwrap();
    b.machine.memory().write(DATA, &entries).unwrap();
    let mut f = wide(6, 0, 1);
    f[3] = 1;
    b.run(0, &f, &[], &[(DATA, 512)]);
    assert_eq!(b.drives.done(), [(0, Request::GiveBack { at: 4096, len: 8192 }), (0, Request::GiveBack { at: 20480, len: 512 })]);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x20)), (0, 0x50));
    // One that is not in the drive: nothing of the list is done.
    b.machine.memory().write(DATA + 16, &(2048u64 | 1 << 48).to_le_bytes()).unwrap();
    b.run(0, &f, &[], &[(DATA, 512)]);
    assert_eq!((b.drives.done().len(), b.port(0, 0x20)), (0, 0x441));
}

#[test]
fn a_whole_queue_in_any_order() {
    let mut b = bench();
    b.drives.hold(true);
    for n in 0..32 {
        let f = queued(n % 2 == 1, n as u8, n * 8, 8, n == 5);
        b.write(0, n, &f, &[], &[(DATA + n * 4096, 4096)]);
    }
    b.set_port(0, 0x34, u32::MAX);
    b.set_port(0, 0x38, u32::MAX);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x34), b.said(0)), (0, u32::MAX, 0));
    let safe = b.drives.with(|d| d.held.iter().filter(|(_, r)| matches!(r, Request::Of { what, .. } if matches!(**what, Request::Drain { safe: true, .. }))).count());
    assert_eq!(safe, 1);
    let mut left = u32::MAX;
    let mut tags: Vec<u32> = (0..32).collect();
    while !tags.is_empty() {
        let n = tags.len() * 5 / 7;
        left &= !(1 << tags.remove(n));
        b.drives.let_go(n);
        assert_eq!((b.port(0, 0x34), b.said(0)), (left, 8));
    }
    let disk = filled(2048);
    assert_eq!(b.memory(DATA + 6 * 4096, 4096), disk[6 * 4096..7 * 4096]);
    assert_eq!(b.memory(RECEIVED + 0x58, 3), [0xa1, 0x40, 0x50]);
}

#[test]
fn an_error_of_the_drive_reaches_the_guest() {
    let mut b = bench();
    b.drives.with(|d| d.bad = Some((8 * 512, Answer::Failed)));
    b.run(0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
    assert_eq!((b.port(0, 0x20), b.port(0, 0x38)), (0x441, 1));
    assert_eq!(b.said(0), 1 << 30);
    // Nothing more is done until the port is stopped and started.
    b.write(0, 1, &wide(0x25, 9, 1), &[], &[(DATA, 512)]);
    b.set_port(0, 0x38, 2);
    assert_eq!(b.port(0, 0x38), 3);
    b.set_port(0, 0x18, 0x10);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x18) >> 15 & 1), (0, 0));
    b.set_port(0, 0x18, 0x11);
    b.set_port(0, 0x38, 2);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x20)), (0, 0x50));
    b.said(0);

    // In the queue: the others are waited for before it says that it has stopped, and the log says which one it was.
    b.drives.hold(true);
    for (n, at) in [(3, 100), (7, 8)] {
        b.write(0, n, &queued(false, n as u8, at, 1, false), &[], &[(DATA + n * 512, 512)]);
    }
    b.set_port(0, 0x34, 1 << 3 | 1 << 7);
    b.set_port(0, 0x38, 1 << 3 | 1 << 7);
    b.drives.let_go(1);
    assert_eq!((b.port(0, 0x20), b.port(0, 0x34), b.said(0)), (0x441, 1 << 3 | 1 << 7, 1 << 30));
    b.set_port(0, 0x18, 0x10);
    assert_eq!(b.port(0, 0x18) >> 15 & 1, 1);
    b.drives.let_go(0);
    assert_eq!((b.port(0, 0x18) >> 15 & 1, b.port(0, 0x34)), (0, 0));
    b.drives.hold(false);
    b.set_port(0, 0x18, 0x11);
    b.run(0, &wide(0x2f, 0x10, 1), &[], &[(DATA, 512)]);
    let log = b.memory(DATA, 512);
    assert_eq!((log[0], log[2], log[3], log[4], log[12]), (7, 0x41, 4, 8, 1));
    assert_eq!(log.iter().fold(0u8, |a, b| a.wrapping_add(*b)), 0);
}

#[test]
fn what_makes_no_sense_ends_in_an_error() {
    let mut b = bench();
    let clear = |b: &mut Bench| {
        b.set_port(0, 0x18, 0x10);
        b.set_port(0, 0x18, 0x11);
        b.said(0);
    };
    // Beyond the end; less room than what is asked for; memory that is not there.
    b.run(0, &wide(0x25, 2047, 2), &[], &[(DATA, 1024)]);
    assert_eq!((b.port(0, 0x20), b.said(0)), (0x441, 1 << 30));
    clear(&mut b);
    b.run(0, &wide(0x25, 0, 2), &[], &[(DATA, 1022)]);
    assert_eq!((b.port(0, 0x20), b.said(0) >> 24 & 1), (0x441, 1));
    clear(&mut b);
    b.run(0, &wide(0x25, 0, 2), &[], &[(DATA, 512), (0x3f_ff00, 512)]);
    assert_eq!((b.port(0, 0x38), b.said(0) >> 29 & 1), (1, 1));
    clear(&mut b);
    b.write(0, 4, &queued(true, 4, 1 << 40, 1, false), &[], &[(DATA, 512)]);
    b.set_port(0, 0x34, 16);
    b.set_port(0, 0x38, 16);
    assert_eq!(b.port(0, 0x20), 0x441);
    assert!(b.drives.done().is_empty());
    // One for nobody stays given.
    b.start(1);
    b.set_port(1, 0x38, 1);
    assert_eq!(b.port(1, 0x38), 1);
}

#[test]
fn a_reset_waits_for_what_is_under_way() {
    let mut b = bench();
    b.drives.hold(true);
    b.write(0, 2, &queued(true, 2, 8, 1, false), &[], &[(DATA, 512)]);
    b.set_port(0, 0x34, 4);
    b.set_port(0, 0x38, 4);
    b.set(4, 1);
    assert_eq!(b.get(4), 0x8000_0001);
    b.drives.let_go(0);
    assert_eq!((b.get(4), b.get(8), b.port(0, 0x34), b.port(0, 0x24)), (0x8000_0000, 0, 0, u32::MAX));
    b.set(4, 2);
    b.start(0);
    assert_eq!((b.port(0, 0x24), b.said(0)), (0x101, 1));

    // By the control of the link, and by two messages.
    for by_message in [false, true] {
        b.write(0, 0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
        b.set_port(0, 0x38, 1);
        assert_eq!(b.port(0, 0x20) & 0x80, 0x80);
        if by_message {
            // It is busy: the guest stops it first.
            b.set_port(0, 0x18, 0x10);
            b.drives.let_go(0);
            b.set_port(0, 0x18, 0x11);
            for on in [4, 0] {
                let mut f = [0; 20];
                (f[0], f[15]) = (0x27, on);
                b.run(0, &f, &[], &[]);
                assert_eq!(b.port(0, 0x38), 0);
            }
        } else {
            b.set_port(0, 0x18, 0x10);
            b.set_port(0, 0x2c, 1);
            b.set_port(0, 0x2c, 0);
            assert_eq!((b.port(0, 0x24), b.port(0, 0x20)), (u32::MAX, 0xff));
            b.drives.let_go(0);
            b.set_port(0, 0x18, 0x11);
        }
        assert_eq!((b.port(0, 0x24), b.port(0, 0x20)), (0x101, 0x130));
    }

    // The machine starts again: nobody wants it any more.
    b.run(0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
    assert_eq!(b.drives.with(|d| d.held.len()), 1);
    b.machine.reset_all(Reset::Machine);
    assert_eq!(b.drives.with(|d| d.held.len()), 0);
}

fn packet(dma: bool) -> [u8; 20] {
    let mut f = wide(0xa0, 0, 0);
    (f[3], f[6]) = (dma.into(), 8);
    f
}

#[test]
fn it_reads_a_disc() {
    let mut b = bench();
    let disc = filled(128);
    for dma in [false, true] {
        b.run(2, &packet(dma), &[0x28, 0, 0, 0, 0, 5, 0, 0, 3, 0], &[(DATA, 6144)]);
        assert_eq!((b.port(2, 0x20), b.port(2, 0x38), b.moved(2, 0)), (0x50, 0, 6144));
        assert_eq!(b.memory(DATA, 6144), disc[10240..16384]);
        assert_eq!(b.said(2), if dma { 1 } else { 3 });
    }
    // Whole sectors, in pieces that cut them.
    b.run(2, &packet(true), &[0xbe, 0, 0, 0, 0, 1, 0, 0, 31, 0xf8], &[(DATA, 3000), (DATA + 4000, 2352 * 31 - 3000)]);
    assert_eq!(b.port(2, 0x20), 0x50);
    let mut raw = b.memory(DATA, 3000);
    raw.extend(b.memory(DATA + 4000, 2352 * 31 - 3000));
    for (n, s) in raw.chunks(2352).enumerate() {
        assert_eq!((&s[12..16], &s[16..2064]), (&[0, 2, n as u8 + 1, 1][..], &disc[2048 * (n + 1)..2048 * (n + 2)]));
    }
    b.run(2, &packet(true), &[0x25], &[(DATA, 8)]);
    assert_eq!(b.memory(DATA, 8), [0, 0, 0, 31, 0, 0, 8, 0]);
    b.run(2, &packet(true), &[0x12, 0, 0, 0, 96], &[(DATA, 96)]);
    assert_eq!((b.moved(2, 0), &b.memory(DATA, 36)[8..28]), (36, &b"QEMU    QEMU DVD-ROM"[..]));
}

#[test]
fn the_disc_is_changed() {
    let mut b = bench();
    let sense = |b: &mut Bench| {
        b.set_port(2, 0x18, 0x10);
        b.set_port(2, 0x18, 0x11);
        b.run(2, &packet(true), &[3, 0, 0, 0, 18], &[(DATA, 18)]);
        let s = b.memory(DATA, 18);
        (s[2], s[12])
    };
    b.run(2, &packet(true), &[0; 12], &[]);
    assert_eq!(b.port(2, 0x20), 0x50);
    b.drives.change(2, Some(filled(8)));
    // First that there is none, and then that there is another one.
    for want in [(2, 0x3a), (6, 0x28), (0, 0x28)] {
        b.run(2, &packet(true), &[0; 12], &[]);
        assert_eq!(sense(&mut b), want);
    }
    b.run(2, &packet(true), &[0x4a, 1, 0, 0, 0x10, 0, 0, 0, 8], &[(DATA, 8)]);
    assert_eq!(b.memory(DATA, 8), [0, 4, 4, 0x10, 2, 2, 0, 0]);
    // The guest locks it, a person asks for it, and the guest opens it.
    b.drives.with(|d| d.told.clear());
    b.run(2, &packet(true), &[0x1e, 0, 0, 0, 1], &[]);
    b.drives.say(2, Answer::OpenPlease { force: false });
    b.run(2, &packet(true), &[0x4a, 1, 0, 0, 0x10, 0, 0, 0, 8], &[(DATA, 8)]);
    assert_eq!(b.memory(DATA, 8), [0, 4, 4, 0x10, 1, 2, 0, 0]);
    b.run(2, &packet(true), &[0x1e], &[]);
    b.run(2, &packet(true), &[0x1b, 0, 0, 0, 2], &[]);
    let told = b.drives.with(|d| std::mem::take(&mut d.told));
    let tray = |open, locked| Tell::Of { drive: 2, what: Box::new(Tell::Tray { open, locked }) };
    assert_eq!(told, [tray(false, true), tray(false, false), tray(true, false)]);
    b.drives.change(2, None);
    b.run(2, &packet(true), &[0; 12], &[]);
    assert_eq!(sense(&mut b), (2, 0x3a));
}

impl Bench {
    /// It goes on in another engine, as in a move, a suspension or a snapshot.
    fn moved_away(self) -> Bench {
        let states = self.machine.take();
        let (machine, slot, pin) = machine();
        machine.set_memory(self.machine.memory());
        self.drives.go_on(&machine, &slot);
        machine.put(&states).unwrap();
        Bench { door: machine.door(), machine, slot, pin, ..self }
    }
}

/// What the guest was told that is safe is there after a power cut, also if it told the drive before a move how it wants its writes.
#[test]
fn a_power_cut_after_a_move() {
    // Cache off, and writes that ask for nothing; cache on, and writes that ask for it, in the queue and out of it. With the cache on and nothing asked they may be lost: it shows that the drive loses them.
    for (off, code, safe) in [(true, 0x35, 100), (true, 0x61, 100), (false, 0x3d, 100), (false, 0xe1, 100), (false, 0x35, 0), (false, 0x61, 0)] {
        let mut b = bench();
        let mut f = wide(0xef, 0, 0);
        f[3] = if off { 0x82 } else { 2 };
        b.run(0, &f, &[], &[]);
        b.drives.with(|d| d.loses());
        let mut b = b.moved_away();
        for n in 0..100 {
            b.machine.memory().write(DATA, &[n as u8 + 1; 512]).unwrap();
            if code & 0x7f == 0x61 {
                b.write(0, 0, &queued(true, 0, n * 3, 1, code == 0xe1), &[], &[(DATA, 512)]);
                b.set_port(0, 0x34, 1);
                b.set_port(0, 0x38, 1);
            } else {
                b.run(0, &wide(code, n * 3, 1), &[], &[(DATA, 512)]);
            }
            assert_eq!((b.port(0, 0x34), b.port(0, 0x38), b.port(0, 0x20) & 1), (0, 0, 0));
        }
        let there = |b: &Bench| b.drives.with(|d| (0..100).filter(|n| d.all[&0][n * 1536..][..512] == [*n as u8 + 1; 512]).count());
        assert_eq!(there(&b), 100);
        b.drives.with(|d| d.power_cut());
        assert_eq!(there(&b), safe, "{off} {code:x}");
    }
}

#[test]
fn it_goes_on_in_another_engine() {
    let mut b = bench();
    b.drives.hold(true);
    b.write(0, 1, &queued(true, 1, 8, 1, true), &[], &[(DATA, 512)]);
    b.set_port(0, 0x34, 2);
    b.set_port(0, 0x38, 2);
    b.run(2, &packet(true), &[0x28, 0, 0, 0, 0, 5, 0, 0, 1, 0], &[(DATA + 4096, 2048)]);
    let asked = |b: &Bench| b.drives.with(|d| d.held.iter().map(|h| h.1.clone()).collect::<Vec<_>>());
    let before = asked(&b);
    let mut b = b.moved_away();
    assert_eq!(asked(&b), before);
    b.drives.let_go(0);
    b.drives.let_go(0);
    assert_eq!((b.port(0, 0x34), b.port(2, 0x38), b.said(0), b.said(2)), (0, 0, 8, 1));
    assert_eq!(b.memory(DATA + 4096, 2048), filled(128)[10240..12288]);
    assert_eq!(b.slot.spent().failures, 0);
}

/// Each address that the guest gives, in the registers of the controller, over its edge and in no memory at all. Rules 1 and 2 of docs/engine-specs/must-not.md.
#[test]
fn it_does_not_reach_registers() {
    // Its registers but those that a command changes by itself.
    let all = |b: &mut Bench| (0..0x1100).step_by(4).filter(|at| !matches!(at, 8 | 0x100..0x180)).map(|at| b.get(at)).collect::<Vec<_>>();
    for bad in [REGISTERS + 0x200, REGISTERS + 4, 0x40_0000 - 0x80, 0x40_0000, !0x3ff] {
        for (which, code) in [0, 1, 2, 3].into_iter().flat_map(|w| [0x25u8, 0x35, 0xec, 0x60, 0x06].map(|c| (w, c))) {
            let mut b = bench();
            // Where port 1 has its interrupts: a one in what is read would turn some on.
            let before = all(&mut b);
            let fis = if code == 0x60 { queued(false, 0, 8, 1, false) } else { wide(code, 8, 1) };
            b.write(0, 0, &fis, &[], &[(if which == 0 { bad } else { DATA }, 512)]);
            match which {
                1 => b.machine.memory().write(LIST + 8, &bad.to_le_bytes()).unwrap(),
                2 | 3 => {
                    b.set_port(0, 0x18, 0);
                    let at = if which == 2 { 0 } else { 8 };
                    b.set_port(0, at, bad as u32);
                    b.set_port(0, at + 4, (bad >> 32) as u32);
                    b.set_port(0, 0x18, 0x11);
                }
                _ => {}
            }
            if code == 0x60 {
                b.set_port(0, 0x34, 1);
            }
            b.set_port(0, 0x38, 1);
            assert!(all(&mut b) == before, "{which} at {bad:#x} with {code:#x}");
            // Whatever it was, the port is of use again.
            b.set_port(0, 0x18, 0);
            b.set_port(0, 4, 0);
            b.set_port(0, 0xc, 0);
            b.start(0);
            b.run(0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
            assert_eq!((b.port(0, 0x38), b.port(0, 0x20), b.slot.spent().failures), (0, 0x50, 0), "{which} at {bad:#x} with {code:#x}");
        }
    }
}

/// Every kind of request that has no answer yet, and every way of not wanting it any more. Its answer comes after, and does nothing. Rule 3.
#[test]
fn what_nobody_wants_any_more() {
    let kinds: [(u64, [u8; 20], &[u8]); 6] = [
        (0, wide(0x25, 8, 1), &[]),
        (0, wide(0x35, 8, 1), &[]),
        (0, wide(0xea, 0, 0), &[]),
        (0, { let mut f = wide(0x06, 0, 1); f[3] = 1; f }, &[]),
        (0, queued(true, 0, 8, 1, true), &[]),
        (2, packet(true), &[0x28, 0, 0, 0, 0, 5, 0, 0, 1, 0]),
    ];
    for (n, (port, fis, packet)) in kinds.iter().enumerate() {
        for way in 0..5 {
            let mut b = bench();
            b.drives.hold(true);
            b.machine.memory().write(DATA, &[1, 0, 0, 0, 0, 0, 1, 0]).unwrap();
            b.write(*port, 0, fis, packet, &[(DATA, 2048)]);
            if fis[2] == 0x61 {
                b.set_port(0, 0x34, 1);
            }
            b.set_port(*port, 0x38, 1);
            let (back, token) = b.drives.with(|d| (d.back(), d.held.first().unwrap_or_else(|| panic!("kind {n} asks for nothing")).0));
            let memory = b.memory(0, 0x40_0000);
            match way {
                0 => b.machine.reset_all(Reset::Machine),
                1 => b.machine.reset(&b.slot, Reset::Bus),
                2 => b.machine.remove(&b.slot),
                // By the guest: the port stops, or all of it is reset. Those wait for it.
                3 => b.set_port(*port, 0x18, 0),
                _ => b.set(4, 1),
            }
            let forgotten = way < 3;
            assert_eq!(b.drives.with(|d| d.held.is_empty()), forgotten, "kind {n}, way {way}");
            back.answer(token, Answer::Done);
            assert!(b.memory(0, 0x40_0000) == memory, "kind {n}, way {way}: its answer wrote in the memory");
            if way == 2 {
                continue;
            }
            assert_eq!((b.slot.under_way().iter().filter(|t| **t == token).count(), b.slot.spent().failures), (0, 0));
            b.drives.with(|d| d.held.clear());
            b.drives.hold(false);
            b.config(regs::BARS + 20, REGISTERS as u32);
            b.config(regs::COMMAND, 7);
            b.set(4, 2);
            b.start(0);
            b.said(0);
            b.run(0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
            assert_eq!((b.port(0, 0x38), b.port(0, 0x20), b.said(0)), (0, 0x50, 1), "kind {n}, way {way}");
        }
    }
}

/// Room for nothing, for one byte pair, and for less than what each command gives. Rules 7, 8 and 12.
#[test]
fn any_room_for_an_answer() {
    let mut b = bench();
    let packets = [0x03u8, 0x12, 0x25, 0x28, 0x43, 0x46, 0x4a, 0x51, 0x5a, 0xad, 0xbd, 0xbe];
    let mut all: Vec<(u64, [u8; 20], [u8; 12])> = [0x20u8, 0x24, 0x25, 0x2f, 0xa1, 0xb0, 0xc4, 0xc8, 0xec, 0x30, 0x35, 0x06].map(|c| (0, wide(c, 0, 1), [0; 12])).to_vec();
    for p in packets {
        for asks in [0, 1, 0xffff] {
            let mut cdb = [0; 12];
            cdb[0] = p;
            cdb[7..9].copy_from_slice(&u16::to_be_bytes(asks));
            (cdb[4], cdb[9]) = (asks as u8, if p == 0xbe { 0xf8 } else { asks as u8 });
            all.push((2, packet(asks & 1 == 0), cdb));
        }
    }
    for (port, fis, cdb) in all {
        for room in [0u32, 2, 4, 6, 8, 16, 18, 510, 512, 514, 2046, 2352, 1 << 22] {
            let pieces = [(DATA, room.max(1))];
            b.machine.memory().write(DATA, &[0xff; 4096]).unwrap();
            b.write(port, 0, &fis, &cdb, if room == 0 { &[] } else { &pieces });
            b.set_port(port, 0x38, 1);
            let what = format!("{:#x} {:#x} with room for {room}", fis[2], cdb[0]);
            assert_eq!(b.slot.spent().failures, 0, "{what}");
            assert!(b.moved(port, 0) <= room, "{what}");
            // One byte beyond what was given is as it was.
            if (2..4096).contains(&room) {
                assert!(b.memory(DATA + u64::from(room), 4096 - room as usize).iter().all(|n| *n == 0xff), "{what}");
            }
            b.start(port);
            b.set_port(port, 0x18, 0);
            b.start(port);
            b.said(port);
        }
    }
    b.run(0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x20)), (0, 0x50));
}

/// The guest changes the list of pieces, the message and the head while the drive works: what counts is what they were. Rule 9.
#[test]
fn what_the_guest_wrote_is_read_once() {
    let mut b = bench();
    b.drives.hold(true);
    b.run(0, &wide(0x25, 8, 2), &[], &[(DATA, 512), (DATA + 8192, 512)]);
    let table = TABLES;
    b.machine.memory().write(table, &wide(0x35, 0, 200)).unwrap();
    b.machine.memory().write(table + 0x80, &[0xff; 32]).unwrap();
    b.machine.memory().write(LIST, &[0xff; 32]).unwrap();
    // Also by one that comes in the middle to another engine.
    let states = b.machine.take();
    b.machine.put(&states).unwrap();
    b.drives.let_go(0);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x20), b.moved(0, 0)), (0, 0x50, 1024));
    let mut got = b.memory(DATA, 512);
    got.extend(b.memory(DATA + 8192, 512));
    assert!(got == filled(10)[8 * 512..]);
}

/// All the places given at once, and again without rest, with a drive that does not answer. Rule 13.
#[test]
fn no_row_without_an_end() {
    let mut b = bench();
    b.drives.hold(true);
    for n in 0..32 {
        b.write(0, n, &queued(false, n as u8, n, 1, false), &[], &[(DATA + n * 512, 512)]);
    }
    let mut most = 0;
    for turn in 0..2000 {
        b.set_port(0, 0x34, u32::MAX);
        b.set_port(0, 0x38, u32::MAX);
        if turn % 3 == 0 {
            b.set_port(0, 0x18, 0);
            b.set_port(0, 0x18, 0x11);
        }
        if turn % 7 == 0 {
            b.set_port(0, 0x2c, 1);
            b.set_port(0, 0x2c, 0);
        }
        most = most.max(b.slot.under_way().len());
    }
    // The 32 of the queue, and what each of the 6 ports looks for.
    assert!((32..=38).contains(&most), "{most} under way at once");
    b.drives.hold(false);
    while b.drives.with(|d| !d.held.is_empty()) {
        b.drives.let_go(0);
    }
    b.set_port(0, 0x18, 0);
    b.start(0);
    b.run(0, &wide(0x25, 8, 1), &[], &[(DATA, 512)]);
    assert_eq!((b.port(0, 0x38), b.port(0, 0x20)), (0, 0x50));
}
