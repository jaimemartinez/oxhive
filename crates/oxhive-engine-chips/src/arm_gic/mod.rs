// Spec: docs/engine-specs/arm-gicv2.md
// Public: ARM IHI 0048B, GIC Architecture Specification, version 2; ARM DDI 0360, ARM11 MPCore TRM, chapter 10
//! The interrupt controller of ARM, of architectures 1 and 2 and the older one of the ARM11 MPCore, for up to 8 processors, with its two sides of security and the part for a guest of the guest.
//!
//! Some of its registers are others for each processor, and others in each side. Nobody tells a device who reads: so each processor has pieces of its own here, one for each side, that its board puts where that
//! processor looks and nobody else does (`Gic::views`). The first ones are for who is no processor, a debugger or a test: they are those of processor 0, in the side that is not secure.
//!
//! The bits of interrupts 0 to 31 are of each processor: those words come first, one for each of eight processors, and then one for each 32 of the common ones.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;
mod virt;

pub static KIND: Kind = Kind::of::<Gic>();

pub const CPUS: usize = 8;
/// The interrupts that are of each processor, and those of them that one processor sends to another.
pub const OF_EACH: usize = 32;
const SENT: usize = 16;
const MOST: u16 = 1020;
/// It is no interrupt, or it is one of the other group.
const NONE: u32 = 1023;
const OTHER_GROUP: u32 = 1022;
/// Nothing runs: less than any priority.
const IDLE: u32 = 0x100;
const APRS: usize = 4;
pub const LISTS: usize = 4;

