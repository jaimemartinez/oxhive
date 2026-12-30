// Own
use super::*;
use oxhive_engine_base::{Door, Ns, Options, Reset};

fn wanted(words: &[(&str, &str)], cpus: u32) -> Wanted {
    Wanted { program: "loongarch64", cpus, options: Options(words.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()), held: true, ..Wanted::default() }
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
    fn byte(&mut self, at: u64) -> u8 {
        let mut b = [0xee];
        self.door.read(Space::MEMORY, at, &mut b);
        b[0]
    }
    /// A register of the processor `n`.
    fn own(&mut self, n: u32, at: u32, value: u32) {
        self.door.write(iocsr::SPACE, iocsr::at(n, at), &value.to_le_bytes());
    }
    fn high(&self, processor: usize) -> Vec<u16> {
        let mut all: Vec<u16> = self.made.processors[processor].lines.iter().filter(|(slot, line, _)| slot.holds().0.get(usize::from(*line)) == Some(&true)).map(|l| l.2).collect();
        all.sort_unstable();
        all
    }
}

#[test]
fn each_thing_is_in_its_place() {
    let mut r = rig(&Wanted { memory: 512 << 20, ..wanted(&[], 2) });
    // The two pieces of memory, from their first byte to their last one, and nothing after them.
    for (at, stays) in [(0, true), (map::LOW - 4, true), (map::HIGH, true), (map::HIGH + (256 << 20) - 4, true), (map::HIGH + (256 << 20), false), (map::FLASH[0] - 4, false)] {
        r.set(at, 0x1234_5678);
        assert_eq!(r.get(at) == 0x1234_5678, stays, "{at:#x}");
    }
    // The controller of the bridge, the first bridge of PCI, the last bus and the one after it.
    assert_eq!([r.get(0x1000_0000), r.get(0x2000_0000), r.get(0x2000_0008)], [0x0700_0000, 0x0008_1b36, 0x0600_0000]);
    for n in 0..4 {
        assert_eq!(r.byte(0x1fe0_01e0 + 0x100 * n + 5), 0x60);
    }
    r.door.write(Space::MEMORY, 0x1e02_0008, &[0, 0]);
    assert_eq!(r.byte(0x1e02_0000), b'Q');
    for at in map::FLASH {
        r.set(at, 0x90_0090);
        assert_eq!([r.get(at), r.get(at + 4)], [0x89_0089, 0x18_0018]);
        r.set(at, 0xff_00ff);
        assert_eq!(r.get(at), 0);
    }
    assert_eq!(r.get(map::NOBODY), 0);
}

#[test]
fn the_tree_is_where_it_has_to_be() {
    let made = VIRT.made(&wanted(&[], 1)).unwrap();
    let (at, tree) = &made.begins[0];
    assert_eq!((*at, &tree[..4]), (0x10_0000, &[0xd0, 0x0d, 0xfe, 0xed][..]));
    let (chance, len) = made.chance[0];
    assert_eq!(&tree[(chance - at) as usize..][..len as usize], MARK);
    // With no room for it, there is none.
    let made = VIRT.made(&Wanted { memory: 1 << 20, ..wanted(&[], 1) }).unwrap();
    assert!(made.begins.is_empty() && made.chance.is_empty());
}

#[test]
fn an_interrupt_comes_to_its_processor() {
    let mut r = rig(&wanted(&[], 2));
    // The first serial port, input 2 of the bridge, to input 34 of the other one, that is of processor 1 by its output 1.
    r.door.write(Space::MEMORY, map::BRIDGE + 0x202, &[34]);
    r.set(map::BRIDGE + 0x20, !(1 << 2));
    r.own(0, 0x1604, 1 << 2);
    r.own(0, 0x14c0, 0x0200);
    r.own(0, 0x1c20, 2 << 16);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![]));
    r.door.write(Space::MEMORY, map::SERIAL + 1, &[2]);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![3]));
    r.door.write(Space::MEMORY, map::SERIAL + 1, &[0]);
    assert_eq!(r.high(1), []);
    // One processor calls the other one.
    r.own(1, 0x1004, 1 << 5);
    r.own(0, 0x1040, 1 << 16 | 5);
    assert_eq!((r.high(0), r.high(1)), (vec![], vec![enters::BETWEEN]));
}

