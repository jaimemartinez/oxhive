// Spec: docs/engine-specs/loongarch-virt.md, loongarch-virt-more.md
// Public: Loongson 3A5000/3B5000 Processor Reference Manual, volume 1, chapter 11 (extended interrupts); drivers/irqchip documentation of Linux, "loongson,ls2k2000-eiointc"
//! The extended interrupt controller of a LoongArch: 256 inputs, and for each one the processor that it goes to and by which of its outputs. And, in the same space of the processors, the registers that say what the machine is, one of which turns it on.
//!
//! A reset leaves it as a new one. (The original only forgets its configuration: what stays there of before is of nobody, and could interrupt a guest that has not asked for anything yet.)
use crate::loongarch_ipi::{IpiSetup, Other, iocsr};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Extioi>();

state! {
    pub struct ExtioiState: "loongarch.extioi", version 1 {
        bounce: [u32; 8],
        node_type: [u32; 8],
        enable: [u32; 8],
        /// How each input is.
        level: [u32; 8],
        /// Those that a message asked for while they were off.
        waits: [u32; 8],
        /// For each 32 inputs, a byte that says the output.
        outputs: [u32; 2],
        /// For each input, a byte that says the processor.
        processors: [u32; 64],
        /// Eight for each processor.
        pending: Vec<u32>,
        config: u32,
    }
}

#[derive(Clone, Debug)]
pub struct ExtioiSetup {
    /// The numbers of the processors, the lowest first.
    pub numbers: Vec<u32>,
    /// It has the registers of a controller of a virtual machine, by which more than four processors can be said.
    pub extension: bool,
    /// The kernel looks after the interrupts.
    pub kernel: bool,
}

pub const INPUTS: u16 = 256;
/// The outputs that each processor has.
pub const OUTPUTS: u16 = 8;
/// The line in by which the messages of devices come: `data` is the input.
pub const MESSAGES: u16 = INPUTS;
/// The line in by which `Ipi` says what a processor writes to another one.
pub const OTHERS: u16 = INPUTS + 1;

/// Where the areas of each processor are: those of the first kind for all the processors, then those of the second one.
pub mod areas {
    /// What the machine is.
    pub const ABOUT: u32 = 0;
    pub const REGISTERS: u32 = 0x1400;
    pub const EXTENSION: u32 = 0x4000_0000;
    pub const ALL: [(u32, u64); 3] = [(ABOUT, 0x428), (REGISTERS, 0x900), (EXTENSION, 8)];
}

mod about {
    pub const VERSION: u32 = 0;
    pub const FEATURES: u32 = 8;
    pub const MAKER: u32 = 0x10;
    pub const MODEL: u32 = 0x20;
    pub const CONTROL: u32 = 0x420;

    pub const MESSAGES: u64 = 1 << 2;
    pub const EXTENDED: u64 = 1 << 3;
    pub const BETWEEN: u64 = 1 << 4;
    pub const OF_KVM: u64 = 1 << 11;
    /// In `CONTROL`.
    pub const ON: u64 = 1 << 48;
}
mod reg {
    pub const NODE_TYPE: u32 = 0x14a0;
    pub const OUTPUTS: u32 = 0x14c0;
    pub const ENABLE: u32 = 0x1600;
    pub const BOUNCE: u32 = 0x1680;
    pub const PENDING: u32 = 0x1800;
    pub const PROCESSORS: u32 = 0x1c00;
}
/// The bits of the features and of the configuration.
pub mod config {
    pub const EXTENSION: u32 = 1;
    pub const ON: u32 = 1 << 1;
    /// The byte of an input is the number of the processor, and not a bit for each one.
    pub const NUMBERS: u32 = 1 << 3;
    pub const ALL: u32 = EXTENSION | ON | NUMBERS;
}

const WORDS: usize = 8;

enum Reg {
    NodeType(usize),
    Outputs(usize),
    Enable(usize),
    Bounce(usize),
    Pending(usize),
    Processors(usize),
}

