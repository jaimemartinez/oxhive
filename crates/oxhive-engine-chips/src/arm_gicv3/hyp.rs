// Spec: docs/engine-specs/arm-gicv3.md
// Public: ARM IHI 0069, chapter 6, Virtual interrupt handling
//! The part for a guest of the guest: its hypervisor writes in four lists the interrupts that it gives, and that guest takes them by registers like the real ones.
use super::interface::{AFF3, NONE, SIDE, lowest, reg, register};
use super::*;

/// With five bits of priority, the lowest binary point.
pub(super) const LEAST: u8 = 2;
/// The bits that a priority does not have.
const NOT: u32 = 3;
const IDLE: u32 = 0xff;

mod at {
    use super::register;
    pub const AP0R0: u64 = register(4, 12, 8, 0);
    pub const AP1R0: u64 = register(4, 12, 9, 0);
    pub const HCR: u64 = register(4, 12, 11, 0);
    pub const VTR: u64 = register(4, 12, 11, 1);
    pub const MISR: u64 = register(4, 12, 11, 2);
    pub const EISR: u64 = register(4, 12, 11, 3);
    pub const ELRSR: u64 = register(4, 12, 11, 5);
    pub const VMCR: u64 = register(4, 12, 11, 7);
    pub const LR0: u64 = register(4, 12, 12, 0);
    pub const LR3: u64 = register(4, 12, 12, 3);
}
/// What is kept of the control: what it asks to be told of, what it does not let that guest do (that is for the processor) and the count of ends.
pub(super) const KEPT: u32 = 0xf800_5cff;
mod hcr {
    pub const ON: u32 = 1;
    /// There is one at most.
    pub const FEW: u32 = 1 << 1;
    pub const NOT_THERE: u32 = 1 << 2;
    pub const NONE_WAITS: u32 = 1 << 3;
    pub const COUNT: u32 = 27;
}
/// The bits that a list has.
pub(super) const LIST: u64 = 0xf0ff_1fff_ffff_ffff;
mod list {
    pub const PENDING: u64 = 1 << 62;
    pub const ACTIVE: u64 = 1 << 63;
    pub const GROUP_1: u64 = 1 << 60;
    /// It is also a real one, that rests with it.
    pub const REAL: u64 = 1 << 61;
    /// Of one that is not real: its hypervisor wants to know when it ends.
    pub const TELLS: u64 = 1 << 41;
}

pub(super) struct Virtual {
    pub irq: bool,
    pub fiq: bool,
    pub maintenance: bool,
}

fn priority(l: u64) -> u8 {
    (l >> 48) as u8 & 0xf8
}
fn free(l: u64) -> bool {
    l & (list::PENDING | list::ACTIVE) == 0
}
fn waits(l: u64) -> bool {
    l & (list::PENDING | list::ACTIVE) == list::PENDING
}
fn tells(l: u64) -> bool {
    l & (list::REAL | list::TELLS) == list::TELLS
}
fn group(l: u64) -> usize {
    usize::from(l & list::GROUP_1 != 0)
}

impl Gic {
    /// A bit for each list that is so.
    fn which(&self, cpu: usize, is: impl Fn(u64) -> bool) -> u32 {
        self.s.cpus[cpu].lists.iter().enumerate().fold(0, |all, (n, l)| all | u32::from(is(*l)) << n)
    }
    /// The list that goes first.
    fn virtual_best(&self, cpu: usize) -> Option<usize> {
        let c = &self.s.cpus[cpu];
        let on = c.hyp_control & hcr::ON != 0;
        (0..c.lists.len()).filter(|n| on && waits(c.lists[*n]) && c.virt_groups[group(c.lists[*n])]).min_by_key(|n| priority(c.lists[*n]))
    }
    fn virtual_level(&self, l: u64, cpu: usize) -> u32 {
        let c = &self.s.cpus[cpu];
        let below = if group(l) == 1 && !c.virt_common { c.virt_points[1] } else { c.virt_points[0] + 1 };
        u32::from(priority(l) & 0xffu8.checked_shl(below.into()).unwrap_or(0)) >> NOT
    }
    fn virtual_runs(&self, cpu: usize) -> Option<u32> {
        let runs = &self.s.cpus[cpu].virt_runs;
        lowest(&[runs[0] | runs[1]])
    }
    fn virtual_ready(&self, cpu: usize) -> Option<usize> {
        self.virtual_best(cpu).filter(|n| {
            let l = self.s.cpus[cpu].lists[*n];
            priority(l) < self.s.cpus[cpu].virt_mask && self.virtual_runs(cpu).is_none_or(|runs| self.virtual_level(l, cpu) < runs)
        })
    }
    fn reasons(&self, cpu: usize) -> u32 {
        let c = &self.s.cpus[cpu];
        let control = c.hyp_control;
        let there = self.which(cpu, |l| !free(l)).count_ones();
        let asked = |bit: u32, so: bool| if so { control & bit } else { 0 };
        let mut all = u32::from(self.which(cpu, |l| free(l) && tells(l)) != 0);
        all |= asked(hcr::FEW, there <= 1) | asked(hcr::NOT_THERE, control >> hcr::COUNT != 0) | asked(hcr::NONE_WAITS, self.which(cpu, waits) == 0);
        for (n, on) in c.virt_groups.into_iter().enumerate() {
            all |= asked(1 << (4 + 2 * n), on) | asked(1 << (5 + 2 * n), !on);
        }
        all
    }
    pub(super) fn virtual_lines(&self, cpu: usize) -> Virtual {
        let ready = self.virtual_ready(cpu).map(|n| group(self.s.cpus[cpu].lists[n]));
        Virtual { irq: ready == Some(1), fiq: ready == Some(0), maintenance: self.s.cpus[cpu].hyp_control & hcr::ON != 0 && self.reasons(cpu) != 0 }
    }

