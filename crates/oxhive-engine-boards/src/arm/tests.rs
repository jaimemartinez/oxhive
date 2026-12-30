// Own
use super::*;
use crate::board::First;
use oxhive_engine_base::{Door, Ns, Reset};
use oxhive_engine_boot::given::Kernel;

fn asked(words: &[(&str, &str)], cpus: u32) -> Wanted {
    let options = Options(words.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
    Wanted { program: "aarch64", cpus, cpu: Some("cortex-a57".into()), options, held: true, ..Wanted::default() }
}
fn version(name: &str) -> &'static Board {
    VIRT.iter().find(|b| b.is(name)).unwrap()
}
struct Rig {
    made: board::Made,
    door: Door,
}
fn rig(w: &Wanted) -> Rig {
    let made = VIRT[0].made(w).unwrap();
    made.machine.reset_all(Reset::On);
    for (at, bytes) in &made.begins {
        made.machine.memory_of(Space::MEMORY).write(*at, bytes).unwrap();
    }
    Rig { door: made.machine.door(), made }
}
impl Rig {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0xee; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    /// Where a processor sees that address.
    fn seen(&self, cpu: usize, at: u64) -> (Space, u64) {
        let of = self.made.processors[cpu].sees.iter().find(|s| s.at <= at && at - s.at < s.len);
        of.map_or((Space::MEMORY, at), |s| (s.to.0, s.to.1 + at - s.at))
    }
    fn get_as(&mut self, cpu: usize, at: u64) -> u32 {
        let (space, at) = self.seen(cpu, at);
        let mut b = [0xee; 4];
        self.door.read(space, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set_as(&mut self, cpu: usize, at: u64, value: u32) {
        let (space, at) = self.seen(cpu, at);
        self.door.write(space, at, &value.to_le_bytes());
    }
    fn register(&mut self, cpu: u64, at: u64, value: u64) {
        self.door.write(registers::SPACE, cpu << registers::PROCESSOR | at, &value.to_le_bytes());
    }
    /// The interrupts that are high in a processor.
    fn high(&self, cpu: usize) -> Vec<u16> {
        let mut all: Vec<u16> = self.made.processors[cpu].lines.iter().filter(|(slot, line, _)| slot.holds().0.get(usize::from(*line)) == Some(&true)).map(|l| l.2).collect();
        all.sort_unstable();
        all
    }
    /// As a kernel leaves its controller: all goes through, and this one is on and goes to that processor.
    fn lets(&mut self, cpu: usize, irq: u32) {
        self.set_as(cpu, map::DISTRIBUTOR, 1);
        self.set_as(cpu, map::GIC_CPU, 1);
        self.set_as(cpu, map::GIC_CPU + 4, 0xf0);
        self.set_as(cpu, map::DISTRIBUTOR + 0x100 + u64::from(irq / 32 * 4), 1 << (irq % 32));
        if irq >= 32 {
            let (space, at) = self.seen(cpu, map::DISTRIBUTOR + 0x800 + u64::from(irq));
            self.door.write(space, at, &[1 << cpu]);
        }
    }
}

#[test]
fn each_thing_is_in_its_place() {
    for how in [&[][..], &[("virtualization", "on")], &[("highmem", "off")]] {
        let mut r = rig(&asked(how, 4));
        // The controller of 288 interrupts and 4 processors, its messages, and the identities of the chips of ARM.
        assert_eq!(r.get(map::DISTRIBUTOR + 4) & 0xff, 3 << 5 | 8, "{how:?}");
        assert_eq!(r.get(map::GIC_MESSAGES + 8), 80 << 16 | 64);
        for (at, part) in [(map::SERIAL, 0x11), (map::CLOCK, 0x31), (map::PINS, 0x61)] {
            assert_eq!([r.get(at + 0xfe0), r.get(at + 0xff0)], [part, 0x0d], "{at:#x}");
        }
        assert_eq!(r.get(map::SERIAL_2 + 0xfe0), 0);
        for n in 0..32 {
            assert_eq!([0, 4, 8, 12].map(|at| r.get(0x0a00_0000 + 0x200 * n + at)), [0x7472_6976, 1, 0, 0x554d_4551]);
        }
        let config = if how == [("highmem", "off")] { 0x3f00_0000 } else { 0x40_1000_0000 };
        assert_eq!([r.get(config), r.get(config + 8), r.get(config + 0x10_0000)], [0x0008_1b36, 0x0600_0000, u32::MAX], "{how:?}");
        let mut b = [0; 4];
        r.door.write(Space::MEMORY, map::FW_CFG + 8, &[0, 0]);
        b.iter_mut().for_each(|b| r.door.read(Space::MEMORY, map::FW_CFG, std::slice::from_mut(b)));
        assert_eq!(&b, b"QEMU");
        // The memory from its first byte to its last one, and the two flashes.
        let end = MEMORY + (128 << 20);
        for (at, stays) in [(MEMORY, true), (end - 4, true), (end, false), (0, false), (map::FLASH_SIZE, false)] {
            r.set(at, 0x1234_5678);
            assert_eq!(r.get(at) == 0x1234_5678, stays, "{at:#x}");
        }
        for at in [0, map::FLASH_SIZE] {
            r.set(at, 0x90_0090);
            assert_eq!([r.get(at), r.get(at + 4)], [0x89_0089, 0x18_0018]);
        }
        assert_eq!(r.made.buses.is_some() && r.made.button.is_some(), how.len() < 9);
    }
}

#[test]
fn a_timer_wakes_its_processor_and_no_other() {
    const CONTROL: u64 = 1 << 17 | 3 << 14 | 14 << 10 | 3 << 6 | 1 << 3;
    let mut r = rig(&asked(&[], 4));
    r.lets(2, 27);
    r.register(2, CONTROL + 8, 100);
    r.register(2, CONTROL, 1);
    let wait = |r: &Rig, at| assert!(r.made.machine.step(Ns(at)).unwrap());
    // 62.5 MHz: once each 16 ns.
    wait(&r, 1599);
    assert_eq!(r.high(2), []);
    wait(&r, 1600);
    assert_eq!((0..4).map(|n| r.high(n)).collect::<Vec<_>>(), [vec![], vec![], vec![enters::IRQ], vec![]]);
    assert_eq!(r.get_as(2, map::GIC_CPU + 12), 27);
    assert_eq!(r.high(2), []);
    // It is served: a time that has not come, and its end.
    r.register(2, CONTROL + 8, 1000);
    r.set_as(2, map::GIC_CPU + 16, 27);
    assert_eq!((r.high(2), r.get_as(2, map::GIC_CPU + 12)), (vec![], 1023));
    // Its counters of events go to the same place.
    let (gic, line) = r.made.processors[1].out[0].clone();
    r.lets(1, 23);
    r.made.machine.set_line(&gic, line, true);
    assert_eq!((r.high(1), r.high(2)), (vec![enters::IRQ], vec![]));
}

#[test]
fn a_processor_calls_another_one() {
    let mut r = rig(&asked(&[], 3));
    r.lets(1, 5);
    // Processor 2 sends the 5 to processor 1, that knows from whom it is.
    r.set_as(2, map::DISTRIBUTOR + 0xf00, 2 << 16 | 5);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![enters::IRQ]));
    assert_eq!(r.get_as(1, map::GIC_CPU + 12), 2 << 10 | 5);
    // Each one is told by which bit it is called.
    assert_eq!([0, 1, 2].map(|n| r.get_as(n, map::DISTRIBUTOR + 0x800) & 0xff), [1, 2, 4]);
}

