// Spec: docs/engine-specs/arm-gicv3.md
// Public: ARM IHI 0069, chapter 12, the registers of the interface of a processor
//! What a processor does with its interrupts, by registers of the system: takes the first one, ends it, sends others, and says which ones it wants. Those of a guest are in `hyp`.
use super::*;

/// The four parts of an affinity.
pub const AFFINITY: u64 = 0xff_00ff_ffff;

/// From which side a register is read, in its address.
pub const SIDE: u64 = 1 << 20;
/// Where a register is in the area of its processor. All those of here have 3 as `op0`.
pub const fn register(op1: u64, crn: u64, crm: u64, op2: u64) -> u64 {
    1 << 17 | op1 << 14 | crn << 10 | crm << 6 | op2 << 3
}
pub mod reg {
    use super::register;
    pub const PMR: u64 = register(0, 4, 6, 0);
    pub const IAR0: u64 = register(0, 12, 8, 0);
    pub const EOIR0: u64 = register(0, 12, 8, 1);
    pub const HPPIR0: u64 = register(0, 12, 8, 2);
    pub const BPR0: u64 = register(0, 12, 8, 3);
    pub const AP0R0: u64 = register(0, 12, 8, 4);
    pub const AP0R3: u64 = register(0, 12, 8, 7);
    pub const AP1R0: u64 = register(0, 12, 9, 0);
    pub const AP1R3: u64 = register(0, 12, 9, 3);
    pub const DIR: u64 = register(0, 12, 11, 1);
    pub const RPR: u64 = register(0, 12, 11, 3);
    pub const SGI1R: u64 = register(0, 12, 11, 5);
    pub const ASGI1R: u64 = register(0, 12, 11, 6);
    pub const SGI0R: u64 = register(0, 12, 11, 7);
    pub const IAR1: u64 = register(0, 12, 12, 0);
    pub const EOIR1: u64 = register(0, 12, 12, 1);
    pub const HPPIR1: u64 = register(0, 12, 12, 2);
    pub const BPR1: u64 = register(0, 12, 12, 3);
    pub const CTLR: u64 = register(0, 12, 12, 4);
    pub const SRE: u64 = register(0, 12, 12, 5);
    pub const IGRPEN0: u64 = register(0, 12, 12, 6);
    pub const IGRPEN1: u64 = register(0, 12, 12, 7);
    pub const SRE_EL2: u64 = register(4, 12, 9, 5);
    pub const CTLR_EL3: u64 = register(6, 12, 12, 4);
    pub const SRE_EL3: u64 = register(6, 12, 12, 5);
    pub const IGRPEN1_EL3: u64 = register(6, 12, 12, 7);
}

/// There is none.
pub(super) const NONE: u32 = 1023;
/// There is one, of the side that is not secure. Only EL3 is told so.
const OF_THE_OTHER: u32 = 1021;
const IDLE: u32 = 0xff;
/// Affinities of four parts.
pub(super) const AFF3: u32 = 1 << 15;
const NUMBERS: u64 = 0xff_ffff;

/// Who asks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Low,
    Secure,
    El3,
}

/// The lowest bit of a set, that is the most urgent of what runs.
pub(super) fn lowest(all: &[u32]) -> Option<u32> {
    all.iter().position(|w| *w != 0).map(|n| n as u32 * 32 + all[n].trailing_zeros())
}
fn drop_lowest(all: &mut [u32]) {
    if let Some(w) = all.iter_mut().find(|w| **w != 0) {
        *w &= *w - 1;
    }
}
/// The first `count` bits of a set, those that are in its word `n`.
fn first_bits(count: u32, n: usize) -> u32 {
    match count.saturating_sub(n as u32 * 32) {
        0 => 0,
        left @ 1..32 => (1 << left) - 1,
        _ => u32::MAX,
    }
}

