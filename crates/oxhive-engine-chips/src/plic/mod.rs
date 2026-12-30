// Spec: docs/engine-specs/riscv-virt.md
// Public: RISC-V Platform-Level Interrupt Controller Specification 1.0.0
//! The PLIC: lines that come in, each with a priority, and for each way of working of each processor (a context) those that it wants, from which priority on, and which one it takes.
//!
//! **Different on purpose**: a line that is still high when its interrupt is completed asks again, as the specification says of one of level (chapter "Interrupt Gateways"). The original waits for the line to go up
//! once more, and an interrupt that a device raises while another one is being served is lost with it.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Plic>();

state! {
    pub struct PlicState: "riscv.sifive.plic", version 1 {
        /// How each line is.
        level: Vec<u32>,
        pending: Vec<u32>,
        claimed: Vec<u32>,
        priority: Vec<u32>,
        /// One context after another.
        enabled: Vec<u32>,
        threshold: Vec<u32>,
    }
}

/// What a context is of: lines out have those of machine first, and then those of supervisor, by processor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Machine,
    Supervisor,
}

#[derive(Clone, Debug)]
pub struct PlicSetup {
    /// The number of its first processor.
    pub first: u32,
    pub harts: u16,
    /// Each context, with its processor, from 0.
    pub contexts: Vec<(u16, Mode)>,
    /// With input 0, that is of nobody.
    pub sources: u16,
    /// The highest one.
    pub priorities: u32,
    pub priority_at: u32,
    pub pending_at: u32,
    pub enable_at: u32,
    pub enable_step: u32,
    pub context_at: u32,
    pub context_step: u32,
    pub size: u32,
}

impl PlicSetup {
    /// `MS,MS`: the contexts of each processor, one after another. Its other letters are of ways of working that nobody has here.
    pub fn contexts(text: &str) -> Result<(u16, Vec<(u16, Mode)>), Refused> {
        let mut all = Vec::new();
        let mut harts = 0u16;
        for one in text.split(',') {
            for letter in one.chars() {
                all.push((harts, match letter {
                    'M' => Mode::Machine,
                    'S' => Mode::Supervisor,
                    _ => return Err(Refused::new(format!("hart-config={text}: '{letter}' is no way of working"))),
                }));
            }
            harts = harts.checked_add(1).filter(|_| all.len() <= usize::from(MOST)).ok_or_else(|| Refused::new("hart-config: there are too many"))?;
        }
        Ok((harts, all))
    }
    fn words(&self) -> usize {
        usize::from(self.sources).div_ceil(32)
    }
    /// The bits that are of an input, in that word.
    fn there(&self, word: usize) -> u32 {
        let all = match usize::from(self.sources) - 32 * word {
            0 => 0,
            n @ 1..32 => (1 << n) - 1,
            _ => u32::MAX,
        };
        // Input 0 is none.
        if word == 0 { all & !1 } else { all }
    }
    fn fits(&self) -> bool {
        let last = self.contexts.len().saturating_sub(1) as u64;
        let ends = [
            u64::from(self.priority_at) + 4 * u64::from(self.sources),
            u64::from(self.pending_at) + 4 * self.words() as u64,
            u64::from(self.enable_at) + last * u64::from(self.enable_step) + 4 * self.words() as u64,
            u64::from(self.context_at) + last * u64::from(self.context_step) + 8,
        ];
        ends.iter().all(|e| *e <= self.size.into()) && self.enable_step as usize >= 4 * self.words() && self.context_step >= 8 && [self.priority_at, self.pending_at, self.enable_at, self.enable_step, self.context_at, self.context_step].iter().all(|n| n.is_multiple_of(4))
    }
}

/// How many contexts, inputs and priorities the specification has.
pub const MOST: u16 = 15872;
pub const SOURCES: u16 = 1024;

pub struct Plic {
    setup: PlicSetup,
    s: PlicState,
}

fn has(bits: &[u32], n: usize) -> bool {
    bits.get(n / 32).is_some_and(|w| w >> (n % 32) & 1 != 0)
}
fn put(bits: &mut [u32], n: usize, on: bool) {
    if let Some(w) = bits.get_mut(n / 32) {
        *w = *w & !(1 << (n % 32)) | u32::from(on) << (n % 32);
    }
}

