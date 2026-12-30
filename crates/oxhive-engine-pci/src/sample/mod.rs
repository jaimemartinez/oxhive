// Own
//! The smallest PCI device that has one of everything, to copy from it. It holds a number, and reads others from the memory of the guest.
//!
//! | In BAR 0 | |
//! |---|---|
//! | 0x0 | The number |
//! | 0x4 | Written: an address of the memory of the guest. Its 4 bytes are the number one microsecond later, and message 0 or the pin says it |
//! | 0x8 | What happened: bit 0 it was read, bit 1 it could not be. They go off by writing 1, and the pin with them |
use crate::{About, Bar, Bus, Cap, Cx, Function, Link, Messages, Pci, Seat, Wide};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Sample>>();

state! {
    /// What a guest can notice of it. Its configuration and its messages are not here: `Pci` keeps them.
    pub struct SampleState: "pci-sample", version 1 {
        number: u32,
        happened: u32,
        /// Where it is going to read, and when.
        reading: Option<(u32, Ns)>,
    }
}

const READ: u32 = 1;
const FAILED: u32 = 2;
const TIMER: u16 = 0;

#[derive(Clone, Debug)]
pub struct Setup {
    /// How many messages it has.
    pub messages: u16,
}

pub struct Sample {
    setup: Setup,
    s: SampleState,
}

const NEW: SampleState = SampleState { number: 0, happened: 0, reading: None };

impl Sample {
    /// Says how things are, in the way that the guest chose. A message is sent when something happens; the pin stays until it was seen.
    fn say(&self, news: bool, cx: &mut Cx) {
        if news && cx.messages() != Messages::Pin {
            cx.message(0);
        }
        cx.pin(self.s.happened != 0);
    }
}

impl Function for Sample {
    const NAME: &'static str = "pci-sample";
    type Setup = Setup;
    type State = SampleState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "messages", kind: "number", about: "how many messages it has, up to 2048" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { messages: options.fitting("messages")?.unwrap_or(4) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Sample { setup, s: NEW })
    }
    fn about(&self, seat: &Seat) -> About {
        // BAR 0 has its registers, and BAR 1 only the table of its messages.
        let (msix, table) = Cap::msix_alone(1, self.setup.messages);
        let mut caps = vec![Cap::Power { at: None }, Cap::Msi { at: None, count: 2, wide: true, masks: true }, msix];
        // Only where there is PCI Express: then it can be reset alone, and has 4096 bytes of configuration.
        let express = seat.link != Link::Pci;
        if express {
            caps.push(Cap::Express { at: None, version: 2, resets: true, link: 0 });
        }
        About {
            vendor: 0x1af4,
            device: 0x10ff,
            class: 0xff_00_00,
            pin: Some(0),
            bars: vec![Bar::new(0, Wide::Memory, Area::new("sample", 4096).works(Size::Four, Size::Four)), table],
            caps,
            express,
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut SampleState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        // The message was already sent, and what holds the pin is said again.
        self.say(false, cx);
        cx.wake(TIMER, self.s.reading.map(|(_, at)| at));
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = NEW;
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match place.at {
            0 => self.s.number.into(),
            8 => self.s.happened.into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        match place.at {
            0 => self.s.number = value,
            4 => {
                let at = cx.now().after(1000);
                self.s.reading = Some((value, at));
                cx.wake(TIMER, Some(at));
            }
            8 => {
                self.s.happened &= !value;
                self.say(false, cx);
            }
            _ => {}
        }
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        let Some((from, _)) = self.s.reading.take() else { return };
        let mut bytes = [0; 4];
        // It is `Err` where there is no memory, and also if the guest does not let it be master of the bus.
        match cx.memory().and_then(|m| m.read(from.into(), &mut bytes)) {
            Ok(()) => {
                self.s.number = u32::from_le_bytes(bytes);
                self.s.happened |= READ;
            }
            Err(Beyond) => self.s.happened |= FAILED,
        }
        self.say(true, cx);
    }
}

/// For whoever tries one.
pub fn made(seat: Seat, messages: u16) -> Result<Made, Refused> {
    Made::of::<Pci<Sample>>((seat, Setup { messages }))
}

/// In the first bus, at 03.0.
pub const SEAT: Seat = Seat { bus: Bus::ROOT, devfn: 3 << 3, multifunction: false, link: Link::Pci };
