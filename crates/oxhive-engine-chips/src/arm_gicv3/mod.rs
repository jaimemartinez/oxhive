// Spec: docs/engine-specs/arm-gicv3.md
// Public: ARM IHI 0069, GIC Architecture Specification, versions 3 and 4
//! The interrupt controller of ARM, version 3: the distributor, that has the common interrupts; for each processor a redistributor, with its own 32 and with its messages, that wait in a table of the memory of the guest; and for each one
//! an interface by registers of the system (`interface`), with the part for a guest of the guest (`hyp`).
//!
//! Nobody tells a device who reads. In the memory, whoever is not secure sees some areas and whoever is secure others, that are the same with nothing hidden: the board puts the second ones where only that side looks. The registers of the
//! system of each processor have an area of its own, with the side in the address: docs/ARM-PROCESSOR.md says how.
//!
//! Not there yet: the interrupts that are not masked (NMI), and version 4.
use oxhive_engine_base::*;

mod hyp;
pub mod interface;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Gic>();

/// The interrupts that are of each processor, and those of them that one processor sends to another.
pub const OF_EACH: usize = 32;
const SENT: u32 = 0xffff;
const MOST: u16 = 1020;
/// The first number of a message.
pub const MESSAGES: u32 = 8192;
/// The bits that the number of a message has at most.
const NUMBER_BITS: u32 = 16;
const MOST_CPUS: usize = 512;
/// It goes to nobody.
const NOBODY: u16 = u16::MAX;

/// How long each thing is.
pub const DISTRIBUTOR: u64 = 0x1_0000;
pub const REDISTRIBUTOR: u64 = 0x2_0000;
pub const REGISTERS: u64 = 1 << 22;

/// The three groups: 0, 1 of the secure side, and 1 of the other one, that is the only group 1 if there are no sides.
const ZERO: usize = 0;
const SECURE: usize = 1;
const LOW: usize = 2;

