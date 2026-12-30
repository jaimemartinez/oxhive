// Spec: docs/engine-specs/ahci.md
// Public: Intel I/O Controller Hub 9 (ICH9) Family Datasheet, for its place in the PCI bus
//! `ich9-ahci`: the SATA controller of the `q35` machines, with a disk or a CD in each of its six ports.
use crate::around::Writes;
use crate::ata;
use oxhive_engine_base::*;
use oxhive_engine_pci::{About, Bar, Cap, Cx, Function, Messages, Pci, Seat, Wide};

mod hba;
#[cfg(any(test, feature = "trials"))]
pub(crate) mod knows;
#[cfg(test)]
mod tests;

pub use hba::{Hba, HbaState, Setup};

pub static KIND: Kind = Kind::of::<Pci<Ahci>>();

pub const PORTS: usize = 6;

state! {
    pub struct AhciState: "ich9-ahci", version 1 {
        hba: HbaState,
        /// Which register is reached by the pair of ports.
        index: u32,
    }
}

pub struct Ahci {
    setup: Setup,
    s: AhciState,
}

/// The pair of ports that reaches the registers, in its own area.
const PAIR: u16 = 0;
const INDEX: u64 = 0x10;
const DATUM: u64 = 0x14;
const SIZE: u32 = 4096;

impl Ahci {
    fn hba(&mut self) -> Hba<'_> {
        Hba { setup: &self.setup, s: &mut self.s.hba }
    }
    /// One message for what is new. The pin stays while there is something.
    fn say(&mut self, news: bool, cx: &mut Cx) {
        if news && cx.messages() != Messages::Pin {
            cx.message(0);
        }
        cx.pin(self.hba().says());
    }
    /// What is done with the controller, and what comes out of it. The memory of the guest is written last.
    fn with(&mut self, cx: &mut Cx, call: impl FnOnce(&mut Hba<'_>, &mut Cx, &mut Writes) -> bool) {
        let mut writes = Writes::default();
        let news = call(&mut self.hba(), cx, &mut writes);
        self.say(news, cx);
        writes.done(cx);
    }
}

impl Function for Ahci {
    const NAME: &'static str = "ich9-ahci";
    type Setup = Setup;
    type State = AhciState;

    const OPTIONS: &'static [Opt] = ata::OPTIONS;
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { drives: ata::setups(options, PORTS)? })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let setup = setup.ready()?;
        let s = AhciState { hba: HbaState::new(&setup), index: 0 };
        Ok(Ahci { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x8086,
            device: 0x2922,
            revision: 2,
            class: 0x01_06_01,
            pin: Some(0),
            bars: vec![
                Bar::new(4, Wide::Ports, Area::new("ahci-idp", 32).works(Size::Four, Size::Four)),
                Bar::new(5, Wide::Memory, Area::new("ahci", SIZE.into()).accepts(Size::One, Size::Eight)),
            ],
            // Where the pair of ports is: in region 4, 4 words from its beginning.
            caps: vec![
                Cap::Plain { id: 0x12, at: Some(0xa8), bytes: vec![0x10, 0, 0x48, 0, 0, 0], mask: vec![], clears: vec![] },
                Cap::Msi { at: Some(0x80), count: 1, wide: true, masks: false },
            ],
            begin: vec![(0x90, vec![0x40])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut AhciState {
        &mut self.s
    }
    fn check(&self, s: &AhciState) -> Result<(), Refused> {
        s.hba.check(&self.setup)
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.hba().resume(cx);
        self.say(false, cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.hba().anew(cx);
        self.s.index = 0;
        self.say(false, cx);
    }

    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let index = self.s.index;
        match (place.area, place.at) {
            (PAIR, INDEX) => index.into(),
            (PAIR, DATUM) => self.hba().read(index.into()).into(),
            (PAIR, _) => 0,
            (_, at) => self.hba().read(at).into(),
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        let at = match (place.area, place.at) {
            (PAIR, INDEX) => {
                self.s.index = value & (SIZE - 4);
                return;
            }
            (PAIR, DATUM) => self.s.index.into(),
            (PAIR, _) => return,
            (_, at) => at,
        };
        self.with(cx, |h, cx, w| h.write(at, value, cx, w));
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.with(cx, |h, cx, w| h.answered(ask, answer, cx, w));
    }
}
