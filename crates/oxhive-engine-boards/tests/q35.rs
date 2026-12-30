// Own
//! A q35 machine with a serial port and a card, without a processor: the test does what one would do.
use oxhive_engine_base::{Door, Options, Part, Refused, Reset, Sink, Space};
use oxhive_engine_boards::{APIC, Pc, Wanted, q35};
use oxhive_engine_pci::{Bus, KINDS, host, sample};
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
    let mut pc = q35(wanted(len)).unwrap();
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
    assert_eq!(there, [(0, 0x29c0_8086), (1, 0x10ff_1af4), (31, 0x2918_8086)]);
    assert_eq!((b.config(31, 2 << 8), b.config(31, 3 << 8)), (0x2922_8086, 0x2930_8086));
    assert_eq!(b.config(31, 0x80) >> 16 & 0xff, 1);
}

#[test]
fn where_its_memory_is() {
    // 3 GiB: from 2 GiB on it goes over 4 GiB. Nothing of it is touched but what is written.
    let mut b = bench(3 << 30);
    assert_eq!((b.pc.below, b.pc.above), (2 << 30, 1 << 30));
    b.set(Space::MEMORY, 4 << 30, 4, 0x1234);
    assert_eq!((b.get(host::RAM, 2 << 30, 4), b.get(Space::MEMORY, 2 << 30, 4)), (0x1234, 0));
    // The firmware is where a processor begins, and nobody writes in it.
    for at in [0xffff_fff0, 0xf_fff0] {
        assert_eq!(b.get(Space::MEMORY, at, 1), 0xea);
        b.set(Space::MEMORY, at, 1, 0);
        assert_eq!(b.get(Space::MEMORY, at, 1), 0xea);
    }
    assert_eq!(b.get(Space::MEMORY, 0xfffc_0000, 1), 0x11);
    // Copied to the memory, as a firmware does.
    b.set_config(0, 0x90, 0x30);
    b.set(Space::MEMORY, 0xf_fff0, 1, 0x99);
    assert_eq!((b.get(Space::MEMORY, 0xf_fff0, 1), b.get(Space::MEMORY, 0xffff_fff0, 1)), (0x99, 0xea));
}

#[test]
fn its_interrupts() {
    let mut b = bench(16 << 20);
    // The serial port has room: line 4.
    b.set(Space::PORTS, 0x3fc, 1, 8);
    b.set(Space::PORTS, 0x3f9, 1, 2);
    assert_eq!(b.high(), 1 << 4);
    b.set(Space::PORTS, 0x3f9, 1, 0);
    assert_eq!(b.high(), 0);
    // The card, in place 1 with pin A: PIRQ F, 21 in the I/O APIC.
    b.set_config(1, 0x10, 0xe000_0000);
    b.set_config(1, 4, 6);
    b.set(Space::MEMORY, 0xe000_0004, 4, 0x1000);
    b.pc.machine.step(b.pc.machine.clock.now().after(1000)).unwrap();
    assert_eq!(b.high(), 1 << 21);
    // And another engine goes on from there.
    let states = b.pc.machine.take();
    let mut c = bench(16 << 20);
    c.pc.machine.put(&states).unwrap();
    assert_eq!((c.high(), c.get(Space::MEMORY, 0xe000_0008, 4)), (1 << 21, 1));
    c.set(Space::MEMORY, 0xe000_0008, 4, 1);
    assert_eq!(c.high(), 0);
}

#[test]
fn what_cannot_be_is_refused() {
    assert!(q35(wanted(4096)).is_err());
    assert!(q35(Wanted { serials: 5, ..wanted(16 << 20) }).is_err());
    assert!(q35(Wanted { firmware: vec![0; 100], ..wanted(16 << 20) }).is_err());
    let mut pc = q35(wanted(16 << 20)).unwrap();
    for addr in ["0", "1f.0"] {
        assert!(pc.add("card", &sample::KIND, Options(vec![("addr".into(), addr.into())])).is_err());
    }
    for n in 0..30 {
        pc.add(&format!("card{n}"), &sample::KIND, Options::default()).unwrap();
    }
    assert!(pc.add("more", &sample::KIND, Options::default()).is_err());
}

