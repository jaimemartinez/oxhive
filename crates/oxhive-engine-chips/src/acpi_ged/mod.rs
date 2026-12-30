// Spec: docs/engine-specs/arm-virt.md, loongarch-virt.md, acpi-devices.md
// Public: ACPI Specification 6.5, 4.8 (hardware-reduced) and 5.6.9 (interrupt-signaled events); the documents of QEMU for its guests "ACPI 'HW-reduced' hotplug", "CPU hotplug interface" and "Memory hotplug interface"
//! What a machine without the old registers of ACPI has in their place (`ACPI0013`): a register that says what has happened, those that put the machine to sleep, turn it off or start it again, and those with which processors and memory are plugged and
//! taken out while it runs.
//!
//! | Its areas | |
//! |---|---|
//! | `events` | 4 bytes: what has happened, by its bits. Reading it clears it |
//! | `registers` | 3 bytes: sleep, state, start again |
//! | `memory` | 24 bytes, if it has places for memory |
//! | `processors` | 12 bytes, if processors can be plugged |
//!
//! | Its lines | |
//! |---|---|
//! | `button`, that enters | Up: the button to turn off has been pressed |
//! | `memory` | A message: `at` is the place and, from bit 16 on, what is said of it (`said`); `data` is its value |
//! | `processor` | The same of a processor, by its place in the list |
//! | `event`, that leaves | It is high while something has not been read |
//! | `memory-out`, `processor-out` | A message: the guest lets go the one of the place `data` |
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ged>();

state! {
    /// A place for memory.
    pub struct Dimm: "acpi-memory-place", version 1 {
        at: u64,
        len: u64,
        node: u32,
        there: bool,
        put: bool,
        asked: bool,
        /// What the guest said of the last thing that it was asked.
        event: u32,
        status: u32,
    }
}
state! {
    pub struct Processor: "acpi-processor-place", version 1 {
        there: bool,
        put: bool,
        asked: bool,
        /// It is the firmware that takes it out.
        by_firmware: bool,
        event: u32,
        status: u32,
    }
}
state! {
    pub struct GedState: "acpi-ged", version 1 {
        events: u32,
        /// The button is down.
        pressed: bool,
        memory_chosen: u32,
        memory: Vec<Dimm>,
        chosen: u32,
        command: u8,
        processors: Vec<Processor>,
    }
}

#[derive(Clone, Debug, Default)]
pub struct GedSetup {
    /// How many places for memory.
    pub memory: u16,
    /// The number of each processor that there can be, and whether it is there from the start.
    pub processors: Vec<(u64, bool)>,
}

/// Its areas, by their number.
pub mod area {
    pub const EVENTS: u16 = 0;
    pub const REGISTERS: u16 = 1;
    pub const MEMORY: u16 = 2;
    pub const PROCESSORS: u16 = 3;
}
/// The bits of the events.
pub mod event {
    pub const MEMORY: u32 = 1;
    pub const BUTTON: u32 = 2;
    pub const NVDIMM: u32 = 4;
    pub const PROCESSOR: u32 = 8;
}
/// The lines that enter.
pub mod enters {
    pub const BUTTON: u16 = 0;
    pub const MEMORY: u16 = 1;
    pub const PROCESSOR: u16 = 2;
}
/// Those that leave.
pub mod leaves {
    pub const EVENT: u16 = 0;
    pub const MEMORY: u16 = 1;
    pub const PROCESSOR: u16 = 2;
}
/// What is said of a place in a message, over its number. The first three are only of memory, and are said before it is there.
pub mod said {
    pub const PLACE: u32 = 16;
    pub const AT: u64 = 0;
    pub const LEN: u64 = 1;
    pub const NODE: u64 = 2;
    /// Its value: 1 it has been put there, 0 it is gone.
    pub const THERE: u64 = 3;
    /// It is asked to go.
    pub const ASKED: u64 = 4;
}

/// What is written in the registers for each thing. The tables say them to the guest.
pub mod power {
    pub const SLEEP: u64 = 0;
    pub const RESTART: u64 = 2;
    /// The kind of sleep that is to be off, in its bits, and the one that begins it.
    pub const OFF: u8 = 5 << 2 | 1 << 5;
    pub const RESTART_VALUE: u8 = 0x42;
}

/// The most of each one.
const PLACES: u16 = 256;
const PROCESSORS: usize = 4096;

const THERE: u8 = 1;
const PUT: u8 = 2;
const ASKED: u8 = 4;
const GO: u8 = 8;
const BY_FIRMWARE: u8 = 16;

pub struct Ged {
    numbers: Vec<u64>,
    s: GedState,
}

