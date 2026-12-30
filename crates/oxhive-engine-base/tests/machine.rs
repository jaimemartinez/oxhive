// Own
//! Several devices in one machine: lines, places, faults and time.
use oxhive_engine_base::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

state! {
    struct BoxState: "box", version 1 {
        value: u64,
        /// The last level of each line that enters.
        lines: [bool; 4],
        changes: u32,
        at: Option<Ns>,
        fired: Vec<Ns>,
        /// The next calls that fail.
        bad: u32,
    }
}

/// A register, a line that leaves and is as its lowest bit, four that enter, a timer, and what each test needs.
struct Box1 {
    s: BoxState,
    /// It fails as many times as this says, whatever the state is.
    unlucky: Arc<AtomicU32>,
}

const VALUE: u64 = 0;
const TIMER: u64 = 8;
const FAIL: u64 = 16;
const PASS: u64 = 24;
const MOVE: u64 = 32;

impl Device for Box1 {
    const NAME: &'static str = "box";
    type Setup = Arc<AtomicU32>;
    type State = BoxState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(unlucky: Self::Setup) -> Result<Self, Refused> {
        Ok(Box1 { s: BoxState { value: 0, lines: [false; 4], changes: 0, at: None, fired: vec![], bad: 0 }, unlucky })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![
                Area::new("all", 40).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned(),
                Area::new("only of two", 40).works(Size::Two, Size::Two).order(Order::Big),
            ],
            lines_in: vec![Lines { name: "in", first: 0, count: 4 }],
            lines_out: vec![Lines { name: "out", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut BoxState {
        &mut self.s
    }
    fn stays(&self) -> Option<std::borrow::Cow<'static, str>> {
        assert!(self.s.value != 79, "on purpose");
        (self.s.value == 80).then(|| "take 80 out of it".into())
    }
    fn resume(&mut self, cx: &mut Cx) {
        assert!(self.s.bad != 77, "a state that it cannot go on from");
        cx.set(0, self.s.value & 1 == 1);
        cx.wake(0, self.s.at);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = BoxState { value: 0, lines: [false; 4], changes: 0, at: None, fired: vec![], bad: 0 };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        if place.at / 8 * 8 == PASS {
            cx.pass(Space::MEMORY, self.s.value);
        }
        self.s.value >> (8 * (place.at % 8)) & size.mask()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match place.at / 8 * 8 {
            VALUE => {
                let shift = 8 * (place.at % 8);
                self.s.value = value << shift;
                // Before it fails it has already said something, that nobody may see.
                cx.set(0, value & 1 == 1);
                let left = self.unlucky.load(Ordering::Relaxed);
                if left > 0 {
                    self.unlucky.store(left - 1, Ordering::Relaxed);
                    panic!("on purpose");
                }
            }
            TIMER => {
                self.s.at = Some(Ns(value));
                cx.wake(0, self.s.at);
            }
            FAIL => self.s.bad = value as u32,
            PASS => cx.pass(Space::MEMORY, self.s.value),
            _ => cx.place(place.area, Some((Space::MEMORY, value))),
        }
        assert!(self.s.bad != 78, "it always fails after this");
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let l = &mut self.s.lines[usize::from(line)];
        if *l != high {
            *l = high;
            self.s.changes += 1;
        }
        // The first one is copied to the one that leaves, so that several can go one after another.
        if line == 0 {
            self.s.value = high.into();
            cx.set(0, high);
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.s.at = None;
        self.s.fired.push(cx.now());
    }
}

fn machine(held: bool) -> Arc<Machine> {
    let memory = Memory::new(vec![Part { start: 0x1000, len: 0x1000, file: None, read_only: false }]).unwrap();
    Machine::new(Setup { memory, held, nobody_in_ports: 0xff, nobody: 0xaa })
}
fn add(m: &Machine, name: &str, at: u64) -> Arc<Slot> {
    let s = m.add(name, Made::of::<Box1>(Arc::default()).unwrap()).unwrap();
    m.place(&s, 0, Some((Space::MEMORY, at)));
    m.reset(&s, Reset::On);
    s
}
fn state(m: &Machine, s: &Arc<Slot>) -> BoxState {
    BoxState::from_bytes(&m.take_one(s)).unwrap()
}
fn write(d: &mut Door, at: u64, value: u64) {
    d.write(Space::MEMORY, at, &value.to_le_bytes());
}
fn read(d: &mut Door, at: u64) -> u64 {
    let mut b = [0; 8];
    d.read(Space::MEMORY, at, &mut b);
    u64::from_le_bytes(b)
}

#[test]
fn accesses_of_any_width_and_across_edges() {
    let m = machine(true);
    let a = add(&m, "a", 0x2000);
    m.place(&a, 1, Some((Space::PORTS, 0x10)));
    let mut d = m.door();
    write(&mut d, 0x2000, 0x8877_6655_4433_2211);
    assert_eq!(read(&mut d, 0x2000), 0x8877_6655_4433_2211);
    let mut b = [0; 3];
    d.read(Space::MEMORY, 0x2001, &mut b);
    assert_eq!(b, [0x22, 0x33, 0x44]);
    // From the memory to the device, and from the device to nobody.
    d.write(Space::MEMORY, 0x1ffe, &[1, 2]);
    let mut b = [0; 4];
    d.read(Space::MEMORY, 0x1ffe, &mut b);
    assert_eq!(b, [1, 2, 0x11, 0x22]);
    write(&mut d, 0x2000, 0);
    let mut b = [0; 4];
    d.read(Space::MEMORY, 0x2026, &mut b);
    assert_eq!(b, [0, 0, 0xaa, 0xaa]);
    let mut b = [0; 4];
    d.read(Space::MEMORY, u64::MAX - 1, &mut b);
    assert_eq!(b, [0xaa; 4]);
    // An area that only knows two at a time, the highest first.
    write(&mut d, 0x2000, 0x0102);
    let mut b = [0; 1];
    d.read(Space::PORTS, 0x10, &mut b);
    assert_eq!(b, [1]);
    d.read(Space::PORTS, 0x11, &mut b);
    assert_eq!(b, [2]);
    d.write(Space::PORTS, 0x11, &[9]);
    assert_eq!(read(&mut d, 0x2000), 9);
    d.write(Space::PORTS, 0x10, &[9]);
    assert_eq!(read(&mut d, 0x2000), 0x900);
}

/// Notes each access as it comes: nothing else.
/// Each length around the last address of all, and through a device that sends it there. It ends, and what is beyond is of nobody.
#[test]
fn the_last_address_of_all() {
    let m = machine(true);
    let s = add(&m, "one", 0x100);
    let mut d = m.door();
    for space in [Space::MEMORY, Space::PORTS, Space(40)] {
        let nobody = if space == Space::PORTS { 0xff } else { 0xaa };
        for back in 0..20 {
            for len in 0..20 {
                let mut out = vec![1; len];
                d.read(space, u64::MAX - back, &mut out);
                assert!(out.iter().all(|b| *b == nobody), "{len} bytes {back} before the end of {space:?}: {out:?}");
                d.write(space, u64::MAX - back, &out);
            }
        }
    }
    write(&mut d, 0x100 + VALUE, u64::MAX);
    assert_eq!(read(&mut d, 0x100 + PASS), 0xaaaa_aaaa_aaaa_aaaa);
    write(&mut d, 0x100 + PASS, 5);
    // A device that ends in the last one answers for it, and no more.
    m.place(&s, 0, Some((Space::MEMORY, u64::MAX - (s.shape().areas[0].size - 1))));
    let mut out = [0; 3];
    d.read(Space::MEMORY, u64::MAX, &mut out);
    assert_eq!(out[1..], [0xaa; 2]);
}

#[test]
fn how_an_access_is_divided() {
    state! { struct Log: "log", version 1 { seen: Vec<(u8, u8)> } }
    struct D(Log, Area);
    impl Device for D {
        const NAME: &'static str = "log";
        type Setup = Area;
        type State = Log;
        fn setup(_: &Options) -> Result<Area, Refused> {
            Ok(Area::new("a", 8))
        }
        fn new(a: Area) -> Result<Self, Refused> {
            Ok(D(Log { seen: vec![] }, a))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![self.1.clone()], ..Shape::default() }
        }
        fn state(&mut self) -> &mut Log {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {}
        fn read(&mut self, p: Place, size: Size, _: &mut Cx) -> u64 {
            self.0.seen.push((p.at as u8, size as u8));
            u64::MAX
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
    }
    use Size::*;
    let own = Area::new("a", 8);
    for (area, at, len, seen, last) in [
        (own.clone(), 0, 4, vec![(0, 4)], 0xff),
        (own.clone(), 0, 8, vec![(0, 4), (4, 4)], 0xff),
        (own.clone(), 1, 2, vec![(1, 1), (2, 1)], 0xff),
        (own.clone(), 2, 4, vec![(2, 2), (4, 2)], 0xff),
        (own.clone().unaligned(), 1, 4, vec![(1, 4)], 0xff),
        (own.clone().works(One, One), 4, 4, vec![(4, 1), (5, 1), (6, 1), (7, 1)], 0xff),
        (own.clone().works(Four, Four), 6, 2, vec![(4, 4)], 0xff),
        // Too narrow: zeros, and the device does not know.
        (own.clone().accepts(Four, Four), 0, 2, vec![], 0),
        // Beyond its end there is nobody.
        (own.clone(), 6, 4, vec![(6, 2)], 0xaa),
    ] {
        let m = machine(true);
        let s = m.add("s", Made::of::<D>(area.clone()).unwrap()).unwrap();
        m.place(&s, 0, Some((Space(7), 0x100)));
        let mut out = [0x55; 8];
        m.door().read(Space(7), 0x100 + at, &mut out[..len]);
        assert_eq!((Log::from_bytes(&m.take_one(&s)).unwrap().seen, out[len - 1]), (seen, last), "{len} at {at} of {area:?}");
    }
}

/// As the port of PCI at 0xcf8 and that of the restart at 0xcf9.
#[test]
fn whoever_is_where_it_begins_answers() {
    let m = machine(true);
    let (a, b) = (add(&m, "a", 0x2000), add(&m, "b", 0x2001));
    m.rank(&b, 0, 1);
    let mut d = m.door();
    write(&mut d, 0x2000, 0x0403_0201);
    d.write(Space::MEMORY, 0x2001, &[9]);
    let mut four = [0; 4];
    d.read(Space::MEMORY, 0x2000, &mut four);
    assert_eq!((four, state(&m, &a).value, state(&m, &b).value), ([1, 2, 3, 4], 0x0403_0201, 9));
}

#[test]
fn a_device_moves_and_the_highest_is_seen() {
    let m = machine(true);
    let (a, b) = (add(&m, "a", 0x2000), add(&m, "b", 0x3000));
    let mut d = m.door();
    write(&mut d, 0x2000, 1);
    write(&mut d, 0x3000, 2);
    // The guest moves the second one over the first one, eight bytes later.
    write(&mut d, 0x3000 + MOVE, 0x2008);
    assert_eq!((read(&mut d, 0x2000), read(&mut d, 0x2008), read(&mut d, 0x3000)), (1, 2, 0xaaaa_aaaa_aaaa_aaaa));
    m.rank(&a, 0, 1);
    assert_eq!((read(&mut d, 0x2008), read(&mut d, 0x2028)), (1, 2));
    // Where it does not fit it is nowhere, and nothing ends.
    m.rank(&a, 0, -1);
    write(&mut d, 0x2008 + MOVE, u64::MAX - 5);
    assert_eq!((read(&mut d, 0x2008), read(&mut d, u64::MAX - 7)), (1, 0xaaaa_aaaa_aaaa_aaaa));
    m.remove(&a);
    m.remove(&b);
    assert_eq!(read(&mut d, 0x2000), 0xaaaa_aaaa_aaaa_aaaa);
    assert!(m.slots().is_empty());
    add(&m, "a", 0x2000);
    assert!(m.add("a", Made::of::<Box1>(Arc::default()).unwrap()).is_err());
}

#[test]
fn an_access_that_is_for_another() {
    let m = machine(true);
    add(&m, "door", 0x4000);
    add(&m, "a", 0x2000);
    let mut d = m.door();
    write(&mut d, 0x4000, 0x2000);
    write(&mut d, 0x4000 + PASS, 5);
    assert_eq!((read(&mut d, 0x2000), read(&mut d, 0x4000 + PASS)), (5, 5));
    // To itself without end.
    write(&mut d, 0x4000, 0x4000 + PASS);
    assert_eq!(read(&mut d, 0x4000 + PASS), 0xaaaa_aaaa_aaaa_aaaa);
}

#[test]
fn lines_go_from_one_to_another() {
    let m = machine(true);
    let s: Vec<_> = (0..4).map(|n| add(&m, &format!("s{n}"), 0x2000 + n * 0x100)).collect();
    let mut d = m.door();
    // 0 -> 1 -> 2, and 0 and 3 move the same one of 2.
    m.join(&s[0], 0, &s[1], 0);
    m.join(&s[1], 0, &s[2], 0);
    m.join(&s[0], 0, &s[2], 1);
    m.join(&s[3], 0, &s[2], 1);
    write(&mut d, 0x2000, 1);
    assert_eq!(state(&m, &s[2]).lines, [true, true, false, false]);
    write(&mut d, 0x2300, 1);
    write(&mut d, 0x2000, 0);
    assert_eq!(state(&m, &s[2]).lines, [false, true, false, false]);
    write(&mut d, 0x2300, 0);
    assert_eq!((state(&m, &s[2]).lines, state(&m, &s[2]).changes), ([false; 4], 4));
    // Joined when it is already high, and gone while it is.
    write(&mut d, 0x2300, 1);
    m.join(&s[3], 0, &s[1], 2);
    assert!(state(&m, &s[1]).lines[2]);
    m.remove(&s[3]);
    assert!(!state(&m, &s[1]).lines[2] && !state(&m, &s[2]).lines[1]);
}

#[test]
fn a_whole_machine_goes_to_another() {
    let make = || {
        let m = machine(true);
        let s: Vec<_> = (0..3).map(|n| add(&m, &format!("s{n}"), 0x2000 + n * 0x100)).collect();
        m.join(&s[0], 0, &s[1], 0);
        m.join(&s[1], 0, &s[2], 1);
        (m, s)
    };
    let (m, s) = make();
    let mut d = m.door();
    write(&mut d, 0x2000, 1);
    write(&mut d, 0x2100 + TIMER, 500);
    m.step(Ns(100)).unwrap();
    let states = m.take();
    let (n, t) = make();
    // One that is not good changes nothing.
    let before = n.take();
    for bad in 0..3 {
        let mut wrong = states.clone();
        wrong[bad].1.pop();
        assert!(n.put(&wrong).is_err());
        assert!(n.put(&states[..bad]).is_err());
        assert_eq!(n.take(), before);
    }
    n.clock.set(m.clock.now()).unwrap();
    n.put(&states).unwrap();
    assert_eq!(n.take(), states, "and nobody saw a line move");
    let mut e = n.door();
    for (m, d) in [(&m, &mut d), (&n, &mut e)] {
        write(d, 0x2000, 0);
        m.step(Ns(1000)).unwrap();
    }
    assert_eq!(n.take(), m.take());
    assert_eq!(state(&n, &t[1]).fired, [Ns(500)]);
    // Back again, in the same one.
    m.clock.set(Ns(100)).unwrap();
    m.put(&states).unwrap();
    assert_eq!(m.take(), states);
    let _ = s;
}

#[test]
fn a_device_that_fails_starts_again() {
    let m = machine(true);
    let unlucky = Arc::new(AtomicU32::new(0));
    let s = m.add("s", Made::of::<Box1>(unlucky.clone()).unwrap()).unwrap();
    m.place(&s, 0, Some((Space::MEMORY, 0x2000)));
    let other = add(&m, "other", 0x3000);
    m.join(&s, 0, &other, 1);
    m.reset(&s, Reset::On);
    let mut d = m.door();
    write(&mut d, 0x2000, 4);
    // Once: the guest does not notice.
    unlucky.store(1, Ordering::Relaxed);
    write(&mut d, 0x2000, 7);
    assert_eq!((read(&mut d, 0x2000), state(&m, &other).changes, s.spent().failures, s.spent().left_out), (7, 1, 1, 0));
    // Twice: that write is left out, whole.
    unlucky.store(2, Ordering::Relaxed);
    write(&mut d, 0x2000, 8);
    assert_eq!((read(&mut d, 0x2000), state(&m, &other).changes, s.spent().failures, s.spent().left_out), (7, 1, 3, 1));
    // Even a state that it cannot go on from: it is turned on again.
    write(&mut d, 0x2000 + FAIL, 77);
    unlucky.store(1, Ordering::Relaxed);
    write(&mut d, 0x2000, 9);
    assert_eq!((read(&mut d, 0x2000), s.spent().fresh, state(&m, &other).lines[1]), (9, 1, true));
    write(&mut d, 0x2000 + FAIL, 78);
    assert_eq!(state(&m, &s).bad, 0);
    assert!(m.put_one(&s, &[1, 2, 3]).is_err());
}

#[test]
fn time_goes_in_order_and_later_is_not_too_early() {
    let m = machine(true);
    let s: Vec<_> = (0..3).map(|n| add(&m, &format!("s{n}"), 0x2000 + n * 0x100)).collect();
    let mut d = m.door();
    assert_eq!(m.next_due(), None);
    for (n, at) in [(0, 300), (1, 100), (2, 200), (1, 400)] {
        write(&mut d, 0x2000 + n * 0x100 + TIMER, at);
    }
    assert_eq!(m.next_due(), Some(Ns(200)));
    assert_eq!(m.step(Ns(350)), Ok(true));
    assert_eq!((state(&m, &s[0]).fired, state(&m, &s[1]).fired, state(&m, &s[2]).fired), (vec![Ns(300)], vec![], vec![Ns(200)]));
    assert_eq!((m.next_due(), m.step(Ns(1))), (Some(Ns(400)), Ok(false)));
    assert_eq!(m.clock.now(), Ns(350));
}

#[test]
fn the_clock_of_a_machine_that_runs() {
    let m = machine(false);
    let s = add(&m, "s", 0x2000);
    let serving = {
        let m = m.clone();
        std::thread::spawn(move || m.serve())
    };
    let mut d = m.door();
    write(&mut d, 0x2000 + TIMER, 20_000_000);
    std::thread::sleep(Duration::from_millis(60));
    assert!(state(&m, &s).fired.is_empty(), "the machine is stopped, and its time too");
    m.clock.start();
    let begun = std::time::Instant::now();
    while state(&m, &s).fired.is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(state(&m, &s).fired[0] >= Ns(20_000_000));
    assert!(m.step(Ns(u64::MAX >> 3)).is_err());
    m.end();
    serving.join().unwrap();
}

/// Many threads write in two devices joined in a ring, and in the lines of each other. Nobody waits for ever, and at the end each one knows the last level of the other.
#[test]
fn nobody_waits_for_another_for_ever() {
    let m = machine(false);
    let (a, b) = (add(&m, "a", 0x2000), add(&m, "b", 0x3000));
    m.join(&a, 0, &b, 1);
    m.join(&b, 0, &a, 1);
    std::thread::scope(|s| {
        for t in 0..4u64 {
            let mut d = m.door();
            s.spawn(move || {
                for n in 0..20_000 {
                    write(&mut d, if (n + t) % 2 == 0 { 0x2000 } else { 0x3000 }, n / 3);
                }
            });
        }
    });
    let (x, y) = (state(&m, &a), state(&m, &b));
    assert_eq!((x.value & 1 == 1, y.value & 1 == 1), (y.lines[1], x.lines[1]));
    assert_eq!(a.spent().calls[1] + b.spent().calls[1], 80_000);
}

/// It says so once for each call that asked for something, after all of it, and never for one that failed and did not happen.
#[test]
fn whoever_is_asked_knows_when_that_is_all() {
    struct Hears(Arc<Mutex<Vec<u64>>>);
    impl Outside for Hears {
        fn ask(&mut self, token: Token, _: Request) -> Option<Answer> {
            self.0.lock().unwrap().push(token.ask.0);
            None
        }
        fn asked(&mut self) {
            self.0.lock().unwrap().push(0);
        }
    }
    state! { struct S: "many", version 1 { next: Ask, way: Vec<Ask> } }
    struct D(S);
    impl Device for D {
        const NAME: &'static str = "many";
        type Setup = ();
        type State = S;
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(D(S { next: Ask(1), way: vec![] }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("all", 8)], lines_in: vec![], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut S {
            &mut self.0
        }
        fn resume(&mut self, cx: &mut Cx) {
            for a in &self.0.way {
                cx.ask(*a, Request::Flush);
            }
        }
        fn reset(&mut self, _: Reset, _: &mut Cx) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
            for _ in 0..value & 7 {
                let a = self.0.next.take();
                self.0.way.push(a);
                cx.ask(a, Request::Flush);
            }
            assert!(value < 8, "on purpose");
        }
    }
    let m = machine(true);
    let s = m.add("d", Made::of::<D>(()).unwrap()).unwrap();
    m.place(&s, 0, Some((Space::MEMORY, 0x100)));
    let heard = Arc::new(Mutex::new(vec![]));
    m.set_outside(&s, |_| Box::new(Hears(heard.clone())));
    m.reset(&s, Reset::On);
    let mut d = m.door();
    let mut writes = |value: u8| {
        d.write(Space::MEMORY, 0x100, &[value]);
        std::mem::take(&mut *heard.lock().unwrap())
    };
    assert_eq!(writes(3), [1, 2, 3, 0]);
    assert_eq!(writes(0), []);
    assert_eq!(writes(1), [4, 0]);
    let state = m.take_one(&s);
    m.put_one(&s, &state).unwrap();
    assert_eq!(writes(0), [1, 2, 3, 4, 0]);
    let after = writes(8 | 2);
    assert!(!after.contains(&5) && after.iter().filter(|a| **a == 0).count() <= 1, "{after:?}");
}

#[test]
fn who_sends_a_message_knows_whether_there_was_anything() {
    state! { struct S: "quiet", version 1 { heard: u64 } }
    struct D(S);
    impl Device for D {
        const NAME: &'static str = "quiet";
        type Setup = ();
        type State = S;
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(D(S { heard: 0 }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![], lines_in: vec![Lines { name: "in", first: 0, count: 1 }], lines_out: vec![Lines { name: "out", first: 0, count: 1 }] }
        }
        fn state(&mut self) -> &mut S {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
        fn message(&mut self, _: u16, at: u64, _: u64, cx: &mut Cx) {
            self.0.heard += 1;
            match at {
                1 => cx.ask(Ask(1), Request::Flush),
                2 => cx.wake(0, Some(Ns(1 << 40))),
                3 => cx.set(0, true),
                4 => {
                    cx.ask(Ask(2), Request::Flush);
                    panic!("on purpose");
                }
                _ => {}
            }
        }
    }
    let m = machine(true);
    let s = m.add("d", Made::of::<D>(()).unwrap()).unwrap();
    m.reset(&s, Reset::On);
    let had = |at| m.message(&s, 0, at, 0);
    // Only its state changed; it asked; it put a timer; it moved a line; it did nothing in the end; and it is not there.
    assert_eq!([0, 1, 2, 3, 4].map(had), [false, true, true, true, false]);
    m.remove(&s);
    assert!(!had(1));
}

#[test]
fn what_is_asked_is_answered_once() {
    struct Slow(Arc<Mutex<Vec<Token>>>, Arc<Mutex<Vec<Token>>>);
    impl Outside for Slow {
        fn ask(&mut self, token: Token, _: Request) -> Option<Answer> {
            self.0.lock().unwrap().push(token);
            None
        }
        fn forget(&mut self, token: Token) {
            self.1.lock().unwrap().push(token);
        }
    }
    state! { struct S: "asks", version 1 { next: Ask, way: Option<Ask>, answers: u32, unknown: bool } }
    struct D(S);
    impl Device for D {
        const NAME: &'static str = "asks";
        type Setup = ();
        type State = S;
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(D(S { next: Ask(1), way: None, answers: 0, unknown: false }))
        }
        fn shape(&self) -> Shape {
            Shape::default()
        }
        fn state(&mut self) -> &mut S {
            &mut self.0
        }
        fn resume(&mut self, cx: &mut Cx) {
            // This one must not be done twice.
            if let Some(a) = self.0.way {
                cx.unsure(a);
            }
        }
        fn reset(&mut self, _: Reset, cx: &mut Cx) {
            let a = self.0.next.take();
            self.0.way = Some(a);
            cx.ask(a, Request::Flush);
        }
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
        fn answered(&mut self, _: Ask, answer: &Answer, _: &mut Cx) {
            assert!(*answer != Answer::Break, "it always fails with this one");
            self.0.way = None;
            self.0.answers += 1;
            self.0.unknown = *answer == Answer::Unknown;
        }
    }
    let m = machine(true);
    let s = m.add("d", Made::of::<D>(()).unwrap()).unwrap();
    let (asked, forgotten) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    let mut back = None;
    m.set_outside(&s, |b| {
        back = Some(b);
        Box::new(Slow(asked.clone(), forgotten.clone()))
    });
    let back = back.unwrap();
    let get = || S::from_bytes(&m.take_one(&s)).unwrap();
    m.reset(&s, Reset::On);
    let first = asked.lock().unwrap()[0];
    let with_it = m.take_one(&s);
    back.answer(first, Answer::Done);
    back.answer(first, Answer::Done);
    assert_eq!((get().answers, get().unknown, s.spent().answers), (1, false, 1));
    // Back to when it was under way: it is not asked again, and the answer to the one of before is not for this one.
    m.put_one(&s, &with_it).unwrap();
    back.answer(first, Answer::Done);
    assert_eq!((get().answers, get().unknown, asked.lock().unwrap().len()), (1, true, 1));
    // An answer that it fails with every time is a failure of what it asked, and it goes on.
    m.reset(&s, Reset::Bus);
    let second = asked.lock().unwrap()[1];
    back.answer(second, Answer::Break);
    assert_eq!((get().answers, get().way, get().unknown, s.spent().left_out, asked.lock().unwrap().len()), (2, None, false, 1, 2));
    assert!(s.under_way().is_empty());
    // Taken out with one under way: whoever does it is told that it is not wanted, and its answer is for nobody.
    m.reset(&s, Reset::Bus);
    let third = asked.lock().unwrap()[2];
    forgotten.lock().unwrap().clear();
    m.remove(&s);
    assert_eq!(*forgotten.lock().unwrap(), [third]);
    back.answer(third, Answer::Done);
    assert!(s.under_way().is_empty() && m.slot("d").is_none());
}

const RAM: Space = Space(8);
const BUS: Space = Space(9);

fn window(at: u64, len: u64, rank: i32, shows: (Space, u64)) -> Window {
    Window { space: Space::MEMORY, at, len, rank, shows, read_only: false, written: None }
}

/// As a board does it: the memory is in a space of its own, a bus in another one, and the processors see pieces of both.
#[test]
fn windows_and_what_is_seen_through_them() {
    let memory = Memory::new(vec![Part { start: 0, len: 0x10000, file: None, read_only: false }]).unwrap();
    let m = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xaa });
    m.set_memory_of(RAM, memory);
    m.window(0, Some(window(0, 0x8000, -1, (RAM, 0))));
    m.window(1, Some(window(0x10_0000, 0x8000, -1, (RAM, 0x8000))));
    m.window(2, Some(window(0, u64::MAX, -2, (BUS, 0))));
    let mut d = m.door();
    // Across what is one memory in two places, and out of it.
    d.write(RAM, 0x7ffc, &[1, 2, 3, 4, 5, 6, 7, 8]);
    let mut b = [0; 8];
    d.read(Space::MEMORY, 0x7ffc, &mut b);
    assert_eq!(b, [1, 2, 3, 4, 0xaa, 0xaa, 0xaa, 0xaa]);
    d.read(Space::MEMORY, 0x10_0000, &mut b[..4]);
    assert_eq!(b[..4], [5, 6, 7, 8]);
    assert_eq!(m.memory().load_u32(0x10_0000), Ok(0x0807_0605));
    assert_eq!(m.memory().pieces().map(|(at, lent, read_only)| (at, lent.len(), read_only)).collect::<Vec<_>>(), [(0, 0x8000, false), (0x10_0000, 0x8000, false)]);

    // A device of the bus is seen where nothing is over it.
    let a = m.add("a", Made::of::<Box1>(Arc::default()).unwrap()).unwrap();
    m.reset(&a, Reset::On);
    m.place(&a, 0, Some((BUS, 0x4000)));
    write(&mut d, 0x4000, 7);
    assert_eq!((state(&m, &a).value, read(&mut d, 0x4000)), (0, 7));
    m.window(3, Some(window(0x4000, 0x1000, 0, (BUS, 0x4000))));
    write(&mut d, 0x4000, 9);
    assert_eq!((state(&m, &a).value, read(&mut d, 0x4000)), (9, 9));
    // Where the bus has nobody the memory goes on being seen, and what is under the device is not for the others.
    write(&mut d, 0x4100, 3);
    assert_eq!((read(&mut d, 0x4100), m.memory().load_u64(0x4100), m.memory().load_u64(0x4000)), (3, Ok(3), Err(Beyond)));

    // Only to read: the device and the memory.
    m.window(3, Some(Window { read_only: true, ..window(0x4000, 0x1000, 0, (BUS, 0x4000)) }));
    write(&mut d, 0x4000, 1);
    assert_eq!((state(&m, &a).value, read(&mut d, 0x4000)), (9, 9));
    m.window(4, Some(Window { read_only: true, ..window(0x2000, 0x1000, 0, (RAM, 0x2000)) }));
    write(&mut d, 0x2000, 1);
    assert_eq!((read(&mut d, 0x2000), m.memory().store_u8(0x2000, 1)), (0, Err(Beyond)));
    m.window(4, None);
    write(&mut d, 0x2000, 1);
    assert_eq!(read(&mut d, 0x2000), 1);

    // One that shows itself, near or far, and ones that do not fit.
    m.window(5, Some(window(0x7000_0000, 0x1000, 0, (Space::MEMORY, 0))));
    m.window(6, Some(Window { space: BUS, ..window(0x7100_0000, 0x1000, 0, (Space::MEMORY, 0)) }));
    m.window(7, Some(window(u64::MAX, 2, 0, (RAM, 0))));
    m.window(8, Some(window(0x7200_0000, 0x1000, 0, (RAM, u64::MAX - 5))));
    m.window(9, Some(window(0x7300_0000, 0, 0, (RAM, 0))));
    for at in [0x7000_0000, 0x7100_0000, 0x7200_0000, 0x7300_0000, u64::MAX - 7] {
        assert_eq!(read(&mut d, at), 0xaaaa_aaaa_aaaa_aaaa, "{at:#x}");
    }
    // From the bus the memory is seen by the sixth one.
    d.read(BUS, 0x7100_2000, &mut b);
    assert_eq!(b, [0xaa; 8]);
    d.write(BUS, 0x7100_0010, &[6]);
    assert_eq!(read(&mut d, 0x10), 6);
}

#[test]
fn whoever_watches_the_memory_is_told_when_it_changes() {
    let m = machine(true);
    let told = Arc::new(Mutex::new(Vec::new()));
    let t = told.clone();
    m.watch_memory(Space::MEMORY, Arc::new(move |now| t.lock().unwrap().push(now.pieces().map(|(at, lent, _)| (at, lent.len())).collect::<Vec<_>>())));
    // It is in the middle of the memory, moves out of it, and moves where there is none.
    let a = add(&m, "a", 0x1800);
    let mut d = m.door();
    write(&mut d, 0x1800 + MOVE, 0x5000);
    write(&mut d, 0x5000 + MOVE, 0x6000);
    m.remove(&a);
    assert_eq!(*told.lock().unwrap(), [vec![(0x1000, 0x1000)], vec![(0x1000, 0x800), (0x1828, 0x7d8)], vec![(0x1000, 0x1000)]]);
}

#[test]
fn whoever_watches_an_area_is_told_where_the_guest_sees_it() {
    let m = machine(true);
    let told = Arc::new(Mutex::new(Vec::new()));
    let a = add(&m, "a", 0x1800);
    let t = told.clone();
    m.watch_area(&a, 0, Arc::new(move |now| t.lock().unwrap().push(now.iter().map(|s| (s.first, s.last, s.from)).collect::<Vec<_>>())));
    let mut d = m.door();
    write(&mut d, 0x1800 + MOVE, 0x5000);
    // A half of it also through a bus, and then something that does not touch it.
    let show = |at, from| Window { space: Space::MEMORY, at, len: 0x14, shows: (BUS, from), rank: 0, read_only: false, written: None };
    m.place(&a, 0, Some((BUS, 0x40)));
    m.window(1, Some(show(0x7000, 0x54)));
    m.window(2, Some(show(0x8000, 0x1000)));
    m.window(1, None);
    m.remove(&a);
    assert_eq!(*told.lock().unwrap(), [vec![(0x1800, 0x1827, 0)], vec![(0x5000, 0x5027, 0)], vec![], vec![(0x7000, 0x7013, 0x14)], vec![]]);
}

state! {
    struct FlashState: "flash", version 1 {
        /// Where, how wide and what.
        heard: Vec<(u64, u64)>,
    }
}
/// It is memory for who reads it, and hears what is written in it.
struct Flash(FlashState);

impl Device for Flash {
    const NAME: &'static str = "flash";
    type Setup = ();
    type State = FlashState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Flash(FlashState { heard: vec![] }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 0x1000)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut FlashState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.window(0, Some(Window { read_only: true, written: Some(0), ..window(0x4000, 0x1000, 1, (RAM, 0x4000)) }));
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        self.0.heard.push((place.at, value));
    }
}

state! {
    struct LocksState: "locks", version 1 {
        at: u64,
        wrote: Option<bool>,
    }
}
/// With its first register it closes 4 KiB of the memory, or none with a 0; with the second one it writes a byte there by itself.
struct Locks(LocksState);

impl Device for Locks {
    const NAME: &'static str = "locks";
    type Setup = ();
    type State = LocksState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Locks(LocksState { at: 0, wrote: None }))
    }
    fn shape(&self) -> Shape {
        // Whole: in two halves the second one would write somewhere else.
        Shape { areas: vec![Area::new("all", 16).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut LocksState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.close(0, (self.0.at != 0).then_some((self.0.at, 0x1000)));
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.0.at = 0;
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.at == 0 {
            self.0.at = value;
            self.resume(cx);
        } else {
            self.0.wrote = Some(cx.memory().write(value, &[9]).is_ok());
        }
    }
}

#[test]
fn memory_that_is_closed_to_the_devices() {
    let memory = Memory::new(vec![Part { start: 0, len: 0x10000, file: None, read_only: false }]).unwrap();
    let m = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0xaa });
    let [one, other] = ["one", "other"].map(|n| m.add(n, Made::of::<Locks>(()).unwrap()).unwrap());
    m.place(&one, 0, Some((Space::PORTS, 0x100)));
    m.place(&other, 0, Some((Space::PORTS, 0x200)));
    let told = Arc::new(Mutex::new(vec![]));
    let t = told.clone();
    m.watch_open_memory(Arc::new(move |m| t.lock().unwrap().push(m.pieces().map(|(at, lent, _)| (at, lent.len())).collect::<Vec<_>>())));
    let mut d = m.door();
    let mut writes = |at: u64| {
        d.write(Space::PORTS, 0x208, &at.to_le_bytes());
        LocksState::from_bytes(&m.take_one(&other)).unwrap().wrote.unwrap()
    };
    assert!(writes(0x4000));
    m.door().write(Space::PORTS, 0x100, &0x4000u64.to_le_bytes());
    assert_eq!([0x3fff, 0x4000, 0x4fff, 0x5000].map(&mut writes), [true, false, false, true]);
    // One that begins before it does not go in either, nor is a part of it written.
    assert_eq!(m.open_memory().write(0x3fff, &[1, 1]), Err(Beyond));
    // Those of the processors are as they were.
    m.door().write(Space::MEMORY, 0x4800, &[7]);
    assert_eq!(m.memory().load_u8(0x4800), Ok(7));
    assert_eq!(m.memory().pieces().count(), 1);
    assert_eq!(*told.lock().unwrap(), [vec![(0, 0x10000)], vec![(0, 0x4000), (0x5000, 0xb000)]]);
    // It goes with the state, and with the device.
    let state = m.take_one(&one);
    m.reset(&one, Reset::Machine);
    assert!(writes(0x4000));
    m.put_one(&one, &state).unwrap();
    assert!(!writes(0x4000));
    m.remove(&one);
    assert!(writes(0x4000));
}

