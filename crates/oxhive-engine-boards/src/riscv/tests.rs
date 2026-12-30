// Own
use super::*;
use crate::board::Contents;
use oxhive_engine_base::{Door, Memory, Ns, Reset};
use oxhive_engine_chips::imsic::files;

fn asked(words: &[(&str, &str)], program: &'static str, cpus: u32) -> Wanted {
    Wanted { program, cpus, options: Options(words.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()), held: true, ..Wanted::default() }
}
struct Rig {
    made: board::Made,
    door: Door,
}
fn rig(w: &Wanted) -> Rig {
    let made = VIRT.made(w).unwrap();
    made.machine.reset_all(Reset::On);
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
    /// The interrupts that are high in a processor.
    fn high(&self, processor: usize) -> Vec<u16> {
        let mut all: Vec<u16> = self.made.processors[processor].lines.iter().filter(|(slot, line, _)| slot.holds().0.get(usize::from(*line)) == Some(&true)).map(|l| l.2).collect();
        all.sort_unstable();
        all
    }
    /// The clock calls: its interrupt is number 11.
    fn call(&mut self, on: bool) {
        self.set(map::CLOCK + 0x10, 1);
        self.set(map::CLOCK + 0x1c, 1);
        if on {
            self.set(map::CLOCK + 0x0c, 0);
            self.set(map::CLOCK + 0x08, 0);
        }
    }
    /// A register of the files of a processor.
    fn own(&mut self, hart: u64, supervisor: u64, file: u64, register: u64, value: u64) {
        let at = hart << registers::HART | supervisor * registers::SUPERVISOR | file << files::FILE | register << files::REGISTER;
        self.door.write(registers::SPACE, at, &value.to_le_bytes());
    }
}
const TESTS: &[(&str, &str)] = &[("aclint", "on"), ("aia", "aplic-imsic")];

#[test]
fn each_thing_is_in_its_place() {
    for program in ["riscv32", "riscv64"] {
        for how in [&[][..], &[("aclint", "on")], &[("aia", "aplic")], &[("aia", "aplic-imsic"), ("aia-guests", "3")], TESTS] {
            let mut r = rig(&asked(how, program, 3));
            // Nobody in each of the eight places, the first bridge, the serial port that waits, and fw_cfg.
            for n in 0..8 {
                assert_eq!([0, 4, 8, 12].map(|at| r.get(0x1000_1000 + 0x1000 * n + at)), [0x7472_6976, 1, 0, 0x554d_4551]);
            }
            assert_eq!([r.get(0x3000_0000), r.get(0x3000_0008), r.get(0x3010_0000)], [0x0008_1b36, 0x0600_0000, u32::MAX], "{how:?}");
            let mut b = [0; 1];
            r.door.read(Space::MEMORY, 0x1000_0005, &mut b);
            assert_eq!(b, [0x60]);
            r.door.write(Space::MEMORY, 0x1010_0008, &[0, 0]);
            r.door.read(Space::MEMORY, 0x1010_0000, &mut b);
            assert_eq!(b, *b"Q");
            // The memory from its first byte to its last one; the ROM and the flashes are only read as such.
            let end = 0x8000_0000 + (128 << 20);
            for (at, stays) in [(0x8000_0000, true), (end - 4, true), (end, false), (0x1000, false), (0x2000_0000 - 4, false)] {
                r.set(at, 0x1234_5678);
                assert_eq!(r.get(at) == 0x1234_5678, stays, "{at:#x}");
            }
            for at in [0x2000_0000, 0x2200_0000] {
                r.set(at, 0x90_0090);
                assert_eq!([r.get(at), r.get(at + 4)], [0x89_0089, 0x18_0018]);
                r.set(at, 0xff_00ff);
                assert_eq!(r.get(at), 0);
            }
        }
    }
}

#[test]
fn what_makes_no_sense_is_refused() {
    let no = |o: &[(&str, &str)]| VIRT.made(&asked(o, "riscv64", 1)).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(no(&[("aia", "plic")]).starts_with("Invalid AIA interrupt controller type"));
    assert!(no(&[("aia", "aplic-imsic"), ("aia-guests", "8")]).starts_with("Invalid number of AIA IMSIC guests"));
    assert!(VIRT.made(&asked(&[], "riscv64", 513)).is_err());
    let short = Contents { memory: Memory::default(), len: 4096, writable: true };
    assert!(VIRT.made(&Wanted { flashes: vec![Some(short)], ..asked(&[], "riscv64", 1) }).is_err());
}

