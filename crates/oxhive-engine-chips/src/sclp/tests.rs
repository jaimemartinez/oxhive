// Own
use super::*;
use crate::sclpconsole::Console;
use std::cell::Cell;
use std::sync::{Arc, Mutex};

fn setup(processors: Vec<bool>) -> SclpSetup {
    let model = Model { generations: 0x1234_5678, addresses: 44, at_80: [7; 19], at_116: [8; 4], at_134: 9, each: [1, 2, 3, 4, 5, 6], long: true, topology: false };
    SclpSetup { memory: 128 << 20, piece: 1, processors, loadparm: [0x40; 8], model, short_masks: false }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Sclp>(&setup(vec![true, false, true]));
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Sclp>(&setup(vec![true, false, true]), &[include_str!("states/1.hex")]);
}
#[test]
fn one_that_makes_no_sense_is_refused() {
    assert!(Sclp::new(setup(vec![])).is_err() && Sclp::new(setup(vec![true; 249])).is_err() && Sclp::new(SclpSetup { piece: 0, ..setup(vec![true]) }).is_err());
    assert!(Sclp::new(setup(vec![true; 248])).is_ok());
}

/// The other end of a console.
#[derive(Clone, Default)]
struct End(Arc<Mutex<Cable>>);
#[derive(Default)]
struct Cable {
    came: Vec<u8>,
    listens: Option<(Token, u16)>,
    /// It does not take what comes, and this waits.
    stuck: bool,
    waits: Option<Token>,
}
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut c = self.0.lock().unwrap();
        match what {
            Request::Send(l) => {
                c.came.extend(l.as_slice());
                if c.stuck {
                    c.waits = Some(token);
                    return None;
                }
                Some(Answer::Done)
            }
            Request::Listen { most } => {
                c.listens = Some((token, most));
                None
            }
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let mut c = self.0.lock().unwrap();
        c.listens = c.listens.filter(|(t, _)| *t != token);
        c.waits = c.waits.filter(|t| *t != token);
    }
}

const BLOCK: u32 = 0x8000;
const TERMINAL: usize = 0;
const BY_LINES: usize = 1;

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    memory: Memory,
    ends: [End; 2],
    backs: Vec<Back>,
    len: Cell<usize>,
}
impl Bench {
    fn new() -> Bench {
        Bench::of(setup(vec![true, false, true]), true)
    }
    fn of(setup: SclpSetup, consoles: bool) -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("sclp", Made::of::<Sclp>(setup).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space(5), 0)));
        let ends = [End::default(), End::default()];
        let mut backs = Vec::new();
        if consoles {
            for (n, made) in (0u16..).zip([Made::of::<Console<false>>(true), Made::of::<Console<true>>(true)]) {
                let c = machine.add(&format!("console{n}"), made.unwrap()).unwrap();
                machine.join(&slot, n, &c, 0);
                machine.join(&c, 0, &slot, n);
                let end = ends[usize::from(n)].clone();
                machine.set_outside(&c, |back| {
                    backs.push(back);
                    Box::new(end)
                });
            }
        }
        machine.reset_all(Reset::On);
        Bench { machine, slot, memory, ends, backs, len: Cell::new(0) }
    }
    fn raw(&self, order: u32, at: u32) -> u32 {
        self.machine.door().write(Space(5), reg::CALL, &(u64::from(order) << 32 | u64::from(at)).to_be_bytes());
        self.get(reg::ANSWER)
    }
    fn get(&self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.machine.door().read(Space(5), at, &mut b);
        u32::from_be_bytes(b)
    }
    /// The answer to a block of this length that begins so.
    fn call(&self, order: u32, len: usize, first: &[u8]) -> u16 {
        let mut b = vec![0; len];
        b[..first.len()].copy_from_slice(first);
        b[..2].copy_from_slice(&(len as u16).to_be_bytes());
        self.memory.write(BLOCK.into(), &b).unwrap();
        self.len.set(len);
        assert_eq!(self.raw(order, BLOCK), 0);
        two(&self.block(), 6) as u16
    }
    fn block(&self) -> Vec<u8> {
        let mut b = vec![0; self.len.get()];
        self.memory.read(BLOCK.into(), &mut b).unwrap();
        b
    }
    fn mask(&self, takes: u32) -> [u32; 2] {
        assert_eq!(self.call(order::MASK, 28, &[&[0; 10][..], &[0, 4], &takes.to_be_bytes(), &[0xff; 4]].concat()), says_it::GOOD);
        let b = self.block();
        [20, 24].map(|at| u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]))
    }
    /// All that waits, by type and body.
    fn events(&self) -> Vec<(u8, Vec<u8>)> {
        let answer = self.call(order::READ, PAGE, &[0, 0, 0, 0, 0, ANY_LENGTH]);
        if answer == says_it::NOTHING {
            return vec![];
        }
        assert_eq!(answer, says_it::GOOD);
        let b = self.block();
        assert_eq!(b[CONTROL], 0);
        let (mut at, mut all) = (HEAD, Vec::new());
        while at < two(&b, 0) {
            let len = two(&b, at);
            all.push((b[at + 2], b[at + EVENT..at + len].to_vec()));
            at += len;
        }
        all
    }
    fn write(&self, kind: u8, body: &[u8]) -> u16 {
        let len = (EVENT + body.len()) as u16;
        self.call(order::WRITE, HEAD + usize::from(len), &[&[0; HEAD][..], &len.to_be_bytes(), &[kind, 0, 0, 0], body].concat())
    }
    fn types(&self, console: usize, letters: &[u8]) {
        for some in letters.chunks(32) {
            let (token, most) = self.ends[console].0.lock().unwrap().listens.take().expect("it does not listen");
            assert!(some.len() <= most.into());
            self.backs[console].answer(token, Answer::Letters(Letters::of(some)));
        }
    }
    fn came(&self, console: usize) -> Vec<u8> {
        std::mem::take(&mut self.ends[console].0.lock().unwrap().came)
    }
}
const fn high(event: u8) -> u32 {
    (bit(event) >> 32) as u32
}

