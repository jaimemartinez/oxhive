// Spec: docs/engine-specs/s390x-virtio-ccw.md
// Public: z/Architecture Principles of Operation (SA22-7832), chapters 14, 16 and 17
//! What all the subchannels share: which interrupts wait, in their eight classes, and the reports of what came and went. Each subchannel is only once among those that wait, and the reports have a limit, so nothing
//! here grows by what a guest does.
use oxhive_engine_base::*;

/// The instructions of the processors speak with subchannels here (README.md).
pub const SPACE: Space = Space(5);
/// How far one subchannel is from the next one.
pub const STEP: u64 = 0x80;
/// Where one is in `SPACE`.
pub const fn at(id: Id) -> u64 {
    id.0 as u64 * STEP
}
/// Where `Css` is, after all of them.
pub const SHARED: u64 = 0x4_0000 * STEP;
pub const SHARED_LEN: u64 = 0x48;

/// The system of channels of what is virtual.
pub const SYSTEM: u8 = 0xfe;
pub const SETS: u8 = 4;

/// Which subchannel, with its set in the bits from 16 on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Id(u32);

impl Id {
    pub const fn new(set: u8, number: u16) -> Option<Id> {
        if set < SETS { Some(Id((set as u32) << 16 | number as u32)) } else { None }
    }
    pub const fn set(self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn number(self) -> u16 {
        self.0 as u16
    }
    /// The one that the instructions take, without its system.
    pub const fn word(self) -> u32 {
        (self.set() as u32) << 17 | 1 << 16 | self.number() as u32
    }
    /// From that word. The system is seen to by who has it.
    pub const fn of_word(word: u32) -> Option<Id> {
        if word >> 16 & 1 == 1 { Id::new((word >> 17 & 3) as u8, word as u16) } else { None }
    }
}

/// What it is told by its line 0: `at` is one of these with the subchannel below, and `data` as it says.
pub mod says {
    /// It has something for the guest: its class from bit 32 on, and its parameter.
    pub const WAITS: u8 = 1;
    /// The guest saw it without waiting for the interrupt.
    pub const SEEN: u8 = 2;
    /// An interrupt of an adapter, of the class in `data`.
    pub const ADAPTER: u8 = 3;
    /// It came or it went, with the machine on. Only the board says it.
    pub const CHANGED: u8 = 4;
}
pub const fn message(what: u8, id: Id) -> u64 {
    (what as u64) << 32 | id.0 as u64
}

/// In place of the subchannel when it is of an adapter.
pub const ADAPTER: u32 = 0x8000_0000;
/// Its line out that is high while there is a report; those before it are of the classes.
pub const REPORTS: u16 = 8;

pub mod reg {
    /// Read whole, 8 bytes: the next one of each class.
    pub const CLASS: u64 = 0;
    /// The next report, or 0.
    pub const REPORT: u64 = 0x40;
    /// How many sets the guest uses, less one: written by who does its instructions.
    pub const SETS: u64 = 0x44;
}

mod report {
    pub const LOST: u32 = 0x2000_0000;
    pub const CHAINED: u32 = 0x1000_0000;
    pub const SUBCHANNEL: u32 = 3 << 24;
    /// Its description is to be read again.
    pub const NEW: u32 = 4 << 16;
}
/// How many reports can wait.
const MOST: usize = 1024;

state! {
    /// One that waits. Its class is that of the list where it is.
    pub struct Waits: "css-waits", version 1 {
        pub id: u32,
        pub parameter: u32,
    }
}
state! {
    pub struct CssState: "s390-css", version 1 {
        /// The oldest first, by class.
        pub waits: [Vec<Waits>; 8],
        /// The classes with an interrupt of an adapter: one more of the same class is the same one.
        pub adapters: u8,
        /// The words of the reports, the oldest first.
        pub reports: Vec<u32>,
        /// Some were lost, which the next one has to say.
        pub lost: bool,
        pub sets: u8,
    }
}

pub static KIND: Kind = Kind::of::<Css>();

pub struct Css {
    s: CssState,
}

fn fresh() -> CssState {
    CssState { waits: Default::default(), adapters: 0, reports: Vec::new(), lost: false, sets: 0 }
}

impl Css {
    fn lines(&self, cx: &mut Cx<'_>) {
        for (class, waits) in (0u16..).zip(&self.s.waits) {
            cx.set(class, !waits.is_empty() || self.s.adapters >> class & 1 != 0);
        }
        cx.set(REPORTS, !self.s.reports.is_empty());
    }
    /// It does not wait any more.
    fn away(&mut self, id: Id) {
        for waits in &mut self.s.waits {
            waits.retain(|w| w.id != id.0);
        }
    }
    fn next(&mut self, class: usize) -> u64 {
        // Those of adapters have no order with the others.
        if self.s.adapters >> class & 1 != 0 {
            self.s.adapters &= !(1 << class);
            return u64::from(ADAPTER) << 32;
        }
        let Some(waits) = self.s.waits.get_mut(class).filter(|w| !w.is_empty()) else { return 0 };
        let one = waits.remove(0);
        let id = Id::new((one.id >> 16) as u8, one.id as u16).map_or(0, Id::word);
        u64::from(id) << 32 | u64::from(one.parameter)
    }
    /// All of them or none: half of a chain says nothing.
    fn report(&mut self, words: &[u32]) {
        if self.s.reports.len() + words.len() > MOST {
            self.s.lost = true;
            return;
        }
        let lost = if std::mem::take(&mut self.s.lost) { report::LOST } else { 0 };
        self.s.reports.extend(words.iter().enumerate().map(|(n, w)| if n == 0 { w | lost } else { *w }));
    }
    fn changed(&mut self, id: Id) {
        let what = report::SUBCHANNEL | report::NEW;
        let first = what | u32::from(id.number());
        if self.s.sets > 0 {
            // The system is 0 for a guest that uses only one.
            self.report(&[first | report::CHAINED, what | u32::from(id.set()) << 4]);
        } else if id.set() == 0 {
            self.report(&[first]);
        }
    }
}

impl Device for Css {
    const NAME: &'static str = "s390-css";
    type Setup = ();
    type State = CssState;

