// Own
//! A machine: its devices, where each one is, and what joins them.
//!
//! **How two devices never wait for each other.** Each one has its own lock, and nothing is called from inside of one that could take that of another. What a device does to another one (a line) is left in the
//! inbox of the other, in its order, while the lock of the first is held; and when it has been let go of, whoever left it goes to the other one and has it read its inbox. A device always reads its
//! inbox before anything else, so nobody sees it without what was already sent to it.
use crate::clock::Clock;
use crate::device::{Answer, Area, Cx, Effect, Out, Request, Reset, Shape, Tell, cell};
use crate::keep::{In, Kept, Made};
use crate::lock;
use crate::memory::{Memory, Stretch};
use crate::view::Behind;
use crate::words::{Ask, Ns, Place, Refused, Size, Space, Window};
use std::any::Any;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

/// Where lines end that do not go to another device: the kernel, or a test. It is called with the lock of a device held, so it may not wait nor call the machine.
pub trait Sink: Send + Sync {
    fn line(&self, line: u16, high: bool);
    /// What was said with `cx.send`. False if it is not for this one: then, if it only watches, it goes on to the other end.
    fn message(&self, _line: u16, _at: u64, _data: u64) -> bool {
        false
    }
}

/// The outside of a device: a socket, a file, a drive. It is called with the lock of its device held, so it may not wait nor call the machine.
pub trait Outside: Send {
    /// What a device asks. The answer is given at once, if there is one, or later with `Back::answer`.
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer>;
    /// All that one call of the device asked for has been said: what was kept to be given together goes now. It comes after each call that asked for something, `resume` too. It may not wait either.
    fn asked(&mut self) {}
    /// That answer is not wanted any more. If it comes nobody sees it. Once this returns nothing more is written in the memory of the guest for it.
    fn forget(&mut self, _token: Token) {}
    fn tell(&mut self, _what: Tell) {}
}

/// One request of one device. One that was asked before its device went back to an earlier state is not the same as one with its number from after.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Token {
    pub epoch: u32,
    pub ask: Ask,
}

/// The way back to a device, for its outside.
#[derive(Clone)]
pub struct Back {
    machine: Weak<Machine>,
    slot: Weak<Slot>,
}

impl Back {
    /// From any thread that holds the lock of no device.
    pub fn answer(&self, token: Token, answer: Answer) {
        if let (Some(m), Some(s)) = (self.machine.upgrade(), self.slot.upgrade()) {
            s.send(News::Answer(token, answer));
            m.poke(s);
        }
    }
    /// Leaves a message for the device by that line, and goes on: it hears it soon, from the thread of the clock. This one can be called with the lock of any device held, its own too. Whoever calls it does
    /// not do so for each thing that a guest does, but once until the device has looked.
    pub fn leave(&self, line: u16, at: u64, data: u64) {
        if let (Some(m), Some(s)) = (self.machine.upgrade(), self.slot.upgrade()) {
            s.send(News::Message(line, at, data));
            m.clock.wake(s.id, m.clock.now());
        }
    }
    /// Several that ended together, for one turn of the device.
    pub fn answer_all(&self, all: impl IntoIterator<Item = (Token, Answer)>) {
        if let (Some(m), Some(s)) = (self.machine.upgrade(), self.slot.upgrade()) {
            let mut any = false;
            for (token, answer) in all {
                s.send(News::Answer(token, answer));
                any = true;
            }
            if any {
                m.poke(s);
            }
        }
    }
}

enum News {
    /// One of those that move this line changed.
    Line(u16, bool),
    /// It forgot the level of this line, and is told if it is high.
    Again(u16),
    Message(u16, u64, u64),
    Answer(Token, Answer),
}

enum End {
    Slot(Weak<Slot>, u16),
    Sink(Arc<dyn Sink>, u16),
}

struct Watch {
    sink: Arc<dyn Sink>,
    first: u16,
    count: u16,
}

impl Watch {
    fn saw(&self, line: u16, high: bool) -> bool {
        let seen = line.checked_sub(self.first).filter(|n| *n < self.count);
        if let Some(n) = seen {
            self.sink.line(n, high);
        }
        seen.is_some()
    }
    fn heard(&self, line: u16, at: u64, data: u64) -> bool {
        line.checked_sub(self.first).filter(|n| *n < self.count).is_some_and(|n| self.sink.message(n, at, data))
    }
}

struct UnderWay {
    ask: Ask,
    /// When it was asked, if the guest waits for it.
    since: Option<Instant>,
}

/// What a device has done, and what its time went in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spent {
    /// Reads, writes, lines and messages, timers, answers, resets.
    pub calls: [u64; 6],
    /// Of the processor, in each of them. One of every 64 calls or so is measured, so it is an estimate.
    pub ns: [u64; 6],
    /// How many requests have been answered that the guest waited for, and how long they took in all.
    pub answers: u64,
    pub waited_ns: u64,
    /// How many times it failed and started again.
    pub failures: u32,
    /// How many calls were left out because it failed twice with them.
    pub left_out: u32,
    /// How many times it had to begin from nothing.
    pub fresh: u32,
}

struct Inner {
    kept: Box<dyn Kept>,
    out: Out,
    under_way: Vec<UnderWay>,
    epoch: u32,
    wires: Vec<(u16, End)>,
    /// How many of those that move each line that enters have it high.
    high: Vec<u16>,
    watch_in: Option<Watch>,
    watch_out: Option<Watch>,
    outside: Option<Box<dyn Outside>>,
    reading: VecDeque<News>,
    /// When the clock will call.
    queued: Ns,
    spent: Spent,
    /// How many calls until the next one that is measured, how many each measure stands for, and what the next number comes from.
    until: u32,
    stands_for: u64,
    odd: u32,
    /// Not even a new one works.
    dead: bool,
}

/// A device in its machine.
pub struct Slot {
    id: u32,
    name: String,
    shape: Shape,
    /// What it brings with it.
    memory: Option<Memory>,
    /// Who is between it and the memory of the guest.
    behind: OnceLock<Arc<Behind>>,
    inner: Mutex<Inner>,
    inbox: Mutex<VecDeque<News>>,
    some: AtomicBool,
}

/// Those that have something in their inbox because of this call.
type Pokes = Vec<Arc<Slot>>;
type Passed = Option<(Space, u64)>;

struct Range {
    first: u64,
    last: u64,
    slot: Arc<Slot>,
    area: u16,
    /// Where in the area it begins.
    from: u64,
    read_only: bool,
}

impl Range {
    #[inline]
    fn area(&self) -> &Area {
        &self.slot.shape.areas[usize::from(self.area)]
    }
}

/// What there is in a space, with every window solved: one after another, and none over another.
#[derive(Default)]
struct Flat {
    ranges: Vec<Range>,
    /// Memory that, when it is written, is an area of a device.
    orders: Vec<Range>,
    memory: Memory,
}

/// Who is where. It never changes: another one takes its place.
#[derive(Default)]
struct Table {
    spaces: Vec<(Space, Arc<Flat>)>,
    /// That of `Space::MEMORY`, without what is closed to the devices.
    memory: Memory,
    /// The same as those see it that are behind a view.
    behind: Vec<(u32, Memory)>,
}

impl Table {
    /// What a device sees of the memory of the guest.
    #[inline]
    fn seen_by(&self, slot: &Slot) -> &Memory {
        match slot.behind.get() {
            None => &self.memory,
            Some(_) => self.behind_of(slot.id),
        }
    }
    #[cold]
    fn behind_of(&self, id: u32) -> &Memory {
        static NONE: Memory = Memory::none();
        // One that is not in this table yet, or not any more, sees nothing: never what it should not.
        self.behind.iter().find(|(n, _)| *n == id).map_or(&NONE, |(_, m)| m)
    }
    #[inline]
    fn flat(&self, space: Space) -> Option<&Flat> {
        self.spaces.iter().find(|(s, _)| *s == space).map(|(_, f)| &**f)
    }
    #[inline]
    fn find(&self, space: Space, at: u64) -> Option<&Range> {
        let ranges = &self.flat(space)?.ranges;
        let r = ranges[..ranges.partition_point(|r| r.first <= at)].last()?;
        (at <= r.last).then_some(r)
    }
    /// Where the guest sees that area, in the memory and in the ports.
    fn shown(&self, slot: &Arc<Slot>, area: u16) -> Vec<Shown> {
        let ranges = [Space::MEMORY, Space::PORTS].into_iter().filter_map(|s| Some((s, self.flat(s)?))).flat_map(|(s, f)| f.ranges.iter().map(move |r| (s, r)));
        ranges.filter(|(_, r)| r.area == area && !r.read_only && Arc::ptr_eq(&r.slot, slot)).map(|(space, r)| Shown { space, first: r.first, last: r.last, from: r.from }).collect()
    }
}