#[test]
fn a_flash_is_memory_and_hears_what_is_written() {
    let memory = Memory::new(vec![Part { start: 0, len: 0x10000, file: None, read_only: false }]).unwrap();
    memory.write(0x4000, &[7; 0x1000]).unwrap();
    let m = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xaa });
    m.set_memory_of(RAM, memory);
    m.window(0, Some(window(0, 0x8000, 0, (RAM, 0))));
    let s = m.add("flash", Made::of::<Flash>(()).unwrap()).unwrap();
    m.reset(&s, Reset::On);
    let mut d = m.door();
    d.write(Space::MEMORY, 0x4010, &[1, 2]);
    // The first two are of the memory before it.
    d.write(Space::MEMORY, 0x3ffe, &[5, 6, 3, 4]);
    let mut b = [0; 6];
    d.read(Space::MEMORY, 0x3ffe, &mut b);
    assert_eq!(b, [5, 6, 7, 7, 7, 7]);
    let heard = || FlashState::from_bytes(&m.take_one(&s)).unwrap().heard;
    assert_eq!(heard(), [(0x10, 0x0201), (0, 0x0403)]);
    // Another one over it, and a bus that is only read.
    m.window(1, Some(window(0x4000, 0x20, 2, (RAM, 0))));
    m.window(2, Some(Window { space: BUS, read_only: true, ..window(0, 0x8000, 0, (Space::MEMORY, 0)) }));
    d.write(Space::MEMORY, 0x4010, &[9]);
    d.write(BUS, 0x4040, &[9]);
    assert_eq!(heard().len(), 2);
    d.write(Space::MEMORY, 0x4fff, &[8]);
    assert_eq!(heard()[2..], [(0xfff, 8)]);
}

