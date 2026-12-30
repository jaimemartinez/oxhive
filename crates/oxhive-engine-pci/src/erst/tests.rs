// Own
use super::*;
use crate::{Bus, FunctionLines, Pci};
use std::sync::Arc;

const SIZE: u64 = 0x10000;

fn memory() -> Memory {
    Memory::new(vec![Part { start: 0, len: SIZE, file: None, read_only: false }]).unwrap()
}
fn setup(all: &Memory) -> (Seat, Setup) {
    (Seat::new(Bus::ROOT, 3, 0), Setup { store: Store::new(all.clone(), None, SIZE, 8192).unwrap() })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Erst>>(&setup(&memory()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Erst>>(&setup(&memory()), &[include_str!("states/1.hex")]);
}

const REGISTERS_AT: u64 = 0xe000_0000;
const WINDOW: u64 = 0xe001_0000;

struct Bench(Arc<Machine>, Door, Arc<Slot>);

fn bench(all: &Memory) -> Bench {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
    let slot = machine.add("e", Made::of::<Pci<Erst>>(setup(all)).unwrap()).unwrap();
    assert!(FunctionLines::of(slot.shape()).is_some());
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    for (at, value) in [(regs::BARS, REGISTERS_AT as u32), (regs::BARS + 4, WINDOW as u32), (regs::COMMAND, 2)] {
        door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &value.to_le_bytes());
    }
    Bench(machine, door, slot)
}

impl Bench {
    fn act(&mut self, action: u32) {
        self.1.write(Space::MEMORY, REGISTERS_AT, &action.to_le_bytes());
    }
    fn value(&mut self) -> u64 {
        let mut b = [0; 8];
        self.1.read(Space::MEMORY, REGISTERS_AT + 8, &mut b);
        u64::from_le_bytes(b)
    }
    fn ask(&mut self, action: u32) -> u64 {
        self.act(action);
        self.value()
    }
    fn give(&mut self, action: u32, value: u64) {
        self.1.write(Space::MEMORY, REGISTERS_AT + 8, &value.to_le_bytes());
        self.act(action);
    }
    fn put(&mut self, at: u64, len: u32, id: u64) {
        self.1.write(Space::MEMORY, WINDOW + at + LEN_AT as u64, &len.to_le_bytes());
        self.1.write(Space::MEMORY, WINDOW + at + ID_AT as u64, &id.to_le_bytes());
    }
    /// One whole operation, and how it ended.
    fn done(&mut self, operation: u32, id: u64, offset: u64) -> u64 {
        self.act(operation);
        self.give(9, id);
        self.give(4, offset);
        self.give(5, DO_IT.into());
        assert_eq!(self.ask(6), 0);
        let how = self.ask(7);
        self.act(3);
        how
    }
    fn write(&mut self, id: u64, len: u32) -> u64 {
        self.put(0, len, id);
        self.done(0, 0, 0)
    }
    fn walk(&mut self) -> Vec<u64> {
        std::iter::from_fn(|| Some(self.ask(8)).filter(|id| *id != NO_MORE)).collect()
    }
}

#[test]
fn it_says_where_it_is() {
    let mut b = bench(&memory());
    assert_eq!([13, 14, 15, 16, 10, 8].map(|a| b.ask(a)), [WINDOW, 8192, 0, 100 << 32 | 10, 0, NO_MORE]);
    // An action that is not there does nothing, and none is ever read.
    b.give(12, 7);
    b.act(99);
    assert_eq!(b.value(), 7);
    let mut four = [9; 4];
    b.1.read(Space::MEMORY, REGISTERS_AT, &mut four);
    assert_eq!(four, [0; 4]);
}

#[test]
fn records_come_and_go() {
    let all = memory();
    let mut b = bench(&all);
    assert_eq!(b.done(1, 0, 0), 4, "there is none");
    assert_eq!([b.write(5, 200), b.write(6, 128), b.write(5, 300)], [0; 3]);
    assert_eq!((b.ask(10), b.walk(), b.walk()), (2, vec![5, 6], vec![5, 6]));
    // It goes to the place that the guest says.
    assert_eq!(b.done(1, 6, 0x1000), 0);
    let mut id = [0; 8];
    b.1.read(Space::MEMORY, WINDOW + 0x1000 + ID_AT as u64, &mut id);
    assert_eq!(u64::from_le_bytes(id), 6);
    assert_eq!([b.done(1, 9, 0), b.done(1, NO_MORE, 0), b.done(1, 5, 8192 - 299), b.done(1, 5, u32::MAX.into())], [5, 3, 3, 3]);
    assert_eq!([b.done(2, 5, 0), b.done(2, 5, 0), b.done(2, 0, 0)], [0, 5, 3]);
    assert_eq!(b.walk(), [6]);
    // Nothing is left of the one that went, and a new machine finds the other.
    let mut left = [0; 300];
    all.read(8192, &mut left).unwrap();
    assert_eq!(left, [0xff; 300]);
    let mut again = bench(&all);
    assert_eq!((again.walk(), again.done(1, 0, 0)), (vec![6], 0));
}

#[test]
fn what_is_wrong_is_not_written() {
    let mut b = bench(&memory());
    assert_eq!([b.write(0, 200), b.write(NO_MORE, 200), b.write(1, 127), b.write(1, 8193), b.write(1, u32::MAX)], [3; 5]);
    b.put(0, 200, 1);
    assert_eq!([b.done(0, 0, 8192 - 127), b.done(0, 0, u32::MAX.into())], [3; 2]);
    // Without its number nothing is done, and it stays as it was.
    b.act(0);
    b.give(4, 0);
    b.give(5, 1);
    assert_eq!((b.ask(7), b.ask(10)), (3, 0));
    assert_eq!((1..=8).map(|id| b.write(id, 200)).collect::<Vec<_>>(), [0, 0, 0, 0, 0, 0, 0, 1], "there is room for 7");
    assert_eq!(b.done(11, 0, 0), 0);
    b.0.reset(&b.2, Reset::Machine);
    assert_eq!(b.ask(7), 0);
}

#[test]
fn a_store_that_is_not_one_is_refused() {
    let with = |at: u64, bytes: &[u8]| {
        let all = memory();
        Store::new(all.clone(), None, SIZE, 8192).unwrap();
        all.write(at, bytes).unwrap();
        Store::new(all, None, SIZE, 4096).map(|s| s.slot).map_err(|e| e.to_string())
    };
    assert_eq!(with(0x2000, &[1]), Ok(8192), "what the store says is what counts");
    for (at, bytes) in [(0, 1u32), (8, 0), (8, 4095), (8, 1 << 31), (8, 16384), (12, 0), (12, 0x4000), (12, u32::MAX), (16, 0x200), (16, 0x1_0100)] {
        assert!(with(at, &bytes.to_le_bytes()).is_err(), "{at} {bytes:#x}");
    }
    // A map of anything gives no more than what there is.
    let all = memory();
    Store::new(all.clone(), None, SIZE, 8192).unwrap();
    all.write(MAP, &[0xff; 8]).unwrap();
    all.write(MAP + 8, &[0xee; 8 * 7]).unwrap();
    let mut b = bench(&all);
    assert_eq!((b.walk(), b.done(1, 0, 0)), (vec![0xeeee_eeee_eeee_eeee; 7], 3));
    for (size, slot) in [(SIZE, 1000), (SIZE, 2048), (SIZE, 12288), (SIZE, 1 << 16), (SIZE - 1, 4096)] {
        assert!(Store::new(memory(), None, size, slot).is_err());
    }
}

/// Somebody cuts the file while the machine runs: nothing ends, and what is written later is there.
#[test]
fn a_file_that_is_cut_ends_nothing() {
    let path = std::env::temp_dir().join(format!("oxhive-erst-{}", std::process::id()));
    std::fs::write(&path, vec![0; SIZE as usize]).unwrap();
    let options = Options(vec![("memdev".into(), format!("{SIZE} shared {}", path.display()))]);
    let store = Erst::setup(&options).unwrap().store;
    let record = |n: u8| [&[n; LEN_AT][..], &200u32.to_le_bytes(), &[n; 176]].concat();
    assert_eq!(store.write(&record(1), 0x11), status::DONE);
    File::options().write(true).open(&path).unwrap().set_len(0).unwrap();
    assert_eq!((store.records(0).count(), store.write(&record(2), 0x22)), (1, status::DONE));
    store.settle().unwrap();
    // It is whole again, for the next one that opens it. One of its own does not write in the file.
    for how in ["shared", "own"] {
        let options = Options(vec![("memdev".into(), format!("{SIZE} {how} {}", path.display()))]);
        let again = Erst::setup(&options).unwrap().store;
        assert_eq!((again.find(0x11), again.find(0x22), again.file.is_some()), (Some(1), Some(2), how == "shared"));
        assert_eq!(again.all.load_u8(again.at(2)), Ok(2));
    }
    // A file where nothing can be written: the guest is told, and nothing is half there.
    let closed = Store { file: Some(Arc::new(File::open(&path).unwrap())), ..store };
    assert_eq!((closed.write(&record(3), 0x33), closed.find(0x33)), (status::FAILED, None));
    std::fs::remove_file(&path).unwrap();
}
