// Spec: docs/engine-specs/riscv-aia.md (branch disk-specs)
// Public: The RISC-V Advanced Interrupt Architecture 1.0, chapter 3
//! The IMSIC of a processor in one of its privileges: messages come to it, each with a number, and it keeps which ones wait. For machine it has one file of them; for supervisor one, and one more for each guest of a hypervisor.
//!
//! Its registers are not in memory but in the processor (`iselect`, `ireg`, `topei`). The area `files` is that way in: only a processor is there, and no board puts it in the memory of the guest.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Imsic>();

state! {
    pub struct ImsicState: "riscv.imsic", version 1 {
        /// One file after another, as many words as it has numbers.
        pending: Vec<u32>,
        enabled: Vec<u32>,
        delivers: Vec<bool>,
        threshold: Vec<u32>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ImsicSetup {
    pub hart: u32,
    pub machine: bool,
    /// Its files, each one in a page of 4 KiB.
    pub pages: u16,
    /// The highest number that a message may have: a multiple of 64 less 1, from 63 to 2047.
    pub numbers: u16,
}

/// The way in of the processor. The address is that of a register, 8 bytes for each one, with what is done with it and the file: the width of the access is that of the registers of the processor.
pub mod files {
    /// `file << FILE | what is done | register << REGISTER`. The registers have the numbers of `iselect`, but `topei`, that is 0.
    pub const FILE: u32 = 14;
    pub const REGISTER: u32 = 3;
    /// With a read, `topei` is taken: its number is given and does not wait any more, both at once.
    pub const TAKE: u64 = 0x3000;
    /// With a write, only these bits go on, or off: nobody can put another one between a read and a write.
    pub const SET: u64 = 0x1000;
    pub const CLEAR: u64 = 0x2000;

    pub const TOPEI: u64 = 0;
    pub const DELIVERY: u64 = 0x70;
    pub const THRESHOLD: u64 = 0x72;
    pub const PENDING: u64 = 0x80;
    pub const ENABLED: u64 = 0xc0;
    pub const END: u64 = 0x100;
}

const PAGE: u64 = 0x1000;
/// One for the processor and 63 guests.
pub const PAGES: u16 = 64;
/// The line in by which the messages of devices come.
pub const MESSAGES: u16 = 0;

pub struct Imsic {
    setup: ImsicSetup,
    s: ImsicState,
}

impl Imsic {
    fn words(&self) -> usize {
        (usize::from(self.setup.numbers) + 1) / 32
    }
    fn new_state(&self) -> ImsicState {
        let (files, words) = (usize::from(self.setup.pages), self.words());
        ImsicState { pending: vec![0; files * words], enabled: vec![0; files * words], delivers: vec![false; files], threshold: vec![0; files] }
    }
    /// The lowest number that waits and is on, and is below the threshold, or 0.
    fn top(&self, file: usize) -> u32 {
        let first = file * self.words();
        let all = self.s.pending[first..][..self.words()].iter().zip(&self.s.enabled[first..][..self.words()]).enumerate();
        let n = all.map(|(n, (p, e))| (n as u32, p & e)).find(|(_, both)| *both != 0).map_or(0, |(n, both)| n * 32 + both.trailing_zeros());
        let limit = self.s.threshold[file];
        if limit != 0 && n >= limit { 0 } else { n }
    }
    fn tell(&self, file: usize, cx: &mut Cx) {
        cx.set(file as u16, self.s.delivers[file] && self.top(file) != 0);
    }
    /// A message came to that file.
    fn comes(&mut self, file: u64, number: u32, cx: &mut Cx) {
        let (Ok(file), true) = (usize::try_from(file), number != 0 && number <= self.setup.numbers.into()) else { return };
        if file < self.setup.pages.into() {
            let word = file * self.words() + number as usize / 32;
            self.s.pending[word] |= 1 << (number % 32);
            self.tell(file, cx);
        }
    }

    /// What a register has. Those of 64 bits are two of 32 together.
    fn get(&self, file: usize, register: u64, size: Size) -> u64 {
        let half = |from: &[u32], n: u64| from[file * self.words()..][..self.words()].get(n as usize).copied().unwrap_or(0);
        let whole = |from: &[u32], n: u64| u64::from(half(from, n)) | if size == Size::Eight { u64::from(half(from, n + 1)) << 32 } else { 0 };
        match register {
            files::TOPEI => u64::from(self.top(file)) * 0x1_0001,
            files::DELIVERY => self.s.delivers[file].into(),
            files::THRESHOLD => self.s.threshold[file].into(),
            files::PENDING..files::ENABLED => whole(&self.s.pending, register - files::PENDING),
            files::ENABLED..files::END => whole(&self.s.enabled, register - files::ENABLED),
            _ => 0,
        }
    }
    fn take(&mut self, file: usize) {
        let n = self.top(file) as usize;
        let words = self.words();
        self.s.pending[file * words + n / 32] &= !(1 << (n % 32));
    }
    fn put(&mut self, file: usize, register: u64, size: Size, value: u64) {
        let words = self.words();
        match register {
            // Whatever is written, it is taken.
            files::TOPEI => self.take(file),
            files::DELIVERY => self.s.delivers[file] = value == 1,
            files::THRESHOLD => self.s.threshold[file] = value as u32 & u32::from(self.setup.numbers),
            files::PENDING..files::END => {
                let (all, n) = if register < files::ENABLED { (&mut self.s.pending, register - files::PENDING) } else { (&mut self.s.enabled, register - files::ENABLED) };
                for half in 0..size.bytes() as u64 / 4 {
                    let at = (n + half) as usize;
                    if let Some(w) = all[file * words..][..words].get_mut(at) {
                        // Number 0 is none.
                        *w = (value >> (32 * half)) as u32 & if at == 0 { !1 } else { u32::MAX };
                    }
                }
            }
            _ => {}
        }
    }
}

impl Device for Imsic {
    const NAME: &'static str = "riscv.imsic";
    type Setup = ImsicSetup;
    type State = ImsicState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mmode", kind: "yes", about: "that of machine, and not of supervisor" },
        Opt { name: "hartid", kind: "number", about: "of which processor" },
        Opt { name: "num-pages", kind: "number", about: "how many files" },
        Opt { name: "num-irqs", kind: "number", about: "the highest number of a message, and one more" },
    ];
    fn setup(options: &Options) -> Result<ImsicSetup, Refused> {
        let numbers = options.fitting::<u16>("num-irqs")?.unwrap_or(256).checked_sub(1).ok_or_else(|| Refused::new("num-irqs=0: it has none"))?;
        Ok(ImsicSetup { hart: options.fitting("hartid")?.unwrap_or(0), machine: options.yes("mmode")?.unwrap_or(false), pages: options.fitting("num-pages")?.unwrap_or(1), numbers })
    }
    fn new(setup: ImsicSetup) -> Result<Self, Refused> {
        if setup.numbers % 64 != 63 || setup.numbers > 2047 || !(1..=if setup.machine { 1 } else { PAGES }).contains(&setup.pages) {
            return Err(Refused::new("so many messages or files do not fit in it"));
        }
        let mut new = Imsic { setup, s: ImsicState { pending: vec![], enabled: vec![], delivers: vec![], threshold: vec![] } };
        new.s = new.new_state();
        Ok(new)
    }
    fn shape(&self) -> Shape {
        let pages = u64::from(self.setup.pages);
        Shape {
            areas: vec![
                Area::new("riscv.imsic", pages * PAGE).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
                Area::new("files", pages << files::FILE).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight),
            ],
            lines_in: vec![Lines { name: "messages", first: MESSAGES, count: 1 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: self.setup.pages }],
        }
    }
    fn state(&mut self) -> &mut ImsicState {
        &mut self.s
    }
    fn check(&self, s: &ImsicState) -> Result<(), Refused> {
        let (files, words) = (usize::from(self.setup.pages), self.words());
        let long = s.pending.len() == files * words && s.enabled.len() == files * words && s.delivers.len() == files && s.threshold.len() == files;
        let good = long && [&s.pending, &s.enabled].iter().all(|b| b.iter().step_by(words).all(|w| w & 1 == 0)) && s.threshold.iter().all(|t| *t <= self.setup.numbers.into());
        if good { Ok(()) } else { Err(Refused::new("it is of another number of messages or of files")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        (0..self.setup.pages.into()).for_each(|file| self.tell(file, cx));
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = self.new_state();
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        if place.area == 0 {
            return 0;
        }
        let (file, does, register) = ((place.at >> files::FILE) as usize, place.at & files::TAKE, (place.at & 0xfff) >> files::REGISTER);
        let value = self.get(file, register, size);
        if does == files::TAKE && register == files::TOPEI {
            self.take(file);
            self.tell(file, cx);
        }
        value & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area == 0 {
            // At 4 is that of the highest byte first, that does nothing.
            if place.at.is_multiple_of(PAGE) {
                self.comes(place.at / PAGE, value as u32, cx);
            }
            return;
        }
        let (file, does, register) = ((place.at >> files::FILE) as usize, place.at & files::TAKE, (place.at & 0xfff) >> files::REGISTER);
        let value = match does {
            files::SET => self.get(file, register, size) | value,
            files::CLEAR => self.get(file, register, size) & !value,
            _ => value,
        };
        self.put(file, register, size, value);
        self.tell(file, cx);
    }
    fn message(&mut self, _line: u16, at: u64, data: u64, cx: &mut Cx) {
        if at.is_multiple_of(PAGE) {
            self.comes(at / PAGE, data as u32, cx);
        }
    }
}
