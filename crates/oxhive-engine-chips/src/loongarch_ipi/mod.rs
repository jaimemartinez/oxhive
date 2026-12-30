// Spec: docs/engine-specs/loongarch-virt.md
// Public: Loongson 3A5000/3B5000 Processor Reference Manual, volume 1, chapter 10 (interrupts between processors)
//! What the processors of a LoongArch say to each other: for each one 32 bits that interrupt it and four boxes of 64 bits, that the others write.
//!
//! Its registers are not in memory but in a space of the processors (IOCSR), where each access is of one of them: [`iocsr`] says where the board puts what each one sees.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ipi>();

/// What each processor reaches with `iocsrrd` and `iocsrwr`.
pub mod iocsr {
    use oxhive_engine_base::Space;
    pub const SPACE: Space = Space(4);
    /// Where an address of the processor with that number is in that space.
    pub const fn at(number: u32, address: u32) -> u64 {
        (number as u64) << 32 | address as u64
    }
    /// The number of a processor is written in ten bits.
    pub const NUMBERS: u32 = 1 << 10;
}

state! {
    pub struct IpiState: "loongarch_ipi", version 1 {
        /// One for each processor.
        status: Vec<u32>,
        enable: Vec<u32>,
        /// Eight for each one: the low half of a box, and then the high one.
        boxes: Vec<u32>,
    }
}

/// The numbers of the processors, the lowest first. Its areas and its lines are in this order.
#[derive(Clone, Debug)]
pub struct IpiSetup(pub Vec<u32>);

impl IpiSetup {
    /// Whether they are numbers that a processor can have, each one of one of them.
    pub(crate) fn good(numbers: &[u32]) -> bool {
        !numbers.is_empty() && numbers.windows(2).all(|w| w[0] < w[1]) && numbers.iter().all(|n| *n < iocsr::NUMBERS)
    }
}

/// Where its registers are for each processor.
pub const BASE: u32 = 0x1000;
const LEN: u32 = 0x160;
const HALVES: usize = 8;

mod reg {
    pub const STATUS: u32 = 0x1000;
    pub const ENABLE: u32 = 0x1004;
    pub const SET: u32 = 0x1008;
    pub const CLEAR: u32 = 0x100c;
    pub const BOXES: u32 = 0x1020;
    pub const BOXES_END: u32 = 0x1040;
    pub const SEND: u32 = 0x1040;
    pub const SEND_BOX: u32 = 0x1048;
    pub const SEND_ANY: u32 = 0x1158;
}

/// What it says by its last line, `others`: a processor writes a register of another one, and it is not of here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Other {
    pub number: u32,
    /// Below 65536, and a multiple of 4.
    pub address: u32,
    /// The bits that stay as they were.
    pub keeps: u32,
    pub value: u32,
}
impl Other {
    fn at(self) -> u64 {
        iocsr::at(self.number, self.address)
    }
    fn data(self) -> u64 {
        u64::from(self.keeps) << 32 | u64::from(self.value)
    }
    /// From what a `message` brings.
    pub fn of(at: u64, data: u64) -> Other {
        Other { number: (at >> 32) as u32, address: at as u32, keeps: (data >> 32) as u32, value: data as u32 }
    }
}

pub struct Ipi {
    numbers: Vec<u32>,
    s: IpiState,
}

/// The bits of the bytes that a message leaves as they were, one for each byte.
fn keeps(value: u64) -> u32 {
    (0..4).filter(|n| value >> (27 + n) & 1 != 0).fold(0, |all, n| all | 0xff << (8 * n))
}
fn to_whom(value: u64) -> u32 {
    (value >> 16) as u32 & (iocsr::NUMBERS - 1)
}