enum Reg {
    Priority(usize),
    Pending(usize),
    Enable(usize),
    Threshold(usize),
    Claim(usize),
}

impl Plic {
    fn new_state(setup: &PlicSetup) -> PlicState {
        let (words, contexts) = (setup.words(), setup.contexts.len());
        let none = vec![0; words];
        PlicState { level: none.clone(), pending: none.clone(), claimed: none, priority: vec![0; setup.sources.into()], enabled: vec![0; words * contexts], threshold: vec![0; contexts] }
    }
    fn register(&self, at: u64) -> Option<Reg> {
        let s = &self.setup;
        let of = |from: u32| at.checked_sub(from.into());
        // Those that are higher first: each one ends where the next one begins.
        if let Some(at) = of(s.context_at) {
            let (n, at) = ((at / u64::from(s.context_step)) as usize, at % u64::from(s.context_step));
            return match (n < s.contexts.len(), at) {
                (true, 0) => Some(Reg::Threshold(n)),
                (true, 4) => Some(Reg::Claim(n)),
                _ => None,
            };
        }
        if let Some(at) = of(s.enable_at) {
            let (n, word) = ((at / u64::from(s.enable_step)) as usize, (at % u64::from(s.enable_step) / 4) as usize);
            return (n < s.contexts.len() && word < s.words()).then_some(Reg::Enable(n * s.words() + word));
        }
        if let Some(at) = of(s.pending_at) {
            return (at / 4 < s.words() as u64).then_some(Reg::Pending((at / 4) as usize));
        }
        of(s.priority_at).map(|at| (at / 4) as usize).filter(|n| (1..usize::from(s.sources)).contains(n)).map(Reg::Priority)
    }

    /// The one that a context would take now, or 0.
    fn best(&self, context: usize) -> usize {
        let words = self.setup.words();
        let (mut best, mut most) = (0, self.s.threshold[context]);
        for word in 0..words {
            let mut asks = self.s.pending[word] & !self.s.claimed[word] & self.s.enabled[context * words + word];
            while asks != 0 {
                let n = word * 32 + asks.trailing_zeros() as usize;
                asks &= asks - 1;
                // Of those with the same priority, the lowest.
                if self.s.priority[n] > most {
                    (best, most) = (n, self.s.priority[n]);
                }
            }
        }
        best
    }
    fn tell(&self, cx: &mut Cx) {
        for (n, (hart, mode)) in self.setup.contexts.iter().enumerate() {
            let line = if *mode == Mode::Machine { *hart } else { self.setup.harts + hart };
            cx.set(line, self.best(n) != 0);
        }
    }
}

