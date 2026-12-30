// Spec: docs/engine-specs/pseries-calls.md
// Public: Linux on Power Architecture Reference, "Dynamic Reconfiguration (DR) Architecture"
//! The connectors of a partition: what each thing that comes and goes while the guest runs is plugged in. There is one device for all those of an owner, the machine or a bridge of PCI.
//!
//! Nothing here is seen by the guest itself: the calls of the firmware ask for it. What a call would answer is told by [`One::after`], that whoever does the call uses before it gives the order.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SpaprDrc>();

/// What is plugged in one, that is in the four high bits of its number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Sort {
    Core = 1,
    Bridge = 2,
    /// A place of a bus of PCI, the only one that is there to be touched: it has a light and a lever.
    Place = 4,
    Memory = 8,
    KeptMemory = 9,
}
impl Sort {
    pub fn of(number: u32) -> Option<Sort> {
        [Sort::Core, Sort::Bridge, Sort::Place, Sort::Memory, Sort::KeptMemory].into_iter().find(|s| *s as u32 == number >> 28)
    }
    pub const fn number(self, own: u32) -> u32 {
        (self as u32) << 28 | own & 0x0fff_ffff
    }
}

/// How each one is, by the numbers that the calls and a state use.
pub mod is {
    pub const UNUSABLE: u8 = 1;
    pub const USABLE: u8 = 2;
    pub const LET_GO: u8 = 3;
    pub const READY: u8 = 4;
    pub const PLACE_ON: u8 = 6;
    pub const PLACE_LET_GO: u8 = 7;
    pub const PLACE_READY: u8 = 8;
}

/// What can be done with one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Act {
    /// The guest does not touch it any more.
    Isolate = 1,
    /// It is going to.
    LetGo = 2,
    /// It takes it for itself.
    Use = 3,
    /// It gives it back.
    GiveBack = 4,
    /// The guest has read all that is told of it.
    Ready = 5,
    /// Of whoever has the machine: something is there from the beginning.
    Fill = 6,
    /// Something is put in while it runs.
    Plug = 7,
    /// It is asked to let it go.
    Ask = 8,
    /// An agreement: nothing stays half done.
    Settle = 9,
}
const ACTS: [Act; 9] = [Act::Isolate, Act::LetGo, Act::Use, Act::GiveBack, Act::Ready, Act::Fill, Act::Plug, Act::Ask, Act::Settle];

/// No such thing can be done now, as the calls say it.
pub const WRONG: i32 = -3;
/// Nobody asked for that memory.
pub const NOT_ASKED: i32 = -1;

state! {
    pub struct One: "spapr-connector", version 1 {
        state: u8,
        /// Something is plugged in it.
        has: bool,
        /// It was asked to go.
        leaving: bool,
        light: u8,
    }
}
state! {
    pub struct SpaprDrcState: "spapr-drc", version 1 {
        all: Vec<One>,
    }
}

impl One {
    fn empty(sort: Sort) -> One {
        One { state: if sort == Sort::Place { is::PLACE_ON } else { is::UNUSABLE }, has: false, leaving: false, light: 0 }
    }
    pub fn state(&self) -> u8 {
        self.state
    }
    pub fn has(&self) -> bool {
        self.has
    }
    pub fn leaving(&self) -> bool {
        self.leaving
    }
    pub fn light(&self) -> u8 {
        self.light
    }
    /// As it is after that. The error is what the guest is told.
    pub fn after(&self, sort: Sort, act: Act) -> Result<One, i32> {
        let place = sort == Sort::Place;
        let now = |state| Ok(One { state, ..self.clone() });
        let same = || Ok(self.clone());
        let left = || Ok(One { light: self.light, ..One::empty(sort) });
        match (act, self.state) {
            (Act::Isolate, is::READY) if matches!(sort, Sort::Memory | Sort::KeptMemory) && !self.leaving => Err(NOT_ASKED),
            (Act::Isolate, is::READY) => now(is::USABLE),
            (Act::Isolate, is::PLACE_READY) if self.leaving => left(),
            (Act::Isolate, is::PLACE_READY) => now(is::PLACE_ON),
            (Act::Isolate, is::UNUSABLE | is::USABLE | is::PLACE_ON) => same(),
            (Act::Isolate, _) => Err(WRONG),

            (Act::LetGo, is::USABLE) => now(is::LET_GO),
            // The guest says that it will not go.
            (Act::LetGo, is::LET_GO | is::READY) => Ok(One { leaving: false, ..self.clone() }),
            (Act::LetGo, is::PLACE_ON) if self.has => now(is::PLACE_LET_GO),
            (Act::LetGo, is::PLACE_LET_GO | is::PLACE_READY) => same(),
            (Act::LetGo, _) => Err(WRONG),

            (Act::Use | Act::GiveBack, _) if place => Err(WRONG),
            (Act::Use, is::UNUSABLE) if self.has && !self.leaving => now(is::USABLE),
            (Act::Use, is::UNUSABLE) => Err(WRONG),
            (Act::Use, _) => same(),
            (Act::GiveBack, is::USABLE) if self.leaving => left(),
            (Act::GiveBack, is::USABLE) => now(is::UNUSABLE),
            (Act::GiveBack, is::UNUSABLE) => same(),
            (Act::GiveBack, _) => Err(WRONG),

            (Act::Ready, is::LET_GO) => now(is::READY),
            (Act::Ready, is::PLACE_LET_GO) => now(is::PLACE_READY),
            (Act::Ready, is::READY | is::PLACE_READY) => same(),
            (Act::Ready, _) => Err(WRONG),

            (Act::Fill | Act::Plug, _) if self.has => Err(WRONG),
            (Act::Fill, _) => Ok(One { has: true, ..One::empty(sort) }.settled(sort)),
            (Act::Plug, _) => Ok(One { has: true, ..self.clone() }),
            // If the guest never had it, there is nobody to ask.
            (Act::Ask, is::UNUSABLE | is::PLACE_ON) if self.has => left(),
            (Act::Ask, _) if self.has => Ok(One { leaving: true, ..self.clone() }),
            (Act::Ask, _) => Err(WRONG),
            (Act::Settle, _) => Ok(One { light: self.light, ..self.settled(sort) }),
        }
    }
    /// What waits to leave has left, what is there is ready, and the rest is empty.
    fn settled(&self, sort: Sort) -> One {
        match self.has && !self.leaving {
            true => One { state: if sort == Sort::Place { is::PLACE_READY } else { is::READY }, has: true, leaving: false, light: 1 },
            false => One::empty(sort),
        }
    }
    fn can_be(&self, sort: Sort) -> bool {
        let state = if sort == Sort::Place { is::PLACE_ON..=is::PLACE_READY } else { is::UNUSABLE..=is::READY };
        let empty = self.state == *state.start();
        state.contains(&self.state) && (self.has || empty) && (self.has || !self.leaving) && self.light <= MOST_LIGHT
    }
}
pub const MOST_LIGHT: u8 = 3;

