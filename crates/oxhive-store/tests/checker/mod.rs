//! Independent checker: it only knows what clients saw, not the protocol.

use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Ok,
    /// May or may not have taken effect.
    Unknown,
    /// Certainly did nothing.
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub struct Op {
    pub epoch: u64,
    pub block: u64,
    pub write: bool,
    /// Value written or read. Each write uses a different one; 0 means "never written".
    pub value: u64,
    pub start: u64,
    pub end: u64,
    pub outcome: Outcome,
}

/// `takeovers`: per epoch, the moment that writer finished taking control.
pub fn check(ops: &[Op], takeovers: &BTreeMap<u64, u64>) -> Result<(), String> {
    let deposed = |epoch: u64| takeovers.range(epoch + 1..).map(|(_, t)| *t).min().unwrap_or(u64::MAX);
    if let Some(op) = ops.iter().find(|o| o.outcome == Outcome::Ok && o.start > deposed(o.epoch)) {
        return Err(format!("an old writer kept operating: {op:?}"));
    }
    let mut blocks: BTreeMap<u64, Vec<(Op, u64)>> = BTreeMap::new();
    for o in ops.iter().filter(|o| o.outcome == Outcome::Ok || (o.write && o.outcome == Outcome::Unknown)) {
        let mut limit = o.end;
        if o.outcome == Outcome::Unknown {
            // An unconfirmed write can no longer appear once another writer takes control or the
            // same one completes another operation on that block.
            let next = ops.iter().filter(|n| n.outcome == Outcome::Ok && n.epoch == o.epoch && n.block == o.block && n.start > o.end);
            limit = next.map(|n| n.end).min().unwrap_or(u64::MAX).min(deposed(o.epoch));
        }
        blocks.entry(o.block).or_default().push((*o, limit));
    }
    for (block, ops) in blocks {
        assert!(ops.len() <= 128, "history too long for the checker");
        if !explain(&ops, 0, 0, &mut HashSet::new()) {
            let list: Vec<String> = ops.iter().map(|(o, l)| format!("  {o:?} limit {l}")).collect();
            return Err(format!("no possible order for block {block}:\n{}", list.join("\n")));
        }
    }
    Ok(())
}

/// Looks for an order of the operations, compatible with their times, in which each read
/// returns the last value written (Wing and Gong). `done` is the set already ordered.
fn explain(ops: &[(Op, u64)], done: u128, value: u64, seen: &mut HashSet<(u128, u64)>) -> bool {
    let left = |i: &usize| done & (1 << i) == 0;
    let required = |i: &usize| ops[*i].0.outcome == Outcome::Ok;
    let Some(first_end) = (0..ops.len()).filter(left).filter(required).map(|i| ops[i].1).min() else { return true };
    if !seen.insert((done, value)) {
        return false;
    }
    let latest_start = (0..ops.len()).filter(|i| !left(i)).map(|i| ops[i].0.start).max().unwrap_or(0);
    (0..ops.len()).filter(left).any(|i| {
        let (op, limit) = &ops[i];
        if op.start > first_end.min(*limit) || latest_start > *limit || (!op.write && op.value != value) {
            return false;
        }
        explain(ops, done | 1 << i, op.value, seen)
    })
}