/// Whose something in a space is: a device, by its number, or the board.
type Owner = u32;
const BOARD: Owner = u32::MAX;

enum What {
    Area(Arc<Slot>),
    /// With the device that hears what is written in it.
    Window(Window, Option<Arc<Slot>>),
}

struct Placed {
    owner: Owner,
    /// Its name; that of the board is empty.
    name: String,
    /// Which of its areas, or of its windows.
    n: u16,
    what: What,
    space: Space,
    at: u64,
    /// The last address, that there is.
    last: u64,
    rank: i32,
}

impl Placed {
    fn is(&self, owner: Owner, n: u16, window: bool) -> bool {
        (self.owner, self.n, matches!(self.what, What::Window(..))) == (owner, n, window)
    }
}

/// Something that is seen from one address to another.
struct Seen {
    first: u64,
    last: u64,
    what: Is,
    read_only: bool,
}

enum Is {
    /// Of which area, and from where in it.
    Area(Arc<Slot>, u16, u64),
    /// And which area hears what is written there, from where on.
    Memory(Stretch, Option<Orders>),
}
type Orders = (Arc<Slot>, u16, u64);

impl Seen {
    fn cut(&self, first: u64, last: u64) -> Seen {
        let what = match &self.what {
            Is::Area(slot, area, from) => Is::Area(slot.clone(), *area, from + (first - self.first)),
            Is::Memory(s, orders) => Is::Memory(s.cut(first, last, first, false), orders.as_ref().map(|(slot, area, from)| (slot.clone(), *area, from + (first - self.first)))),
        };
        Seen { first, last, what, read_only: self.read_only }
    }
    /// Over those that there are, in their order.
    fn over(self, list: &mut Vec<Seen>) {
        let (i, j) = (list.partition_point(|s| s.last < self.first), list.partition_point(|s| s.first <= self.last));
        let before = list[i..j].first().filter(|s| s.first < self.first).map(|s| s.cut(s.first, self.first - 1));
        let after = list[i..j].last().filter(|s| s.last > self.last).map(|s| s.cut(self.last + 1, s.last));
        drop(list.splice(i..j, before.into_iter().chain([self]).chain(after)));
    }
}

/// Who is told when the memory that is seen in a space changes.
pub type Sees = Arc<dyn Fn(&Memory) + Send + Sync>;

/// A piece of an area of a device, as it is seen in a space through whatever windows there are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shown {
    pub space: Space,
    /// Its first address and its last one.
    pub first: u64,
    pub last: u64,
    /// Which byte of the area is at the first.
    pub from: u64,
}

/// Who is told where an area is seen, each time that it changes.
pub type Finds = Arc<dyn Fn(&[Shown]) + Send + Sync>;

struct Finding {
    slot: Weak<Slot>,
    area: u16,
    last: Vec<Shown>,
    finds: Finds,
}

#[derive(Default)]
struct Map {
    placed: Vec<Placed>,
    ranks: Vec<(Owner, u16, i32)>,
    /// What is closed to the devices: by whom, its number, and its first and its last address.
    closed: Vec<(Owner, u16, u64, u64)>,
    memory: Vec<(Space, Memory)>,
    told: Vec<(Space, Sees)>,
    /// Those that are told of the memory without what is closed.
    told_open: Vec<Sees>,
    /// Those that are behind a view, and those that are told of what each one sees.
    behind: Vec<(Owner, Arc<Behind>)>,
    told_of: Vec<(Weak<Slot>, Sees)>,
    finding: Vec<Finding>,
    now: Arc<Table>,
}

impl Map {
    fn place(&mut self, slot: &Arc<Slot>, area: u16, to: Option<(Space, u64)>) {
        self.placed.retain(|p| !p.is(slot.id, area, false));
        // One that a guest put where it does not fit is nowhere.
        if let (Some((space, at)), Some(a)) = (to, slot.shape.areas.get(usize::from(area)))
            && let Some(last) = at.checked_add(a.size - 1)
        {
            let rank = self.ranks.iter().find(|r| (r.0, r.1) == (slot.id, area)).map_or(0, |r| r.2);
            self.placed.push(Placed { owner: slot.id, name: slot.name.clone(), n: area, what: What::Area(slot.clone()), space, at, last, rank });
        }
    }
    fn rank(&mut self, slot: &Arc<Slot>, area: u16, rank: i32) {
        self.ranks.retain(|r| (r.0, r.1) != (slot.id, area));
        self.ranks.push((slot.id, area, rank));
        for p in self.placed.iter_mut().filter(|p| p.is(slot.id, area, false)) {
            p.rank = rank;
        }
    }
    /// `me`: whose it is, unless it is of the board.
    fn window(&mut self, me: Option<&Arc<Slot>>, n: u16, to: Option<Window>) {
        let (owner, name) = me.map_or((BOARD, ""), |me| (me.id, &me.name));
        self.placed.retain(|p| !p.is(owner, n, true));
        if let Some(w) = to
            && let Some(more) = w.len.checked_sub(1)
            && let (Some(last), Some(_)) = (w.at.checked_add(more), w.shows.1.checked_add(more))
        {
            self.placed.push(Placed { owner, name: name.into(), n, what: What::Window(w, me.filter(|_| w.written.is_some()).cloned()), space: w.space, at: w.at, last, rank: w.rank });
        }
    }

    fn close(&mut self, owner: Owner, n: u16, to: Option<(u64, u64)>) {
        self.closed.retain(|c| (c.0, c.1) != (owner, n));
        // One that goes beyond the last address closes up to it: here too much is better than too little.
        self.closed.extend(to.filter(|(_, len)| *len > 0).map(|(at, len)| (owner, n, at, at.saturating_add(len - 1))));
    }

    /// What is seen in a space between two addresses. `through` are the spaces from which it is looked at.
    fn seen(&self, space: Space, first: u64, last: u64, through: &mut Vec<Space>) -> Vec<Seen> {
        let mut list = Vec::new();
        // No tree of buses is so deep.
        if through.contains(&space) || through.len() == 32 {
            return list;
        }
        through.push(space);
        // The memory is under all the rest.
        for s in self.memory.iter().filter(|(s, _)| *s == space).flat_map(|(_, m)| m.stretches()) {
            let (first, last) = (s.start.max(first), s.last().min(last));
            if first <= last {
                list.push(Seen { first, last, what: Is::Memory(s.cut(first, last, first, false), None), read_only: false });
            }
        }
        let mut order: Vec<&Placed> = self.placed.iter().filter(|p| p.space == space && p.at <= last && p.last >= first).collect();
        // Nor by which came first: the same state has to give the same in every engine.
        order.sort_by(|a, b| (a.rank, &a.name, a.n).cmp(&(b.rank, &b.name, b.n)).then(matches!(a.what, What::Window(..)).cmp(&matches!(b.what, What::Window(..)))));
        for p in order {
            let (first, last) = (p.at.max(first), p.last.min(last));
            match &p.what {
                What::Area(slot) => Seen { first, last, what: Is::Area(slot.clone(), p.n, first - p.at), read_only: false }.over(&mut list),
                What::Window(w, hears) => {
                    let begins = w.shows.1;
                    for s in self.seen(w.shows.0, begins + (first - p.at), begins + (last - p.at), through) {
                        let (first, last, read_only) = (s.first - begins + p.at, s.last - begins + p.at, s.read_only || w.read_only);
                        let what = match s.what {
                            Is::Memory(m, orders) => {
                                let orders = match (hears, w.written) {
                                    (Some(slot), Some(area)) => Some((slot.clone(), area, first - w.at)),
                                    _ => orders.filter(|_| !w.read_only),
                                };
                                Is::Memory(m.cut(s.first, s.last, first, read_only), orders)
                            }
                            area => area,
                        };
                        Seen { first, last, what, read_only }.over(&mut list);
                    }
                }
            }
        }
        through.pop();
        list
    }

