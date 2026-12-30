// From: hw/pci/pci.c
// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2004 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What a device of the PCI bus is, and what makes a device of the engine of it.
use crate::about::About;
use crate::layout::{CONFIG, Layout};
use crate::regs::{self, command, status};
use crate::rom::{self, Rom};
use oxhive_engine_base::state::{Bytes, Reading, Writing};
use oxhive_engine_base::{Answer, Ask, Beyond, Buffer, Device, Memory, Ns, Opt, Options, Place, Refused, Request, Reset, Shape, Size, Space, State, Tell, Value, Window, state};

/// A device of the PCI bus. It is written as one of the engine ([`Device`]), and its configuration, its BARs, its pin and its messages are seen to by [`Pci`].
///
/// Its areas are numbered from 0: those in its BARs as they come in [`About::bars`], and then [`About::areas`].
pub trait Function: Send + Sized + 'static {
    const NAME: &'static str;
    type Setup: Clone + Send + 'static;
    /// Only what is its own: the configuration and the messages are not in it.
    type State: State;

    /// As in [`Device::OUTLIVES_RESET`].
    const OUTLIVES_RESET: bool = false;
    /// The file of its program for the firmware, if nobody says another one with `romfile`: with its folder, or only its name for one of those of the system.
    const ROM: Option<&'static str> = None;
    /// Besides `addr`, `bus`, `multifunction`, `romfile`, `romsize` and `rombar`, that all have.
    const OPTIONS: &'static [Opt] = &[];
    fn setup(options: &Options) -> Result<Self::Setup, Refused>;
    fn new(setup: Self::Setup) -> Result<Self, Refused>;
    /// It is asked once, and has to say the same each time that it is made with the same.
    fn about(&self, seat: &Seat) -> About;
    /// As in [`Device::memory`] and [`Device::apart`]: memory that it brings, to show it in a BAR with `cx.window` and `cx.own`.
    fn memory(&self) -> Option<Memory> {
        None
    }
    fn apart(setup: &Self::Setup) -> Self::Setup {
        setup.clone()
    }
    /// As in [`Device::elsewhere`].
    fn elsewhere(_setup: &Self::Setup) -> Vec<Memory> {
        Vec::new()
    }
    fn state(&mut self) -> &mut Self::State;
    /// As in [`Device::keep`] and [`Device::put`]. Only for one whose state is in several pieces.
    fn keep(&mut self, kept: &mut Self::State) {
        self.state().keep(kept);
    }
    fn put(&mut self, state: Self::State) {
        *self.state() = state;
    }

    fn check(&self, _state: &Self::State) -> Result<(), Refused> {
        Ok(())
    }
    /// As in [`Device::resume`]. The configuration, the BARs and the messages are already right; what holds the pin is `cx.pin`.
    fn resume(&mut self, cx: &mut Cx<'_, '_>);
    /// The configuration has already begun again, as [`About`] says.
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>);

    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx<'_, '_>) -> u64 {
        0
    }
    fn write(&mut self, _place: Place, _size: Size, _value: u64, _cx: &mut Cx<'_, '_>) {}
    fn line(&mut self, _line: u16, _high: bool, _cx: &mut Cx<'_, '_>) {}
    fn message(&mut self, _line: u16, _at: u64, _data: u64, _cx: &mut Cx<'_, '_>) {}
    fn due(&mut self, _timer: u16, _cx: &mut Cx<'_, '_>) {}
    fn answered(&mut self, _ask: Ask, _answer: &Answer, _cx: &mut Cx<'_, '_>) {}

    /// Which bits of a byte of the configuration can be written now, for registers that close others. `mask` is what it says by itself.
    fn mask(&self, _at: usize, mask: u8, _config: &[u8]) -> u8 {
        mask
    }
    /// The guest has written these bytes of the configuration.
    fn configured(&mut self, _at: usize, _len: usize, _cx: &mut Cx<'_, '_>) {}
    /// The same, with those bytes as they were and as the guest wrote them, also the bits that cannot be written. After `configured`.
    fn written(&mut self, _at: usize, _old: &[u8], _new: &[u8], _cx: &mut Cx<'_, '_>) {}
    /// Its BARs may be somewhere else than before, or nowhere: after `configured`, after `reset` and after `resume`. Only for one that shows in them something that is not an area, with `cx.window`: `cx.bar` says where.
    fn placed(&mut self, _cx: &mut Cx<'_, '_>) {}
    /// Another one signals for it: the kernel, a card of the node, a program at its side. Then `routed` is called.
    const ROUTES: bool = false;
    /// From now on this message goes there, with that; with `None` it goes nowhere, and what comes from outside meanwhile is to be said with `cx.message`, so that it waits. Each one is told when it
    /// changes, and all those that go somewhere after `resume`, with the function made again.
    fn routed(&mut self, _n: u32, _to: Option<(u64, u32)>, _cx: &mut Cx<'_, '_>) {}
    /// Those of a virtual function ([`About::virtuals`]) that is on, with its areas counted from 0 as the BARs of its own [`About`] say.
    fn virtual_read(&mut self, _n: u16, _place: Place, _size: Size, _cx: &mut Cx<'_, '_>) -> u64 {
        0
    }
    fn virtual_write(&mut self, _n: u16, _place: Place, _size: Size, _value: u64, _cx: &mut Cx<'_, '_>) {}
    /// The guest has written these bytes of the configuration of a virtual function.
    fn virtual_configured(&mut self, _n: u16, _at: usize, _len: usize, _cx: &mut Cx<'_, '_>) {}
    /// The guest reset this one alone. Its configuration and its messages have already begun again.
    fn virtual_reset(&mut self, _n: u16, _cx: &mut Cx<'_, '_>) {}
    /// The guest turned them on or off: now there are so many, all just begun. A reset of the function turns them off too, and then only `reset` is called.
    fn virtuals(&mut self, _on: u16, _cx: &mut Cx<'_, '_>) {}
    /// The guest is going to read these bytes of the configuration.
    fn looked_at(&mut self, _at: usize, _len: usize, _cx: &mut Cx<'_, '_>) {}
    /// What the guest reads there instead of what is in the configuration, which stays as it is: for a register that has something else behind. It is asked once for each read, after `looked_at`; what does not fit in `len` bytes is left out.
    fn answers(&mut self, _at: usize, _len: usize) -> Option<u64> {
        None
    }
}