/// With the interface in its registers: a timer, and one processor that calls another of another group.
#[test]
fn a_third_version_wakes_its_processors() {
    use v3::interface::reg;
    const CONTROL: u64 = 1 << 17 | 3 << 14 | 14 << 10 | 3 << 6 | 1 << 3;
    let mut r = rig(&asked(&[("gic-version", "3"), ("its", "off")], 130));
    assert!(r.made.processors.iter().all(|p| p.sees.is_empty()));
    let own = |cpu: u64| if cpu < 123 { REDISTRIBUTORS.first + cpu * v3::REDISTRIBUTOR } else { 0x40_0000_0000 + (cpu - 123) * v3::REDISTRIBUTOR };
    r.set(map::DISTRIBUTOR, 2);
    for (cpu, affinity) in [(2, 2), (17, 0x101), (129, 0x801)] {
        assert_eq!(r.get(own(cpu) + 12), affinity, "{cpu}");
        r.set(own(cpu) + 0x14, 0);
        r.set(own(cpu) + 0x1_0080, u32::MAX);
        r.set(own(cpu) + 0x1_0100, 1 << 27 | 1 << 5);
        r.register(cpu, reg::PMR, 0xff);
        r.register(cpu, reg::IGRPEN1, 1);
    }
    let take = |r: &mut Rig, cpu: u64| {
        let mut b = [0; 8];
        r.door.read(registers::SPACE, cpu << registers::PROCESSOR | reg::IAR1, &mut b);
        u64::from_le_bytes(b)
    };
    r.register(17, CONTROL + 8, 100);
    r.register(17, CONTROL, 1);
    assert!(r.made.machine.step(Ns(1600)).unwrap());
    assert_eq!((r.high(2), r.high(17), take(&mut r, 17)), (vec![], vec![enters::IRQ], 27));
    // Number 5, to the second one of the group 8.
    r.register(2, reg::SGI1R, 5 << 24 | 8 << 16 | 1 << 1);
    assert_eq!((r.high(2), r.high(129), take(&mut r, 129)), (vec![], vec![enters::IRQ], 5));
}