state! {
    pub struct CpuState: "arm-gicv3-cpu", version 1 {
        /// It takes messages.
        takes: bool,
        asleep: bool,
        /// Where the tables of its messages are: what they are like, and which ones wait.
        properties: u64,
        waits: u64,
        group: u32,
        modifier: u32,
        enabled: u32,
        /// Asked for by an edge, or by a write. What a line holds is in `level`.
        pending: u32,
        active: u32,
        level: u32,
        edge: u32,
        access: u32,
        priority: [u8; 32],
        /// The first of the messages that wait, and its priority.
        message: Option<(u32, u8)>,
        /// Which groups go through, of its interface.
        groups: [bool; 3],
        /// An end is in two steps: in the secure side, in the other one, and in EL3.
        split: [bool; 3],
        /// The group 1 of each side has the binary point of group 0.
        common: [bool; 2],
        mask: u8,
        points: [u8; 3],
        /// What runs, by its group.
        runs: [[u32; 4]; 3],
        hyp_control: u32,
        lists: [u64; 4],
        virt_runs: [u32; 2],
        virt_groups: [bool; 2],
        virt_split: bool,
        virt_common: bool,
        virt_mask: u8,
        virt_points: [u8; 2],
    }
}
state! {
    pub struct GicState: "arm-gicv3", version 1 {
        ctlr: u32,
        /// Of the common ones. The first word is of nobody.
        group: Vec<u32>,
        modifier: Vec<u32>,
        enabled: Vec<u32>,
        pending: Vec<u32>,
        active: Vec<u32>,
        level: Vec<u32>,
        edge: Vec<u32>,
        access: Vec<u32>,
        priority: Vec<u8>,
        routes: Vec<u64>,
        cpus: Vec<CpuState>,
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GicSetup {
    /// The affinity of each processor.
    pub cpus: Vec<u64>,
    /// With the 32 of each processor.
    pub irqs: u16,
    /// How many processors each region of redistributors has. Together, all.
    pub regions: Vec<u16>,
    /// It takes messages, from an ITS.
    pub messages: bool,
    pub security: bool,
    pub virtualization: bool,
    /// Those that the interface of a processor has.
    pub priority_bits: u8,
    /// It starts as a firmware would leave it for a kernel of the side that is not secure.
    pub nonsecure: bool,
}
impl Default for GicSetup {
    fn default() -> Self {
        GicSetup { cpus: vec![0], irqs: 32, regions: vec![1], messages: false, security: false, virtualization: false, priority_bits: 5, nonsecure: false }
    }
}

/// The kinds of lines out. There is one for each processor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Out {
    /// Group 1, if there are no sides.
    Irq,
    /// Group 0.
    Fiq,
    VirtualIrq,
    VirtualFiq,
    /// Group 1 of each side, if there are two: the processor knows in which one it is.
    Secure,
    Low,
    Maintenance,
}
const OUTS: u16 = 7;

/// What an ITS says, by the line `GicSetup::from_its`: in `at` one of these over the number of the processor; in `data`, the number of the message.
pub mod its {
    pub const SET: u64 = 1 << 32;
    pub const CLEAR: u64 = 2 << 32;
    /// To the processor that is in `data` from bit 32 on.
    pub const MOVE: u64 = 3 << 32;
    /// All those that it has. `data` has only the processor.
    pub const MOVE_ALL: u64 = 4 << 32;
    /// The table of what the messages are like has changed.
    pub const LOOK: u64 = 5 << 32;
}

impl GicSetup {
    /// The line in of a common interrupt, from 32 on, or of one of a processor.
    pub fn line(&self, irq: u16, cpu: u16) -> u16 {
        let each = OF_EACH as u16;
        if irq >= each { irq - each } else { self.irqs - each + each * cpu + irq }
    }
    pub fn from_its(&self) -> u16 {
        self.line(0, self.cpus.len() as u16)
    }
    pub fn out(&self, kind: Out, cpu: u16) -> u16 {
        kind as u16 * self.cpus.len() as u16 + cpu
    }
    /// The first area of a side: its distributor, and then each region of redistributors. The secure one is there only with security.
    pub fn areas(&self, secure: bool) -> u16 {
        if secure { 1 + self.regions.len() as u16 } else { 0 }
    }
    /// The area with the registers of a processor.
    pub fn registers(&self, cpu: u16) -> u16 {
        self.areas(true) * (1 + u16::from(self.security)) + cpu
    }

    fn new_state(&self) -> GicState {
        let words = usize::from(self.irqs) / 32;
        let none = vec![0; words];
        let low = self.nonsecure && self.security;
        let group = if low { u32::MAX } else { 0 };
        let least = self.least();
        let one = CpuState {
            takes: false,
            asleep: true,
            properties: 0,
            waits: 0,
            group,
            modifier: 0,
            enabled: 0,
            pending: 0,
            active: 0,
            level: 0,
            edge: SENT,
            access: 0,
            priority: [0; 32],
            message: None,
            groups: [false; 3],
            split: [false; 3],
            common: [false; 2],
            mask: 0,
            points: [least, least, least + 1],
            runs: [[0; 4]; 3],
            hyp_control: 0,
            lists: [0; 4],
            virt_runs: [0; 2],
            virt_groups: [false; 2],
            virt_split: false,
            virt_common: false,
            virt_mask: 0,
            virt_points: [hyp::LEAST, hyp::LEAST + 1],
        };
        GicState {
            ctlr: if self.security { ctlr::ROUTES } else { ctlr::ONE_SIDE | ctlr::ROUTES_SECURE },
            group: vec![group; words],
            modifier: none.clone(),
            enabled: none.clone(),
            pending: none.clone(),
            active: none.clone(),
            level: none.clone(),
            edge: none.clone(),
            access: vec![0; words * 2],
            priority: vec![0; self.irqs.into()],
            routes: vec![0; self.irqs.into()],
            cpus: vec![one; self.cpus.len()],
        }
    }
    /// How many bits of a priority tell which one interrupts another.
    fn preempts(&self) -> u8 {
        self.priority_bits.min(7)
    }
    /// The lowest binary point.
    fn least(&self) -> u8 {
        7 - self.preempts()
    }
    fn kept(&self) -> u8 {
        0xff << (8 - self.priority_bits)
    }
}

/// The bits that each of the two bases of tables has.
const PROPERTIES: u64 = 7 << 56 | 0x000f_ffff_ffff_f000 | 0x1f << 7 | 0x1f;
const WAITS: u64 = 7 << 56 | 0x000f_ffff_ffff_0000 | 0x1f << 7;

mod ctlr {
    /// Which groups go through: 0, 1 of the side that is not secure, and 1 of the secure one.
    pub const ZERO: u32 = 1;
    pub const LOW: u32 = 1 << 1;
    pub const SECURE: u32 = 1 << 2;
    /// Each interrupt goes to one processor by its affinity: always.
    pub const ROUTES_SECURE: u32 = 1 << 4;
    pub const ROUTES: u32 = 3 << 4;
    pub const ONE_SIDE: u32 = 1 << 6;
    pub const GROUPS: [u32; 3] = [ZERO, SECURE, LOW];
}

pub struct Gic {
    setup: GicSetup,
    s: GicState,
    /// Each affinity and its processor, in order.
    places: Vec<(u64, u16)>,
    /// Worked out from the state: where each common interrupt goes, and the first of them for each processor.
    goes: Vec<u16>,
    first: Vec<Option<Found>>,
}

/// An interrupt that waits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Found {
    irq: u32,
    priority: u8,
    group: usize,
}
impl Found {
    fn before(self, other: Option<Found>) -> bool {
        other.is_none_or(|o| (self.priority, self.irq) < (o.priority, o.irq))
    }
}

fn put(word: &mut u32, bit: u32, on: bool) {
    *word = if on { *word | bit } else { *word & !bit };
}
/// The bits that are on, by their numbers.
fn bits(mut word: u32) -> impl Iterator<Item = u32> {
    std::iter::from_fn(move || {
        let n = word.trailing_zeros();
        word &= word.wrapping_sub(1);
        (n < 32).then_some(n)
    })
}
/// A priority as the side that is not secure sees it, that has only the lower half of them.
fn seen_low(priority: u8) -> u8 {
    if priority & 0x80 == 0 { 0 } else { priority << 1 }
}
fn written_low(value: u8) -> u8 {
    0x80 | value >> 1
}
/// Those of a word that may be asked for, as the two bits that each one has in the register of who may touch it say.
fn let_by(access: [u32; 2], least: u32) -> u32 {
    (0..32).filter(|n| access[n / 16] >> (n % 16 * 2) & 3 >= least).fold(0, |all, n| all | 1 << n)
}
/// Half of a register of 64 bits.
fn half(all: u64, high: bool) -> u32 {
    (all >> if high { 32 } else { 0 }) as u32
}
fn put_half(all: u64, high: bool, value: u32) -> u64 {
    if high { all & 0xffff_ffff | u64::from(value) << 32 } else { all >> 32 << 32 | u64::from(value) }
}
/// A byte in each word from 0xffd0 on, that ends as in all the pieces of ARM.
pub(crate) fn identity(at: u64, part: u32) -> u32 {
    match at {
        0xffd0 => 0x44,
        0xffe0 => part,
        0xffe4 => 0xb4,
        0xffe8 => 0x3b,
        0xfff0 => 0x0d,
        0xfff4 => 0xf0,
        0xfff8 => 0x05,
        0xfffc => 0xb1,
        _ => 0,
    }
}
pub(crate) const MADE_BY: u32 = 0x43b;