impl Ged {
    fn tell(&self, cx: &mut Cx) {
        cx.set(leaves::EVENT, self.s.events != 0);
    }
    fn happens(&mut self, what: u32, cx: &mut Cx) {
        self.s.events |= what;
        self.tell(cx);
    }
    fn dimm(&mut self) -> Option<&mut Dimm> {
        self.s.memory.get_mut(usize::try_from(self.s.memory_chosen).ok()?)
    }
    fn processor(&mut self) -> Option<&mut Processor> {
        self.s.processors.get_mut(usize::try_from(self.s.chosen).ok()?)
    }

    fn memory_word(&mut self, at: u64) -> u32 {
        let Some(m) = self.dimm() else { return if at > 0x14 { u32::MAX } else { 0 } };
        match at {
            0 => m.at as u32,
            4 => (m.at >> 32) as u32,
            8 => m.len as u32,
            0xc => (m.len >> 32) as u32,
            0x10 => m.node,
            // Those that nobody has said are ones.
            _ => u32::MAX << 8 | u32::from((u8::from(m.there) * THERE) | (u8::from(m.put) * PUT) | (u8::from(m.asked) * ASKED)),
        }
    }
    fn memory_put(&mut self, at: u64, value: u32, cx: &mut Cx) {
        if at == 0 {
            self.s.memory_chosen = value;
            return;
        }
        let place = self.s.memory_chosen;
        let Some(m) = self.dimm() else { return };
        match at {
            4 => m.event = value,
            8 => m.status = value,
            0x14 => {
                let does = value as u8;
                m.put &= does & PUT == 0;
                m.asked &= does & ASKED == 0;
                if does & GO != 0 && m.there {
                    cx.send(leaves::MEMORY, 0, place.into());
                }
            }
            _ => {}
        }
    }

    fn processor_word(&mut self, at: u64) -> u32 {
        let (command, chosen) = (self.s.command, self.s.chosen);
        let number = self.numbers.get(chosen as usize).copied().unwrap_or(0);
        let Some(p) = self.processor() else { return 0 };
        match (at, command) {
            (0, command::NUMBER) => (number >> 32) as u32,
            (4, _) => ((u8::from(p.there) * THERE) | (u8::from(p.put) * PUT) | (u8::from(p.asked) * ASKED) | (u8::from(p.by_firmware) * BY_FIRMWARE)).into(),
            (8, command::NEXT) => chosen,
            (8, command::NUMBER) => number as u32,
            _ => 0,
        }
    }
    fn processor_put(&mut self, at: u64, value: u32, cx: &mut Cx) {
        if at == 0 {
            self.s.chosen = value;
            return;
        }
        let (chosen, command) = (self.s.chosen, self.s.command);
        let Some(p) = self.processor() else { return };
        match (at, command) {
            (4, _) => {
                let does = value as u8;
                if does & (PUT | ASKED) != 0 {
                    p.put &= does & PUT == 0;
                    p.asked &= does & ASKED == 0;
                } else if does & GO != 0 {
                    // The first one never goes.
                    if p.there && chosen != 0 {
                        p.by_firmware = false;
                        cx.send(leaves::PROCESSOR, 0, chosen.into());
                    }
                } else if does & BY_FIRMWARE != 0 {
                    p.by_firmware = !p.by_firmware;
                }
            }
            (5, _) => {
                self.s.command = value as u8;
                if self.s.command == command::NEXT {
                    let all = self.s.processors.len();
                    let first = chosen as usize;
                    let next = (first..all).chain(0..first).find(|n| self.s.processors[*n].put || self.s.processors[*n].asked);
                    self.s.chosen = next.unwrap_or(first) as u32;
                }
            }
            (8, command::EVENT) => p.event = value,
            (8, command::STATUS) => p.status = value,
            _ => {}
        }
    }
}
mod command {
    pub const NEXT: u8 = 0;
    pub const EVENT: u8 = 1;
    pub const STATUS: u8 = 2;
    pub const NUMBER: u8 = 3;
}