/// A PCI bus of a machine, by its number, which is of the engine and not the one that the guest gives it. Its board says which there are; 0 is the first one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bus(u16);

impl Bus {
    pub const ROOT: Bus = Bus(0);
    /// The first spaces are of the machine.
    const FIRST: u16 = 16;
    const MOST: u16 = 4096;

    pub fn new(number: u16) -> Result<Bus, Refused> {
        if number < Bus::MOST { Ok(Bus(number)) } else { Err(Refused::new(format!("bus={number}: there are no more than {}", Bus::MOST))) }
    }
    pub fn number(self) -> u16 {
        self.0
    }
    /// The configuration of what is in it. Each function has 4096 bytes: device in the bits from 15 on, function from 12 on. Behind its bridges, the number of the bus from 20 on.
    pub fn config(self) -> Space {
        Space(Bus::FIRST + 3 * self.0)
    }
    /// Its addresses are those of the memory of the machine, but each board says which part of it is seen there.
    pub fn memory(self) -> Space {
        Space(Bus::FIRST + 3 * self.0 + 1)
    }
    pub fn ports(self) -> Space {
        if self == Bus::ROOT { Space::PORTS } else { Space(Bus::FIRST + 3 * self.0 + 2) }
    }
}

/// What the machines of before have otherwise in every function of PCI Express: a guest that was made with one has to go on seeing it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Older {
    pub no_tag: bool,
    pub no_mask: bool,
    pub latency: bool,
}
impl Older {
    pub const NOTHING: Older = Older { no_tag: false, no_mask: false, latency: false };
}

/// Where a function is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seat {
    pub bus: Bus,
    /// The device in the bits from 3 on, and the function below.
    pub devfn: u8,
    /// Its header says that there are more functions besides it.
    pub multifunction: bool,
    pub older: Older,
    pub link: Link,
    pub rom: Rom,
    /// In this machine address 0 is as good as any other: a BAR that has it is seen there.
    pub zero: bool,
}

/// What kind of bus it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Link {
    /// Without PCI Express.
    #[default]
    Pci,
    /// The first bus of a machine with PCI Express: a device in it is of the bridge itself.
    Root,
    /// Behind a port of PCI Express.
    Port,
    /// Inside a switch of PCI Express: it has the ports to which it goes.
    Switch,
}

impl Seat {
    pub const fn new(bus: Bus, device: u8, function: u8) -> Seat {
        Seat { bus, devfn: device << 3 | function & 7, multifunction: false, older: Older::NOTHING, link: Link::Pci, zero: false, rom: Rom { bytes: None, size: 0, hidden: false } }
    }
    pub fn device(&self) -> u8 {
        self.devfn >> 3
    }
    pub fn function(&self) -> u8 {
        self.devfn & 7
    }