/// All of the engine: the 8254 goes by the HPET, the bridge, the I/O APIC and the local APIC, and is taken there.
#[test]
fn with_its_own_controllers() {
    for make in [q35, oxhive_engine_boards::i440fx] {
        let pc = make(Wanted { kernel: false, cpus: 2, ..wanted(32 << 20) }).unwrap();
        pc.machine.reset_all(Reset::On);
        let apic = pc.apic.clone().unwrap();
        let mut d = pc.machine.door();
        // The second processor turns on its own, and the pin 2 goes to it with the vector 0x51.
        d.write(APIC[0], 0x10f0, &0x1ffu32.to_le_bytes());
        for (register, value) in [(0x15u32, 1u32 << 24), (0x14, 0x51)] {
            d.write(Space::MEMORY, 0xfec0_0000, &register.to_le_bytes());
            d.write(Space::MEMORY, 0xfec0_0010, &value.to_le_bytes());
        }
        assert!(!apic.holds().0[1]);
        // Counter 0, once every millisecond.
        for (port, value) in [(0x43, 0x34), (0x40, 0xa9), (0x40, 4)] {
            d.write(Space::PORTS, port, &[value]);
        }
        let mut taken = 0;
        for _ in 0..20 {
            pc.machine.step(pc.machine.clock.now().after(500_000)).unwrap();
            if apic.holds().0[1] {
                let mut b = [0];
                d.read(APIC[2], 1, &mut b);
                assert_eq!(b, [0x51]);
                d.write(APIC[0], 0x10b0, &[0; 4]);
                taken += 1;
            }
        }
        assert!((9..=11).contains(&taken), "{taken}");
        // What the firmware finds in the memory of the clock.
        let mut b = [0];
        for (at, value) in [(0x15, 0x80), (0x16, 2), (0x34, 0), (0x35, 1), (0x5f, 1), (0x3d, 0x12)] {
            d.write(Space::PORTS, 0x70, &[at]);
            d.read(Space::PORTS, 0x71, &mut b);
            assert_eq!(b, [value], "{at:#x}");
        }
    }
}

/// A disk or a card that comes and goes with the guest looking.
#[test]
fn a_port_and_what_is_plugged_in_it() {
    #[derive(Default)]
    struct Gone(Mutex<Vec<u16>>);
    impl Sink for Gone {
        fn line(&self, _: u16, _: bool) {}
        fn message(&self, line: u16, _: u64, _: u64) -> bool {
            self.0.lock().unwrap().push(line);
            true
        }
    }
    let on = |bus: u16| Options(vec![("bus".into(), bus.to_string())]);
    let mut pc = q35(wanted(16 << 20)).unwrap();
    let bus = pc.port("port", Options(vec![("slot".into(), "3".into())])).unwrap();
    assert!(pc.add("lost", &sample::KIND, on(7)).is_err());
    let (gone, ends) = (Arc::new(Gone::default()), Arc::new(Ends::default()));
    pc.ejected(&(gone.clone() as Arc<dyn Sink>)).unwrap();
    pc.interrupts(ends.clone());
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends };
    // The port is 01.0, and has the bus 1 behind, with its memory.
    assert_eq!(b.config(1, 0), 0x000c_1b36);
    b.set_config(1, 0x18, 0x01_01_00);
    b.set_config(1, 0x20, 0xe010_e000);
    b.set_config(1, 4, 6);
    let behind = 1 << 5;
    assert_eq!(b.config(behind, 0), 0xffff_ffff);
    // Presence, changes, the button and orders give an interrupt: pin A of device 1, 21 in the I/O APIC.
    let slot = 0x54 + 0x18;
    assert_eq!(b.config(1, slot), 0x07c0);
    b.set_config(1, slot, 0x001f_07e9);
    b.set_config(1, slot, 0x001f_07e9);
    let status = |b: &mut Bench| b.config(1, slot) >> 16;
    assert_eq!((status(&mut b), b.high() >> 21 & 1), (0x10, 0));

    let card = b.pc.plug("card", &sample::KIND, on(bus)).unwrap();
    assert!(b.pc.plug("more", &sample::KIND, on(bus)).is_err());
    assert_eq!((status(&mut b), b.high() >> 21 & 1), (0x59, 1));
    b.set_config(1, slot, 0x0009_01e9);
    assert_eq!((status(&mut b), b.high() >> 21 & 1), (0x50, 0));
    assert_eq!(b.config(behind, 0), 0x10ff_1af4);
    b.set_config(behind, 0x10, 0xe000_0000);
    b.set_config(behind, 4, 6);
    b.set(Space::MEMORY, 0xe000_0004, 4, 0x1000);
    b.pc.machine.step(b.pc.machine.clock.now().after(1000)).unwrap();
    // The pin A of the device 0 behind is the A of the port.
    assert_eq!((b.get(Space::MEMORY, 0xe000_0008, 4), b.high() >> 21 & 1), (1, 1));
    b.set(Space::MEMORY, 0xe000_0008, 4, 1);

    // The guest is asked, blinks for a while, and lets it go.
    assert!(!b.pc.unplug(&card).unwrap());
    assert_eq!((status(&mut b), b.high() >> 21 & 1), (0x51, 1));
    b.set_config(1, slot, 0x0001_02e9);
    assert!(b.pc.unplug(&card).is_err());
    assert_eq!(gone.0.lock().unwrap().len(), 0);
    b.set_config(1, slot, 0x07e9);
    assert_eq!(*gone.0.lock().unwrap(), [bus]);
    assert_eq!((b.config(behind, 0), status(&mut b) & 0x48), (0xffff_ffff, 0x08));
    b.pc.remove(&card);
    b.set_config(1, slot, 0x0008_07e9);
    // And another one.
    b.pc.plug("card", &sample::KIND, on(bus)).unwrap();
    assert_eq!(status(&mut b) & 0x49, 0x49);
}

