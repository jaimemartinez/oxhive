//! Refitting: do these VMs fit in these gaps?
//!
//! Deciding this exactly is a bin-packing problem. Two heuristics are tried and, in small
//! cases, a search with a step limit. A "yes" is always a concrete, checked assignment; a
//! "no" may be wrong. In other words, it only errs by rejecting.
use crate::reason::Reason;
use crate::state::*;

const STEPS_PER_PACK: u64 = 20_000;
const STEPS_PER_CALL: u64 = 200_000;
const MAX_SEARCH_UNITS: usize = 64;

/// Step limit (not a time limit, so the result does not depend on the machine).
pub struct Budget(u64);

impl Budget {
    pub fn new() -> Self {
        Budget(STEPS_PER_CALL)
    }
}

/// What does not fit, and how much is missing on the node where least is missing.
pub struct Gap {
    pub unit: usize,
    pub missing: [u64; 2],
}

pub struct Table<'a> {
    st: &'a State,
    free: Vec<Res>,
    pos: Vec<usize>,
    target: Vec<bool>,
}

impl<'a> Table<'a> {
    pub fn new(st: &'a State) -> Self {
        let target = (0..st.cap.len()).map(|n| st.usable(n)).collect();
        Table { st, free: st.free.clone(), pos: st.pos.clone(), target }
    }

    fn fits(&self, u: &Unit, n: usize) -> bool {
        let group = &self.st.groups[self.st.group[u.vms[0]]];
        self.target[n]
            && u.need[0] <= self.free[n][0]
            && u.need[1] <= self.free[n][1]
            && u.vms.iter().all(|v| self.st.apart[*v].iter().all(|o| self.pos[*o] != n || u.vms.contains(o)))
            && (group.len() == u.vms.len()
                || group.iter().all(|o| self.pos[*o] == n || self.pos[*o] == NONE || u.vms.contains(o)))
    }

    fn put(&mut self, u: &Unit, n: usize) {
        (0..2).for_each(|d| self.free[n][d] -= u.need[d]);
        u.vms.iter().for_each(|v| self.pos[*v] = n);
    }

    fn take(&mut self, u: &Unit, n: usize) {
        (0..2).for_each(|d| self.free[n][d] += u.need[d]);
        u.vms.iter().for_each(|v| self.pos[*v] = self.st.pos[*v]);
    }

    /// Places in order; `best` picks the tightest gap, otherwise the first one that fits.
    fn greedy(&mut self, units: &[Unit], best: bool) -> Result<(), Gap> {
        let mut done = vec![];
        let mut result = Ok(());
        for (i, u) in units.iter().enumerate() {
            let mut fit = (0..self.free.len()).filter(|n| self.fits(u, *n));
            let n = if best {
                fit.min_by_key(|n| self.st.size([self.free[*n][0] - u.need[0], self.free[*n][1] - u.need[1]]))
            } else {
                fit.next()
            };
            let Some(n) = n else {
                result = Err(self.gap(units, i));
                break;
            };
            self.put(u, n);
            done.push(n);
        }
        done.iter().zip(units).for_each(|(n, u)| self.take(u, *n));
        result
    }

    fn gap(&self, units: &[Unit], unit: usize) -> Gap {
        let miss = |n: usize| [0, 1].map(|d| (units[unit].need[d] - self.free[n][d]).max(0));
        let best = (0..self.free.len()).filter(|n| self.target[*n]).map(miss).min_by_key(|m| self.st.size(*m));
        Gap { unit, missing: best.unwrap_or(units[unit].need).map(|m| m as u64) }
    }

    fn search(&mut self, units: &[Unit], steps: &mut u64) -> bool {
        let Some((u, rest)) = units.split_first() else { return true };
        for n in 0..self.free.len() {
            if *steps == 0 {
                return false;
            }
            *steps -= 1;
            if self.fits(u, n) {
                self.put(u, n);
                let ok = self.search(rest, steps);
                self.take(u, n);
                if ok {
                    return true;
                }
            }
        }
        false
    }

    /// Leaves the table as it was. `units` must come largest first.
    pub fn pack(&mut self, units: &[Unit], budget: &mut Budget) -> Result<(), Gap> {
        if self.greedy(units, false).is_ok() {
            return Ok(());
        }
        let Err(gap) = self.greedy(units, true) else { return Ok(()) };
        let hopeless = |u: &Unit| !(0..self.free.len()).any(|n| self.fits(u, n));
        let sum = |d: usize| {
            let room: i64 = (0..self.free.len()).filter(|n| self.target[*n]).map(|n| self.free[n][d].max(0)).sum();
            units.iter().map(|u| u.need[d]).sum::<i64>() > room
        };
        if units.len() > MAX_SEARCH_UNITS || units.iter().any(hopeless) || sum(0) || sum(1) {
            return Err(gap);
        }
        let mut steps = STEPS_PER_PACK.min(budget.0);
        let start = steps;
        let ok = self.search(units, &mut steps);
        budget.0 -= start - steps;
        if ok { Ok(()) } else { Err(gap) }
    }
}

impl State {
    /// Units on a set of nodes, largest first. `keep` decides which groups count.
    pub fn units_on(&self, nodes: &[usize], keep: impl Fn(&[usize]) -> bool) -> Vec<Unit> {
        let mut vms: Vec<usize> = nodes.iter().flat_map(|n| self.residents[*n].iter().copied()).collect();
        vms.sort_unstable_by_key(|v| (self.rank[self.group[*v]], *v));
        vms.chunk_by(|a, b| self.group[*a] == self.group[*b])
            .filter(|c| keep(&self.groups[self.group[c[0]]]))
            .map(|c| self.unit(c))
            .collect()
    }

    /// Checks that, in every promised failure combination, all protected VMs that go down fit
    /// at once on the remaining nodes. Unprotected VMs on live nodes keep their place.
    /// `hint` is the last scenario that failed: trying it first is faster.
    pub fn check_reserve(&self, budget: &mut Budget, hint: &mut usize) -> Result<(), Reason> {
        let mut t = Table::new(self);
        let first = (*hint).min(self.scenarios.len());
        let order = self.scenarios.get(first).map(|_| first).into_iter().chain((0..self.scenarios.len()).filter(|i| *i != first));
        for i in order {
            let s = &self.scenarios[i];
            let units = self.units_on(&s.down, |g| g.iter().any(|v| self.covers(*v, s)));
            if units.is_empty() {
                continue;
            }
            s.down.iter().for_each(|n| t.target[*n] = false);
            let r = t.pack(&units, budget);
            s.down.iter().for_each(|n| t.target[*n] = self.usable(*n));
            if let Err(g) = r {
                *hint = i;
                return Err(Reason::Reserve {
                    down: s.down.iter().map(|n| self.node_id(*n)).collect(),
                    vm: self.vm_id(units[g.unit].vms[0]),
                    missing_cpu: g.missing[0],
                    missing_mib: g.missing[1],
                    already_broken: false,
                });
            }
        }
        Ok(())
    }
}
