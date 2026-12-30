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

/// A node as somewhere to move a machine.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Place {
    pub id: u64,
    pub name: String,
    pub yes: bool,
    /// Why not.
    pub why: String,
    /// It is not a no: it is not known yet, and it is asked again.
    pub late: bool,
    /// What would be worse than now. It can be done all the same.
    pub warnings: Vec<String>,
}

impl Core {
    /// What emptying this node would take. `None` while the VM manager has not answered everything.
    pub fn plan(&self, now: Ms) -> Option<Plan> {
        self.plan_for(now, false)
    }

    /// `leave`: the node is not coming back, and what nobody protects stays running on it.
    pub fn plan_for(&self, now: Ms, leave: bool) -> Option<Plan> {
        let me = self.me();
        if !self.healthy(now) || self.snap_at.is_none() {
            return None;
        }
        let w = self.world(now);
        let others: Vec<u64> = w.nodes.iter().filter(|(n, s)| **n != me && s.closed.is_none()).map(|(n, _)| *n).collect();
        let mut movers = vec![];
        let begun = self.maintenance.get(&me).map(|(m, _)| m).filter(|m| m.phase == Phase::Draining);
        for l in self.leaving_here(leave).filter(|l| l.stuck().is_none() && !begun.is_some_and(|m| m.stay.contains(&l.id))) {
            let mut live = BTreeMap::new();
            for n in &others {
                let (a, _) = self.can_move.get(&(l.id, *n)).filter(|(_, t)| now < t + MOVE_ANSWER)?;
                // One that failed is tried again: it is not a no of the other node.
                let failed = self.not_yet(l.id, *n, now).filter(|_| a.yes);
                let since = self.silent.get(&(l.id, *n)).filter(|_| a.late);
                live.insert(*n, match (failed, since) {
                    (Some(why), _) => Answer { late: true, ..Answer::no(format!("its move failed and is tried again: {why}")) },
                    (None, Some(since)) => Answer { why: format!("not known since {since}: {}", a.why), ..a.clone() },
                    _ => a.clone(),
                });
            }
            let record = self.machines.get(&l.id).map(|(m, _)| m).filter(|m| m.identity == l.identity);
            // Starting it elsewhere needs its protection to be complete, or this node to leave it to the
            // others once it is off, as it does in maintenance.
            let start = others.iter().map(|n| match record {
                Some(m) if m.armed || m.moving.is_none() && m.target == Some(me) && self.flagged(me) => (*n, self.could_start(l.id, *n)),
                _ => (*n, Answer::no("it is not protected at the moment")),
            });
            let key = if record.is_some() { Key::Protected(l.id) } else { Key::Other(me, l.id) };
            movers.push(Mover { key, id: l.id, name: l.name.clone(), live, start: start.collect(), stop: begun.is_some_and(|m| m.restart.contains(&l.id)) });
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
        let to: BTreeSet<u64> = plan.steps.iter().map(|s| s.to).collect();
        plan.warnings.extend(to.into_iter().filter_map(|n| after.beyond(n)));
        for (id, node) in plan::exposed(&after, &protected, &self.s, &|id, n| self.says_yes(id, n)) {
            let (name, node) = (&self.machines[&id].0.name, self.name(node));
            plan.warnings.push(format!("while {here} is out, {name} ({id}) would have nowhere to start if {node} failed"));
        }
        let stuck = self.stuck_here(leave);
        plan.warnings.extend(stuck.clone());
        if leave {
            let stay: Vec<_> = self.running_here().filter(|l| !self.has_record(l)).map(|l| format!("{} ({})", l.name, l.id)).collect();
            if !stay.is_empty() {
                plan.warnings.push(format!("stay running on {here}, because nobody protects them: {}", stay.join(", ")));
            }
        }
        plan.accepted = plan.blockers.is_empty() && plan.risks.is_empty() && plan.undecided.is_empty() && plan.stops.is_empty();
        plan.id = plan::fingerprint(&(&plan.steps, &plan.blockers, &plan.risks, &plan.undecided));
        let summary = if !plan.blockers.is_empty() {
            format!("{here} cannot be emptied: {}", plan.blockers.join(". "))
        } else if !plan.undecided.is_empty() {
            format!("How to empty {here} is not decided. It is not known yet {}. It is asked again", plan.undecided.iter().map(|d| d.text.as_str()).collect::<Vec<_>>().join(", nor "))
        } else if !plan.risks.is_empty() {
            format!("Emptying {here} is not safe: {}", plan.risks.join(". "))
        } else if let Some(stuck) = stuck {
            format!("{} can leave {here}. {stuck}", counted(plan.steps.len(), "other machine"))
        } else if plan.steps.is_empty() {
            format!("Nothing runs on {here}: it can enter maintenance now")
        } else {
            format!("{here} can enter maintenance after moving {}", counted(plan.steps.len(), "machine"))
        };
        plan.summary = format!("{}{summary}", stopped(&plan.stops));
        Some(plan)
    }

    fn running_here(&self) -> impl Iterator<Item = &Local> {
        self.local.values().filter(|l| matches!(l.state, State::Running { .. } | State::Moving))
    }

    fn has_record(&self, l: &Local) -> bool {
        self.machines.get(&l.id).is_some_and(|(m, _)| m.identity == l.identity)
    }

    /// The ones that have to go before the node is empty.
    fn leaving_here(&self, leave: bool) -> impl Iterator<Item = &Local> {
        self.running_here().filter(move |l| !leave || self.has_record(l) || l.state == State::Moving)
    }

    /// The machines that wait for a person: the others leave, but the node is not ready while they are here.
    fn stuck_here(&self, leave: bool) -> Option<String> {
        let all: Vec<_> = self.local.values().filter(|l| !leave || self.has_record(l)).filter_map(|l| Some(format!("{} ({}) stays until a person looks at it: {}", l.name, l.id, clean(l.stuck()?)))).collect();
        (!all.is_empty()).then(|| format!("{} is not ready to be switched off meanwhile. {}", self.name(self.me()), all.join(". ")))
    }

    /// Whether some move is under way. One that waits for a person holds nothing back.
    pub(super) fn is_moving(&self) -> bool {
        let me = Some(self.me());
        let goes = |id: &u32| self.local.get(id).is_none_or(|l| l.stuck().is_none());
        self.asked_move.keys().any(goes)
            || self.machines.iter().any(|(id, (m, _))| m.target == me && m.moving.is_some() && goes(id))
            || self.local.values().any(|l| l.state == State::Moving && l.stuck().is_none())
    }

    /// Somebody wants to know where a machine could be moved: the questions begin to be asked.
    pub fn want_places(&mut self, id: u32, now: Ms) {
        self.move_asked.insert(id, now);
    }

    /// Where a protected machine of this node could be moved while it runs, node by node. `None` while the
    /// VM manager has not answered everything. It changes nothing and promises nothing: it is looked at again
    /// when it moves.
    pub fn places(&self, id: u32, now: Ms) -> Result<Option<Vec<Place>>, String> {
        let me = self.me();
        let (m, _) = self.machines.get(&id).ok_or("it is not protected")?;
        if self.shut(me) {
            return Err(format!("{} is in maintenance, which already moves what runs there", self.name(me)));
        }
        if !self.healthy(now) || self.snap_at.is_none() {
            return Ok(None);
        }
        let runs = self.local.get(&id).is_some_and(|l| l.identity == m.identity && matches!(l.state, State::Running { .. }));
        if self.local.get(&id).is_some_and(|l| l.starting) {
            return Err("it is starting: ask again once it runs".into());
        }
        if m.target != Some(me) || !runs {
            return Err("it does not run on this node now".into());
        }
        if m.leaving || m.wanted != Wanted::Running || !m.armed || m.moving.is_some() {
            return Err("its protection is changing at the moment, or it is already being moved".into());
        }
        let (w, key) = (self.world(now), Key::Protected(id));
        // Where it is now it could start again: nobody asks that about a machine that runs.
        let can = |i: u32, n: u64| if (i, n) == (id, me) { Ok(()) } else { self.says_yes(i, n) };
        let protected: Vec<u32> = self.machines.iter().filter(|(_, (m, _))| m.wanted == Wanted::Running && !m.gave_up).map(|(id, _)| *id).collect();
        let homeless = |w: &World| plan::exposed(w, &protected, &self.s, &can).into_iter().map(|(id, _)| id).collect::<BTreeSet<_>>();
        let before = homeless(&w);
        let mut out = vec![];
        for (n, site) in w.nodes.iter().filter(|(n, _)| **n != me) {
            let mut place = Place { id: *n, name: site.name.clone(), ..Default::default() };
            let known = match &site.closed {
                Some(c) => Err(c.clone()),
                None => w.forbids(key, *n).and_then(|()| w.fits(key, *n, &self.s)).and_then(|()| self.not_yet(id, *n, now).map_or(Ok(()), Err)),
            };
            place.why = match known {
                Err(e) => e,
                Ok(()) => {
                    let Some((a, _)) = self.can_move.get(&(id, *n)).filter(|(_, t)| now < t + MOVE_ANSWER) else { return Ok(None) };
                    place.late = a.late;
                    match self.silent.get(&(id, *n)).filter(|_| a.late) {
                        Some(since) => format!("not known since {since}: {}", a.why),
                        None if a.yes => String::new(),
                        None => a.why.clone(),
                    }
                }
            };
            place.yes = place.why.is_empty();
            if place.yes {
                let regrets = w.regrets(key, *n);
                place.warnings.extend(Some(regrets).filter(|r| !r.is_empty()));
                let mut after = w.clone();
                after.put(key, *n);
                for id in homeless(&after).difference(&before) {
                    place.warnings.push(format!("then {} ({id}) would have nowhere to start if its node failed", self.machines[id].0.name));
                }
            }
            out.push(place);
        }
        Ok(Some(out))
    }

    /// Asks the VM manager what the plan, or a person, needs to know. `all` is about every machine here.
    fn ask_moves(&mut self, all: bool, now: Ms) {
        let (w, me) = (self.world(now), self.me());
        let mut asking = self.busy.iter().filter(|l| matches!(l, Lane::CanMove(..))).count();
        for id in self.running_here().filter(|l| l.stuck().is_none()).map(|l| l.id).filter(|id| all || self.move_asked.contains_key(id)).collect::<Vec<_>>() {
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
        self.move_asked.retain(|_, t| now < *t + 30_000);
        let all = active || self.plan_asked.is_some_and(|t| now < t + 30_000);
        if all || !self.move_asked.is_empty() {
            self.ask_moves(all, now);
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
        let moving = self.is_moving();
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
        let leave = m.leave.is_some();
        let left = self.leaving_here(leave).count();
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
        if let Some(by) = m.leave.clone().filter(|_| empty && m.phase == Phase::Ready) {
            if let Some(e) = &self.not_removed {
                let text = clean(&format!("nothing protected runs on it, but it cannot leave the cluster yet: {e}. It is tried again"));
                if m.note != text {
                    return note(self, Phase::Ready, text);
                }
            }
            return self.try_shared(Say::Remove { node: me, by }, "remove", now);
        }
        if empty {
            return note(self, Phase::Ready, "nothing runs on it: it can be switched off".into());
        }
        if m.phase == Phase::Ready {
            return note(self, Phase::Draining, "something runs on it again".into());
        }
        // Those whose power may not be cut are waited for, and it is said which ones.
        let quiet = self.shutting.keys().copied().find(|id| {
            let runs = self.local.get(id).is_some_and(|l| matches!(l.state, State::Running { .. }));
            runs && self.overdue(*id, now) && m.restart.contains(id) && !m.cut.contains(id)
        });
        if let Some(id) = quiet {
            let name = self.local.get(&id).map_or("it", |l| &l.name);
            let text = format!(
                "{name} ({id}) was asked to shut down and has not done it in {} s. It goes on running here and the rest waits. Shut it down from inside, accept that its power is cut, or end the maintenance",
                self.s.shutdown / 1000
            );
            let new = Maintenance { waits: Some(id), note: clean(&text), ..m.clone() };
            if new != m {
                self.put(maintenance_key(me), Some(&new), version, now);
            }
            return;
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
        let Some(plan) = self.plan_for(now, leave) else { return };
        if !plan.blockers.is_empty() || !plan.risks.is_empty() && !m.accept_risk {
            return note(self, Phase::Draining, format!("waiting, and trying again whenever something changes. {}", plan.summary));
        }
        // RULE: what the person accepted is the limit. The plan of now may be worse.
        let allowed = |s: &&plan::Step| s.how == How::Live || m.restart.contains(&s.id);
        let Some(step) = plan.steps.iter().find(allowed) else {
            let wait = |this: &mut Self, waits: Option<u32>, text: String| {
                let new = Maintenance { waits, note: clean(&text), ..m.clone() };
                if new != m {
                    this.put(maintenance_key(me), Some(&new), version, now);
                }
            };
            let Some(s) = plan.steps.first() else {
                if let Some(d) = plan.undecided.first() {
                    let waits = d.start_on.as_ref().filter(|_| !m.restart.contains(&d.id)).map(|_| d.id);
                    return wait(self, waits, format!("it is not known yet {}. It goes on running here, and this is asked again", d.text));
                }
                let stay = self.running_here().filter(|l| m.stay.contains(&l.id)).map(|l| format!("{} ({})", l.name, l.id)).collect::<Vec<_>>().join(", ");
                let stay = (!stay.is_empty()).then(|| format!("the rest has left. As was asked, these go on running here, so it is not ready to be switched off: {stay}"));
                return if let Some(text) = self.stuck_here(leave).or(stay) { note(self, Phase::Draining, text) };
            };
            let name = self.local.get(&s.id).map_or("it", |l| &l.name);
            let text = format!("{name} ({}) cannot leave without stopping it, and the plan that was accepted did not say so. It goes on running here, and this is tried again. {}", s.id, s.why);
            return wait(self, Some(s.id), text);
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
        match step.how {
            How::Live => {
                let armed = self.machines[&id].0.armed;
                let Some(epoch) = own.or((!armed).then_some(0)) else { return };
                self.send_live(id, to, epoch, l.epoch, now);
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
                    let cut = self.maintenance.get(&me).is_some_and(|(m, _)| m.cut.contains(&id));
                    self.shut_down(id, l.epoch, cut, now);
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

/// What a person has to read first.
fn stopped(l: &[plan::Stops]) -> String {
    let names = l.iter().map(|s| format!("{} ({})", s.name, s.id)).collect::<Vec<_>>().join(", ");
    match l.len() {
        0 => String::new(),
        1 => format!("1 machine is shut down, and stays off until it starts on another node: {names}. "),
        n => format!("{n} machines are shut down, one after another, and each one stays off until it starts on another node: {names}. "),
    }
}
