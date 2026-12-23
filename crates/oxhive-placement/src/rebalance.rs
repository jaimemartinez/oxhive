//! Rebalancing with hysteresis.
//!
//! There are two thresholds: the imbalance that triggers it and the minimum gain per move.
//! Once triggered, the plan goes on until no valid move reaches the minimum gain. Since the
//! next call would run exactly the same final search, it proposes nothing. And since every
//! step lowers the cost, a plan can never undo another.
use crate::model::*;
use crate::pack::Budget;
use crate::place::preferences;
use crate::reason::*;
use crate::state::*;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

/// Cost of each unmet preference and of each VM without a local replica, in thousandths².
const UNMET: i64 = 50_000;
const REMOTE: i64 = 10_000;
/// Moves fully checked (reserve included) at each step.
const MAX_TRIES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebalanceRequest {
    pub cluster: Cluster,
    /// Usage gap between the most and least loaded nodes, in thousandths, that triggers a plan.
    #[serde(default = "spread")]
    pub min_spread: u32,
    /// Minimum gain per move, in thousandths² of usage. Moving 10% of load from a node at 80%
    /// to another at 40% gains 60,000.
    #[serde(default = "gain")]
    pub min_gain: u32,
    /// Optional limit. If it cuts the plan short, `complete` is false and the next call continues it.
    #[serde(default)]
    pub max_moves: Option<usize>,
}

fn spread() -> u32 {
    200
}
fn gain() -> u32 {
    20_000
}

impl RebalanceRequest {
    pub fn new(cluster: Cluster) -> Self {
        RebalanceRequest { cluster, min_spread: spread(), min_gain: gain(), max_moves: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RebalanceReply {
    pub steps: Vec<Explained<Step>>,
    pub spread_before: i64,
    pub spread_after: i64,
    /// False if `max_moves` left improvements out.
    pub complete: bool,
    pub summary: String,
}

pub fn rebalance(req: RebalanceRequest) -> Result<RebalanceReply, InputError> {
    let mut st = State::new(req.cluster)?;
    let min_gain = (req.min_gain as i64).max(1);
    let before = imbalance(&st);
    let mut out = RebalanceReply { steps: vec![], spread_before: before, spread_after: before, complete: true, summary: String::new() };
    if before < req.min_spread as i64 {
        out.summary = format!("No changes: the usage gap ({before}‰) is below {}‰.", req.min_spread);
        return Ok(out);
    }
    if let Err(r) = st.check_reserve(&mut Budget::new(), &mut 0) {
        out.summary = format!("No changes: nothing is moved while the reserve is broken; {r}.");
        return Ok(out);
    }
    while let Some((vms, from, to)) = best(&mut st, min_gain) {
        if req.max_moves.is_some_and(|m| out.steps.len() >= m) {
            out.complete = false;
            break;
        }
        st.set_pos(&vms, to);
        out.steps.push(Step::MoveVms { vms: st.ids(&vms), from: st.node_id(from), to: st.node_id(to) }.into());
    }
    out.spread_after = imbalance(&st);
    out.summary = match out.steps.len() {
        0 => "No changes: no valid move improves things enough.".into(),
        n => format!("{n} move(s): the usage gap goes from {before}‰ to {}‰.", out.spread_after),
    };
    Ok(out)
}

fn imbalance(st: &State) -> i64 {
    let loads = || (0..st.cap.len()).filter(|n| st.usable(*n)).map(|n| st.load(n, [0, 0]));
    loads().max().unwrap_or(0) - loads().min().unwrap_or(0)
}

/// The valid move that lowers the cost the most. Does not modify the state.
fn best(st: &mut State, min_gain: i64) -> Option<(Vec<usize>, usize, usize)> {
    let nodes: Vec<usize> = (0..st.cap.len()).filter(|n| st.usable(*n)).collect();
    let mut options = vec![];
    for (g, vms) in st.groups.iter().enumerate() {
        let a = st.pos[vms[0]];
        if a == NONE || !st.usable(a) || !vms.iter().all(|v| st.pos[*v] == a && st.input.vms[*v].intent.movable) {
            continue;
        }
        let u = st.unit(vms);
        let sq = |x: i64| x * x;
        let extras = |n: usize| {
            let (met, all) = preferences(st, vms, n);
            let remote = vms.iter().filter(|v| !st.replicas[**v].is_empty() && !st.replicas[**v].contains(&n)).count();
            (all - met) as i64 * UNMET + remote as i64 * REMOTE
        };
        let leave = sq(st.load(a, [0, 0])) - sq(st.load(a, u.need.map(|x| -x))) + extras(a);
        for &b in nodes.iter().filter(|b| **b != a) {
            let fits = u.need[0] <= st.free[b][0] && u.need[1] <= st.free[b][1];
            if !fits {
                continue;
            }
            let gain = leave + sq(st.load(b, [0, 0])) - sq(st.load(b, u.need)) - extras(b);
            if gain >= min_gain {
                options.push((Reverse(gain), g, a, b));
            }
        }
    }
    options.sort_unstable();
    let budget = &mut Budget::new();
    let mut hint = 0;
    let mut tries = 0;
    for (_, g, a, b) in options {
        let vms = st.groups[g].clone();
        if !st.reasons(&st.unit(&vms), b).is_empty() {
            continue;
        }
        tries += 1;
        if tries > MAX_TRIES {
            return None;
        }
        st.set_pos(&vms, b);
        let ok = st.check_reserve(budget, &mut hint).is_ok();
        st.set_pos(&vms, a);
        if ok {
            return Some((vms, a, b));
        }
    }
    None
}