#[test]
fn a_call_that_cannot_be() {
    let b = Bench::new();
    b.memory.write(BLOCK.into(), &[0, 7]).unwrap();
    for (at, wants) in [(0, SPECIFICATION), (0x1ff8, SPECIFICATION), (BLOCK + 4, SPECIFICATION), (BLOCK, SPECIFICATION), (1 << 20, ADDRESSING), (0x8000_0000, ADDRESSING)] {
        assert_eq!(b.raw(order::MASK, at), u32::from(WRONG | wants), "{at:#x}");
    }
    // It goes over the end of the memory.
    b.memory.write((1 << 20) - 8, &[0, 16]).unwrap();
    assert_eq!(b.raw(order::MASK, (1 << 20) - 8), u32::from(WRONG | ADDRESSING));
    // The prefix of who asks.
    b.machine.door().write(Space(5), reg::PREFIX, &BLOCK.to_be_bytes());
    b.memory.write(BLOCK.into(), &[0, 8]).unwrap();
    assert_eq!(b.raw(order::MASK, BLOCK), u32::from(WRONG | SPECIFICATION));
    // Nothing of that is a call.
    assert_eq!(b.get(reg::PARAMETER), 0);
    b.machine.door().write(Space(5), reg::PREFIX, &[0; 4]);
    assert_eq!(b.call(0x1234_0001, 8, &[]), says_it::UNKNOWN);
    assert_eq!((b.get(reg::PARAMETER), b.get(reg::PARAMETER)), (BLOCK, 0));
    // Over the end of its page.
    b.memory.write(0x8ff8, &[0, 16]).unwrap();
    assert_eq!(b.raw(order::MASK, 0x8ff8), 0);
    assert_eq!(b.memory.load_u16(0x8ffe).map(u16::swap_bytes), Ok(says_it::PAGE));
}

#[test]
fn what_the_machine_is() {
    let b = Bench::new();
    // The third byte of the order is not looked at.
    assert_eq!(b.call(0x0002_5a01, 144 + 48, &[]), says_it::GOOD_READ);
    let i = b.block();
    assert_eq!((two(&i, 8), i[10], two(&i, 16), two(&i, 18), two(&i, 120), i[99], i[80], i[98], i[134]), (128, 1, 2, 144, 2, 44, 7, 7, 9));
    assert_eq!(i[144..176], [0, 0, 1, 2, 3, 4, 5, 6, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 2, 3, 4, 5, 6, 0, 0, 0, 0, 0, 0, 0, 0]);
    // It says how long it has to be, if it may.
    assert_eq!(b.call(order::INFORMATION[1], 144, &[0, 0, 0, 0, 0, ANY_LENGTH]), says_it::SHORT);
    assert_eq!(two(&b.block(), 0), 192);
    assert_eq!(b.call(order::INFORMATION[1], 144, &[]), says_it::SHORT);
    assert_eq!(two(&b.block(), 0), 144);
    assert_eq!(b.call(order::PROCESSORS, 24 + 48, &[]), says_it::GOOD_READ);
    let p = b.block();
    assert_eq!(([8, 10, 12, 14].map(|at| two(&p, at)), p[24], p[40]), ([2, 24, 0, 56], 0, 2));
    // More memory than fits in the short number.
    let b = Bench::of(SclpSetup { memory: 1 << 40, ..setup(vec![true]) }, false);
    b.call(order::INFORMATION[0], 200, &[]);
    let i = b.block();
    assert_eq!((two(&i, 8), i[104..112].to_vec()), (0, (1u64 << 20).to_be_bytes().to_vec()));
}

