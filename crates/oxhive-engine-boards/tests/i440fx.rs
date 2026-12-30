// Own
//! A pc machine with a serial port and a card, without a processor: the test does what one would do.
use oxhive_engine_base::{Door, Options, Part, Reset, Sink, Space};
use oxhive_engine_boards::{Pc, Wanted, i440fx};
use oxhive_engine_chips::rtc;
use oxhive_engine_pci::{host, sample};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Ends(Mutex<u32>);
impl Sink for Ends {
    fn line(&self, line: u16, high: bool) {
        let mut all = self.0.lock().unwrap();
        *all = *all & !(1 << line) | u32::from(high) << line;
    }
}

struct Bench {
    pc: Pc,
    door: Door,
    ends: Arc<Ends>,
}

fn wanted(len: u64) -> Wanted {
    let mut firmware = vec![0xf4; 256 << 10];
    firmware[(256 << 10) - 16] = 0xea;
    firmware[0] = 0x11;
    Wanted { memory: vec![Part { start: 0, len, file: None, read_only: false }], firmware, serials: 1, smm: true, kernel: true, held: true, ..Wanted::default() }
}

fn bench(len: u64) -> Bench {
    let mut pc = i440fx(wanted(len)).unwrap();
    pc.add("card", &sample::KIND, Options::default()).unwrap();
    let ends = Arc::new(Ends::default());
    pc.interrupts(ends.clone());
    pc.machine.reset_all(Reset::On);
    Bench { door: pc.machine.door(), pc, ends }
}

impl Bench {
    fn get(&mut self, space: Space, at: u64, bytes: usize) -> u64 {
        let mut b = [0; 8];
        self.door.read(space, at, &mut b[..bytes]);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, space: Space, at: u64, bytes: usize, value: u64) {
        self.door.write(space, at, &value.to_le_bytes()[..bytes]);
    }
    fn config(&mut self, device: u64, at: u64) -> u64 {
        self.set(Space::PORTS, 0xcf8, 4, 1 << 31 | device << 11 | at);
        self.get(Space::PORTS, 0xcfc, 4)
    }
    fn set_config(&mut self, device: u64, at: u64, value: u64) {
        self.set(Space::PORTS, 0xcf8, 4, 1 << 31 | device << 11 | at);
        self.set(Space::PORTS, 0xcfc, 4, value);
    }
    fn high(&self) -> u32 {
        *self.ends.0.lock().unwrap()
    }
}

#[test]
fn what_is_in_its_bus() {
    let mut b = bench(16 << 20);
    let there: Vec<_> = (0..32).map(|d| (d, b.config(d, 0))).filter(|(_, id)| *id != 0xffff_ffff).collect();
    assert_eq!(there, [(0, 0x1237_8086), (1, 0x7000_8086), (2, 0x10ff_1af4)]);
    assert_eq!((b.config(1, 1 << 8), b.config(1, 3 << 8), b.config(0, 0x54) >> 24), (0x7010_8086, 0x7113_8086, 2));
}

#[test]
fn where_its_memory_is() {
    let mut b = bench(7 << 29);
    assert_eq!((b.pc.below, b.pc.above), (3 << 30, 1 << 29));
    b.set(Space::MEMORY, 4 << 30, 4, 0x1234);
    assert_eq!((b.get(host::RAM, 3 << 30, 4), b.get(Space::MEMORY, 3 << 30, 4)), (0x1234, 0));
    assert_eq!(b.get(Space::MEMORY, 0xf_fff0, 1), 0xea);
    // Copied to the memory, as a firmware does.
    b.set_config(0, 0x58, 0x3000);
    b.set(Space::MEMORY, 0xf_fff0, 1, 0x99);
    assert_eq!((b.get(Space::MEMORY, 0xf_fff0, 1), b.get(Space::MEMORY, 0xffff_fff0, 1)), (0x99, 0xea));
    let pc = i440fx(Wanted { most_below: Some(2 << 30), ..wanted(3 << 30) }).unwrap();
    assert_eq!((pc.below, pc.above), (2 << 30, 1 << 30));
}

