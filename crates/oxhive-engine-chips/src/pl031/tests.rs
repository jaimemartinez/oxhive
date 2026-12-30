// Own
use super::*;
use std::sync::Arc;

fn from(start: i64, offset: i64) -> Setup {
    Setup { follows: Follows::Machine, start: Some(start), offset, ..Setup::default() }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pl031>(&from(1 << 31, -5));
    trial::laws::<Pl031>(&Setup::default());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pl031>(&from(1000, 0), &[include_str!("states/1.hex")]);
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(setup: Setup) -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("rtc", Made::of::<Pl031>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn wait(&self, thousandths: u64) {
        self.machine.step(self.machine.clock.now().after(thousandths * Ns::SECOND / 1000)).unwrap();
    }
    fn high(&self) -> bool {
        self.slot.holds().0.first() == Some(&true)
    }
}

#[test]
fn it_goes_on_and_can_be_put() {
    let mut c = chip(from(1000, 23));
    assert_eq!([0, 4, 8, 12, 16, 20, 24].map(|at| c.get(at)), [1023, 0, 0, 1, 0, 0, 0]);
    assert_eq!([0xfe0, 0xfe4, 0xfe8, 0xfec, 0xff0, 0xffc].map(|at| c.get(at)), [0x31, 0x10, 0x14, 0, 0x0d, 0xb1]);
    c.wait(1500);
    assert_eq!(c.get(0), 1024);
    c.set(8, 5);
    assert_eq!([c.get(0), c.get(8)], [5, 5]);
    // Half of the second had gone.
    c.wait(500);
    assert_eq!(c.get(0), 6);
    c.set(8, u32::MAX);
    c.wait(1000);
    assert_eq!(c.get(0), 0);
    // It cannot be turned off.
    c.set(12, 0);
    assert_eq!(c.get(12), 1);
}

#[test]
fn the_alarm() {
    let mut c = chip(from(1000, 0));
    c.wait(300);
    c.set(4, 1002);
    c.set(16, 1);
    c.wait(1699);
    assert_eq!((c.get(20), c.high()), (0, false));
    c.wait(1);
    assert_eq!((c.get(20), c.get(24), c.high()), (1, 1, true));
    c.set(0x1c, 1);
    assert_eq!((c.get(20), c.high()), (0, false));
    // One that is now, at once, and without the mask nobody is told.
    c.set(16, 0);
    c.set(4, 1002);
    assert_eq!((c.get(20), c.get(24), c.high()), (1, 0, false));
    c.set(0x1c, 1);
    // One that is past waits for the whole turn, unless the time is put back.
    c.set(4, 1001);
    c.wait(100_000);
    assert_eq!(c.get(20), 0);
    c.set(8, 1000);
    c.set(16, 1);
    c.wait(1000);
    assert!(c.high());
    // Nothing of it is of who starts the machine again.
    c.machine.reset_all(Reset::Machine);
    assert_eq!((c.high(), c.get(0), c.get(4), c.get(16)), (true, 1001, 1001, 1));
}

#[test]
fn the_date_of_the_node() {
    let mut c = chip(Setup::default());
    let date = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
    assert!(date.wrapping_sub(c.get(0)) < 100);
    assert!(Pl031::new(from(i64::MAX, 0)).is_err() && Pl031::new(from(0, i64::MIN)).is_err() && Pl031::new(from(-1, 0)).is_err());
}