    /// What `addr`, `bus` and `multifunction` say.
    pub fn of(options: &Options) -> Result<Seat, Refused> {
        let bus = Bus::new(options.fitting("bus")?.unwrap_or(0))?;
        let link = match options.text("link") {
            None | Some("pci") => Link::Pci,
            Some("root") => Link::Root,
            Some("port") => Link::Port,
            Some("switch") => Link::Switch,
            Some(other) => return Err(Refused::new(format!("link={other}: it is pci, root, port or switch"))),
        };
        let mut seat = Seat { bus, devfn: 0, multifunction: options.yes("multifunction")?.unwrap_or(false), older: Older::NOTHING, link, zero: options.yes("zero")?.unwrap_or(false), rom: Rom::default() };
        seat.older.no_tag = !options.yes("x-pcie-ext-tag")?.unwrap_or(true);
        seat.older.no_mask = !options.yes("x-pcie-err-unc-mask")?.unwrap_or(true);
        seat.older.latency = options.yes("x-pci-express-writeable-slt-bug")?.unwrap_or(false);
        if let Some(addr) = options.text("addr") {
            let bad = || Refused::new(format!("addr={addr}: it is a device up to 1f and perhaps a function up to 7, as 1f.2"));
            let (device, function) = addr.split_once('.').unwrap_or((addr, "0"));
            let hex = |t: &str, most: u8| {
                let t = t.strip_prefix("0x").unwrap_or(t);
                let good = !t.is_empty() && t.bytes().all(|b| b.is_ascii_hexdigit());
                u8::from_str_radix(t, 16).ok().filter(|n| good && *n <= most).ok_or_else(bad)
            };
            seat.devfn = hex(device, 0x1f)? << 3 | hex(function, 7)?;
        }
        Ok(seat)
    }
}

const COMMON: &[Opt] = &[
    Opt { name: "addr", kind: "text", about: "its place in the bus: device.function, in sixteen" },
    Opt { name: "bus", kind: "number", about: "the bus, by the number that its board gave it" },
    Opt { name: "link", kind: "text", about: "the kind of its bus, that its board says: pci, or with PCI Express root or port" },
    Opt { name: "multifunction", kind: "yes", about: "there are more functions in the same device" },
    Opt { name: "x-pcie-ext-tag", kind: "yes", about: "it says that it can have more requests under way (on; off up to the machines 9.1)" },
    Opt { name: "x-pcie-err-unc-mask", kind: "yes", about: "the mask of its errors is there (on; off up to 7.2)" },
    Opt { name: "x-pci-express-writeable-slt-bug", kind: "yes", about: "the latency behind a bridge of PCI Express can be written (off; on up to 8.1)" },
    Opt { name: "zero", kind: "yes", about: "address 0 is good for a BAR, that its board says" },
];
const ALL_HAVE: usize = COMMON.len() + rom::OPTIONS.len();

/// Those that all have, and then its own. What does not fit is left out, and nobody uses that list; the rest is empty.
const fn with_common<const N: usize>(own: &[Opt]) -> [Opt; N] {
    let mut all = [Opt { name: "", kind: "", about: "" }; N];
    let mut n = 0;
    while n < N && n < ALL_HAVE + own.len() {
        all[n] = if n < COMMON.len() {
            COMMON[n]
        } else if n < ALL_HAVE {
            rom::OPTIONS[n - COMMON.len()]
        } else {
            own[n - ALL_HAVE]
        };
        n += 1;
    }
    all
}

state! {
    /// What a guest can notice of any PCI function.
    pub struct PciState: "pci", version 1 {
        config: Buffer,
        /// The table of its messages, and which of them wait.
        pub(crate) table: Buffer,
        pub(crate) pending: Buffer,
        /// The function holds its pin, whether it is seen or not.
        pin: bool,
        /// The levels of the lines of its slot: without power, and resetting.
        pub(crate) off: bool,
        resetting: bool,
    }
}

/// That of a function and those of its virtual ones. If it can have none it is written as only the first.
#[derive(Clone, PartialEq, Debug)]
struct Pcis {
    own: PciState,
    virtuals: Vec<PciState>,
}