    /// The registers of the hypervisor. The upper half of a list is not lost: it is answered whole.
    pub(super) fn read_hypervisor(&self, cpu: usize, at: u64) -> u64 {
        if !self.setup.virtualization {
            return 0;
        }
        let c = &self.s.cpus[cpu];
        let answer = match at {
            at::LR0..=at::LR3 => return c.lists[(at - at::LR0) as usize / 8],
            at::AP0R0 => c.virt_runs[0],
            at::AP1R0 => c.virt_runs[1],
            at::HCR => c.hyp_control,
            // Four lists; no direct messages; affinities of four parts; numbers of 16 bits; five bits of priority, and as many that count; what that guest may not do is said apart for the second step of an end.
            at::VTR => 4 << 29 | 4 << 26 | 1 << 21 | 1 << 20 | 1 << 19 | 3,
            at::MISR => self.reasons(cpu),
            at::EISR => self.which(cpu, |l| free(l) && tells(l)),
            at::ELRSR => self.which(cpu, |l| free(l) && !tells(l)),
            at::VMCR => {
                u32::from(c.virt_groups[0]) | u32::from(c.virt_groups[1]) << 1 | 1 << 3 | u32::from(c.virt_common) << 4 | u32::from(c.virt_split) << 9 | u32::from(c.virt_points[1]) << 18 | u32::from(c.virt_points[0]) << 21 | u32::from(c.virt_mask) << 24
            }
            _ => 0,
        };
        answer.into()
    }
    pub(super) fn write_hypervisor(&mut self, cpu: usize, at: u64, value: u64) {
        if !self.setup.virtualization {
            return;
        }
        let c = &mut self.s.cpus[cpu];
        let is = |n: u32| value >> n & 1 != 0;
        match at {
            at::LR0..=at::LR3 => c.lists[(at - at::LR0) as usize / 8] = value & LIST,
            at::AP0R0 => c.virt_runs[0] = value as u32,
            at::AP1R0 => c.virt_runs[1] = value as u32,
            at::HCR => c.hyp_control = value as u32 & KEPT,
            at::VMCR => {
                c.virt_groups = [is(0), is(1)];
                c.virt_common = is(4);
                c.virt_split = is(9);
                c.virt_points = [((value >> 21) as u8 & 7).max(LEAST), ((value >> 18) as u8 & 7).max(LEAST + 1)];
                c.virt_mask = (value >> 24) as u8 & 0xf8;
            }
            _ => {}
        }
    }

