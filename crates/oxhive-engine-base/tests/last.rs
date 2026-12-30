// Own
//! The last copy of a machine that goes to another place: its states and its memory are of the same moment, whoever was in a device then, and whatever comes from outside after it.
#![cfg(feature = "trials")]
use oxhive_engine_base::*;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

state! {
    struct PutsState: "puts", version 1 { puts: u64 }
}
/// Whatever is said to it, it counts one more, and puts that number in the memory of the guest.
struct Puts(PutsState);
const AT: u64 = 0x3000;
const PUT: u16 = 0;
const ASK: u16 = 1;
/// In so many nanoseconds.
const LATER: u16 = 2;
const LINE: u16 = 3;

impl Puts {
    fn put(&mut self, cx: &mut Cx) {
        self.0.puts += 1;
        cx.memory().store_u64(AT, self.0.puts).unwrap();
    }
}
impl Device for Puts {
    const NAME: &'static str = "puts";
    type Setup = ();
    type State = PutsState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Puts(PutsState { puts: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "in", first: 0, count: 4 }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut PutsState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    fn line(&mut self, _: u16, high: bool, cx: &mut Cx) {
        if high {
            self.put(cx);
        }
    }
    fn message(&mut self, line: u16, _: u64, data: u64, cx: &mut Cx) {
        match line {
            ASK => cx.ask(Ask(1), Request::Flush),
            LATER => {
                let at = cx.now().after(data);
                cx.wake(0, Some(at));
            }
            _ => self.put(cx),
        }
    }
    fn answered(&mut self, _: Ask, _: &Answer, cx: &mut Cx) {
        self.put(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.put(cx);
    }
}

/// It keeps what it is asked for, for the test to answer.
struct Keeps(Arc<Mutex<Option<Token>>>);
impl Outside for Keeps {
    fn ask(&mut self, token: Token, _: Request) -> Option<Answer> {
        *self.0.lock().unwrap() = Some(token);
        None
    }
}

struct Made1 {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    memory: Memory,
    back: Back,
    asked: Arc<Mutex<Option<Token>>>,
}
fn made() -> Made1 {
    let memory = Memory::new(vec![Part { start: 0, len: 0x8000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("puts", Made::of::<Puts>(()).unwrap()).unwrap();
    let (asked, mut back) = (Arc::default(), None);
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(Keeps(Arc::clone(&asked)))
    });
    memory.log(true).unwrap();
    Made1 { machine, slot, memory, back: back.unwrap(), asked }
}
impl Made1 {
    fn say(&self, line: u16, data: u64) {
        self.machine.message(&self.slot, line, 0, data);
    }
    fn there(&self) -> u64 {
        self.memory.load_u64(AT).unwrap()
    }
    /// Whether that page is told as changed since the last time.
    fn told(&self) -> bool {
        self.memory.changed().iter().any(|(at, bits)| AT >= *at && bits.get(((AT - at) / 4096 / 64) as usize).is_some_and(|w| w >> ((AT - at) / 4096 % 64) & 1 == 1))
    }
}
/// How many it had put, as its state says.
fn puts(states: &[(String, Vec<u8>)]) -> u64 {
    PutsState::from_bytes(&states[0].1).unwrap().puts
}
fn until(what: &str, mut good: impl FnMut() -> bool) {
    let began = Instant::now();
    while !good() {
        assert!(began.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_micros(100));
    }
}

/// A device has written and has not marked it yet when the last state is asked for: that state waits for it, and the last question tells the page.
#[test]
fn the_last_state_waits_for_who_wrote_and_did_not_mark() {
    let a = made();
    let step = Arc::new(AtomicU32::new(0));
    let its = step.clone();
    a.memory.before_mark(Some(Arc::new(move |_| {
        if its.compare_exchange(0, 1, SeqCst, SeqCst).is_ok() {
            until("nobody lets it go on", || its.load(SeqCst) == 2);
        }
    })));
    for turn in 1..=20 {
        step.store(0, SeqCst);
        std::thread::scope(|threads| {
            threads.spawn(|| a.say(PUT, 0));
            until("it does not write", || step.load(SeqCst) == 1);
            assert_eq!((a.there(), a.told()), (turn, false), "it is written, and nobody says so yet");
            let last = threads.spawn(|| {
                let all = a.machine.take_last().unwrap();
                (puts(&all), a.there(), a.told())
            });
            let began = Instant::now();
            while !last.is_finished() && began.elapsed() < Duration::from_millis(20) {
                std::thread::sleep(Duration::from_millis(1));
            }
            step.store(2, SeqCst);
            assert_eq!(last.join().unwrap(), (turn, turn, true));
        });
        a.machine.goes_on();
    }
}

/// An answer, a message, a line and a timer that come after the last state: the device does not see them, nor does the memory change, until the machine goes on here. Then none is missing.
#[test]
fn nothing_enters_after_the_last_state() {
    let a = made();
    a.say(ASK, 0);
    let token = a.asked.lock().unwrap().take().unwrap();
    let all = a.machine.take_last().unwrap();
    a.say(PUT, 0);
    a.back.answer(token, Answer::Done);
    a.machine.set_line(&a.slot, LINE, true);
    assert_eq!((puts(&all), a.there(), a.told()), (0, 0, false));
    assert_eq!(PutsState::from_bytes(&a.machine.take_one(&a.slot)).unwrap().puts, 0);
    a.machine.goes_on();
    assert_eq!((a.there(), a.told()), (3, true));
    a.say(PUT, 0);
    assert_eq!(a.there(), 4);
}

struct Ends<'a>(&'a Machine);
impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// A timer that the clock had already called when it stopped, and that comes to its device at the same time as the last state: it is in both, the state and the memory, or in none.
#[test]
fn a_timer_that_was_called_is_in_both_or_in_none() {
    let a = made();
    let step = Arc::new(AtomicU32::new(2));
    let its = step.clone();
    a.memory.before_mark(Some(Arc::new(move |_| {
        if its.compare_exchange(0, 1, SeqCst, SeqCst).is_ok() {
            until("nobody lets it go on", || its.load(SeqCst) == 2);
        }
    })));
    let mut after = 0;
    std::thread::scope(|threads| {
        threads.spawn(|| a.machine.serve());
        // Also when the test fails: if not it would never end.
        let _ends = Ends(&a.machine);
        for _ in 0..200 {
            a.machine.clock.start();
            let before = a.there();
            a.say(LATER, 2_000_000);
            step.store(0, SeqCst);
            // The device is busy when its time comes: the clock has called it, and waits.
            threads.spawn(|| a.say(PUT, 0));
            until("it does not write", || step.load(SeqCst) == 1);
            std::thread::sleep(Duration::from_millis(4));
            a.machine.clock.stop();
            let last = threads.spawn(|| {
                let state = puts(&a.machine.take_last().unwrap());
                let first = a.there();
                std::thread::sleep(Duration::from_millis(1));
                (state, first, a.there())
            });
            step.store(2, SeqCst);
            let (state, first, later) = last.join().unwrap();
            assert_eq!((state, state), (first, later), "the state and the memory are not of the same moment");
            after += u32::from(state == before + 1);
            a.machine.goes_on();
            a.machine.clock.start();
            until("its timer is lost", || a.there() == before + 2);
        }
    });
    eprintln!("{after} of 200 timers came after the last state");
}

/// Two devices that move the line of each other without end: a state for looking at is given, and the last one is refused, as something would always be left unsaid. The machine is as it was.
#[test]
fn a_last_state_with_something_unsaid_is_refused() {
    state! { struct TurnsState: "turns", version 1 { high: bool } }
    /// What it leaves is what enters (2), or the contrary (1), or it hears nothing (0).
    struct Turns(TurnsState, Arc<AtomicU32>);
    impl Device for Turns {
        const NAME: &'static str = "turns";
        type Setup = Arc<AtomicU32>;
        type State = TurnsState;
        fn setup(_: &Options) -> Result<Self::Setup, Refused> {
            Ok(Arc::default())
        }
        fn new(goes: Self::Setup) -> Result<Self, Refused> {
            Ok(Turns(TurnsState { high: false }, goes))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![], lines_in: vec![Lines { name: "in", first: 0, count: 1 }], lines_out: vec![Lines { name: "out", first: 0, count: 1 }] }
        }
        fn state(&mut self) -> &mut TurnsState {
            &mut self.0
        }
        fn resume(&mut self, cx: &mut Cx) {
            cx.set(0, self.0.high);
        }
        fn reset(&mut self, _: Reset, _: &mut Cx) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
        fn line(&mut self, _: u16, high: bool, cx: &mut Cx) {
            let how = self.1.load(SeqCst);
            if how > 0 {
                self.0.high = high == (how == 2);
                cx.set(0, self.0.high);
            }
        }
    }
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let goes = Arc::new(AtomicU32::new(1));
    let one = machine.add("one", Made::of::<Turns>(goes.clone()).unwrap()).unwrap();
    let other = machine.add("other", Made::of::<Turns>(Arc::new(AtomicU32::new(2))).unwrap()).unwrap();
    machine.join(&one, 0, &other, 0);
    machine.join(&other, 0, &one, 0);
    machine.set_line(&one, 0, false);
    assert_eq!(machine.take().len(), 2);
    assert!(machine.take_last().unwrap_err().to_string().contains("do not end telling"));
    goes.store(0, SeqCst);
    assert_eq!(machine.step(Ns(1)), Ok(true), "it was not cut");
    assert_eq!(machine.take_last().unwrap().len(), 2);
}

/// The clock of a test does not move a machine that is cut: what is due would be due for ever.
#[test]
fn a_machine_that_is_cut_is_not_moved_by_its_clock() {
    let memory = Memory::new(vec![Part { start: 0, len: 0x8000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("puts", Made::of::<Puts>(()).unwrap()).unwrap();
    machine.message(&slot, LATER, 0, 100);
    machine.take_last().unwrap();
    assert!(machine.step(Ns(200)).is_err() && machine.clock.now() == Ns(0));
    machine.goes_on();
    assert_eq!((machine.step(Ns(200)), memory.load_u64(AT)), (Ok(true), Ok(1)));
}