impl Value for Pcis {
    fn kind(out: &mut String) {
        PciState::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.own.put(out);
        if !self.virtuals.is_empty() {
            self.virtuals.put(out);
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let own = PciState::get(from)?;
        // Whether there have to be some, and how many, is seen in `check`.
        Ok(Pcis { own, virtuals: Vec::get(from).unwrap_or_default() })
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        self.own.keep(&mut kept.own);
        if self.virtuals.len() != kept.virtuals.len() {
            kept.virtuals.clone_from(&self.virtuals);
        }
        for (now, kept) in self.virtuals.iter_mut().zip(&mut kept.virtuals) {
            now.keep(kept);
        }
    }
}
impl Pcis {
    fn new(layout: &Layout) -> Pcis {
        Pcis { own: PciState::new(layout), virtuals: layout.virtuals.iter().map(PciState::new).collect() }
    }
}

/// The state of a function with that of its place in the bus.
#[derive(Clone, PartialEq, Debug)]
pub struct Whole<S> {
    pci: Pcis,
    device: S,
}

impl<S> Whole<S> {
    /// That of the function, for whoever looks at it from outside.
    pub fn device(&self) -> &S {
        &self.device
    }
}

impl<S: State> Value for Whole<S> {
    fn kind(out: &mut String) {
        S::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        let mut to = Writing::new(out, S::NAME, S::VERSION);
        to.field("pci", &self.pci);
        to.field("device", &self.device);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let mut from = Reading::new(from, S::NAME, S::VERSION)?;
        let whole = Whole { pci: from.field("pci", None)?, device: from.field("device", None)? };
        from.end()?;
        Ok(whole)
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        self.pci.keep(&mut kept.pci);
        self.device.keep(&mut kept.device);
    }
}
impl<S: State> State for Whole<S> {
    const NAME: &'static str = S::NAME;
    const VERSION: u32 = S::VERSION;
}

/// How a function tells the guest that there is something.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Messages {
    /// With its pin: `cx.pin`.
    Pin,
    /// With one of so many messages: `cx.message`.
    Msi(u32),
    Msix(u32),
}

/// What a function can do outside of itself: what [`oxhive_engine_base::Cx`] gives, and its place in the bus.
pub struct Cx<'a, 'b> {
    pub(crate) base: &'a mut oxhive_engine_base::Cx<'b>,
    pub(crate) s: &'a mut PciState,
    pub(crate) layout: &'a Layout,
    pub(crate) virtuals: &'a mut [PciState],
}

impl Cx<'_, '_> {
    #[inline]
    pub fn now(&mut self) -> Ns {
        self.base.now()
    }
    pub fn date(&mut self) -> Ns {
        self.base.date()
    }
    #[inline]
    pub fn wake(&mut self, timer: u16, at: Option<Ns>) {
        self.base.wake(timer, at);
    }
    /// A line of its own. For its interrupt, `pin`.
    #[inline]
    pub fn set(&mut self, line: u16, high: bool) {
        self.base.set(line, high);
    }
    pub fn send(&mut self, line: u16, at: u64, data: u64) {
        self.base.send(line, at, data);
    }
    pub fn window(&mut self, n: u16, to: Option<Window>) {
        self.base.window(n, to);
    }
    /// The space of the memory that it brings.
    pub fn own(&self) -> Option<Space> {
        self.base.own()
    }
    /// Closes a piece of the memory to the devices, for a chipset that locks it.
    pub fn close(&mut self, n: u16, to: Option<(u64, u64)>) {
        self.base.close(n, to);
    }
    pub fn ask(&mut self, ask: Ask, what: Request) {
        self.base.ask(ask, what);
    }
    pub fn unsure(&mut self, ask: Ask) {
        self.base.unsure(ask);
    }
    pub fn forget(&mut self, ask: Ask) {
        self.base.forget(ask);
    }
    pub fn tell(&mut self, what: Tell) {
        self.base.tell(what);
    }
    pub fn pass(&mut self, space: Space, at: u64) {
        self.base.pass(space, at);
    }

    /// The memory of the guest, if the guest lets it be master of the bus. If not, it is all `Beyond`.
    #[inline]
    pub fn memory(&mut self) -> Result<&Memory, Beyond> {
        if self.command() & command::MASTER == 0 {
            return Err(Beyond);
        }
        Ok(self.base.memory())
    }
    /// Holds its pin, or lets go of it. It can be said each time. While there are messages, or the guest closed the pin, nobody sees it. When the guest turns the messages off it is seen again if it
    /// is still held; in QEMU only when the device says it once more.
    #[inline]
    pub fn pin(&mut self, high: bool) {
        self.s.pin = high;
        self.lines();
    }
    /// Where one of its own areas is ([`About::areas`]), counted from the first of them. Those in BARs are where the guest says.
    pub fn place(&mut self, area: u16, to: Option<(Space, u64)>) {
        self.base.place(self.layout.free + area, to);
    }
    /// As `place`, for which of those that are in the same place is seen. BARs have 1.
    pub fn rank(&mut self, area: u16, rank: i32) {
        self.base.rank(self.layout.free + area, rank);
    }

