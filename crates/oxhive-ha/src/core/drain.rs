//! Maintenance: the plan to empty this node, and carrying it out one machine at a time. Before
//! each step the plan is made again, so what happens meanwhile is taken into account.
//!
//! Its record closes the node to whatever could arrive. The flag of the cluster comes at the end, because
//! with it the node gets no lease: a machine whose move fails would go on without protection.

use super::*;
use crate::plan::{self, How, Mover, Plan};

const MOVE_ANSWER: Ms = 60_000;
const CAN_MOVE_AT_ONCE: usize = 4;
/// How long the next step waits for a machine to start on its new node.
const STEP_PATIENCE: Ms = 120_000;

impl Core {
    /// What emptying this node would take. `None` while the VM manager has not answered everything.
    pub fn plan(&self, now: Ms) -> Option<Plan> {
        let me = self.me();
        if !self.healthy(now) || self.snap_at.is_none() {
            return None;
        }
        let w = self.world(now);
        let others: Vec<u64> = w.nodes.iter().filter(|(n, s)| **n != me && s.closed.is_none()).map(|(n, _)| *n).collect();
        let mut movers = vec![];
        for l in self.running_here() {
            let mut live = BTreeMap::new();
            for n in &others {
                let (a, _) = self.can_move.get(&(l.id, *n)).filter(|(_, t)| now < t + MOVE_ANSWER)?;
                live.insert(*n, self.not_yet(l.id, *n, now).map_or_else(|| a.clone(), Answer::no));
            }
            let record = self.machines.get(&l.id).map(|(m, _)| m).filter(|m| m.identity == l.identity);
            // Starting it elsewhere needs its protection to be complete, or this node to leave it to the
            // others once it is off, as it does in maintenance.
            let start = others.iter().map(|n| match record {
                Some(m) if m.armed || m.moving.is_none() && m.target == Some(me) && self.flagged(me) => (*n, self.says_yes(l.id, *n).map_or_else(Answer::no, |()| Answer::yes())),
                _ => (*n, Answer::no("it is not protected at the moment")),
            });
            let key = if record.is_some() { Key::Protected(l.id) } else { Key::Other(me, l.id) };
            movers.push(Mover { key, id: l.id, name: l.name.clone(), live, start: start.collect() });
        }
        let mut plan = plan::drain(w.clone(), me, movers, &self.s);
        let here = self.name(me);
        let protected: Vec<u32> =
            self.machines.iter().filter(|(_, (m, _))| m.wanted == Wanted::Running && !m.gave_up).map(|(id, _)| *id).collect();
        if let Some(e) = self.no_majority_without(me, now) {
            if protected.is_empty() {
                plan.warnings.push(format!("{e}: nothing shared could be changed meanwhile"));
            } else {
                plan.risks.push(format!("{e}: if it is switched off, every protected machine stops until it is back"));
            }
        }
        // One that has begun goes on by itself when it can.
        if !self.maintenance.contains_key(&me) {
            plan.blockers.extend(self.unsaved());
        }
        let mut after = w;
        if let Some(n) = after.nodes.get_mut(&me) {
            n.closed = Some("it is in maintenance".into());
        }
        for s in &plan.steps {
            after.put(if s.protected { Key::Protected(s.id) } else { Key::Other(me, s.id) }, s.to);
        }
        for (id, node) in plan::exposed(&after, &protected, &self.s, &|id, n| self.says_yes(id, n)) {
            let (name, node) = (&self.machines[&id].0.name, self.name(node));
            plan.warnings.push(format!("while {here} is out, {name} ({id}) would have nowhere to start if {node} failed"));
        }
        plan.accepted = plan.blockers.is_empty() && plan.risks.is_empty();
        plan.id = plan::fingerprint(&(&plan.steps, &plan.blockers, &plan.risks));
        plan.summary = if !plan.blockers.is_empty() {
            format!("{here} cannot be emptied: {}", plan.blockers.join(". "))
        } else if !plan.risks.is_empty() {
            format!("Emptying {here} is not safe: {}", plan.risks.join(". "))
        } else if plan.steps.is_empty() {
            format!("Nothing runs on {here}: it can enter maintenance now")
        } else {
            format!("{here} can enter maintenance after moving {} machine(s)", plan.steps.len())
        };
        Some(plan)
    }

    fn running_here(&self) -> impl Iterator<Item = &Local> {
        self.local.values().filter(|l| matches!(l.state, State::Running { .. } | State::Moving))
    }