fn register(address: u32) -> Option<Reg> {
    let of = |from: u32, words: u32| address.checked_sub(from).map(|a| a / 4).filter(|n| *n < words).map(|n| n as usize);
    of(reg::NODE_TYPE, 8).map(Reg::NodeType)
        .or_else(|| of(reg::OUTPUTS, 2).map(Reg::Outputs))
        .or_else(|| of(reg::ENABLE, 8).map(Reg::Enable))
        .or_else(|| of(reg::BOUNCE, 8).map(Reg::Bounce))
        .or_else(|| of(reg::PENDING, 8).map(Reg::Pending))
        .or_else(|| of(reg::PROCESSORS, 64).map(Reg::Processors))
}

pub struct Extioi {
    setup: ExtioiSetup,
    s: ExtioiState,
}

impl Extioi {
    fn new_state(processors: usize) -> ExtioiState {
        let none = [0; 8];
        ExtioiState { bounce: none, node_type: none, enable: none, level: none, waits: none, outputs: [0; 2], processors: [0; 64], pending: vec![0; processors * WORDS], config: 0 }
    }
    /// Which processor a byte says, by its place in the list, if there is one.
    fn who(&self, byte: u8) -> Option<usize> {
        let number = match byte {
            _ if self.s.config & config::NUMBERS != 0 => byte.into(),
            b if b & 0xf == 0 => 0,
            b => b.trailing_zeros(),
        };
        self.setup.numbers.binary_search(&number).ok()
    }
    /// The one of an input. One that said another way of writing the numbers may be of nobody now: it goes to the first one, and is not lost.
    fn owner(&self, input: usize) -> usize {
        self.who((self.s.processors[input / 4] >> (8 * (input % 4))) as u8).unwrap_or(0)
    }
    fn output(&self, word: usize) -> u16 {
        let byte = self.s.outputs[word / 4] >> (8 * (word % 4)) & 0xff;
        // Zero has 32 of them.
        match byte.trailing_zeros() {
            n @ 0..4 => n as u16,
            _ => 0,
        }
    }
    fn tell(&self, processor: usize, cx: &mut Cx) {
        let pending = &self.s.pending[processor * WORDS..][..WORDS];
        let high = pending.iter().enumerate().filter(|(_, w)| **w != 0).fold(0u8, |all, (n, _)| all | 1 << self.output(n));
        (0..OUTPUTS).for_each(|n| cx.set(processor as u16 * OUTPUTS + n, high >> n & 1 != 0));
    }
    fn tell_all(&self, cx: &mut Cx) {
        (0..self.setup.numbers.len()).for_each(|p| self.tell(p, cx));
    }
    /// An input that asks, if it is on.
    fn asks(&mut self, input: usize, cx: &mut Cx) {
        let (word, bit) = (input / 32, 1 << (input % 32));
        if self.s.enable[word] & bit != 0 {
            let owner = self.owner(input);
            self.s.pending[owner * WORDS + word] |= bit;
            self.tell(owner, cx);
        }
    }
    /// Changes who some inputs go to, and what waits goes with them.
    fn give(&mut self, inputs: std::ops::Range<usize>, change: impl FnOnce(&mut Self), cx: &mut Cx) {
        let mut before = [0u16; INPUTS as usize];
        inputs.clone().for_each(|n| before[n] = self.owner(n) as u16);
        change(self);
        for n in inputs {
            let (from, to) = (usize::from(before[n]), self.owner(n));
            let (word, bit) = (n / 32, 1 << (n % 32));
            if from != to && self.s.pending[from * WORDS + word] & bit != 0 {
                self.s.pending[from * WORDS + word] &= !bit;
                self.s.pending[to * WORDS + word] |= bit;
            }
        }
        self.tell_all(cx);
    }