    fn table(&self) -> Table {
        let mut table = Table::default();
        for space in self.placed.iter().map(|p| p.space).chain(self.memory.iter().map(|m| m.0)) {
            if table.flat(space).is_some() {
                continue;
            }
            let (mut ranges, mut orders, mut memory) = (Vec::new(), Vec::new(), Vec::new());
            for s in self.seen(space, 0, u64::MAX, &mut Vec::new()) {
                match s.what {
                    Is::Area(slot, area, from) => ranges.push(Range { first: s.first, last: s.last, slot, area, from, read_only: s.read_only }),
                    Is::Memory(m, hears) => {
                        // Beyond its area nobody hears it.
                        let range = |(slot, area, from): Orders| {
                            let size = slot.shape.areas.get(usize::from(area))?.size;
                            let last = s.last.min(s.first.checked_add(size.checked_sub(from + 1)?)?);
                            Some(Range { first: s.first, last, slot, area, from, read_only: false })
                        };
                        orders.extend(hears.and_then(range));
                        memory.push(m);
                    }
                }
            }
            let memory = Memory::of(memory);
            if space == Space::MEMORY {
                table.memory = memory.without(self.closed.iter().map(|c| (c.2, c.3)));
            }
            table.spaces.push((space, Arc::new(Flat { ranges, orders, memory })));
        }
        table.behind = self.behind.iter().map(|(id, b)| (*id, table.memory.seen_by(b.clone()))).collect();
        table
    }
}

/// What a machine is made with.
pub struct Setup {
    pub memory: Memory,
    /// Its clock is moved by a test and by nobody else.
    pub held: bool,
    /// What each byte is where nobody answers, in the ports and in any other place. For a PC, 0xff and 0: see docs/engine-specs/memory.md.
    pub nobody_in_ports: u8,
    pub nobody: u8,
}

pub struct Machine {
    pub clock: Clock,
    me: Weak<Machine>,
    slots: Mutex<Vec<Option<Arc<Slot>>>>,
    map: Mutex<Map>,
    generation: AtomicU64,
    signals: Mutex<Option<To>>,
    listens: OnceLock<Listens>,
    /// Only one looks at all of them at once.
    taking: Mutex<()>,
    nobody: [u8; 2],
    /// While the states are being put back, lines change without the devices being told.
    quiet: AtomicBool,
    /// Only in the trials: what a state is unsure of goes on under way, as if this engine had asked for it.
    pub(crate) keeps: AtomicBool,
    /// Only in the trials: who is told of each access of a door before it looks where it goes, and again (`true`) before it goes there.
    #[cfg(feature = "trials")]
    pub on_access: OnceLock<OnAccess>,
}

/// Where, whether it writes, and whether it has looked. The thread waits until this returns.
#[cfg(feature = "trials")]
pub type OnAccess = Box<dyn Fn(Space, u64, bool, bool) + Send + Sync>;

/// Who takes the interrupts that are messages: where it was written, and what.
pub type Signals = Arc<dyn Fn(u64, u32) + Send + Sync>;

/// Who hears what every device tells: its name, and what.
pub type Listens = Box<dyn Fn(&str, &Tell) + Send + Sync>;

#[derive(Clone)]
enum To {
    Call(Signals),
    Slot(Weak<Slot>, u16),
}

impl Machine {
    pub fn new(setup: Setup) -> Arc<Machine> {
        let mut map = Map { memory: vec![(Space::MEMORY, setup.memory)], ..Map::default() };
        map.now = Arc::new(map.table());
        Arc::new_cyclic(|me| Machine {
            clock: Clock::new(setup.held),
            me: me.clone(),
            slots: Mutex::default(),
            map: Mutex::new(map),
            generation: AtomicU64::new(0),
            signals: Mutex::default(),
            listens: OnceLock::new(),
            taking: Mutex::default(),
            nobody: [setup.nobody, setup.nobody_in_ports],
            quiet: AtomicBool::new(false),
            keeps: AtomicBool::new(false),
            #[cfg(feature = "trials")]
            on_access: OnceLock::new(),
        })
    }

    /// Puts a device in the machine, with nothing joined to it. Afterwards it is reset with `Reset::On`, or it is given a state.
    pub fn add(&self, name: &str, made: Made) -> Result<Arc<Slot>, Refused> {
        let (kept, shape, memory) = made.parts();
        if let Some(a) = shape.areas.iter().find(|a| a.size == 0) {
            return Err(Refused::new(format!("{name}: its area {} has no size", a.name)));
        }
        if let Some(a) = shape.areas.iter().find(|a| a.accepts.0 > a.accepts.1 || a.works.0 > a.works.1 || !a.size.is_multiple_of(a.works.0.bytes() as u64)) {
            return Err(Refused::new(format!("{name}: no access is right for its area {}", a.name)));
        }
        let mut slots = lock(&self.slots);
        if slots.iter().flatten().any(|s| s.name == name) {
            return Err(Refused::new(format!("there is already a device with the name {name}")));
        }
        let n = slots.iter().position(Option::is_none).unwrap_or(slots.len());
        if memory.is_some() && own_space(n).is_none() {
            return Err(Refused::new(format!("{name}: there is no room for the memory of one more device")));
        }
        let inner = Inner {
            kept,
            out: Out::default(),
            under_way: Vec::new(),
            epoch: 0,
            wires: Vec::new(),
            high: Vec::new(),
            watch_in: None,
            watch_out: None,
            outside: None,
            reading: VecDeque::new(),
            queued: Ns::NEVER,
            spent: Spent::default(),
            until: 1,
            stands_for: 1,
            odd: 0x9e37_79b9,
            dead: false,
        };
        let slot = Arc::new(Slot { id: n as u32, name: name.into(), shape, memory, behind: OnceLock::new(), inner: Mutex::new(inner), inbox: Mutex::default(), some: AtomicBool::new(false) });
        if n == slots.len() {
            slots.push(None);
        }
        slots[n] = Some(slot.clone());
        if let (Some(space), Some(memory)) = (slot.own(), &slot.memory) {
            // With the slots held, so that whoever takes one out ends before its number is of another one.
            self.remap(|map| map.memory.push((space, memory.clone())));
        }
        Ok(slot)
    }

    /// Takes a device out. Its lines go down.
    pub fn remove(&self, slot: &Arc<Slot>) {
        let mut slots = lock(&self.slots);
        match slots.get_mut(slot.id as usize) {
            Some(s) if s.as_ref().is_some_and(|s| Arc::ptr_eq(s, slot)) => *s = None,
            _ => return,
        }
        // Its windows, its areas and its memory at once: nobody sees it by halves.
        self.remap(|map| {
            map.placed.retain(|p| p.owner != slot.id);
            map.ranks.retain(|r| r.0 != slot.id);
            map.closed.retain(|c| c.0 != slot.id);
            map.behind.retain(|b| b.0 != slot.id);
            map.memory.retain(|(s, _)| Some(*s) != slot.own());
        });
        drop(slots);
        let mut pokes = Pokes::new();
        {
            let mut inner = lock(&slot.inner);
            inner.dead = true;
            for line in 0..inner.out.levels.len() {
                if std::mem::take(&mut inner.out.levels[line]) {
                    inner.moved(line as u16, false, &mut pokes);
                }
            }
            inner.wires.clear();
            // What it had asked for does not touch the memory of the guest from here on.
            inner.forget_all();
            inner.outside = None;
            inner.out = Out::default();
            self.clock.wake(slot.id, Ns::NEVER);
        }
        self.poke_all(&mut pokes);
    }

    pub fn slots(&self) -> Vec<Arc<Slot>> {
        lock(&self.slots).iter().flatten().cloned().collect()
    }
    pub fn slot(&self, name: &str) -> Option<Arc<Slot>> {
        lock(&self.slots).iter().flatten().find(|s| s.name == name).cloned()
    }

    /// Which devices do not let the machine be moved now, nor go back to a moment of before, and why. Whoever moves it asks before beginning, and once more with the machine stopped: the guest may
    /// have changed it meanwhile.
    pub fn stays(&self) -> Vec<(String, Cow<'static, str>)> {
        let why = |slot: &Slot| {
            let inner = lock(&slot.inner);
            if inner.dead {
                return None;
            }
            // It changes nothing, so there is nothing to go back to.
            catch_unwind(AssertUnwindSafe(|| inner.kept.stays())).unwrap_or(Some("it failed when it was asked whether it can be moved".into()))
        };
        self.slots().iter().filter_map(|s| Some((s.name.clone(), why(s)?))).collect()
    }