state! {
    struct TalkState: "talk", version 1 {
        heard: Vec<(u64, u64)>,
        high: bool,
        bad: bool,
    }
}

/// It answers what it hears by the line that leaves it, with one less, until it is 0.
struct Talk {
    s: TalkState,
}

impl Device for Talk {
    const NAME: &'static str = "talk";
    type Setup = ();
    type State = TalkState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Talk { s: TalkState { heard: vec![], high: false, bad: false } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 8)], lines_in: vec![Lines { name: "in", first: 0, count: 1 }], lines_out: vec![Lines { name: "out", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut TalkState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        // It should not, and nobody hears it.
        cx.send(0, 999, 0);
    }
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = TalkState { heard: vec![], high: false, bad: false };
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match place.at {
            0 => {
                cx.send(0, 1, value);
                cx.set(0, true);
                cx.send(0, 2, 0);
            }
            4 => cx.signal(0xfee0_0000, value as u32),
            _ => self.s.bad = true,
        }
    }
    fn line(&mut self, _: u16, high: bool, _: &mut Cx) {
        self.s.high = high;
    }
    fn message(&mut self, _: u16, at: u64, data: u64, cx: &mut Cx) {
        if at == 2 {
            assert!(self.s.high, "the line went up before this was said");
        }
        self.s.heard.push((at, data));
        if data > 0 && at == 1 {
            cx.send(0, at, data - 1);
        }
        assert!(!self.s.bad, "on purpose");
    }
}