impl Ipi {
    fn new_state(processors: usize) -> IpiState {
        IpiState { status: vec![0; processors], enable: vec![0; processors], boxes: vec![0; processors * HALVES] }
    }
    fn tell(&self, n: usize, cx: &mut Cx) {
        cx.set(n as u16, self.s.status[n] & self.s.enable[n] != 0);
    }
    fn index(&self, number: u32) -> Option<usize> {
        self.numbers.binary_search(&number).ok()
    }
    fn get(&self, n: usize, address: u32) -> u32 {
        match address {
            reg::STATUS => self.s.status[n],
            reg::ENABLE => self.s.enable[n],
            reg::BOXES..reg::BOXES_END => self.s.boxes[n * HALVES + (address - reg::BOXES) as usize / 4],
            _ => 0,
        }
    }
    /// A register of 32 bits, as the processor that has it writes it.
    fn put(&mut self, n: usize, address: u32, value: u32, cx: &mut Cx) {
        match address {
            reg::ENABLE => self.s.enable[n] = value,
            reg::SET => self.s.status[n] |= value,
            reg::CLEAR => self.s.status[n] &= !value,
            reg::BOXES..reg::BOXES_END => self.s.boxes[n * HALVES + (address - reg::BOXES) as usize / 4] = value,
            reg::SEND => {
                if let Some(to) = self.index(to_whom(value.into())) {
                    self.put(to, reg::SET, 1 << (value & 31), cx);
                }
                return;
            }
            _ => return,
        }
        self.tell(n, cx);
    }
    /// The same, by another processor.
    fn put_other(&mut self, o: Other, cx: &mut Cx) {
        let Some(n) = self.index(o.number) else { return };
        if (BASE..BASE + LEN).contains(&o.address) {
            let value = self.get(n, o.address) & o.keeps | o.value & !o.keeps;
            self.put(n, o.address, value, cx);
        } else {
            cx.send(self.numbers.len() as u16, o.at(), o.data());
        }
    }
}

impl Device for Ipi {
    const NAME: &'static str = "loongarch_ipi";
    type Setup = IpiSetup;
    type State = IpiState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "num-cpu", kind: "number", about: "how many processors" }];
    fn setup(options: &Options) -> Result<IpiSetup, Refused> {
        let many: u32 = options.fitting("num-cpu")?.unwrap_or(1);
        if many > iocsr::NUMBERS {
            return Err(Refused::new("num-cpu: there are too many"));
        }
        Ok(IpiSetup((0..many).collect()))
    }
    fn new(IpiSetup(numbers): IpiSetup) -> Result<Self, Refused> {
        if !IpiSetup::good(&numbers) {
            return Err(Refused::new("those are not numbers of processors"));
        }
        Ok(Ipi { s: Ipi::new_state(numbers.len()), numbers })
    }
    fn shape(&self) -> Shape {
        let many = self.numbers.len();
        Shape {
            areas: vec![Area::new("loongarch_ipi", LEN.into()).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight); many],
            lines_in: vec![],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: many as u16 }, Lines { name: "others", first: many as u16, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut IpiState {
        &mut self.s
    }
    fn check(&self, s: &IpiState) -> Result<(), Refused> {
        let many = self.numbers.len();
        if s.status.len() == many && s.enable.len() == many && s.boxes.len() == many * HALVES { Ok(()) } else { Err(Refused::new("it is of another number of processors")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        (0..self.numbers.len()).for_each(|n| self.tell(n, cx));
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = Ipi::new_state(self.numbers.len());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        let (n, address) = (usize::from(place.area), BASE + place.at as u32);
        let low = u64::from(self.get(n, address));
        if size == Size::Eight { low | u64::from(self.get(n, address + 4)) << 32 } else { low }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let (n, address) = (usize::from(place.area), BASE + place.at as u32);
        if size != Size::Eight {
            // The last two are only written whole.
            return self.put(n, address, value as u32, cx);
        }
        let (number, keeps, data) = (to_whom(value), keeps(value), (value >> 32) as u32);
        match address {
            reg::SEND_BOX => {
                let half = (value >> 2) as u32 & 7;
                self.put_other(Other { number, address: reg::BOXES + 4 * half, keeps, value: data }, cx);
            }
            reg::SEND_ANY => self.put_other(Other { number, address: value as u32 & 0xfffc, keeps, value: data }, cx),
            _ => {
                self.put(n, address, value as u32, cx);
                self.put(n, address + 4, data, cx);
            }
        }
    }
}
