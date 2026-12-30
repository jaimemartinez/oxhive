// Own
//! The chips of a PC that interrupt, joined as in one.
use oxhive_engine_base::*;
use oxhive_engine_chips::KINDS;
use std::sync::{Arc, Mutex};

const TAKES: Space = Space(100);
const PAGES: Space = Space(101);
const OF_8259: Space = Space(0xfffe);

/// What a processor is told.
#[derive(Default)]
struct Told(Mutex<Vec<(u64, u64)>>);

struct Pc {
    machine: Arc<Machine>,
    door: Door,
}

fn pc() -> Pc {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let add = |name: &str, options: &[(&str, &str)], places: &[(u16, Space, u64)]| {
        let options = Options(options.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
        let slot = machine.add(name, KINDS.iter().find(|k| k.name == name).unwrap().make(&options).unwrap()).unwrap();
        for (area, space, at) in places {
            machine.place(&slot, *area, Some((*space, *at)));
        }
        slot
    };
    let apic = add("apic", &[("processors", "2")], &[(0, PAGES, 0), (2, TAKES, 0)]);
    let ioapic = add("ioapic", &[], &[(0, Space::MEMORY, 0xfec0_0000)]);
    let pic = add("isa-i8259", &[], &[(0, Space::PORTS, 0x20), (1, Space::PORTS, 0xa0), (2, Space::PORTS, 0x4d0), (3, OF_8259, 0)]);
    let pit = add("isa-pit", &[("listeners", "2")], &[(0, Space::PORTS, 0x40), (1, Space::PORTS, 0x61)]);
    let rtc = add("mc146818rtc", &[("clock", "vm"), ("start", "0")], &[(0, Space::PORTS, 0x70)]);
    let hpet = add("hpet", &[], &[(0, Space::MEMORY, 0xfed0_0000)]);
    machine.signals_to(&apic, 0);
    machine.join(&apic, 4, &ioapic, 24);
    machine.join(&pic, 0, &apic, 1);
    machine.join(&pit, 0, &hpet, 0);
    machine.join(&rtc, 0, &hpet, 1);
    machine.join(&hpet, 24, &pit, 2);
    machine.join(&pic, 1, &pit, 0);
    machine.join(&ioapic, 2, &pit, 1);
    for line in 0..24 {
        // What is the line 0 of the 8259 is the pin 2 here.
        machine.join(&hpet, line, &ioapic, if line == 0 { 2 } else { line });
        if line < 16 {
            machine.join(&hpet, line, &pic, line);
        }
    }
    machine.reset_all(Reset::On);
    let mut pc = Pc { door: machine.door(), machine };
    for (port, base, other) in [(0x20, 0x20, 4), (0xa0, 0x28, 2)] {
        for (port, value) in [(port, 0x11), (port + 1, base), (port + 1, other), (port + 1, 1), (port + 1, 0xff)] {
            pc.out(port, value);
        }
    }
    pc.register(0, 0xf0, 0x1ff);
    pc.register(0, 0x350, 0x700);
    pc
}

impl Pc {
    fn out(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn register(&mut self, n: u64, at: u64, value: u32) {
        self.door.write(PAGES, n * 0x1000 + at, &value.to_le_bytes());
    }
    fn take(&mut self) -> Option<u8> {
        let apic = self.machine.slot("apic").unwrap();
        apic.holds().0[0].then(|| {
            let mut b = [0];
            self.door.read(TAKES, 0, &mut b);
            b[0]
        })
    }
    fn go(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
}

#[test]
fn a_tick_goes_through_the_8259_and_nobody_wakes_when_it_is_masked() {
    let mut pc = pc();
    pc.go(Ns::SECOND);
    assert_eq!((pc.take(), pc.machine.next_due()), (None, None), "all is masked");
    pc.out(0x21, 0xfe);
    assert_eq!(pc.take(), Some(0x20), "one was noted while it was masked");
    pc.out(0x20, 0x20);
    let mut ticks = 0;
    while let Some(at) = pc.machine.next_due().filter(|at| at.0 <= 11 * Ns::SECOND) {
        pc.machine.step(at).unwrap();
        if pc.take().is_some() {
            pc.out(0x20, 0x20);
            ticks += 1;
        }
    }
    assert_eq!(ticks, 182, "18.2 in each second");
}

#[test]
fn a_tick_goes_through_the_io_apic() {
    let mut pc = pc();
    pc.go(Ns::SECOND);
    let mut set = |n: u8, value: u32| {
        pc.door.write(Space::MEMORY, 0xfec0_0000, &[n]);
        pc.door.write(Space::MEMORY, 0xfec0_0010, &value.to_le_bytes());
    };
    set(0x14, 0x30);
    assert_eq!(pc.take(), None, "what came while it was masked is lost");
    pc.go(Ns::SECOND / 18);
    assert_eq!(pc.take(), Some(0x30));
}

#[test]
fn after_a_new_start_it_sleeps_again() {
    let mut pc = pc();
    pc.go(Ns::SECOND);
    pc.machine.reset_all(Reset::Machine);
    // The firmware masks the 8259 again; nobody touches the I/O APIC.
    pc.out(0x21, 0xff);
    pc.go(Ns::SECOND);
    assert_eq!(pc.machine.next_due(), None);
}

#[test]
fn one_of_level_ends_in_the_io_apic() {
    let mut pc = pc();
    let ioapic = pc.machine.slot("ioapic").unwrap();
    pc.door.write(Space::MEMORY, 0xfec0_0000, &[0x24]);
    pc.door.write(Space::MEMORY, 0xfec0_0010, &0x8041u32.to_le_bytes());
    pc.machine.set_line(&ioapic, 10, true);
    assert_eq!((pc.take(), pc.take()), (Some(0x41), None));
    pc.register(0, 0xb0, 0);
    assert_eq!(pc.take(), Some(0x41), "it still asks");
    pc.machine.set_line(&ioapic, 10, false);
    pc.register(0, 0xb0, 0);
    assert_eq!(pc.take(), None);
}

#[test]
fn a_processor_is_started() {
    struct Processor(Arc<Told>);
    state! { struct Nothing: "processor", version 1 { told: u32 } }
    struct Kept(Processor, Nothing);
    impl Device for Kept {
        const NAME: &'static str = "processor";
        type Setup = Arc<Told>;
        type State = Nothing;
        fn setup(_: &Options) -> Result<Arc<Told>, Refused> {
            Ok(Arc::default())
        }
        fn new(told: Arc<Told>) -> Result<Self, Refused> {
            Ok(Kept(Processor(told), Nothing { told: 0 }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![], lines_in: vec![Lines { name: "orders", first: 0, count: 1 }], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut Nothing {
            &mut self.1
        }
        fn resume(&mut self, _: &mut Cx<'_>) {}
        fn reset(&mut self, _: Reset, _: &mut Cx<'_>) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx<'_>) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx<'_>) {}
        fn message(&mut self, _: u16, at: u64, data: u64, _: &mut Cx<'_>) {
            self.0.0.0.lock().unwrap().push((at, data));
        }
    }
    let mut pc = pc();
    let told = Arc::new(Told::default());
    let second = pc.machine.add("second", Made::of::<Kept>(told.clone()).unwrap()).unwrap();
    let apic = pc.machine.slot("apic").unwrap();
    pc.machine.join(&apic, 3, &second, 0);
    pc.register(0, 0x310, 1 << 24);
    for command in [0x4500, 0x8500, 0x4609, 0x4609] {
        pc.register(0, 0x300, command);
    }
    assert_eq!(*told.0.lock().unwrap(), [(5, 0), (6, 9)], "the second start finds it running");
}