fn two_joined(held: bool) -> (Arc<Machine>, [Arc<Slot>; 2]) {
    let m = machine(held);
    let [a, b] = ["a", "b"].map(|n| {
        let s = m.add(n, Made::of::<Talk>(()).unwrap()).unwrap();
        m.reset(&s, Reset::On);
        s
    });
    m.place(&a, 0, Some((Space::PORTS, 0)));
    m.place(&b, 0, Some((Space::PORTS, 8)));
    m.join(&a, 0, &b, 0);
    m.join(&b, 0, &a, 0);
    (m, [a, b])
}
fn talk(m: &Machine, s: &Arc<Slot>) -> TalkState {
    TalkState::from_bytes(&m.take_one(s)).unwrap()
}

#[test]
fn two_that_speak_by_a_line() {
    let (m, [a, b]) = two_joined(true);
    let heard = |s: &Arc<Slot>| talk(&m, s).heard;
    let mut d = m.door();
    d.write(Space::PORTS, 0, &[3, 0, 0, 0]);
    assert_eq!((heard(&a), heard(&b)), (vec![(1, 2), (1, 0)], vec![(1, 3), (2, 0), (1, 1)]));
    // Put back, it says nothing again.
    m.put(&m.take()).unwrap();
    assert_eq!((heard(&a).len(), heard(&b).len()), (2, 3));
    // An interrupt that is a message.
    m.signals_to(&b, 0);
    d.write(Space::PORTS, 4, &[7, 0, 0, 0]);
    assert_eq!(heard(&b).last(), Some(&(0xfee0_0000, 7)));
    // What a call that fails said, nobody hears.
    d.write(Space::PORTS, 9, &[1]);
    m.message(&b, 0, 1, 1);
    assert_eq!((b.spent().failures, b.spent().left_out), (2, 1));
    assert_eq!((heard(&a).len(), heard(&b).len()), (2, 4));
}