#[test]
fn its_interrupts() {
    let mut b = bench(16 << 20);
    b.set(Space::PORTS, 0x3fc, 1, 8);
    b.set(Space::PORTS, 0x3f9, 1, 2);
    assert_eq!(b.high(), 1 << 4);
    b.set(Space::PORTS, 0x3f9, 1, 0);
    // The card, in place 2 with pin A: PIRQ B, to line 10.
    b.set_config(1, 0x60, 0x8080_0a80);
    b.set_config(2, 0x10, 0xe000_0000);
    b.set_config(2, 4, 6);
    b.set(Space::MEMORY, 0xe000_0004, 4, 0x1000);
    b.pc.machine.step(b.pc.machine.clock.now().after(1000)).unwrap();
    assert_eq!(b.high(), 1 << 10);
    let states = b.pc.machine.take();
    let mut c = bench(16 << 20);
    c.pc.machine.put(&states).unwrap();
    assert_eq!(c.high(), 1 << 10);
    c.set(Space::MEMORY, 0xe000_0008, 4, 1);
    assert_eq!(c.high(), 0);
    // The button, by line 9.
    c.set_config(1, 3 << 8 | 0x40, 0x600);
    c.set_config(1, 3 << 8 | 0x80, 1);
    c.set(Space::PORTS, 0xb2, 1, 0xf1);
    c.set(Space::PORTS, 0x602, 2, 0x100);
    let button = c.pc.power.shape().lines_in.iter().find(|l| l.name == "button").unwrap().first;
    c.pc.machine.set_line(&c.pc.power, button, true);
    assert_eq!(c.high(), 1 << 9);
}

/// Two bridges, one behind the other, and a card at the end.
#[test]
fn behind_two_bridges() {
    let with = |all: &[(&str, &str)]| Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
    let mut pc = i440fx(wanted(16 << 20)).unwrap();
    assert!(pc.port("port", Options::default()).is_err());
    let one = pc.bridge("one", with(&[("shpc", "off"), ("chassis_nr", "1"), ("addr", "5")])).unwrap().to_string();
    let two = pc.bridge("two", with(&[("shpc", "off"), ("chassis_nr", "2"), ("addr", "2"), ("bus", &one)])).unwrap().to_string();
    pc.add("card", &sample::KIND, with(&[("bus", &two), ("addr", "1")])).unwrap();
    let ends = Arc::new(Ends::default());
    pc.interrupts(ends.clone());
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends };
    let (first, second, card) = (5, 1 << 5 | 2, 2 << 5 | 1);
    assert_eq!((b.config(first, 0), b.config(second, 0)), (0x0001_1b36, 0xffff_ffff));
    b.set_config(first, 0x18, 0x02_01_00);
    b.set_config(second, 0x18, 0x02_02_01);
    assert_eq!((b.config(second, 0), b.config(card, 0), b.config(2 << 5, 0)), (0x0001_1b36, 0x10ff_1af4, 0xffff_ffff));
    for bridge in [first, second] {
        b.set_config(bridge, 0x20, 0xe000_e000);
        b.set_config(bridge, 4, 6);
    }
    b.set_config(card, 0x10, 0xe000_0000);
    b.set_config(card, 4, 6);
    b.set(Space::MEMORY, 0xe000_0004, 4, 0x1000);
    b.pc.machine.step(b.pc.machine.clock.now().after(1000)).unwrap();
    // Pin A of the device 1 is B, that of the 2 is D, and that of the 5 is PIRQ D: (5 - 1 + 3) % 4.
    b.set_config(1, 0x60, 0x0b80_8080);
    assert_eq!((b.get(Space::MEMORY, 0xe000_0008, 4), b.high()), (1, 1 << 11));
    // The guest resets the bus in the middle, and all that is behind begins again.
    b.set_config(first, 0x3c, 0x40 << 16);
    b.set_config(first, 0x3c, 0);
    assert_eq!((b.config(second, 0x18), b.high()), (0, 0));
    b.set_config(second, 0x18, 0x02_02_01);
    assert_eq!(b.config(card, 0x10), 0);
}