    /// Where one of its BARs is now for the guest: `None` if it was put nowhere, or is closed, or the function has no power.
    pub fn bar(&self, number: u8) -> Option<(Space, u64)> {
        let at = regs::BARS + 4 * usize::from(number);
        let bar = self.layout.bars.iter().find(|w| w.at == at && !w.is_rom()).filter(|_| self.awake())?;
        bar.place(self.config(), &self.layout.seat)
    }
    /// One that sleeps, or without power, answers only in its configuration.
    fn awake(&self) -> bool {
        !self.s.off && self.layout.power.is_none_or(|at| self.config().get(at + 4).is_some_and(|c| c & 3 == 0))
    }
    /// Whether what is written there changes where its BARs are.
    fn moves(&self, at: usize, to: usize) -> bool {
        let touches = |from: usize, len: usize| at < from + len && to > from;
        touches(regs::COMMAND, 2) || self.layout.bars.iter().any(|w| w.is_at(at, to)) || self.layout.power.is_some_and(|p| touches(p + 4, 1))
    }

    pub fn seat(&self) -> &Seat {
        &self.layout.seat
    }
    /// Its configuration, as the guest reads it.
    #[inline]
    pub fn config(&self) -> &[u8] {
        self.s.config.as_slice()
    }
    /// Changes bytes of its configuration, whatever the guest may write. Those of the header, the BARs and the messages are not for this. Out of it nothing happens.
    pub fn set_config(&mut self, at: usize, bytes: &[u8]) {
        if let Some(to) = self.s.config.piece(at, bytes.len()) {
            to.copy_from_slice(bytes);
        }
    }
    fn command(&self) -> u16 {
        regs::word(self.config(), regs::COMMAND)
    }
    pub(crate) fn may_send(&self) -> bool {
        self.command() & command::MASTER != 0 && !self.s.off
    }

    /// The pin as the guest is to see it.
    pub(crate) fn lines(&mut self) {
        if !self.layout.wired {
            return;
        }
        let high = self.s.pin && self.messages() == Messages::Pin;
        let now = regs::word(self.config(), regs::STATUS);
        let then = if high { now | status::PIN } else { now & !status::PIN };
        if now != then {
            self.set_config(regs::STATUS, &then.to_le_bytes());
        }
        let seen = high && self.command() & command::NO_PIN == 0 && !self.s.off;
        self.base.set(self.layout.pin, seen);
    }
    /// Its configuration and its BARs, where the guest has them.
    pub(crate) fn places(&mut self) {
        // A virtual one is placed by the function that has it.
        if self.layout.first != 0 {
            return;
        }
        let seat = &self.layout.seat;
        self.base.place(CONFIG, (!self.s.off).then(|| (seat.bus.config(), u64::from(seat.devfn) << 12)));
        let awake = self.awake();
        for w in &self.layout.bars {
            let at = w.place(self.s.config.as_slice(), seat).filter(|_| awake);
            for (rank, (area, from)) in (crate::host::CHIP..).zip(&w.parts) {
                self.base.rank(*area, rank);
                self.base.place(*area, at.map(|(space, at)| (space, at + from)));
            }
        }
        self.virtual_places(awake);
    }

    /// True if with it the guest resets the function.
    fn write_config(&mut self, at: usize, bytes: &[u8], mask: impl Fn(usize, u8, &[u8]) -> u8) -> bool {
        let layout = self.layout;
        let slept = layout.power.map(|p| self.config()[p + 4] & 3);
        // What closes others does it from the next write on, also if they come together.
        let mut can = [0; 8];
        for (n, can) in can.iter_mut().enumerate().take(bytes.len()) {
            *can = mask(at + n, layout.mask[at + n], self.config()) & !layout.clears[at + n];
        }
        for ((at, new), can) in (at..).zip(bytes).zip(can) {
            if let Some([b]) = self.s.config.piece(at, 1) {
                *b = (*b & !can | new & can) & !(new & layout.clears[at]);
            }
        }
        let to = at + bytes.len();
        let touches = |from: usize, len: usize| at < from + len && to > from;
        // From deep sleep it only goes to D0; those in between it has not.
        if let (Some(p), Some(slept)) = (layout.power, slept)
            && touches(p + 4, 1)
            && [1, 2].contains(&(self.config()[p + 4] & 3))
        {
            let was = self.config()[p + 4] & !3 | slept;
            self.set_config(p + 4, &[was]);
        }
        if self.moves(at, to) {
            self.places();
        }
        self.messages_written(&touches);
        self.lines();
        layout.resets.is_some_and(|r| self.config()[r + 1] & 0x80 != 0)
    }
}