#[test]
fn whoever_watches_what_enters_is_told_and_it_enters() {
    struct Hears(Mutex<Vec<(u16, bool)>>);
    impl Sink for Hears {
        fn line(&self, line: u16, high: bool) {
            self.0.lock().unwrap().push((line, high));
        }
        fn message(&self, _: u16, _: u64, _: u64) -> bool {
            false
        }
    }
    let (m, [a, b]) = two_joined(true);
    let hears = Arc::new(Hears(Mutex::default()));
    m.watch_in(&b, 0, 1, hears.clone());
    m.door().write(Space::PORTS, 0, &[0; 4]);
    m.set_line(&b, 0, false);
    assert_eq!(*hears.0.lock().unwrap(), [(0, true), (0, false)]);
    assert!(!talk(&m, &b).high && talk(&m, &b).heard.len() == 2 && talk(&m, &a).heard.is_empty());
}

#[test]
fn a_line_that_is_high_is_told_after_a_reset() {
    let (m, [a, b]) = two_joined(true);
    m.door().write(Space::PORTS, 0, &[0; 4]);
    assert!(talk(&m, &b).high && !talk(&m, &a).high);
    m.reset(&b, Reset::Bus);
    assert!(talk(&m, &b).high && talk(&m, &b).heard.is_empty());
}

