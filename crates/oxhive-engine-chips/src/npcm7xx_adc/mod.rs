// Spec: docs/engine-specs/arm-npcm.md
//! It says how high the voltage of one of eight inputs is, in 1024 parts of a reference. What is at the inputs is said from outside, in microvolts.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Converter>();

const INPUTS: usize = 8;
/// The area of what is asked for by name: the inputs, and then the reference from outside. Eight bytes each.
pub const BY_NAME: u16 = 1;
/// How quick it goes is said here: `data`, in Hz.
pub const FREQUENCY: u16 = 0;
const STEPS: u64 = 1024;
/// How many of its cycles one takes.
const CYCLES: u64 = 20;
const NEW: u32 = 0x000c_0001;

const INTERRUPT: u32 = 1 << 21;
const INNER: u32 = 1 << 19;
const DONE: u32 = 1 << 18;
const ON: u32 = 1 << 17;
const RESET: u32 = 1 << 16;
const CONVERTS: u32 = 1 << 13;

state! {
    pub struct ConverterState: "npcm7xx-adc", version 1 {
        control: u32,
        data: u32,
        /// When the one that is going ends.
        ends: Option<Ns>,
        /// In microvolts.
        inputs: [u32; 8],
        reference: u32,
        /// In Hz.
        frequency: u32,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The reference that it has inside, in microvolts.
    pub inner: u32,
    /// Until somebody says another one.
    pub frequency: u32,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { inner: 2_000_000, frequency: 781_250 }
    }
}
impl Setup {
    /// What it reads with so many microvolts by the reference that it has inside.
    pub fn reads(&self, input: u32) -> u16 {
        value(input, self.inner)
    }
}
fn value(input: u32, reference: u32) -> u16 {
    (u64::from(input) * STEPS).checked_div(reference.into()).map_or(STEPS - 1, |v| v.min(STEPS - 1)) as u16
}

pub struct Converter {
    setup: Setup,
    s: ConverterState,
}

impl Converter {
    fn hold(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.control & (DONE | INTERRUPT) == DONE | INTERRUPT);
        cx.wake(0, self.s.ends);
    }
    fn begin(&mut self, now: Ns) {
        let input = self.s.control >> 24 & 0xf;
        let divider = 2 * (u64::from(self.s.control >> 1 & 0xff) + 1);
        // One without an input, or without a clock, never ends.
        let takes = (CYCLES * divider * Ns::SECOND).checked_div(self.s.frequency.into());
        self.s.ends = takes.filter(|_| input < INPUTS as u32).map(|ns| now.after(ns));
    }
}