/// The registers that are alike in the distributor and in a redistributor: by their place in the first 0x1000 bytes, each word of 32 interrupts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bits {
    Group,
    Enabled,
    Pending,
    Active,
    Modifier,
}
fn register(at: u64) -> Option<(Bits, bool, usize)> {
    let word = (at & 0x7f) as usize / 4;
    let (what, sets) = match at >> 7 {
        1 => (Bits::Group, true),
        2 => (Bits::Enabled, true),
        3 => (Bits::Enabled, false),
        4 => (Bits::Pending, true),
        5 => (Bits::Pending, false),
        6 => (Bits::Active, true),
        7 => (Bits::Active, false),
        0x1a => (Bits::Modifier, true),
        _ => return None,
    };
    Some((what, sets, word))
}

/// The words of 32 interrupts, common or of a processor.
struct Words<'a> {
    group: &'a mut u32,
    modifier: &'a mut u32,
    enabled: &'a mut u32,
    pending: &'a mut u32,
    active: &'a mut u32,
    level: u32,
    edge: u32,
    access: [u32; 2],
}
impl Words<'_> {
    /// `low` says that who asks sees only what is not secure.
    fn read(&self, what: Bits, sides: bool, low: bool) -> u32 {
        let seen = |least: u32| if low { *self.group | if least > 0 { let_by(self.access, least) } else { 0 } } else { u32::MAX };
        match what {
            Bits::Group if low => 0,
            Bits::Group => *self.group,
            Bits::Modifier if low || !sides => 0,
            Bits::Modifier => *self.modifier,
            Bits::Enabled => *self.enabled & seen(0),
            Bits::Pending => (*self.pending | self.level & !self.edge) & seen(1),
            Bits::Active => *self.active & seen(2),
        }
    }
    fn write(&mut self, what: Bits, sets: bool, value: u32, sides: bool, low: bool) {
        let may = |least: u32| value & if low { *self.group | if least > 0 { let_by(self.access, least) } else { 0 } } else { u32::MAX };
        let change = |word: &mut u32, bits: u32| *word = if sets { *word | bits } else { *word & !bits };
        match what {
            Bits::Group if !low => *self.group = value,
            Bits::Modifier if !low && sides => *self.modifier = value,
            Bits::Enabled => {
                let bits = may(0);
                change(self.enabled, bits);
            }
            Bits::Pending => {
                let bits = may(if sets { 1 } else { 2 });
                change(self.pending, bits);
            }
            Bits::Active => {
                let bits = may(0);
                change(self.active, bits);
            }
            Bits::Group | Bits::Modifier => {}
        }
    }
}

impl Gic {
    /// There are two sides, and one has things that the other does not see.
    fn sides(&self) -> bool {
        self.s.ctlr & ctlr::ONE_SIDE == 0
    }
    fn irqs(&self) -> usize {
        self.setup.irqs.into()
    }
    fn group_of(&self, group: u32, modifier: u32, bit: u32) -> usize {
        match (group & bit != 0, self.sides() && modifier & bit != 0) {
            (true, _) => LOW,
            (false, true) => SECURE,
            (false, false) => ZERO,
        }
    }
    /// The group of an interrupt that is no message.
    fn group(&self, irq: usize, cpu: usize) -> usize {
        let bit = 1 << (irq % 32);
        if irq < OF_EACH {
            let c = &self.s.cpus[cpu];
            self.group_of(c.group, c.modifier, bit)
        } else {
            self.group_of(self.s.group[irq / 32], self.s.modifier[irq / 32], bit)
        }
    }
    fn lets(&self, cpu: usize, group: usize) -> bool {
        self.s.ctlr & ctlr::GROUPS[group] != 0 && self.s.cpus[cpu].groups[group]
    }

    fn find(&self, affinity: u64) -> u16 {
        self.places.binary_search_by_key(&affinity, |p| p.0).map_or(NOBODY, |n| self.places[n].1)
    }
    fn routes(&mut self) {
        self.goes = (0..self.irqs()).map(|irq| if irq < OF_EACH { NOBODY } else { self.find(self.s.routes[irq] & interface::AFFINITY) }).collect();
    }
    /// Looks which common interrupt is the first one of each processor.
    fn sort(&mut self) {
        let mut first = std::mem::take(&mut self.first);
        first.fill(None);
        for w in 1..self.irqs() / 32 {
            let s = &self.s;
            let waits = (s.pending[w] | s.level[w] & !s.edge[w]) & s.enabled[w] & !s.active[w];
            for n in bits(waits) {
                let irq = w * 32 + n as usize;
                let cpu = usize::from(self.goes[irq]);
                let group = self.group_of(s.group[w], s.modifier[w], 1 << n);
                if let Some(best) = first.get_mut(cpu).filter(|_| self.goes[irq] != NOBODY && self.lets(cpu, group)) {
                    let found = Found { irq: irq as u32, priority: s.priority[irq], group };
                    if found.before(*best) {
                        *best = Some(found);
                    }
                }
            }
        }
        self.first = first;
    }
    /// The interrupt that goes first for a processor.
    fn best(&self, cpu: usize) -> Option<Found> {
        let c = &self.s.cpus[cpu];
        let mut best = self.first[cpu];
        let waits = (c.pending | c.level & !c.edge) & c.enabled & !c.active;
        for n in bits(waits) {
            let group = self.group_of(c.group, c.modifier, 1 << n);
            let found = Found { irq: n, priority: c.priority[n as usize], group };
            if self.lets(cpu, group) && found.before(best) {
                best = Some(found);
            }
        }
        if let Some((irq, priority)) = c.message {
            let found = Found { irq, priority, group: LOW };
            if self.lets(cpu, LOW) && found.before(best) {
                best = Some(found);
            }
        }
        best
    }