    /// Where an area of a device is. For what its guest cannot move; the rest says it itself.
    pub fn place(&self, slot: &Arc<Slot>, area: u16, to: Option<(Space, u64)>) {
        let mut inner = lock(&slot.inner);
        *cell(&mut inner.out.places, area) = to;
        self.remap(|map| map.place(slot, area, to));
    }
    /// Which of two areas in the same place is seen: the one with the highest number. All begin with 0; with the same number, that of the device whose name comes later in the alphabet.
    pub fn rank(&self, slot: &Arc<Slot>, area: u16, rank: i32) {
        let mut inner = lock(&slot.inner);
        *cell(&mut inner.out.ranks, area) = rank;
        self.remap(|map| map.rank(slot, area, rank));
    }
    /// A window of the board, by its number. Those of the devices are apart.
    pub fn window(&self, n: u16, to: Option<Window>) {
        self.remap(|map| map.window(None, n, to));
    }
    /// Other memory in `Space::MEMORY` from now on.
    pub fn set_memory(&self, memory: Memory) {
        self.set_memory_of(Space::MEMORY, memory);
    }
    /// The memory that a space has of its own, under all that is placed in it. A board can have its memory in one apart, and show it with windows; and so can a card with the memory that it has.
    pub fn set_memory_of(&self, space: Space, memory: Memory) {
        self.remap(|map| {
            map.memory.retain(|(s, _)| *s != space);
            map.memory.push((space, memory));
        });
    }
    /// What each space has of its own, that of the devices that bring some too, in the order of the spaces: all the memory that goes with the machine, each one once, wherever windows show it. It changes when a device comes or
    /// goes, and when `set_memory_of` is called.
    pub fn memories(&self) -> Vec<(Space, Memory)> {
        let mut all = lock(&self.map).memory.clone();
        all.sort_by_key(|(s, _)| s.0);
        all
    }
    /// The memory that is seen in `Space::MEMORY`, with the windows solved and without what is under a device.
    pub fn memory(&self) -> Memory {
        self.memory_of(Space::MEMORY)
    }
    pub fn memory_of(&self, space: Space) -> Memory {
        self.table().flat(space).map(|f| f.memory.clone()).unwrap_or_default()
    }
    /// `sees` is told now, and each time that the memory seen in this space changes, before whoever changed it goes on. It may not wait nor call the machine.
    pub fn watch_memory(&self, space: Space, sees: Sees) {
        let mut map = lock(&self.map);
        sees(&map.now.flat(space).map(|f| f.memory.clone()).unwrap_or_default());
        map.told.push((space, sees));
    }
    /// The same memory, without what is closed to the devices: what they and whoever has their outsides may reach.
    pub fn open_memory(&self) -> Memory {
        self.table().memory.clone()
    }
    /// As `watch_memory`, of `open_memory`. It is the one for whoever copies between a file and the guest.
    pub fn watch_open_memory(&self, sees: Sees) {
        let mut map = lock(&self.map);
        sees(&map.now.memory);
        map.told_open.push(sees);
    }
    /// As `watch_open_memory`, as that device sees it: it is the one for its outside.
    pub fn watch_memory_of(&self, slot: &Arc<Slot>, sees: Sees) {
        let mut map = lock(&self.map);
        sees(map.now.seen_by(slot));
        map.told_of.push((Arc::downgrade(slot), sees));
    }
    /// From now on that device sees the memory of the guest through a view, and its messages go by it: in its calls, and in what `watch_memory_of` tells. It is said before it is used, and only once.
    pub fn put_behind(&self, slot: &Arc<Slot>, behind: Arc<Behind>) -> Result<(), Refused> {
        let slots = lock(&self.slots);
        if !slots.iter().flatten().any(|s| Arc::ptr_eq(s, slot)) || slot.behind.set(behind.clone()).is_err() {
            return Err(Refused::new(format!("{}: what it sees cannot change any more", slot.name)));
        }
        if !behind.sees {
            return Ok(());
        }
        self.remap(|map| map.behind.push((slot.id, behind)));
        let map = lock(&self.map);
        map.told_of.iter().filter(|(s, _)| s.as_ptr() == Arc::as_ptr(slot)).for_each(|(_, sees)| sees(map.now.seen_by(slot)));
        Ok(())
    }
    /// `finds` is told now where the guest sees that area of a device, in the memory and in the ports, and each time that it changes: whoever moves it does not go on before.
    /// Where only reading goes through is left out. It may not wait nor call the machine.
    pub fn watch_area(&self, slot: &Arc<Slot>, area: u16, finds: Finds) {
        let mut map = lock(&self.map);
        let last = map.now.shown(slot, area);
        finds(&last);
        map.finding.push(Finding { slot: Arc::downgrade(slot), area, last, finds });
    }
    pub fn set_signals(&self, to: Signals) {
        *lock(&self.signals) = Some(To::Call(to));
    }
    /// `listens` hears what any device tells, before the outside of that device: that the machine has to start again, or to end. It may not wait nor call the machine. Only once.
    pub fn listen(&self, listens: Listens) {
        let _ = self.listens.set(listens);
    }
    /// The interrupts that are messages are for a device: each one comes to its `message`, by that line, in its order with all the rest.
    pub fn signals_to(&self, slot: &Arc<Slot>, line: u16) {
        *lock(&self.signals) = Some(To::Slot(Arc::downgrade(slot), line));
    }

    fn remap(&self, change: impl FnOnce(&mut Map)) {
        let mut map = lock(&self.map);
        change(&mut map);
        let now = Arc::new(map.table());
        let before = std::mem::replace(&mut map.now, now);
        self.generation.fetch_add(1, Ordering::Release);
        for (space, sees) in &map.told {
            let none = Memory::default();
            let [was, is] = [&before, &map.now].map(|t| t.flat(*space).map_or(&none, |f| &f.memory));
            if !was.same(is) {
                sees(is);
            }
        }
        if !before.memory.same(&map.now.memory) {
            map.told_open.iter().for_each(|sees| sees(&map.now.memory));
            let Map { told_of, now, .. } = &mut *map;
            told_of.retain(|(slot, sees)| slot.upgrade().map(|s| sees(now.seen_by(&s))).is_some());
        }
        let Map { finding, now, .. } = &mut *map;
        finding.retain_mut(|f| {
            let Some(slot) = f.slot.upgrade() else { return false };
            let is = now.shown(&slot, f.area);
            if is != f.last {
                (f.finds)(&is);
                f.last = is;
            }
            true
        });
    }
    fn table(&self) -> Arc<Table> {
        lock(&self.map).now.clone()
    }

    /// The way in for one processor, or for a thread of anything else. Each one has its own.
    pub fn door(&self) -> Door {
        let generation = self.generation.load(Ordering::Acquire);
        // It is held by whoever calls.
        let machine = self.me.upgrade().expect("a machine lives while it is used");
        Door { table: self.table(), machine, generation, pokes: Pokes::new() }
    }

    /// Joins a line that leaves a device to one that enters another. A line that is moved by several is high while any of them has it high.
    pub fn join(&self, from: &Arc<Slot>, line: u16, to: &Arc<Slot>, enters: u16) {
        let mut high = lock(&to.inner);
        if high.high.len() <= enters.into() {
            high.high.resize(usize::from(enters) + 1, 0);
        }
        drop(high);
        self.wire(from, line, End::Slot(Arc::downgrade(to), enters));
    }
    pub fn join_sink(&self, from: &Arc<Slot>, line: u16, to: Arc<dyn Sink>, enters: u16) {
        self.wire(from, line, End::Sink(to, enters));
    }
    /// How many ends the lines of a device have.
    #[cfg(all(test, feature = "trials"))]
    pub(crate) fn ends(&self, slot: &Arc<Slot>) -> usize {
        lock(&slot.inner).wires.len()
    }
    fn wire(&self, from: &Arc<Slot>, line: u16, end: End) {
        let mut pokes = Pokes::new();
        {
            let mut inner = lock(&from.inner);
            if inner.out.levels.get(usize::from(line)) == Some(&true) {
                end.moved(true, &mut pokes);
            }
            // Those that went to a device that is not there any more would be kept for as long as this one is.
            inner.wires.retain(|(_, end)| !matches!(end, End::Slot(to, _) if to.strong_count() == 0));
            inner.wires.push((line, end));
        }
        self.poke_all(&mut pokes);
    }

    /// Who does what this device asks.
    pub fn set_outside(&self, slot: &Arc<Slot>, make: impl FnOnce(Back) -> Box<dyn Outside>) {
        let outside = make(Back { machine: self.me.clone(), slot: Arc::downgrade(slot) });
        lock(&slot.inner).outside = Some(outside);
    }

    /// Tells `sink` of the lines that enter a device; it goes on seeing them.
    pub fn watch_in(&self, slot: &Arc<Slot>, first: u16, count: u16, sink: Arc<dyn Sink>) {
        lock(&slot.inner).watch_in = Some(Watch { sink, first, count });
    }
    /// Tells `sink` of the lines that leave a device, and whoever was at their other end does not see them any more.
    pub fn watch_out(&self, slot: &Arc<Slot>, first: u16, count: u16, sink: Arc<dyn Sink>) {
        lock(&slot.inner).watch_out = Some(Watch { sink, first, count });
    }
    /// Puts a line that enters a device at a level, whatever those that are joined to it say.
    pub fn set_line(&self, slot: &Arc<Slot>, line: u16, high: bool) {
        self.enter(slot, In::Line(line, high));
    }
    /// Says something to a device as if it came by that line.
    /// True if the device asked `cx` for anything for it: an effect of any kind, also to ask or to put a timer.
    pub fn message(&self, slot: &Arc<Slot>, line: u16, at: u64, data: u64) -> bool {
        self.enter(slot, In::Message(line, at, data)) == 1
    }