#[test]
fn a_device_and_a_card_come_to_their_processor() {
    let mut r = rig(&asked(&[], 2));
    r.lets(1, 32 + line::CLOCK);
    r.set(map::CLOCK + 0x10, 1);
    r.set(map::CLOCK + 0x04, 0);
    let now = r.get(map::CLOCK);
    r.set(map::CLOCK + 0x04, now);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![enters::IRQ]));
    assert_eq!(r.get_as(1, map::GIC_CPU + 12), 32 + line::CLOCK);
    r.set(map::CLOCK + 0x1c, 1);
    r.set_as(1, map::GIC_CPU + 16, 32 + line::CLOCK);
    // A message: the first of the 64. By edge, as the kernel says of them.
    let irq = 32 + line::MESSAGES;
    r.lets(1, irq);
    r.set(map::DISTRIBUTOR + 0xc00 + u64::from(irq / 16 * 4), 0xaaaa_aaaa);
    r.set(map::GIC_MESSAGES + 0x40, irq);
    assert_eq!(r.get_as(1, map::GIC_CPU + 12), irq);
}

#[test]
fn the_button_moves_the_pin_or_the_events() {
    let mut r = rig(&asked(&[], 1));
    let press = |r: &Rig| {
        let (slot, line) = r.made.button.clone().unwrap();
        r.made.machine.set_line(&slot, line, true);
        r.made.machine.set_line(&slot, line, false);
    };
    assert_eq!(r.get(map::PINS + 0x20), 0);
    press(&r);
    assert_eq!(r.get(map::PINS + 0x20), 1 << BUTTON);
    r.made.machine.step(Ns(200_000_000)).unwrap();
    assert_eq!(r.get(map::PINS + 0x20), 0);
    // With a firmware.
    let mut r = rig(&Wanted { firmware: Firmware::Given(Arc::new(b"firmware".to_vec())), ..asked(&[], 1) });
    assert_eq!([r.get(0), r.get(map::PINS + 0xfe0), r.get(map::EVENTS)], [u32::from_le_bytes(*b"firm"), 0, 0]);
    press(&r);
    assert_eq!([r.get(map::EVENTS), r.get(map::EVENTS)], [acpi_ged::event::BUTTON, 0]);
}

