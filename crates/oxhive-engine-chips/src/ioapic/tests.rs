// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<IoApic>(&Setup::default());
    trial::laws::<IoApic>(&Setup { version: 0x11 });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<IoApic>(&Setup::default(), &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    sent: Arc<Mutex<Vec<(u64, u32)>>>,
}

const AT: u64 = 0xfec0_0000;

fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("ioapic", KIND.make(&Options::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let to = sent.clone();
    machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    machine.reset(&slot, Reset::On);
    Chip { door: machine.door(), machine, slot, sent }
}

impl Chip {
    fn set(&mut self, n: u8, value: u32) {
        self.door.write(Space::MEMORY, AT, &[n]);
        self.door.write(Space::MEMORY, AT + 0x10, &value.to_le_bytes());
    }
    fn get(&mut self, n: u8) -> u32 {
        let mut b = [0; 4];
        self.door.write(Space::MEMORY, AT, &[n]);
        self.door.read(Space::MEMORY, AT + 0x10, &mut b);
        u32::from_le_bytes(b)
    }
    fn line(&self, n: u16, high: bool) {
        self.machine.set_line(&self.slot, n, high);
    }
    fn end(&self, vector: u8) {
        self.machine.message(&self.slot, ENDS, vector.into(), 0);
    }
    fn sent(&self) -> Vec<(u64, u32)> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

#[test]
fn its_registers() {
    let mut c = chip();
    assert_eq!((c.get(0), c.get(1), c.get(0x10), c.get(0x11), c.get(0x3f), c.get(0x40), c.get(3)), (0, 0x0017_0020, 0x1_0000, 0, 0, 0, 0));
    c.set(0, 0xffff_ffff);
    c.set(1, 0);
    assert_eq!((c.get(0), c.get(2), c.get(1)), (0x0f00_0000, 0x0f00_0000, 0x0017_0020));
    c.set(0x3e, 0xffff_ffff);
    c.set(0x3f, 0x1234_5678);
    assert_eq!((c.get(0x3e), c.get(0x3f)), (0xffff_afff, 0x1234_5678));
    // Not whole.
    c.door.write(Space::MEMORY, AT + 0x10, &[1, 2]);
    let mut b = [7; 2];
    c.door.read(Space::MEMORY, AT + 0x10, &mut b);
    assert_eq!((b, c.get(0x3f)), ([0; 2], 0x1234_5678));
}

#[test]
fn an_edge_is_sent_once_and_lost_if_masked() {
    let mut c = chip();
    c.set(0x15, 0x0300_0000);
    c.set(0x14, 0x0931);
    c.line(2, true);
    assert_eq!(c.sent(), [(0xfee0_3004, 0x0131)]);
    c.line(2, true);
    c.end(0x31);
    c.line(2, false);
    assert_eq!(c.sent(), []);
    c.set(0x14, 0x1_0031);
    assert_eq!(c.slot.holds().0[2], true);
    c.line(2, true);
    c.set(0x14, 0x31);
    assert_eq!((c.sent(), c.slot.holds().0[2]), (vec![], false));
}

#[test]
fn a_level_waits_for_its_end() {
    let mut c = chip();
    c.set(0x24, 0x8041);
    c.line(10, true);
    assert_eq!((c.sent(), c.get(0x24)), (vec![(0xfee0_0000, 0x8041)], 0xc041));
    c.line(10, false);
    c.line(10, true);
    assert_eq!(c.sent(), []);
    c.end(0x40);
    assert_eq!(c.sent(), []);
    c.end(0x41);
    assert_eq!(c.sent().len(), 1, "it still asks");
    // By its register, and with the line down.
    c.line(10, false);
    c.door.write(Space::MEMORY, AT + 0x40, &0x41u32.to_le_bytes());
    assert_eq!((c.sent(), c.get(0x24)), (vec![], 0x8041));
    // To edge and back is an end too.
    c.line(10, true);
    c.set(0x24, 0x1_0041);
    c.set(0x24, 0x8041);
    assert_eq!(c.sent().len(), 2);
}

#[test]
fn a_device_that_is_never_quiet_leaves_time_for_the_guest() {
    let mut c = chip();
    c.set(0x24, 0x8041);
    c.line(10, true);
    let mut n = 0;
    while !c.sent().is_empty() {
        n += 1;
        c.end(0x41);
    }
    assert_eq!((n, c.machine.next_due()), (MANY, Some(Ns(REST))));
    c.machine.step(Ns(REST)).unwrap();
    assert_eq!(c.sent().len(), 1);
}