    /// Of one device.
    pub fn reset(&self, slot: &Arc<Slot>, why: Reset) {
        self.enter(slot, In::Reset(why));
    }
    /// Of all of them, in the order in which they were put.
    pub fn reset_all(&self, why: Reset) {
        for s in self.slots() {
            self.reset(&s, why);
        }
    }

    fn enter(&self, slot: &Arc<Slot>, what: In) -> u64 {
        let mut pokes = Pokes::new();
        let (value, _) = slot.enter(self, &self.table(), Some(what), &mut pokes);
        self.poke_all(&mut pokes);
        value
    }
    fn poke(&self, slot: Arc<Slot>) {
        self.poke_all(&mut vec![slot]);
    }
    /// Has each one read its inbox, and those to whom that leaves something.
    fn poke_all(&self, pokes: &mut Pokes) {
        let mut done = 0u32;
        while !pokes.is_empty() {
            // It leaves the list before it is called: what comes for it from now on calls it again.
            let s = pokes.remove(0);
            done += 1;
            if done > 10_000 {
                // Lines that move each other without end: the rest is for the clock, so that whoever called goes on.
                self.clock.wake(s.id, self.clock.now());
                continue;
            }
            // The one before may have moved something.
            s.enter(self, &self.table(), None, pokes);
        }
    }

    /// Calls the devices when it is their time. For a thread of its own, that ends with `end`. It sleeps while nothing is due.
    pub fn serve(&self) {
        while let Some(id) = self.clock.wait() {
            self.due(id);
        }
    }
    pub fn end(&self) {
        self.clock.end();
    }
    fn due(&self, id: u32) {
        let slot = lock(&self.slots).get(id as usize).cloned().flatten();
        match slot {
            Some(s) => {
                let mut pokes = Pokes::new();
                s.due(self, &self.table(), &mut pokes);
                self.poke_all(&mut pokes);
            }
            None => self.clock.wake(id, Ns::NEVER),
        }
    }

    /// When the next thing is due.
    pub fn next_due(&self) -> Option<Ns> {
        self.first().map(|(at, _)| at)
    }
    fn first(&self) -> Option<(Ns, u32)> {
        loop {
            let (at, id) = self.clock.first()?;
            let slot = lock(&self.slots).get(id as usize).cloned().flatten();
            // The clock may have been told too early a time.
            let real = slot.map_or(Ns::NEVER, |s| {
                let mut inner = lock(&s.inner);
                if !inner.reading.is_empty() {
                    return at;
                }
                inner.queued = inner.out.first_timer().map_or(Ns::NEVER, |(at, _)| at);
                inner.queued
            });
            if real == at {
                return Some((at, id));
            }
            self.clock.wake(id, real);
        }
    }
    /// Moves a held clock until `to`, and does all that is due meanwhile in its order, each thing with the clock at its own time. False if it is already past.
    pub fn step(&self, to: Ns) -> Result<bool, Refused> {
        if !self.clock.is_held() {
            return Err(Refused::new("the clock of this machine moves by itself"));
        }
        if to < self.clock.now() {
            return Ok(false);
        }
        while let Some((at, id)) = self.first().filter(|(at, _)| *at <= to) {
            self.clock.set(at.max(self.clock.now()))?;
            self.due(id);
        }
        self.clock.set(to)?;
        Ok(true)
    }

    /// The state of every device, by its name. If it has to go with the memory, first the processors and the clock are stopped.
    pub fn take(&self) -> Vec<(String, Vec<u8>)> {
        let _turn = lock(&self.taking);
        let slots = self.slots();
        let table = self.table();
        // All at once, so that nothing that one said is missing in both or is in both. Whoever has one of these locks never waits for another one, but for this, and only one does this.
        let mut held: Vec<_> = slots.iter().map(|s| lock(&s.inner)).collect();
        let mut pokes = Pokes::new();
        for _ in 0..10_000 {
            pokes.clear();
            for (s, inner) in slots.iter().zip(&mut held) {
                inner.read_inbox(s, self, &table, &mut pokes);
            }
            if pokes.is_empty() {
                break;
            }
        }
        let states = slots.iter().zip(&held).map(|(s, inner)| (s.name.clone(), inner.kept.bytes())).collect();
        drop(held);
        self.poke_all(&mut pokes);
        states
    }
    /// The state of one device, at any moment.
    pub fn take_one(&self, slot: &Arc<Slot>) -> Vec<u8> {
        let mut pokes = Pokes::new();
        let bytes = {
            let mut inner = lock(&slot.inner);
            inner.read_inbox(slot, self, &self.table(), &mut pokes);
            inner.kept.bytes()
        };
        self.poke_all(&mut pokes);
        bytes
    }
    /// Puts the states back, with the processors and the clock stopped and the clock already at its time. All of them have to be there and be good: if one is not, nothing changes.
    pub fn put(&self, states: &[(String, Vec<u8>)]) -> Result<(), Refused> {
        let slots = self.slots();
        if let Some((name, _)) = states.iter().find(|(n, _)| !slots.iter().any(|s| s.name == *n)) {
            return Err(Refused::new(format!("there is a state of {name}, and this machine has none")));
        }
        let mut ready = Vec::new();
        for s in slots {
            let state = states.iter().find(|(n, _)| *n == s.name).ok_or_else(|| Refused::new(format!("the state of {} is missing", s.name)))?;
            let state = lock(&s.inner).kept.read_state(&state.1).map_err(|e| Refused::new(format!("{}: {e}", s.name)))?;
            ready.push((s, state));
        }
        // What was on its way belongs to the machine of before.
        let mut pokes: Pokes = ready.iter().map(|(s, _)| s.clone()).collect();
        self.poke_all(&mut pokes);
        self.quiet.store(true, Ordering::SeqCst);
        let mut failed = None;
        for (s, state) in ready.iter_mut().map(|(s, state)| (s.clone(), std::mem::replace(state, Box::new(())))) {
            if !s.put(self, state, &mut pokes) {
                failed = Some(s.name.clone());
            }
        }
        self.poke_all(&mut pokes);
        self.quiet.store(false, Ordering::SeqCst);
        // Told again: whoever already knew it does nothing, and if two states are not of the same instant that puts it right.
        for (s, _) in &ready {
            let lines: Vec<bool> = lock(&s.inner).high.iter().map(|n| *n > 0).collect();
            for (n, high) in lines.into_iter().enumerate() {
                self.set_line(s, n as u16, high);
            }
        }
        failed.map_or(Ok(()), |name| Err(Refused::new(format!("{name} failed with its state, and had to begin from nothing"))))
    }
    /// Puts back the state of one device while the rest goes on.
    pub fn put_one(&self, slot: &Arc<Slot>, state: &[u8]) -> Result<(), Refused> {
        let state = lock(&slot.inner).kept.read_state(state)?;
        let mut pokes = Pokes::new();
        let good = slot.put(self, state, &mut pokes);
        self.poke_all(&mut pokes);
        if good { Ok(()) } else { Err(Refused::new(format!("{} failed with its state, and had to begin from nothing", slot.name))) }
    }
}

impl End {
    fn moved(&self, high: bool, pokes: &mut Pokes) {
        match self {
            End::Sink(sink, line) => sink.line(*line, high),
            End::Slot(slot, line) => leave(slot, News::Line(*line, high), pokes),
        }
    }
    fn heard(&self, at: u64, data: u64, pokes: &mut Pokes) {
        match self {
            End::Sink(sink, line) => {
                sink.message(*line, at, data);
            }
            End::Slot(slot, line) => leave(slot, News::Message(*line, at, data), pokes),
        }
    }
}

/// Where the memory is that the device with that number brings, if there can be so many. See `Space`.
fn own_space(id: usize) -> Option<Space> {
    u16::try_from(id).ok()?.checked_add(0x8000).filter(|n| *n != u16::MAX).map(Space)
}

/// In the inbox of another one, who will be called.
fn leave(slot: &Weak<Slot>, news: News, pokes: &mut Pokes) {
    if let Some(s) = slot.upgrade() {
        s.send(news);
        if !pokes.iter().any(|p| Arc::ptr_eq(p, &s)) {
            pokes.push(s);
        }
    }
}