/// While others go on speaking, the states of all are of one same instant: each thing that was said has come, once.
#[test]
fn all_are_taken_at_once() {
    let (m, [a, _]) = two_joined(false);
    std::thread::scope(|s| {
        let speaks = s.spawn(|| (0..300).for_each(|_| _ = m.message(&a, 0, 1, 9)));
        while !speaks.is_finished() {
            let all: Vec<_> = m.take().iter().map(|(_, s)| TalkState::from_bytes(s).unwrap().heard.len()).collect();
            assert_eq!(all[0], all[1]);
        }
    });
}

/// Every `unsafe` of the engine, counted. A new one needs its reason where it is, and this number.
#[test]
fn devices_come_and_go_while_others_are_used() {
    let m = machine(true);
    let stays = add(&m, "stays", 0x100);
    let ends = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let mut d = m.door();
                while !ends.load(Ordering::Relaxed) {
                    // It is there, it has just been taken out, or it is not; there is nothing else.
                    let mut out = [0; 8];
                    d.read(Space::MEMORY, 0x200 + VALUE, &mut out);
                    assert!(out == [0xaa; 8] || out == [0xff; 8] || u64::from_le_bytes(out) <= 1, "{out:?}");
                    if let Some(s) = m.slot("comes") {
                        m.set_line(&s, 0, true);
                        m.take_one(&s);
                    }
                    assert!(m.slots().iter().any(|s| Arc::ptr_eq(s, &stays)));
                }
            });
        }
        for _ in 0..500 {
            let comes = add(&m, "comes", 0x200);
            std::thread::yield_now();
            m.remove(&comes);
        }
        ends.store(true, Ordering::Relaxed);
    });
    assert!(m.slot("comes").is_none());
}

