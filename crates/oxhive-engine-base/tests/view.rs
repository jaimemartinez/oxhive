// Own
//! A device that has somebody between it and the memory of the guest.
use oxhive_engine_base::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

const PAGE: u64 = 0x1000;
/// Where one of its pages is, in a table of these tests: the address, and what may be done there.
const READ: u64 = 1;
const WRITE: u64 = 2;

/// Eight pages for each of two functions.
#[derive(Default)]
struct Pages {
    of: [[AtomicU64; 8]; 2],
    refused: Mutex<Vec<(u8, u64, bool)>>,
    /// Whoever looks calls `forget` from inside of its own access.
    inside: OnceLock<Weak<Behind>>,
    told: Mutex<Option<Back>>,
}

impl Pages {
    fn set(&self, devfn: usize, page: usize, to: u64) {
        self.of[devfn][page].store(to, SeqCst);
    }
}

impl View for Pages {
    fn at(&self, who: Who, at: u64, _: bool) -> Result<Piece, Beyond> {
        if let Some(b) = self.inside.get().and_then(Weak::upgrade) {
            assert!(b.forget(0, u64::MAX));
        }
        let to = self.of[usize::from(who.devfn)].get((at / PAGE) as usize).ok_or(Beyond)?.load(SeqCst);
        let first = at / PAGE * PAGE;
        Ok(Piece { first, last: first + (PAGE - 1), to: to & !(PAGE - 1), read: to & READ > 0, write: to & WRITE > 0 })
    }
    fn refused(&self, who: Who, at: u64, write: bool) {
        self.refused.lock().unwrap().push((who.devfn, at, write));
        if let Some(b) = &*self.told.lock().unwrap() {
            b.leave(0, at, who.devfn.into());
        }
    }
    fn message(&self, who: Who, at: u64, data: u32) -> Option<(u64, u32)> {
        (data != 0).then_some((at + u64::from(who.devfn), data + 1))
    }
}

state! {
    struct HandState: "hand", version 1 {
        good: Option<bool>,
        heard: Vec<(u64, u64)>,
    }
}
/// It writes eight bytes where the first register says, and sends a message with the second one.
struct Hand(HandState);

impl Device for Hand {
    const NAME: &'static str = "hand";
    type Setup = ();
    type State = HandState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Hand(HandState { good: None, heard: vec![] }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 16).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)], lines_in: vec![Lines { name: "faults", first: 0, count: 1 }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut HandState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.at == 0 {
            self.0.good = Some(cx.memory().write(value, &[0xee; 8]).is_ok());
        } else {
            cx.signal(0xfee0_0000, value as u32);
        }
    }
    fn message(&mut self, _: u16, at: u64, data: u64, _: &mut Cx) {
        self.0.heard.push((at, data));
    }
}

struct Bench {
    m: Arc<Machine>,
    pages: Arc<Pages>,
    hands: [Arc<Slot>; 2],
    behind: [Arc<Behind>; 2],
}

fn bench() -> Bench {
    let memory = Memory::new(vec![Part { start: 0, len: 16 * PAGE, file: None, read_only: false }]).unwrap();
    let m = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let pages = Arc::new(Pages::default());
    let hands = ["a", "b"].map(|n| m.add(n, Made::of::<Hand>(()).unwrap()).unwrap());
    let behind = [0u8, 1].map(|n| Behind::new(pages.clone(), 0, n));
    for (n, (hand, behind)) in hands.iter().zip(&behind).enumerate() {
        m.place(hand, 0, Some((Space::PORTS, 0x100 * n as u64)));
        m.put_behind(hand, behind.clone()).unwrap();
    }
    Bench { m, pages, hands, behind }
}

impl Bench {
    fn seen_by(&self, n: usize) -> Memory {
        let got = Arc::new(Mutex::new(Memory::default()));
        let to = got.clone();
        self.m.watch_memory_of(&self.hands[n], Arc::new(move |m| *to.lock().unwrap() = m.clone()));
        got.lock().unwrap().clone()
    }
    fn order(&self, n: usize, reg: u64, value: u64) -> Option<bool> {
        self.m.door().write(Space::PORTS, 0x100 * n as u64 + reg, &value.to_le_bytes());
        HandState::from_bytes(&self.m.take_one(&self.hands[n])).unwrap().good
    }
}