    fn get(&self, processor: usize, address: u32) -> u32 {
        match register(address) {
            Some(Reg::NodeType(n)) => self.s.node_type[n],
            Some(Reg::Outputs(n)) => self.s.outputs[n],
            Some(Reg::Enable(n)) => self.s.enable[n],
            Some(Reg::Bounce(n)) => self.s.bounce[n],
            Some(Reg::Pending(n)) => self.s.pending[processor * WORDS + n],
            Some(Reg::Processors(n)) => self.s.processors[n],
            None => 0,
        }
    }
    fn put(&mut self, processor: usize, address: u32, value: u32, cx: &mut Cx) {
        match register(address) {
            Some(Reg::NodeType(n)) => self.s.node_type[n] = value,
            Some(Reg::Bounce(n)) => self.s.bounce[n] = value,
            Some(Reg::Outputs(n)) => {
                self.s.outputs[n] = value;
                self.tell_all(cx);
            }
            Some(Reg::Enable(n)) => {
                let on = value & !self.s.enable[n];
                self.s.enable[n] = value;
                self.s.pending.iter_mut().skip(n).step_by(WORDS).for_each(|p| *p &= value);
                let mut up = on & (self.s.level[n] | self.s.waits[n]);
                self.s.waits[n] &= !on;
                while up != 0 {
                    self.asks(n * 32 + up.trailing_zeros() as usize, cx);
                    up &= up - 1;
                }
                self.tell_all(cx);
            }
            Some(Reg::Pending(n)) => {
                self.s.pending[processor * WORDS + n] &= !value;
                self.tell(processor, cx);
            }
            Some(Reg::Processors(n)) => self.give(4 * n..4 * n + 4, |me| {
                // A processor that there is not changes nothing.
                for byte in 0..4 {
                    if me.who((value >> (8 * byte)) as u8).is_some() {
                        let bits = 0xff << (8 * byte);
                        me.s.processors[n] = me.s.processors[n] & !bits | value & bits;
                    }
                }
            }, cx),
            None => {}
        }
    }

    fn about(&self, address: u32) -> u64 {
        match address {
            about::VERSION => 0x11,
            about::FEATURES => about::MESSAGES | about::EXTENDED | about::BETWEEN | if self.setup.kernel { about::OF_KVM } else { 0 },
            about::MAKER => u64::from_le_bytes(*b"Loongson"),
            about::MODEL => u64::from_le_bytes(*b"3A5000\0\0"),
            about::CONTROL if !self.setup.extension || self.s.config & config::ON != 0 => about::ON,
            _ => 0,
        }
    }
    fn configure(&mut self, value: u32, cx: &mut Cx) {
        self.give(0..INPUTS.into(), |me| me.s.config = value & config::ALL, cx);
    }
}