state! {
    struct LateState: "late", version 1 {
        writes: u8,
    }
}
/// It goes to another place when it is written to, after waiting for whoever has its lock.
struct Late(LateState, Arc<Mutex<()>>);
impl Device for Late {
    const NAME: &'static str = "late";
    type Setup = Arc<Mutex<()>>;
    type State = LateState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(waits: Self::Setup) -> Result<Self, Refused> {
        Ok(Late(LateState { writes: 0 }, waits))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", 8).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut LateState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        7
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        drop(self.1.lock().unwrap());
        cx.place(0, Some((Space::MEMORY, value)));
    }
}

#[test]
fn whoever_was_taken_out_moves_nobody() {
    let m = machine(true);
    let waits: Arc<Mutex<()>> = Arc::default();
    let old = m.add("old", Made::of::<Late>(waits.clone()).unwrap()).unwrap();
    m.place(&old, 0, Some((Space::MEMORY, 0x4000)));
    let held = waits.lock().unwrap();
    std::thread::scope(|s| {
        s.spawn(|| write(&mut m.door(), 0x4000, 0x5000));
        // It is in the middle of its call: whoever takes it out waits for that, with its number already free.
        std::thread::sleep(std::time::Duration::from_millis(100));
        s.spawn(|| m.remove(&old));
        while m.slot("old").is_some() {
            std::thread::yield_now();
        }
        let new = m.add("new", Made::of::<Late>(Arc::default()).unwrap()).unwrap();
        m.place(&new, 0, Some((Space::MEMORY, 0x6000)));
        drop(held);
    });
    let mut d = m.door();
    assert_eq!([0x4000, 0x5000, 0x6000].map(|at| read(&mut d, at)), [0xaaaa_aaaa_aaaa_aaaa, 0xaaaa_aaaa_aaaa_aaaa, 7]);
}

/// Each rule of docs/engine-specs/must-not.md that MUST-NOT.tsv says is kept has a test with that name.
#[test]
fn the_rules_have_their_tests() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let mut code = String::new();
    let mut left = vec![root.join("crates")];
    while let Some(at) = left.pop() {
        if at.is_dir() {
            left.extend(std::fs::read_dir(at).unwrap().map(|e| e.unwrap().path()));
        } else if at.extension().is_some_and(|e| e == "rs") {
            code.push_str(&std::fs::read_to_string(&at).unwrap());
        }
    }
    let table = std::fs::read_to_string(root.join("docs/engine-specs/MUST-NOT.tsv")).unwrap();
    for row in table.lines().skip(1) {
        let [rule, part, test, _] = row.split('\t').collect::<Vec<_>>()[..] else { panic!("a row without its four columns: {row}") };
        assert!(rule.parse::<u8>().is_ok_and(|r| (1..=28).contains(&r)) && !part.is_empty(), "{row}");
        assert!(test == "missing" || code.contains(&format!("fn {test}(")), "there is no test with that name: {row}");
    }
}

