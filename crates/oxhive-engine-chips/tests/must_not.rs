// Own
//! What docs/engine-specs/must-not.md asks of the chips. Each test has the number of its rule.
use oxhive_engine_base::*;
use oxhive_engine_chips::{KINDS, floppy, hpet, lapic};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

state! { struct Nothing: "witness", version 1 { none: u8 } }
/// A register that counts who reaches it.
struct Witness(Arc<AtomicU64>, Nothing);
impl Device for Witness {
    const NAME: &'static str = "witness";
    type Setup = Arc<AtomicU64>;
    type State = Nothing;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(count: Self::Setup) -> Result<Self, Refused> {
        Ok(Witness(count, Nothing { none: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("registers", 0x1_0000)], ..Shape::default() }
    }
    fn state(&mut self) -> &mut Nothing {
        &mut self.1
    }
    fn resume(&mut self, _: &mut Cx<'_>) {}
    fn reset(&mut self, _: Reset, _: &mut Cx<'_>) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx<'_>) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed);
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

const DISK: u64 = 1440 * 1024;

/// What was asked and is not answered yet.
type Asked = Arc<Mutex<Vec<(Token, Request)>>>;
struct Late(Asked);
impl Outside for Late {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().retain(|(t, _)| *t != token);
    }
}
fn late(machine: &Arc<Machine>, slot: &Arc<Slot>) -> (Asked, Back) {
    let (asked, mut back) = (Asked::default(), None);
    machine.set_outside(slot, |b| {
        back = Some(b);
        Box::new(Late(asked.clone()))
    });
    (asked, back.unwrap())
}

struct Pc {
    machine: Arc<Machine>,
    door: Door,
    asked: Asked,
    back: Back,
    touched: Arc<AtomicU64>,
}

const WITNESS: u64 = 0xa_0000;
const IOAPIC: u64 = 0xfec0_0000;
const HPET: u64 = 0xfed0_0000;
const SPECIAL: Space = Space(100);

/// Memory up to the witness, and registers from there on.
fn pc() -> Pc {
    let memory = Memory::new(vec![Part { start: 0, len: WITNESS, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let add = |name: &str, made: Made, places: &[(u16, Space, u64)]| {
        let slot = machine.add(name, made).unwrap();
        for (area, space, at) in places {
            machine.place(&slot, *area, Some((*space, *at)));
        }
        slot
    };
    let of = |name: &str| KINDS.iter().find(|k| k.name == name).unwrap().make(&Options::default()).unwrap();
    let touched = Arc::new(AtomicU64::new(0));
    add("witness", Made::of::<Witness>(touched.clone()).unwrap(), &[(0, Space::MEMORY, WITNESS)]);
    add("ioapic", of("ioapic"), &[(0, Space::MEMORY, IOAPIC)]);
    add("hpet", Made::of::<hpet::Hpet>(hpet::Setup { messages: true, ..hpet::Setup::default() }).unwrap(), &[(0, Space::MEMORY, HPET)]);
    let apic = add("apic", of("apic"), &[(1, SPECIAL, 0)]);
    machine.signals_to(&apic, lapic::MESSAGES);
    let dma = add("dma", of("i8257"), &[(0, Space::PORTS, 0), (1, Space::PORTS, 8), (2, Space::PORTS, 0x81), (4, Space::PORTS, 0x481)]);
    let floppy = add("floppy", Made::of::<floppy::Floppy>(floppy::Setup::default()).unwrap(), &[(0, Space::PORTS, 0x3f1), (1, Space::PORTS, 0x3f7)]);
    machine.join(&floppy, 1, &dma, 2);
    machine.join(&dma, 2, &floppy, 0);
    let (asked, back) = late(&machine, &floppy);
    machine.reset_all(Reset::On);
    let mut pc = Pc { door: machine.door(), machine, asked, back, touched };
    pc.answer();
    pc
}

impl Pc {
    fn out(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    fn set(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    /// The disk answers now to all that it was asked. The change of the disk it does not answer again.
    fn answer(&mut self) {
        loop {
            let next = {
                let mut asked = self.asked.lock().unwrap();
                let n = asked.iter().position(|(_, r)| !matches!(r, Request::Of { what, .. } if matches!(**what, Request::Medium { seen: 1 })));
                n.map(|n| asked.remove(n))
            };
            let Some((token, Request::Of { what, .. })) = next else { return };
            let answer = match *what {
                Request::Medium { .. } => Answer::Medium { change: 1, bytes: Some(DISK), read_only: false },
                Request::Read { len, .. } => Answer::Bytes(vec![0x5a; len as usize].into()),
                _ => Answer::Done,
            };
            self.back.answer(token, answer);
        }
    }
    fn states(&self) -> Vec<Vec<u8>> {
        ["ioapic", "hpet", "apic", "witness"].iter().map(|n| self.machine.take_one(&self.machine.slot(n).unwrap())).collect()
    }
    /// One sector by DMA, to or from that address.
    fn sector(&mut self, command: u8, mode: u8, at: u64) -> Vec<u8> {
        self.begin(command, mode, at);
        self.answer();
        let mut all = Vec::new();
        while self.get(0x3f4) & 0x50 == 0x50 {
            all.push(self.get(0x3f5));
        }
        all
    }
    /// The same, until the disk has to answer.
    fn begin(&mut self, command: u8, mode: u8, at: u64) {
        let a = (at as u32).to_le_bytes();
        for (port, value) in [(0xa, 6), (0xc, 0), (0xb, mode), (4, a[0]), (4, a[1]), (0x81, a[2]), (0x481, a[3]), (5, 0xff), (5, 1), (0xa, 2)] {
            self.out(port, value);
        }
        for b in [command, 0, 0, 0, 1, 2, 18, 0x1b, 0xff] {
            self.out(0x3f5, b);
        }
    }
}

/// Rule 3: a sector is under way, and the floppy is not there or not as it was when the disk answers.
#[test]
fn rule_3_what_was_under_way_comes_back_to_nobody() {
    type Way = fn(&mut Pc, &Arc<Slot>, &[u8]);
    let ways: [(&str, Way); 5] = [
        ("by its register", |p, _, _| p.out(0x3f2, 0)),
        ("by the other one", |p, _, _| p.out(0x3f4, 0x80)),
        ("with the machine", |p, _, _| p.machine.reset_all(Reset::Machine)),
        ("taken out", |p, floppy, _| p.machine.remove(floppy)),
        ("with another state", |p, floppy, before| p.machine.put_one(floppy, before).unwrap()),
    ];
    let transfers = |p: &Pc| -> Vec<Token> { p.asked.lock().unwrap().iter().filter(|(_, r)| matches!(r, Request::Of { what, .. } if !matches!(**what, Request::Medium { .. }))).map(|(t, _)| *t).collect() };
    // It reads and it writes.
    for (command, mode) in [(0x46, 0x46), (0x45, 0x4a)] {
        for (name, way) in ways {
            let mut p = pc();
            let floppy = p.machine.slot("floppy").unwrap();
            let before = p.machine.take_one(&floppy);
            p.begin(command, mode, 0x2000);
            let under_way = transfers(&p);
            assert_eq!(under_way.len(), 1, "the trial itself: the disk is asked, {command:x}");
            way(&mut p, &floppy, &before);
            assert!(!transfers(&p).contains(&under_way[0]), "{name}: the disk was not told to forget it, {command:x}");
            let state = p.machine.take_one(&floppy);
            p.back.answer(under_way[0], Answer::Bytes(vec![0x5a; 512].into()));
            p.back.answer(under_way[0], Answer::Done);
            assert!(state == p.machine.take_one(&floppy), "{name}: it took the answer, {command:x}");
            let mut b = [0; 512];
            p.machine.memory().read(0x2000, &mut b).unwrap();
            assert_eq!((b, floppy.spent().failures), ([0; 512], 0), "{name}: {command:x}");
        }
    }
}

/// Rules 1 and 2: the count of the 8237 comes to the floppy as a message and the sector as an answer, and then it copies.
#[test]
fn rule_1_and_2_the_dma_reaches_no_register() {
    let mut p = pc();
    p.sector(0x46, 0x46, 0x2000);
    let mut b = [0; 512];
    p.machine.memory().read(0x2000, &mut b).unwrap();
    assert_eq!(b, [0x5a; 512], "the trial itself: it does copy to the memory");
    let before = p.states();
    // The last ones begin in the memory and go on to the registers.
    for at in [WITNESS, WITNESS + 0xfe00, IOAPIC, IOAPIC + 0x10, HPET, HPET + 0x100, 0xfee0_0000, 0xffff_ff00, WITNESS - 1, WITNESS - 0x100] {
        for (command, mode) in [(0x46, 0x46), (0x45, 0x4a), (0x46, 0x66), (0x45, 0x6a), (0x51, 0x4a)] {
            assert_eq!(p.sector(command, mode, at).len(), 7, "{command:x} at {at:x} did not end");
        }
    }
    assert_eq!(p.touched.load(Ordering::Relaxed), 0);
    assert!(before == p.states(), "a register changed");
}

/// Rules 1 and 2: the message of a timer, that goes from `due` and from `write`.
#[test]
fn rule_1_and_2_the_message_of_a_timer_reaches_no_register() {
    let mut p = pc();
    p.set(HPET + 0x10, 1);
    let registers = |p: &mut Pc| {
        [HPET, HPET + 0x10, HPET + 0x20, HPET + 0x120, HPET + 0x128, HPET + 0x130].map(|at| {
            let mut b = [0; 8];
            p.door.read(Space::MEMORY, at, &mut b);
            b
        })
    };
    let (own, others) = (registers(&mut p), p.states());
    let mut time = 0;
    let mut send = |p: &mut Pc, at: u64| {
        time += 1000;
        p.set(HPET + 0x110, at << 32 | 0x1234_5678);
        p.set(HPET + 0x108, time);
        p.set(HPET + 0x100, 1 << 14 | 4);
        p.machine.step(Ns(time * 10)).unwrap();
        // Its time has passed: once more, from the write.
        p.set(HPET + 0x100, 1 << 14 | 4);
        p.set(HPET + 0x100, 0);
    };
    send(&mut p, 0x3000);
    let mut b = [0; 4];
    p.machine.memory().read(0x3000, &mut b).unwrap();
    assert_eq!(u32::from_le_bytes(b), 0x1234_5678, "the trial itself: it does write in the memory");
    for at in [WITNESS, WITNESS - 2, IOAPIC, IOAPIC + 0x10, HPET + 0x10, HPET + 0x100, HPET + 0x120, 0xffff_fffe] {
        send(&mut p, at);
    }
    assert_eq!(p.touched.load(Ordering::Relaxed), 0);
    assert_eq!(own, registers(&mut p));
    let now = p.states();
    assert!(others[0] == now[0] && others[2] == now[2], "a register changed");
}

/// Rule 25: the page of a local APIC is the only window of the chips that a guest is told that it can move, and it does not move.
#[test]
fn rule_25_the_local_apic_covers_nothing() {
    let mut p = pc();
    p.machine.memory().write(0x3_0000, &[0x77; 4096]).unwrap();
    for page in [0x3_0000, WITNESS, WITNESS + 0xf000, 0xfee0_0000] {
        p.door.write(SPECIAL, lapic::BASE, &(page | 0x900u64).to_le_bytes());
        let mut b = [0; 4];
        p.door.read(Space::MEMORY, 0x3_0020, &mut b);
        assert_eq!(b, [0x77; 4]);
        p.door.write(Space::MEMORY, 0x3_0020, &b);
        let before = p.touched.load(Ordering::Relaxed);
        p.door.read(Space::MEMORY, page.clamp(WITNESS, WITNESS + 0xf000) + 0x20, &mut b);
        assert_eq!(p.touched.load(Ordering::Relaxed), before + 1);
    }
}

/// Each chip alone, with each of its areas in a space of its own.
fn alone(kind: &Kind) -> (Arc<Machine>, Arc<Slot>) {
    let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add(kind.name, kind.make(&Options::default()).unwrap()).unwrap();
    for n in 0..slot.shape().areas.len() as u16 {
        machine.place(&slot, n, Some((Space(100 + n), 0)));
    }
    (machine, slot)
}
/// The same number in all of its places, by each size, and what comes of it for a while.
fn everywhere(machine: &Arc<Machine>, slot: &Arc<Slot>, door: &mut Door, value: u64) {
    for (n, area) in slot.shape().areas.iter().enumerate() {
        let space = Space(100 + n as u16);
        for len in [1, 2, 4, 8] {
            for at in (0..area.size).step_by(len) {
                door.write(space, at, &value.to_le_bytes()[..len]);
                door.read(space, at, &mut [0; 8][..len]);
            }
        }
    }
    for lines in &slot.shape().lines_in {
        for line in lines.first..lines.first + lines.count {
            machine.set_line(slot, line, value & 1 == 1);
            machine.message(slot, line, value, value.rotate_left(32));
        }
    }
    for _ in 0..3 {
        if let Some(at) = machine.next_due() {
            machine.step(at.min(Ns(machine.clock.now().0 + (1 << 40)))).unwrap();
        }
    }
}

/// Rules 7 and 8: the least, the greatest, and those where a number changes its sign or its size.
#[test]
fn rule_7_and_8_each_place_with_each_extreme() {
    for kind in KINDS {
        let (machine, slot) = alone(kind);
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        for value in [0, 1, u64::MAX, 0x7f7f_7f7f_7f7f_7f7f, 0x8080_8080_8080_8080, 0x7fff_ffff_7fff_ffff, 0x8000_0000_8000_0000, 0x0102_0304_0506_0708, u64::MAX - 1, 0x5555_5555_5555_5555] {
            everywhere(&machine, &slot, &mut door, value);
            assert_eq!(slot.spent().failures, 0, "{} with {value:x}", kind.name);
        }
    }
}

/// Rules 7 and 8: each command of the floppy with each extreme in its bytes, by DMA and by the port.
#[test]
fn rule_7_and_8_each_command_of_the_floppy() {
    let mut p = pc();
    let floppy = p.machine.slot("floppy").unwrap();
    for by_port in [0, 1] {
        for command in 0..=0xff {
            for byte in [0, 1, 2, 0x12, 0x7f, 0x80, 0xff] {
                p.out(0x3f2, 0);
                p.out(0x3f2, 0xc);
                for b in [3, 0, by_port, command] {
                    p.out(0x3f5, b);
                }
                for _ in 0..20 {
                    p.out(0x3f5, byte);
                }
                p.answer();
                for _ in 0..1100 {
                    p.get(0x3f5);
                }
                p.answer();
            }
            // One that begins after the last one, by each last one.
            for last in [0, 1, 0xff] {
                p.out(0x3f2, 0);
                p.out(0x3f2, 0xc);
                for b in [3, 0, by_port, command, 0, 0, 0, 3, 2, last, 0x1b, 0xff] {
                    p.out(0x3f5, b);
                }
                p.answer();
                for _ in 0..1100 {
                    p.get(0x3f5);
                }
                p.answer();
            }
            assert_eq!(floppy.spent().failures, 0, "{command:x}");
        }
    }
}

/// Rule 13: with somebody outside that never answers, a guest that asks without rest makes nothing grow.
#[test]
fn rule_13_what_waits_has_an_end() {
    for kind in KINDS {
        let (machine, slot) = alone(kind);
        let (asked, back) = late(&machine, &slot);
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        let mut most = (0, 0);
        for round in 0..120u64 {
            everywhere(&machine, &slot, &mut door, round.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let now = (asked.lock().unwrap().len(), machine.take_one(&slot).len());
            assert!(now.0 <= 8, "{}: {} requests wait", kind.name, now.0);
            if round < 60 {
                most = (most.0.max(now.0), most.1.max(now.1));
            } else {
                assert!(now.1 <= most.1 + 64, "{}: its state grows from {} to {}", kind.name, most.1, now.1);
            }
        }
        // And it goes on when they answer, each request once.
        for _ in 0..100 {
            let Some((token, _)) = asked.lock().unwrap().pop() else { break };
            back.answer(token, Answer::Done);
        }
        assert_eq!(slot.spent().failures, 0, "{}", kind.name);
    }
}

/// Rule 22: a state that somebody changed is refused, or the machine works with it and does not end. The laws of each chip do it too, with fewer places.
#[test]
fn rule_22_a_state_that_was_changed() {
    for kind in KINDS {
        let (machine, slot) = alone(kind);
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        everywhere(&machine, &slot, &mut door, 0x0102_0304_0506_0708);
        let good = machine.take_one(&slot);
        for at in 0..good.len() {
            for value in [0, 0xff, good[at] ^ 0x80, good[at].wrapping_add(1)] {
                let mut bad = good.clone();
                bad[at] = value;
                let (machine, slot) = alone(kind);
                if machine.put_one(&slot, &bad).is_err() {
                    continue;
                }
                let mut door = machine.door();
                for (n, area) in slot.shape().areas.iter().enumerate() {
                    for at in 0..area.size.min(0x40) {
                        door.read(Space(100 + n as u16), at, &mut [0]);
                        door.write(Space(100 + n as u16), at, &[value]);
                    }
                }
                assert_eq!(slot.spent().failures, 0, "{}: byte {at} as {value:x}", kind.name);
            }
        }
    }
}