#[test]
fn a_kernel_starts_with_its_tree() {
    let kernel = Kernel { kernel: Arc::new(vec![1; 64]), disk: Some(Arc::new(vec![2; 9])), line: "console=ttyAMA0".into(), tree: None, shim: None };
    let mut r = rig(&Wanted { kernel: Some(kernel.clone()), ..asked(&[], 2) });
    let first = r.made.processors[0].first.unwrap();
    let tree = MEMORY + (66 << 20);
    assert_eq!(first, First { at: MEMORY + 0x8_0000, registers: [tree, 0, 0, 0], level: 1 });
    assert_eq!(r.made.processors[1].first, None);
    assert_eq!([r.get(tree), r.get(MEMORY + (64 << 20))], [0xedfe_0dd0, 0x0202_0202]);
    assert!(r.made.processors[1].options.contains(&("start-powered-off", 1)));
    // The bytes of chance are in the tree, and are where it says.
    assert_eq!(r.made.chance.iter().map(|c| c.1).collect::<Vec<_>>(), [8, 32]);
    for ((at, len), mark) in r.made.chance.clone().into_iter().zip([&MARKS[0].place[..], &MARKS[0].random]) {
        let mut b = vec![0; len as usize];
        r.door.read(Space::MEMORY, at, &mut b);
        assert_eq!(b, mark);
    }
    // At EL2 if there is one; and with a firmware nobody is told where to go.
    let made = |w: &Wanted| VIRT[0].made(w).unwrap();
    assert_eq!(made(&Wanted { kernel: Some(kernel.clone()), ..asked(&[("virtualization", "on")], 1) }).processors[0].first.unwrap().level, 2);
    // Another tree goes in the same place, with the memory of this machine; and one that is none is said.
    let mut mine = oxhive_engine_tables::fdt::Node::new("");
    mine.cells("#address-cells", &[2]).cells("#size-cells", &[2]).texts("model", &["mine"]);
    let given = |file: Vec<u8>| Wanted { kernel: Some(Kernel { tree: Some(Arc::new(file)), ..kernel.clone() }), ..asked(&[], 1) };
    let own = made(&given(mine.tree()));
    let (at, bytes) = own.begins.last().unwrap();
    let has = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
    assert_eq!((*at, own.chance.len()), (tree, 0));
    assert!(has(b"mine\0") && has(b"memory@40000000\0") && has(b"console=ttyAMA0\0") && has(b"arm,psci-1.0\0") && !has(b"pl011"));
    assert!(VIRT[0].made(&given(b"no tree".to_vec())).is_err());
    let with = made(&Wanted { kernel: Some(kernel), firmware: Firmware::Given(Arc::new(vec![0; 8])), ..asked(&[("dtb-randomness", "off")], 1) });
    assert_eq!((with.processors[0].first, with.begins.len(), with.begins[0].0, with.chance.len()), (None, 1, MEMORY, 0));
}

#[test]
fn what_is_above_of_the_memory() {
    const M: u64 = 1 << 20;
    const ALL: [(u64, bool); 3] = [(64 * M, true), (256 * M, true), (512 * GIB, true)];
    let at = |end, bits, compact, regions| {
        let h = High::placed(end, bits, compact, regions);
        (h.config.first, h.memory.map(|m| m.first))
    };
    assert_eq!(at(MEMORY + 128 * M, 40, true, ALL), (0x40_1000_0000, Some(0x80_0000_0000)));
    // One that is off takes no room, but in the old ones.
    let two = [(64 * M, false), ALL[1], ALL[2]];
    assert_eq!((at(HIGH, 44, true, two).0, at(HIGH, 44, false, two).0), (HIGH, 0x40_1000_0000));
    // From the last byte that fits on, there is none.
    assert_eq!(at(HIGH + 1, 40, true, ALL), (0x40_5000_0000, Some(0x80_0000_0000)));
    assert_eq!(at(512 * GIB + 1, 40, true, ALL), (0x80_5000_0000, None));
    assert_eq!(at(MEMORY, 32, true, ALL), (map::PCI_CONFIG, None));
    assert_eq!(at(1 << 51, 52, true, [ALL[0], ALL[1], (1 << 63, true)]).1, None);
}

