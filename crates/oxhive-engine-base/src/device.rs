// Own
//! What every device is, and all that it can do outside of itself.
use crate::clock::Clock;
use crate::memory::Memory;
use crate::secret::Secret;
use crate::state::{Bytes, State, Value};
use crate::packet::{Arrived, Frame, Packet, Takes, Work};
use crate::words::{Ask, Fifo, Ns, Order, Place, Refused, Size, Space, Window};
use std::borrow::Cow;
use std::sync::Arc;

/// What every device is. The engine knows no more of any of them. `oxhive-engine-chips/src/serial` is the example.
///
/// Each call is done whole or not at all: what it asks of `Cx` is done when it returns. If it panics, the state goes back to what it was before the call, `resume` puts the rest right, and
/// the call is done once more; if it panics again it is left out, and a read gives ones.
pub trait Device: Send + Sized + 'static {
    /// As people write it to ask for one.
    const NAME: &'static str;
    /// What it is made with. It never changes.
    type Setup: Clone + Send + 'static;
    /// All that a guest can notice of it, and nothing else.
    type State: State;

    /// Part of its state stays when it is reset, as what a battery keeps. The laws then do not ask that it be as a new one.
    const OUTLIVES_RESET: bool = false;
    /// The options that a person can give it.
    const OPTIONS: &'static [Opt] = &[];
    /// From those options to what it is made with. An error is read by a person.
    fn setup(options: &Options) -> Result<Self::Setup, Refused>;

    /// It is reset with `Reset::On` before anything else, or it is given a state.
    fn new(setup: Self::Setup) -> Result<Self, Refused>;
    /// Its registers and its lines. It is asked once.
    fn shape(&self) -> Shape;
    /// Memory that it brings with it, as the one of the picture of a card: it was made in `setup` and is kept in the `Setup`, so a new one after a failure has the same. It gets a space of its own (`cx.own`), where nobody sees it
    /// until a window shows it. Its contents are not in the state: whoever moves the machine takes them with the rest of the memory, by `Slot::memory`. A reset leaves them as they are. It is asked once.
    fn memory(&self) -> Option<Memory> {
        None
    }
    /// For the laws: the same, with a copy (`Memory::copied`) of the memory that it brings, so that two devices do not write in the same one.
    fn apart(setup: &Self::Setup) -> Self::Setup {
        setup.clone()
    }
    /// For the laws: the memory where it writes and that whoever makes the machine puts in a space, with `Machine::set_memory_of`. Whoever moves the machine takes only what `Machine::memories` has, so one that is neither here nor
    /// in `memory` would stay behind, and the laws find it.
    fn elsewhere(_setup: &Self::Setup) -> Vec<Memory> {
        Vec::new()
    }
    fn state(&mut self) -> &mut Self::State;
    /// Its state, copied where the last one was kept. Only one that has it in several places has to write this.
    fn keep(&mut self, kept: &mut Self::State) {
        crate::Value::keep(self.state(), kept);
    }
    /// Takes that state as its own; `resume` comes next. The other way around of `keep`.
    fn put(&mut self, state: Self::State) {
        *self.state() = state;
    }

    /// Whether this device can go on from that state. It comes from a file or from another node: whatever could end in a panic or in a place out of bounds is refused here.
    fn check(&self, _state: &Self::State) -> Result<(), Refused> {
        Ok(())
    }
    /// Why the machine may not be moved to another engine now, nor go back to a moment of before: a sentence for a person, that says what to do so that it can. Whoever moves it asks, and it is up to them.
    fn stays(&self) -> Option<Cow<'static, str>> {
        None
    }
    /// The state has just been put there, perhaps in another engine. Works out again what is not in it, and says to `cx` everything that it holds: every line, timer and place,
    /// and what is under way, with its number: `cx.ask` if doing it twice does no harm, `cx.unsure` if it does. Whoever put the state sorts out what was already so.
    fn resume(&mut self, cx: &mut Cx<'_>);
    /// It starts again, and says the same as `resume`. It takes the lines that enter it as low: those that are high are told right after. What it had asked for and does not want any more, it forgets (`cx.forget`).
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_>);

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx<'_>) -> u64;
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_>);
    /// A line that enters it. If it is told the level that it already had nothing happens.
    fn line(&mut self, _line: u16, _high: bool, _cx: &mut Cx<'_>) {}
    /// What the device at the other end of that line said with `cx.send`. What the two numbers are is between them.
    fn message(&mut self, _line: u16, _at: u64, _data: u64, _cx: &mut Cx<'_>) {}
    /// A timer went off. It is not set any more.
    fn due(&mut self, _timer: u16, _cx: &mut Cx<'_>) {}
    /// The answer to something that it asked. Each one comes once.
    fn answered(&mut self, _ask: Ask, _answer: &Answer, _cx: &mut Cx<'_>) {}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reset {
    /// It is the first one: there was nothing before.
    On,
    /// Of the whole machine.
    Machine,
    /// Only of its bus or of itself, asked for by the guest.
    Bus,
}

/// What is seen of a device from the outside.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub areas: Vec<Area>,
    pub lines_in: Vec<Lines>,
    pub lines_out: Vec<Lines>,
}

/// Registers that go together. Where they are is said by the board, or by the device with `cx.place`.
#[derive(Clone, Debug)]
pub struct Area {
    pub name: &'static str,
    /// How many bytes; not 0.
    pub size: u64,
    /// The narrowest and the widest access that is accepted. A wider one is cut; a narrower one reads zeros and writes nothing.
    pub accepts: (Size, Size),
    /// The narrowest and the widest one that the device understands: `read` and `write` are only called with these. A wider one comes to it in pieces, the lowest address first. For
    /// one that is narrower the whole register is read, or written with the rest at 0.
    pub works: (Size, Size),
    /// The place of an access may be no multiple of its size. If not, it is cut until it is.
    pub unaligned: bool,
    pub order: Order,
}

impl Area {
    /// It accepts and understands 1, 2 and 4 bytes, the lowest first, and the rest is said after it: `Area::new("com", 8).works(Size::One, Size::One)`.
    pub fn new(name: &'static str, size: u64) -> Area {
        Area { name, size, accepts: (Size::One, Size::Four), works: (Size::One, Size::Four), unaligned: false, order: Order::Little }
    }
    pub fn accepts(self, least: Size, most: Size) -> Area {
        Area { accepts: (least, most), ..self }
    }
    pub fn works(self, least: Size, most: Size) -> Area {
        Area { works: (least, most), ..self }
    }
    pub fn unaligned(self) -> Area {
        Area { unaligned: true, ..self }
    }
    pub fn order(self, order: Order) -> Area {
        Area { order, ..self }
    }
}

/// Lines with one name. All those that enter a device are numbered together, and so are those that leave.
#[derive(Clone, Debug)]
pub struct Lines {
    /// The one of qtest and QMP. `unnamed-gpio-in` if it has none.
    pub name: &'static str,
    pub first: u16,
    pub count: u16,
}

/// An option of a device.
#[derive(Clone, Copy, Debug)]
pub struct Opt {
    pub name: &'static str,
    /// `number`, `yes`, `text`.
    pub kind: &'static str,
    pub about: &'static str,
}

/// What a person wrote for a device, as `name=value`.
#[derive(Clone, Debug, Default)]
pub struct Options(pub Vec<(String, String)>);

impl Options {
    pub fn text(&self, name: &str) -> Option<&str> {
        // The last one counts.
        self.0.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
    /// In ten, or in sixteen with `0x`.
    pub fn number(&self, name: &str) -> Result<Option<u64>, Refused> {
        let Some(text) = self.text(name) else { return Ok(None) };
        let n = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            // The library would take a sign.
            Some(hex) if !hex.starts_with('+') => u64::from_str_radix(hex, 16).ok(),
            Some(_) => None,
            None if text.starts_with('+') => None,
            None => text.parse().ok(),
        };
        n.map(Some).ok_or_else(|| Refused::new(format!("{name}={text}: that is not a number")))
    }
    /// A number that fits where it goes.
    pub fn fitting<T: TryFrom<u64>>(&self, name: &str) -> Result<Option<T>, Refused> {
        self.number(name)?.map(|n| T::try_from(n).map_err(|_| Refused::new(format!("{name}={n}: that is too much")))).transpose()
    }
    pub fn yes(&self, name: &str) -> Result<Option<bool>, Refused> {
        match self.text(name) {
            None => Ok(None),
            Some("on" | "yes" | "true" | "y") => Ok(Some(true)),
            Some("off" | "no" | "false" | "n") => Ok(Some(false)),
            Some(other) => Err(Refused::new(format!("{name}={other}: it is on or off"))),
        }
    }
}

/// The letters that go in one request.
pub type Letters = Fifo<32>;

/// Something that a device asks outside. More kinds will come: whoever serves them says `Answer::Failed` to what it does not know.
#[derive(Clone, PartialEq, Debug)]
#[non_exhaustive]
pub enum Request {
    /// Letters for the other end of a cable. `Done`, or `Failed` if nobody will ever take them.
    Send(Letters),
    /// Whatever comes from the other end: up to so many `Letters`, or a `Break`. It has no answer until there is something.
    Listen { most: u16 },
    /// The signals of a modem (`signals`), when they are no longer these. No answer if there are none to look at.
    Signals { seen: u8 },
    /// Whatever a person does next with these (`inputs`): `Input`. No answer until there is something.
    Input { with: u8 },
    /// Bytes of a drive: `Bytes`, as many as asked for, or `Failed`.
    Read { at: u64, len: u32 },
    /// Bytes for a drive: `Done` or `Failed`.
    Write { at: u64, bytes: Box<[u8]> },
    /// All that was written before is safe: `Done` or `Failed`.
    Flush,
    /// Bytes of a drive, straight to the memory of the guest: `Done` or `Failed`, and then some of it may be there.
    Fill { at: u64, to: Pieces },
    /// Bytes for a drive, straight from the memory of the guest: `Done` or `Failed`. With `safe` they are so before the answer, as with a `Flush`.
    Drain { at: u64, from: Pieces, safe: bool },
    /// Zeros in a drive. With `unmap` its room may be given back. `Done` or `Failed`.
    Zero { at: u64, len: u64, unmap: bool },
    /// The guest does not need what is there any more: `Done` or `Failed`.
    GiveBack { at: u64, len: u64 },
    /// The next packet of a network, straight to the memory of the guest: `Filled`. No answer until there is one.
    Receive { to: Pieces },
    /// A packet for the network, whatever its work is: `Done`, or `Failed` if it is lost. In `resume` it is `unsure`: a network may lose one, and does not expect it twice.
    Transmit { bytes: Frame, work: Work },
    /// The next packets of a network, up to so many, for whoever looks at them before knowing where they go: `Packets`. No answer until there is one.
    Hear { most: u16, takes: Takes },
    /// The next packets of a network, straight into buffers of the guest with no copy between: `Went`. The first buffer has the first `counts[0]` of these pieces, the next one the `counts[1]` after them, and so on. No answer until there is one.
    ///
    /// - Each packet goes on from the beginning of a buffer, over as many as it needs, and the next one begins in the one after. The first `head` bytes of each are left alone, for the header of the device, and so are those of
    ///   `Arrived::first`, that come in the answer and not in the memory: the device looks at them there, and writes them if the packet is for its guest.
    /// - The buffers are of the guest: they may be no memory, or lie over each other or over anything else of it. They are only written, and only as `Memory::lend_all` lends them, with `Lent::wrote` after the writing and before the
    ///   answer. One that cannot be lent makes it `Failed`, or `Packets`.
    /// - One longer than what is left of the buffers is never cut: it comes in the next answer, whole and in `Packets`, or it is lost. The device gives room for the longest that it takes.
    /// - Whoever cannot do it so (there is a filter, the net has more ends, what is beyond is no file that reads in pieces) answers `Packets`, as to a `Hear` of any number up to that of the buffers.
    /// - Nobody waits for it at a stop, but from then on nothing more is written until the machine goes on, and nothing at all once `Outside::forget` has returned. That one may wait here, by exception, for a reading that is under
    ///   way, as it is of a file that never waits: with a lock that is only of the reading, and that nobody holds when he answers.
    Into { pieces: Pieces, counts: Arc<[u16]>, head: u16, takes: Takes },
    /// Whether there is a cable that works: `Link`, when it is no longer this.
    Link { seen: bool },
    /// What there is in a drive that can be changed: `Medium`, at once if its `change` is not the one that was seen, and if it is, when it changes. A device begins with 0 seen, and nobody ever answers with that.
    Medium { seen: u64 },
    /// The guest does not use these pages of its memory: the node may have them. They are read as zeros when it wants them again. `Done` or `Failed`.
    Leave { pages: Pieces },
    /// A message of the guest for a server, and the room for its answer: `Filled`, or `Failed` if what it says cannot be understood. `from` is read whole before `to` is touched, because the guest may
    /// have given the same memory for both. In `resume` it is `unsure`: nobody knows what a server had done.
    Serve { from: Pieces, to: Pieces },
    /// The queues of a device of VirtIO themselves, for another process, or the kernel, that shares the memory of the guest and serves them by itself. No answer while it has them; then `Places`, once it has
    /// ended what it had taken and touches nothing more. `Failed` if there is nobody, or it is gone: only its device knows whether to ask again.
    ///
    /// - With no queues, the device wants them back: that one gets its `Places`, and then this one `Done`.
    /// - It is given back also without being asked, before the state of the machine is taken. The device asks for it again at once, with the places that it was told, and that waits until the machine goes on; so also in `resume`.
    /// - Whoever serves this looks at the addresses, that are of the guest: each queue has to be whole in the memory that is shared. What the other one writes is noted in `Memory::changed`.
    /// - A device forgets it only when its guest begins again. That is not enough for the other one to stop writing, so whoever begins the machine again, takes the device out or takes memory away waits until it has.
    Lend { features: u64, queues: Arc<[Shared]> },
    /// For a TPM that is apart.
    Tpm(Tpm),
    /// For one of the drives, of the queues of a network, or of the serial ports, of a device that has several: the answer is that of the request inside. One is not put in another.
    Of { drive: u8, what: Box<Request> },
}

impl Request {
    /// Whether the guest waits for it, and not the other way around.
    pub fn is_work(&self) -> bool {
        match self {
            Request::Listen { .. } | Request::Signals { .. } | Request::Input { .. } | Request::Receive { .. } | Request::Medium { .. } => false,
            Request::Hear { .. } | Request::Into { .. } | Request::Link { .. } => false,
            Request::Lend { queues, .. } => queues.is_empty(),
            Request::Of { what, .. } => what.is_work(),
            _ => true,
        }
    }
}

/// A queue of VirtIO that is lent: its number, how many places it has, and where its three parts are in the memory of the guest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shared {
    pub number: u16,
    pub size: u16,
    pub table: u64,
    pub driver: u64,
    pub device: u64,
    /// How far it got. In a split queue, the count of the next buffer to take, in the lower 16 bits, and the others are 0. In a packed one, the place of the next buffer to take in the lower 16 bits,
    /// and that where the next used one is written in the upper ones, each with its turn in its highest bit.
    pub next: u32,
}

#[derive(Clone, PartialEq, Debug)]
#[non_exhaustive]
pub enum Answer {
    Done,
    /// It was not done, and will not be.
    Failed,
    /// It was not done because there is no room left for it. It may be so later.
    NoRoom,
    /// Nobody knows whether it was done: it was under way when the state was put in another engine, and its device said `unsure`.
    Unknown,
    Letters(Letters),
    Break,
    Signals(u8),
    Bytes(Box<[u8]>),
    /// What happened at once, in its order.
    Input(Box<[Input]>),
    /// So many bytes were put in the memory that was given.
    Filled(u32),
    /// One at least, and no more than it was asked for.
    Packets(Box<[Packet]>),
    /// To `Into`: one at least, in the order of the buffers. It may come from another process: the device looks at whether all of them together have no more buffers than there were, and each no more bytes than its own hold.
    Went(Box<[Arrived]>),
    Link(bool),
    /// How far each queue that was lent got, in the order in which they were given, as `Shared::next` says it. It comes from another process: its device looks at how many there are, and at each one.
    Places(Box<[u32]>),
    /// With `bytes` in `None` the drive is empty. `change` is another number each time that somebody changes it, never 0.
    Medium { change: u64, bytes: Option<u64>, read_only: bool },
    /// To `Tpm::Begin`: whether the start of the machine was measured by the hardware.
    Began { measured: bool },
    /// To `Tpm::Order`. It comes from another program: whoever gets it looks at its length too.
    Secret(Secret),
    /// Also to `Request::Medium`: a person wants the tray open, and the guest has it locked. It is for the guest to decide, unless with `force`. The device asks again with what it had seen.
    OpenPlease { force: bool },
}

/// What is asked of a TPM. It does one thing after another, in the order in which they were asked.
#[derive(Clone, PartialEq, Debug)]
pub enum Tpm {
    /// It starts again, as the machine does, with orders and answers of so many bytes at most: `Began`, or `Failed` if it is not there.
    Begin { most: u32 },
    /// An order from one of its places (0 to 4), as long as it says of itself: `Secret` with no more than `most`, or `Failed`. In `resume` it is `unsure`: it may not be done twice.
    Order { place: u8, most: u32, bytes: Secret },
    /// It forgets that the start of the machine was measured by the hardware: `Done` or `Failed`.
    NotMeasured { place: u8 },
}

/// Pieces of the memory of the guest, by address and length. The guest chose them, so they may be of no memory, or be twice the same. A copy costs nothing: it is the same list.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pieces(Arc<[(u64, u32)]>);

impl Pieces {
    /// All of them together. They fit: a list has less than 2^32.
    pub fn len_all(&self) -> u64 {
        self.0.iter().map(|p| u64::from(p.1)).sum()
    }
}
impl Default for Pieces {
    fn default() -> Self {
        Pieces(Vec::new().into())
    }
}
impl From<Vec<(u64, u32)>> for Pieces {
    fn from(list: Vec<(u64, u32)>) -> Self {
        Pieces(list.into())
    }
}
impl From<&[(u64, u32)]> for Pieces {
    fn from(list: &[(u64, u32)]) -> Self {
        Pieces(list.into())
    }
}
impl std::ops::Deref for Pieces {
    type Target = [(u64, u32)];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
/// Its device says in `check` how many it may have.
impl Value for Pieces {
    fn kind(out: &mut String) {
        out.push_str("pieces");
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.0.len() as u32).put(out);
        for p in self.0.iter() {
            p.put(out);
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        Ok(Vec::<(u64, u32)>::get(from)?.into())
    }
}

/// Something that a person did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum Input {
    /// A key, with the number that USB gives it: the page (7 for a keyboard, 12 for those of sound and the like) times 65536, and its place in it. One that goes on being down is said once.
    Key { usage: u32, down: bool },
    /// So much to the right and so much down.
    Move { right: i32, down: i32 },
    /// A place of the screen: 0 is the left or the top edge, and `Input::EDGE` the other one.
    At { x: u16, y: u16 },
    /// 0 is the left one, 1 the right one, 2 the one in the middle, 3 goes back and 4 forward.
    Button { button: u8, down: bool },
    /// Notches, away from the person and to the right.
    Wheel { away: i32, right: i32 },
}

impl Input {
    pub const EDGE: u16 = 0x7fff;
}

/// What a device takes of what a person does. Buttons and wheel come with either of the last two.
pub mod inputs {
    pub const KEYS: u8 = 1;
    pub const MOVES: u8 = 2;
    pub const PLACES: u8 = 4;
}

/// The lights of a keyboard.
pub mod lights {
    pub const NUMBERS: u8 = 1;
    pub const CAPITALS: u8 = 2;
    pub const SCROLL: u8 = 4;
    pub const COMPOSE: u8 = 8;
    pub const KANA: u8 = 16;
}

/// The signals that come from a modem.
pub mod signals {
    pub const CLEAR_TO_SEND: u8 = 1;
    pub const DATA_SET_READY: u8 = 2;
    pub const RING: u8 = 4;
    pub const CARRIER: u8 = 8;
}

/// What a device says and nobody answers. Saying it twice is the same as once.
#[derive(Clone, PartialEq, Debug)]
#[non_exhaustive]
pub enum Tell {
    /// How a cable is used, for a real one at the other end.
    Cable { bits_per_second: u32, bits: u8, parity: Parity, stops: u8 },
    Break(bool),
    /// Which lights of a keyboard are on (`lights`).
    Lights(u8),
    Modem { terminal_ready: bool, request_to_send: bool },
    /// So many seconds has the guest put its clock ahead of `cx.date`.
    Date { ahead: i64 },
    /// The loudspeaker of a PC sounds, 1193182 times in a second divided by this number, or is quiet. Only when it changes. The number is that of the guest, as it wrote it: 0 is 65536.
    Tone(Option<u16>),
    /// The guest wrote this in an item of those that its firmware reads (`fw_cfg`): where it keeps something that is asked for from outside.
    Item { key: u16, bytes: Box<[u8]> },
    /// The tray of a drive, and whether the guest lets a person open it.
    Tray { open: bool, locked: bool },
    /// Of one of the drives of a device that has several. One is not put in another.
    Of { drive: u8, what: Box<Tell> },
    /// A sentence for whoever looks after the machine: what the guest does wrong, say.
    Said(Cow<'static, str>),
    /// Nobody waits any more for what that request gives: it may be ended sooner. Its answer still comes, once, whatever it is. Whoever cannot do it, or does not know it, leaves it.
    Hurry(Ask),
    /// A program of the guest has opened that serial port of a device that has several, or has closed it.
    Port { number: u32, open: bool },
    /// The guest rang for this queue, that is lent (`Request::Lend`), and the bell came to the device: whoever has the queue has to know. One more than there were does no harm.
    Rang(u16),
    /// So many bytes of its memory has the guest left to the node.
    Left(u64),
    /// What the guest says of its memory: the number of each figure in the standard of VirtIO (5.5.6.3), and its value.
    Figures(Box<[(u16, u64)]>),
    /// The machine, if it sleeps, wakes up.
    WakeUp,
    /// Nobody has looked after it in time: a watchdog has ended.
    Watchdog,
    /// The system of the guest has crashed. With `loaded`, it has another one ready that looks after it, and the machine goes on.
    Crashed { loaded: bool },
    PowerOff,
    /// The system of the guest has turned itself off, and says it by itself: the machine is over, as with `PowerOff`.
    Down,
    /// The machine is over, and the program ends with this number. Small test programs say with it how they ended; only a device that a person asked for by its name says it.
    End(u8),
    /// The whole machine starts again.
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Parity {
    None,
    Odd,
    Even,
}

/// What happens when the call returns, in its order.
#[derive(Debug)]
pub(crate) enum Effect {
    Line(u16, bool),
    Send(u16, u64, u64),
    /// Where the area was, and where it goes.
    Place { area: u16, from: Option<(Space, u64)>, to: Option<(Space, u64)> },
    Window { n: u16, from: Option<Window>, to: Option<Window> },
    /// From where, and how many bytes.
    Close { n: u16, from: Option<(u64, u64)>, to: Option<(u64, u64)> },
    Rank { area: u16, from: i32, to: i32 },
    Ask(Ask, Request),
    Unsure(Ask),
    Forget(Ask),
    Tell(Tell),
    Signal(u64, u32),
}

/// What a device holds of the outside: its lines, its timers, where it is.
#[derive(Default)]
pub(crate) struct Out {
    pub levels: Vec<bool>,
    pub timers: Vec<Option<Ns>>,
    pub timers_changed: bool,
    pub places: Vec<Option<(Space, u64)>>,
    pub ranks: Vec<i32>,
    pub windows: Vec<Option<Window>>,
    pub closed: Vec<Option<(u64, u64)>>,
    pub effects: Vec<Effect>,
    pub pass: Option<(Space, u64)>,
    /// How many more times it may ask something of `Cx` before a panic.
    #[cfg(feature = "trials")]
    pub trip: Option<u32>,
}

impl Out {
    /// The call that ended in a panic did not happen.
    pub fn undo(&mut self) {
        while let Some(e) = self.effects.pop() {
            match e {
                Effect::Line(line, high) => self.levels[usize::from(line)] = !high,
                Effect::Place { area, from, .. } => self.places[usize::from(area)] = from,
                Effect::Window { n, from, .. } => self.windows[usize::from(n)] = from,
                Effect::Close { n, from, .. } => self.closed[usize::from(n)] = from,
                Effect::Rank { area, from, .. } => self.ranks[usize::from(area)] = from,
                _ => {}
            }
        }
        self.pass = None;
        self.timers.clear();
        self.timers_changed = true;
    }
    /// What was said once by a line is not said again by `resume`.
    pub fn not_again(&mut self) {
        self.effects.retain(|e| !matches!(e, Effect::Send(..)));
    }
    pub fn first_timer(&self) -> Option<(Ns, u16)> {
        self.timers.iter().enumerate().filter_map(|(n, at)| at.map(|at| (at, n as u16))).min()
    }
}

pub(crate) fn cell<T: Clone + Default>(list: &mut Vec<T>, n: u16) -> &mut T {
    let n = usize::from(n);
    if list.len() <= n {
        list.resize(n + 1, T::default());
    }
    &mut list[n]
}

/// All that a device can do outside of itself. What it asks for is done when the call returns.
pub struct Cx<'a> {
    pub(crate) clock: &'a Clock,
    pub(crate) memory: &'a Memory,
    pub(crate) out: &'a mut Out,
    pub(crate) now: Option<Ns>,
    pub(crate) own: Option<Space>,
}

impl Cx<'_> {
    /// For the laws: a panic at any point where a device looks outside.
    #[inline(always)]
    fn point(&mut self) {
        #[cfg(feature = "trials")]
        if let Some(left) = &mut self.out.trip {
            match left.checked_sub(1) {
                Some(less) => *left = less,
                None => {
                    self.out.trip = None;
                    std::panic::resume_unwind(Box::new("on purpose"));
                }
            }
        }
    }

    /// The time of the machine. It is the same during the whole call.
    #[inline]
    pub fn now(&mut self) -> Ns {
        self.point();
        *self.now.get_or_insert_with(|| self.clock.now())
    }
    /// The date, since 1970: that of the node, or one that goes with the clock. Only for what has a date.
    pub fn date(&mut self) -> Ns {
        self.point();
        self.clock.date()
    }
    /// Sets one of its timers, or stops it. There is one for each number, from 0. It takes no time to set one again, and one that nobody set wakes nobody.
    #[inline]
    pub fn wake(&mut self, timer: u16, at: Option<Ns>) {
        self.point();
        let t = cell(&mut self.out.timers, timer);
        if *t != at {
            *t = at;
            self.out.timers_changed = true;
        }
    }
    /// The level of a line that leaves it. All begin low, and only a change is seen: it can be said each time.
    #[inline]
    pub fn set(&mut self, line: u16, high: bool) {
        self.point();
        let l = cell(&mut self.out.levels, line);
        if *l != high {
            *l = high;
            self.out.effects.push(Effect::Line(line, high));
        }
    }
    /// Tells something to whoever is at the other end of a line, apart from its level: `at` and `data` come to its `message`, after all that this device did before with its lines and before all that
    /// it does later. Nobody is waited for; if there is an answer, it comes by another line. What is said in `resume` is left out: it was already said.
    pub fn send(&mut self, line: u16, at: u64, data: u64) {
        self.point();
        self.out.effects.push(Effect::Send(line, at, data));
    }
    /// Where an area of its own is from now on, for devices that the guest moves. It can be said each time.
    pub fn place(&mut self, area: u16, to: Option<(Space, u64)>) {
        self.point();
        let from = std::mem::replace(cell(&mut self.out.places, area), to);
        if from != to {
            self.out.effects.push(Effect::Place { area, from, to });
        }
    }
    /// Which of several areas and windows in the same place is seen: the one with the highest number. An area begins with 0. Two that can meet need different ones.
    pub fn rank(&mut self, area: u16, rank: i32) {
        self.point();
        let from = std::mem::replace(cell(&mut self.out.ranks, area), rank);
        if from != rank {
            self.out.effects.push(Effect::Rank { area, from, to: rank });
        }
    }
    /// A window of its own, by its number, from 0: a bridge, or a part of the memory that is seen or not. It can be said each time. Whatever one call moves is seen at once, all of it.
    pub fn window(&mut self, n: u16, to: Option<Window>) {
        self.point();
        let from = std::mem::replace(cell(&mut self.out.windows, n), to);
        if from != to {
            self.out.effects.push(Effect::Window { n, from, to });
        }
    }
    /// Closes a piece of the memory of the guest, from an address and so many bytes, to all that works by itself: every device, and whoever has their outsides, gets `Beyond` there. What the processors see is not changed: that is
    /// said with windows. It is for the memory that a chipset locks. By its number, from 0, as the windows, and it can be said each time. What was already lent is not taken back.
    pub fn close(&mut self, n: u16, to: Option<(u64, u64)>) {
        self.point();
        let from = std::mem::replace(cell(&mut self.out.closed, n), to);
        if from != to {
            self.out.effects.push(Effect::Close { n, from, to });
        }
    }
    /// The memory of the guest, as it is seen in `Space::MEMORY`, without what is closed. What is written here is not undone if the call panics.
    #[inline]
    pub fn memory(&mut self) -> &Memory {
        self.point();
        self.memory
    }
    /// The space of the memory that it brings with it (`Device::memory`), from 0 on, to show it with windows. None if it brings none.
    #[inline]
    pub fn own(&self) -> Option<Space> {
        self.own
    }
    /// An interrupt that is a message: `data` written at `at` (MSI).
    pub fn signal(&mut self, at: u64, data: u32) {
        self.point();
        self.out.effects.push(Effect::Signal(at, data));
    }
    /// Asks something outside. It never waits: the answer comes to `answered` with that number, that has to be in the state until then.
    pub fn ask(&mut self, ask: Ask, what: Request) {
        self.point();
        self.out.effects.push(Effect::Ask(ask, what));
    }
    /// Only in `resume`: that request may have been done or not, and must not be done twice. If nobody can know, its answer is `Unknown`.
    pub fn unsure(&mut self, ask: Ask) {
        self.point();
        self.out.effects.push(Effect::Unsure(ask));
    }
    /// The answer of that request is not wanted. It may have been done or not.
    pub fn forget(&mut self, ask: Ask) {
        self.point();
        self.out.effects.push(Effect::Forget(ask));
    }
    pub fn tell(&mut self, what: Tell) {
        self.point();
        self.out.effects.push(Effect::Tell(what));
    }
    /// Only in `read` and `write`: this access is for whoever is there, as with a pair of ports for an address and its data. What `read` returns does not count.
    pub fn pass(&mut self, space: Space, at: u64) {
        self.point();
        self.out.pass = Some((space, at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_waits_for_what_it_asks_a_server() {
        let (from, to): (Pieces, Pieces) = (vec![(0x1000, 11)].into(), vec![(0x1000, 11)].into());
        let what = Request::Serve { from, to };
        assert!(what.is_work() && Request::Of { drive: 1, what: Box::new(what) }.is_work());
        assert!(!Request::Receive { to: Pieces::default() }.is_work());
        assert!(!Request::Into { pieces: vec![(0x1000, 100)].into(), counts: [1].into(), head: 12, takes: Takes::default() }.is_work());
    }
    #[test]
    fn a_guest_waits_for_its_queues_only_when_it_wants_them_back() {
        let one = Shared { number: 0, size: 8, table: 0x1000, driver: 0x2000, device: 0x3000, next: 0x8000_8000 };
        assert!(!Request::Lend { features: 1, queues: [one].into() }.is_work());
        assert!(Request::Lend { features: 1, queues: [].into() }.is_work());
    }

    #[test]
    fn options() {
        let o = Options([("a", "0x10"), ("b", "12"), ("c", "+3"), ("d", "0x+3"), ("e", "on"), ("a", "0x11")].map(|(n, v)| (n.into(), v.into())).into());
        assert_eq!((o.number("a"), o.number("b"), o.number("z")), (Ok(Some(0x11)), Ok(Some(12)), Ok(None)));
        assert!(o.number("c").is_err() && o.number("d").is_err() && o.number("e").is_err() && o.yes("b").is_err());
        assert_eq!((o.yes("e"), o.fitting::<u8>("b")), (Ok(Some(true)), Ok(Some(12))));
        assert!(Options(vec![("a".into(), "256".into())]).fitting::<u8>("a").is_err());
    }
}