impl Device for Plic {
    const NAME: &'static str = "riscv.sifive.plic";
    type Setup = PlicSetup;
    type State = PlicState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "hart-config", kind: "text", about: "the ways of working of each processor: MS,MS" },
        Opt { name: "hartid-base", kind: "number", about: "the number of its first processor" },
        Opt { name: "num-sources", kind: "number", about: "how many inputs, with 0" },
        Opt { name: "num-priorities", kind: "number", about: "the highest one" },
        Opt { name: "priority-base", kind: "number", about: "where the priorities are" },
        Opt { name: "pending-base", kind: "number", about: "where what waits is" },
        Opt { name: "enable-base", kind: "number", about: "where what is on is" },
        Opt { name: "enable-stride", kind: "number", about: "how far one context is there from the next one" },
        Opt { name: "context-base", kind: "number", about: "where the thresholds are" },
        Opt { name: "context-stride", kind: "number", about: "how far one context is there from the next one" },
        Opt { name: "aperture-size", kind: "number", about: "how many bytes it takes" },
    ];
    fn setup(options: &Options) -> Result<PlicSetup, Refused> {
        let (harts, contexts) = PlicSetup::contexts(options.text("hart-config").unwrap_or("MS"))?;
        let of = |name: &str, usual: u32| Ok::<u32, Refused>(options.fitting(name)?.unwrap_or(usual));
        Ok(PlicSetup {
            first: of("hartid-base", 0)?,
            harts,
            contexts,
            sources: options.fitting("num-sources")?.unwrap_or(96),
            priorities: of("num-priorities", 7)?,
            priority_at: of("priority-base", 0)?,
            pending_at: of("pending-base", 0x1000)?,
            enable_at: of("enable-base", 0x2000)?,
            enable_step: of("enable-stride", 0x80)?,
            context_at: of("context-base", 0x20_0000)?,
            context_step: of("context-stride", 0x1000)?,
            size: of("aperture-size", 0x60_0000)?,
        })
    }
    fn new(setup: PlicSetup) -> Result<Self, Refused> {
        let ordered = setup.priority_at < setup.pending_at && setup.pending_at < setup.enable_at && setup.enable_at < setup.context_at;
        let known = setup.contexts.iter().all(|(hart, _)| *hart < setup.harts);
        if !(1..=SOURCES).contains(&setup.sources) || !(1..=usize::from(MOST)).contains(&setup.contexts.len()) || setup.harts > MOST || !known || !ordered || !setup.fits() {
            return Err(Refused::new("its registers do not fit in it"));
        }
        Ok(Plic { s: Plic::new_state(&setup), setup })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("riscv.sifive.plic", self.setup.size.into()).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four);
        Shape {
            areas: vec![area],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: self.setup.sources }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: 2 * self.setup.harts }],
        }
    }
    fn state(&mut self) -> &mut PlicState {
        &mut self.s
    }
    fn check(&self, s: &PlicState) -> Result<(), Refused> {
        let new = Plic::new_state(&self.setup);
        let long = [(&s.level, &new.level), (&s.pending, &new.pending), (&s.claimed, &new.claimed), (&s.priority, &new.priority), (&s.enabled, &new.enabled), (&s.threshold, &new.threshold)].iter().all(|(a, b)| a.len() == b.len());
        let words = self.setup.words();
        let real = |all: &[u32]| all.iter().enumerate().all(|(n, w)| w & !self.setup.there(n % words) == 0);
        if long && real(&s.level) && real(&s.pending) && real(&s.claimed) && real(&s.enabled) && s.priority[0] == 0 { Ok(()) } else { Err(Refused::new("it is of another number of inputs or of processors")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = Plic::new_state(&self.setup);
        self.tell(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let value = match self.register(place.at) {
            Some(Reg::Priority(n)) => self.s.priority[n],
            Some(Reg::Pending(n)) => self.s.pending[n],
            Some(Reg::Enable(n)) => self.s.enabled[n],
            Some(Reg::Threshold(n)) => self.s.threshold[n],
            Some(Reg::Claim(n)) => {
                let best = self.best(n);
                if best != 0 {
                    put(&mut self.s.pending, best, false);
                    put(&mut self.s.claimed, best, true);
                    self.tell(cx);
                }
                best as u32
            }
            None => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u32;
        // As many bits as the highest one has.
        let most = u32::MAX.checked_shr(self.setup.priorities.leading_zeros()).unwrap_or(0);
        match self.register(place.at) {
            Some(Reg::Priority(n)) => self.s.priority[n] = value & most,
            Some(Reg::Enable(n)) => self.s.enabled[n] = value & self.setup.there(n % self.setup.words()),
            Some(Reg::Threshold(n)) => self.s.threshold[n] = value & most,
            Some(Reg::Claim(context)) => {
                let n = value as usize;
                let words = self.setup.words();
                // As the specification says, one that this context does not have on is ignored.
                if n < usize::from(self.setup.sources) && has(&self.s.enabled[context * words..][..words], n) && has(&self.s.claimed, n) {
                    put(&mut self.s.claimed, n, false);
                    if has(&self.s.level, n) {
                        put(&mut self.s.pending, n, true);
                    }
                }
            }
            Some(Reg::Pending(_)) | None => return,
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let n = usize::from(line);
        if n == 0 || line >= self.setup.sources || has(&self.s.level, n) == high {
            return;
        }
        put(&mut self.s.level, n, high);
        if high {
            put(&mut self.s.pending, n, true);
            self.tell(cx);
        }
    }
}