/// A PCI function as a device of the engine.
pub struct Pci<F: Function> {
    f: F,
    layout: Layout,
    /// Only the part of the bus is up to date. That of the function is in it.
    s: Whole<F::State>,
    /// What `routed` was told last.
    routes: Vec<Option<(u64, u32)>>,
}

impl<F: Function> Pci<F> {
    /// In a list of the first of these sizes in which they fit: every machine corrects for itself the pages with addresses, and a long list that is almost empty is two of them for each kind.
    const IN_12: &'static [Opt; 12] = &with_common(F::OPTIONS);
    const IN_16: &'static [Opt; 16] = &with_common(F::OPTIONS);
    const IN_24: &'static [Opt; 24] = &with_common(F::OPTIONS);
    const IN_40: &'static [Opt; 40] = &with_common(F::OPTIONS);
    const IN_160: &'static [Opt; 160] = &with_common(F::OPTIONS);
    const ALL: &'static [Opt] = match ALL_HAVE + F::OPTIONS.len() {
        0..=12 => Self::IN_12,
        13..=16 => Self::IN_16,
        17..=24 => Self::IN_24,
        25..=40 => Self::IN_40,
        _ => Self::IN_160,
    };

    #[inline]
    fn with<R>(&mut self, cx: &mut oxhive_engine_base::Cx<'_>, call: impl FnOnce(&mut F, &mut Cx<'_, '_>) -> R) -> R {
        call(&mut self.f, &mut Cx { base: cx, s: &mut self.s.pci.own, layout: &self.layout, virtuals: &mut self.s.pci.virtuals })
    }
    /// Tells of the messages that go somewhere else than before, of these ones.
    fn routes(&mut self, which: std::ops::Range<usize>, cx: &mut oxhive_engine_base::Cx<'_>) {
        for n in which.start..which.end.min(self.routes.len()) {
            let to = self.with(cx, |_, cx| cx.message_to(n as u32));
            if to != self.routes[n] {
                self.routes[n] = to;
                self.with(cx, |f, cx| f.routed(n as u32, to, cx));
            }
        }
    }
    /// It begins again, with the lines of its slot like this: without power, and resetting.
    fn again(&mut self, why: Reset, (off, resetting): (bool, bool), cx: &mut oxhive_engine_base::Cx<'_>) {
        self.s.pci = Pcis::new(&self.layout);
        (self.s.pci.own.off, self.s.pci.own.resetting) = (off, resetting);
        self.with(cx, |f, cx| {
            f.reset(why, cx);
            cx.places();
            cx.lines();
            f.placed(cx);
        });
        self.routes(0..usize::MAX, cx);
    }
}

/// What is of a virtual function. One that is not on does nothing.
impl<F: Function> Pci<F> {
    fn virtual_read(&mut self, n: u16, place: Place, size: Size, cx: &mut oxhive_engine_base::Cx<'_>) -> u64 {
        self.with(cx, |f, cx| {
            let Some(v) = cx.one(n) else { return 0 };
            let bytes = match place.area {
                CONFIG => v.config(),
                a if a <= v.layout.own => return f.virtual_read(n, Place { area: a - 1, at: place.at }, size, cx),
                a if a == v.layout.own + 1 => v.s.table.as_slice(),
                _ => v.s.pending.as_slice(),
            };
            regs::number(bytes, place.at as usize, size.bytes())
        })
    }
    fn virtual_write(&mut self, n: u16, place: Place, size: Size, value: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        let (at, bytes) = (place.at as usize, value.to_le_bytes());
        let bytes = &bytes[..size.bytes()];
        self.with(cx, |f, cx| {
            let Some(mut v) = cx.one(n) else { return };
            match place.area {
                CONFIG => {
                    if v.write_config(at, bytes, |_, mask, _| mask) {
                        *v.s = PciState::new(v.layout);
                        f.virtual_reset(n, cx);
                    } else {
                        f.virtual_configured(n, at, bytes.len(), cx);
                    }
                }
                a if a <= v.layout.own => f.virtual_write(n, Place { area: a - 1, at: place.at }, size, value, cx),
                a if a == v.layout.own + 1 => v.table_written(at, bytes),
                // Those that wait are only read.
                _ => {}
            }
        });
    }
}

