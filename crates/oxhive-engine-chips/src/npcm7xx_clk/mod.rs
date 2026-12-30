// Spec: docs/engine-specs/arm-npcm.md
//! Where the clocks of an NPCM7xx come from: an oscillator of 25 MHz, four that multiply it, and what chooses and divides them. The devices that count by one of them are told how quick it is each time that it changes.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Clocks>();

const REGISTERS: usize = 0x70 / 4;

const SOURCES: usize = 0x04 / 4;
const DIVIDERS: usize = 0x08 / 4;
const RESETS: usize = 0x14 / 4;
const DIVIDERS_2: usize = 0x2c / 4;
/// Of the first of the three watchdogs, whether it may reset the machine.
const DOGS: usize = 0x38 / 4;
const SECONDS: usize = 0x68 / 4;
const COUNTER: usize = 0x6c / 4;
/// Those that multiply: the first three and that of the graphics.
const MULTIPLIERS: [usize; 4] = [0x0c / 4, 0x10 / 4, 0x54 / 4, 0x60 / 4];
const LOCKED: u32 = 1 << 31;
const LOST: u32 = 1 << 30;
const OFF: u32 = 1 << 12;

const NEW: [u32; REGISTERS] = {
    let mut r = [0; REGISTERS];
    r[0] = u32::MAX;
    r[SOURCES] = 0x004a_aaaa;
    r[DIVIDERS] = 0x5413_f855;
    r[MULTIPLIERS[0]] = 0x8022_2101;
    r[MULTIPLIERS[1]] = 0x8020_2101;
    r[0x20 / 4] = 0x1000;
    r[0x24 / 4] = 0x8000_0000;
    r[0x28 / 4] = u32::MAX;
    r[DIVIDERS_2] = 0xaa4f_8f9f;
    r[0x30 / 4] = u32::MAX;
    r[0x34 / 4] = 0x0300_0000;
    r[DOGS] = u32::MAX;
    r[DOGS + 1] = u32::MAX;
    r[DOGS + 2] = u32::MAX;
    r[0x44 / 4] = 3;
    r[MULTIPLIERS[2]] = 0x80c0_2105;
    r[0x5c / 4] = 0x0400_0003;
    r[MULTIPLIERS[3]] = 0x8122_8606;
    r[0x64 / 4] = 0xc8;
    r
};

/// The lines by which it says how quick each clock is: `data`, in Hz.
pub const TIMERS: u16 = 0;
pub const CONVERTER: u16 = 1;
/// Of the bus of the outputs of pulses.
pub const PULSES: u16 = 2;
/// Of the bus of those that measure the fans.
pub const FANS: u16 = 3;
const CLOCKS: usize = 4;

