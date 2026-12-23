//! Maintenance simulation: drain a node step by step, or say why it cannot be done.
use crate::model::*;
use crate::pack::{Budget, Table};
use crate::place::{disk_room, replica_reasons, score};
use crate::reason::*;
use crate::state::*;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceRequest {
    pub cluster: Cluster,
    pub node: String,
    /// Accept that the node counts as one of the tolerated failures: replicas with no other
    /// target stay on it as long as the rest keep a majority.
    #[serde(default)]
    pub allow_reduced_redundancy: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MaintenanceReply {
    pub accepted: bool,
    /// In order, one at a time. Empty if rejected.
    pub steps: Vec<Explained<Step>>,
    pub reasons: Vec<Explained<Reason>>,
    /// VMs whose replica stays on the node, unreachable.
    pub reduced: Vec<u32>,
    pub summary: String,
}

pub fn maintenance(req: MaintenanceRequest) -> Result<MaintenanceReply, InputError> {
    let mut st = State::new(req.cluster)?;
    let n = st.node_index(&req.node)?;
    Ok(match plan(&mut st, n, req.allow_reduced_redundancy)? {
        Ok((steps, reduced)) => {
            let mut summary = format!("'{}' can enter maintenance after {} step(s).", req.node, steps.len());
            if !reduced.is_empty() {
                summary += &format!(" Meanwhile, {} will have one replica fewer.", list(&reduced));
            }
            let steps = steps.into_iter().map(Into::into).collect();
            MaintenanceReply { accepted: true, steps, reduced, summary, reasons: vec![] }
        }
        Err(reasons) => {
            let why: Vec<_> = reasons.iter().map(|r| r.to_string()).collect();
            let summary = format!("'{}' cannot enter maintenance: {}.", req.node, why.join("; "));
            MaintenanceReply { summary, reasons: reasons.into_iter().map(Into::into).collect(), ..Default::default() }
        }
    })
}

type Plan = Result<(Vec<Step>, Vec<u32>), Vec<Reason>>;

fn plan(st: &mut State, n: usize, reduced_ok: bool) -> Result<Plan, InputError> {
    if !st.online(n) {
        return Ok(Err(vec![Reason::Offline]));
    }
    st.input.nodes[n].maintenance = true;
    if reduced_ok {
        st.input.nodes[n].online = false;
        st.build_scenarios()?;
    }
    let fixed: Vec<Reason> = st.residents[n]
        .iter()
        .filter(|v| !st.input.vms[**v].intent.movable)
        .map(|v| Reason::NotMovable { vm: st.vm_id(*v) })
        .collect();
    if !fixed.is_empty() {
        return Ok(Err(fixed));
    }

    let name = st.node_id(n);
    let (mut steps, mut kept, mut stuck) = (vec![], vec![], vec![]);
    let mut copies: Vec<usize> = (0..st.replicas.len()).filter(|v| st.replicas[*v].contains(&n)).collect();
    copies.sort_by_key(|v| (Reverse(st.input.vms[*v].disk_gib), *v));
    for v in copies {
        let taken: Vec<usize> = st.replicas[v].iter().filter(|r| **r != n).map(|r| st.domain[*r]).collect();
        let to = (0..st.cap.len())
            .filter(|t| *t != n && replica_reasons(st, v, *t, &taken).is_empty())
            .min_by_key(|t| (Reverse(disk_room(st, v, *t)), *t));
        if let Some(to) = to {
            st.add_replica(v, to);
            st.drop_replica(v, n);
            steps.push(Step::MoveReplica { vm: st.vm_id(v), from: name.clone(), to: st.node_id(to) });
        } else if reduced_ok && st.data_available(v) {
            kept.push(st.vm_id(v));
        } else {
            stuck.push(Reason::NoReplicaTarget { vm: st.vm_id(v) });
        }
    }
    if !stuck.is_empty() {
        return Ok(Err(stuck));
    }

    let budget = &mut Budget::new();
    let mut hint = 0;
    let mut units = st.units_on(&[n], |_| true);
    if let Err(g) = Table::new(st).pack(&units, budget) {
        let vms = st.ids(&units[g.unit].vms);
        return Ok(Err(vec![Reason::NoTarget { vms, missing_cpu: g.missing[0], missing_mib: g.missing[1] }]));
    }
    // Also before moving anything: this node may be the very reserve.
    if let Err(r) = st.check_reserve(budget, &mut hint) {
        return Ok(Err(vec![r]));
    }
    units.sort_by_key(|u| Reverse(u.vms.iter().map(|v| st.input.vms[*v].priority).max()));
    while !units.is_empty() {
        let u = units.remove(0);
        let mut rest = units.clone();
        rest.sort_by_key(|u| st.rank[st.group[u.vms[0]]]);
        let mut options: Vec<(i64, usize)> = (0..st.cap.len())
            .filter(|t| st.reasons(&u, *t).is_empty())
            .map(|t| (score(st, &u, t).iter().map(|f| f.value * f.weight).sum(), t))
            .collect();
        options.sort_by_key(|(s, t)| (Reverse(*s), *t));
        let mut why = Reason::NoTarget { vms: st.ids(&u.vms), missing_cpu: 0, missing_mib: 0 };
        let mut to = None;
        for (_, t) in options {
            st.set_pos(&u.vms, t);
            // The other VMs on the node must still have somewhere to go.
            let r = match Table::new(st).pack(&rest, budget) {
                Err(g) => Err(Reason::NoTarget {
                    vms: st.ids(&rest[g.unit].vms),
                    missing_cpu: g.missing[0],
                    missing_mib: g.missing[1],
                }),
                Ok(()) => st.check_reserve(budget, &mut hint),
            };
            match r {
                Ok(()) => {
                    to = Some(t);
                    break;
                }
                Err(r) => why = r,
            }
            st.set_pos(&u.vms, n);
        }
        let Some(t) = to else { return Ok(Err(vec![why])) };
        steps.push(Step::MoveVms { vms: st.ids(&u.vms), from: name.clone(), to: st.node_id(t) });
    }
    Ok(Ok((steps, kept)))
}