impl Device for Ged {
    const NAME: &'static str = "acpi-ged";
    type Setup = GedSetup;
    type State = GedState;
    // What there is in its places.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[Opt { name: "ged-event", kind: "number", about: "what can happen here: 1, memory; 2, the button to turn off; 8, processors" }];
    fn setup(options: &Options) -> Result<GedSetup, Refused> {
        let what: u32 = options.fitting("ged-event")?.unwrap_or(0);
        Ok(GedSetup { memory: if what & event::MEMORY != 0 { PLACES } else { 0 }, processors: if what & event::PROCESSOR != 0 { vec![(0, true)] } else { vec![] } })
    }
    fn new(setup: GedSetup) -> Result<Self, Refused> {
        if setup.memory > PLACES {
            return Err(Refused::new(format!("unsupported amount of memory slots: {}", setup.memory)));
        }
        if setup.processors.len() > PROCESSORS {
            return Err(Refused::new("there are too many places for processors"));
        }
        let none = Dimm { at: 0, len: 0, node: 0, there: false, put: false, asked: false, event: 0, status: 0 };
        let processors = setup.processors.iter().map(|(_, there)| Processor { there: *there, put: false, asked: false, by_firmware: false, event: 0, status: 0 }).collect();
        Ok(Ged { numbers: setup.processors.iter().map(|p| p.0).collect(), s: GedState { events: 0, pressed: false, memory_chosen: 0, memory: vec![none; setup.memory.into()], chosen: 0, command: 0, processors } })
    }
    fn shape(&self) -> Shape {
        let small = |name, size| Area::new(name, size);
        // One that has none of them has no registers for them: nobody puts those areas in a place.
        Shape {
            areas: vec![
                small("ged-evt", 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
                small("ged-regs", 3).accepts(Size::One, Size::One).works(Size::One, Size::One),
                small("acpi-mem-hotplug", 24),
                small("acpi-cpu-hotplug", 12),
            ],
            lines_in: [("button", enters::BUTTON), ("memory", enters::MEMORY), ("processor", enters::PROCESSOR)].map(|(name, first)| Lines { name, first, count: 1 }).into(),
            lines_out: [("sysbus-irq", leaves::EVENT), ("memory-out", leaves::MEMORY), ("processor-out", leaves::PROCESSOR)].map(|(name, first)| Lines { name, first, count: 1 }).into(),
        }
    }
    fn state(&mut self) -> &mut GedState {
        &mut self.s
    }
    fn check(&self, s: &GedState) -> Result<(), Refused> {
        if s.memory.len() == self.s.memory.len() && s.processors.len() == self.s.processors.len() { Ok(()) } else { Err(Refused::new("it is of a machine with another number of places")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        (self.s.events, self.s.pressed, self.s.memory_chosen, self.s.chosen, self.s.command) = (0, false, 0, 0, 0);
        // One that starts finds what there is by itself. What was asked to go is asked again.
        self.s.memory.iter_mut().for_each(|m| m.put = false);
        self.s.processors.iter_mut().for_each(|p| (p.put, p.by_firmware) = (false, false));
        if self.s.memory.iter().any(|m| m.asked) {
            self.s.events |= event::MEMORY;
        }
        if self.s.processors.iter().any(|p| p.asked) {
            self.s.events |= event::PROCESSOR;
        }
        self.tell(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let word = match place.area {
            area::EVENTS => {
                let events = std::mem::take(&mut self.s.events);
                self.tell(cx);
                return events.into();
            }
            area::REGISTERS => return 0,
            area::MEMORY => self.memory_word(place.at & !3),
            _ => self.processor_word(place.at & !3),
        };
        u64::from(word) >> (8 * (place.at & 3)) & size.mask()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match place.area {
            area::REGISTERS => match (place.at, value as u8) {
                (power::SLEEP, power::OFF) => cx.tell(Tell::PowerOff),
                (power::RESTART, power::RESTART_VALUE) => cx.tell(Tell::Restart),
                _ => {}
            },
            area::MEMORY => self.memory_put(place.at, value as u32, cx),
            area::PROCESSORS => self.processor_put(place.at, value as u32, cx),
            _ => {}
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line == enters::BUTTON && std::mem::replace(&mut self.s.pressed, high) != high && high {
            self.happens(event::BUTTON, cx);
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        let (place, what) = ((at & ((1 << said::PLACE) - 1)) as usize, at >> said::PLACE);
        match line {
            enters::MEMORY => {
                let Some(m) = self.s.memory.get_mut(place) else { return };
                match what {
                    said::AT => m.at = data,
                    said::LEN => m.len = data,
                    said::NODE => m.node = data as u32,
                    said::THERE if data == 0 => (m.at, m.len, m.node, m.there, m.put, m.asked) = (0, 0, 0, false, false, false),
                    said::THERE => (m.there, m.put) = (true, true),
                    said::ASKED => m.asked = m.there,
                    _ => return,
                }
                if what == said::THERE && data != 0 || what == said::ASKED {
                    self.happens(event::MEMORY, cx);
                }
            }
            enters::PROCESSOR => {
                let Some(p) = self.s.processors.get_mut(place) else { return };
                match what {
                    said::THERE if data == 0 => return (p.there, p.put, p.asked, p.by_firmware) = (false, false, false, false),
                    said::THERE => (p.there, p.put) = (true, true),
                    said::ASKED => p.asked = p.there,
                    _ => return,
                }
                self.happens(event::PROCESSOR, cx);
            }
            _ => {}
        }
    }
}