impl<F: Function> Device for Pci<F> {
    const NAME: &'static str = F::NAME;
    type Setup = (Seat, F::Setup);
    type State = Whole<F::State>;

    const OUTLIVES_RESET: bool = F::OUTLIVES_RESET;
    const OPTIONS: &'static [Opt] = Self::ALL.split_at(ALL_HAVE + F::OPTIONS.len()).0;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        Ok((Seat { rom: rom::of(options, F::ROM)?, ..Seat::of(options)? }, F::setup(options)?))
    }

    fn new((seat, setup): Self::Setup) -> Result<Self, Refused> {
        let mut f = F::new(setup)?;
        let layout = Layout::of(&f, seat)?;
        let pci = Pcis::new(&layout);
        let device = f.state().clone();
        let many = if F::ROUTES { layout.msix.map_or(0, |m| m.count.into()).max(layout.msi.map_or(0, |m| m.count)) } else { 0 };
        Ok(Pci { f, layout, s: Whole { pci, device }, routes: vec![None; many as usize] })
    }
    fn shape(&self) -> Shape {
        self.layout.shape.clone()
    }
    fn memory(&self) -> Option<Memory> {
        self.f.memory()
    }
    fn apart((seat, setup): &Self::Setup) -> Self::Setup {
        (*seat, F::apart(setup))
    }
    fn elsewhere((_, setup): &Self::Setup) -> Vec<Memory> {
        F::elsewhere(setup)
    }
    fn state(&mut self) -> &mut Self::State {
        &mut self.s
    }
    fn keep(&mut self, kept: &mut Self::State) {
        self.s.pci.keep(&mut kept.pci);
        self.f.keep(&mut kept.device);
    }
    fn put(&mut self, state: Self::State) {
        self.s.pci = state.pci;
        self.f.put(state.device);
    }

    fn check(&self, s: &Self::State) -> Result<(), Refused> {
        s.pci.own.check(&self.layout)?;
        if s.pci.virtuals.len() != self.layout.virtuals.len() {
            return Err(Refused::new("it has other virtual functions"));
        }
        for (s, layout) in s.pci.virtuals.iter().zip(&self.layout.virtuals) {
            s.check(layout)?;
        }
        self.f.check(&s.device)
    }

    fn resume(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |f, cx| {
            cx.places();
            cx.lines();
            f.resume(cx);
            f.placed(cx);
        });
        self.routes.fill(None);
        self.routes(0..usize::MAX, cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut oxhive_engine_base::Cx<'_>) {
        // The lines of its slot are told again after this.
        self.again(why, (false, false), cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut oxhive_engine_base::Cx<'_>) -> u64 {
        if let Some((n, area)) = self.layout.of_virtual(place.area) {
            return self.virtual_read(n, Place { area, at: place.at }, size, cx);
        }
        let own = self.layout.own;
        match place.area {
            CONFIG => {
                let at = place.at as usize;
                self.with(cx, |f, cx| {
                    f.looked_at(at, size.bytes(), cx);
                    f.answers(at, size.bytes()).map_or_else(|| regs::number(cx.config(), at, size.bytes()), |n| n & size.mask())
                })
            }
            n if n <= own => self.with(cx, |f, cx| f.read(Place { area: n - 1, at: place.at }, size, cx)),
            n => {
                let bytes = match &self.layout.rom {
                    Some((area, rom)) if *area == n => rom,
                    _ if n == own + 1 => self.s.pci.own.table.as_slice(),
                    _ => self.s.pci.own.pending.as_slice(),
                };
                regs::number(bytes, place.at as usize, size.bytes())
            }
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        if let Some((n, area)) = self.layout.of_virtual(place.area) {
            return self.virtual_write(n, Place { area, at: place.at }, size, value, cx);
        }
        let own = self.layout.own;
        let bytes = value.to_le_bytes();
        let bytes = &bytes[..size.bytes()];
        let at = place.at as usize;
        match place.area {
            CONFIG => {
                let old = regs::number(self.s.pci.own.config.as_slice(), at, bytes.len()).to_le_bytes();
                let resets = self.with(cx, |f, cx| {
                    let before = cx.virtuals_before();
                    let resets = cx.write_config(at, bytes, |at, mask, config| f.mask(at, mask, config));
                    if !resets {
                        let to = at + bytes.len();
                        if cx.virtuals_written(before, &|from, len| at < from + len && to > from) {
                            let on = cx.virtuals();
                            f.virtuals(on, cx);
                        }
                        f.configured(at, bytes.len(), cx);
                        if cx.moves(at, to) {
                            f.placed(cx);
                        }
                        f.written(at, &old[..bytes.len()], bytes, cx);
                    }
                    resets
                });
                if resets {
                    self.again(Reset::Bus, (self.s.pci.own.off, self.s.pci.own.resetting), cx);
                }
                self.routes(0..usize::MAX, cx);
            }
            n if n <= own => self.with(cx, |f, cx| f.write(Place { area: n - 1, at: place.at }, size, value, cx)),
            n if self.layout.rom.as_ref().is_some_and(|r| r.0 == n) => {}
            n if n == own + 1 => {
                self.with(cx, |_, cx| cx.table_written(at, bytes));
                self.routes(at / 16..at / 16 + 1, cx);
            }
            // Those that wait are only read.
            _ => {}
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut oxhive_engine_base::Cx<'_>) {
        if line == self.layout.off {
            if high != self.s.pci.own.off {
                self.again(Reset::Bus, (high, self.s.pci.own.resetting), cx);
            }
        } else if line == self.layout.reset {
            if high && !self.s.pci.own.resetting {
                self.again(Reset::Bus, (self.s.pci.own.off, high), cx);
            }
            self.s.pci.own.resetting = high;
        } else {
            self.with(cx, |f, cx| f.line(line, high, cx));
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |f, cx| f.message(line, at, data, cx));
    }
    fn due(&mut self, timer: u16, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |f, cx| f.due(timer, cx));
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |f, cx| f.answered(ask, answer, cx));
    }
}