    /// Moves the lines of a processor.
    fn tell(&self, cpu: usize, cx: &mut Cx) {
        let group = self.ready(cpu).map(|f| f.group);
        let mut set = |kind: Out, high| cx.set(self.setup.out(kind, cpu as u16), high);
        set(Out::Fiq, group == Some(ZERO));
        set(if self.setup.security { Out::Low } else { Out::Irq }, group == Some(LOW));
        set(Out::Secure, group == Some(SECURE));
        if self.setup.virtualization {
            let v = self.virtual_lines(cpu);
            set(Out::VirtualIrq, v.irq);
            set(Out::VirtualFiq, v.fiq);
            set(Out::Maintenance, v.maintenance);
        }
    }
    /// After a change in the common ones.
    fn tell_all(&mut self, cx: &mut Cx) {
        self.sort();
        (0..self.s.cpus.len()).for_each(|cpu| self.tell(cpu, cx));
    }
    /// After a change in one interrupt: only those whose first one is another now have something to hear.
    fn changed(&mut self, irq: usize, cpu: usize, cx: &mut Cx) {
        if irq >= OF_EACH {
            let before = self.first.clone();
            self.sort();
            for n in (0..before.len()).filter(|n| *n != cpu && before[*n] != self.first[*n]) {
                self.tell(n, cx);
            }
        }
        self.tell(cpu, cx);
    }