/// A guest that puts ports over one another, and over all there is.
#[test]
fn ports_in_the_same_place() {
    let mut pc = q35(wanted(16 << 20)).unwrap();
    for n in 0..4 {
        let bus = pc.port(&format!("port{n}"), Options(vec![("slot".into(), n.to_string())])).unwrap();
        pc.add(&format!("card{n}"), &sample::KIND, Options(vec![("bus".into(), bus.to_string())])).unwrap();
    }
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends: Arc::new(Ends::default()) };
    for device in 1..5 {
        for (at, value) in [(0x18, 0xff_01_00), (0x1c, 0xf000), (0x20, 0xfff0_0000), (0x24, 0xfff0_0000), (0x28, 0), (0x2c, 0xffff_ffff), (0x3c, 8 << 16), (4, 7)] {
            b.set_config(device, at, value);
        }
    }
    assert_eq!(b.config(1 << 5, 0), 0x10ff_1af4);
    for device in 1..5 {
        assert_eq!(b.config(device, 0), 0x000c_1b36);
    }
    // The memory of the machine is before the bus, whatever they say.
    b.set(Space::MEMORY, 0x1000, 4, 0x1234_5678);
    assert_eq!(b.get(Space::MEMORY, 0x1000, 4), 0x1234_5678);
}

#[test]
fn for_a_kernel_without_a_firmware() {
    for (make, smm) in [(q35 as fn(Wanted) -> Result<Pc, oxhive_engine_base::Refused>, false), (q35, true), (oxhive_engine_boards::i440fx, false), (oxhive_engine_boards::i440fx, true)] {
        let mut pc: Pc = make(Wanted { smm, firmware: vec![], ..wanted(16 << 20) }).unwrap();
        for _ in 0..2 {
            pc.machine.reset_all(Reset::On);
            pc.without_firmware();
            let mut b = Bench { door: pc.machine.door(), pc, ends: Arc::new(Ends::default()) };
            assert_eq!(b.get(Space::PORTS, 0x604, 2) & 1, 1);
            for at in [0xc_0000, 0xd_c000, 0xe_4000, 0xf_fff0] {
                b.set(Space::MEMORY, at, 4, at);
                assert_eq!((b.get(Space::MEMORY, at, 4), b.get(host::RAM, at, 4)), (at, at));
            }
            if b.config(0, 0) == 0x29c0_8086 {
                assert_eq!(b.get(Space::MEMORY, 0xb000_0000, 4), 0x29c0_8086);
            }
            pc = b.pc;
        }
    }
}