impl PciState {
    /// Whether it is one of a function like this.
    fn check(&self, layout: &Layout) -> Result<(), Refused> {
        let (new, begin) = (PciState::new(layout), &layout.begin);
        let config = self.config.as_slice();
        let same = |at: usize, len: usize| config.get(at..at + len) == begin.get(at..at + len);
        if config.len() != begin.len() || self.table.as_slice().len() != new.table.as_slice().len() || self.pending.as_slice().len() != new.pending.as_slice().len() {
            return Err(Refused::new("its configuration is of another size"));
        }
        if !same(regs::VENDOR, 4) || !same(regs::REVISION, 4) || !same(regs::HEADER, 1) || !same(regs::CAPS, 1) {
            return Err(Refused::new("its configuration is that of another device"));
        }
        Ok(())
    }
    pub(crate) fn new(layout: &Layout) -> PciState {
        // Written and not only made, so that what is kept of it changes too.
        let filled = |bytes: &[u8]| {
            let mut b = Buffer::new(bytes.len());
            if let Some(to) = b.piece(0, bytes.len()) {
                to.copy_from_slice(bytes);
            }
            b
        };
        let count = layout.msix.map_or(0, |m| usize::from(m.count));
        // Each message begins held.
        let table: Vec<u8> = (0..count * 16).map(|n| u8::from(n % 16 == 12)).collect();
        PciState { config: filled(&layout.begin), table: filled(&table), pending: filled(&vec![0; count.div_ceil(64) * 8]), pin: false, off: false, resetting: false }
    }
}

/// The lines that every function has, by their numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FunctionLines {
    /// That of its interrupt, which leaves it, and the pin of its device where it is (0 for A). One without a pin never moves it.
    pub out: u16,
    pub pin: u8,
    /// Those of its slot, which enter: it has no power, and it is held in reset.
    pub off: u16,
    pub reset: u16,
}

impl FunctionLines {
    /// `None` if it is no PCI function.
    pub fn of(shape: &Shape) -> Option<FunctionLines> {
        let enters = |name: &str| shape.lines_in.iter().find(|l| l.name == name).map(|l| l.first);
        let (pin, out) = shape.lines_out.iter().find_map(|l| Some((PINS.iter().position(|p| *p == l.name)? as u8, l.first)))?;
        Some(FunctionLines { out, pin, off: enters("pci-off")?, reset: enters("pci-reset")? })
    }
}
pub(crate) const PINS: [&str; 4] = ["pci-pin-a", "pci-pin-b", "pci-pin-c", "pci-pin-d"];