#[test]
fn what_a_device_sees_is_what_its_view_says() {
    let b = bench();
    assert_eq!(b.order(0, 0, 0x10), Some(false));
    b.pages.set(0, 0, (5 * PAGE) | READ | WRITE);
    assert_eq!(b.order(0, 0, 0x10), Some(true));
    let all = b.m.memory();
    assert_eq!(all.load_u64(5 * PAGE + 0x10), Ok(0xeeee_eeee_eeee_eeee));
    assert_eq!(all.load_u64(0x10), Ok(0));
    // Over two pages that are not together, and over one that is only to read: then nothing is written.
    b.pages.set(0, 1, (2 * PAGE) | READ | WRITE);
    let seen = b.seen_by(0);
    seen.write(PAGE - 2, &[1, 2, 3, 4]).unwrap();
    let mut out = [0; 4];
    seen.read(PAGE - 2, &mut out).unwrap();
    assert_eq!((out, all.load_u16(6 * PAGE - 2), all.load_u16(2 * PAGE)), ([1, 2, 3, 4], Ok(0x0201), Ok(0x0403)));
    b.pages.set(0, 1, (2 * PAGE) | READ);
    assert_eq!(seen.write(PAGE - 2, &[9; 4]), Err(Beyond));
    assert_eq!((all.load_u16(6 * PAGE - 2), seen.load_u16(PAGE)), (Ok(0x0201), Ok(0x0403)));
    assert!(seen.inside(0, 2 * PAGE, false) && !seen.inside(0, 2 * PAGE, true) && !seen.inside(0, 2 * PAGE + 1, false));
    assert!(seen.lend(PAGE - 2, 4, false).is_err());
    assert_eq!((seen.change_u8(1, 1, 2), seen.change_u8(1, 0, 3), seen.load_u8(1), seen.change_u16(PAGE, 0x0403, 1)), (Ok(false), Ok(true), Ok(3), Err(Beyond)));
    // A page that is said to be where there is no memory, or beyond the last address of all.
    for to in [16 * PAGE, u64::MAX - 0xfff] {
        b.pages.set(0, 2, to | READ | WRITE);
        assert_eq!((seen.store_u8(2 * PAGE, 1), seen.read(2 * PAGE + 0xfff, &mut [0; 2])), (Err(Beyond), Err(Beyond)));
    }
    assert_eq!(seen.read(u64::MAX, &mut [0; 1]), Err(Beyond));
}

#[test]
fn a_fault_of_one_function_says_nothing_to_another() {
    let b = bench();
    b.pages.set(1, 0, (3 * PAGE) | READ | WRITE);
    assert_eq!((b.order(0, 0, 8), b.order(1, 0, 8)), (Some(false), Some(true)));
    assert_eq!(*b.pages.refused.lock().unwrap(), [(0, 8, true)]);
    // It is left for a device, also with the lock of that same device held, and the clock takes it there.
    let hand = &b.hands[0];
    b.m.set_outside(hand, |back| {
        *b.pages.told.lock().unwrap() = Some(back);
        struct Nobody;
        impl Outside for Nobody {
            fn ask(&mut self, _: Token, _: Request) -> Option<Answer> {
                None
            }
        }
        Box::new(Nobody)
    });
    b.order(0, 0, 0x20);
    b.m.step(b.m.clock.now()).unwrap();
    assert_eq!(HandState::from_bytes(&b.m.take_one(hand)).unwrap().heard, [(0x20, 0)]);
    assert!(HandState::from_bytes(&b.m.take_one(&b.hands[1])).unwrap().heard.is_empty());
}

#[test]
fn a_message_goes_by_the_view() {
    let b = bench();
    let seen = Arc::new(Mutex::new(vec![]));
    let to = seen.clone();
    b.m.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    for (n, data) in [(0, 5), (1, 5), (1, 0)] {
        b.order(n, 8, data);
    }
    assert_eq!(*seen.lock().unwrap(), [(0xfee0_0000, 6), (0xfee0_0001, 6)]);
}

