// Own
use super::*;

fn setup() -> Setup {
    let mut s = Setup::default();
    s.files.insert("etc/vmcoreinfo".into(), Item::Writable(vec![0; 16]));
    s.files.insert("a".into(), Item::bytes(*b"letters"));
    s.number(key::LOCAL | 3, *b"local");
    s.later = Some(Later { files: vec![("b".into(), 8), ("c".into(), 3)], make: Arc::new(|| vec![vec![1, 0, 2, 0], vec![5; 9]]) });
    s
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<FwCfg>(&Setup::default());
    trial::laws::<FwCfg>(&setup());
    trial::laws::<FwCfg>(&Setup { dma: false, ..setup() });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<FwCfg>(&setup(), &[include_str!("states/1.hex"), include_str!("states/2.hex")]);
}

struct Pc {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}

fn pc(setup: Setup) -> Pc {
    let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("fw_cfg", Made::of::<FwCfg>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x510)));
    if slot.shape().areas.len() > 1 {
        machine.place(&slot, 1, Some((Space::PORTS, 0x514)));
    }
    machine.reset(&slot, Reset::On);
    let door = machine.door();
    Pc { machine, slot, door }
}

impl Pc {
    fn choose(&mut self, key: u16) {
        self.door.write(Space::PORTS, 0x510, &key.to_le_bytes());
    }
    fn letters(&mut self, n: usize) -> Vec<u8> {
        let mut out = vec![0; n];
        out.chunks_mut(1).for_each(|b| self.door.read(Space::PORTS, 0x511, b));
        out
    }
    /// What it answers.
    fn order(&mut self, control: u32, len: u32, at: u64) -> u32 {
        let m = self.machine.memory();
        m.write(0x100, &[&control.to_be_bytes()[..], &len.to_be_bytes(), &at.to_be_bytes()].concat()).unwrap();
        self.door.write(Space::PORTS, 0x514, &0u32.to_be_bytes());
        self.door.write(Space::PORTS, 0x518, &0x100u32.to_be_bytes());
        u32::from_be(m.load_u32(0x100).unwrap())
    }
    fn bytes(&self, at: u64, n: usize) -> Vec<u8> {
        let mut out = vec![0; n];
        self.machine.memory().read(at, &mut out).unwrap();
        out
    }
}

#[test]
fn letter_by_letter() {
    let mut p = pc(setup());
    assert_eq!(p.letters(6), b"QEMU\0\0", "the signature is chosen at the beginning");
    p.choose(key::ID);
    assert_eq!(p.letters(4), [3, 0, 0, 0]);
    p.choose(key::LOCAL | 3);
    assert_eq!(p.letters(5), b"local");
    for nothing in [3, 0x3f, 0x40, 0xffff] {
        p.choose(nothing);
        assert_eq!(p.letters(3), [0; 3], "{nothing:#x}");
    }
    // The bit that was for writing means nothing, and to write does nothing.
    p.choose(0x4000);
    p.door.write(Space::PORTS, 0x511, b"x");
    assert_eq!(p.letters(4), b"QEMU");
    let mut signature = [0; 4];
    p.door.read(Space::PORTS, 0x514, &mut signature);
    assert_eq!(&signature, b"QEMU");
    p.door.read(Space::PORTS, 0x518, &mut signature);
    assert_eq!(&signature, b" CFG");
}

#[test]
fn the_directory_goes_by_name() {
    let mut p = pc(setup());
    p.choose(key::DIRECTORY);
    let d = p.letters(4 + 64 * 0x20);
    assert_eq!(&d[..4], [0, 0, 0, 5]);
    let one = |n: usize| (&d[4 + 64 * n..][..4], &d[8 + 64 * n..][..4], std::str::from_utf8(&d[12 + 64 * n..][..56]).unwrap().trim_end_matches('\0'));
    assert_eq!(one(0), (&[0, 0, 0, 7][..], &[0, 0x20, 0, 0][..], "a"));
    assert_eq!(one(1), (&[0, 0, 0, 8][..], &[0, 0x21, 0, 0][..], "b"));
    assert_eq!(one(2), (&[0, 0, 0, 3][..], &[0, 0x22, 0, 0][..], "c"));
    assert_eq!(one(3), (&[0, 0, 0, 4][..], &[0, 0x23, 0, 0][..], "etc/boot-fail-wait"));
    assert_eq!(one(4), (&[0, 0, 0, 16][..], &[0, 0x24, 0, 0][..], "etc/vmcoreinfo"));
}