/// Each one has these, one after another, as its owner numbers them.
pub mod connector {
    /// Read: its state, and above it a bit if there is something, one if it was asked to go, and its light in the third byte.
    pub const HOW: usize = 0;
    /// Written: what is done, by its number.
    pub const ACT: usize = 4;
    /// Written: its light.
    pub const LIGHT: usize = 5;
    pub const LEN: usize = 8;
}
impl One {
    fn word(&self) -> u32 {
        u32::from(self.state) | u32::from(self.has) << 8 | u32::from(self.leaving) << 9 | u32::from(self.light) << 16
    }
    /// From what is read of one.
    pub fn read(word: u32) -> One {
        One { state: word as u8, has: word >> 8 & 1 != 0, leaving: word >> 9 & 1 != 0, light: (word >> 16) as u8 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    /// Their numbers for the guest, from the least on.
    pub numbers: Vec<u32>,
}

pub struct SpaprDrc {
    sorts: Vec<Sort>,
    s: SpaprDrcState,
}
/// As many as pieces of 256 MiB there are in 16 TiB, and all the rest.
pub const MOST: usize = 0x1_2000;

impl SpaprDrc {
    fn acts(&mut self, n: usize, act: Act) {
        if let (Some(one), Some(sort)) = (self.s.all.get_mut(n), self.sorts.get(n))
            && let Ok(after) = one.after(*sort, act)
        {
            *one = after;
        }
    }
}

impl Device for SpaprDrc {
    const NAME: &'static str = "spapr-drc";
    type Setup = Setup;
    type State = SpaprDrcState;

    const OPTIONS: &'static [Opt] = &[];
    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.numbers.len() > MOST || !setup.numbers.is_sorted_by(|a, b| a < b) {
            return Err(Refused::new("there are too many connectors, or two with the same number"));
        }
        let sorts = setup.numbers.iter().map(|n| Sort::of(*n).ok_or_else(|| Refused::new(format!("nothing is plugged in a connector {n:#x}")))).collect::<Result<Vec<_>, _>>()?;
        let all = sorts.iter().map(|s| One::empty(*s)).collect();
        Ok(SpaprDrc { sorts, s: SpaprDrcState { all } })
    }
    fn shape(&self) -> Shape {
        let len = (self.sorts.len().max(1) * connector::LEN) as u64;
        Shape { areas: vec![Area::new("spapr-drc", len).accepts(Size::One, Size::Four).works(Size::One, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut SpaprDrcState {
        &mut self.s
    }
    fn check(&self, s: &SpaprDrcState) -> Result<(), Refused> {
        if s.all.len() != self.sorts.len() || !s.all.iter().zip(&self.sorts).all(|(o, sort)| o.can_be(*sort)) {
            return Err(Refused::new("a connector that cannot be like that"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        for (one, sort) in self.s.all.iter_mut().zip(&self.sorts) {
            *one = one.settled(*sort);
        }
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let (n, at) = (place.at as usize / connector::LEN, place.at as usize % connector::LEN);
        let word = if at < connector::ACT { self.s.all.get(n).map_or(0, One::word) } else { 0 };
        u64::from(word >> (8 * (at % 4)))
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        let (n, value) = (place.at as usize / connector::LEN, value as u8);
        match place.at as usize % connector::LEN {
            connector::ACT => {
                if let Some(act) = ACTS.into_iter().find(|a| *a as u8 == value) {
                    self.acts(n, act);
                }
            }
            connector::LIGHT if value <= MOST_LIGHT && self.sorts.get(n) == Some(&Sort::Place) => self.s.all[n].light = value,
            _ => {}
        }
    }
}