#[test]
fn the_masks() {
    let b = Bench::new();
    let ours = [high(event::MESSAGE) | high(event::PRIORITY) | high(event::LETTERS), high(event::COMMAND) | high(event::PRIORITY) | high(event::LETTERS) | high(event::PROCESSORS) | high(event::OFF)];
    assert_eq!(b.mask(0), ours);
    let alone = Bench::of(setup(vec![true]), false);
    assert_eq!(alone.mask(0), [0, high(event::PROCESSORS) | high(event::OFF)]);
    let len = |n: u16, block: usize| b.call(order::MASK, block, &[&[0; 10][..], &n.to_be_bytes()].concat());
    assert_eq!([len(0, 100), len(1022, 4096), len(1021, 4096), len(1, 15), len(1, 16)], [says_it::MASKS, says_it::MASKS, says_it::GOOD, says_it::SHORT, says_it::GOOD]);
    let old = Bench::of(SclpSetup { short_masks: true, ..setup(vec![true]) }, false);
    assert_eq!(old.call(order::MASK, 100, &[&[0; 10][..], &[0, 8]].concat()), says_it::MASKS);
}

#[test]
fn a_terminal() {
    let b = Bench::new();
    b.types(TERMINAL, b"early");
    // Nobody takes it yet.
    assert_eq!((b.get(reg::PARAMETER), b.call(order::READ, PAGE, &[])), (0, says_it::NOT_TAKEN));
    b.get(reg::PARAMETER);
    b.mask(high(event::LETTERS));
    assert_eq!(b.get(reg::PARAMETER), BLOCK | 1);
    assert_eq!(b.events(), [(event::LETTERS, b"\0early".to_vec())]);
    assert_eq!((b.get(reg::PARAMETER), b.events()), (BLOCK, vec![]));
    b.get(reg::PARAMETER);
    b.types(TERMINAL, b"x");
    assert_eq!(b.get(reg::PARAMETER), 1);
    b.events();
    // It says how many it has room for, and no more is asked for until some are read.
    b.types(TERMINAL, &[b'a'; 4080]);
    assert!(b.ends[TERMINAL].0.lock().unwrap().listens.is_none());
    let got = b.events();
    assert_eq!(got[0].1.len(), 4081);
    b.types(TERMINAL, b"z");
    // What it prints is as it is.
    b.came(TERMINAL);
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(b.write(event::LETTERS, &all), says_it::GOOD);
    assert_eq!((b.came(TERMINAL), b.block()[HEAD + 3]), (all, ACCEPTED));
}

#[test]
fn a_console_that_is_slow_makes_the_call_longer() {
    let b = Bench::new();
    b.ends[TERMINAL].0.lock().unwrap().stuck = true;
    assert_eq!(b.write(event::LETTERS, b"wait"), says_it::GOOD);
    assert_eq!((b.get(reg::PARAMETER), b.raw(order::MASK, BLOCK)), (0, 2));
    let token = b.ends[TERMINAL].0.lock().unwrap().waits.take().unwrap();
    b.backs[TERMINAL].answer(token, Answer::Done);
    assert_eq!(b.get(reg::PARAMETER), BLOCK);
    b.ends[TERMINAL].0.lock().unwrap().stuck = false;
    assert_eq!(b.write(event::LETTERS, b"!"), says_it::GOOD);
    assert_eq!(b.came(TERMINAL), b"wait!");
}

