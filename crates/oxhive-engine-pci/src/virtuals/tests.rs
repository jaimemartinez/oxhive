// Own
use crate::{About, Bar, Bus, Cap, Cx, Extended, Function, Link, Pci, Seat, Virtuals, Wide, regs};
use oxhive_engine_base::*;
use std::sync::{Arc, Mutex};

state! {
    /// One with virtual functions. Each has a number; when it is written, the function reads there in the memory for it, and says it.
    pub struct ManyState: "pci-many", version 1 {
        numbers: [u32; 3],
        on: u16,
        /// Where its BAR was the last time that it was told.
        placed: Option<u64>,
    }
}
struct Many(ManyState);

const NEW: ManyState = ManyState { numbers: [0; 3], on: 0, placed: None };
fn registers() -> Area {
    Area::new("many", 0x4000).works(Size::Four, Size::Four)
}

fn one(bars: Vec<Bar>, caps: Vec<Cap>) -> About {
    let ari = Extended { id: 0x0e, version: 1, at: 0x100, bytes: vec![0; 4], mask: vec![], clears: vec![] };
    About { vendor: 0x1af4, device: 0x10fe, class: 0x02_00_00, bars, caps, express: true, extended: vec![ari], ..About::default() }
}
fn virtuals() -> Virtuals {
    let express = Cap::Express { at: Some(0xa0), version: 2, resets: true, link: 0 };
    let table = Bar { number: 3, wide: Wide::Prefetch64, size: 0x4000, parts: vec![] };
    let msix = Cap::Msix { at: Some(0x70), count: 3, table: (3, 0), pending: (3, 0x2000) };
    Virtuals { at: 0x160, count: 3, offset: 0x80, stride: 2, device: 0x10fd, about: Box::new(one(vec![Bar::new(0, Wide::Prefetch64, registers()), table], vec![express, msix])) }
}

impl Function for Many {
    const NAME: &'static str = "pci-many";
    type Setup = ();
    type State = ManyState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Many(NEW))
    }
    fn about(&self, _: &Seat) -> About {
        About { virtuals: Some(virtuals()), ..one(vec![Bar::new(0, Wide::Memory, registers())], vec![Cap::Express { at: Some(0xa0), version: 2, resets: true, link: 0 }]) }
    }
    fn state(&mut self) -> &mut ManyState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.0 = NEW;
    }
    fn placed(&mut self, cx: &mut Cx) {
        self.0.placed = cx.bar(0).map(|(_, at)| at);
        let window = |at| Window { space: Bus::ROOT.memory(), at, len: 0x1000, rank: 2, shows: (Space(9), 0), read_only: false, written: None };
        cx.window(0, self.0.placed.map(window));
    }
    fn virtuals(&mut self, on: u16, cx: &mut Cx) {
        assert_eq!(on, cx.virtuals());
        self.0 = ManyState { on, placed: self.0.placed, ..NEW };
    }
    fn virtual_reset(&mut self, n: u16, _: &mut Cx) {
        self.0.numbers[usize::from(n)] = 0;
    }
    fn virtual_read(&mut self, n: u16, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.0.numbers[usize::from(n)].into()
    }
    fn virtual_write(&mut self, n: u16, _: Place, _: Size, value: u64, cx: &mut Cx) {
        let mut bytes = [0xff; 4];
        let _ = cx.virtual_memory(n).and_then(|m| m.read(value & 0xffff, &mut bytes));
        self.0.numbers[usize::from(n)] = u32::from_le_bytes(bytes);
        cx.virtual_message(n, 1);
    }
}

const SEAT: Seat = Seat { link: Link::Port, ..Seat::new(Bus::ROOT, 0, 0) };
const CAP: u64 = 0x160;
const CONTROL: u64 = CAP + 8;
const NUMBER: u64 = CAP + 0x10;
const PAGE: u64 = CAP + 0x20;
const FIRST: u64 = 0x80;
const AT: u64 = 0x10_0000_0000;
const TABLES: u64 = 0x11_0000_0000;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Many>>(&(SEAT, ()));
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    sent: Arc<Mutex<Vec<(u64, u32)>>>,
}

