// Own
use super::*;
use std::sync::Arc;

fn of(processors: u32) -> Setup {
    Setup { ids: (0..processors).collect(), ..Setup::default() }
}

#[test]
fn they_keep_the_laws() {
    trial::laws::<Apics>(&Setup::default());
    trial::laws::<Apics>(&Setup { ids: vec![0, 1, 5, 300], wide: true, ..Setup::default() });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Apics>(&Setup::default(), &[include_str!("states/1.hex")]);
}

const PAGES: Space = Space(100);
const SPECIALS: Space = Space(101);
const TAKES: Space = Space(102);

struct Chips {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}

/// All of them open.
fn chips(setup: Setup) -> Chips {
    let processors = setup.ids.len();
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("apic", Made::of::<Apics>(setup).unwrap()).unwrap();
    for (area, space) in [(0, PAGES), (SPECIAL, SPECIALS), (ACKNOWLEDGE, TAKES)] {
        machine.place(&slot, area, Some((space, 0)));
    }
    machine.reset(&slot, Reset::On);
    let mut c = Chips { door: machine.door(), machine, slot };
    for n in 0..processors {
        c.set(n, reg::SPURIOUS, 0x1ff);
    }
    c
}

impl Chips {
    fn set(&mut self, n: usize, register: u8, value: u32) {
        self.door.write(PAGES, n as u64 * EACH + u64::from(register) * 16, &value.to_le_bytes());
    }
    fn get(&mut self, n: usize, register: u8) -> u32 {
        let mut b = [0; 4];
        self.door.read(PAGES, n as u64 * EACH + u64::from(register) * 16, &mut b);
        u32::from_le_bytes(b)
    }
    fn msr(&mut self, n: usize, at: u64) -> Option<u64> {
        let mut b = [0; 8];
        self.door.read(SPECIALS, n as u64 * EACH + at, &mut b);
        (!self.fault(n)).then_some(u64::from_le_bytes(b))
    }
    fn set_msr(&mut self, n: usize, at: u64, value: u64) -> bool {
        self.door.write(SPECIALS, n as u64 * EACH + at, &value.to_le_bytes());
        !self.fault(n)
    }
    fn fault(&mut self, n: usize) -> bool {
        let mut b = [0; 8];
        self.door.read(SPECIALS, n as u64 * EACH + FAULT, &mut b);
        b[0] != 0
    }
    fn take(&mut self, n: usize) -> Option<u8> {
        (self.slot.holds().0.get(n) == Some(&true)).then(|| {
            let mut b = [0];
            self.door.read(TAKES, n as u64, &mut b);
            b[0]
        })
    }
    fn all(&mut self) -> Vec<Option<u8>> {
        let n = self.slot.shape().lines_out[0].count;
        (0..n.into()).map(|n| self.take(n)).collect()
    }
    fn message(&self, at: u64, data: u64) {
        self.machine.message(&self.slot, MESSAGES, at, data);
    }
    fn to(&self, at: u64) {
        self.machine.step(Ns(at)).unwrap();
    }
}

#[test]
fn its_registers() {
    let mut c = chips(of(2));
    assert_eq!([reg::ID, reg::VERSION, reg::TASK, reg::LOGICAL, reg::CLUSTER, reg::SPURIOUS, reg::LOCAL, reg::ERRORS].map(|r| c.get(1, r)), [1 << 24, 0x5_0014, 0, 0, u32::MAX, 0x1ff, 0x1_0000, 0]);
    // One that there is not is an error, told after the guest writes there.
    assert_eq!((c.get(0, 0x3a), c.get(0, reg::ERRORS)), (0, 0));
    c.set(0, reg::ERRORS, 0);
    assert_eq!(c.get(0, reg::ERRORS), 0x80);
    c.set(0, reg::ERRORS, 0);
    assert_eq!(c.get(0, reg::ERRORS), 0);
    // Not whole.
    c.door.write(PAGES, 0x80, &[0x50]);
    assert_eq!(c.get(0, reg::TASK), 0);
    // Turned off by software, the local ones are masked.
    c.set(0, reg::LOCAL + 3, 0x700);
    c.set(0, reg::SPURIOUS, 0xff);
    assert_eq!(c.get(0, reg::LOCAL + 3), 0x1_0700);
}

#[test]
fn by_its_priority() {
    let mut c = chips(of(1));
    for v in [0x31, 0x52, 0x38] {
        c.message(0xfee0_0000, v);
    }
    assert_eq!((c.take(0), c.take(0), c.get(0, reg::PRIORITY)), (Some(0x52), None, 0x50));
    assert_eq!((c.get(0, 0x21), c.get(0, 0x12)), (1 << 0x11 | 1 << 0x18, 1 << 0x12));
    c.set(0, reg::END, 0);
    assert_eq!(c.take(0), Some(0x38));
    c.set(0, reg::END, 0);
    c.set(0, reg::TASK, 0x30);
    assert_eq!(c.take(0), None);
    // The processor was already on its way.
    let mut b = [0];
    c.door.read(TAKES, 0, &mut b);
    assert_eq!(b, [0xff]);
    assert!(c.set_msr(0, TASK, 2));
    assert_eq!((c.get(0, reg::TASK), c.take(0)), (0x20, Some(0x31)));
    // One of the first sixteen is an error.
    c.message(0xfee0_0000, 9);
    c.set(0, reg::ERRORS, 0);
    assert_eq!((c.take(0), c.get(0, reg::ERRORS)), (None, error::RECEIVED_BAD));
}