    fn words(&mut self, w: usize) -> Words<'_> {
        let s = &mut self.s;
        Words {
            group: &mut s.group[w],
            modifier: &mut s.modifier[w],
            enabled: &mut s.enabled[w],
            pending: &mut s.pending[w],
            active: &mut s.active[w],
            level: s.level[w],
            edge: s.edge[w],
            access: [s.access[2 * w], s.access[2 * w + 1]],
        }
    }
    fn own_words(&mut self, cpu: usize) -> Words<'_> {
        let c = &mut self.s.cpus[cpu];
        Words { group: &mut c.group, modifier: &mut c.modifier, enabled: &mut c.enabled, pending: &mut c.pending, active: &mut c.active, level: c.level, edge: c.edge, access: [c.access, 0] }
    }

    /// A common interrupt is seen from that side.
    fn mine(&self, irq: usize, low: bool, least: u32) -> bool {
        !low || self.s.group[irq / 32] >> (irq % 32) & 1 != 0 || least > 0 && self.s.access[irq / 16] >> (irq % 16 * 2) & 3 >= least
    }
    fn common(&self, irq: usize) -> bool {
        (OF_EACH..self.irqs()).contains(&irq)
    }

    fn read_distributor(&mut self, at: u64, low: bool) -> u32 {
        let sides = self.sides();
        if let Some((what, _, w)) = register(at) {
            return if (1..self.irqs() / 32).contains(&w) { self.words(w).read(what, sides, low) } else { 0 };
        }
        match at {
            0x0000 if low => self.s.ctlr & ctlr::LOW | ctlr::ROUTES_SECURE,
            0x0000 => self.s.ctlr,
            // Affinities of four parts, numbers of 16 bits, and no interrupt that goes to any one.
            0x0004 => 3 << 24 | (NUMBER_BITS - 1) << 19 | u32::from(self.setup.messages) << 17 | u32::from(sides) << 10 | (u32::from(self.setup.irqs) / 32 - 1),
            0x0008 => MADE_BY,
            0x0400..=0x07ff => (0..4).fold(0, |all, n| all | u32::from(self.read_priority((at - 0x400) as usize + n, low)) << (8 * n)),
            0x0c00..=0x0cff => {
                let first = (at - 0xc00) as usize * 4;
                (first..first + 16).filter(|irq| self.common(*irq) && self.mine(*irq, low, 0)).fold(0, |all, irq| all | (self.s.edge[irq / 32] >> (irq % 32) & 1) << (irq % 16 * 2 + 1))
            }
            0x0e00..=0x0eff if sides && !low => self.s.access.get((at - 0xe00) as usize / 4).copied().unwrap_or(0),
            0x6100..=0x7fff => {
                let irq = (at - 0x6000) as usize / 8;
                if self.common(irq) && self.mine(irq, low, 3) { half(self.s.routes[irq], at & 4 != 0) } else { 0 }
            }
            0xffd0..=0xffff => identity(at, 0x92),
            _ => 0,
        }
    }
    fn read_priority(&self, irq: usize, low: bool) -> u8 {
        match self.s.priority.get(irq) {
            Some(p) if self.common(irq) && self.mine(irq, low, 0) => {
                if low { seen_low(*p) } else { *p }
            }
            _ => 0,
        }
    }
    fn write_priority(&mut self, irq: usize, value: u8, low: bool) {
        if self.common(irq) && self.mine(irq, low, 0) {
            self.s.priority[irq] = if low { written_low(value) } else { value };
        }
    }
    fn write_distributor(&mut self, at: u64, value: u32, low: bool) {
        let sides = self.sides();
        if let Some((what, sets, w)) = register(at) {
            if (1..self.irqs() / 32).contains(&w) {
                self.words(w).write(what, sets, value, sides, low);
            }
            return;
        }
        match at {
            0x0000 => {
                let mut may = ctlr::LOW;
                if !low {
                    may |= ctlr::ZERO | if sides { ctlr::SECURE | ctlr::ONE_SIDE } else { 0 };
                }
                // That there is one side is not taken back.
                self.s.ctlr = self.s.ctlr & !may | value & may;
                if !self.sides() {
                    self.s.ctlr &= !(ctlr::SECURE | ctlr::ROUTES ^ ctlr::ROUTES_SECURE);
                }
            }
            0x0400..=0x07ff => (0..4).for_each(|n| self.write_priority((at - 0x400) as usize + n, (value >> (8 * n)) as u8, low)),
            0x0c00..=0x0cff => {
                let first = (at - 0xc00) as usize * 4;
                for irq in first..first + 16 {
                    if self.common(irq) && self.mine(irq, low, 0) {
                        put(&mut self.s.edge[irq / 32], 1 << (irq % 32), value >> (irq % 16 * 2 + 1) & 1 != 0);
                    }
                }
            }
            0x0e00..=0x0eff if sides && !low => {
                // Those of the processors are in their redistributors.
                if let Some(a) = self.s.access.get_mut((at - 0xe00) as usize / 4).filter(|_| at >= 0xe08) {
                    *a = value;
                }
            }
            0x6100..=0x7fff => {
                let irq = (at - 0x6000) as usize / 8;
                if self.common(irq) && self.mine(irq, low, 3) {
                    self.s.routes[irq] = put_half(self.s.routes[irq], at & 4 != 0, value) & (interface::AFFINITY | 1 << 31);
                    self.goes[irq] = self.find(self.s.routes[irq] & interface::AFFINITY);
                }
            }
            _ => {}
        }
    }

    /// What a redistributor says of itself.
    fn kind(&self, cpu: usize) -> u64 {
        // The last one of its region, and one table of messages for all those that have the same affinity 3.
        let mut end = 0;
        let last = self.setup.regions.iter().any(|n| {
            end += usize::from(*n);
            end == cpu + 1
        });
        let affinity = self.setup.cpus[cpu];
        let affinity = affinity & 0xff_ffff | (affinity >> 32 & 0xff) << 24;
        affinity << 32 | 1 << 24 | (cpu as u64) << 8 | u64::from(last) << 4 | u64::from(self.setup.messages)
    }
    fn read_redistributor(&mut self, cpu: usize, at: u64, low: bool) -> u32 {
        let sides = self.sides();
        if let Some((what, _, w)) = at.checked_sub(0x1_0000).and_then(register) {
            return if w == 0 { self.own_words(cpu).read(what, sides, low) } else { 0 };
        }
        let c = &self.s.cpus[cpu];
        let mine = |n: u32| !low || c.group >> n & 1 != 0;
        match at {
            0x0_0000 => u32::from(c.takes) | u32::from(self.setup.messages) << 1,
            0x0_0004 => MADE_BY,
            0x0_0008 | 0x0_000c => half(self.kind(cpu), at & 4 != 0),
            0x0_0014 if !low => if c.asleep { 6 } else { 0 },
            0x0_0070 | 0x0_0074 => half(c.properties, at & 4 != 0),
            0x0_0078 | 0x0_007c => half(c.waits, at & 4 != 0),
            0x0_ffd0..=0x0_ffff | 0x1_ffd0..=0x1_ffff => identity(at & 0xffff, 0x93),
            0x1_0400..=0x1_041f => (0..4).fold(0, |all, n| all | u32::from(self.read_own_priority(cpu, (at & 0x1f) as usize + n, low)) << (8 * n)),
            0x1_0c00 | 0x1_0c04 => (0..16).map(|n| (n, n + if at & 4 != 0 { 16 } else { 0 })).filter(|(_, irq)| mine(*irq)).fold(0, |all, (n, irq)| all | (c.edge >> irq & 1) << (2 * n + 1)),
            0x1_0e00 if sides && !low => c.access,
            _ => 0,
        }
    }
    fn read_own_priority(&self, cpu: usize, irq: usize, low: bool) -> u8 {
        let c = &self.s.cpus[cpu];
        match c.priority.get(irq) {
            Some(p) if !low => *p,
            Some(p) if c.group >> irq & 1 != 0 => seen_low(*p),
            _ => 0,
        }
    }
    fn write_own_priority(&mut self, cpu: usize, irq: usize, value: u8, low: bool) {
        let c = &mut self.s.cpus[cpu];
        let mine = !low || c.group.checked_shr(irq as u32).unwrap_or(0) & 1 != 0;
        if let Some(p) = c.priority.get_mut(irq).filter(|_| mine) {
            *p = if low { written_low(value) } else { value };
        }
    }
    fn write_redistributor(&mut self, cpu: usize, at: u64, value: u32, low: bool, cx: &mut Cx) {
        let sides = self.sides();
        if let Some((what, sets, w)) = at.checked_sub(0x1_0000).and_then(register) {
            if w == 0 {
                self.own_words(cpu).write(what, sets, value, sides, low);
            }
            return;
        }
        let c = &mut self.s.cpus[cpu];
        match at {
            0x0_0000 if self.setup.messages => {
                let takes = value & 1 != 0;
                if std::mem::replace(&mut c.takes, takes) != takes {
                    self.look(cpu, cx);
                }
            }
            0x0_0014 if !low => c.asleep = value & 2 != 0,
            // The tables do not move while they are used.
            0x0_0070 | 0x0_0074 if self.setup.messages && !c.takes => c.properties = put_half(c.properties, at & 4 != 0, value) & PROPERTIES,
            0x0_0078 | 0x0_007c if self.setup.messages && !c.takes => c.waits = put_half(c.waits, at & 4 != 0, value) & WAITS,
            0x1_0400..=0x1_041f => (0..4).for_each(|n| self.write_own_priority(cpu, (at & 0x1f) as usize + n, (value >> (8 * n)) as u8, low)),
            0x1_0c04 => {
                for n in 0..16 {
                    let bit = 1 << (n + 16);
                    if !low || c.group & bit != 0 {
                        put(&mut c.edge, bit, value >> (2 * n + 1) & 1 != 0);
                    }
                }
            }
            0x1_0e00 if sides && !low => c.access = value,
            _ => {}
        }
    }

    /// How many numbers of messages the tables of a processor have room for.
    fn room(&self, cpu: usize) -> u32 {
        let c = &self.s.cpus[cpu];
        if c.takes { 1 << ((c.properties & 0x1f) as u32 + 1).min(NUMBER_BITS) } else { 0 }
    }
    /// Where what they are like is, from the first one, and where the bits of those that wait are, from the number 0.
    fn tables(&self, cpu: usize) -> (u64, u64) {
        let c = &self.s.cpus[cpu];
        (c.properties & 0x000f_ffff_ffff_f000, c.waits & 0x000f_ffff_ffff_0000)
    }
    /// What a byte of the table says: its priority, if it is on.
    fn priority(&self, byte: u8) -> Option<u8> {
        let priority = byte & 0xfc;
        (byte & 1 != 0).then_some(if self.sides() { written_low(priority) } else { priority })
    }
    /// Looks in the whole table for the first of the messages that wait.
    fn look(&mut self, cpu: usize, cx: &mut Cx) {
        let (like, waits) = self.tables(cpu);
        let mut best: Option<(u32, u8)> = None;
        // Each time 2048 of them, for that is done with each one that is taken: a table that is empty is a few reads.
        for first in (MESSAGES..self.room(cpu)).step_by(2048) {
            let mut there = [0; 256];
            if cx.memory().read(waits + u64::from(first / 8), &mut there).is_err() || there == [0; 256] {
                continue;
            }
            for (first, there) in (first..).step_by(256).zip(there.chunks(32)).filter(|(_, t)| t.iter().any(|b| *b != 0)) {
                let mut are = [0; 256];
                if cx.memory().read(like + u64::from(first - MESSAGES), &mut are).is_err() {
                    continue;
                }
                for (n, byte) in are.into_iter().enumerate().filter(|(n, _)| there[n / 8] >> (n % 8) & 1 != 0) {
                    if let Some(p) = self.priority(byte).filter(|p| best.is_none_or(|b| *p < b.1)) {
                        best = Some((first + n as u32, p));
                    }
                }
            }
        }
        self.s.cpus[cpu].message = best;
    }
    /// Notes in the table that one waits or not, and says if that is a change.
    fn note(&self, cpu: usize, irq: u32, waits: bool, cx: &mut Cx) -> bool {
        if !(MESSAGES..self.room(cpu)).contains(&irq) {
            return false;
        }
        let at = self.tables(cpu).1 + u64::from(irq / 8);
        let mut byte = [0];
        if cx.memory().read(at, &mut byte).is_err() {
            return false;
        }
        let bit = 1 << (irq % 8);
        let new = if waits { byte[0] | bit } else { byte[0] & !bit };
        new != byte[0] && cx.memory().write(at, &[new]).is_ok()
    }
    fn set_message(&mut self, cpu: usize, irq: u32, waits: bool, cx: &mut Cx) {
        if !self.note(cpu, irq, waits, cx) {
            return;
        }
        if !waits {
            if self.s.cpus[cpu].message.is_some_and(|m| m.0 == irq) {
                self.look(cpu, cx);
            }
            return;
        }
        let mut byte = [0];
        let read = cx.memory().read(self.tables(cpu).0 + u64::from(irq - MESSAGES), &mut byte).is_ok();
        if let Some(p) = self.priority(byte[0]).filter(|_| read) {
            let m = &mut self.s.cpus[cpu].message;
            if m.is_none_or(|(i, q)| (p, irq) < (q, i)) {
                *m = Some((irq, p));
            }
        }
    }
    fn move_all(&mut self, from: usize, to: usize, cx: &mut Cx) {
        let room = self.room(from).min(self.room(to));
        if from == to {
            return;
        }
        let (a, b) = (self.tables(from).1, self.tables(to).1);
        for first in (MESSAGES / 8..room / 8).step_by(256) {
            let (mut these, mut those) = ([0; 256], [0; 256]);
            let at = u64::from(first);
            if cx.memory().read(a + at, &mut these).is_err() || these == [0; 256] || cx.memory().read(b + at, &mut those).is_err() {
                continue;
            }
            those.iter_mut().zip(these).for_each(|(b, a)| *b |= a);
            if cx.memory().write(b + at, &those).is_ok() {
                let _ = cx.memory().write(a + at, &[0; 256]);
            }
        }
        self.look(from, cx);
        self.look(to, cx);
    }

    /// Which processor a place in an area of redistributors is of, and which place of it.
    fn redistributor(&self, region: usize, at: u64) -> Option<(usize, u64)> {
        let before: usize = self.setup.regions.iter().take(region).map(|n| usize::from(*n)).sum();
        let cpu = before + (at / REDISTRIBUTOR) as usize;
        (cpu < self.s.cpus.len()).then_some((cpu, at % REDISTRIBUTOR))
    }
    fn whose(&self, area: u16) -> Seen {
        let each = self.setup.areas(true);
        match area.checked_sub(self.setup.registers(0)) {
            Some(cpu) => Seen::Registers(cpu.into()),
            None => {
                let low = self.sides() && area < each;
                match area % each {
                    0 => Seen::Distributor(low),
                    n => Seen::Redistributors(usize::from(n) - 1, low),
                }
            }
        }
    }
}