impl Device for Converter {
    const NAME: &'static str = "npcm7xx-adc";
    type Setup = Setup;
    type State = ConverterState;
    /// What there is at its inputs, and how quick it goes.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "iref", kind: "number", about: "the reference that it has inside, in microvolts" },
        Opt { name: "frequency", kind: "number", about: "how quick it goes at the start, in Hz" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let usual = Setup::default();
        Ok(Setup { inner: options.fitting("iref")?.unwrap_or(usual.inner), frequency: options.fitting("frequency")?.unwrap_or(usual.frequency) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Converter { s: ConverterState { control: NEW, data: 0, ends: None, inputs: [0; INPUTS], reference: 0, frequency: setup.frequency }, setup })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![
                Area::new("npcm7xx-adc", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
                Area::new("by-name", 8 * (INPUTS as u64 + 1)).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight),
            ],
            lines_in: vec![Lines { name: "clock", first: FREQUENCY, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut ConverterState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        (self.s.control, self.s.data, self.s.ends) = (NEW, 0, None);
        self.hold(cx);
    }
    fn message(&mut self, _line: u16, _at: u64, hertz: u64, cx: &mut Cx) {
        let hertz = hertz.min(u32::MAX.into()) as u32;
        if std::mem::replace(&mut self.s.frequency, hertz) != hertz && self.s.control & CONVERTS != 0 {
            let now = cx.now();
            self.begin(now);
            self.hold(cx);
        }
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        match (place.area, place.at) {
            (BY_NAME, at) => self.s.inputs.get((at / 8) as usize).copied().unwrap_or(self.s.reference),
            (_, 0) => self.s.control,
            (_, 4) => self.s.data,
            _ => 0,
        }
        .into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if place.area == BY_NAME {
            let value = value.min(u32::MAX.into()) as u32;
            *self.s.inputs.get_mut((place.at / 8) as usize).unwrap_or(&mut self.s.reference) = value;
            return;
        }
        if place.at != 0 {
            return;
        }
        let (old, value) = (self.s.control, value as u32);
        if old & RESET != 0 && value & RESET == 0 {
            // It comes out of its reset.
            return self.reset(Reset::Bus, cx);
        }
        self.s.control = value & !DONE | old & DONE & !value;
        let goes = |c: u32| c & (ON | CONVERTS) == ON | CONVERTS;
        if !goes(value) {
            self.s.ends = None;
        } else if !goes(old) {
            let now = cx.now();
            self.begin(now);
        }
        self.hold(cx);
    }

    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        let input = self.s.inputs.get((self.s.control >> 24 & 0xf) as usize).copied().unwrap_or(0);
        self.s.data = value(input, if self.s.control & INNER != 0 { self.setup.inner } else { self.s.reference }).into();
        self.s.ends = None;
        self.s.control &= !CONVERTS;
        if self.s.control & INTERRUPT != 0 {
            self.s.control |= DONE;
        }
        self.hold(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Converter>(&Setup::default());
        trial::laws::<Converter>(&Setup { inner: 0, frequency: 1 });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Converter>(&Setup::default(), &[include_str!("states/1.hex")]);
    }

    struct Chip {
        machine: Arc<Machine>,
        slot: Arc<Slot>,
        door: Door,
    }
    fn chip() -> Chip {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("adc", Made::of::<Converter>(Setup::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.place(&slot, BY_NAME, Some((Space::MEMORY, 0x10000)));
        machine.reset_all(Reset::On);
        machine.clock.start();
        Chip { door: machine.door(), machine, slot }
    }
    impl Chip {
        fn set(&mut self, value: u32) {
            self.door.write(Space::MEMORY, 0, &value.to_le_bytes());
        }
        fn get(&mut self, at: u64) -> u32 {
            let mut b = [0xee; 4];
            self.door.read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        }
        fn by_name(&mut self, n: u64, value: u64) {
            self.door.write(Space::MEMORY, 0x10000 + 8 * n, &value.to_le_bytes());
        }
        fn go(&self, ns: u64) {
            self.machine.step(self.machine.clock.now().after(ns)).unwrap();
        }
    }
    /// With the divider by 4: 20 cycles of 5.12 us.
    const TAKES: u64 = 102_400;

    #[test]
    fn it_converts_in_its_time() {
        let mut c = chip();
        assert_eq!((c.get(0), c.get(4)), (NEW, 0));
        for (n, input, inner, reads) in [(0, 500_000, true, 256), (3, 1_500_000, true, 768), (7, 9_000_000, true, 1023), (2, 1_000_000, false, 341)] {
            c.by_name(n, input);
            c.by_name(8, 3_000_000);
            let how = (n as u32) << 24 | ON | 2 | if inner { INNER } else { 0 };
            c.set(how | CONVERTS | DONE);
            c.go(TAKES - 1);
            assert_eq!(c.get(0), how | CONVERTS);
            c.go(1);
            assert_eq!((c.get(0), c.get(4)), (how, reads));
        }
    }

    #[test]
    fn it_interrupts_only_if_it_is_asked_for() {
        let mut c = chip();
        c.set(INTERRUPT | INNER | DONE | ON | CONVERTS | 2);
        c.go(TAKES);
        assert_eq!((c.get(0), c.slot.holds().0[0]), (INTERRUPT | INNER | DONE | ON | 2, true));
        c.set(INTERRUPT | INNER | DONE | ON | 2);
        assert_eq!((c.get(0), c.slot.holds().0[0]), (INTERRUPT | INNER | ON | 2, false));
        // An input that there is not, a reference of nothing, and one that is turned off on the way.
        c.set(9 << 24 | ON | CONVERTS);
        c.go(Ns::SECOND);
        assert_eq!(c.get(0) & CONVERTS, CONVERTS);
        c.set(ON);
        c.set(ON | CONVERTS);
        c.go(Ns::SECOND);
        assert_eq!((c.get(0), c.get(4)), (ON, 1023));
        c.set(ON | CONVERTS);
        c.set(0);
        assert_eq!(c.machine.next_due(), None);
        // Out of its reset it is as new.
        c.set(RESET | ON);
        c.set(ON);
        assert_eq!((c.get(0), c.get(4)), (NEW, 0));
    }
}