impl Gic {
    /// The group 1 of who asks.
    fn one(&self, side: Side) -> usize {
        if self.sides() && side != Side::Low { SECURE } else { LOW }
    }
    /// Whoever asks does not see what is secure.
    fn hidden(&self, side: Side) -> bool {
        self.sides() && side == Side::Low
    }
    fn level(&self, priority: u8, group: usize, cpu: usize) -> u32 {
        let c = &self.s.cpus[cpu];
        let below = match group {
            ZERO => c.points[ZERO] + 1,
            SECURE if c.common[0] => c.points[ZERO] + 1,
            SECURE => c.points[SECURE] + 1,
            _ if c.common[1] => c.points[ZERO] + 1,
            _ => c.points[LOW],
        };
        // By the bits that the interface has: the others of a priority do not count.
        u32::from(priority & 0xffu8.checked_shl(below.into()).unwrap_or(0)) >> (8 - self.setup.preempts())
    }
    /// The most urgent of what runs, with its group.
    fn runs(&self, cpu: usize) -> Option<(u32, usize)> {
        let runs = &self.s.cpus[cpu].runs;
        (0..3).filter_map(|group| lowest(&runs[group]).map(|n| (n, group))).min()
    }
    fn running(&self, cpu: usize) -> u32 {
        self.runs(cpu).map_or(IDLE, |(n, _)| n << (8 - self.setup.preempts()))
    }
    /// The one that the processor could take now.
    pub(super) fn ready(&self, cpu: usize) -> Option<Found> {
        let found = self.best(cpu)?;
        let urgent = self.runs(cpu).is_none_or(|(n, _)| self.level(found.priority, found.group, cpu) < n);
        (found.priority < self.s.cpus[cpu].mask && urgent).then_some(found)
    }
    /// What is answered to who asks for the first one of a group.
    fn seen(&self, found: Option<Found>, zero: bool, side: Side) -> Result<Found, u32> {
        let f = found.ok_or(NONE)?;
        match f.group {
            ZERO if zero && !self.hidden(side) => Ok(f),
            g if !zero && g != ZERO && g == self.one(side) => Ok(f),
            LOW if side == Side::El3 => Err(OF_THE_OTHER),
            _ => Err(NONE),
        }
    }
    fn take(&mut self, cpu: usize, zero: bool, side: Side, cx: &mut Cx) -> u32 {
        let f = match self.seen(self.ready(cpu), zero, side) {
            Ok(f) => f,
            Err(why) => return why,
        };
        let level = self.level(f.priority, f.group, cpu);
        self.s.cpus[cpu].runs[f.group][level as usize / 32] |= 1 << (level % 32);
        let (irq, bit) = (f.irq as usize, 1 << (f.irq % 32));
        if f.irq >= MESSAGES {
            // A message has no active state: once taken it is over.
            self.note(cpu, f.irq, false, cx);
            self.look(cpu, cx);
        } else if irq < OF_EACH {
            let c = &mut self.s.cpus[cpu];
            c.pending &= !bit;
            c.active |= bit;
        } else {
            self.s.pending[irq / 32] &= !bit;
            self.s.active[irq / 32] |= bit;
        }
        self.changed(irq, cpu, cx);
        f.irq
    }
    fn split(&self, cpu: usize, side: Side) -> bool {
        self.s.cpus[cpu].split[match side {
            Side::El3 => 2,
            Side::Secure if self.sides() => 0,
            _ => 1,
        }]
    }
    fn end(&mut self, cpu: usize, zero: bool, side: Side, value: u64, cx: &mut Cx) {
        let irq = (value & NUMBERS) as u32;
        if (u32::from(MOST)..MESSAGES).contains(&irq) || zero && self.hidden(side) {
            return;
        }
        let Some((_, group)) = self.runs(cpu) else { return };
        // From EL3 both groups 1 end by the same register.
        let own = if zero { group == ZERO } else { group == self.one(side) || side == Side::El3 && group == LOW };
        if !own {
            return;
        }
        drop_lowest(&mut self.s.cpus[cpu].runs[group]);
        if !self.split(cpu, side) {
            self.rest(cpu, irq, side == Side::Low, cx);
        }
        self.tell(cpu, cx);
    }
    /// It can come again.
    pub(super) fn rest(&mut self, cpu: usize, irq: u32, low: bool, cx: &mut Cx) {
        let (irq, bit) = (irq as usize, 1u32 << (irq % 32));
        if irq >= self.irqs() || low && self.sides() && self.group(irq, cpu) != LOW {
            return;
        }
        if irq < OF_EACH {
            self.s.cpus[cpu].active &= !bit;
        } else {
            self.s.active[irq / 32] &= !bit;
        }
        self.changed(irq, cpu, cx);
    }