#[test]
fn a_console_by_lines() {
    let b = Bench::new();
    b.mask(high(event::COMMAND));
    b.get(reg::PARAMETER);
    b.types(BY_LINES, b"ip");
    assert_eq!(b.events(), []);
    b.get(reg::PARAMETER);
    b.types(BY_LINES, b"l\rnext\n");
    assert_eq!(b.get(reg::PARAMETER), 1);
    // The second one is only taken after the first one.
    assert!(b.ends[BY_LINES].0.lock().unwrap().listens.is_none());
    let head = [0, 16, 0x13, 0x10, 0, 12, 0x12, 0x12, 0, 8, 0x13, 0x20, 4, 0x31, 5, 0x30];
    assert_eq!(b.events(), [(event::COMMAND, [&head[..], &[0x89, 0x97, 0x93]].concat())]);
    assert_eq!(b.events()[0].1[16..], b"next".map(ebcdic::to));
    assert_eq!(b.came(BY_LINES), b"ipl\rnext\n");
    // One that is too long loses its last letters, and still ends.
    b.types(BY_LINES, &[b'a'; 5000]);
    b.types(BY_LINES, b"\n");
    assert_eq!(b.events()[0].1.len(), 16 + 4066);
    b.types(BY_LINES, b"ok\n");
    assert_eq!(b.events()[0].1.len(), 18);
    b.came(BY_LINES);

    let object = |kind: u16, body: &[u8]| [&(body.len() as u16 + 4).to_be_bytes()[..], &kind.to_be_bytes(), body].concat();
    let message = |all: &[u8]| [&(all.len() as u16 + 12).to_be_bytes()[..], &[0; 10], all].concat();
    let text = |t: &[u8]| object(4, &[&[0; 6][..], &t.iter().map(|l| ebcdic::to(*l)).collect::<Vec<_>>()].concat());
    assert_eq!(b.write(event::MESSAGE, &message(&[object(1, &[9; 20]), text(b"Hello"), text(b"there")].concat())), says_it::GOOD);
    assert_eq!(b.came(BY_LINES), b"\nHello\nthere");
    let good = message(&text(b"no"));
    for wrong in [&good[..good.len() - 1], &message(&[0, 3, 0, 4]), &message(&[0xff, 0xff, 0, 4]), &message(&object(4, &[0; 5])), &[0; 11], &[]] {
        assert_eq!(b.write(event::PRIORITY, wrong), says_it::LENGTHS, "{wrong:?}");
    }
    assert_eq!(b.came(BY_LINES), b"");
}

#[test]
fn events_that_are_wrong() {
    let b = Bench::new();
    assert_eq!(b.write(event::OFF, &[]), says_it::FUNCTION);
    assert_eq!(b.write(0, &[]), says_it::FUNCTION);
    assert_eq!(b.write(0xff, &[]), says_it::FUNCTION);
    for (len, wants) in [(5, says_it::LENGTHS), (0, says_it::LENGTHS), (9, says_it::TOO_LONG), (7, says_it::LENGTHS)] {
        assert_eq!(b.call(order::WRITE, 16, &[0, 0, 0, 0, 0, 0, 0, 0, 0, len, event::LETTERS]), wants, "{len}");
    }
    assert_eq!(b.call(order::WRITE, 8, &[]), says_it::LENGTHS);
    assert_eq!((b.call(order::WRITE, 16, &[0, 0, 1]), b.call(order::READ, PAGE, &[0, 0, 2]), b.call(order::READ, PAGE - 1, &[])), (says_it::FUNCTION, says_it::FUNCTION, says_it::SHORT));
    // Only some types, and one that was not asked for before.
    b.mask(high(event::LETTERS));
    let some = |mask: u32| b.call(order::READ, PAGE, &[&[0, 0, 1, 0, 0, 0, 0, 0][..], &mask.to_be_bytes()].concat());
    assert_eq!((some(high(event::OFF)), some(high(event::LETTERS)), some(0)), (says_it::NOT_TAKEN, says_it::NOTHING, says_it::NOTHING));
}

#[test]
fn what_is_plugged_and_the_button() {
    let b = Bench::new();
    b.mask(u32::MAX);
    b.get(reg::PARAMETER);
    let says = |what, data| b.machine.message(&b.slot, enters::MACHINE, what, data);
    says(machine::PLUGGED, 1);
    says(machine::PLUGGED, 2);
    says(machine::PLUGGED, 99);
    says(machine::OFF, 0);
    assert_eq!(b.get(reg::PARAMETER), 1);
    assert_eq!(b.events(), [(event::PROCESSORS, vec![0, 1]), (event::OFF, vec![0; 3])]);
    assert_eq!(b.events(), []);
    // It is there after a reset too.
    says(machine::LOADPARM, 0xc1c2_c3c4_c5c6_c7c8);
    b.machine.reset_all(Reset::Machine);
    b.call(order::INFORMATION[0], 192, &[]);
    assert_eq!((two(&b.block(), 16), &b.block()[24..28]), (3, &[0xc1, 0xc2, 0xc3, 0xc4][..]));
    // And the consoles go on.
    assert_eq!(b.write(event::LETTERS, b"again"), says_it::GOOD);
    assert_eq!(b.came(TERMINAL), b"again");
}