impl Slot {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn shape(&self) -> &Shape {
        &self.shape
    }
    /// The memory that it brings with it. Whoever moves the machine, or goes back to a moment of before, takes what it has as that of the guest, by the name of the device.
    pub fn memory(&self) -> Option<&Memory> {
        self.memory.as_ref()
    }
    fn own(&self) -> Option<Space> {
        self.memory.as_ref().and_then(|_| own_space(self.id as usize))
    }
    pub fn spent(&self) -> Spent {
        lock(&self.inner).spent.clone()
    }
    /// The level of each line that leaves it, and when each of its timers goes off.
    pub fn holds(&self) -> (Vec<bool>, Vec<Option<Ns>>) {
        let inner = lock(&self.inner);
        (inner.out.levels.clone(), inner.out.timers.clone())
    }
    /// Where each of its areas is, and the rank of each one.
    pub fn places(&self) -> (Vec<Option<(Space, u64)>>, Vec<i32>) {
        let inner = lock(&self.inner);
        (inner.out.places.clone(), inner.out.ranks.clone())
    }
    pub fn windows(&self) -> Vec<Option<Window>> {
        lock(&self.inner).out.windows.clone()
    }
    pub fn closed(&self) -> Vec<Option<(u64, u64)>> {
        lock(&self.inner).out.closed.clone()
    }
    /// What it asked and has no answer.
    pub fn under_way(&self) -> Vec<Token> {
        let inner = lock(&self.inner);
        inner.under_way.iter().map(|u| Token { epoch: inner.epoch, ask: u.ask }).collect()
    }
    /// For the laws: it panics when it has looked outside so many times, in this call or in the next ones. `None` puts it off, and says whether it had happened.
    #[cfg(feature = "trials")]
    pub fn trip(&self, after: Option<u32>) -> bool {
        std::mem::replace(&mut lock(&self.inner).out.trip, after).is_none()
    }

    fn send(&self, news: News) {
        let mut inbox = lock(&self.inbox);
        inbox.push_back(news);
        self.some.store(true, Ordering::Release);
    }

    #[inline]
    fn enter(&self, m: &Machine, t: &Table, what: Option<In>, pokes: &mut Pokes) -> (u64, Passed) {
        let mut inner = lock(&self.inner);
        inner.read_inbox(self, m, t, pokes);
        let Some(what) = what else { return (0, None) };
        let done = inner.run(self, m, t, &what, pokes);
        inner.read_inbox(self, m, t, pokes);
        done
    }

    fn due(&self, m: &Machine, t: &Table, pokes: &mut Pokes) {
        let mut inner = lock(&self.inner);
        inner.read_inbox(self, m, t, pokes);
        // A guest that sets a timer for before now has it once each time around, and the others have their turn.
        for _ in 0..64 {
            let now = m.clock.now();
            let Some((_, timer)) = inner.out.first_timer().filter(|(at, _)| *at <= now) else { break };
            inner.run(self, m, t, &In::Due(timer), pokes);
            if let Some(Some(at)) = inner.out.timers.get_mut(usize::from(timer)) {
                *at = (*at).max(now.after(1));
            }
            inner.read_inbox(self, m, t, pokes);
        }
        inner.queued = if inner.reading.is_empty() { inner.out.first_timer().map_or(Ns::NEVER, |(at, _)| at) } else { m.clock.now() };
        m.clock.wake(self.id, inner.queued);
    }

    /// False if the device failed with that state.
    fn put(&self, m: &Machine, state: Box<dyn Any + Send>, pokes: &mut Pokes) -> bool {
        let t = m.table();
        let mut inner = lock(&self.inner);
        // What was asked before is not of this state, although it has the same number.
        inner.forget_all();
        inner.epoch = inner.epoch.wrapping_add(1);
        inner.reading.retain(|n| matches!(n, News::Line(..)));
        inner.out.timers.clear();
        inner.out.timers_changed = true;
        inner.dead = false;
        let Inner { kept, out, .. } = &mut *inner;
        let mut cx = Cx { clock: &m.clock, memory: t.seen_by(self), out, now: None, own: self.own() };
        let good = catch_unwind(AssertUnwindSafe(|| kept.put(state, &mut cx))).is_ok();
        inner.out.not_again();
        if !good {
            inner.failed(self, m, &t);
        }
        inner.commit(self, m, pokes);
        inner.read_inbox(self, m, &t, pokes);
        good
    }
}

impl Inner {
    fn forget_all(&mut self) {
        for u in self.under_way.drain(..) {
            if let Some(o) = &mut self.outside {
                o.forget(Token { epoch: self.epoch, ask: u.ask });
            }
        }
    }
    /// One call to the device, whole or not at all.
    #[inline]
    fn run(&mut self, slot: &Slot, m: &Machine, t: &Table, what: &In, pokes: &mut Pokes) -> (u64, Passed) {
        // Whoever watches what enters is told, and it enters.
        match (&self.watch_in, what) {
            (Some(w), In::Line(line, high)) => _ = w.saw(*line, *high),
            (Some(w), In::Message(line, at, data)) => _ = w.heard(*line, *at, *data),
            _ => {}
        }
        if self.dead {
            return (u64::MAX, None);
        }
        let kind = match what {
            In::Read(..) => 0,
            In::Write(..) => 1,
            In::Line(..) | In::Message(..) => 2,
            In::Due(_) => 3,
            In::Answered(..) => 4,
            In::Reset(_) => 5,
        };
        self.spent.calls[kind] += 1;
        self.until -= 1;
        let begun = (self.until == 0).then(Instant::now);
        let mut now = None;
        let (mut value, mut whole) = (u64::MAX, false);
        for again in [false, true] {
            if let In::Due(timer) = what
                && let Some(at) = self.out.timers.get_mut(usize::from(*timer))
            {
                *at = None;
            }
            let mut cx = Cx { clock: &m.clock, memory: t.seen_by(slot), out: &mut self.out, now, own: slot.own() };
            match catch_unwind(AssertUnwindSafe(|| self.kept.call(what, &mut cx))) {
                Ok(v) => {
                    (value, whole) = (v, true);
                    break;
                }
                Err(_) => {
                    now = cx.now;
                    self.failed(slot, m, t);
                    if self.dead {
                        break;
                    }
                    if again {
                        self.spent.left_out += 1;
                        if let In::Due(timer) = what
                            && let Some(at) = self.out.timers.get_mut(usize::from(*timer))
                        {
                            *at = None;
                        }
                    }
                }
            }
        }
        if let In::Reset(_) = what {
            self.tell_again();
        }
        let pass = self.out.pass.take();
        // One that failed twice is as it was, and what it says to be so again is not for this.
        if whole && let In::Message(..) = what {
            value = u64::from(!self.out.effects.is_empty() || self.out.timers_changed);
        }
        self.commit(slot, m, pokes);
        if let Some(begun) = begun {
            // How many until the next one changes each time, so that a guest that does the same over and over is not always measured at the same point.
            self.spent.ns[kind] += begun.elapsed().as_nanos() as u64 * self.stands_for;
            self.odd ^= self.odd << 13;
            self.odd ^= self.odd >> 17;
            self.odd ^= self.odd << 5;
            self.until = self.odd % 127 + 1;
            self.stands_for = self.until.into();
        }
        (value, pass)
    }

    /// The device panicked: it goes back to how it was before the call; if it cannot, to how it was when it was turned on; and if not even that, nobody answers there.
    #[cold]
    fn failed(&mut self, slot: &Slot, m: &Machine, t: &Table) {
        self.spent.failures = self.spent.failures.saturating_add(1);
        self.out.undo();
        let Inner { kept, out, .. } = self;
        let mut cx = Cx { clock: &m.clock, memory: t.seen_by(slot), out, now: None, own: slot.own() };
        if catch_unwind(AssertUnwindSafe(|| kept.back(&mut cx))).is_ok() {
            self.out.not_again();
            return;
        }
        self.spent.fresh = self.spent.fresh.saturating_add(1);
        self.out.undo();
        let Inner { kept, out, .. } = self;
        let mut cx = Cx { clock: &m.clock, memory: t.seen_by(slot), out, now: None, own: slot.own() };
        if !matches!(catch_unwind(AssertUnwindSafe(|| kept.fresh(&mut cx))), Ok(Ok(()))) {
            self.out.undo();
            self.dead = true;
        }
        self.tell_again();
    }

    /// After a reset it knows nothing of the lines that enter it.
    fn tell_again(&mut self) {
        let high = self.high.iter().enumerate().filter(|(_, n)| **n > 0).map(|(line, _)| News::Again(line as u16));
        self.reading.extend(high);
    }