#[test]
fn nothing_is_written_where_it_was_before() {
    let b = bench();
    let end = Arc::new(AtomicBool::new(false));
    let all = b.m.memory();
    b.pages.set(0, 0, (4 * PAGE) | READ | WRITE);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let seen = b.seen_by(0);
                while !end.load(SeqCst) {
                    let _ = seen.write(0, &[0xee; PAGE as usize]);
                }
            });
        }
        // One of them by its device, whole orders.
        s.spawn(|| {
            let mut door = b.m.door();
            while !end.load(SeqCst) {
                door.write(Space::PORTS, 0, &8u64.to_le_bytes());
            }
        });
        for n in 0..2000u64 {
            let (old, new) = (4 + n % 2, 5 - n % 2);
            b.pages.set(0, 0, (new * PAGE) | READ | WRITE);
            assert!(b.behind[0].forget(0, PAGE - 1));
            // It is of somebody else now.
            all.write(old * PAGE, &[0; PAGE as usize]).unwrap();
            std::thread::yield_now();
            let mut now = [1; PAGE as usize];
            all.read(old * PAGE, &mut now).unwrap();
            assert!(now.iter().all(|b| *b == 0), "at {n}");
        }
        end.store(true, SeqCst);
    });
}

#[test]
fn what_is_lent_is_waited_for_only_if_it_is_not_there_any_more() {
    let b = bench();
    let seen = b.seen_by(0);
    let map = |page, to: u64| b.pages.set(0, page, (to * PAGE) | READ | WRITE);
    map(0, 4);
    map(1, 5);
    let mut lent = vec![];
    seen.lend_all(0x800, PAGE, true, &mut lent).unwrap();
    assert_eq!(lent.iter().map(Lent::len).collect::<Vec<_>>(), [0x800, 0x800]);
    let f = &b.behind[0];
    // The same tables, or others for what is not lent: there is nothing to wait for.
    assert!(f.forget(0, u64::MAX));
    map(2, 6);
    assert!(f.forget(0, u64::MAX));
    map(1, 7);
    assert!(f.forget(0, PAGE - 1) && !f.forget(PAGE, 2 * PAGE - 1) && !f.forget(0, u64::MAX));
    // Two have the same: it is until the last one.
    let copy = lent[1].clone();
    lent.clear();
    assert!(!f.forget(0, u64::MAX));
    drop(copy);
    assert!(f.forget(0, u64::MAX));
    // Several at once, by who they are.
    let all = Behinds::default();
    b.behind.iter().for_each(|b| all.add(b));
    let _one = seen.lend(0, 8, false).unwrap();
    b.pages.set(0, 0, 0);
    assert!(all.forget(|w| w.devfn == 1, 0, u64::MAX) && !all.forget(|_| true, 0, u64::MAX));
}

#[test]
fn whoever_forgets_inside_of_its_own_access_does_not_wait_for_itself() {
    let (done, end) = channel();
    std::thread::spawn(move || {
        let b = bench();
        b.pages.set(0, 0, (4 * PAGE) | READ | WRITE);
        let seen = b.seen_by(0);
        b.pages.inside.set(Arc::downgrade(&b.behind[0])).unwrap();
        seen.write(0, &[1; 8]).unwrap();
        done.send(b.m.memory().load_u8(4 * PAGE)).unwrap();
    });
    assert_eq!(end.recv_timeout(Duration::from_secs(20)).expect("it waits for itself"), Ok(1));
}

#[test]
fn the_memory_of_the_machine_changes_under_a_view() {
    let b = bench();
    b.pages.set(0, 0, (4 * PAGE) | READ | WRITE);
    let told = Arc::new(Mutex::new(vec![]));
    let to = told.clone();
    b.m.watch_memory_of(&b.hands[0], Arc::new(move |m| to.lock().unwrap().push(m.inside(0, 8, true))));
    b.m.set_memory(Memory::new(vec![Part { start: 0, len: PAGE, file: None, read_only: false }]).unwrap());
    assert_eq!((b.order(0, 0, 0), &*told.lock().unwrap()), (Some(false), &vec![true, false]));
    assert!(b.m.put_behind(&b.hands[0], b.behind[0].clone()).is_err());
    b.m.remove(&b.hands[0]);
}