    /// Asks others for an interrupt of the first 16.
    fn ask(&mut self, cpu: usize, group: usize, side: Side, value: u64, cx: &mut Cx) {
        let part = |at: u32| value >> at & 0xff;
        let (irq, near) = ((value >> 24 & 0xf) as u32, part(48) << 32 | part(32) << 16 | part(16) << 8);
        let all = value >> 40 & 1 != 0;
        // The first 16 of the last part of an affinity: no more were promised.
        if !all && value >> 44 & 0xf != 0 {
            return;
        }
        for to in 0..self.s.cpus.len() {
            let affinity = self.setup.cpus[to];
            let called = if all { to != cpu } else { affinity & !0xff == near && affinity & 0xff < 16 && value >> (affinity & 0xf) & 1 != 0 };
            if !called {
                continue;
            }
            let is = self.group(irq as usize, to);
            let lets = self.hidden(side) && {
                let access = self.s.cpus[to].access >> (irq * 2) & 3;
                is == ZERO && access >= 1 || is == SECURE && access >= 2
            };
            if is == group || lets {
                self.s.cpus[to].pending |= 1 << irq;
                self.tell(to, cx);
            }
        }
    }

    /// The bits of a word of what runs that there are, and that who asks may change.
    fn levels(&self, n: usize, half: bool) -> u32 {
        let all = 1 << self.setup.preempts();
        first_bits(all, n) & if half { !first_bits(all / 2, n) } else { u32::MAX }
    }
    fn shown(&self, priority: u32, side: Side) -> u32 {
        if self.hidden(side) && priority != IDLE { seen_low(priority as u8).into() } else { priority }
    }
    fn point(&self, cpu: usize, side: Side) -> u8 {
        let c = &self.s.cpus[cpu];
        match self.one(side) {
            SECURE if c.common[0] => c.points[ZERO],
            LOW if c.common[1] => (c.points[ZERO] + 1).min(7),
            g => c.points[g],
        }
    }