    /// Does what the call asked for.
    #[inline]
    fn commit(&mut self, slot: &Slot, m: &Machine, pokes: &mut Pokes) {
        if !self.out.effects.is_empty() {
            self.effects(slot, m, pokes);
        }
        if std::mem::take(&mut self.out.timers_changed) {
            let first = self.out.first_timer().map_or(Ns::NEVER, |(at, _)| at);
            // For a later one the clock is left as it is: it calls too early, once, and is told then.
            if first < self.queued {
                self.queued = first;
                m.clock.wake(slot.id, first);
            }
        }
    }

    fn effects(&mut self, slot: &Slot, m: &Machine, pokes: &mut Pokes) {
        let mut effects = std::mem::take(&mut self.out.effects);
        let (mut moves, mut asked) = (Vec::new(), false);
        for e in effects.drain(..) {
            match e {
                Effect::Line(line, high) => self.moved(line, high, pokes),
                Effect::Send(line, at, data) => {
                    if !self.watch_out.as_ref().is_some_and(|w| w.heard(line, at, data)) {
                        for (_, end) in self.wires.iter().filter(|(l, _)| *l == line) {
                            end.heard(at, data, pokes);
                        }
                    }
                }
                Effect::Place { .. } | Effect::Rank { .. } | Effect::Window { .. } | Effect::Close { .. } => moves.push(e),
                Effect::Ask(ask, what) => {
                    // The device says it again when it goes back, and it is already on its way.
                    if self.under_way.iter().any(|u| u.ask == ask) {
                        continue;
                    }
                    let work = what.is_work();
                    let token = Token { epoch: self.epoch, ask };
                    let answer = match &mut self.outside {
                        Some(o) => {
                            asked = true;
                            o.ask(token, what)
                        }
                        // Nobody at the other end: letters are lost, as in a cable that goes nowhere.
                        None => match what {
                            Request::Send(_) => Some(Answer::Done),
                            _ if !work => None,
                            _ => Some(Answer::Failed),
                        },
                    };
                    let at_once = answer.is_some();
                    if let Some(answer) = answer {
                        self.reading.push_back(News::Answer(token, answer));
                    }
                    self.under_way.push(UnderWay { ask, since: (work && !at_once).then(Instant::now) });
                    self.spent.answers += u64::from(work && at_once);
                }
                Effect::Unsure(ask) => {
                    if !self.under_way.iter().any(|u| u.ask == ask) {
                        self.under_way.push(UnderWay { ask, since: None });
                        if !m.keeps.load(Ordering::Relaxed) {
                            self.reading.push_back(News::Answer(Token { epoch: self.epoch, ask }, Answer::Unknown));
                        }
                    }
                }
                Effect::Forget(ask) => {
                    if let Some(n) = self.under_way.iter().position(|u| u.ask == ask) {
                        self.under_way.swap_remove(n);
                        if let Some(o) = &mut self.outside {
                            o.forget(Token { epoch: self.epoch, ask });
                        }
                    }
                }
                Effect::Tell(what) => {
                    if let Some(l) = m.listens.get() {
                        l(&slot.name, &what);
                    }
                    if let Some(o) = &mut self.outside {
                        o.tell(what);
                    }
                }
                Effect::Signal(at, data) => {
                    let Some((at, data)) = slot.behind.get().map_or(Some((at, data)), |b| b.message(at, data)) else { continue };
                    let to = lock(&m.signals).clone();
                    match to {
                        Some(To::Call(to)) => to(at, data),
                        Some(To::Slot(slot, line)) => leave(&slot, News::Message(line, at, data.into()), pokes),
                        None => {}
                    }
                }
            }
        }
        if !moves.is_empty()
            // Taken out in the middle of its call, it moves nothing: its number may be of another one already.
            && let Some(me) = lock(&m.slots).get(slot.id as usize).cloned().flatten().filter(|s| std::ptr::eq(&**s, slot))
        {
            m.remap(|map| {
                for e in moves {
                    match e {
                        Effect::Place { area, to, .. } => map.place(&me, area, to),
                        Effect::Rank { area, to, .. } => map.rank(&me, area, to),
                        Effect::Window { n, to, .. } => map.window(Some(&me), n, to),
                        Effect::Close { n, to, .. } => map.close(me.id, n, to),
                        _ => {}
                    }
                }
            });
        }
        // After what this call moved, so that nothing is written where it no longer is.
        if asked && let Some(o) = &mut self.outside {
            o.asked();
        }
        // The same memory serves for the next call.
        self.out.effects = effects;
    }

    /// A line of this device moved.
    fn moved(&mut self, line: u16, high: bool, pokes: &mut Pokes) {
        if self.watch_out.as_ref().is_some_and(|w| w.saw(line, high)) {
            return;
        }
        for (_, end) in self.wires.iter().filter(|(l, _)| *l == line) {
            end.moved(high, pokes);
        }
    }

    #[inline]
    fn read_inbox(&mut self, slot: &Slot, m: &Machine, t: &Table, pokes: &mut Pokes) {
        if !self.reading.is_empty() || slot.some.load(Ordering::Acquire) {
            self.read_news(slot, m, t, pokes);
        }
    }
    fn read_news(&mut self, slot: &Slot, m: &Machine, t: &Table, pokes: &mut Pokes) {
        for _ in 0..4096 {
            let Some(news) = self.reading.pop_front() else {
                if !slot.some.swap(false, Ordering::AcqRel) {
                    return;
                }
                std::mem::swap(&mut self.reading, &mut *lock(&slot.inbox));
                continue;
            };
            match news {
                News::Line(line, high) => {
                    let n = usize::from(line);
                    if self.high.len() <= n {
                        self.high.resize(n + 1, 0);
                    }
                    let before = self.high[n];
                    self.high[n] = if high { before.saturating_add(1) } else { before.saturating_sub(1) };
                    if (before == 0) != (self.high[n] == 0) && !m.quiet.load(Ordering::Relaxed) {
                        self.run(slot, m, t, &In::Line(line, high), pokes);
                    }
                }
                News::Again(line) => {
                    if self.high[usize::from(line)] > 0 && !m.quiet.load(Ordering::Relaxed) {
                        self.run(slot, m, t, &In::Line(line, true), pokes);
                    }
                }
                News::Message(line, at, data) => {
                    if !m.quiet.load(Ordering::Relaxed) {
                        self.run(slot, m, t, &In::Message(line, at, data), pokes);
                    }
                }
                News::Answer(token, answer) => {
                    let found = self.under_way.iter_mut().find(|u| token.epoch == self.epoch && u.ask == token.ask);
                    if let Some(u) = found {
                        if let Some(since) = u.since.take() {
                            self.spent.answers += 1;
                            self.spent.waited_ns += since.elapsed().as_nanos() as u64;
                        }
                        // It is under way until the device has seen the answer: if it fails with it, it goes back to a state that waits for it, and it must not be asked again.
                        let left_out = self.spent.left_out;
                        self.run(slot, m, t, &In::Answered(token.ask, answer), pokes);
                        if self.spent.left_out != left_out {
                            // It cannot with that answer. One that it was not done lets it go on.
                            self.run(slot, m, t, &In::Answered(token.ask, Answer::Failed), pokes);
                        }
                        self.under_way.retain(|u| u.ask != token.ask);
                    }
                }
            }
        }
        // A guest that keeps it busy does not keep whoever called: the clock comes back for the rest.
        self.queued = m.clock.now();
        m.clock.wake(slot.id, self.queued);
    }
}

/// The way in to a machine for one thread. Finding whose an address is takes no lock: only when something was moved is the table asked for again.
pub struct Door {
    machine: Arc<Machine>,
    table: Arc<Table>,
    generation: u64,
    pokes: Pokes,
}

impl Door {
    pub fn machine(&self) -> &Arc<Machine> {
        &self.machine
    }

    #[inline]
    fn look(&mut self) {
        let now = self.machine.generation.load(Ordering::Acquire);
        if now != self.generation {
            self.generation = now;
            self.table = self.machine.table();
        }
    }

    /// Reads from 1 byte on, the lowest address first. Where nobody is, what nobody answers.
    pub fn read(&mut self, space: Space, at: u64, out: &mut [u8]) {
        self.access(space, at, Bytes::Read(out));
    }
    /// Writes. Where nobody is, nothing happens.
    pub fn write(&mut self, space: Space, at: u64, bytes: &[u8]) {
        self.access(space, at, Bytes::Write(bytes));
    }

