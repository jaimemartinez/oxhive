// Own
use super::*;
use std::sync::Mutex;

const TABLE: Space = Space(4);
const REGS: u64 = 0x1000_0000;

// A card that writes eight bytes where it is told, and nothing more.
state! {
    struct HandState: "hand", version 1 {
        good: Option<bool>,
    }
}
struct Hand(HandState);
impl Device for Hand {
    const NAME: &'static str = "hand";
    type Setup = ();
    type State = HandState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Hand(HandState { good: None }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 8).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut HandState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        self.0.good = Some(cx.memory().write(value, &[0xee; 8]).is_ok());
    }
}

struct Bench {
    m: Arc<Machine>,
    table: Arc<Slot>,
    card: Arc<Slot>,
}
const PAGES: usize = 700;

fn bench() -> Bench {
    let memory = Memory::new(vec![Part { start: 0, len: 16 * PAGE, file: None, read_only: false }]).unwrap();
    let m = Machine::new(Setup { memory, held: true, nobody_in_ports: 0, nobody: 0 });
    let sight = Sight::new(PAGES).unwrap();
    let table = m.add("table", Made::of::<SpaprTce>(sight.clone()).unwrap()).unwrap();
    m.place(&table, ENTRIES, Some((TABLE, 0)));
    m.place(&table, REGISTERS, Some((TABLE, REGS)));
    let card = m.add("card", Made::of::<Hand>(()).unwrap()).unwrap();
    m.place(&card, 0, Some((Space::PORTS, 0)));
    m.put_behind(&card, sight.behind()).unwrap();
    m.reset_all(Reset::On);
    Bench { m, table, card }
}
impl Bench {
    fn entry(&self, n: u64, value: u64) {
        self.m.door().write(TABLE, n * 8, &value.to_be_bytes());
    }
    fn register(&self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.m.door().read(TABLE, REGS + at, &mut b);
        u32::from_be_bytes(b)
    }
    fn writes(&self, at: u64) -> bool {
        self.m.door().write(Space::PORTS, 0, &at.to_le_bytes());
        HandState::from_bytes(&self.m.take_one(&self.card)).unwrap().good == Some(true)
    }
    fn seen(&self) -> Memory {
        let got = Arc::new(Mutex::new(Memory::default()));
        let to = got.clone();
        self.m.watch_memory_of(&self.card, Arc::new(move |m| *to.lock().unwrap() = m.clone()));
        got.lock().unwrap().clone()
    }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SpaprTce>(&Sight::new(24).unwrap());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SpaprTce>(&Sight::new(2).unwrap(), &[include_str!("states/1.hex")]);
}

#[test]
fn it_is_not_of_any_size() {
    for (len, good) in [(0, false), (1, true), (MOST, true), (MOST + 1, false)] {
        assert_eq!(Sight::new(len).is_ok(), good, "{len}");
    }
}

#[test]
fn a_card_reaches_only_what_its_table_says() {
    let b = bench();
    // Empty at the start, also where there is memory.
    assert!(!b.writes(0x10) && !b.writes(PAGE));
    b.entry(0, (5 * PAGE) | READ | WRITE);
    assert!(b.writes(0x10));
    assert_eq!(b.m.memory().load_u64(5 * PAGE + 0x10), Ok(0xeeee_eeee_eeee_eeee));
    // Only to read; only to write; without either.
    let seen = b.seen();
    for (what, read, write) in [(READ, true, false), (WRITE, false, true), (0, false, false)] {
        b.entry(1, (6 * PAGE) | what);
        assert_eq!((seen.load_u8(PAGE).is_ok(), b.writes(PAGE)), (read, write));
    }
    // The last one, the one after it, and the end of all addresses.
    b.entry(PAGES as u64 - 1, READ | WRITE);
    let end = PAGES as u64 * PAGE;
    assert!(b.writes(end - 8) && !b.writes(end - 4) && !b.writes(end) && !b.writes(u64::MAX - 7));
    // An entry that says a place without memory.
    b.entry(2, (16 * PAGE) | READ | WRITE);
    b.entry(3, !(PAGE - 1) | READ | WRITE);
    assert!(!b.writes(2 * PAGE) && !b.writes(3 * PAGE));
}

#[test]
fn without_the_table_and_after_a_reset() {
    let b = bench();
    b.entry(0, (5 * PAGE) | READ | WRITE);
    b.m.door().write(TABLE, REGS + register::BYPASS, &1u32.to_be_bytes());
    assert!(b.writes(9 * PAGE) && !b.writes(16 * PAGE));
    assert_eq!(b.register(register::BYPASS), 1);
    b.m.reset_all(Reset::Machine);
    let mut entry = [1; 8];
    b.m.door().read(TABLE, 0, &mut entry);
    assert_eq!((entry, b.register(register::BYPASS)), ([0; 8], 0));
    assert!(!b.writes(9 * PAGE) && !b.writes(0));
}

#[test]
fn what_is_taken_away_while_it_is_in_use_is_said() {
    let b = bench();
    b.entry(0, (5 * PAGE) | READ | WRITE);
    b.entry(1, (6 * PAGE) | READ | WRITE);
    let lent = b.seen().lend(0, 8, true).unwrap();
    b.entry(1, 0);
    assert_eq!(b.register(register::BUSY), 0);
    b.entry(0, 0);
    // A change in another place does not make it forgotten.
    b.entry(1, (6 * PAGE) | READ);
    assert_eq!(b.register(register::BUSY), 1);
    drop(lent);
    assert_eq!((b.register(register::BUSY), b.register(register::BUSY)), (0, 0));
}

#[test]
fn another_machine_goes_on_with_it() {
    let (one, other) = (bench(), bench());
    one.entry(0, (5 * PAGE) | READ | WRITE);
    one.entry(600, (6 * PAGE) | READ | WRITE);
    other.entry(3, (7 * PAGE) | READ | WRITE);
    other.m.put_one(&other.table, &one.m.take_one(&one.table)).unwrap();
    assert!(other.writes(8) && other.writes(600 * PAGE) && !other.writes(3 * PAGE));
    let small = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = small.add("table", Made::of::<SpaprTce>(Sight::new(8).unwrap()).unwrap()).unwrap();
    assert!(small.put_one(&slot, &one.m.take_one(&one.table)).is_err());
}
