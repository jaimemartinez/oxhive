// Spec: docs/engine-specs/acpi-devices.md
//! The registers with which the tables of ACPI plug devices of PCI and take them out: the guest is told by an event, asks here in which places, and says here which one it lets go.
//!
//! Its 24 ports, of 4 bytes each. All of them are of one bus, the one chosen, and each bit is a place in it.
//!
//! | At | |
//! |---|---|
//! | 0x00 | Where something has been put. Reading it clears it |
//! | 0x04 | What is asked to go. It stays until it is taken out |
//! | 0x08 | Written: the guest lets go what is in the lowest place written |
//! | 0x0c | What can be taken out |
//! | 0x10 | The bus, by the number that the tables give it (`BSEL`) |
//! | 0x14 | Written with a place, it is read once as the number of the card there (`acpi-index`) |
//!
//! Whoever puts and takes out devices speaks to it by messages, `at` the bus and `data` the place:
//!
//! | Its lines | |
//! |---|---|
//! | `put`, `ask`, that enter | A device has been put there; the one there is asked to go |
//! | `may` | `data` is the bits of all the places of that bus that can be emptied |
//! | `index` | `data` is the place and, from bit 32 on, the number of its card |
//! | `event`, that leaves | It goes up and down for each thing that the guest has to look at |
//! | `out` | A message: that place has been let go, with all its functions |
//!
//! A reset lets go all that was asked to, so a guest that does not answer frees it by starting again.
use oxhive_engine_base::{Area, Cx, Device, Kind, Lines, Options, Place, Refused, Reset, Shape, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Plugging>();

/// How many buses can have a number.
pub const BUSES: usize = 256;

state! {
    pub struct Places: "acpi-pci-places", version 1 {
        put: u32,
        asked: u32,
        may: u32,
        /// The numbers of the cards, if some has one: 32, or none.
        index: Vec<u32>,
    }
}
state! {
    pub struct PluggingState: "acpi-pci-hotplug", version 1 {
        chosen: u32,
        /// What is read of the number of a card.
        named: u32,
        buses: Vec<Places>,
    }
}

const PUT: u16 = 0;
const ASK: u16 = 1;
const MAY: u16 = 2;
const INDEX: u16 = 3;

const EVENT: u16 = 0;
const OUT: u16 = 1;

pub struct Plugging(PluggingState);

impl Plugging {
    fn chosen(&mut self) -> Option<&mut Places> {
        self.0.buses.get_mut(usize::try_from(self.0.chosen).ok()?)
    }
}

impl Device for Plugging {
    const NAME: &'static str = "acpi-pci-hotplug";
    type Setup = ();
    type State = PluggingState;
    // What there is in the buses.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Plugging(PluggingState { chosen: 0, named: 0, buses: Vec::new() }))
    }
    fn shape(&self) -> Shape {
        let one = |name, first| Lines { name, first, count: 1 };
        Shape {
            areas: vec![Area::new("acpi-pci-hotplug", 24).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![one("put", PUT), one("ask", ASK), one("may", MAY), one("index", INDEX)],
            lines_out: vec![one("event", EVENT), one("out", OUT)],
        }
    }
    fn state(&mut self) -> &mut PluggingState {
        &mut self.0
    }
    fn check(&self, s: &PluggingState) -> Result<(), Refused> {
        if s.buses.len() > BUSES || s.buses.iter().any(|b| !matches!(b.index.len(), 0 | 32)) {
            return Err(Refused::new("it has more buses or places than there can be"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(EVENT, false);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        (self.0.chosen, self.0.named) = (0, 0);
        for (bus, b) in (0..).zip(&mut self.0.buses) {
            for place in (0..32).filter(|p| (b.asked & b.may) >> p & 1 != 0) {
                cx.send(OUT, bus, place);
            }
            (b.put, b.asked) = (0, 0);
        }
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        if place.at == 0x14 {
            return std::mem::take(&mut self.0.named).into();
        }
        if place.at == 0x10 {
            return self.0.chosen.into();
        }
        let Some(b) = self.chosen() else { return 0 };
        match place.at {
            0 => std::mem::take(&mut b.put),
            4 => b.asked,
            0xc => b.may,
            _ => 0,
        }
        .into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        self.0.named = 0;
        match place.at {
            0x10 => self.0.chosen = value,
            8 if value != 0 => {
                let (bus, bit) = (self.0.chosen, value.isolate_lowest_one());
                if let Some(b) = self.chosen().filter(|b| b.may & bit != 0) {
                    b.put &= !bit;
                    b.asked &= !bit;
                    cx.send(OUT, bus.into(), bit.trailing_zeros().into());
                }
            }
            0x14 if value != 0 => {
                self.0.named = self.chosen().and_then(|b| b.index.get(value.trailing_zeros() as usize)).copied().unwrap_or(0);
            }
            _ => {}
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        // It comes from its board and not from the guest, but a number too big is still nothing.
        let Some(bus) = usize::try_from(at).ok().filter(|b| *b < BUSES) else { return };
        if self.0.buses.len() <= bus {
            self.0.buses.resize(bus + 1, Places { put: 0, asked: 0, may: 0, index: Vec::new() });
        }
        let b = &mut self.0.buses[bus];
        let place = (data % 32) as usize;
        match line {
            PUT => b.put |= 1 << place,
            ASK => b.asked |= 1 << place,
            MAY => b.may = data as u32,
            INDEX => {
                b.index.resize(32, 0);
                b.index[place] = (data >> 32) as u32;
            }
            _ => {}
        }
        if matches!(line, PUT | ASK) {
            cx.set(EVENT, true);
            cx.set(EVENT, false);
        }
    }
}