state! {
    pub struct ClocksState: "npcm7xx-clk", version 1 {
        registers: [u32; 28],
        /// When it was last reset.
        since: Ns,
        /// What has been said of each clock.
        said: [u32; 4],
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The oscillator, in Hz.
    pub reference: u32,
}
pub struct Clocks {
    setup: Setup,
    s: ClocksState,
}

impl Clocks {
    fn multiplied(&self, n: usize) -> u64 {
        let r = self.s.registers[MULTIPLIERS[n]];
        if r & OFF != 0 {
            return 0;
        }
        let field = |at: u32, bits: u32| u64::from(r >> at & ((1 << bits) - 1));
        (u64::from(self.setup.reference) * field(16, 12)).checked_div(field(0, 6) * field(8, 3) * field(13, 3)).unwrap_or(0)
    }
    /// The four clocks that somebody counts by.
    fn frequencies(&self) -> [u32; CLOCKS] {
        let (reference, one, half) = (u64::from(self.setup.reference), self.multiplied(0), self.multiplied(1) / 2);
        let source = |at: u32| self.s.registers[SOURCES] >> at & 3;
        let processor = [one, half, reference, reference][source(0) as usize];
        let timers = [one, half, reference, self.multiplied(2) / 2][source(14) as usize];
        let (d, d2) = (self.s.registers[DIVIDERS], self.s.registers[DIVIDERS_2]);
        // Some are divided by one more than their field, and some by two to their field.
        let timers = timers / u64::from((d >> 21 & 31) + 1);
        let bus = (processor >> (d & 1)) / u64::from((d >> 26 & 3) + 1);
        [timers, timers >> (d >> 28 & 7), bus >> (d2 >> 28 & 3), bus >> (d2 >> 30)].map(|f| f.min(u32::MAX.into()) as u32)
    }
    fn say(&mut self, all: bool, cx: &mut Cx) {
        let now = self.frequencies();
        for (line, (said, now)) in (0..).zip(self.s.said.iter_mut().zip(now)) {
            if all || *said != now {
                *said = now;
                cx.send(line, 0, now.into());
            }
        }
    }
}

impl Device for Clocks {
    const NAME: &'static str = "npcm7xx-clk";
    type Setup = Setup;
    type State = ClocksState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "reference", kind: "number", about: "how quick its oscillator is, in Hz" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { reference: options.fitting("reference")?.unwrap_or(25_000_000) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let mut c = Clocks { setup, s: ClocksState { registers: NEW, since: Ns(0), said: [0; CLOCKS] } };
        c.s.said = c.frequencies();
        Ok(c)
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("npcm-clk", REGISTERS as u64 * 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![Lines { name: "npcm7xx-clk-watchdog-reset-gpio-in", first: 0, count: 3 }],
            lines_out: vec![Lines { name: "clocks", first: 0, count: CLOCKS as u16 }],
        }
    }
    fn state(&mut self) -> &mut ClocksState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s.registers = NEW;
        self.s.since = cx.now();
        self.say(true, cx);
    }

    /// A watchdog wants the machine to begin again.
    fn line(&mut self, dog: u16, high: bool, cx: &mut Cx) {
        let Some(may) = self.s.registers.get(DOGS + usize::from(dog)).filter(|_| high && dog < 3) else { return };
        cx.tell(if may & 1 != 0 { Tell::Watchdog } else { Tell::Said(format!("npcm7xx-clk: watchdog {dog} has ended, and the guest does not let it reset the machine").into()) });
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        match place.at as usize / 4 {
            RESETS => 0,
            SECONDS => cx.now().since(self.s.since) / Ns::SECOND,
            // It counts 25 MHz by sixteens, and begins again each second.
            COUNTER => cx.now().since(self.s.since) % Ns::SECOND / 640 * 16,
            n => self.s.registers.get(n).copied().unwrap_or(0).into(),
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (n, value) = (place.at as usize / 4, value as u32);
        let Some(r) = self.s.registers.get_mut(n) else { return };
        match n {
            RESETS => cx.tell(Tell::Said("npcm7xx-clk: resets by software are not done".into())),
            COUNTER => {}
            // The seconds go on from what is written.
            SECONDS => {
                let now = cx.now();
                self.s.since = Ns(now.0.saturating_sub(u64::from(value) * Ns::SECOND));
            }
            _ if MULTIPLIERS.contains(&n) => {
                let was = *r & LOCKED != 0;
                *r = value & !(LOCKED | LOST) | if value & OFF == 0 { LOCKED } else if was { LOST } else { *r & LOST };
            }
            _ => *r = value,
        }
        self.say(false, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const SETUP: Setup = Setup { reference: 25_000_000 };

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Clocks>(&SETUP);
        trial::laws::<Clocks>(&Setup { reference: u32::MAX });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Clocks>(&SETUP, &[include_str!("states/1.hex")]);
    }

    struct Heard(Mutex<Vec<(u16, u64)>>);
    impl Sink for Heard {
        fn line(&self, _line: u16, _high: bool) {}
        fn message(&self, line: u16, _at: u64, data: u64) -> bool {
            self.0.lock().unwrap().push((line, data));
            true
        }
    }
    fn chip() -> (Arc<Machine>, Arc<Slot>) {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("clk", Made::of::<Clocks>(SETUP).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        (machine, slot)
    }

    #[test]
    fn it_tells_how_quick_each_clock_is() {
        let (machine, slot) = chip();
        let heard = Arc::new(Heard(Mutex::new(Vec::new())));
        machine.watch_out(&slot, 0, 4, heard.clone());
        machine.reset_all(Reset::On);
        machine.clock.start();
        let heard = || std::mem::take(&mut *heard.0.lock().unwrap());
        // All from the oscillator.
        assert_eq!(heard(), [(TIMERS, 25_000_000), (CONVERTER, 781_250), (PULSES, 1_562_500), (FANS, 1_562_500)]);
        let mut door = machine.door();
        let mut set = |at, value: u32| door.write(Space::MEMORY, at, &value.to_le_bytes());
        // The timers from the first one that multiplies, 25 MHz by 34; and turned off, that is nothing.
        set(4, 0x004a_2aaa);
        assert_eq!(heard(), [(TIMERS, 850_000_000), (CONVERTER, 26_562_500)]);
        set(0x0c, 0x0022_3101);
        assert_eq!(heard(), [(TIMERS, 0), (CONVERTER, 0)]);
        // Another divider of a bus, once.
        set(0x2c, 0x8a4f_8f9f);
        set(0x2c, 0x8a4f_8f9f);
        assert_eq!(heard(), [(PULSES, 6_250_000)]);
        machine.step(Ns(3 * Ns::SECOND + 1_300)).unwrap();
        let get = |at| {
            let mut b = [0xee; 4];
            machine.door().read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        };
        assert_eq!([0x0c, 0x10, 0x14, 0x68, 0x6c].map(get), [0x4022_3101, 0x8020_2101, 0, 3, 32]);
        machine.door().write(Space::MEMORY, 0x0c, &0x0022_2101_u32.to_le_bytes());
        assert_eq!(heard(), [(TIMERS, 850_000_000), (CONVERTER, 26_562_500)]);
    }

    #[test]
    fn a_watchdog_resets_only_with_leave() {
        let (machine, slot) = chip();
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = told.clone();
        machine.listen(Box::new(move |_, what| to.lock().unwrap().push(matches!(what, Tell::Watchdog))));
        machine.reset_all(Reset::On);
        machine.door().write(Space::MEMORY, 0x3c, &[0; 4]);
        for dog in 0..3 {
            machine.set_line(&slot, dog, true);
            machine.set_line(&slot, dog, false);
        }
        assert_eq!(*told.lock().unwrap(), [true, false, true]);
    }
}