/// What the tables of ACPI do, done by hand.
#[test]
fn plugged_by_acpi() {
    #[derive(Default)]
    struct Gone(Mutex<Vec<(u16, u64)>>);
    impl Sink for Gone {
        fn line(&self, _: u16, _: bool) {}
        fn message(&self, line: u16, at: u64, _: u64) -> bool {
            self.0.lock().unwrap().push((line, at));
            true
        }
    }
    const AT: u64 = 0xae00;
    let options = |all: &[(&str, &str)]| Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
    let mut pc = i440fx(Wanted { acpi_plugs: true, ..wanted(16 << 20) }).unwrap();
    let begun = pc.add("card", &sample::KIND, options(&[("acpi-index", "7")])).unwrap();
    let first = pc.bridge("first", options(&[("chassis_nr", "1"), ("shpc", "off")])).unwrap();
    let second = pc.bridge("second", options(&[("chassis_nr", "2"), ("shpc", "off")])).unwrap();
    assert!(pc.plug("early", &sample::KIND, Options::default()).is_err());
    let (gone, ends) = (Arc::new(Gone::default()), Arc::new(Ends::default()));
    pc.ejected(&(gone.clone() as Arc<dyn Sink>)).unwrap();
    pc.interrupts(ends.clone());
    pc.ready().unwrap();
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends };
    assert_eq!(b.pc.found().buses.iter().map(|b| b.number()).collect::<Vec<_>>(), [0, second, first]);
    // The bridges and what makes the machine stay: places 0, 1, 3 and 4.
    assert_eq!(b.get(Space::PORTS, AT + 0xc, 4), 0xffff_ffe4);
    b.set(Space::PORTS, AT + 0x14, 4, 1 << 2);
    assert_eq!(b.get(Space::PORTS, AT + 0x14, 4), 7);
    assert!(b.pc.add("same", &sample::KIND, options(&[("acpi-index", "7")])).is_err());

    // The events of ACPI are on, and the interrupt is the 9.
    b.set(Space::PORTS, 0xcf8, 4, 1 << 31 | 0xb << 8 | 0x40);
    b.set(Space::PORTS, 0xcfc, 4, 0x601);
    b.set(Space::PORTS, 0xcf8, 4, 1 << 31 | 0xb << 8 | 0x80);
    b.set(Space::PORTS, 0xcfc, 1, 1);
    b.set(Space::PORTS, 0xafe2, 1, 2);
    let card = b.pc.plug("new", &sample::KIND, options(&[("addr", "9")])).unwrap();
    assert_eq!((b.get(Space::PORTS, 0xafe0, 1), b.high() >> 9 & 1, b.config(9, 0)), (2, 1, 0x10ff_1af4));
    assert_eq!((b.get(Space::PORTS, AT, 4), b.get(Space::PORTS, AT, 4)), (1 << 9, 0));
    b.set(Space::PORTS, 0xafe0, 1, 2);
    assert_eq!(b.high() >> 9 & 1, 0);

    assert!(!b.pc.unplug(&card).unwrap());
    assert_eq!((b.get(Space::PORTS, 0xafe0, 1), b.get(Space::PORTS, AT + 4, 4)), (2, 1 << 9));
    b.set(Space::PORTS, AT + 8, 4, 1 << 9);
    // A bridge does not go, whatever the guest says.
    b.set(Space::PORTS, AT + 8, 4, 1 << 3);
    assert_eq!(std::mem::take(&mut *gone.0.lock().unwrap()), [(0, 9)]);
    b.pc.let_go(0, 9);
    b.pc.let_go(0, 9);
    b.pc.let_go(0, 3);
    assert_eq!((b.config(9, 0), b.config(3, 0)), (0xffff_ffff, 0x0001_1b36));

    // Behind a bridge, by its number.
    let bus = second.to_string();
    b.pc.plug("deep", &sample::KIND, options(&[("bus", &bus), ("addr", "5")])).unwrap();
    b.set(Space::PORTS, AT + 0x10, 4, 1);
    assert_eq!(b.get(Space::PORTS, AT, 4), 1 << 5);
    b.set(Space::PORTS, AT + 8, 4, 1 << 5);
    assert_eq!(std::mem::take(&mut *gone.0.lock().unwrap()), [(second, 5)]);

    // One that was there from the beginning also goes, by a reset if the guest does not answer.
    assert!(!b.pc.unplug(&begun).unwrap());
    b.pc.machine.reset_all(Reset::Machine);
    assert_eq!(*gone.0.lock().unwrap(), [(0, 2)]);
    b.pc.let_go(0, 2);
    b.set(Space::PORTS, AT + 0x14, 4, 1 << 2);
    assert_eq!((b.config(2, 0), b.get(Space::PORTS, AT + 0x14, 4)), (0xffff_ffff, 0));
    let power = b.pc.power.clone();
    assert!(b.pc.unplug(&power).is_err());
}