#[test]
fn an_interrupt_comes_to_its_processor_by_the_plic() {
    let mut r = rig(&asked(&[], "riscv64", 2));
    r.set(0xc00_0000 + 4 * 11, 1);
    // Processor 1, supervisor: the fourth context.
    r.set(0xc00_2000 + 3 * 0x80, 1 << 11);
    r.call(true);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![9]));
    assert_eq!(r.get(0xc20_3004), 11);
    assert_eq!(r.high(1), []);
    r.call(false);
    r.set(0xc20_3004, 11);
    assert_eq!((r.high(1), r.get(0xc20_3004)), (vec![], 0));
}

#[test]
fn what_one_domain_gives_the_other_one_has() {
    let mut r = rig(&asked(&[("aia", "aplic")], "riscv64", 1));
    let (above, below) = (0xc00_0000, 0xd00_0000);
    // Source 11 is given away; there it is of level and high, of priority 1, for processor 0.
    r.set(above + 4 * 11, 1 << 10);
    r.set(below + 4 * 11, 6);
    r.set(below + 0x3004 + 4 * 10, 1);
    r.set(below + 0x1edc, 11);
    r.set(below + 0x4000, 1);
    r.set(below, 1 << 8);
    assert_eq!(r.high(0), []);
    r.call(true);
    assert_eq!(r.high(0), [9]);
    assert_eq!(r.get(below + 0x4018), 11 << 16 | 1);
    r.call(false);
    assert_eq!(r.high(0), []);
}

#[test]
fn messages_come_from_the_wires_and_from_the_cards() {
    let mut r = rig(&asked(&[("aia", "aplic-imsic"), ("aia-guests", "2")], "riscv64", 3));
    for file in 0..3 {
        r.own(2, 1, file, files::ENABLED, 1 << 40 | 1 << 41);
        r.own(2, 1, file, files::DELIVERY, 1);
    }
    // Written by a processor: guest 2 of processor 2. Each one has four pages, one of them of nobody.
    r.set(0x2800_0000 + 2 * 0x4000 + 0x2000, 40);
    assert_eq!((r.high(1), r.high(2)), (vec![], vec![66]));
    r.set(0x2800_0000 + 2 * 0x4000 + 0x3000, 40);
    assert_eq!(r.high(2), [66]);
    // By a card.
    let options = Options(vec![("messages".into(), "1".into())]);
    r.made.buses.as_mut().unwrap().add("card", &oxhive_engine_pci::sample::KIND, options).unwrap();
    r.made.machine.reset_all(Reset::On);
    r.own(2, 1, 0, files::ENABLED, 1 << 41);
    r.own(2, 1, 0, files::DELIVERY, 1);
    let card = 0x3000_0000 + (1 << 15);
    assert_eq!(r.get(card), 0x10ff_1af4);
    let mut cap = r.get(card + 0x34) & 0xff;
    while r.get(card + u64::from(cap)) & 0xff != 5 {
        cap = r.get(card + u64::from(cap)) >> 8 & 0xff;
        assert_ne!(cap, 0);
    }
    let msi = card + u64::from(cap);
    // Address 0 is as good as any other for its registers.
    r.set(card + 0x10, 0x4000_0000);
    r.set(card + 4, 0x406);
    r.set(msi + 4, 0x2800_8000);
    r.set(msi + 8, 0);
    r.set(msi + 12, 41);
    let old = r.get(msi);
    r.set(msi, old | 1 << 16);
    r.set(0x8000_0100, 77);
    r.set(0x4000_0004, 0x8000_0100);
    r.made.machine.step(Ns(5000)).unwrap();
    assert_eq!((r.get(0x4000_0000), r.high(2)), (77, vec![9]));
}