#[test]
fn all_at_once() {
    use order::*;
    let mut p = pc(setup());
    p.machine.memory().write(0x200, &[9; 12]).unwrap();
    // Chosen and read in one order, with zeros after its end.
    assert_eq!(p.order(0x20 << 16 | SELECT | READ, 10, 0x200), 0);
    assert_eq!(p.bytes(0x200, 12), b"letters\0\0\0\x09\x09");
    assert_eq!(p.order(0x20 << 16 | SELECT, 0, 0), 0);
    assert_eq!(p.order(SKIP, 3, 0), 0);
    assert_eq!(p.order(READ, 4, 0x300), 0);
    assert_eq!(p.bytes(0x300, 4), b"ters");
    // Where there is no memory, and what it asks where there is none.
    assert_eq!(p.order(0x20 << 16 | SELECT | READ, 10, (1 << 20) - 5), FAILED);
    assert_eq!(p.order(0x20 << 16 | SELECT | READ, 10, u64::MAX - 5), FAILED);
    p.door.write(Space::PORTS, 0x518, &0xfff0_0000u32.to_be_bytes());
    // The longest one ends.
    assert_eq!(p.order(0x20 << 16 | SELECT | READ, u32::MAX, 0x1000), FAILED);
    assert_eq!(p.order(0x20 << 16 | SELECT | SKIP, u32::MAX, 0), 0);
}

#[test]
fn what_it_writes_stays() {
    use order::*;
    let mut p = pc(setup());
    p.machine.memory().write(0x200, b"0123456789abcdef").unwrap();
    assert_eq!(p.order(0x24 << 16 | SELECT | WRITE, 16, 0x200), 0);
    assert_eq!(p.order(0x24 << 16 | SELECT | WRITE, 17, 0x200), FAILED, "more than there is");
    assert_eq!(p.order(0x20 << 16 | SELECT | WRITE, 1, 0x200), FAILED, "this one is not written");
    p.choose(0x24);
    assert_eq!(p.letters(16), b"0123456789abcdef");
    // It goes to another engine, and not to one with other items.
    let state = p.machine.take();
    let mut other = pc(setup());
    other.machine.put(&state).unwrap();
    other.choose(0x24);
    assert_eq!(other.letters(16), b"0123456789abcdef");
    assert!(pc(Setup::default()).machine.put(&state).is_err());
    other.machine.reset(&other.slot, Reset::Machine);
    other.choose(0x24);
    assert_eq!(other.letters(16), [0; 16]);
}

#[test]
fn what_makes_no_sense_is_refused() {
    let no = |change: fn(&mut Setup)| {
        let mut s = setup();
        change(&mut s);
        FwCfg::new(s).is_err()
    };
    assert!(!no(|_| ()));
    assert!(no(|s| s.slots = 0xf) && no(|s| s.slots = 0x3fe1) && !no(|s| s.slots = 0x3fe0));
    assert!(no(|s| s.number(0x40, [0])) && no(|s| s.number(0x20, [0])) && no(|s| s.number(0x4003, [0])));
    assert!(no(|s| drop(s.files.insert("x".repeat(56), Item::bytes([0])))) && !no(|s| drop(s.files.insert("x".repeat(55), Item::bytes([0])))));
    assert!(no(|s| (0..0x20).for_each(|n| drop(s.files.insert(n.to_string(), Item::bytes([0]))))));
    assert!(no(|s| drop(s.files.insert("big".into(), Item::Writable(vec![0; 5000])))));
}

