// Spec: docs/engine-specs/riscv-aia.md (branch disk-specs)
// Public: The RISC-V Advanced Interrupt Architecture 1.0, chapter 4
//! The APLIC: lines that come in, and for each one how it is looked at and to which processor it goes, by a wire or as a message to its IMSIC. One is a domain, of machine or of supervisor; that of machine gives lines to
//! those below it.
//!
//! The kind of delivery is that of the board, and the guest does not change it. The places to which messages go are said to the domain of machine, that tells them to those below by the lines `addresses`.
use crate::aclint_swi::harts;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Aplic>();

state! {
    pub struct AplicState: "riscv.aplic", version 1 {
        on: bool,
        source: Vec<u32>,
        target: Vec<u32>,
        /// How each line is, and what waits and is on, a bit for each one.
        level: Vec<u32>,
        pending: Vec<u32>,
        enabled: Vec<u32>,
        /// The four words that say where the IMSICs are: of machine, and of supervisor.
        places: [u32; 4],
        genmsi: u32,
        /// Of each processor, with wires.
        delivers: Vec<bool>,
        forced: Vec<bool>,
        threshold: Vec<u32>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AplicSetup {
    /// The number of its first processor.
    pub first: u32,
    pub harts: u16,
    /// With number 0, that is of nobody.
    pub sources: u16,
    /// The bits of a priority: 1, 3, 7... up to 255.
    pub priorities: u8,
    pub messages: bool,
    pub machine: bool,
    /// How many domains are below.
    pub children: u8,
    pub size: u32,
}

/// Its last source is 1023, and it has processors up to number 16383.
pub const SOURCES: u16 = 1024;
pub const HARTS: u16 = 16384;
const CHILDREN: u8 = 8;

mod reg {
    pub const DOMAIN: u64 = 0x0000;
    pub const SOURCE: u64 = 0x0004;
    pub const PLACES: u64 = 0x1bc0;
    pub const SET_PENDING: u64 = 0x1c00;
    pub const SET_PENDING_ONE: u64 = 0x1cdc;
    pub const INPUTS: u64 = 0x1d00;
    pub const CLEAR_PENDING_ONE: u64 = 0x1ddc;
    pub const SET_ENABLED: u64 = 0x1e00;
    pub const SET_ENABLED_ONE: u64 = 0x1edc;
    pub const CLEAR_ENABLED: u64 = 0x1f00;
    pub const CLEAR_ENABLED_ONE: u64 = 0x1fdc;
    pub const SET_PENDING_LITTLE: u64 = 0x2000;
    pub const SET_PENDING_BIG: u64 = 0x2004;
    pub const GENMSI: u64 = 0x3000;
    pub const TARGET: u64 = 0x3004;
    pub const HARTS: u64 = 0x4000;
    // Of each processor, in 32 bytes.
    pub const DELIVERY: u64 = 0x00;
    pub const FORCE: u64 = 0x04;
    pub const THRESHOLD: u64 = 0x08;
    pub const TOP: u64 = 0x18;
    pub const CLAIM: u64 = 0x1c;
}

/// Bits of `domaincfg`.
const ON: u32 = 1 << 8;
const BY_MESSAGE: u32 = 1 << 2;
/// Of a source: it is of a domain below.
const GIVEN: u32 = 1 << 10;
/// Of the second word of the places: it cannot be changed until a reset.
const LOCKED: u32 = 1 << 31;
/// What each of the four words keeps.
const PLACES: [u32; 4] = [u32::MAX, 0x9f77_ffff, u32::MAX, 0x0070_0fff];

/// How a source is looked at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// It is of nobody here.
    Inactive,
    /// Its line does not count, only what is written.
    Detached,
    Edge { up: bool },
    Level { high: bool },
}

pub struct Aplic {
    setup: AplicSetup,
    s: AplicState,
}

fn has(bits: &[u32], n: usize) -> bool {
    bits.get(n / 32).is_some_and(|w| w >> (n % 32) & 1 != 0)
}
fn put(bits: &mut [u32], n: usize, on: bool) {
    if let Some(w) = bits.get_mut(n / 32) {
        *w = *w & !(1 << (n % 32)) | u32::from(on) << (n % 32);
    }
}

impl AplicSetup {
    fn new_state(&self) -> AplicState {
        let (sources, harts) = (usize::from(self.sources), usize::from(self.harts));
        let bits = vec![0; sources.div_ceil(32)];
        AplicState {
            on: false,
            source: vec![0; sources],
            target: vec![0; sources],
            level: bits.clone(),
            pending: bits.clone(),
            enabled: bits,
            places: [0; 4],
            genmsi: 0,
            delivers: vec![false; harts],
            forced: vec![false; harts],
            threshold: vec![0; harts],
        }
    }
    /// The first line that goes to the domains below, and the one that tells each of them the places.
    pub fn given(&self, child: u8, source: u16) -> u16 {
        self.harts + u16::from(child) * self.sources + source
    }
    pub fn addresses(&self, child: u8) -> u16 {
        self.given(self.children, 0) + u16::from(child)
    }
    /// The line in by which the places come from above.
    pub fn told(&self) -> u16 {
        self.sources
    }
}

impl Aplic {
    fn way(&self, n: usize) -> Way {
        match self.s.source.get(n) {
            Some(1) => Way::Detached,
            Some(4) => Way::Edge { up: true },
            Some(5) => Way::Edge { up: false },
            Some(6) => Way::Level { high: true },
            Some(7) => Way::Level { high: false },
            _ => Way::Inactive,
        }
    }
    /// The line as the source looks at it.
    fn input(&self, n: usize) -> bool {
        match self.way(n) {
            Way::Edge { up: high } | Way::Level { high } => has(&self.s.level, n) == high,
            _ => false,
        }
    }
    fn is_there(&self, n: usize) -> bool {
        self.way(n) != Way::Inactive
    }
    /// The bits of the inputs of that word.
    fn inputs(&self, word: usize) -> u32 {
        (0..32).filter(|b| self.input(word * 32 + b)).fold(0, |all, b| all | 1 << b)
    }

    /// Something was written so that it waits, or not.
    fn ask(&mut self, n: usize, on: bool) {
        match self.way(n) {
            Way::Inactive => return,
            // With wires it is always what its line is. With messages, it waits only if its line asks.
            Way::Level { .. } if !self.setup.messages || on && !self.input(n) => return,
            _ => {}
        }
        put(&mut self.s.pending, n, on);
    }
    fn enable(&mut self, n: usize, on: bool) {
        if self.is_there(n) {
            put(&mut self.s.enabled, n, on);
        }
    }
    /// The line, or how it is looked at, has changed.
    fn look(&mut self, n: usize, before: bool) {
        let now = self.input(n);
        match self.way(n) {
            Way::Level { .. } if !self.setup.messages || !now => put(&mut self.s.pending, n, now),
            Way::Level { .. } | Way::Edge { .. } if now && !before => put(&mut self.s.pending, n, true),
            _ => {}
        }
    }

    fn target(&self, n: usize) -> u32 {
        let t = self.s.target[n];
        // With wires a priority is never 0.
        if !self.is_there(n) { 0 } else if self.setup.messages { t } else { t.max(t & !0xff | 1) }
    }
    /// Where the IMSIC of that processor and guest is.
    fn place(&self, hart: u32, guest: u32) -> u64 {
        let [low, high, s_low, s_high] = self.s.places;
        let (low, more) = if self.setup.machine { (low, high) } else { (s_low, s_high) };
        // How the number of a processor is cut in its group and its place there is said once, for both.
        let (in_group, groups) = (high >> 12 & 15, high >> 16 & 7);
        let (hart_shift, group_shift) = (more >> 20 & 7, high >> 24 & 31);
        let group = u64::from(hart >> in_group) & ((1 << groups) - 1);
        let hart = u64::from(hart) & ((1 << in_group) - 1);
        let page = u64::from(low) | u64::from(more & 0xfff) << 32;
        (page | group << (group_shift + 12) | hart << hart_shift | u64::from(guest)) << 12
    }
    fn tell_by_message(&self, hart: u32, guest: u32, number: u32, cx: &mut Cx) {
        cx.signal(self.place(hart, if self.setup.machine { 0 } else { guest }), number);
    }
    /// What each processor would take: source and priority as `topi` has them, or 0.
    fn tops(&self) -> Vec<u32> {
        let mut tops = vec![0u32; self.setup.harts.into()];
        for (word, (p, e)) in self.s.pending.iter().zip(&self.s.enabled).enumerate() {
            let mut both = p & e;
            while both != 0 {
                let n = word * 32 + both.trailing_zeros() as usize;
                both &= both - 1;
                let t = self.target(n);
                let priority = t & 0xff;
                let Some(top) = tops.get_mut((t >> 18) as usize) else { continue };
                let limit = self.s.threshold[(t >> 18) as usize];
                // The lowest priority goes first, and of those that have the same, the lowest source.
                if (limit == 0 || priority < limit) && (*top == 0 || priority < *top & 0xff) {
                    *top = (n as u32) << 16 | priority;
                }
            }
        }
        tops
    }
    /// Says what comes of all that there is: messages, or the wires of the processors.
    fn tell(&mut self, cx: &mut Cx) {
        if !self.setup.messages {
            for (n, top) in self.tops().into_iter().enumerate() {
                cx.set(n as u16, self.s.on && self.s.delivers[n] && (self.s.forced[n] || top != 0));
            }
        } else if self.s.on {
            for word in 0..self.s.pending.len() {
                let mut both = self.s.pending[word] & self.s.enabled[word];
                self.s.pending[word] &= !both;
                while both != 0 {
                    let t = self.s.target[word * 32 + both.trailing_zeros() as usize];
                    both &= both - 1;
                    self.tell_by_message(t >> 18, t >> 12 & 63, t & 0x7ff, cx);
                }
            }
        }
    }
    /// The line of a source, for the domain below that has it.
    fn give(&self, n: usize, cx: &mut Cx) {
        let of = self.s.source[n];
        for child in 0..self.setup.children {
            let is = of & GIVEN != 0 && of & 0x3ff == child.into();
            cx.set(self.setup.given(child, n as u16), is && has(&self.s.level, n));
        }
    }
    fn tell_places(&self, which: usize, cx: &mut Cx) {
        for child in 0..self.setup.children {
            cx.send(self.setup.addresses(child), which as u64, self.s.places[which].into());
        }
    }

    fn set_source(&mut self, n: usize, value: u32, cx: &mut Cx) {
        let before = self.input(n);
        self.s.source[n] = if value & GIVEN != 0 {
            if value & 0x3ff < self.setup.children.into() { value & (GIVEN | 0x3ff) } else { 0 }
        } else {
            match value & 7 {
                2 | 3 => 0,
                way => way,
            }
        };
        if self.is_there(n) {
            // With an edge, a line that is already on the side to which it goes counts as one, also if the same is written again: the specification lets it be, and the original does so.
            self.look(n, before && !matches!(self.way(n), Way::Edge { .. }));
        } else {
            put(&mut self.s.pending, n, false);
            put(&mut self.s.enabled, n, false);
            self.s.target[n] = 0;
        }
        self.give(n, cx);
    }
    /// The source that an address is of, in a list of them that begins there with number 1.
    fn number(&self, at: u64, first: u64) -> Option<usize> {
        let n = at.checked_sub(first)? / 4 + 1;
        (n < self.setup.sources.into()).then_some(n as usize)
    }
    /// One that was written by its number.
    fn one(&self, value: u32) -> Option<usize> {
        (1..u32::from(self.setup.sources)).contains(&value).then_some(value as usize)
    }
    fn each(value: u32, at: u64) -> impl Iterator<Item = usize> {
        (0..32).filter(move |b| value >> b & 1 != 0).map(move |b| (at as usize & 0x7f) * 8 + b).filter(|n| *n != 0)
    }
    /// The processor of its registers with wires, and which one of them.
    fn hart(&self, at: u64) -> Option<(usize, u64)> {
        let at = at.checked_sub(reg::HARTS)?;
        let n = (at / 32) as usize;
        (!self.setup.messages && n < self.setup.harts.into()).then_some((n, at % 32))
    }
}

impl Device for Aplic {
    const NAME: &'static str = "riscv.aplic";
    type Setup = AplicSetup;
    type State = AplicState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "aperture-size", kind: "number", about: "how many bytes it takes" },
        Opt { name: "hartid-base", kind: "number", about: "the number of its first processor" },
        Opt { name: "num-harts", kind: "number", about: "how many processors it has" },
        Opt { name: "iprio-mask", kind: "number", about: "the bits of a priority" },
        Opt { name: "num-irqs", kind: "number", about: "how many sources, with 0" },
        Opt { name: "msimode", kind: "yes", about: "by messages, and not by wires" },
        Opt { name: "mmode", kind: "yes", about: "the domain of machine" },
    ];
    fn setup(options: &Options) -> Result<AplicSetup, Refused> {
        Ok(AplicSetup {
            first: options.fitting("hartid-base")?.unwrap_or(0),
            harts: harts(options, HARTS)?,
            sources: options.fitting("num-irqs")?.unwrap_or(96),
            priorities: options.fitting("iprio-mask")?.unwrap_or(7),
            messages: options.yes("msimode")?.unwrap_or(false),
            machine: options.yes("mmode")?.unwrap_or(false),
            children: 0,
            size: options.fitting("aperture-size")?.unwrap_or(0x8000),
        })
    }
    fn new(setup: AplicSetup) -> Result<Self, Refused> {
        let lines = u32::from(setup.harts) + (u32::from(setup.children) + 1) * u32::from(setup.sources) + u32::from(setup.children);
        let needs = reg::HARTS + if setup.messages { 0 } else { 32 * u64::from(setup.harts) };
        let good = (1..=SOURCES).contains(&setup.sources) && (1..=HARTS).contains(&setup.harts) && setup.children <= CHILDREN && lines <= u16::MAX.into() && needs <= setup.size.into();
        if !good || !(u32::from(setup.priorities) + 1).is_power_of_two() || setup.priorities == 0 {
            return Err(Refused::new("so many sources, processors or priorities do not fit in it"));
        }
        Ok(Aplic { s: setup.new_state(), setup })
    }
    fn shape(&self) -> Shape {
        let s = &self.setup;
        let area = Area::new("riscv.aplic", s.size.into()).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        Shape {
            areas: vec![area],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: s.sources }, Lines { name: "told", first: s.told(), count: 1 }],
            lines_out: vec![
                Lines { name: "unnamed-gpio-out", first: 0, count: s.harts },
                Lines { name: "given", first: s.harts, count: u16::from(s.children) * s.sources },
                Lines { name: "addresses", first: s.addresses(0), count: s.children.into() },
            ],
        }
    }
    fn state(&mut self) -> &mut AplicState {
        &mut self.s
    }
    fn check(&self, s: &AplicState) -> Result<(), Refused> {
        let new = self.setup.new_state();
        let long = [(&s.source, &new.source), (&s.target, &new.target), (&s.level, &new.level), (&s.pending, &new.pending), (&s.enabled, &new.enabled), (&s.threshold, &new.threshold)].iter().all(|(a, b)| a.len() == b.len());
        let harts = usize::from(self.setup.harts);
        if !long || s.delivers.len() != harts || s.forced.len() != harts {
            return Err(Refused::new("it is of another number of sources or of processors"));
        }
        let given = |v: u32| v & !(GIVEN | 0x3ff) == 0 && v & 0x3ff < self.setup.children.into();
        let good = s.source.iter().enumerate().all(|(n, v)| *v == 0 || n != 0 && (matches!(v, 1 | 4..=7) || v & GIVEN != 0 && given(*v)));
        let there = |bits: &[u32]| (0..bits.len() * 32).all(|n| !has(bits, n) || matches!(s.source.get(n), Some(1 | 4..=7)));
        let lines = (0..s.level.len() * 32).all(|n| !has(&s.level, n) || n != 0 && n < s.source.len());
        if good && lines && there(&s.pending) && there(&s.enabled) { Ok(()) } else { Err(Refused::new("a source has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for n in 1..usize::from(self.setup.sources) {
            self.give(n, cx);
        }
        // What had to go by message has gone.
        if !self.setup.messages {
            self.tell(cx);
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = self.setup.new_state();
        self.resume(cx);
        (0..PLACES.len()).for_each(|n| self.tell_places(n, cx));
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let words = self.s.pending.len();
        let bits = |all: &[u32], from: u64| all.get(((place.at - from) / 4) as usize).copied().unwrap_or(0);
        let value = match place.at {
            reg::DOMAIN => 0x8000_0000 | (u32::from(self.s.on) * ON) | (u32::from(self.setup.messages) * BY_MESSAGE),
            at @ reg::SOURCE..0x1000 => self.number(at, reg::SOURCE).map_or(0, |n| self.s.source[n]),
            at @ reg::PLACES..0x1bd0 if self.setup.machine && self.setup.messages => self.s.places[((at - reg::PLACES) / 4) as usize],
            reg::SET_PENDING..0x1c80 => bits(&self.s.pending, reg::SET_PENDING),
            at @ reg::INPUTS..0x1d80 => Some(((at - reg::INPUTS) / 4) as usize).filter(|n| *n < words).map_or(0, |n| self.inputs(n)),
            reg::SET_ENABLED..0x1e80 => bits(&self.s.enabled, reg::SET_ENABLED),
            reg::GENMSI if self.setup.messages => self.s.genmsi,
            at @ reg::TARGET..reg::HARTS => self.number(at, reg::TARGET).map_or(0, |n| self.target(n)),
            at => match self.hart(at) {
                Some((n, reg::DELIVERY)) => self.s.delivers[n].into(),
                Some((n, reg::FORCE)) => self.s.forced[n].into(),
                Some((n, reg::THRESHOLD)) => self.s.threshold[n],
                Some((n, reg::TOP)) => self.tops()[n],
                Some((n, reg::CLAIM)) => {
                    let top = self.tops()[n];
                    if top == 0 {
                        self.s.forced[n] = false;
                    } else {
                        // That of a level goes on, as its line says.
                        self.ask((top >> 16) as usize, false);
                    }
                    self.tell(cx);
                    top
                }
                _ => 0,
            },
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        match place.at {
            reg::DOMAIN => self.s.on = value & ON != 0,
            at @ reg::SOURCE..0x1000 => {
                if let Some(n) = self.number(at, reg::SOURCE) {
                    self.set_source(n, value, cx);
                }
            }
            at @ reg::PLACES..0x1bd0 if self.setup.machine && self.setup.messages => {
                if self.s.places[1] & LOCKED == 0 {
                    let which = ((at - reg::PLACES) / 4) as usize;
                    self.s.places[which] = value & PLACES[which];
                    self.tell_places(which, cx);
                }
            }
            at @ reg::SET_PENDING..0x1c80 => Self::each(value, at).for_each(|n| self.ask(n, true)),
            at @ reg::INPUTS..0x1d80 => Self::each(value, at).for_each(|n| self.ask(n, false)),
            at @ reg::SET_ENABLED..0x1e80 => Self::each(value, at).for_each(|n| self.enable(n, true)),
            at @ reg::CLEAR_ENABLED..0x1f80 => Self::each(value, at).for_each(|n| self.enable(n, false)),
            at @ (reg::SET_PENDING_ONE | reg::SET_PENDING_LITTLE | reg::SET_PENDING_BIG) => {
                if let Some(n) = self.one(if at == reg::SET_PENDING_BIG { value.swap_bytes() } else { value }) {
                    self.ask(n, true);
                }
            }
            reg::CLEAR_PENDING_ONE => self.one(value).into_iter().for_each(|n| self.ask(n, false)),
            reg::SET_ENABLED_ONE => self.one(value).into_iter().for_each(|n| self.enable(n, true)),
            reg::CLEAR_ENABLED_ONE => self.one(value).into_iter().for_each(|n| self.enable(n, false)),
            reg::GENMSI if self.setup.messages => {
                self.s.genmsi = value & 0xfffc_07ff;
                if self.s.on {
                    self.tell_by_message(value >> 18, 0, value & 0x7ff, cx);
                }
            }
            at @ reg::TARGET..reg::HARTS => {
                if let Some(n) = self.number(at, reg::TARGET).filter(|n| self.is_there(*n)) {
                    let kept = match (self.setup.messages, self.setup.machine) {
                        (false, _) => 0xfffc_0000 | u32::from(self.setup.priorities),
                        (true, true) => 0xfffc_07ff,
                        (true, false) => 0xffff_f7ff,
                    };
                    self.s.target[n] = value & kept;
                }
            }
            at => match self.hart(at) {
                Some((n, reg::DELIVERY)) => self.s.delivers[n] = value & 1 != 0,
                Some((n, reg::FORCE)) => self.s.forced[n] = value & 1 != 0,
                Some((n, reg::THRESHOLD)) => self.s.threshold[n] = value & u32::from(self.setup.priorities),
                _ => return,
            },
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let n = usize::from(line);
        if n == 0 || line >= self.setup.sources || has(&self.s.level, n) == high {
            return;
        }
        let before = self.input(n);
        put(&mut self.s.level, n, high);
        self.look(n, before);
        self.give(n, cx);
        self.tell(cx);
    }
    fn message(&mut self, line: u16, at: u64, data: u64, _cx: &mut Cx) {
        if line == self.setup.told() && !self.setup.machine && let Some(place) = self.s.places.get_mut(at as usize) {
            *place = data as u32;
        }
    }
}