    /// Asks the VM manager what the plan needs to know.
    fn ask_moves(&mut self, now: Ms) {
        let (w, me) = (self.world(now), self.me());
        let mut asking = self.busy.iter().filter(|l| matches!(l, Lane::CanMove(..))).count();
        for id in self.running_here().map(|l| l.id).collect::<Vec<_>>() {
            // One at a time: the VM manager refuses the second as another operation on the same machine.
            if asking >= CAN_MOVE_AT_ONCE || self.busy.iter().any(|l| matches!(l, Lane::CanMove(m, _) if *m == id)) {
                continue;
            }
            // Asked again a little before it stops counting. A no may be about something that ends soon.
            let due = w.nodes.iter().filter(|(n, s)| **n != me && s.closed.is_none()).filter_map(|(n, site)| match self.can_move.get(&(id, *n)) {
                None => Some((None, n, site)),
                Some((a, t)) => (now >= t + if a.yes { MOVE_ANSWER * 3 / 4 } else { FRESH_ANSWER }).then_some((Some(*t), n, site)),
            });
            let Some((_, n, site)) = due.min_by_key(|(t, n, _)| (*t, **n)) else { continue };
            if self.order(Ask::CanMove { id, to: NodeRef { id: *n, name: site.name.clone() } }) {
                asking += 1;
            }
        }
    }

    #[cfg(test)]
    pub fn forget_answers(&mut self) {
        self.can_move.clear();
    }

    /// Somebody wants to see a plan: its questions begin to be asked.
    pub fn want_plan(&mut self, now: Ms) {
        self.plan_asked = Some(now);
    }

    pub(super) fn maintain(&mut self, now: Ms) {
        let me = self.me();
        let active = self.maintenance.get(&me).is_some_and(|(m, _)| m.phase == Phase::Draining);
        if active || self.plan_asked.is_some_and(|t| now < t + 30_000) {
            self.ask_moves(now);
        }
        // A node that is gone cannot end its own maintenance.
        if self.coordinates(now) {
            let ending = self.maintenance.iter().filter(|(_, (m, _))| m.phase == Phase::Ending).map(|(n, _)| *n);
            for n in ending.collect::<Vec<_>>() {
                if n != me && !self.alive(n, now) {
                    self.end_maintenance(n, now);
                }
            }
        }
        let found = self.maintenance.get(&me).cloned();
        if found.as_ref().is_none_or(|(m, _)| m.phase == Phase::Ending) {
            self.goes_on = false;
        }
        let Some((m, version)) = found else { return };
        if !self.read_since_written(&maintenance_key(me)) || !self.healthy(now) {
            return;
        }
        let moving = !self.asked_move.is_empty()
            || self.machines.values().any(|(m, _)| m.target == Some(me) && m.moving.is_some())
            || self.local.values().any(|l| l.state == State::Moving);
        if m.phase == Phase::Ending {
            // What was on its way is not cut in half, and its flag would stay there without a record.
            let flag = self.busy.contains(&Lane::Flag) || self.flag_told > self.snap_at || self.flag_late.is_some_and(|t| now < t);
            if !moving && (!flag || self.flagged(me)) {
                self.end_maintenance(me, now);
            }
            return;
        }
        let note = |this: &mut Self, phase: Phase, note: String| {
            let new = Maintenance { phase, waits: None, note: clean(&note), ..m.clone() };
            if new != m {
                this.put(maintenance_key(me), Some(&new), version, now);
            }
        };
        let left = self.running_here().count();
        let empty = left == 0 && !moving && !self.expects(now);
        // For a node that does not know what the record means, only the flag closes this one.
        let flag = empty || !self.all_know(now) || weak!(self, FlagBeforeEmpty) || weak!(self, EarlierVersion);
        // RULE: the flag has no condition, so first the record is written again. If this one is old, because the
        // node has just returned, that is refused: the maintenance may be over, and nobody would take the flag away.
        if flag && !self.flagged(me) && !self.goes_on && !weak!(self, FlagFromAnOldRecord) && !weak!(self, EarlierVersion) {
            self.put(maintenance_key(me), Some(&m), version, now);
            return;
        }
        if self.flagged(me) != flag {
            self.try_shared(Say::Flag { node: me, active: flag }, "flag", now);
            return;
        }
        if empty {
            return note(self, Phase::Ready, "nothing runs on it: it can be switched off".into());
        }
        if m.phase == Phase::Ready {
            return note(self, Phase::Draining, "something runs on it again".into());
        }
        let parting = self.machines.iter().any(|(id, (m, _))| {
            m.target != Some(me) && self.local.get(id).is_some_and(|l| matches!(l.state, State::Running { until: Some(_) }))
        });
        if moving || parting {
            return;
        }
        if let Some((id, since)) = self.stepping {
            // Until its record is read again it seems to go on here. If the next one were sent now, this one,
            // already off, could have to wait for it: the order of start is not the one of leaving.
            if !self.read_since_written(&machine_key(id)) {
                return;
            }
            let off = !self.running_here().any(|l| l.id == id && !self.is_other(l));
            let waiting = off && self.machines.get(&id).is_some_and(|(m, _)| m.wanted == Wanted::Running && !m.gave_up && m.running.is_none());
            if waiting && now < since + STEP_PATIENCE {
                return;
            }
            self.stepping = None;
        }
        let Some(plan) = self.plan(now) else { return };
        if !plan.blockers.is_empty() || !plan.risks.is_empty() && !m.accept_risk {
            return note(self, Phase::Draining, format!("waiting, and trying again whenever something changes. {}", plan.summary));
        }
        // RULE: what the person accepted is the limit. The plan of now may be worse.
        let allowed = |s: &&plan::Step| s.how == How::Live || m.restart.contains(&s.id);
        let Some(step) = plan.steps.iter().find(allowed) else {
            let Some(s) = plan.steps.first() else { return };
            let name = self.local.get(&s.id).map_or("it", |l| &l.name);
            let text = format!("{name} ({}) cannot leave without stopping it, and the plan that was accepted did not say so. It goes on running here, and this is tried again. {}", s.id, s.why);
            let new = Maintenance { waits: Some(s.id), note: clean(&text), ..m.clone() };
            if new != m {
                self.put(maintenance_key(me), Some(&new), version, now);
            }
            return;
        };
        let text = clean(&format!("{left} left. Now: {}", step.text));
        if m.note != text || m.waits.is_some() {
            return note(self, Phase::Draining, text);
        }
        self.take(step, now);
    }