#[test]
fn a_card_sends_its_message() {
    let mut r = rig(&wanted(&[], 1));
    let options = Options(vec![("messages".into(), "1".into())]);
    r.made.buses.as_mut().unwrap().add("card", &oxhive_engine_pci::sample::KIND, options).unwrap();
    r.made.machine.reset_all(Reset::On);
    let card = map::PCI_CONFIG + (1 << 15);
    assert_eq!(r.get(card), 0x10ff_1af4);
    let mut cap = r.get(card + 0x34) & 0xff;
    while r.get(card + u64::from(cap)) & 0xff != 5 {
        cap = r.get(card + u64::from(cap)) >> 8 & 0xff;
        assert_ne!(cap, 0);
    }
    let msi = card + u64::from(cap);
    r.own(0, 0x1604, 1 << 8);
    r.set(card + 0x10, 0x4000_0000);
    r.set(card + 4, 0x406);
    r.set(msi + 4, map::MESSAGES as u32);
    r.set(msi + 8, 0);
    r.set(msi + 12, 40);
    let old = r.get(msi);
    r.set(msi, old | 1 << 16);
    r.set(0x100, 77);
    r.set(0x4000_0004, 0x100);
    r.made.machine.step(Ns(5000)).unwrap();
    assert_eq!((r.get(0x4000_0000), r.high(0)), (77, vec![enters::OUTSIDE]));
}

#[test]
fn the_machine_is_turned_off_and_the_button_is_told() {
    let mut r = rig(&wanted(&[], 3));
    let ged = r.made.things.iter().find(|t| t.kind == "acpi-ged").and_then(|t| t.slot.clone()).unwrap();
    r.made.machine.set_line(&ged, acpi_ged::enters::BUTTON, true);
    assert_eq!((r.get(map::EVENTS), r.get(map::EVENTS)), (2, 0));
    // The third processor is there, and there is no fourth one.
    for (n, there) in [(2, 1), (3, 0)] {
        r.set(map::PROCESSORS, n);
        assert_eq!(r.byte(map::PROCESSORS + 4), there);
    }
}

#[test]
fn what_makes_no_sense_is_refused() {
    let no = |w: Wanted| VIRT.made(&w).err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(no(wanted(&[], 257)), "Invalid SMP CPUs 257. The max CPUs supported by machine 'virt' is 256");
    assert!(no(wanted(&[("acpi", "perhaps")], 1)).contains("acpi"));
    assert!(no(Wanted { memory: u64::MAX, ..wanted(&[], 1) }).contains("memory"));
    let flash = |len: u64| {
        let memory = Memory::new(vec![Part { start: 0, len: len.max(4096), file: None, read_only: false }]).unwrap();
        no(Wanted { flashes: vec![Some(Contents { memory, len, writable: true })], ..wanted(&[], 1) })
    };
    // As long as its drive: of whole sectors, and no longer than its place.
    assert_eq!([flash(256 << 10), flash(16 << 20)], ["", ""]);
    assert!([0, 4096, (256 << 10) + 1, 17 << 20].into_iter().all(|len| flash(len).contains("requires")));
}

#[test]
fn as_many_processors_as_there_can_be() {
    let mut r = rig(&wanted(&[("v-eiointc", "on")], 256));
    r.own(255, 0x1004, 1);
    r.own(0, 0x1040, 255 << 16);
    assert_eq!(r.high(255), [enters::BETWEEN]);
}

#[test]
fn the_firmware_is_where_the_processors_begin() {
    let bios = |len: usize| Wanted { firmware: Firmware::Given(Arc::new(vec![0x5a; len])), ..wanted(&[], 1) };
    let mut r = rig(&bios(6));
    assert_eq!((r.get(START), r.get(START + 4), r.made.flashes.len()), (0x5a5a_5a5a, 0x5a5a, 0));
    assert!(VIRT.made(&bios((16 << 20) + 1)).is_err());
    let memory = Memory::new(vec![Part { start: 0, len: 256 << 10, file: None, read_only: false }]).unwrap();
    let both = Wanted { flashes: vec![Some(Contents { memory, len: 256 << 10, writable: true })], ..bios(6) };
    assert!(VIRT.made(&both).err().unwrap().to_string().contains("cannot use both"));
}