state! {
    pub struct GicState: "arm_gic", version 1 {
        /// Bit 0 lets group 0 through, and bit 1 group 1.
        ctlr: u32,
        enabled: Vec<u32>,
        /// Asked for by an edge, or by a write. What a line holds is in `level`.
        pending: Vec<u32>,
        active: Vec<u32>,
        level: Vec<u32>,
        edge: Vec<u32>,
        /// Only version 0: it goes to one of the processors, and not to each.
        model: Vec<u32>,
        group: Vec<u32>,
        /// Of the common ones.
        targets: Vec<u8>,
        /// Those of each processor first, 32 for each one, and then the common ones.
        priority: Vec<u8>,
        /// Who has sent each of the 16, for each processor.
        senders: Vec<u8>,
        cpu_ctlr: [u32; 8],
        mask: [u8; 8],
        bpr: [u8; 8],
        abpr: [u8; 8],
        /// What runs, by its group.
        apr: Vec<u32>,
        nsapr: Vec<u32>,
        hyp_control: [u32; 8],
        lists: Vec<u32>,
        hyp_apr: [u32; 8],
        virt_ctlr: [u32; 8],
        virt_mask: [u8; 8],
        virt_bpr: [u8; 8],
        virt_abpr: [u8; 8],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GicSetup {
    pub cpus: u8,
    /// With the 32 of each processor.
    pub irqs: u16,
    /// 1, 2, or 0 for the ARM11 MPCore.
    pub revision: u8,
    pub security: bool,
    pub virtualization: bool,
    pub priority_bits: u8,
    /// It starts as a firmware would leave it for a kernel of the side that is not secure.
    pub nonsecure: bool,
}

impl Default for GicSetup {
    fn default() -> Self {
        GicSetup { cpus: 1, irqs: 32, revision: 1, security: false, virtualization: false, priority_bits: 8, nonsecure: false }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Distributor,
    Interface,
    Hypervisor,
    Virtual,
}

/// One of its areas: they are numbered in the order of `Gic::views`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct View {
    pub what: What,
    pub cpu: u8,
    pub secure: bool,
    /// Only for that processor. If not, anybody may see it.
    pub own: bool,
    pub len: u64,
}

impl GicSetup {
    /// Its areas. First those of who is no processor, one of each kind; then the interface of each processor, that all may reach, and its part for the hypervisor; and then those that each processor sees by itself, that are to be placed over
    /// the first ones.
    pub fn views(&self) -> Vec<View> {
        let interface = if self.revision == 2 { 0x2000 } else { 0x100 };
        let mut kinds = vec![(What::Distributor, 0x1000), (What::Interface, interface)];
        if self.virtualization {
            kinds.extend([(What::Hypervisor, 0x1000), (What::Virtual, 0x2000)]);
        }
        let view = |what, cpu, secure, own, len| View { what, cpu, secure, own, len };
        let mut all: Vec<View> = kinds.iter().map(|(what, len)| view(*what, 0, false, false, *len)).collect();
        all.extend((0..self.cpus).map(|cpu| view(What::Interface, cpu, false, false, 0x100)));
        if self.virtualization {
            all.extend((0..self.cpus).map(|cpu| view(What::Hypervisor, cpu, false, false, 0x200)));
        }
        for cpu in 0..self.cpus {
            for (what, len) in &kinds {
                all.push(view(*what, cpu, false, true, *len));
                if self.security && matches!(what, What::Distributor | What::Interface) {
                    all.push(view(*what, cpu, true, true, *len));
                }
            }
        }
        all
    }
    /// The line in of a common interrupt, from 32 on, or of one of a processor.
    pub fn line(&self, irq: u16, cpu: u8) -> u16 {
        let each = OF_EACH as u16;
        if irq >= each { irq - each } else { self.irqs - each + each * u16::from(cpu) + irq }
    }
    /// The first line out of a kind: IRQ, FIQ, those of the guest of the guest, and that of its hypervisor. There is one for each processor.
    pub fn out(&self, kind: Out) -> u16 {
        kind as u16 * u16::from(self.cpus)
    }

    fn new_state(&self) -> GicState {
        let words = CPUS + usize::from(self.irqs) / 32 - 1;
        let none = vec![0; words];
        let first = |value: u32| (0..words).map(|n| if n < CPUS { value } else { 0 }).collect::<Vec<u32>>();
        let nonsecure = self.nonsecure && self.security;
        let priority = if nonsecure { 0x80 } else { 0 };
        GicState {
            ctlr: 0,
            enabled: first(0xffff),
            pending: none.clone(),
            active: none.clone(),
            level: none.clone(),
            edge: first(0xffff),
            model: none.clone(),
            group: if nonsecure { vec![u32::MAX; words] } else { none },
            targets: vec![if self.cpus == 1 { 1 } else { 0 }; usize::from(self.irqs) - OF_EACH],
            priority: vec![priority; CPUS * OF_EACH + usize::from(self.irqs) - OF_EACH],
            senders: vec![0; SENT * CPUS],
            cpu_ctlr: [0; CPUS],
            mask: [if self.revision == 0 { 0xf0 } else { priority }; CPUS],
            bpr: [self.least(); CPUS],
            abpr: [self.least() + 1; CPUS],
            apr: vec![0; APRS * CPUS],
            nsapr: vec![0; APRS * CPUS],
            hyp_control: [0; CPUS],
            lists: vec![0; LISTS * CPUS],
            hyp_apr: [0; CPUS],
            virt_ctlr: [0; CPUS],
            virt_mask: [0; CPUS],
            virt_bpr: [virt::LEAST; CPUS],
            virt_abpr: [virt::LEAST + 1; CPUS],
        }
    }
    /// The lowest binary point.
    fn least(&self) -> u8 {
        (8 - self.priority_bits).min(3)
    }
    /// The bits that a priority has.
    fn kept(&self) -> u8 {
        0xff << (8 - self.priority_bits)
    }
    fn groups(&self) -> bool {
        self.revision == 2 || self.security
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Out {
    Irq,
    Fiq,
    VirtualIrq,
    VirtualFiq,
    Maintenance,
}

pub struct Gic {
    setup: GicSetup,
    views: Vec<View>,
    s: GicState,
}

/// Who reads or writes.
#[derive(Clone, Copy)]
struct Who {
    cpu: usize,
    /// It is of the side that is not secure, and there is another one.
    low: bool,
}

/// Where the bit of an interrupt is, for a processor.
fn at(irq: usize, cpu: usize) -> (usize, u32) {
    (word(irq / 32, cpu), 1 << (irq % 32))
}
fn word(word: usize, cpu: usize) -> usize {
    if word == 0 { cpu } else { CPUS - 1 + word }
}
fn has(bits: &[u32], (word, bit): (usize, u32)) -> bool {
    bits[word] & bit != 0
}
fn put(bits: &mut [u32], (word, bit): (usize, u32), on: bool) {
    bits[word] = if on { bits[word] | bit } else { bits[word] & !bit };
}
/// The most urgent of what runs: the lowest bit.
fn lowest(all: &[u32]) -> Option<usize> {
    all.iter().enumerate().find(|(_, w)| **w != 0).map(|(n, w)| n * 32 + w.trailing_zeros() as usize)
}
fn drop_lowest(all: &mut [u32]) -> bool {
    all.iter_mut().find(|w| **w != 0).map(|w| *w &= *w - 1).is_some()
}
/// A priority as the side that is not secure sees it, that has only the lower half of them.
fn seen_low(priority: u8) -> u8 {
    if priority & 0x80 == 0 { 0 } else { priority << 1 }
}
fn written_low(value: u8) -> u8 {
    0x80 | value >> 1
}

impl Gic {
    fn irqs(&self) -> usize {
        self.setup.irqs.into()
    }
    fn priority_at(&self, irq: usize, cpu: usize) -> usize {
        if irq < OF_EACH { cpu * OF_EACH + irq } else { (CPUS - 1) * OF_EACH + irq }
    }
    fn in_group_1(&self, irq: usize, cpu: usize) -> bool {
        has(&self.s.group, at(irq, cpu))
    }
    /// Those of a word that ask, on or not.
    fn asks(&self, word: usize) -> u32 {
        // In version 0 what a line asks was noted when it went up.
        let held = if self.setup.revision == 0 { 0 } else { self.s.level[word] & !self.s.edge[word] };
        self.s.pending[word] | held
    }
    /// The interrupt that goes first for a processor, and its priority.
    fn best(&self, cpu: usize) -> Option<(usize, u8)> {
        let ctlr = self.s.cpu_ctlr[cpu];
        let lets = |group: u32| self.s.ctlr >> group & ctlr >> group & 1 != 0;
        let (zero, one) = (lets(0), lets(1));
        if !zero && !one {
            return None;
        }
        let mut best: Option<(usize, u8)> = None;
        for n in 0..self.irqs() / 32 {
            let w = word(n, cpu);
            let group = self.s.group[w];
            let let_through = if one { group } else { 0 } | if zero { !group } else { 0 };
            let mut left = self.asks(w) & self.s.enabled[w] & !self.s.active[w] & let_through;
            while left != 0 {
                let irq = n * 32 + left.trailing_zeros() as usize;
                left &= left - 1;
                if irq >= OF_EACH && self.s.targets[irq - OF_EACH] >> cpu & 1 == 0 {
                    continue;
                }
                let priority = self.s.priority[self.priority_at(irq, cpu)];
                if best.is_none_or(|(_, p)| priority < p) {
                    best = Some((irq, priority));
                }
            }
        }
        best
    }
    /// The part of a priority that counts to interrupt another one.
    fn urgent(&self, priority: u8, group_1: bool, cpu: usize) -> u8 {
        let common = self.s.cpu_ctlr[cpu] & cpu_ctlr::COMMON_POINT != 0;
        let below = if group_1 && !common { self.s.abpr[cpu].max(1) } else { self.s.bpr[cpu] + 1 };
        priority & 0xffu8.checked_shl(below.into()).unwrap_or(0)
    }
    /// The priority of what runs.
    fn running(&self, cpu: usize) -> u32 {
        let of = |all: &[u32]| lowest(&all[cpu * APRS..][..APRS]).map(|n| (n as u32) << (self.setup.least() + 1));
        of(&self.s.apr).into_iter().chain(of(&self.s.nsapr)).min().unwrap_or(IDLE)
    }
    /// The one that a processor could take now.
    fn ready(&self, cpu: usize) -> Option<(usize, u8)> {
        let (irq, priority) = self.best(cpu)?;
        let group = self.in_group_1(irq, cpu);
        (priority < self.s.mask[cpu] && u32::from(self.urgent(priority, group, cpu)) < self.running(cpu)).then_some((irq, priority))
    }
    fn tell(&self, cx: &mut Cx) {
        for cpu in 0..usize::from(self.setup.cpus) {
            let group = self.ready(cpu).map(|(irq, _)| self.in_group_1(irq, cpu));
            let fast = group == Some(false) && self.s.cpu_ctlr[cpu] & cpu_ctlr::FAST != 0;
            let mut set = |kind: Out, high| cx.set(self.setup.out(kind) + cpu as u16, high);
            set(Out::Irq, group.is_some() && !fast);
            set(Out::Fiq, fast);
            if self.setup.virtualization {
                let v = self.virtual_lines(cpu);
                set(Out::VirtualIrq, v.irq);
                set(Out::VirtualFiq, v.fiq);
                set(Out::Maintenance, v.maintenance);
            }
        }
    }

    /// What is answered to who asks for the first one: its number, and who sent it.
    fn first(&self, who: Who, other: bool, found: Option<(usize, u8)>) -> Result<(usize, u8), u32> {
        let (irq, priority) = found.ok_or(NONE)?;
        let group_1 = self.in_group_1(irq, who.cpu);
        if (who.low || other) && !group_1 {
            return Err(NONE);
        }
        let both = self.s.cpu_ctlr[who.cpu] & cpu_ctlr::BOTH != 0;
        if group_1 && self.setup.groups() && !who.low && !other && !both {
            return Err(OTHER_GROUP);
        }
        Ok((irq, priority))
    }
    fn number(&self, irq: usize, cpu: usize) -> u32 {
        let from = if irq < SENT { self.s.senders[irq * CPUS + cpu].trailing_zeros() & 7 } else { 0 };
        irq as u32 | from << 10
    }
    fn take(&mut self, who: Who, other: bool) -> u32 {
        let cpu = who.cpu;
        let (irq, priority) = match self.first(who, other, self.ready(cpu)) {
            Ok(found) => found,
            Err(why) => return why,
        };
        let number = self.number(irq, cpu);
        let place = at(irq, cpu);
        if irq < SENT {
            // One for each who sent it.
            let from = &mut self.s.senders[irq * CPUS + cpu];
            *from &= from.wrapping_sub(1);
            put(&mut self.s.pending, place, *from != 0);
        } else {
            put(&mut self.s.pending, place, false);
        }
        put(&mut self.s.active, place, true);
        let group = self.in_group_1(irq, cpu);
        let level = usize::from(self.urgent(priority, group, cpu)) >> (self.setup.least() + 1);
        let runs = if group { &mut self.s.nsapr } else { &mut self.s.apr };
        runs[cpu * APRS + level / 32] |= 1 << (level % 32);
        number
    }
    fn end(&mut self, who: Who, other: bool, value: u32) {
        let irq = (value & 0x3ff) as usize;
        if irq >= self.irqs() {
            return;
        }
        let group = self.in_group_1(irq, who.cpu);
        if (who.low || other) && !group {
            return;
        }
        let runs = if group { &mut self.s.nsapr } else { &mut self.s.apr };
        drop_lowest(&mut runs[who.cpu * APRS..][..APRS]);
        if !self.in_two(who) {
            self.rest(irq, who.cpu);
        }
    }
    /// An interrupt ends in two steps: it runs no more, and then it can come again.
    fn in_two(&self, who: Who) -> bool {
        self.setup.revision == 2 && self.s.cpu_ctlr[who.cpu] & if who.low { cpu_ctlr::TWO_LOW } else { cpu_ctlr::TWO } != 0
    }
    /// It can come again.
    fn rest(&mut self, irq: usize, cpu: usize) {
        let place = at(irq, cpu);
        put(&mut self.s.active, place, false);
        if self.setup.revision == 0 && has(&self.s.level, place) && !has(&self.s.edge, place) && has(&self.s.enabled, place) {
            put(&mut self.s.pending, place, true);
        }
    }

    /// The bits of a word that who asks may see and change.
    fn may(&self, w: usize, who: Who) -> u32 {
        if who.low { self.s.group[w] } else { u32::MAX }
    }
    fn read_distributor(&self, at: u64, who: Who) -> u8 {
        let (n, byte) = ((at & 0x7f) as usize / 4, 8 * (at & 3));
        let irq = (at & 0x3ff) as usize;
        let bits = |all: u32| if n * 32 < self.irqs() { ((all & self.may(word(n, who.cpu), who)) >> byte) as u8 } else { 0 };
        let w = word(n, who.cpu).min(self.s.enabled.len() - 1);
        let number = |all: u32| (all >> byte) as u8;
        match at {
            0x000..=0x003 => number(if who.low { self.s.ctlr >> 1 & 1 } else { self.s.ctlr }),
            0x004..=0x007 => number((u32::from(self.setup.irqs) / 32 - 1) | (u32::from(self.setup.cpus) - 1) << 5 | u32::from(self.setup.security) << 10),
            0x008..=0x00b => number(0x43b),
            0x080..=0x0ff if self.setup.groups() && !who.low => bits(self.s.group[w]),
            0x100..=0x1ff => bits(self.s.enabled[w]),
            0x200..=0x2ff => bits(self.asks(w)),
            0x300..=0x37f => bits(self.s.active[w]),
            0x380..=0x3ff if self.setup.revision == 2 => bits(self.s.active[w]),
            0x400..=0x7ff if irq < self.irqs() && self.mine(irq, who) => {
                let priority = self.s.priority[self.priority_at(irq, who.cpu)];
                if who.low { seen_low(priority) } else { priority }
            }
            0x800..=0xbff if irq < self.irqs() && self.mine(irq, who) => self.goes_to(irq, who.cpu),
            0xc00..=0xcff => {
                let first = (at & 0xff) as usize * 4;
                (first..first + 4).filter(|irq| *irq < self.irqs() && self.mine(*irq, who)).fold(0, |all, irq| {
                    let place = self::at(irq, who.cpu);
                    all | (u8::from(has(&self.s.edge, place)) << 1 | u8::from(has(&self.s.model, place))) << (irq % 4 * 2)
                })
            }
            0xf10..=0xf2f if self.setup.revision == 2 => {
                let irq = (at & 0xf) as usize;
                if self.mine(irq, who) { self.s.senders[irq * CPUS + who.cpu] } else { 0 }
            }
            0xfd0..=0xfff if at % 4 == 0 => {
                let own = match self.setup.revision {
                    0 => [0x90, 0x13, 0x04],
                    1 => [0x90, 0xb3, 0x1b],
                    _ => [0x90, 0xb4, 0x2b],
                };
                match (at - 0xfd0) / 4 {
                    0 if self.setup.revision != 0 => 0x04,
                    n @ 4..=6 => own[n as usize - 4],
                    n @ 8..=11 => [0x0d, 0xf0, 0x05, 0xb1][n as usize - 8],
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
    /// Whether an interrupt is seen from that side.
    fn mine(&self, irq: usize, who: Who) -> bool {
        !who.low || self.in_group_1(irq, who.cpu)
    }
    fn goes_to(&self, irq: usize, cpu: usize) -> u8 {
        if self.setup.cpus == 1 && self.setup.revision != 0 {
            return 0;
        }
        match irq {
            OF_EACH.. => self.s.targets[irq - OF_EACH],
            // Those that nobody has in the MPCore say nothing.
            0..=28 if self.setup.revision == 0 => 0,
            _ => 1 << cpu,
        }
    }

    fn write_distributor(&mut self, at: u64, value: u8, who: Who) {
        let n = (at & 0x7f) as usize / 4;
        let irq = (at & 0x3ff) as usize;
        let w = word(n, who.cpu);
        let there = n * 32 < self.irqs();
        // What it touches, but for what is not of that side, and for the 16 that are sent, that are always on and have their own registers.
        let touched = |g: &Gic| if there { (u32::from(value) << (8 * (at & 3))) & g.may(w, who) & if n == 0 { !0xffff } else { u32::MAX } } else { 0 };
        match at {
            0x000 => {
                let old = self.s.ctlr;
                self.s.ctlr = match (who.low, self.setup.groups()) {
                    (true, _) => old & 1 | u32::from(value & 1) << 1,
                    (false, true) => u32::from(value & 3),
                    (false, false) => u32::from(value & 1),
                };
            }
            0x080..=0x0ff if self.setup.groups() && !who.low && there => {
                let shift = 8 * (at & 3);
                self.s.group[w] = self.s.group[w] & !(0xff << shift) | u32::from(value) << shift;
            }
            0x100..=0x17f if there => {
                let on = touched(self);
                if self.setup.revision == 0 {
                    self.s.pending[w] |= on & self.s.level[w] & !self.s.edge[w] & !self.s.active[w];
                }
                self.s.enabled[w] |= on;
            }
            0x180..=0x1ff if there => self.s.enabled[w] &= !touched(self),
            0x200..=0x27f if there => self.s.pending[w] |= touched(self),
            0x280..=0x2ff if there => self.s.pending[w] &= !touched(self),
            0x300..=0x37f if there && self.setup.revision == 2 => {
                let shift = 8 * (at & 3);
                self.s.active[w] |= (u32::from(value) << shift) & self.may(w, who);
            }
            0x380..=0x3ff if there && self.setup.revision == 2 => {
                let shift = 8 * (at & 3);
                self.s.active[w] &= !((u32::from(value) << shift) & self.may(w, who));
            }
            0x400..=0x7ff if irq < self.irqs() && self.mine(irq, who) => {
                let place = self.priority_at(irq, who.cpu);
                self.s.priority[place] = if who.low { written_low(value) } else { value } & self.setup.kept();
            }
            0x800..=0xbff if (OF_EACH..self.irqs()).contains(&irq) && self.mine(irq, who) && (self.setup.cpus > 1 || self.setup.revision == 0) => {
                self.s.targets[irq - OF_EACH] = value & (0xff >> (8 - self.setup.cpus));
            }
            0xc00..=0xcff => {
                let first = (at & 0xff) as usize * 4;
                let last = self.irqs();
                for irq in (first..first + 4).filter(|irq| (SENT..last).contains(irq)) {
                    if self.mine(irq, who) {
                        let (place, two) = (self::at(irq, who.cpu), value >> (irq % 4 * 2));
                        put(&mut self.s.edge, place, two & 2 != 0);
                        put(&mut self.s.model, place, two & 1 != 0 && self.setup.revision == 0);
                    }
                }
            }
            0xf10..=0xf2f if self.setup.revision == 2 => {
                let irq = (at & 0xf) as usize;
                if self.mine(irq, who) {
                    let from = &mut self.s.senders[irq * CPUS + who.cpu];
                    let real = value & (0xff >> (8 - self.setup.cpus));
                    *from = if at < 0xf20 { *from & !real } else { *from | real };
                    let waits = *from != 0;
                    put(&mut self.s.pending, self::at(irq, who.cpu), waits);
                }
            }
            _ => {}
        }
    }
    /// One processor calls others.
    fn send(&mut self, value: u32, who: Who) {
        let irq = (value & 0xf) as usize;
        let to = match value >> 24 & 3 {
            0 => (value >> 16) as u8,
            1 => !(1 << who.cpu),
            2 => 1 << who.cpu,
            _ => 0,
        };
        for cpu in (0..usize::from(self.setup.cpus)).filter(|cpu| to >> cpu & 1 != 0) {
            // The secure side says for which group it is, and the other one only has its own.
            let wants = who.low || value & 1 << 15 != 0;
            if !self.setup.security || wants == self.in_group_1(irq, cpu) {
                self.s.senders[irq * CPUS + cpu] |= 1 << who.cpu;
                put(&mut self.s.pending, at(irq, cpu), true);
            }
        }
    }

    fn read_interface(&mut self, at: u64, who: Who) -> u32 {
        let cpu = who.cpu;
        let two = self.setup.revision == 2;
        let s = &self.s;
        match at {
            0x00 if who.low => s.cpu_ctlr[cpu] >> 1 & 1 | if two { s.cpu_ctlr[cpu] >> 1 & cpu_ctlr::TWO } else { 0 },
            0x00 => s.cpu_ctlr[cpu],
            0x04 if who.low => seen_low(s.mask[cpu]).into(),
            0x04 => s.mask[cpu].into(),
            0x08 if who.low && s.cpu_ctlr[cpu] & cpu_ctlr::COMMON_POINT != 0 => (s.bpr[cpu] + 1).min(7).into(),
            0x08 if who.low => s.abpr[cpu].into(),
            0x08 => s.bpr[cpu].into(),
            0x0c => self.take(who, false),
            0x14 => match self.running(cpu) {
                IDLE.. => 0xff,
                n if who.low => seen_low(n as u8).into(),
                n => n,
            },
            0x18 => self.first(who, false, self.best(cpu)).map_or_else(|why| why, |(irq, _)| self.number(irq, cpu)),
            0x1c if self.setup.groups() && !who.low => s.abpr[cpu].into(),
            0x20 if two && !who.low => self.take(who, true),
            0x28 if two && !who.low => self.first(who, true, self.best(cpu)).map_or_else(|why| why, |(irq, _)| self.number(irq, cpu)),
            0xd0..=0xdc if two => {
                let n = (at - 0xd0) as usize / 4;
                if who.low { self.low_runs(cpu, n) } else { s.apr[cpu * APRS + n] }
            }
            0xe0..=0xec if two && !who.low => s.nsapr[cpu * APRS + (at - 0xe0) as usize / 4],
            0xfc => match self.setup.revision {
                0 => 0,
                n => 0x43b | u32::from(n) << 16,
            },
            _ => 0,
        }
    }
    /// What runs, as the lower side sees it: only its half of the levels, from its first word on.
    fn low_runs(&self, cpu: usize, n: usize) -> u32 {
        let levels = 128 >> self.setup.least();
        let runs = &self.s.nsapr[cpu * APRS..][..APRS];
        (0..32).filter(|bit| n * 32 + bit < levels / 2).fold(0, |all, bit| {
            let level = levels / 2 + n * 32 + bit;
            all | (runs[level / 32] >> (level % 32) & 1) << bit
        })
    }
    fn write_low_runs(&mut self, cpu: usize, n: usize, value: u32) {
        let levels = 128 >> self.setup.least();
        for bit in (0..32).filter(|bit| n * 32 + bit < levels / 2) {
            let level = levels / 2 + n * 32 + bit;
            put(&mut self.s.nsapr[cpu * APRS..][..APRS], (level / 32, 1 << (level % 32)), value >> bit & 1 != 0);
        }
    }
    /// The bits of a word of what runs that are levels of this one.
    fn levels(&self, n: usize) -> u32 {
        let levels = 128usize >> self.setup.least();
        match levels.saturating_sub(n * 32) {
            0 => 0,
            left @ 1..32 => (1 << left) - 1,
            _ => u32::MAX,
        }
    }

    fn write_interface(&mut self, at: u64, value: u32, who: Who) {
        let cpu = who.cpu;
        let two = self.setup.revision == 2;
        let least = self.setup.least();
        match at {
            0x00 if who.low => {
                let own = cpu_ctlr::GROUP_1 | if two { cpu_ctlr::TWO_LOW } else { 0 };
                self.s.cpu_ctlr[cpu] = self.s.cpu_ctlr[cpu] & !own | value << 1 & own;
            }
            0x00 => {
                let kept = match (two, self.setup.security) {
                    (true, true) => 0x61f,
                    (true, false) => 0x21f,
                    (false, true) => 0x1f,
                    (false, false) => 1,
                };
                self.s.cpu_ctlr[cpu] = value & kept;
            }
            0x04 if who.low => {
                // It does not change what the other side has set above it.
                if self.s.mask[cpu] & 0x80 != 0 {
                    self.s.mask[cpu] = written_low(value as u8) & self.setup.kept();
                }
            }
            0x04 => self.s.mask[cpu] = value as u8 & self.setup.kept(),
            0x08 if who.low => {
                if self.s.cpu_ctlr[cpu] & cpu_ctlr::COMMON_POINT == 0 {
                    self.s.abpr[cpu] = (value as u8 & 7).max(least + 1);
                }
            }
            0x08 => self.s.bpr[cpu] = (value as u8 & 7).max(least),
            0x10 => self.end(who, false, value),
            0x1c if self.setup.groups() && !who.low => self.s.abpr[cpu] = (value as u8 & 7).max(least + 1),
            0x24 if two && !who.low => self.end(who, true, value),
            0xd0..=0xdc if two => {
                let n = (at - 0xd0) as usize / 4;
                if who.low {
                    self.write_low_runs(cpu, n, value);
                } else {
                    self.s.apr[cpu * APRS + n] = value & self.levels(n);
                }
            }
            0xe0..=0xec if two && !who.low => {
                let n = (at - 0xe0) as usize / 4;
                self.s.nsapr[cpu * APRS + n] = value & self.levels(n);
            }
            0x1000 if two => {
                let irq = (value & 0x3ff) as usize;
                if irq < self.irqs() && self.in_two(who) && self.mine(irq, who) {
                    self.rest(irq, cpu);
                }
            }
            _ => {}
        }
    }
}

mod cpu_ctlr {
    pub const GROUP_1: u32 = 1 << 1;
    /// The register of group 0 also takes those of group 1.
    pub const BOTH: u32 = 1 << 2;
    /// Group 0 goes by the fast line.
    pub const FAST: u32 = 1 << 3;
    /// The binary point of group 0 is for the two.
    pub const COMMON_POINT: u32 = 1 << 4;
    pub const TWO: u32 = 1 << 9;
    pub const TWO_LOW: u32 = 1 << 10;
}

impl Device for Gic {
    const NAME: &'static str = "arm_gic";
    type Setup = GicSetup;
    type State = GicState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "num-cpu", kind: "number", about: "how many processors, up to 8" },
        Opt { name: "num-irq", kind: "number", about: "how many interrupts, with the 32 of each processor" },
        Opt { name: "revision", kind: "number", about: "1, 2, or 0 for that of the ARM11 MPCore" },
        Opt { name: "has-security-extensions", kind: "yes", about: "it has a secure side" },
        Opt { name: "has-virtualization-extensions", kind: "yes", about: "it has the part for a guest of the guest" },
        Opt { name: "num-priority-bits", kind: "number", about: "how many bits a priority has: 4 to 8" },
    ];
    fn setup(options: &Options) -> Result<GicSetup, Refused> {
        let usual = GicSetup::default();
        Ok(GicSetup {
            cpus: options.fitting("num-cpu")?.unwrap_or(usual.cpus),
            irqs: options.fitting("num-irq")?.unwrap_or(usual.irqs),
            revision: options.fitting("revision")?.unwrap_or(usual.revision),
            security: options.yes("has-security-extensions")?.unwrap_or(false),
            virtualization: options.yes("has-virtualization-extensions")?.unwrap_or(false),
            priority_bits: options.fitting("num-priority-bits")?.unwrap_or(usual.priority_bits),
            nonsecure: false,
        })
    }
    fn new(setup: GicSetup) -> Result<Self, Refused> {
        let no = |why: String| Err(Refused::new(why));
        let least = if setup.virtualization { 5 } else { 4 };
        if !(1..=CPUS as u8).contains(&setup.cpus) {
            return no(format!("requested {} CPUs exceeds GIC maximum 8", setup.cpus));
        }
        if setup.irqs > MOST {
            return no(format!("requested {} interrupt lines exceeds GIC maximum {MOST}", setup.irqs));
        }
        if setup.irqs < OF_EACH as u16 || !setup.irqs.is_multiple_of(32) {
            return no(format!("{} interrupt lines unsupported: not divisible by 32", setup.irqs));
        }
        if setup.revision > 2 {
            return no(format!("there is no revision {} of the GIC here: 0, 1 or 2", setup.revision));
        }
        if setup.security && setup.revision == 0 {
            return no("this GIC revision does not implement the security extensions".into());
        }
        if setup.virtualization && setup.revision != 2 {
            return no("GIC virtualization extensions are only supported by revision 2".into());
        }
        if !(least..=8).contains(&setup.priority_bits) {
            return no(format!("num-priority-bits cannot be greater than 8 or less than {least}"));
        }
        Ok(Gic { s: setup.new_state(), views: setup.views(), setup })
    }
    fn shape(&self) -> Shape {
        let area = |v: &View| match v.what {
            What::Distributor => Area::new("gic_dist", v.len).accepts(Size::One, Size::Four).works(Size::One, Size::Four),
            What::Interface => Area::new("gic_cpu", v.len).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
            What::Hypervisor => Area::new("gic_viface", v.len).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
            What::Virtual => Area::new("gic_vcpu", v.len).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four),
        };
        let cpus = u16::from(self.setup.cpus);
        let common = self.setup.irqs - OF_EACH as u16;
        Shape {
            areas: self.views.iter().map(area).collect(),
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: common + OF_EACH as u16 * cpus }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: cpus * if self.setup.virtualization { 5 } else { 4 } }],
        }
    }
    fn state(&mut self) -> &mut GicState {
        &mut self.s
    }
    fn check(&self, s: &GicState) -> Result<(), Refused> {
        let new = self.setup.new_state();
        let words = [&s.enabled, &s.pending, &s.active, &s.level, &s.edge, &s.model, &s.group].iter().all(|v| v.len() == new.enabled.len());
        let long = words && s.targets.len() == new.targets.len() && s.priority.len() == new.priority.len() && s.senders.len() == new.senders.len() && s.apr.len() == new.apr.len() && s.nsapr.len() == new.nsapr.len() && s.lists.len() == new.lists.len();
        if !long {
            return Err(Refused::new("it is of another number of interrupts"));
        }
        let (least, kept, cpus) = (self.setup.least(), self.setup.kept(), usize::from(self.setup.cpus));
        let who = 0xffu8 >> (8 - self.setup.cpus);
        // One that is sent waits while somebody has sent it.
        let sent = (0..SENT).all(|irq| (0..CPUS).all(|cpu| (s.senders[irq * CPUS + cpu] != 0) == has(&s.pending, at(irq, cpu))));
        let real = s.senders.iter().chain(&s.targets).all(|n| n & !who == 0) && (cpus..CPUS).all(|cpu| s.pending[cpu] == 0);
        let points = s.bpr.iter().all(|n| (least..8).contains(n)) && s.abpr.iter().all(|n| (least + 1..8).contains(n)) && s.virt_bpr.iter().all(|n| (virt::LEAST..8).contains(n)) && s.virt_abpr.iter().all(|n| (virt::LEAST + 1..8).contains(n));
        let runs = [&s.apr, &s.nsapr].iter().all(|all| all.iter().enumerate().all(|(n, w)| w & !self.levels(n % APRS) == 0));
        let on = (0..CPUS).all(|n| s.enabled[n] & 0xffff == 0xffff && s.edge[n] & 0xffff == 0xffff);
        let one = self.setup.cpus > 1 || self.setup.revision == 0 || s.targets.iter().all(|n| *n == 1);
        if sent && real && points && runs && on && one && s.ctlr < 4 && s.priority.iter().chain(&s.mask).all(|n| n & !kept == 0) { Ok(()) } else { Err(Refused::new("its interrupts are in a state that cannot be")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        // The lines are of who holds them: they do not go down because this one starts again.
        let level = std::mem::take(&mut self.s.level);
        self.s = GicState { level, ..self.setup.new_state() };
        self.tell(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let Some(v) = self.views.get(usize::from(place.area)).copied() else { return 0 };
        let who = Who { cpu: v.cpu.into(), low: self.setup.security && !v.secure };
        match v.what {
            What::Distributor => (0..size.bytes() as u64).fold(0, |all, n| all | u64::from(self.read_distributor(place.at + n, who)) << (8 * n)),
            What::Interface => {
                let value = self.read_interface(place.at, who);
                // Only these two change something when they are read.
                if matches!(place.at, 0x0c | 0x20) {
                    self.tell(cx);
                }
                value.into()
            }
            What::Hypervisor => self.read_hypervisor(place.at, who.cpu).into(),
            What::Virtual => {
                let value = self.read_virtual(place.at, who.cpu);
                if matches!(place.at, 0x0c | 0x20) {
                    self.tell(cx);
                }
                value.into()
            }
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let Some(v) = self.views.get(usize::from(place.area)).copied() else { return };
        let who = Who { cpu: v.cpu.into(), low: self.setup.security && !v.secure };
        match v.what {
            What::Distributor if (0xf00..0xf04).contains(&place.at) => {
                // The order to call others is only whole.
                if size == Size::Four {
                    self.send(value as u32, who);
                }
            }
            What::Distributor => (0..size.bytes() as u64).for_each(|n| self.write_distributor(place.at + n, (value >> (8 * n)) as u8, who)),
            What::Interface => self.write_interface(place.at, value as u32, who),
            What::Hypervisor => self.write_hypervisor(place.at, value as u32, who.cpu),
            What::Virtual => self.write_virtual(place.at, value as u32, who.cpu),
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (line, common) = (usize::from(line), self.irqs() - OF_EACH);
        let (irq, cpu) = if line < common { (line + OF_EACH, 0) } else { ((line - common) % OF_EACH, (line - common) / OF_EACH) };
        // Those that are sent have no line.
        if cpu >= usize::from(self.setup.cpus) || irq < SENT {
            return;
        }
        let place = at(irq, cpu);
        if has(&self.s.level, place) == high {
            return;
        }
        put(&mut self.s.level, place, high);
        let notes = has(&self.s.edge, place) || self.setup.revision == 0 && has(&self.s.enabled, place);
        if high && notes {
            put(&mut self.s.pending, place, true);
        }
        self.tell(cx);
    }
}
