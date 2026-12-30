// Spec: docs/engine-specs/ppc64-first.md
// Spec: docs/engine-specs/powernv-machine.md
//! The inner registers of a chip of POWER8, POWER9 or POWER10, seen in memory (XSCOM): its number, its cores, and what the firmware looks at when it starts. The other parts of the chip are devices of
//! their own, that are put over this one.
//!
//! What is not there reads 0 and is told to the processor that asked. [`failed`](PnvXscomState::failed) keeps it for that.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<PnvXscom>();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    Power8e,
    Power8,
    Power8nvl,
    Power9,
    Power10,
}
impl Model {
    const ALL: [(&'static str, Model); 5] = [("power8e", Model::Power8e), ("power8", Model::Power8), ("power8nvl", Model::Power8nvl), ("power9", Model::Power9), ("power10", Model::Power10)];

    pub fn is_8(self) -> bool {
        matches!(self, Model::Power8e | Model::Power8 | Model::Power8nvl)
    }
    /// What the chip says that it is.
    const fn id(self) -> u64 {
        match self {
            Model::Power8e => 0x221e_f049_8000_0000,
            Model::Power8 => 0x220e_a049_8000_0000,
            Model::Power8nvl => 0x120d_3049_8000_0000,
            Model::Power9 => 0x220d_1049_0000_8000,
            Model::Power10 => 0x220d_a049_8000_0000,
        }
    }
    /// Of memory, for each chip.
    pub const fn size(self) -> u64 {
        match self {
            Model::Power9 | Model::Power10 => 16 << 30,
            _ => 32 << 30,
        }
    }
    /// Where the first register of a core is.
    fn core(self, n: u8) -> u64 {
        let n = u64::from(n);
        match self {
            Model::Power10 => ((n / 4 + 0x20) << 24) + 0x20000 + ((8 >> (n % 4)) << 12),
            Model::Power9 => (n + 0x20) << 24,
            _ => 0x1000_0000 + (n << 24),
        }
    }
}

/// How many cores there can be in a chip.
pub const CORES: usize = 56;

#[derive(Clone, Debug)]
pub struct Setup {
    pub model: Model,
    /// The numbers of its cores.
    pub cores: Vec<u8>,
}

state! {
    pub struct PnvXscomState: "pnv-xscom", version 1 {
        /// The last access found nothing.
        failed: bool,
        /// For each core of a POWER10, a bit for each thread that is stopped, and for each one that was stopped by its register.
        stopped: [u8; 56],
        told: [u8; 56],
    }
}

pub struct PnvXscom {
    setup: Setup,
    s: PnvXscomState,
}

/// Those that are 0 and take nothing.
const NOTHING: [u64; 21] = [
    0x18002, 0x101_0c00, 0x101_0c01, 0x101_0c02, 0x101_0c03, 0x101_0c04, 0x101_0c05, 0x102_0013, 0x102_0014, 0xf_0033, 0xf_0034, 0x202_0007, 0x202_0009, 0x202_000f, 0x201_3028, 0x201_302a, 0x201_3801, 0x201_3802, 0x201_0828, 0x201_082a, 0x201_0841,
];
/// The same, those of the second half and what only reads.
const NOTHING_MORE: [u64; 7] = [0x201_0842, 0x401_0828, 0x401_082a, 0x401_0841, 0x401_0842, 0x201_3f01, 0x201_3f05];
const CHIP: u64 = 0xf_000f;
/// 38 degrees, in each of the places where it is measured.
const HEAT: [u64; 2] = [0x026f_024f_023f_0000, 0x024f_0000_0000_0000];

/// Bit `n` counted from the high one.
const fn bit(n: u32) -> u64 {
    1 << (63 - n)
}

impl PnvXscom {
    fn register(&self, at: u64) -> u64 {
        if self.setup.model.is_8() { at >> 4 & !0xf | at >> 3 & 0xf } else { at >> 3 }
    }
    /// The core that has this register, by its place in the list, and which one of its own it is.
    fn core(&self, r: u64) -> Option<(usize, u64)> {
        let room = if self.setup.model == Model::Power10 { 0x1000 } else { 1 << 24 };
        self.setup.cores.iter().enumerate().find_map(|(at, n)| r.checked_sub(self.setup.model.core(*n)).filter(|own| *own < room).map(|own| (at, own)))
    }
    /// `None` if it is not there.
    fn get(&self, r: u64) -> Option<u64> {
        if r == CHIP {
            return Some(self.setup.model.id());
        }
        if NOTHING.contains(&r) || NOTHING_MORE.contains(&r) {
            return Some(0);
        }
        if let Some((core, own)) = self.core(r) {
            let threads = |bits: u8, both: bool| (0..8).filter(|t| bits >> t & 1 != 0).fold(0, |all, t| all | if both { bit(8 * t) | bit(8 * t + 1) } else { bit(56 + t) });
            return match (self.setup.model, own) {
                (Model::Power10, 0x412) => Some(threads(self.s.stopped[core], false)),
                (Model::Power10, 0x413 | 0x449) => Some(0),
                (Model::Power10, 0x454) => Some(threads(self.s.told[core], true)),
                (Model::Power10, _) => None,
                (_, 0x50000 | 0x50001) => Some(HEAT[(own & 1) as usize]),
                (Model::Power9, 0xf_010a | 0xf_010d | 0x1_0ab3) => Some(0),
                _ => None,
            };
        }
        // What four cores have together.
        let four = |n: &u8| self.setup.model == Model::Power9 && r >> 24 == u64::from(n / 4) + 0x10;
        self.setup.cores.iter().any(four).then_some(if matches!(r & 0xff_ffff, 0x1_1010 | 0x1_1410) { 0 } else { u64::MAX })
    }
    /// Whether it is there.
    fn put(&mut self, r: u64, value: u64) -> bool {
        match self.core(r) {
            Some((core, 0x449)) if self.setup.model == Model::Power10 => {
                for t in 0..8 {
                    match value >> (56 - 8 * t) & 0xff {
                        3 | 4 | 6 => {
                            self.s.stopped[core] &= !(1 << t);
                            self.s.told[core] &= !(1 << t);
                        }
                        7 => {
                            self.s.stopped[core] |= 1 << t;
                            self.s.told[core] |= 1 << t;
                        }
                        _ => {}
                    }
                }
                true
            }
            _ => self.get(r).is_some(),
        }
    }
}

impl Device for PnvXscom {
    const NAME: &'static str = "pnv-xscom";
    type Setup = Setup;
    type State = PnvXscomState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "model", kind: "text", about: "power8e, power8, power8nvl, power9 or power10" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let name = options.text("model").unwrap_or("power10");
        let model = Model::ALL.iter().find(|(n, _)| *n == name).ok_or_else(|| Refused::new(format!("there is no chip '{name}'")))?.1;
        Ok(Setup { model, cores: vec![if model.is_8() { 1 } else { 0 }] })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.cores.len() > CORES || setup.cores.iter().any(|n| usize::from(*n) >= CORES) {
            return Err(Refused::new(format!("a chip has {CORES} cores at most")));
        }
        Ok(PnvXscom { setup, s: PnvXscomState { failed: false, stopped: [0; CORES], told: [0; CORES] } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("xscom", self.setup.model.size()).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight).order(Order::Big)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut PnvXscomState {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = PnvXscomState { failed: false, stopped: [0; CORES], told: [0; CORES] };
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let found = self.get(self.register(place.at));
        self.s.failed = found.is_none();
        found.unwrap_or(0)
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        self.s.failed = !self.put(self.register(place.at), value);
    }
}