#[test]
fn what_the_tables_say() {
    let mut pc = q35(wanted(3 << 30)).unwrap();
    let bus = pc.port("port", Options::default()).unwrap();
    pc.add("card", &sample::KIND, Options(vec![("bus".into(), bus.to_string())])).unwrap();
    pc.machine.reset_all(Reset::On);
    let f = pc.found();
    assert_eq!((f.power, f.express, f.low, f.high), (None, None, (2 << 30, 0xfebf_ffff), (5 << 30, (37 << 30) - 1)));
    let all: Vec<_> = f.devices.iter().map(|d| (d.seat.bus.number(), d.seat.devfn, d.class, d.behind.map(|b| b.number()), d.plugs)).collect();
    assert_eq!(all[..5], [(0, 0, 0x06_00_00, None, false), (0, 0xf8, 0x06_01_00, None, false), (0, 0xfa, 0x01_06_01, None, false), (0, 0xfb, 0x0c_05_00, None, false), (0, 8, 0x06_04_00, Some(bus), true)]);
    assert_eq!((all.len(), all[5].0, all[5].1), (6, bus, 0));
    pc.without_firmware();
    let f = pc.found();
    assert_eq!((f.power, f.express), (Some(0x600), Some((0xb000_0000, 0xbfff_ffff))));
    // A port with a window at 64 GiB.
    let mut b = Bench { door: pc.machine.door(), pc, ends: Arc::new(Ends::default()) };
    for (at, value) in [(0x24, 0x0010_0000), (0x28, 0x10), (0x2c, 0x10), (4, 6)] {
        b.set_config(1, at, value);
    }
    assert_eq!(b.pc.found().high, (64 << 30, (96 << 30) - 1));
}

/// With ACPI a port says nothing: it only shows what is behind.
/// A bridge that came with the machine running tells as the others what the guest lets go.
#[test]
fn what_is_plugged_behind_a_bridge_that_was_plugged() {
    #[derive(Default)]
    struct Gone(Mutex<Vec<(u16, u64)>>);
    impl Sink for Gone {
        fn line(&self, _: u16, _: bool) {}
        fn message(&self, line: u16, at: u64, _: u64) -> bool {
            self.0.lock().unwrap().push((line, at));
            true
        }
    }
    let on = |bus: &str| Options(vec![("bus".into(), bus.into())]);
    let mut pc = q35(wanted(16 << 20)).unwrap();
    pc.port("port", Options(vec![("slot".into(), "3".into())])).unwrap();
    let gone = Arc::new(Gone::default());
    pc.ejected(&(gone.clone() as Arc<dyn Sink>)).unwrap();
    pc.machine.reset_all(Reset::On);
    let kind = KINDS.iter().find(|k| k.name == "pcie-pci-bridge").unwrap();
    let bridge = pc.plug("bridge", kind, on("port")).unwrap();
    let card = pc.plug("card", &sample::KIND, on("bridge")).unwrap();
    // Nobody has turned its place on, so it goes at once.
    assert!(!pc.unplug(&card).unwrap());
    assert_eq!(*gone.0.lock().unwrap(), [(2, 1)]);
    pc.let_go(2, 1);
    assert_eq!(pc.seats().filter(|(s, _)| s.bus.number() == 2).count(), 0);
    pc.plug("card", &sample::KIND, on("bridge")).unwrap();
    pc.remove(&bridge);
    assert_eq!(pc.seats().filter(|(s, _)| s.bus.number() > 0).count(), 0);
}

