// Spec: docs/engine-specs/arm-gicv2.md
// Public: ARM IHI 0048B, chapter 5, GIC Support for Virtualization
//! The part for a guest of the guest: its hypervisor writes in four lists the interrupts that it gives, and that guest takes them by an interface like the real one.
use super::*;

/// With five bits of priority, the lowest binary point.
pub(super) const LEAST: u8 = 2;
/// The bits that a priority does not have.
const NOT: u32 = 3;

mod hyp {
    pub const ON: u32 = 1;
    /// There is one at most.
    pub const FEW: u32 = 1 << 1;
    pub const NOT_THERE: u32 = 1 << 2;
    pub const NONE_WAITS: u32 = 1 << 3;
    pub const COUNT: u32 = 27;
}
mod list {
    pub const PENDING: u32 = 1 << 28;
    pub const ACTIVE: u32 = 1 << 29;
    pub const GROUP_1: u32 = 1 << 30;
    /// It is also a real one, that rests with it.
    pub const REAL: u32 = 1 << 31;
    /// Of one that is not real: its hypervisor wants to know when it ends.
    pub const TELLS: u32 = 1 << 19;
    pub const KEPT: u32 = !(7 << 20);
}

pub(super) struct Virtual {
    pub irq: bool,
    pub fiq: bool,
    pub maintenance: bool,
}

fn priority(list: u32) -> u8 {
    (list >> 23 & 0x1f) as u8 * 8
}
fn free(list: u32) -> bool {
    list & (list::PENDING | list::ACTIVE) == 0
}
fn tells(list: u32) -> bool {
    list & (list::REAL | list::TELLS) == list::TELLS
}

impl Gic {
    fn lists(&self, cpu: usize) -> &[u32] {
        &self.s.lists[cpu * LISTS..][..LISTS]
    }
    /// A bit for each list that is so.
    fn which(&self, cpu: usize, is: impl Fn(u32) -> bool) -> u32 {
        self.lists(cpu).iter().enumerate().fold(0, |all, (n, l)| all | u32::from(is(*l)) << n)
    }
    /// The list that goes first.
    fn virtual_best(&self, cpu: usize) -> Option<usize> {
        let on = self.s.virt_ctlr[cpu];
        let waits = |l: u32| l & (list::PENDING | list::ACTIVE) == list::PENDING && on >> u32::from(l & list::GROUP_1 != 0) & 1 != 0;
        let lists = self.lists(cpu);
        (0..LISTS).filter(|n| waits(lists[*n])).min_by_key(|n| priority(lists[*n])).filter(|_| self.s.hyp_control[cpu] & hyp::ON != 0)
    }
    fn virtual_urgent(&self, l: u32, cpu: usize) -> u8 {
        let common = self.s.virt_ctlr[cpu] & cpu_ctlr::COMMON_POINT != 0;
        let below = if l & list::GROUP_1 != 0 && !common { self.s.virt_abpr[cpu] } else { self.s.virt_bpr[cpu] + 1 };
        priority(l) & 0xffu8.checked_shl(below.into()).unwrap_or(0)
    }
    fn virtual_running(&self, cpu: usize) -> u32 {
        lowest(&self.s.hyp_apr[cpu..=cpu]).map_or(IDLE, |n| (n as u32) << NOT)
    }
    fn virtual_ready(&self, cpu: usize) -> Option<usize> {
        self.virtual_best(cpu).filter(|n| {
            let l = self.lists(cpu)[*n];
            priority(l) < self.s.virt_mask[cpu] && u32::from(self.virtual_urgent(l, cpu)) < self.virtual_running(cpu)
        })
    }
    fn reasons(&self, cpu: usize) -> u32 {
        let (control, on) = (self.s.hyp_control[cpu], self.s.virt_ctlr[cpu]);
        let there = self.which(cpu, |l| !free(l)).count_ones();
        let waits = self.which(cpu, |l| l & (list::PENDING | list::ACTIVE) == list::PENDING);
        let asked = |bit: u32, so: bool| if so { control & bit } else { 0 };
        let mut all = u32::from(self.which(cpu, |l| free(l) && tells(l)) != 0);
        all |= asked(hyp::FEW, there <= 1) | asked(hyp::NOT_THERE, control >> hyp::COUNT != 0) | asked(hyp::NONE_WAITS, waits == 0);
        for group in 0..2 {
            let open = on >> group & 1 != 0;
            all |= asked(1 << (4 + 2 * group), open) | asked(1 << (5 + 2 * group), !open);
        }
        all
    }
    pub(super) fn virtual_lines(&self, cpu: usize) -> Virtual {
        let ready = self.virtual_ready(cpu).map(|n| self.lists(cpu)[n] & list::GROUP_1 != 0);
        let fast = ready == Some(false) && self.s.virt_ctlr[cpu] & cpu_ctlr::FAST != 0;
        Virtual { irq: ready.is_some() && !fast, fiq: fast, maintenance: self.s.hyp_control[cpu] & hyp::ON != 0 && self.reasons(cpu) != 0 }
    }