fn bench() -> Bench {
    let memory = Memory::new(vec![Part { start: 0, len: 0x10000, file: None, read_only: false }]).unwrap();
    memory.write(0x100, &7u32.to_le_bytes()).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("s", Made::of::<Pci<Many>>((SEAT, ())).unwrap()).unwrap();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let to = sent.clone();
    machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    machine.reset(&slot, Reset::On);
    Bench { door: machine.door(), machine, slot, sent }
}

impl Bench {
    fn read(&mut self, space: Space, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(space, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn config(&mut self, function: u64, at: u64) -> u32 {
        self.read(Bus::ROOT.config(), function << 12 | at)
    }
    fn set_config(&mut self, function: u64, at: u64, bytes: &[u8]) {
        self.door.write(Bus::ROOT.config(), function << 12 | at, bytes);
    }
    fn get(&mut self, at: u64) -> u32 {
        self.read(Bus::ROOT.memory(), at)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Bus::ROOT.memory(), at, &value.to_le_bytes());
    }
    fn place(&mut self) {
        self.set_config(0, CAP + 0x24, &(AT as u32).to_le_bytes());
        self.set_config(0, CAP + 0x28, &((AT >> 32) as u32).to_le_bytes());
        self.set_config(0, CAP + 0x30, &(TABLES as u32).to_le_bytes());
        self.set_config(0, CAP + 0x34, &((TABLES >> 32) as u32).to_le_bytes());
    }
    fn turn_on(&mut self, number: u16) {
        self.set_config(0, NUMBER, &number.to_le_bytes());
        self.set_config(0, CONTROL, &9u16.to_le_bytes());
    }
    fn sent(&self) -> Vec<(u64, u32)> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

#[test]
fn what_its_capability_says() {
    let mut b = bench();
    assert_eq!(b.config(0, 0x100) >> 20, CAP as u32);
    let said = [0, 4, 8, 0x0c, 0x10, 0x14, 0x18, 0x1c, 0x20, 0x24, 0x30].map(|at| b.config(0, CAP + at));
    assert_eq!(said, [0x0001_0010, 0, 0, 0x0003_0003, 0, 0x0002_0080, 0x10fd_0000, 0x553, 1, 0x0c, 0x0c]);
    for at in (4..0x40).step_by(4) {
        b.set_config(0, CAP + at, &[if at == 8 { 0 } else { 0xff }; 4]);
    }
    let said = [4, 8, 0x0c, 0x10, 0x14, 0x18, 0x1c, 0x20].map(|at| b.config(0, CAP + at));
    assert_eq!(said, [0, 0, 0x0003_0003, 0xffff, 0x0002_0080, 0x10fd_0000, 0x553, 0x553]);
    assert_eq!([0x24, 0x28, 0x2c, 0x30, 0x34, 0x38].map(|at| b.config(0, CAP + at)), [0xffff_c00c, u32::MAX, 0, 0xffff_c00c, u32::MAX, 0]);
}

#[test]
fn they_are_there_when_the_guest_turns_them_on() {
    let mut b = bench();
    b.place();
    assert_eq!((b.config(FIRST, 0x70), b.get(AT)), (0, 0));
    // More than there are.
    b.turn_on(4);
    assert_eq!((b.config(0, CONTROL), b.config(FIRST, 0x70)), (8, 0));
    b.turn_on(2);
    // The number is closed, and the guest finds what they are in the capability.
    b.set_config(0, NUMBER, &3u16.to_le_bytes());
    assert_eq!(b.config(0, NUMBER) & 0xffff, 2);
    assert_eq!((b.config(FIRST, 0), b.config(FIRST + 2, 0), b.config(FIRST + 4, 0x70)), (u32::MAX, u32::MAX, 0));
    assert_eq!((b.config(FIRST, 0x70), b.config(FIRST + 1, 0x70)), (0x0002_a011, 0));
    b.set_config(FIRST, regs::BARS as u64, &[0xff; 4]);
    b.set_config(FIRST, regs::COMMAND as u64, &[0xff; 2]);
    assert_eq!((b.config(FIRST, regs::BARS as u64), b.config(FIRST, regs::COMMAND as u64) & 0xffff), (0, 4));
    // Each BAR after the one before. The first one is master of the bus, and the second one is not.
    b.set(AT, 0x100);
    b.set(AT + 0x4000, 0x100);
    assert_eq!((b.get(AT), b.get(AT + 0x4000), b.get(AT + 0x8000)), (7, u32::MAX, 0));
    b.set_config(0, CONTROL, &1u16.to_le_bytes());
    assert_eq!(b.get(AT), 0);
    // Off and on again, they have just begun.
    b.set_config(0, CONTROL, &0u16.to_le_bytes());
    assert_eq!(b.config(FIRST, 0x70), 0);
    b.set_config(0, CONTROL, &9u16.to_le_bytes());
    assert_eq!((b.get(AT), b.config(FIRST, regs::COMMAND as u64) & 0xffff), (0, 0));
}

#[test]
fn no_bar_is_smaller_than_the_page() {
    let mut b = bench();
    b.place();
    b.set_config(0, PAGE, &0x10u32.to_le_bytes());
    b.turn_on(2);
    b.set_config(FIRST + 2, regs::COMMAND as u64, &[4, 0]);
    b.set(AT + 0x1_0000, 0x100);
    assert_eq!((b.get(AT + 0x4000), b.get(AT + 0x1_0000)), (0, 7));
    b.set_config(0, CAP + 0x24, &[0xff; 4]);
    assert_eq!(b.config(0, CAP + 0x24), 0xffff_000c);
}

/// What a function shows by a window goes where its BAR goes.
#[test]
fn it_is_told_where_its_bar_is() {
    let mut b = bench();
    let there = |b: &Bench| b.slot.windows().first().copied().flatten().map(|w| w.at);
    assert_eq!(there(&b), None);
    b.set_config(0, 0x10, &0xe000_0000u32.to_le_bytes());
    assert_eq!(there(&b), None);
    b.set_config(0, 4, &[2]);
    assert_eq!(there(&b), Some(0xe000_0000));
    b.set_config(0, 0x10, &0xe100_0000u32.to_le_bytes());
    assert_eq!(there(&b), Some(0xe100_0000));
    let states = b.machine.take();
    b.machine.put(&states).unwrap();
    assert_eq!(there(&b), Some(0xe100_0000));
    b.set_config(0, 0xa8, &0x8000u16.to_le_bytes());
    assert_eq!(there(&b), None);
    b.set_config(0, 0x10, &0xe000_0000u32.to_le_bytes());
    b.set_config(0, 4, &[2]);
    let off = crate::FunctionLines::of(b.slot.shape()).unwrap().off;
    b.machine.set_line(&b.slot, off, true);
    assert_eq!(there(&b), None);
}

#[test]
fn the_messages_of_each_one() {
    let mut b = bench();
    b.place();
    b.turn_on(3);
    b.set_config(FIRST + 4, regs::COMMAND as u64, &[4, 0]);
    let table = TABLES + 0x8000;
    b.set(table + 16, 0xfee0_3000);
    b.set(table + 24, 0x77);
    b.set_config(FIRST + 4, 0x72, &0x8000u16.to_le_bytes());
    // Held, it waits, in its own table only.
    b.set(AT + 0x8000, 0x100);
    assert_eq!((b.sent(), b.get(table + 0x2000), b.get(TABLES + 0x2000)), (vec![], 2, 0));
    b.set(table + 28, 0);
    assert_eq!((b.sent(), b.get(table + 0x2000)), (vec![(0xfee0_3000, 0x77)], 0));
    b.set(AT, 0x100);
    assert_eq!(b.sent(), vec![]);
}

#[test]
fn one_is_reset_alone_and_all_with_their_function() {
    let mut b = bench();
    b.place();
    b.turn_on(2);
    for f in [FIRST, FIRST + 2] {
        b.set_config(f, regs::COMMAND as u64, &[4, 0]);
    }
    b.set(AT, 0x100);
    b.set(AT + 0x4000, 0x100);
    b.set_config(FIRST, 0xa8, &0x8000u16.to_le_bytes());
    assert_eq!((b.get(AT), b.get(AT + 0x4000), b.config(FIRST, 4) & 0xffff, b.config(FIRST + 2, 4) & 0xffff), (0, 7, 0, 4));
    b.set_config(0, 0xa8, &0x8000u16.to_le_bytes());
    let said = [8, 0x10, 0x20, 0x24, 0x28].map(|at| b.config(0, CAP + at));
    assert_eq!((said, b.config(FIRST, 0x70), b.get(AT)), ([0, 0, 1, 0x0c, 0], 0, 0));
    // Without power there is nobody either.
    b.turn_on(2);
    assert_ne!(b.config(FIRST, 0x70), 0);
    let off = crate::FunctionLines::of(b.slot.shape()).unwrap().off;
    b.machine.set_line(&b.slot, off, true);
    assert_eq!(b.config(FIRST, 0x70), 0);
}

#[test]
fn each_area_says_of_which_bar_it_is() {
    let table = Bar { number: 4, wide: Wide::Prefetch64, size: 0x4000, parts: vec![] };
    let bars = vec![Bar::new(0, Wide::Ports, Area::new("few", 0x14)), Bar::new(1, Wide::Memory, registers()), Bar::new(2, Wide::Memory64, registers()), table];
    let msix = Cap::Msix { at: None, count: 3, table: (4, 0), pending: (4, 0x2000) };
    let about = About { rom: vec![1; 3000], areas: vec![Area::new("apart", 8)], virtuals: Some(virtuals()), ..one(bars, vec![msix]) };
    let layout = crate::layout::Layout::new(about, SEAT).unwrap();
    let of = |number, size, ports, wide, prefetch| Some(BarOf { number, size, ports, wide, prefetch });
    let all: Vec<_> = layout.shape.areas.iter().map(|a| (a.name, a.bar)).collect();
    let its = [
        ("pci-config", None),
        ("few", of(0, 0x20, true, false, false)),
        ("many", of(1, 0x4000, false, false, false)),
        ("many", of(2, 0x4000, false, true, false)),
        ("apart", None),
        ("msix-table", of(4, 0x4000, false, true, true)),
        ("msix-pba", of(4, 0x4000, false, true, true)),
        ("rom", of(6, 4096, false, false, false)),
    ];
    assert_eq!(all[..its.len()], its);
    // Those of the virtual functions are not of this one, and in theirs they are.
    assert!(all.len() > its.len() && all[its.len()..].iter().all(|(_, bar)| bar.is_none()));
    assert_eq!(layout.virtuals[0].shape.areas.iter().filter_map(|a| a.bar).map(|b| b.number).collect::<Vec<_>>(), [0, 3, 3]);
}

#[test]
fn what_cannot_be_is_refused() {
    let with = |seat: Seat, change: fn(&mut Virtuals)| {
        let mut v = virtuals();
        change(&mut v);
        crate::layout::Layout::new(About { virtuals: Some(v), ..one(vec![], vec![]) }, seat).is_err()
    };
    assert!(!with(SEAT, |_| {}));
    assert!(with(Seat::new(Bus::ROOT, 0x10, 0), |_| {}));
    assert!(with(SEAT, |v| v.count = 0));
    assert!(with(SEAT, |v| v.stride = 0));
    assert!(with(SEAT, |v| v.count = u16::MAX));
    assert!(with(SEAT, |v| v.at = 0x100));
    assert!(with(SEAT, |v| v.about.pin = Some(0)));
    assert!(with(SEAT, |v| v.about.express = false));
    assert!(with(SEAT, |v| v.about.bars[0].size = 5000));
    assert!(with(SEAT, |v| v.about.bars[0].number = 9));
    assert!(with(SEAT, |v| v.about.virtuals = Some(virtuals())));
}