#[test]
fn some_files_are_made_when_they_are_asked_for() {
    use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
    let times = Arc::new(AtomicU8::new(0));
    let its = times.clone();
    let mut s = setup();
    s.later = Some(Later { files: vec![("b".into(), 4)], make: Arc::new(move || vec![vec![its.fetch_add(1, SeqCst) + 7, 1]]) });
    // By their names: a, b, etc/boot-fail-wait, etc/vmcoreinfo.
    let mut p = pc(s);
    p.choose(key::DIRECTORY);
    let all = p.letters(4 + 64 * 4);
    assert_eq!((all[3], &all[4 + 64..4 + 64 + 9], times.load(SeqCst)), (4, &[0, 0, 0, 4, 0, 0x21, 0, 0, b'b'][..], 0));
    for _ in 0..2 {
        p.choose(0x21);
        assert_eq!((p.letters(6), times.load(SeqCst)), (vec![7, 1, 0, 0, 0, 0], 1));
    }
    p.machine.reset(&p.slot, Reset::Machine);
    p.choose(0x21);
    assert_eq!(p.letters(2), [8, 1]);
}

type Heard = Arc<std::sync::Mutex<Vec<(u16, Vec<u8>)>>>;
struct Ears(Heard);
impl Outside for Ears {
    fn ask(&mut self, _: Token, _: Request) -> Option<Answer> {
        None
    }
    fn forget(&mut self, _: Token) {}
    fn tell(&mut self, what: Tell) {
        let Tell::Item { key, bytes } = what else { panic!("{what:?}") };
        self.0.lock().unwrap().push((key, bytes.into_vec()));
    }
}

#[test]
fn whoever_is_outside_hears_what_is_written() {
    use order::*;
    // It gets another number when there are others before it.
    assert_eq!((setup().key_of("etc/vmcoreinfo"), setup().key_of("a"), setup().key_of("none")), (Some(0x24), Some(0x20), None));
    let listened = |p: &Pc| {
        let heard = Heard::default();
        let ears = Box::new(Ears(heard.clone()));
        p.machine.set_outside(&p.slot, |_| ears);
        heard
    };
    let mut p = pc(setup());
    let heard = listened(&p);
    let said = |h: &Heard| std::mem::take(&mut *h.lock().unwrap());
    p.machine.memory().write(0x200, b"0123456789abcdef").unwrap();
    assert_eq!(p.order(0x24 << 16 | SELECT | WRITE, 16, 0x200), 0);
    assert_eq!(said(&heard), [(0x24, b"0123456789abcdef".to_vec())]);
    // Only a part of it: all of it is said, with what there was.
    assert_eq!(p.order(0x24 << 16 | SELECT | SKIP, 14, 0), 0);
    assert_eq!(p.order(WRITE, 2, 0x200), 0);
    let now = b"0123456789abcd01".to_vec();
    assert_eq!(said(&heard), [(0x24, now.clone())]);
    // What changes nothing is not said: too long, out of the memory, of length 0, of one that is not written, and to read.
    assert_eq!(p.order(0x24 << 16 | SELECT | WRITE, 17, 0x200), FAILED);
    assert_eq!(p.order(0x24 << 16 | SELECT | WRITE, 16, (1 << 20) - 15), FAILED);
    assert_eq!(p.order(0x24 << 16 | SELECT | WRITE, 0, 0x200), 0);
    assert_eq!(p.order(0x20 << 16 | SELECT | WRITE, 1, 0x200), FAILED);
    assert_eq!(p.order(0x24 << 16 | SELECT | READ, 16, 0x400), 0);
    assert_eq!(p.bytes(0x400, 16), now);
    assert_eq!(said(&heard), []);
    // Where it goes on it is heard again, and when it starts again too.
    let state = p.machine.take();
    let other = pc(setup());
    let there = listened(&other);
    said(&there);
    other.machine.put(&state).unwrap();
    assert_eq!(said(&there).last(), Some(&(0x24, now)));
    other.machine.reset(&other.slot, Reset::Machine);
    assert_eq!(said(&there).last(), Some(&(0x24, vec![0; 16])));
}