    pub(super) fn read_hypervisor(&self, at: u64, cpu: usize) -> u32 {
        let s = &self.s;
        match at {
            0x00 => s.hyp_control[cpu],
            // Four lists; five bits of priority, and as many that count.
            0x04 => 4 << 29 | 4 << 26 | (LISTS as u32 - 1),
            0x08 => s.virt_ctlr[cpu] | u32::from(s.virt_abpr[cpu]) << 18 | u32::from(s.virt_bpr[cpu]) << 21 | u32::from(s.virt_mask[cpu] >> NOT) << 27,
            0x10 => self.reasons(cpu),
            0x20 => self.which(cpu, |l| free(l) && tells(l)),
            0x30 => self.which(cpu, |l| free(l) && !tells(l)),
            0xf0 => s.hyp_apr[cpu],
            0x100..=0x1ff => self.lists(cpu).get((at - 0x100) as usize / 4).copied().unwrap_or(0),
            _ => 0,
        }
    }
    pub(super) fn write_hypervisor(&mut self, at: u64, value: u32, cpu: usize) {
        match at {
            0x00 => self.s.hyp_control[cpu] = value & 0xf800_00ff,
            0x08 => {
                self.s.virt_ctlr[cpu] = value & 0x21f;
                self.s.virt_abpr[cpu] = ((value >> 18 & 7) as u8).max(LEAST + 1);
                self.s.virt_bpr[cpu] = ((value >> 21 & 7) as u8).max(LEAST);
                self.s.virt_mask[cpu] = (value >> 27 << NOT) as u8;
            }
            0xf0 => self.s.hyp_apr[cpu] = value,
            0x100..=0x1ff => {
                if let Some(l) = self.s.lists[cpu * LISTS..][..LISTS].get_mut((at - 0x100) as usize / 4) {
                    *l = value & list::KEPT;
                }
            }
            _ => {}
        }
    }

    /// Its number as that guest reads it: with who sent it, if it is one of those that are sent.
    fn virtual_number(l: u32) -> u32 {
        let id = l & 0x3ff;
        if id < SENT as u32 && l & list::REAL == 0 { id | l & 7 << 10 } else { id }
    }
    fn virtual_first(&self, cpu: usize, other: bool, found: Option<usize>) -> Result<usize, u32> {
        let n = found.ok_or(NONE)?;
        let group_1 = self.lists(cpu)[n] & list::GROUP_1 != 0;
        match (other, group_1) {
            (true, false) => Err(NONE),
            (false, true) if self.s.virt_ctlr[cpu] & cpu_ctlr::BOTH == 0 => Err(OTHER_GROUP),
            _ => Ok(n),
        }
    }
    fn virtual_take(&mut self, cpu: usize, other: bool) -> u32 {
        let n = match self.virtual_first(cpu, other, self.virtual_ready(cpu)) {
            Ok(n) => n,
            Err(why) => return why,
        };
        let l = self.lists(cpu)[n];
        self.s.hyp_apr[cpu] |= 1 << (self.virtual_urgent(l, cpu) >> NOT);
        self.s.lists[cpu * LISTS + n] = l & !list::PENDING | list::ACTIVE;
        Self::virtual_number(l)
    }
    /// The one with that number that is active rests, and with it the real one. If there is none its hypervisor is told how many times that happened.
    fn virtual_rest(&mut self, cpu: usize, value: u32) {
        let found = (0..LISTS).find(|n| {
            let l = self.lists(cpu)[*n];
            l & list::ACTIVE != 0 && Self::virtual_number(l) == if value & 0x3ff < SENT as u32 && l & list::REAL == 0 { value & 0x1fff } else { value & 0x3ff }
        });
        let Some(n) = found else {
            self.s.hyp_control[cpu] = self.s.hyp_control[cpu].wrapping_add(1 << hyp::COUNT);
            return;
        };
        let l = &mut self.s.lists[cpu * LISTS + n];
        *l &= !list::ACTIVE;
        let (real, irq) = (*l & list::REAL != 0, (*l >> 10 & 0x3ff) as usize);
        if real && (SENT..self.irqs()).contains(&irq) && (!self.setup.security || self.in_group_1(irq, cpu)) {
            self.rest(irq, cpu);
        }
    }
    fn virtual_end(&mut self, cpu: usize, value: u32) {
        if value & 0x3ff >= u32::from(MOST) {
            return;
        }
        // One that ends when nothing runs is a mistake of that guest, and is not counted.
        if drop_lowest(&mut self.s.hyp_apr[cpu..=cpu]) && self.s.virt_ctlr[cpu] & cpu_ctlr::TWO == 0 {
            self.virtual_rest(cpu, value);
        }
    }

    pub(super) fn read_virtual(&mut self, at: u64, cpu: usize) -> u32 {
        let s = &self.s;
        let first = |other| self.virtual_first(cpu, other, self.virtual_best(cpu)).map_or_else(|why| why, |n| Self::virtual_number(self.lists(cpu)[n]));
        match at {
            0x00 => s.virt_ctlr[cpu],
            0x04 => s.virt_mask[cpu].into(),
            0x08 => s.virt_bpr[cpu].into(),
            0x0c => self.virtual_take(cpu, false),
            0x14 => self.virtual_running(cpu).min(0xff),
            0x18 => first(false),
            0x1c => s.virt_abpr[cpu].into(),
            0x20 => self.virtual_take(cpu, true),
            0x28 => first(true),
            0xd0 => s.hyp_apr[cpu],
            0xfc => 0x0002_043b,
            _ => 0,
        }
    }
    pub(super) fn write_virtual(&mut self, at: u64, value: u32, cpu: usize) {
        match at {
            0x00 => self.s.virt_ctlr[cpu] = value & 0x21f,
            0x04 => self.s.virt_mask[cpu] = value as u8 & 0xf8,
            0x08 => self.s.virt_bpr[cpu] = (value as u8 & 7).max(LEAST),
            0x1c => self.s.virt_abpr[cpu] = (value as u8 & 7).max(LEAST + 1),
            0x10 | 0x24 => self.virtual_end(cpu, value),
            0xd0 => self.s.hyp_apr[cpu] = value,
            0x1000 if self.s.virt_ctlr[cpu] & cpu_ctlr::TWO != 0 && value & 0x3ff < u32::from(MOST) => self.virtual_rest(cpu, value),
            _ => {}
        }
    }
}