#[test]
fn the_timers_and_the_software_interrupts() {
    let mut r = rig(&asked(&[("aclint", "on")], "riscv64", 2));
    r.set(0x200_0004, 1);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![3]));
    r.set(0x200_0004, 0);
    assert_eq!((r.high(1), r.get(0x2f0_0004)), (vec![], 0));
    // The highest one that there is, but for one: the one of the other processor is of now.
    r.door.write(Space::MEMORY, 0x200_4000, &(u64::MAX - 1).to_le_bytes());
    r.door.write(Space::MEMORY, 0x200_4008, &5u64.to_le_bytes());
    r.made.machine.step(Ns(1000)).unwrap();
    assert_eq!((r.high(0), r.high(1), r.get(0x200_bff8)), (vec![], vec![7], 10));
    // Without them, the timer is where they were.
    let mut r = rig(&asked(TESTS, "riscv64", 2));
    r.door.write(Space::MEMORY, 0x200_0008, &5u64.to_le_bytes());
    r.made.machine.step(Ns(1000)).unwrap();
    assert_eq!((r.high(1), r.get(0x200_7ff8)), (vec![7], 10));
}

#[test]
fn who_is_put_in_a_place_is_seen_there() {
    let mut r = rig(&asked(&[], "riscv64", 1));
    let kind = &oxhive_engine_pci::sample::KIND;
    let buses = r.made.buses.as_mut().unwrap();
    let at = |addr: &str| Options(vec![("addr".into(), addr.into())]);
    // The bridge is in the first place.
    assert!(buses.add("zero", kind, at("0")).is_err());
    assert!(buses.add("two", kind, at("2")).is_ok() && buses.add("again", kind, at("2")).is_err());
    assert!(buses.add("free", kind, Options::default()).is_ok());
    r.made.machine.reset_all(Reset::On);
    assert_eq!([1, 2, 3].map(|d| r.get(0x3000_0000 + (d << 15))), [0x10ff_1af4, 0x10ff_1af4, u32::MAX]);
}

#[test]
fn a_flash_has_its_drive() {
    let memory = Memory::new(vec![Part { start: 0, len: 32 << 20, file: None, read_only: false }]).unwrap();
    memory.write(0x100, b"program!").unwrap();
    let flashes = vec![None, Some(Contents { memory, len: 32 << 20, writable: true })];
    let mut r = rig(&Wanted { flashes, ..asked(&[], "riscv64", 1) });
    assert_eq!((r.get(0x2200_0100), r.get(0x2000_0100), r.made.flashes.len()), (u32::from_le_bytes(*b"prog"), 0, 1));
}

#[test]
fn a_kernel_starts_with_its_tree() {
    use oxhive_engine_boot::given::Kernel;
    let file = |bytes: &[u8]| -> oxhive_engine_boot::given::Shared { Arc::new(bytes.to_vec()) };
    let kernel = Kernel { kernel: file(b"the kernel"), disk: Some(file(b"the disk")), line: "quiet".into(), tree: None, shim: None };
    let w = Wanted { kernel: Some(kernel), firmware: board::Firmware::Given(file(b"the firmware")), ..asked(&[], "riscv64", 2) };
    let mut r = rig(&w);
    for (at, bytes) in &r.made.begins {
        r.made.machine.memory_of(Space::MEMORY).write(*at, bytes).unwrap();
    }
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().unwrap());
    // The firmware, the kernel 2 MiB after it, its disk in the middle of the memory, and the tree at the end.
    let tree = 0x87e0_0000;
    assert_eq!([0x8000_0000, 0x8020_0000, 0x8420_0000, tree].map(|at| r.get(at)), [word(b"the "), word(b"the "), word(b"the "), 0xedfe_0dd0]);
    // What the first instructions load: the tree, the firmware, and the kernel for it.
    assert_eq!([0x1020, 0x1028, 0x1030, 0x1040].map(|at| r.get(at)), [tree as u32, 0x8000_0000, 0x4942_534f, 0x8020_0000]);
    assert_eq!((r.made.chance.len(), r.made.chance[0].1), (1, 32));
    let mut b = [0; 32];
    r.made.machine.memory_of(Space::MEMORY).read(r.made.chance[0].0, &mut b).unwrap();
    assert_eq!(&b, MARK);
    // Without anything it is made too, and a model that is not there is refused.
    assert_eq!(rig(&asked(&[], "riscv32", 1)).get(0x1028), 0x8000_0000);
    assert!(VIRT.made(&Wanted { cpu: Some("veyron-v1".into()), ..asked(&[], "riscv64", 1) }).is_err());
}
