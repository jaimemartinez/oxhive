// Own
use super::*;
use std::sync::{Arc, Mutex};

pub fn sim() -> bmc::Setup {
    bmc::setup(&Options::default()).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Kcs>(&sim());
    trial::laws::<Kcs>(&bmc::Setup::Far);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Kcs>(&bmc::Setup::Far, &[include_str!("states/1.hex")]);
}

/// The other end of the cable.
#[derive(Default)]
pub struct Cable {
    pub out: Vec<u8>,
    pub listens: Option<Token>,
}
#[derive(Clone, Default)]
pub struct End(pub Arc<Mutex<Cable>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut c = self.0.lock().unwrap();
        match what {
            Request::Send(letters) => {
                c.out.extend(letters.as_slice());
                Some(Answer::Done)
            }
            Request::Listen { .. } => {
                c.listens = Some(token);
                None
            }
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, _: Token) {
        self.0.lock().unwrap().listens = None;
    }
}

/// A machine with one of them at port 0.
pub struct Bench {
    pub machine: Arc<Machine>,
    pub slot: Arc<Slot>,
    pub door: Door,
    pub end: End,
    pub back: Back,
    pub told: Arc<Mutex<Vec<Tell>>>,
}
pub fn bench(made: Made) -> Bench {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("ipmi", made).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0)));
    let end = End::default();
    let (its, mut back) = (end.clone(), None);
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(its)
    });
    let told = Arc::new(Mutex::new(Vec::new()));
    let to = told.clone();
    machine.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
    machine.reset(&slot, Reset::On);
    machine.clock.start();
    Bench { door: machine.door(), machine, slot, end, back: back.unwrap(), told }
}
impl Bench {
    pub fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    pub fn set(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    pub fn pass(&mut self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    pub fn irq(&self) -> bool {
        self.slot.holds().0[0]
    }
    pub fn come(&mut self, letters: &[u8]) {
        for some in letters.chunks(32) {
            let token = self.end.0.lock().unwrap().listens.take().expect("it does not listen");
            self.back.answer(token, Answer::Letters(Letters::of(some)));
        }
    }

    fn write_all(&mut self, cmd: &[u8]) {
        self.set(1, BEGIN);
        let (last, first) = cmd.split_last().unwrap();
        for b in first {
            assert_eq!(self.get(1) & (PHASE | FULL_IN), WRITES);
            self.get(0);
            self.set(0, *b);
        }
        self.set(1, END);
        self.get(0);
        self.set(0, *last);
    }
    fn read_all(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while self.get(1) & PHASE == READS {
            assert!(self.get(1) & FULL_OUT != 0);
            out.push(self.get(0));
            self.set(0, NEXT);
            assert!(out.len() <= MOST);
        }
        assert_eq!(self.get(1) & PHASE, IDLE);
        self.get(0);
        out
    }
    fn say(&mut self, cmd: &[u8]) -> Vec<u8> {
        self.write_all(cmd);
        self.read_all()
    }
}

fn kcs() -> Bench {
    bench(KIND.make(&Options::default()).unwrap())
}

#[test]
fn a_message_goes_and_its_answer_comes() {
    let mut b = kcs();
    assert_eq!(b.get(1), 0);
    assert_eq!(b.say(&[0x18, 1]), [0x1c, 1, 0, 0x20, 0, 0, 0, 2, 7, 0, 0, 0, 0, 0]);
    // One that it does not know, one for another part of it, and one that is too short.
    assert_eq!(b.say(&[0x18, 0x99]), [0x1c, 0x99, 0xc1]);
    assert_eq!(b.say(&[0x19, 1]), [0x1d, 1, 0xc2]);
    assert_eq!(b.say(&[0x18]), [0x1c, 0, 0xc7]);
    let mut long = vec![0; MOST + 5];
    (long[0], long[1]) = (0x18, 1);
    assert_eq!(b.say(&long), [0x1c, 1, 0xc6]);
}

#[test]
fn a_mistake_is_told_and_forgotten() {
    let mut b = kcs();
    // An answer cannot be asked for before there is a command.
    b.set(1, NEXT);
    assert_eq!(b.get(1) & PHASE, WRONG);
    b.set(0, 0);
    assert_eq!((b.get(1) & PHASE, b.get(0)), (READS, MISTAKE));
    b.set(0, NEXT);
    assert_eq!(b.get(1) & PHASE, IDLE);
    // It is given up in the middle.
    b.set(1, BEGIN);
    b.set(0, 0x18);
    b.set(1, ABORT);
    assert_eq!(b.get(1) & PHASE, WRONG);
    b.set(0, 0);
    assert_eq!(b.get(0), ABORTED);
    b.set(0, NEXT);
    assert_eq!(b.say(&[0x18, 1]).len(), 14);
}

#[test]
fn it_interrupts_only_if_it_is_let() {
    let mut b = kcs();
    b.set(1, BEGIN);
    assert!(!b.irq());
    b.set(1, ABORT);
    b.get(0);
    b.set(0, 0);
    b.get(0);
    b.set(0, NEXT);
    b.get(0);
    assert_eq!(b.say(&[0x18, 0x2e, 1]), [0x1c, 0x2e, 0]);
    b.set(1, BEGIN);
    assert!(b.irq());
    // Read, there is nothing more to say.
    b.get(0);
    assert!(!b.irq());
}

#[test]
fn the_log_and_the_records() {
    let mut b = kcs();
    let ok = |f: u8, c: u8| vec![f | 4, c, 0];
    // One record, of the watchdog, and it is the last one.
    let head = b.say(&[0x28, 0x23, 0, 0, 0, 0, 0, 0xff]);
    assert_eq!((&head[..5], head.len()), (&[0x2c, 0x23, 0, 0xff, 0xff][..], 5 + 40));
    assert_eq!(&head[37..], b"Watchdog");
    assert_eq!(b.say(&[0x28, 0x23, 0, 0, 7, 0, 0, 0xff]), [0x2c, 0x23, 0xcb]);
    // More of it than there is, or without a reservation.
    let now = b.say(&[0x28, 0x22]);
    for (from, many, why) in [(41, 1, 0xc9), (40, 1, 0xc9), (0, 41, 0xc9)] {
        assert_eq!(b.say(&[0x28, 0x23, now[3], now[4], 0, 0, from, many])[2], why, "{from} {many}");
    }
    assert_eq!(b.say(&[0x28, 0x23, 0x77, 0, 0, 0, 1, 1])[2], 0xc5);
    // One more, that has its own number.
    assert_eq!(b.say(&[0x28, 0x24, 9, 9, 0, 0xc0, 2, 0xaa, 0xbb]), [0x2c, 0x24, 0, 1, 0]);
    assert_eq!(b.say(&[0x28, 0x23, 0, 0, 1, 0, 0, 0xff])[3..], [0xff, 0xff, 1, 0, 0x51, 0xc0, 2, 0xaa, 0xbb]);
    assert_eq!(b.say(&[0x28, 0x24, 9, 9, 0, 0xc0, 3, 0xaa, 0xbb])[2], 0xcc);
    // The log is empty; it has 128 places.
    assert_eq!(b.say(&[0x28, 0x43, 0, 0, 0, 0, 0, 0xff])[2], 0xcb);
    let event = |n: u8| [&[0x28, 0x44, 0, 0, 2, 1, 2, 3, 4][..], &[n; 9]].concat();
    for n in 0..128 {
        assert_eq!(b.say(&event(n))[2..], [0, n, 0]);
    }
    assert_eq!(b.say(&event(0))[2], 0xc4);
    let info = b.say(&[0x28, 0x40]);
    assert_eq!((&info[3..8], info[16]), (&[0x51, 128, 0, 0, 0][..], 0x82));
    let last = b.say(&[0x28, 0x43, 0, 0, 0xff, 0xff, 0, 0xff]);
    assert_eq!((last[3..5].to_vec(), &last[5..8], &last[12..]), (vec![0xff, 0xff], &[127, 0, 2][..], &[127; 9][..]));
    // It is emptied by whoever has reserved it.
    let now = b.say(&[0x28, 0x42]);
    assert_eq!(b.say(&[0x28, 0x47, now[3] ^ 1, now[4], b'C', b'L', b'R', 0xaa])[2], 0xc5);
    assert_eq!(b.say(&[0x28, 0x47, now[3], now[4], b'C', b'L', b'R', 0xaa]), [&ok(0x28, 0x47)[..], &[1]].concat());
    assert_eq!(b.say(&[0x28, 0x40])[4..6], [0, 0]);
    // The clock of the log is what the guest says.
    assert_eq!(b.say(&[0x28, 0x49, 0x78, 0x56, 0x34, 0x12]), ok(0x28, 0x49));
    let time = b.say(&[0x28, 0x48]);
    let time = u32::from_le_bytes([time[3], time[4], time[5], time[6]]);
    assert!((0x1234_5678..0x1234_5678 + 60).contains(&time));
}

#[test]
fn the_list_of_parts() {
    let mut b = kcs();
    assert_eq!(b.say(&[0x28, 0x10, 0])[3..], [0, 4, 0]);
    assert_eq!(b.say(&[0x28, 0x10, 1])[2], 0xcc);
    assert_eq!(b.say(&[0x28, 0x12, 0, 0xfd, 3, 1, 2, 3, 4, 5])[2..], [0, 3]);
    assert_eq!(b.say(&[0x28, 0x11, 0, 0xfc, 3, 200])[2..], [0, 4, 0, 1, 2, 3]);
    for at in [[0xff, 3], [0, 4], [0xff, 0xff]] {
        assert_eq!(b.say(&[0x28, 0x11, 0, at[0], at[1], 1])[2], 0xcc);
    }
}

#[test]
fn a_sensor_that_the_guest_plays_and_its_event() {
    let mut b = kcs();
    assert_eq!(b.say(&[0x10, 0x2d, 1])[2], 0xcb);
    assert_eq!(b.say(&[0x10, 0x2d, 200])[2], 0xcb);
    assert_eq!(b.say(&[0x10, 0x2f, 0])[2..], [0, 0x23, 0x6f]);
    assert_eq!(b.say(&[0x10, 0x29, 0])[2..], [0, 0xc0, 0x0f, 1, 0, 0]);
    // It keeps events, and nothing calls yet.
    b.say(&[0x18, 0x2e, 4]);
    assert_eq!(b.say(&[0x18, 0x35])[2], 0x80);
    // The state 1 begins, with three bytes of what happened.
    assert_eq!(b.say(&[0x10, 0x30, 0, 0x51, 0x33, 2, 0, 0, 0, 0xc1, 8, 9])[2], 0);
    assert_eq!(b.say(&[0x10, 0x2b, 0])[2..], [0, 0x33, 0xc0, 2, 0, 0, 0]);
    assert!(b.get(1) & CALLS != 0);
    assert_eq!(b.say(&[0x18, 0x31])[3], 2);
    let event = b.say(&[0x18, 0x35]);
    assert_eq!((event[2], &event[10..]), (0, &[0x20, 0, 4, 0x23, 0, 0x6f, 0xc1, 8, 9][..]));
    assert!(b.get(1) & CALLS == 0);
}

#[test]
fn the_other_controller_answers_who_it_is() {
    let mut b = kcs();
    assert_eq!(b.say(&[0x18, 0x33])[2], 0x80);
    let sum = |b: &[u8]| b.iter().fold(0_u8, |s, b| s.wrapping_add(*b)).wrapping_neg();
    let mut m = vec![0x40, 0x18, 0, 0x20, 0x2e, 1];
    m[2] = sum(&m[..2]);
    m.push(sum(&m[3..]));
    let send = [&[0x18, 0x34, 0], &m[..]].concat();
    assert_eq!(b.say(&send), [0x1c, 0x34, 0]);
    assert!(b.get(1) & CALLS != 0);
    let got = b.say(&[0x18, 0x33]);
    assert_eq!(got[2..5], [0, 0, 0x1e]);
    assert_eq!((sum(&got[4..]), got[13]), (0, 0x51));
    assert!(b.get(1) & CALLS == 0);
    // Whoever never reads them does not fill the memory.
    for _ in 0..16 {
        assert_eq!(b.say(&send)[2], 0);
    }
    assert_eq!(b.say(&send)[2], 0xc4);
}

#[test]
fn the_watchdog_warns_and_then_ends_the_machine() {
    let mut b = kcs();
    assert_eq!(b.say(&[0x18, 0x22])[2], 0x80);
    // What it cannot do is refused.
    for action in [3, 0x11, 0x21] {
        assert_eq!(b.say(&[0x18, 0x24, 4, action, 0, 0, 1, 0])[2], 0xcc);
    }
    // 3 seconds, and it says it 1 second before: then it starts the machine again.
    assert_eq!(b.say(&[0x18, 0x24, 4, 0x31, 1, 0, 30, 0]), [0x1c, 0x24, 0]);
    assert_eq!(b.say(&[0x18, 0x25])[3..], [4, 0x31, 1, 0, 30, 0, 0, 0]);
    b.say(&[0x18, 0x22]);
    assert_eq!(b.say(&[0x18, 0x25])[9..], [20, 0]);
    b.pass(1_900_000_000);
    assert_eq!(b.get(1) & CALLS, 0);
    b.pass(200_000_000);
    assert!(b.get(1) & CALLS != 0 && b.told.lock().unwrap().is_empty());
    assert_eq!(b.say(&[0x18, 0x31])[3], 8);
    b.pass(1_000_000_000);
    assert_eq!(*b.told.lock().unwrap(), [Tell::Restart]);
    // It says that it was it, also after the machine has started again.
    b.machine.reset_all(Reset::Machine);
    assert_eq!(b.say(&[0x18, 0x25])[6], 1 << 4);
    b.pass(10_000_000_000);
    assert_eq!(b.told.lock().unwrap().len(), 1);
}

#[test]
fn the_guest_turns_the_machine_off() {
    let mut b = kcs();
    assert_eq!(b.say(&[0, 2, 2])[2], 0xd5);
    assert_eq!(b.say(&[0, 2, 0])[2], 0);
    assert_eq!(b.say(&[0, 2, 3])[2], 0);
    assert_eq!(*b.told.lock().unwrap(), [Tell::PowerOff, Tell::Restart]);
}

/// A message as it goes by the cable.
fn message(bytes: &[u8]) -> Vec<u8> {
    let sum = bytes.iter().fold(0_u8, |s, b| s.wrapping_add(*b)).wrapping_neg();
    let mut out = Vec::new();
    for b in bytes.iter().chain([&sum]) {
        if matches!(*b, 0xa0 | 0xa1 | 0xaa) { out.extend([0xaa, b | 0x10]) } else { out.push(*b) }
    }
    out.push(0xa0);
    out
}

#[test]
fn a_controller_that_is_another_program() {
    let mut b = bench(KIND.make(&Options(vec![("bmc".into(), "extern".into())])).unwrap());
    let sent = |b: &Bench| std::mem::take(&mut b.end.0.lock().unwrap().out);
    assert_eq!(sent(&b), [0xff, 1, 0xa1, 8, 0x17, 0xa1]);
    b.write_all(&[0x18, 1, 0xa0]);
    assert_eq!(sent(&b), message(&[0, 0x18, 1, 0xa0]));
    // The guest waits.
    assert!(b.get(1) & FULL_IN != 0);
    // A bad one, one of another command, and the good one.
    b.come(&[0, 0x1c, 1, 0, 0, 0xa0]);
    b.come(&message(&[9, 0x1c, 1, 0]));
    assert!(b.get(1) & FULL_IN != 0);
    b.come(&message(&[0, 0x1c, 1, 0, 0xaa, 0xa1]));
    assert_eq!(b.read_all(), [0x1c, 1, 0, 0xaa, 0xa1]);
    // It calls, with the line and without it.
    b.come(&[5, 0xa1, 2, 0xa1]);
    assert!(b.get(1) & CALLS != 0);
    b.come(&[0, 0xa1]);
    assert!(b.get(1) & CALLS == 0 && !b.irq());
    b.come(&[4, 0xa1, 3, 0xa1]);
    assert_eq!(*b.told.lock().unwrap(), [Tell::Restart, Tell::PowerOff]);
    // One that does not answer in 4 seconds, and then does.
    b.write_all(&[0x18, 1]);
    b.pass(4_100_000_000);
    assert_eq!(b.read_all(), [0x1c, 1, 0xc3]);
    b.come(&message(&[1, 0x1c, 1, 0]));
    assert_eq!(b.get(1) & PHASE, IDLE);
    // More than fits, whatever it is.
    b.come(&vec![0x55; 5000]);
    b.come(&[0xa0]);
    // Nobody is there any more.
    b.write_all(&[0x18, 1]);
    let token = b.end.0.lock().unwrap().listens.take().unwrap();
    b.back.answer(token, Answer::Failed);
    assert_eq!(b.read_all(), [0x1c, 1, 0xd2]);
    assert_eq!(b.say(&[0x18, 1]), [0x1c, 1, 0xd2]);
}