impl Device for Extioi {
    const NAME: &'static str = "loongarch.extioi";
    type Setup = ExtioiSetup;
    type State = ExtioiState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "num-cpu", kind: "number", about: "how many processors" },
        Opt { name: "has-virtualization-extension", kind: "yes", about: "more than four processors can be said" },
    ];
    fn setup(options: &Options) -> Result<ExtioiSetup, Refused> {
        let many: u32 = options.fitting("num-cpu")?.unwrap_or(1);
        if many > iocsr::NUMBERS {
            return Err(Refused::new("num-cpu: there are too many"));
        }
        Ok(ExtioiSetup { numbers: (0..many).collect(), extension: options.yes("has-virtualization-extension")?.unwrap_or(false), kernel: false })
    }
    fn new(setup: ExtioiSetup) -> Result<Self, Refused> {
        // A byte says one of 256.
        if !IpiSetup::good(&setup.numbers) || setup.numbers.len() > 256 {
            return Err(Refused::new("those are not numbers of processors"));
        }
        Ok(Extioi { s: Extioi::new_state(setup.numbers.len()), setup })
    }
    fn shape(&self) -> Shape {
        let many = self.setup.numbers.len();
        let kinds = &areas::ALL[..if self.setup.extension { 3 } else { 2 }];
        let names = ["loongarch_iocsr_misc", "loongarch_extioi", "loongarch_extioi_virt"];
        let area = |(name, (_, size)): (&'static str, &(u32, u64))| Area::new(name, *size).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight);
        Shape {
            areas: names.into_iter().zip(kinds).flat_map(|one| std::iter::repeat_n(area(one), many)).collect(),
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: INPUTS }, Lines { name: "messages", first: MESSAGES, count: 1 }, Lines { name: "others", first: OTHERS, count: 1 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: many as u16 * OUTPUTS }],
        }
    }
    fn state(&mut self) -> &mut ExtioiState {
        &mut self.s
    }
    fn check(&self, s: &ExtioiState) -> Result<(), Refused> {
        let config = if self.setup.extension { config::ALL } else { 0 };
        if s.pending.len() != self.setup.numbers.len() * WORDS || s.config & !config != 0 {
            return Err(Refused::new("it is of another number of processors, or of another controller"));
        }
        if s.pending.iter().enumerate().any(|(n, p)| p & !s.enable[n % WORDS] != 0) {
            return Err(Refused::new("an input that is off asks"));
        }
        if s.waits.iter().zip(&s.enable).any(|(w, e)| w & e != 0) {
            return Err(Refused::new("an input that is on waits to be so"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell_all(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = Extioi::new_state(self.setup.numbers.len());
        self.tell_all(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        let many = self.setup.numbers.len();
        let (kind, processor) = (usize::from(place.area) / many, usize::from(place.area) % many);
        let address = place.at as u32;
        match kind {
            0 => self.about(address & !7) >> (8 * (address & 7)) & size.mask(),
            1 => {
                let low = u64::from(self.get(processor, areas::REGISTERS + address));
                if size == Size::Eight { low | u64::from(self.get(processor, areas::REGISTERS + address + 4)) << 32 } else { low }
            }
            _ => {
                let both = u64::from(self.s.config) << 32 | u64::from(config::ALL);
                both >> (8 * (address & 7)) & size.mask()
            }
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let many = self.setup.numbers.len();
        let (kind, processor) = (usize::from(place.area) / many, usize::from(place.area) % many);
        let address = place.at as u32;
        match kind {
            0 => {
                // The bits of that register that this access has.
                let (value, has) = (value << (8 * (address & 7)), size.mask() << (8 * (address & 7)));
                if self.setup.extension && address & !7 == about::CONTROL && has & about::ON != 0 {
                    let on = if value & about::ON != 0 { config::ON } else { 0 };
                    self.configure(self.s.config & !config::ON | on, cx);
                }
            }
            1 => {
                self.put(processor, areas::REGISTERS + address, value as u32, cx);
                if size == Size::Eight {
                    self.put(processor, areas::REGISTERS + address + 4, (value >> 32) as u32, cx);
                }
            }
            _ => {
                // The features are not written. While it is on, it can only be put to 0.
                let config = if size == Size::Eight { (value >> 32) as u32 } else { value as u32 };
                if (address == 4 || size == Size::Eight) && (self.s.config & config::ON == 0 || config == 0) {
                    self.configure(config, cx);
                }
            }
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let n = usize::from(line);
        let (word, bit) = (n / 32, 1 << (n % 32));
        let Some(level) = self.s.level.get_mut(word) else { return };
        if (*level & bit != 0) == high {
            return;
        }
        *level ^= bit;
        if high {
            self.asks(n, cx);
        } else {
            let owner = self.owner(n);
            self.s.pending[owner * WORDS + word] &= !bit;
            self.tell(owner, cx);
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        match line {
            MESSAGES if data < INPUTS.into() => {
                let (word, bit) = (data as usize / 32, 1 << (data % 32));
                self.s.waits[word] |= bit & !self.s.enable[word];
                self.asks(data as usize, cx);
            }
            OTHERS => {
                let o = Other::of(at, data);
                let Ok(n) = self.setup.numbers.binary_search(&o.number) else { return };
                if register(o.address).is_some() {
                    let old = if matches!(register(o.address), Some(Reg::Pending(_))) { 0 } else { self.get(n, o.address) };
                    self.put(n, o.address, old & o.keeps | o.value & !o.keeps, cx);
                }
            }
            _ => {}
        }
    }
}