    /// Whether something that was decided before this node was closed may still arrive or start here.
    fn expects(&self, now: Ms) -> bool {
        let me = Some(self.me());
        self.machines.values().any(|(m, _)| {
            m.target == me && m.armed && m.claim.is_some() && m.running.is_none()
                || m.moving == me && m.target.is_some_and(|t| self.alive(t, now))
        })
    }

    /// Whether every node gives nothing to one that is being emptied, although it has no flag. One that is off may return.
    fn all_know(&self, now: Ms) -> bool {
        self.snap.nodes.iter().all(|n| n.id == self.me() || self.reports.get(&n.id).map_or(!self.alive(n.id, now), |(r, _)| r.knows >= 1))
    }

    fn end_maintenance(&mut self, node: u64, now: Ms) {
        if self.flagged(node) {
            self.try_shared(Say::Flag { node, active: false }, "flag", now);
        } else if let Some(version) = self.maintenance.get(&node).map(|(_, v)| *v) {
            self.put::<Maintenance>(maintenance_key(node), None, version, now);
        }
    }

    fn take(&mut self, step: &plan::Step, now: Ms) {
        let (id, to) = (step.id, step.to);
        // Only with fresh news of it: the plan may be from before the last order.
        let Some(Some(l)) = self.see(id, now) else { return };
        if !step.protected {
            if self.order(Ask::Migrate { id, identity: l.identity, to: NodeRef { id: to, name: self.name(to) } }) {
                self.asked_move.insert(id, to);
            }
            return;
        }
        if !self.read_since_written(&machine_key(id)) {
            return;
        }
        let own = self.holds(&machine_key(id), now).map(|o| o.epoch);
        let me = self.me();
        let (here, there) = (self.name(me), self.name(to));
        let still_armed = weak!(self, MoveWhileArmed);
        match step.how {
            How::Live => {
                let armed = self.machines[&id].0.armed;
                // RULE: from here on nobody else may start it, so it can lose its deadline.
                let Some(epoch) = own.or((!armed).then_some(0)) else { return };
                self.change(id, now, |m| {
                    m.moving = Some(to);
                    m.armed = still_armed;
                    m.floor = m.floor.max(epoch).max(l.epoch);
                    m.note = format!("being moved from {here} to {there}: not protected meanwhile");
                });
            }
            // A move that failed left it without a deadline. Once it is off, it is left to the others.
            How::Restart if !self.machines[&id].0.armed => {
                let r = &self.machines[&id].0;
                if r.claim.is_some() || r.running.is_some() {
                    // First, or it would look like a person who switches it off.
                    self.change(id, now, |m| {
                        m.excuse();
                        (m.claim, m.running) = (None, None);
                        m.note = format!("shut down to start on another node because {here} enters maintenance");
                    });
                } else {
                    self.shut_down(id, l.epoch, now);
                    self.stepping = Some((id, now));
                }
            }
            How::Restart => {
                let sent = self.change(id, now, |m| {
                    m.excuse();
                    (m.target, m.claim, m.running, m.left) = (Some(to), None, None, Some(Left { node: me, to: Some(to) }));
                    m.note = format!("restarted on {there} because {here} enters maintenance");
                });
                if sent {
                    self.stepping = Some((id, now));
                }
            }
        }
    }
}