    /// For the laws: the same as `read` or `write`, in an area of a device wherever it is, also if it is nowhere.
    #[cfg(feature = "trials")]
    pub(crate) fn reach(&mut self, slot: &Arc<Slot>, area: u16, at: u64, bytes: Result<&mut [u8], &[u8]>) {
        self.look();
        // One more space, that no board has.
        const APART: Space = Space(u16::MAX);
        let ranges = slot.shape.areas.get(usize::from(area)).map(|a| Range { first: 0, last: a.size - 1, slot: slot.clone(), area, from: 0, read_only: false });
        let mut table = Table { spaces: self.table.spaces.clone(), memory: self.table.memory.clone(), behind: self.table.behind.clone() };
        table.spaces.push((APART, Arc::new(Flat { ranges: ranges.into_iter().collect(), ..Flat::default() })));
        let bytes = bytes.map_or_else(Bytes::Write, Bytes::Read);
        Way { machine: &self.machine, table: &table, pokes: &mut self.pokes }.access(APART, at, bytes, 0);
        self.machine.poke_all(&mut self.pokes);
    }

    #[inline]
    fn access(&mut self, space: Space, at: u64, bytes: Bytes<'_>) {
        #[cfg(feature = "trials")]
        let tell = |machine: &Machine, looked| machine.on_access.get().into_iter().for_each(|f| f(space, at, matches!(bytes, Bytes::Write(_)), looked));
        #[cfg(feature = "trials")]
        tell(&self.machine, false);
        self.look();
        #[cfg(feature = "trials")]
        tell(&self.machine, true);
        Way { machine: &self.machine, table: &self.table, pokes: &mut self.pokes }.access(space, at, bytes, 0);
        if !self.pokes.is_empty() {
            self.machine.poke_all(&mut self.pokes);
        }
    }
}

/// One access on its way.
struct Way<'a> {
    machine: &'a Machine,
    table: &'a Table,
    pokes: &'a mut Pokes,
}

impl Way<'_> {
    #[inline]
    fn access(&mut self, space: Space, at: u64, mut bytes: Bytes<'_>, hops: u8) {
        let len = bytes.len();
        // The way of nearly all: whole inside of one, and as wide as it wants.
        if let (Some(r), Some(size)) = (self.table.find(space, at), Size::of(len)) {
            let (area, from) = (r.area(), r.from + (at - r.first));
            if size >= area.works.0.max(area.accepts.0)
                && size <= area.works.1.min(area.accepts.1)
                && (area.unaligned || from & (len as u64 - 1) == 0)
                && len as u64 <= area.size - from
            {
                return self.one(r, from, size, bytes, hops);
            }
        }
        self.pieces(space, at, &mut bytes, hops);
    }

    #[inline]
    fn one(&mut self, r: &Range, at: u64, size: Size, mut bytes: Bytes<'_>, hops: u8) {
        if r.read_only && matches!(bytes, Bytes::Write(_)) {
            return;
        }
        let (place, order) = (Place { area: r.area, at }, r.area().order);
        let what = match &bytes {
            Bytes::Read(_) => In::Read(place, size),
            Bytes::Write(b) => In::Write(place, size, order.number(b)),
        };
        let (value, pass) = r.slot.enter(self.machine, self.table, Some(what), self.pokes);
        match pass {
            Some((space, at)) if hops < 4 => {
                // What the first one left for others is done before the second one is asked.
                self.machine.poke_all(self.pokes);
                self.access(space, at, bytes, hops + 1);
            }
            Some(_) => self.nobody(Space::MEMORY, &mut bytes),
            None => {
                if let Bytes::Read(out) = bytes {
                    order.bytes(value, out);
                }
            }
        }
    }

    /// One that is too wide or too narrow, or that goes from one to another.
    fn pieces(&mut self, space: Space, mut at: u64, bytes: &mut Bytes<'_>, hops: u8) {
        let table = self.table;
        let none = Memory::default();
        let mut done = 0;
        let len = bytes.len();
        while done < len {
            let left = len - done;
            let writes = matches!(bytes, Bytes::Write(_));
            let hears = || table.flat(space)?.orders.iter().find(|r| writes && r.first <= at && at <= r.last);
            let n = match table.find(space, at).or_else(hears) {
                Some(r) => {
                    // Whoever is where it begins answers for all that is inside of its area, although another one is over a part of it.
                    let from = r.from + (at - r.first);
                    let inside = usize::try_from(r.area().size - from).unwrap_or(usize::MAX).min(left);
                    let n = widest(r.area(), from, inside.min(r.area().accepts.1.bytes()));
                    self.accepted(r, from, bytes.piece(done, n), hops);
                    n
                }
                None => {
                    // As much of the memory as there is until the next one that is somebody's.
                    let (ranges, memory) = table.flat(space).map_or((&[][..], &none), |f| (&f.ranges[..], &f.memory));
                    let orders = table.flat(space).filter(|_| writes).map_or(&[][..], |f| &f.orders[..]);
                    let next = |all: &[Range]| all.iter().map(|r| r.first).find(|f| *f > at).unwrap_or(u64::MAX);
                    let free = next(ranges).min(next(orders)) - at;
                    // The last address of all is one byte, although nothing is left after it.
                    let mut n = usize::try_from(free).unwrap_or(usize::MAX).clamp(1, left);
                    let go = |piece: Bytes<'_>| match piece {
                        Bytes::Read(out) => memory.read(at, out).is_ok(),
                        Bytes::Write(b) => memory.write(at, b).is_ok(),
                    };
                    if !go(bytes.piece(done, n)) {
                        n = 1;
                        if !go(bytes.piece(done, 1)) {
                            self.nobody(space, &mut bytes.piece(done, 1));
                        }
                    }
                    n
                }
            };
            done += n;
            // The last address goes on nowhere.
            let Some(next) = at.checked_add(n as u64) else {
                self.nobody(space, &mut bytes.piece(done, len - done));
                return;
            };
            at = next;
        }
    }

    /// A piece as wide as its area accepts, in those that the device understands.
    fn accepted(&mut self, r: &Range, from: u64, mut bytes: Bytes<'_>, hops: u8) {
        let area = r.area();
        let len = bytes.len();
        if len < area.accepts.0.bytes() {
            if let Bytes::Read(out) = bytes {
                out.fill(0);
            }
            return;
        }
        let mut done = 0;
        while done < len {
            let at = from + done as u64;
            let n = widest(area, at, (len - done).min(area.works.1.bytes()));
            let piece = bytes.piece(done, n);
            match Size::of(n) {
                Some(size) if size >= area.works.0 => self.one(r, at, size, piece, hops),
                _ => self.narrow(r, at, piece, hops),
            }
            done += n;
        }
    }

    fn narrow(&mut self, r: &Range, from: u64, bytes: Bytes<'_>, hops: u8) {
        let least = r.area().works.0;
        let wide = least.bytes();
        let skip = (from % wide as u64) as usize;
        let at = from - skip as u64;
        let mut whole = [0; 8];
        match bytes {
            Bytes::Read(out) => {
                self.one(r, at, least, Bytes::Read(&mut whole[..wide]), hops);
                // One that is not in its place may ask for more than the register has.
                let n = out.len().min(wide - skip);
                out[..n].copy_from_slice(&whole[skip..skip + n]);
                out[n..].fill(0);
            }
            Bytes::Write(b) => {
                let n = b.len().min(wide - skip);
                whole[skip..skip + n].copy_from_slice(&b[..n]);
                self.one(r, at, least, Bytes::Write(&whole[..wide]), hops);
            }
        }
    }

    fn nobody(&self, space: Space, bytes: &mut Bytes<'_>) {
        if let Bytes::Read(out) = bytes {
            out.fill(self.machine.nobody[usize::from(space == Space::PORTS)]);
        }
    }
}

/// How many bytes from there go together, `most` or less.
fn widest(area: &Area, from: u64, most: usize) -> usize {
    [8, 4, 2, 1].into_iter().find(|n| *n <= most && (area.unaligned || from.is_multiple_of(*n as u64))).unwrap_or(1)
}

enum Bytes<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

impl Bytes<'_> {
    fn len(&self) -> usize {
        match self {
            Bytes::Read(b) => b.len(),
            Bytes::Write(b) => b.len(),
        }
    }
    fn piece(&mut self, at: usize, len: usize) -> Bytes<'_> {
        match self {
            Bytes::Read(b) => Bytes::Read(&mut b[at..at + len]),
            Bytes::Write(b) => Bytes::Write(&b[at..at + len]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_space_of_each_device() {
        assert_eq!([0, 5, 0x7ffe, 0x7fff, 0x8000, usize::MAX].map(own_space), [Some(Space(0x8000)), Some(Space(0x8005)), Some(Space(0xfffe)), None, None, None]);
    }
}