    fn virtual_seen(&self, cpu: usize, found: Option<usize>, of: usize) -> Option<usize> {
        found.filter(|n| group(self.s.cpus[cpu].lists[*n]) == of)
    }
    fn virtual_take(&mut self, cpu: usize, of: usize) -> u32 {
        let Some(n) = self.virtual_seen(cpu, self.virtual_ready(cpu), of) else { return NONE };
        let l = self.s.cpus[cpu].lists[n];
        let (irq, level) = (l as u32, self.virtual_level(l, cpu));
        let c = &mut self.s.cpus[cpu];
        c.lists[n] &= !list::PENDING;
        // One of those numbers that are no interrupt is given as it is, and nothing runs.
        if !(u32::from(MOST)..1024).contains(&irq) {
            c.virt_runs[of] |= 1 << level;
            if irq < MESSAGES {
                c.lists[n] |= list::ACTIVE;
            }
        }
        irq
    }
    /// The one with that number that is active, of that group if one is said, rests, and with it the real one. If there is none, its hypervisor is told how many times that happened.
    fn virtual_rest(&mut self, cpu: usize, irq: u32, of: Option<usize>, cx: &mut Cx) {
        let c = &mut self.s.cpus[cpu];
        let Some(n) = c.lists.iter().position(|l| l & list::ACTIVE != 0 && *l as u32 == irq) else {
            if irq < MESSAGES {
                c.hyp_control = c.hyp_control.wrapping_add(1 << hcr::COUNT);
            }
            return;
        };
        let l = c.lists[n];
        if of.is_some_and(|of| of != group(l)) {
            return;
        }
        c.lists[n] &= !list::ACTIVE;
        let real = (l >> 32) as u32 & 0x1fff;
        if l & list::REAL != 0 && (16..u32::from(MOST)).contains(&real) {
            self.rest(cpu, real, true, cx);
        }
    }

    /// The registers of that guest, that are the same as the real ones.
    pub(super) fn read_virtual(&mut self, cpu: usize, at: u64, cx: &mut Cx) -> u32 {
        if !self.setup.virtualization {
            return 0;
        }
        let c = &self.s.cpus[cpu];
        match at {
            reg::PMR => c.virt_mask.into(),
            reg::IAR0 | reg::IAR1 => {
                let irq = self.virtual_take(cpu, usize::from(at == reg::IAR1));
                self.tell(cpu, cx);
                irq
            }
            reg::HPPIR0 | reg::HPPIR1 => self.virtual_seen(cpu, self.virtual_best(cpu), usize::from(at == reg::HPPIR1)).map_or(NONE, |n| c.lists[n] as u32),
            reg::BPR0 => c.virt_points[0].into(),
            reg::BPR1 if c.virt_common => (c.virt_points[0] + 1).min(7).into(),
            reg::BPR1 => c.virt_points[1].into(),
            reg::AP0R0 => c.virt_runs[0],
            reg::AP1R0 => c.virt_runs[1],
            reg::RPR => self.virtual_runs(cpu).map_or(IDLE, |n| n << NOT),
            reg::CTLR => u32::from(c.virt_common) | u32::from(c.virt_split) << 1 | 4 << 8 | AFF3,
            reg::SRE => 7,
            reg::IGRPEN0 => c.virt_groups[0].into(),
            reg::IGRPEN1 => c.virt_groups[1].into(),
            _ => 0,
        }
    }
    pub(super) fn write_virtual(&mut self, cpu: usize, at: u64, value: u64, cx: &mut Cx) {
        if !self.setup.virtualization {
            return;
        }
        debug_assert!(at < SIDE);
        let c = &mut self.s.cpus[cpu];
        let irq = value as u32 & 0xff_ffff;
        let none = (u32::from(MOST)..MESSAGES).contains(&irq);
        match at {
            reg::PMR => c.virt_mask = value as u8 & 0xf8,
            reg::BPR0 => c.virt_points[0] = (value as u8 & 7).max(LEAST),
            reg::BPR1 if !c.virt_common => c.virt_points[1] = (value as u8 & 7).max(LEAST + 1),
            reg::AP0R0 => c.virt_runs[0] = value as u32,
            reg::AP1R0 => c.virt_runs[1] = value as u32,
            reg::EOIR0 | reg::EOIR1 if !none => {
                // The most urgent runs no more, whatever its number is. If nothing ran, that is all.
                let Some(level) = lowest(&[c.virt_runs[0] | c.virt_runs[1]]) else { return };
                let of = usize::from(c.virt_runs[0] >> level & 1 == 0);
                c.virt_runs[of] &= !(1 << level);
                if !c.virt_split {
                    self.virtual_rest(cpu, irq, Some(usize::from(at == reg::EOIR1)), cx);
                }
            }
            reg::DIR if !none && c.virt_split => self.virtual_rest(cpu, irq, None, cx),
            reg::CTLR => {
                c.virt_common = value & 1 != 0;
                c.virt_split = value & 2 != 0;
            }
            reg::IGRPEN0 => c.virt_groups[0] = value & 1 != 0,
            reg::IGRPEN1 => c.virt_groups[1] = value & 1 != 0,
            _ => {}
        }
        self.tell(cpu, cx);
    }
}