#[test]
fn each_version_is_made_and_the_old_ones_are_as_they_were() {
    assert!(VIRT[0].is("virt") && VIRT[0].is("virt-10.0") && !VIRT[1].is("virt"));
    for b in &VIRT {
        assert!(b.made(&asked(&[], 1)).is_ok(), "{}", b.name);
    }
    let config = |name: &str| {
        let made = version(name).made(&asked(&[], 1)).unwrap();
        made.machine.reset_all(Reset::On);
        [map::PCI_CONFIG, 0x40_1000_0000].map(|at| {
            let mut b = [0; 4];
            made.machine.door().read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b) == 0x0008_1b36
        })
    };
    assert_eq!([config("virt-2.12"), config("virt-3.0")], [[true, false], [false, true]]);
    let frequency = |name: &str, cpu: &str| {
        let made = version(name).made(&Wanted { cpu: Some(cpu.into()), ..asked(&[], 1) }).unwrap();
        made.processors[0].options.iter().find(|o| o.0 == "cntfrq").map(|o| o.1)
    };
    assert_eq!([frequency("virt", "max"), frequency("virt-9.0", "max"), frequency("virt", "cortex-a57")], [Some(1_000_000_000), Some(62_500_000), Some(62_500_000)]);
}

#[test]
fn what_makes_no_sense_is_refused() {
    let no = |words: &[(&str, &str)], cpus| VIRT[0].made(&asked(words, cpus)).err().map(|e| e.to_string()).unwrap_or_default();
    for (words, says) in [
        (("gic-version", "1"), "Invalid gic-version value"),
        (("gic-version", "host"), "requires KVM"),
        (("iommu", "x"), "Invalid iommu value"),
        (("highmem-mmio-size", "3G"), "not a power of 2"),
        (("highmem-mmio-size", "256G"), "lower value than the default"),
        (("highmem-mmio-size", "99999999999T"), "not a size"),
        (("highmem-mmio-size", "é"), "not a size"),
        (("x-oem-id", "1234567"), "bigger than 6 bytes"),
        (("x-oem-table-id", "123456789"), "bigger than 8 bytes"),
    ] {
        assert!(no(&[words], 1).contains(says), "{words:?}: {}", no(&[words], 1));
    }
    assert!(no(&[("highmem-mmio-size", "1T"), ("x-oem-id", "123456")], 8).is_empty());
    assert!(no(&[("gic-version", "2")], 9).contains("(8)") && no(&[("its", "off")], 9).is_empty());
    assert!(no(&[("gic-version", "4")], 1).contains("virtualization=on?") && no(&[], 9).contains("its=off"));
    assert!(no(&[("its", "off"), ("highmem-redists", "off")], 124).ends_with("(123)\nTry 'highmem-redists=on' for more CPUs"));
    let of = |program, cpu: &str, memory| VIRT[0].made(&Wanted { program, cpu: Some(cpu.into()), memory, ..asked(&[], 1) }).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(of("arm", "cortex-a57", GIB).contains("unable to find") && of("arm", "max", GIB).is_empty() && of("aarch64", "cortex-m3", GIB).contains("not supported"));
    let most = (1 << 40) - MEMORY;
    assert!(of("aarch64", "cortex-a53", most + GIB).contains("exceeds it by 1073741824 bytes"));
    let both = Wanted { firmware: Firmware::Given(Arc::new(vec![0; 8])), flashes: vec![Some(Contents { memory: Memory::default(), len: map::FLASH_SIZE, writable: true })], ..asked(&[], 1) };
    assert!(VIRT[0].made(&both).err().is_some_and(|e| e.to_string().contains("both options at once")));
}