    const OPTIONS: &'static [Opt] = &[];
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Css { s: fresh() })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("css", SHARED_LEN).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight).order(Order::Big)],
            lines_in: vec![Lines { name: "subchannels", first: 0, count: 1 }],
            lines_out: vec![Lines { name: "classes", first: 0, count: 8 }, Lines { name: "reports", first: REPORTS, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut CssState {
        &mut self.s
    }
    fn check(&self, s: &CssState) -> Result<(), Refused> {
        let mut all: Vec<u32> = s.waits.iter().flatten().map(|w| w.id).collect();
        let many = all.len();
        all.sort_unstable();
        all.dedup();
        let good = all.len() == many && all.last().is_none_or(|id| *id < u32::from(SETS) << 16) && s.reports.len() <= MOST && s.sets < SETS;
        if good { Ok(()) } else { Err(Refused::new("the interrupts that wait cannot be those")) }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.lines(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx<'_>) {
        self.s = fresh();
        self.lines(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx<'_>) -> u64 {
        let got = match (place.at, size) {
            (at, Size::Eight) if at < reg::REPORT => self.next(at as usize / 8),
            (reg::REPORT, Size::Four) if !self.s.reports.is_empty() => self.s.reports.remove(0).into(),
            (reg::SETS, Size::Four) => self.s.sets.into(),
            _ => 0,
        };
        self.lines(cx);
        got
    }
    fn write(&mut self, place: Place, size: Size, value: u64, _cx: &mut Cx<'_>) {
        if (place.at, size) == (reg::SETS, Size::Four) && value < SETS.into() {
            self.s.sets = value as u8;
        }
    }
    fn message(&mut self, _line: u16, at: u64, data: u64, cx: &mut Cx<'_>) {
        let Some(id) = u8::try_from(at as u32 >> 16).ok().and_then(|set| Id::new(set, at as u16)) else { return };
        match (at >> 32) as u8 {
            says::WAITS => {
                self.away(id);
                if let Some(waits) = self.s.waits.get_mut((data >> 32) as usize) {
                    waits.push(Waits { id: id.0, parameter: data as u32 });
                }
            }
            says::SEEN => self.away(id),
            says::ADAPTER if data < 8 => self.s.adapters |= 1 << data,
            says::CHANGED => {
                self.changed(id);
            }
            _ => {}
        }
        self.lines(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Css>(&());
    }
    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Css>(&(), &[include_str!("states/css-1.hex")]);
    }

    struct Bench {
        machine: Arc<Machine>,
        slot: Arc<Slot>,
    }
    impl Bench {
        fn new() -> Bench {
            let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
            let slot = machine.add("css", Made::of::<Css>(()).unwrap()).unwrap();
            machine.place(&slot, 0, Some((SPACE, SHARED)));
            machine.reset_all(Reset::On);
            Bench { machine, slot }
        }
        fn say(&self, what: u8, set: u8, number: u16, data: u64) {
            self.machine.message(&self.slot, 0, message(what, Id::new(set, number).unwrap()), data);
        }
        fn next(&self, class: u64) -> (u32, u32) {
            let mut b = [0; 8];
            self.machine.door().read(SPACE, SHARED + class * 8, &mut b);
            let n = u64::from_be_bytes(b);
            ((n >> 32) as u32, n as u32)
        }
        fn report(&self) -> u32 {
            let mut b = [0; 4];
            self.machine.door().read(SPACE, SHARED + reg::REPORT, &mut b);
            u32::from_be_bytes(b)
        }
        fn sets(&self, less_one: u32) {
            self.machine.door().write(SPACE, SHARED + reg::SETS, &less_one.to_be_bytes());
        }
    }

    #[test]
    fn each_class_in_order_and_each_one_once() {
        let b = Bench::new();
        for (number, class, parameter) in [(1u16, 3u64, 10), (2, 3, 20), (3, 0, 30), (1, 3, 11), (4, 8, 40)] {
            b.say(says::WAITS, 1, number, class << 32 | parameter);
        }
        b.say(says::ADAPTER, 0, 0, 3);
        b.say(says::ADAPTER, 0, 0, 3);
        b.say(says::ADAPTER, 0, 0, 8);
        assert_eq!([b.next(3), b.next(3), b.next(3), b.next(3)], [(ADAPTER, 0), (0x3_0002, 20), (0x3_0001, 11), (0, 0)]);
        assert_eq!([b.next(0), b.next(0)], [(0x3_0003, 30), (0, 0)]);
        // One that was seen without its interrupt has none.
        b.say(says::WAITS, 0, 9, 1 << 32);
        b.say(says::SEEN, 0, 9, 0);
        assert_eq!(b.next(1), (0, 0));
    }

    #[test]
    fn what_comes_is_reported() {
        let b = Bench::new();
        b.say(says::CHANGED, 0, 0x1234, 0);
        // Of a set that the guest does not see.
        b.say(says::CHANGED, 1, 1, 0);
        assert_eq!([b.report(), b.report()], [0x0304_1234, 0]);
        b.sets(4);
        b.sets(3);
        b.say(says::CHANGED, 2, 7, 0);
        assert_eq!([b.report(), b.report(), b.report()], [0x1304_0007, 0x0304_0020, 0]);
    }

    #[test]
    fn the_reports_that_nobody_reads_have_a_limit() {
        let b = Bench::new();
        for n in 0..3000 {
            b.say(says::CHANGED, 0, n, 0);
        }
        for n in 0..MOST as u32 {
            assert_eq!(b.report(), 0x0304_0000 | n);
        }
        assert_eq!(b.report(), 0);
        b.say(says::CHANGED, 0, 5, 0);
        assert_eq!(b.report(), 0x2304_0005);
    }
}