#[test]
fn what_is_outside_of_it_comes_before_the_guest_is_told() {
    let mut pc = q35(wanted(16 << 20)).unwrap();
    pc.port("port", Options::default()).unwrap();
    pc.machine.reset_all(Reset::On);
    let place = || Options(vec![("bus".into(), "port".into())]);
    // Whether the port says that there is something.
    let mut door = pc.machine.door();
    let mut told = move || {
        let mut all = [0; 4];
        door.read(Bus::ROOT.config(), (1 << 15) | (0x54 + 0x18), &mut all);
        u32::from_le_bytes(all) >> 22 & 1
    };
    let refused = pc.plug_with("card", &sample::KIND, place(), |slot| {
        assert_eq!((slot.name(), told()), ("card", 0));
        Err(Refused::new("there is no such cable"))
    });
    assert_eq!(refused.map(|_| ()).unwrap_err().to_string(), "there is no such cable");
    assert!(told() == 0 && pc.machine.slot("card").is_none());
    pc.plug_with("card", &sample::KIND, place(), |_| {
        assert_eq!(told(), 0);
        Ok(())
    })
    .unwrap();
    assert_eq!(told(), 1);
    assert_eq!(pc.plug("other", &sample::KIND, Options::default()).map(|_| ()).unwrap_err().to_string(), "Bus 'pcie.0' does not support hotplugging");
}

#[test]
fn a_port_plugged_by_acpi() {
    let mut pc = q35(Wanted { acpi_plugs: true, ..wanted(16 << 20) }).unwrap();
    let bus = pc.port("port", Options::default()).unwrap();
    pc.port("closed", Options(vec![("hotplug".into(), "off".into()), ("slot".into(), "1".into())])).unwrap();
    pc.ready().unwrap();
    let ends = Arc::new(Ends::default());
    pc.interrupts(ends.clone());
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc, ends };
    assert_eq!(b.pc.found().buses.iter().map(|b| b.number()).collect::<Vec<_>>(), [bus]);
    // The first bus of PCI Express has no plugging.
    assert!(b.pc.plug("card", &sample::KIND, Options::default()).is_err());
    b.set_config(1, 0x18, 0x01_01_00);
    b.pc.plug("card", &sample::KIND, Options(vec![("bus".into(), bus.to_string())])).unwrap();
    assert_eq!((b.config(1 << 5, 0), b.config(1, 0x54 + 0x18)), (0x10ff_1af4, 0x0040_03c0));
    assert_eq!((b.get(Space::PORTS, 0xcc0, 4), b.high() >> 21 & 1), (1, 0));
}

/// A machine of before sees what it saw.
#[test]
fn of_another_version() {
    let options = |all: &[(&str, &str)]| oxhive_engine_base::Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
    assert!(q35(Wanted { version: Some(oxhive_engine_boards::Version::LAST_PC), ..wanted(16 << 20) }).is_err());
    for (name, slots, mask) in [("pc-q35-7.2", 0x7f00_0d3f, 0), ("pc-q35-8.0", 0x7f00_0d3f, 0x0040_0000), ("pc-q35-2.9", 0, 0)] {
        let version = oxhive_engine_boards::Version::named(name).unwrap();
        let globals = vec![("pcie-root-port".to_string(), "port".to_string(), "9".to_string())];
        let mut pc = q35(Wanted { version: Some(version), globals, ..wanted(16 << 20) }).unwrap();
        assert_eq!(pc.version.to_string(), name);
        pc.bridge("bridge", options(&[("chassis_nr", "1"), ("addr", "4")])).unwrap();
        pc.port("port", options(&[("chassis", "1"), ("addr", "5")])).unwrap();
        pc.machine.reset_all(Reset::On);
        let (mut door, mut other) = (pc.machine.door(), pc.machine.door());
        let mut set = |device: u64, at: u64, value: u32| door.write(Bus::ROOT.config(), device << 15 | at, &value.to_le_bytes());
        let mut get = |space, at: u64| {
            let mut bytes = [0; 4];
            other.read(space, at, &mut bytes);
            u32::from_le_bytes(bytes)
        };
        // The bridge has its controller, or no region at all.
        set(4, 0x10, 0xe000_0000);
        set(4, 4, 6);
        assert_eq!(get(Bus::ROOT.config(), 4 << 15 | 0x10) != 0, slots != 0, "{name}");
        if slots != 0 {
            assert_eq!(get(Bus::ROOT.memory(), 0xe000_0024), slots);
        }
        assert_eq!(get(Bus::ROOT.config(), 5 << 15 | 0x60) >> 24, 9);
        assert_eq!(get(Bus::ROOT.config(), 5 << 15 | 0x108) & 0x0040_0000, mask, "{name}");
    }
}