/// The controller of a bridge, as a guest without ACPI uses it.
#[test]
fn plugged_by_the_bridge() {
    #[derive(Default)]
    struct Gone(Mutex<Vec<(u16, u64)>>);
    impl Sink for Gone {
        fn line(&self, _: u16, _: bool) {}
        fn message(&self, line: u16, at: u64, _: u64) -> bool {
            self.0.lock().unwrap().push((line, at));
            true
        }
    }
    let options = |all: &[(&str, &str)]| Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
    let mut pc = i440fx(wanted(16 << 20)).unwrap();
    let bus = pc.bridge("bridge", options(&[("chassis_nr", "1")])).unwrap();
    let on = bus.to_string();
    assert!(pc.add("zero", &sample::KIND, options(&[("bus", &on), ("addr", "0")])).is_err());
    // The first free place is the 1.
    pc.add("begun", &sample::KIND, options(&[("bus", &on)])).unwrap();
    let (gone, ends) = (Arc::new(Gone::default()), Arc::new(Ends::default()));
    pc.ejected(&(gone.clone() as Arc<dyn Sink>)).unwrap();
    pc.interrupts(ends.clone());
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends };
    const AT: u64 = 0xe000_0000;
    b.set_config(1, 0x60, 0x0a0a_0a0a);
    b.set_config(2, 0x10, AT);
    b.set_config(2, 0x18, 0x01_01_00);
    b.set_config(2, 4, 6);
    let slot = |b: &mut Bench, n: u64| b.get(Space::MEMORY, AT + 0x20 + 4 * n, 4);
    assert_eq!((slot(&mut b, 1), slot(&mut b, 2), b.get(Space::MEMORY, AT + 0xc, 4)), (0x7f00_0036, 0x7f00_0d3f, 0xe001_011f));
    // It listens to the place 2.
    b.set(Space::MEMORY, AT + 0x20, 4, 0);
    b.set(Space::MEMORY, AT + 0x28, 4, 0);
    let before = b.high();
    let card = b.pc.plug("card", &sample::KIND, options(&[("bus", &on), ("addr", "2")])).unwrap();
    assert_eq!((slot(&mut b, 2), b.get(Space::MEMORY, AT + 0x18, 4)), (0x000d_003f, 1 << 2));
    assert_ne!(b.high(), before);
    // Seen and cleared, and turned on by the words of the configuration.
    b.set(Space::MEMORY, AT + 0x28, 4, 0x001f_0000);
    assert_eq!(b.high(), before);
    b.set(Space::PORTS, 0xcf8, 4, 1 << 31 | 2 << 11 | 0x40);
    b.set(Space::PORTS, 0xcfe, 1, 5);
    b.set_config(2, 0x44, 0x0206);
    assert_eq!((slot(&mut b, 2), b.config(2, 0x44), b.get(Space::MEMORY, AT + 0x20, 4)), (0x36, 0x0206, 0x0001_0000));
    b.set(Space::MEMORY, AT + 0x20, 4, 0x0001_0000);

    assert!(!b.pc.unplug(&card).unwrap());
    assert_eq!((slot(&mut b, 2), gone.0.lock().unwrap().len()), (0x0004_0036, 0));
    b.set(Space::MEMORY, AT + 0x14, 2, 0x020f);
    assert_eq!(std::mem::take(&mut *gone.0.lock().unwrap()), [(bus, 2)]);
    b.pc.let_go(bus, 2);
    assert_eq!(slot(&mut b, 2) & 0xffff, 0x0d3f);
    // Without its controller nothing is plugged.
    let mut pc = i440fx(wanted(16 << 20)).unwrap();
    let bus = pc.bridge("bridge", options(&[("chassis_nr", "1"), ("shpc", "off")])).unwrap().to_string();
    assert!(pc.plug("card", &sample::KIND, options(&[("bus", &bus)])).is_err());
}

#[test]
fn without_hpet_the_clocks_have_their_lines() {
    // One that goes on only when the trial says so.
    let clock = rtc::Setup { follows: rtc::Follows::Machine, ..rtc::Setup::default() };
    let pc = i440fx(Wanted { no_hpet: true, kernel: false, clock: Some(clock), ..wanted(16 << 20) }).unwrap();
    assert!(pc.hpet.is_none());
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends: Arc::default() };
    // Its first register is never 0.
    assert_eq!(b.get(Space::MEMORY, 0xfed0_0000, 4), 0);
    // Of the two controllers, only what they were asked is looked at.
    for (port, value) in [(0x20, 0x11), (0x21, 8), (0x21, 4), (0x21, 1), (0xa0, 0x11), (0xa1, 0x70), (0xa1, 2), (0xa1, 1), (0x43, 0x34), (0x40, 0), (0x40, 4)] {
        b.set(Space::PORTS, port, 1, value);
    }
    // The clock with battery, 1024 times in a second.
    for (at, value) in [(0x0a, 0x26), (0x0b, 0x42)] {
        b.set(Space::PORTS, 0x70, 1, at);
        b.set(Space::PORTS, 0x71, 1, value);
    }
    b.pc.machine.step(b.pc.machine.clock.now().after(3_000_000)).unwrap();
    b.set(Space::PORTS, 0x20, 1, 0x0a);
    b.set(Space::PORTS, 0xa0, 1, 0x0a);
    assert_eq!((b.get(Space::PORTS, 0x20, 1) & 1, b.get(Space::PORTS, 0xa0, 1) & 1), (1, 1));
}