    pub(super) fn read_register(&mut self, cpu: usize, at: u64, cx: &mut Cx) -> u64 {
        let side = match at / SIDE {
            // Without two sides, all is of one.
            0 => Side::Low,
            1 => Side::Secure,
            2 => Side::El3,
            _ => return self.read_virtual(cpu, at % SIDE, cx).into(),
        };
        let at = at % SIDE;
        let (one, c) = (self.one(side), &self.s.cpus[cpu]);
        let bit = |on: bool, n: u32| u32::from(on) << n;
        let bits = u32::from(self.setup.priority_bits - 1) << 8 | AFF3;
        let split = self.split(cpu, side);
        let answer = match at {
            reg::PMR => self.shown(c.mask.into(), side),
            reg::IAR0 | reg::IAR1 => self.take(cpu, at == reg::IAR0, side, cx),
            reg::HPPIR0 | reg::HPPIR1 => self.seen(self.best(cpu), at == reg::HPPIR0, side).map_or_else(|why| why, |f| f.irq),
            reg::BPR0 if !self.hidden(side) => c.points[ZERO].into(),
            reg::BPR1 => self.point(cpu, side).into(),
            reg::AP0R0..=reg::AP0R3 if !self.hidden(side) => c.runs[ZERO][(at - reg::AP0R0) as usize / 8],
            reg::AP1R0..=reg::AP1R3 => c.runs[one][(at - reg::AP1R0) as usize / 8],
            reg::RPR => self.shown(self.running(cpu), side),
            reg::CTLR => bits | bit(c.common[one - 1], 0) | bit(split, 1),
            reg::SRE => 7,
            reg::SRE_EL2 | reg::SRE_EL3 => 0xf,
            reg::IGRPEN0 if !self.hidden(side) => c.groups[ZERO].into(),
            reg::IGRPEN1 => c.groups[one].into(),
            reg::CTLR_EL3 => bits | bit(c.common[0], 0) | bit(c.common[1], 1) | bit(c.split[2], 2) | bit(c.split[0], 3) | bit(c.split[1], 4),
            reg::IGRPEN1_EL3 => bit(c.groups[LOW], 0) | bit(c.groups[SECURE], 1),
            _ => return self.read_hypervisor(cpu, at),
        };
        answer.into()
    }
    pub(super) fn write_register(&mut self, cpu: usize, at: u64, value: u64, cx: &mut Cx) {
        let side = match at / SIDE {
            0 => Side::Low,
            1 => Side::Secure,
            2 => Side::El3,
            _ => return self.write_virtual(cpu, at % SIDE, value, cx),
        };
        let at = at % SIDE;
        let (one, hidden, sides, kept, least) = (self.one(side), self.hidden(side), self.sides(), self.setup.kept(), self.setup.least());
        let is = |n: u32| value >> n & 1 != 0;
        let c = &mut self.s.cpus[cpu];
        match at {
            reg::PMR if !hidden => c.mask = value as u8 & kept,
            // What a secure one has set below is not touched from the other side.
            reg::PMR if c.mask & 0x80 != 0 => c.mask = written_low(value as u8) & kept,
            reg::EOIR0 | reg::EOIR1 => self.end(cpu, at == reg::EOIR0, side, value, cx),
            reg::DIR => {
                let irq = (value & NUMBERS) as u32;
                if irq < MOST.into() && self.split(cpu, side) {
                    self.rest(cpu, irq, side == Side::Low, cx);
                }
            }
            reg::BPR0 if !hidden => c.points[ZERO] = (value as u8 & 7).max(least),
            reg::BPR1 => match one {
                SECURE if c.common[0] => c.points[ZERO] = (value as u8 & 7).max(least),
                LOW if c.common[1] => {}
                g => c.points[g] = (value as u8 & 7).max(least + u8::from(g == LOW)),
            },
            reg::AP0R0..=reg::AP0R3 if !hidden => {
                let n = (at - reg::AP0R0) as usize / 8;
                self.s.cpus[cpu].runs[ZERO][n] = value as u32 & self.levels(n, false);
            }
            reg::AP1R0..=reg::AP1R3 => {
                let n = (at - reg::AP1R0) as usize / 8;
                self.s.cpus[cpu].runs[one][n] = value as u32 & self.levels(n, hidden);
            }
            reg::SGI0R if !hidden => self.ask(cpu, ZERO, side, value, cx),
            reg::SGI1R => self.ask(cpu, one, side, value, cx),
            reg::ASGI1R => self.ask(cpu, if sides && one == LOW { SECURE } else { LOW }, side, value, cx),
            reg::CTLR => {
                c.split[match side {
                    Side::El3 => 2,
                    Side::Secure if sides => 0,
                    _ => 1,
                }] = is(1);
                if !sides {
                    c.common[1] = is(0);
                }
            }
            reg::CTLR_EL3 if side == Side::El3 => {
                c.common = [is(0), is(1)];
                c.split = [is(3), is(4), is(2)];
            }
            reg::IGRPEN0 | reg::IGRPEN1 | reg::IGRPEN1_EL3 => {
                match at {
                    reg::IGRPEN0 if !hidden => c.groups[ZERO] = is(0),
                    reg::IGRPEN1 => c.groups[one] = is(0),
                    reg::IGRPEN1_EL3 if side == Side::El3 => (c.groups[LOW], c.groups[SECURE]) = (is(0), is(1)),
                    _ => return,
                }
                self.sort();
            }
            _ => self.write_hypervisor(cpu, at, value),
        }
        self.tell(cpu, cx);
    }

    /// Whether a processor that arrives is one that this could have made.
    pub(super) fn can_be(&self, c: &CpuState) -> bool {
        let (least, kept) = (self.setup.least(), self.setup.kept());
        let points = c.points.iter().zip([least, least, least + 1]).chain(c.virt_points.iter().zip([hyp::LEAST, hyp::LEAST + 1])).all(|(p, least)| (least..8).contains(p));
        let runs = c.runs.iter().all(|all| all.iter().enumerate().all(|(n, w)| w & !self.levels(n, false) == 0));
        let messages = c.properties & !PROPERTIES == 0 && c.waits & !WAITS == 0 && (self.setup.messages || !c.takes && c.properties | c.waits == 0);
        let first = c.message.is_none_or(|(irq, _)| c.takes && (MESSAGES..1 << NUMBER_BITS).contains(&irq));
        let hypervisor = c.hyp_control & !hyp::KEPT == 0 && c.virt_mask & 7 == 0 && c.lists.iter().all(|l| l & !hyp::LIST == 0);
        points && runs && messages && first && hypervisor && c.mask & !kept == 0 && c.edge & SENT == SENT && c.level & SENT == 0
    }
}