/// What an area is, and whether it hides what is secure.
enum Seen {
    Distributor(bool),
    Redistributors(usize, bool),
    Registers(usize),
}

impl Device for Gic {
    const NAME: &'static str = "arm-gicv3";
    type Setup = GicSetup;
    type State = GicState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "num-cpu", kind: "number", about: "how many processors" },
        Opt { name: "num-irq", kind: "number", about: "how many interrupts, with the 32 of each processor" },
        Opt { name: "has-lpi", kind: "yes", about: "it takes messages" },
        Opt { name: "has-security-extensions", kind: "yes", about: "it has a secure side" },
    ];
    fn setup(o: &Options) -> Result<GicSetup, Refused> {
        let cpus = o.fitting::<u16>("num-cpu")?.unwrap_or(1);
        let of = GicSetup::default();
        Ok(GicSetup {
            cpus: (0..cpus).map(|n| u64::from(n / 16) << 8 | u64::from(n % 16)).collect(),
            regions: vec![cpus],
            irqs: o.fitting("num-irq")?.unwrap_or(of.irqs),
            messages: o.yes("has-lpi")?.unwrap_or(false),
            security: o.yes("has-security-extensions")?.unwrap_or(false),
            ..of
        })
    }
    fn new(setup: GicSetup) -> Result<Self, Refused> {
        let no = |why: String| Err(Refused::new(why));
        if setup.cpus.is_empty() {
            return no("num-cpu must be at least 1".into());
        }
        if setup.cpus.len() > MOST_CPUS {
            return no(format!("there are {} processors, and no more than {MOST_CPUS} fit here", setup.cpus.len()));
        }
        if setup.irqs > MOST {
            return no(format!("requested {} interrupt lines exceeds GIC maximum {MOST}", setup.irqs));
        }
        if usize::from(setup.irqs) < OF_EACH {
            return no(format!("requested {} interrupt lines is below GIC minimum 32", setup.irqs));
        }
        if !setup.irqs.is_multiple_of(32) {
            return no(format!("{} interrupt lines unsupported: not divisible by 32", setup.irqs));
        }
        let room: u32 = setup.regions.iter().map(|n| u32::from(*n)).sum();
        if room as usize != setup.cpus.len() || setup.regions.contains(&0) {
            return no(format!("Capacity of the redist regions({room}) does not match the number of vcpus({})", setup.cpus.len()));
        }
        if !(4..=8).contains(&setup.priority_bits) {
            return no(format!("a processor has from 4 to 8 bits of priority, and not {}", setup.priority_bits));
        }
        let mut places: Vec<(u64, u16)> = setup.cpus.iter().copied().zip(0..).collect();
        places.sort_unstable();
        if places.windows(2).any(|w| w[0].0 == w[1].0) || places.iter().any(|p| p.0 & !interface::AFFINITY != 0) {
            return no("two processors have the same affinity, or one has bits that no affinity has".into());
        }
        let mut gic = Gic { s: setup.new_state(), first: vec![None; setup.cpus.len()], goes: Vec::new(), places, setup };
        gic.routes();
        Ok(gic)
    }
    fn shape(&self) -> Shape {
        let memory = |name, size| Area::new(name, size).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight);
        let mut areas = Vec::new();
        for _ in 0..1 + usize::from(self.setup.security) {
            areas.push(memory("gicv3_dist", DISTRIBUTOR));
            areas.extend(self.setup.regions.iter().map(|n| memory("gicv3_redist_region", u64::from(*n) * REDISTRIBUTOR)));
        }
        areas.extend(self.setup.cpus.iter().map(|_| Area::new("gicv3_registers", REGISTERS).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)));
        let cpus = self.setup.cpus.len() as u16;
        Shape {
            areas,
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: self.setup.from_its() }, Lines { name: "messages", first: self.setup.from_its(), count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: cpus * OUTS }],
        }
    }
    fn state(&mut self) -> &mut GicState {
        &mut self.s
    }
    fn check(&self, s: &GicState) -> Result<(), Refused> {
        let new = self.setup.new_state();
        let words = [&s.group, &s.modifier, &s.enabled, &s.pending, &s.active, &s.level, &s.edge].iter().all(|v| v.len() == new.group.len());
        if !words || s.access.len() != new.access.len() || s.priority.len() != new.priority.len() || s.routes.len() != new.routes.len() || s.cpus.len() != new.cpus.len() {
            return Err(Refused::new("it is of another number of interrupts or of processors"));
        }
        let routes = s.routes.iter().all(|r| r & !(interface::AFFINITY | 1 << 31) == 0);
        let sides = s.ctlr & ctlr::ONE_SIDE == 0;
        let groups = ctlr::ZERO | ctlr::LOW | if sides { ctlr::SECURE } else { 0 };
        let control = s.ctlr & !groups == if sides { ctlr::ROUTES } else { ctlr::ONE_SIDE | ctlr::ROUTES_SECURE } && (self.setup.security || !sides);
        if routes && control && s.cpus.iter().all(|c| self.can_be(c)) { Ok(()) } else { Err(Refused::new("its interrupts are in a state that cannot be")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.routes();
        self.tell_all(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = self.setup.new_state();
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let at = place.at;
        match self.whose(place.area) {
            Seen::Distributor(low) => match size {
                Size::Four => self.read_distributor(at, low).into(),
                Size::One if (0x400..0x800).contains(&at) => self.read_priority((at - 0x400) as usize, low).into(),
                Size::Eight if (0x6100..0x8000).contains(&at) => u64::from(self.read_distributor(at, low)) | u64::from(self.read_distributor(at + 4, low)) << 32,
                _ => 0,
            },
            Seen::Redistributors(region, low) => {
                let Some((cpu, at)) = self.redistributor(region, at) else { return 0 };
                match size {
                    Size::Four => self.read_redistributor(cpu, at, low).into(),
                    Size::One if (0x1_0400..0x1_0420).contains(&at) => self.read_own_priority(cpu, (at & 0x1f) as usize, low).into(),
                    Size::Eight if matches!(at, 0x08 | 0x70 | 0x78) => u64::from(self.read_redistributor(cpu, at, low)) | u64::from(self.read_redistributor(cpu, at + 4, low)) << 32,
                    _ => 0,
                }
            }
            Seen::Registers(cpu) => self.read_register(cpu, at, cx),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let at = place.at;
        match self.whose(place.area) {
            Seen::Distributor(low) => {
                match size {
                    Size::Four => self.write_distributor(at, value as u32, low),
                    Size::One if (0x400..0x800).contains(&at) => self.write_priority((at - 0x400) as usize, value as u8, low),
                    Size::Eight if (0x6100..0x8000).contains(&at) => {
                        self.write_distributor(at, value as u32, low);
                        self.write_distributor(at + 4, half(value, true), low);
                    }
                    _ => return,
                }
                self.tell_all(cx);
            }
            Seen::Redistributors(region, low) => {
                let Some((cpu, at)) = self.redistributor(region, at) else { return };
                match size {
                    Size::Four => self.write_redistributor(cpu, at, value as u32, low, cx),
                    Size::One if (0x1_0400..0x1_0420).contains(&at) => self.write_own_priority(cpu, (at & 0x1f) as usize, value as u8, low),
                    Size::Eight if matches!(at, 0x70 | 0x78) => {
                        self.write_redistributor(cpu, at, value as u32, low, cx);
                        self.write_redistributor(cpu, at + 4, half(value, true), low, cx);
                    }
                    _ => return,
                }
                self.tell(cpu, cx);
            }
            Seen::Registers(cpu) => self.write_register(cpu, at, value, cx),
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (line, common) = (usize::from(line), self.irqs() - OF_EACH);
        let (irq, cpu) = if line < common { (line + OF_EACH, 0) } else { ((line - common) % OF_EACH, (line - common) / OF_EACH) };
        let bit = 1u32 << (irq % 32);
        // Those that are sent have no line.
        if cpu >= self.s.cpus.len() || irq < OF_EACH && bit & SENT != 0 {
            return;
        }
        let w = irq / 32;
        let (level, pending, edge) = if irq < OF_EACH {
            let c = &mut self.s.cpus[cpu];
            (&mut c.level, &mut c.pending, c.edge)
        } else {
            (&mut self.s.level[w], &mut self.s.pending[w], self.s.edge[w])
        };
        if (*level & bit != 0) == high {
            return;
        }
        put(level, bit, high);
        if high && edge & bit != 0 {
            *pending |= bit;
        }
        self.changed(irq, cpu, cx);
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        let (cpu, irq, to) = ((at & 0xffff_ffff) as usize, data as u32, (data >> 32) as usize);
        let cpus = self.s.cpus.len();
        if line != self.setup.from_its() || cpu >= cpus {
            return;
        }
        match at >> 32 << 32 {
            its::SET => self.set_message(cpu, irq, true, cx),
            its::CLEAR => self.set_message(cpu, irq, false, cx),
            its::MOVE if to < cpus && to != cpu => {
                if self.note(cpu, irq, false, cx) {
                    self.look(cpu, cx);
                    self.set_message(to, irq, true, cx);
                    self.tell(to, cx);
                }
            }
            its::MOVE_ALL if to < cpus => {
                self.move_all(cpu, to, cx);
                self.tell(to, cx);
            }
            its::LOOK => self.look(cpu, cx),
            _ => return,
        }
        self.tell(cpu, cx);
    }
}