#[test]
fn whose_it_is() {
    let mut c = chips(of(4));
    let (y, n) = (Some(0x40), None);
    c.message(0xfee0_2000, 0x40);
    assert_eq!(c.all(), [n, n, y, n]);
    c.message(0xfeef_f000, 0x40);
    assert_eq!(c.all(), [y, y, n, y], "the third one has not ended the other");
    for p in 0..4 {
        c.set(p, reg::END, 0);
        c.set(p, reg::END, 0);
        c.set(p, reg::LOGICAL, 1 << (24 + p));
    }
    c.all();
    c.set(2, reg::END, 0);
    c.message(0xfee0_6004, 0x40);
    assert_eq!(c.all(), [n, y, y, n]);
    for p in [1, 2] {
        c.set(p, reg::END, 0);
    }
    c.message(0xfee0_c004, 0x140);
    assert_eq!(c.all(), [n, n, y, n], "only the first of them");
    c.set(2, reg::END, 0);
    // By clusters.
    for p in 0..4 {
        c.set(p, reg::CLUSTER, 0);
        c.set(p, reg::LOGICAL, (p as u32 / 2) << 28 | 1 << (24 + p % 2));
    }
    c.message(0xfee1_3004, 0x40);
    assert_eq!(c.all(), [n, n, y, y]);
    for p in [2, 3] {
        c.set(p, reg::END, 0);
    }
    c.message(0xfeef_1004, 0x40);
    assert_eq!(c.all(), [y, n, y, n]);
    for p in [0, 2] {
        c.set(p, reg::END, 0);
    }
    // Between processors: to one, to itself, to all, to the others.
    c.set(1, reg::COMMAND_HIGH, 3 << 24);
    for (command, who) in [(0x4040, [n, n, n, y]), (0x4_4040, [n, y, n, n]), (0x8_4040, [y; 4]), (0xc_4040, [y, n, y, y])] {
        c.set(1, reg::COMMAND, command);
        assert_eq!(c.all(), who, "{command:x}");
        for p in 0..4 {
            c.set(p, reg::END, 0);
        }
    }
}

#[test]
fn x2apic() {
    let mut c = chips(Setup { ids: vec![0, 1, 300], ..Setup::default() });
    let on = base::PLACE | base::ON | base::X2;
    assert_eq!(c.msr(0, u64::from(reg::ID) * 8), None);
    assert_eq!(c.msr(0, BASE), Some(base::PLACE | base::ON | base::FIRST));
    assert!(!c.set_msr(1, BASE, base::PLACE | base::X2));
    for n in 0..3 {
        assert!(c.set_msr(n, BASE, on));
    }
    assert!(!c.set_msr(2, BASE, base::PLACE | base::ON), "not back without turning it off");
    assert_eq!((c.msr(0, BASE), c.get(2, reg::ID)), (Some(on | base::FIRST), u32::MAX));
    let mut msr = |r: u8| c.msr(2, u64::from(r) * 8);
    assert_eq!((msr(reg::ID), msr(reg::LOGICAL), msr(reg::CLUSTER), msr(reg::END), msr(0x3a)), (Some(300), Some(18 << 16 | 1 << 12), None, None, None));
    assert!(!c.set_msr(2, u64::from(reg::ID) * 8, 1) && !c.set_msr(2, u64::from(reg::END) * 8, 1) && !c.set_msr(2, u64::from(reg::TASK) * 8, 1 << 32));
    assert!(c.set_msr(0, u64::from(reg::COMMAND) * 8, 300 << 32 | 0x4055));
    assert!(c.set_msr(1, u64::from(reg::SELF) * 8, 0x56));
    assert_eq!(c.all(), [None, Some(0x56), Some(0x55)]);
    // Off, and then as at the beginning.
    assert!(c.set_msr(2, BASE, base::PLACE));
    assert!(!c.set_msr(2, BASE, on));
    assert!(c.set_msr(2, BASE, base::PLACE | base::ON));
    assert_eq!(c.get(2, reg::SPURIOUS), 0xff);
    assert_eq!(KIND.make(&Options(vec![("processors".into(), "256".into()), ("x2apic".into(), "off".into())])).err().unwrap().0, "APIC ID 255 requires x2APIC feature in CPU");
}

#[test]
fn its_timer() {
    let mut c = chips(of(1));
    c.set(0, reg::DIVIDER, 0b1011);
    c.set(0, reg::LOCAL, 0x60);
    c.set(0, reg::INITIAL, 50_000);
    c.to(20_000);
    assert_eq!((c.get(0, reg::CURRENT), c.machine.next_due()), (30_000, Some(Ns(50_000))));
    c.to(60_000);
    assert_eq!((c.take(0), c.get(0, reg::CURRENT), c.machine.next_due()), (Some(0x60), 0, None));
    c.set(0, reg::END, 0);
    // A tenth of a second of periods, each one taken a while later.
    c.set(0, reg::LOCAL, 0x2_0060);
    c.set(0, reg::INITIAL, 30_011);
    let mut seen = 0;
    while let Some(at) = c.machine.next_due().filter(|at| at.0 <= 60_000 + 100_000_000) {
        c.to(at.0 + 777);
        assert_eq!(c.machine.next_due(), None, "until it is taken, another one changes nothing");
        assert_eq!(c.take(0), Some(0x60));
        c.set(0, reg::END, 0);
        seen += 1;
    }
    assert_eq!(seen, 100_000_000 / 30_011);
    // Masked, it counts and wakes nobody.
    c.set(0, reg::LOCAL, 0x3_0060);
    assert_eq!(c.machine.next_due(), None);
    let one = c.get(0, reg::CURRENT);
    c.to(c.machine.clock.now().0 + 11);
    assert_ne!(c.get(0, reg::CURRENT), one);
    c.set(0, reg::DIVIDER, 0);
    c.set(0, reg::INITIAL, 100);
    c.to(c.machine.clock.now().0 + 20);
    assert_eq!(c.get(0, reg::CURRENT), 90);
}