/// What the engine does for a guest in the memory goes as wide as a processor would do it: nobody sees half of it.
#[test]
fn no_number_of_the_guest_is_seen_in_halves() {
    let part = |start, len| Part { start, len, file: None, read_only: false };
    let m = Machine::new(Setup { memory: Memory::new(vec![part(0, 0x1000)]).unwrap(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    let (memory, over) = (m.memory(), std::sync::atomic::AtomicBool::new(false));
    // Where 4 bytes and where 2 are not at the beginning of 8, and one of 8.
    let (four, two, eight) = (0x104, 0x206, 0x300);
    std::thread::scope(|s| {
        // One writes by the way of the guest and by that of the devices, by turns in other places.
        s.spawn(|| {
            let mut d = m.door();
            for n in 0..400_000u32 {
                let all = [if n % 2 == 0 { 0xff } else { 0 }; 8];
                d.write(Space::MEMORY, four, &all[..4]);
                d.write(Space::MEMORY, two, &all[..2]);
                d.write(Space::MEMORY, eight, &all);
                memory.store_u32(four + 0x400, u32::from_le_bytes([all[0]; 4])).unwrap();
                memory.store_u16(two + 0x400, u16::from_le_bytes([all[0]; 2])).unwrap();
            }
            over.store(true, Ordering::SeqCst);
        });
        let mut d = m.door();
        let (mut seen, mut bad) = ([0u32; 2], Vec::new());
        while !over.load(Ordering::SeqCst) {
            let (mut a, mut b) = ([0; 4], [0; 2]);
            d.read(Space::MEMORY, four + 0x400, &mut a);
            d.read(Space::MEMORY, two + 0x400, &mut b);
            let all = [
                ("4 written", u64::from(memory.load_u32(four).unwrap()), u64::from(u32::MAX)),
                ("2 written", u64::from(memory.load_u16(two).unwrap()), u64::from(u16::MAX)),
                ("8 written", memory.load_u64(eight).unwrap(), u64::MAX),
                ("4 read", u64::from(u32::from_le_bytes(a)), u64::from(u32::MAX)),
                ("2 read", u64::from(u16::from_le_bytes(b)), u64::from(u16::MAX)),
            ];
            seen[usize::from(all[0].1 != 0)] += 1;
            bad.extend(all.into_iter().filter(|(_, n, whole)| *n != 0 && n != whole).take(10 - bad.len().min(10)));
        }
        assert!(bad.is_empty(), "seen in halves: {bad:x?}");
        assert!(seen.iter().all(|n| *n > 0), "both saw something of the other: {seen:?}");
    });
}

#[test]
fn how_much_is_not_safe() {
    let mut found = Vec::new();
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut left: Vec<_> = std::fs::read_dir(crates).unwrap().map(|e| e.unwrap().path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("oxhive-engine")).map(|p| p.join("src")).collect();
    while let Some(at) = left.pop() {
        if at.is_dir() {
            left.extend(std::fs::read_dir(at).unwrap().map(|e| e.unwrap().path()));
        } else if at.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&at).unwrap();
            let code = text.split("#[cfg(test)]").next().unwrap();
            let n = code.lines().filter(|l| !l.trim_start().starts_with("//")).map(|l| l.matches("unsafe ").count()).sum::<usize>();
            if n > 0 {
                let of = at.strip_prefix(crates).unwrap().to_string_lossy().replace("oxhive-engine-", "").replace("/src/", "/");
                found.push((of, n));
            }
        }
    }
    // Only the crates that are in this tree are looked at.
    let known = [
        ("base/memory.rs", 22),
        ("kvm/sys.rs", 38),
        ("disk/aio.rs", 14),
        ("net/tap.rs", 8),
        // The translators write code and run it. No machine of KVM uses them.
        ("translate/engine.rs", 21),
        ("translate/ir.rs", 1),
        ("translate/memory.rs", 4),
        ("translate/signal.rs", 12),
        ("cpu-arm64/number.rs", 7),
        ("cpu-arm64/slow.rs", 14),
        ("cpu-x86/helpers.rs", 25),
        // Programs that run by themselves, over the kernel of the node: another program, that a machine does not start.
        ("user/arch.rs", 1),
        ("user/calls.rs", 18),
        ("user/debug.rs", 10),
        ("user/elf.rs", 3),
        ("user/plugins.rs", 44),
        ("user/process.rs", 15),
        ("user/semihost.rs", 4),
        ("user/signals.rs", 18),
        ("user/sys.rs", 18),
    ];
    assert!(found.iter().any(|(f, _)| f == "base/memory.rs") && found.iter().all(|(f, n)| known.contains(&(f.as_str(), *n))), "{found:?}");
}

state! {
    struct CardState: "card", version 1 {
        shown: Option<u64>,
    }
}
/// It brings a memory, and the guest says where it is seen.
struct Card(CardState, Memory);
impl Device for Card {
    const NAME: &'static str = "card";
    type Setup = Memory;
    type State = CardState;
    fn setup(_: &Options) -> Result<Memory, Refused> {
        Memory::new(vec![Part { start: 0, len: 0x2000, file: None, read_only: false }])
    }
    fn new(memory: Memory) -> Result<Self, Refused> {
        Ok(Card(CardState { shown: None }, memory))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("where", 8).works(Size::Eight, Size::Eight).accepts(Size::Eight, Size::Eight)], lines_in: vec![], lines_out: vec![] }
    }
    fn memory(&self) -> Option<Memory> {
        Some(self.1.clone())
    }
    fn state(&mut self) -> &mut CardState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        let own = cx.own().unwrap();
        cx.window(0, self.0.shown.map(|at| Window { space: Space::MEMORY, at, len: 0x2000, rank: 1, shows: (own, 0), read_only: false, written: None }));
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.0.shown = None;
        self.resume(cx);
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
        self.0.shown = Some(value);
        self.resume(cx);
        assert_ne!(value, 0xbad, "on purpose");
    }
}

#[test]
fn a_device_says_why_it_stays() {
    let m = machine(true);
    let (_, b) = (add(&m, "a", 0x2000), add(&m, "b", 0x3000));
    let mut d = m.door();
    let who = |m: &Machine| m.stays().into_iter().map(|(name, why)| (name, why.into_owned())).collect::<Vec<_>>();
    assert!(who(&m).is_empty());
    write(&mut d, 0x3000, 80);
    assert_eq!(who(&m), [("b".to_string(), "take 80 out of it".to_string())]);
    // One that fails when it is asked is not moved, and goes on as it was.
    write(&mut d, 0x3000, 79);
    assert_eq!(who(&m), [("b".to_string(), "it failed when it was asked whether it can be moved".to_string())]);
    assert_eq!(state(&m, &b).value, 79);
    write(&mut d, 0x3000, 1);
    assert!(who(&m).is_empty());
}

#[test]
fn a_device_brings_its_memory() {
    let m = machine(true);
    let make = || Made::of::<Card>(Card::setup(&Options::default()).unwrap()).unwrap();
    let cards = ["one", "other"].map(|n| m.add(n, make()).unwrap());
    let none = add(&m, "box", 0x9000_0000);
    assert!(none.memory().is_none());
    for (n, c) in cards.iter().enumerate() {
        m.reset(c, Reset::On);
        m.place(c, 0, Some((Space::MEMORY, 0x8000_0000 + 0x1000 * n as u64)));
        c.memory().unwrap().write(0x1fff, &[n as u8 + 1]).unwrap();
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let to = seen.clone();
    m.watch_memory(Space::MEMORY, Arc::new(move |now| to.lock().unwrap().push([0x4000_1fff, 0x5000_1fff].map(|at| now.load_u8(at).ok()))));
    let mut d = m.door();
    write(&mut d, 0x8000_0000, 0x4000_0000);
    write(&mut d, 0x8000_1000, 0x5000_0000);
    // Each one once, also those that are seen by a window.
    let all = || m.memories().into_iter().filter(|(_, own)| own.pieces().next().is_some_and(|(at, ..)| own.inside(at + 0x1fff, 1, false) && at == 0)).map(|(_, own)| own.load_u8(0x1fff).unwrap()).filter(|b| *b != 0).collect::<Vec<_>>();
    assert_eq!(all(), [1, 2]);
    // Nobody saw them before, and neither one is in the place of the other.
    assert_eq!(*seen.lock().unwrap(), [[None, None], [Some(1), None], [Some(1), Some(2)]]);
    // It fails, twice, and has the same one with what it had, where it was.
    write(&mut d, 0x8000_0000, 0xbad);
    assert_eq!((cards[0].spent().failures, m.memory().load_u8(0x4000_1fff)), (2, Ok(1)));
    seen.lock().unwrap().clear();
    m.remove(&cards[0]);
    assert_eq!(*seen.lock().unwrap(), [[None, Some(2)]], "all of it goes at once");
    assert_eq!(all(), [2]);
    // Its number is for another one, that has its own memory.
    let new = m.add("one", make()).unwrap();
    m.reset(&new, Reset::On);
    m.place(&new, 0, Some((Space::MEMORY, 0x8000_0000)));
    write(&mut m.door(), 0x8000_0000, 0x4000_0000);
    assert_eq!((m.memory().load_u8(0x4000_1fff), m.memory().load_u8(0x5000_1fff)), (Ok(0), Ok(2)));
}
