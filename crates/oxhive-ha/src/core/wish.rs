//! A person asks for a protected machine to go to another node. Any node may write it down; only the one
//! that has the machine carries it out, because it takes away its protection for as long as the move takes.
//! It is tried once: what comes first is that the machine runs.

use super::*;

/// How long it waits for another move, or for an answer, before giving up.
/// The server of a drive that was cut off needed up to three.
const WISH_PATIENCE: Ms = 300_000;

impl Core {
    /// With `stops`, if it cannot move while it runs it is shut down here and started there, and if it is in `cut` its
    /// power is cut if it does not shut down.
    pub fn move_to(&self, id: u32, to: u64, yes: &Accepted, person: &str, now: Ms) -> Result<Say, String> {
        self.writable()?;
        let (m, _) = self.machines.get(&id).ok_or("that machine is not protected")?;
        if !self.snap.nodes.iter().any(|n| n.id == to) {
            return Err("there is no such node in the cluster".into());
        }
        if m.leaving {
            return Err("its protection is being removed: once that ends, move it as any other machine".into());
        }
        if m.wanted != Wanted::Running || m.gave_up {
            return Err("it is off: start it first".into());
        }
        let Some(on) = m.target.filter(|_| m.running.is_some()) else {
            return Err("it is starting: ask again once it runs".into());
        };
        let here = self.name(on);
        if m.moving.is_some() || m.wish.as_ref().is_some_and(Wish::is_pending) {
            return Err("it is already being moved".into());
        }
        if on == to {
            return Err(format!("it already runs on {here}"));
        }
        if !self.answers(on, now) {
            return Err(format!("{here} does not answer, so high availability decides where it goes"));
        }
        if let Some(why) = self.reports.get(&on).and_then(|(r, _)| r.stuck.get(&id)) {
            return Err(why.clone());
        }
        if self.shut(on) {
            return Err(format!("{here} is in maintenance, which already moves what runs there"));
        }
        if self.reports.get(&on).is_none_or(|(r, _)| r.knows < 3) {
            return Err(format!("{here} has an earlier version of Oxhive, which cannot do this: update it first"));
        }
        self.may_go(id, to, now)?;
        let by = clean(person).chars().take(64).collect();
        self.edit(id, |m| m.wish = Some(Wish { to, restart: yes.stops, by, state: Progress::Waiting, why: String::new(), cut: yes.stops && yes.cut.contains(&id) }))
    }

    /// Nothing of the move has been done while it waits. Once it begins, only its node knows how far it is.
    pub fn stay_here(&self, id: u32, person: &str) -> Result<Say, String> {
        self.writable()?;
        let (m, _) = self.machines.get(&id).ok_or("that machine is not protected")?;
        match m.wish.as_ref().map(|w| w.state) {
            Some(Progress::Waiting) if m.moving.is_none() => {}
            Some(Progress::Waiting | Progress::Moving) => return Err("its move has begun: cancel it in the page of the machine".into()),
            _ => return Err("it is not being moved".into()),
        }
        let by: String = clean(person).chars().take(64).collect();
        // RULE: this write fails if its node began meanwhile.
        self.edit(id, |m| m.end_wish(Err(format!("{by} cancelled it"))))
    }

    /// The node receives machines, the rules allow it and there is room.
    fn may_go(&self, id: u32, to: u64, now: Ms) -> Result<(), String> {
        let (w, key) = (self.world(now), Key::Protected(id));
        if let Some(closed) = w.nodes.get(&to).and_then(|n| n.closed.clone()) {
            return Err(format!("{}: {closed}", self.name(to)));
        }
        w.forbids(key, to)?;
        w.fits(key, to, &self.s).map_err(|e| format!("{}: {e}", self.name(to)))
    }

    /// Of a machine of this node. Whether its record was changed, so there is nothing else to do in this turn.
    pub(super) fn carry_out(&mut self, id: u32, m: &Machine, loc: Option<&Local>, now: Ms) -> bool {
        let Some(wish) = m.wish.clone().filter(|w| w.state == Progress::Waiting) else {
            self.wishing.remove(&id);
            return false;
        };
        let to = wish.to;
        if let std::collections::btree_map::Entry::Vacant(e) = self.wishing.entry(id) {
            e.insert(now);
            // What failed before is not what the person asks for.
            self.failed_move.remove(&(id, to));
        }
        let since = self.wishing[&id];
        if let Err(why) = self.still_wished(id, m, to, since, now).and_then(|()| self.may_go(id, to, now)) {
            return self.change(id, now, |m| m.end_wish(Err(why)));
        }
        // Whatever is wrong with it goes first.
        let Some(l) = loc.filter(|l| m.armed && matches!(l.state, State::Running { until: Some(_) })) else { return false };
        let Some(own) = self.holds(&machine_key(id), now) else { return false };
        if self.is_moving() {
            return false;
        }
        let answer = self.can_move.get(&(id, to)).filter(|(a, t)| !a.late && *t >= since && now < t + FRESH_ANSWER).map(|(a, _)| a.clone());
        let Some(answer) = answer else {
            // One that came too late says nothing: it is asked again. Whoever waits reads why in any node.
            let late = self.can_move.get(&(id, to)).filter(|(a, t)| a.late && *t >= since).map(|(a, _)| clean(&a.why));
            if let Some(why) = late.filter(|why| *why != wish.why) {
                return self.change(id, now, |m| if let Some(w) = m.wish.as_mut().filter(|w| w.state == Progress::Waiting) { w.why = why });
            }
            // Somebody may be looking at where it could go: the VM manager refuses a second question about it.
            if self.busy.iter().any(|l| matches!(l, Lane::CanMove(m, _) if *m == id)) {
                return false;
            }
            self.order(Ask::CanMove { id, to: NodeRef { id: to, name: self.name(to) } });
            return false;
        };
        if answer.yes {
            return self.send_live(id, to, own.epoch, l.epoch, now);
        }
        let start = if wish.restart { self.says_yes(id, to).map_err(|e| format!("{}. Nor can it start there: {e}", answer.why)) } else { Err(answer.why.clone()) };
        if let Err(why) = start {
            return self.change(id, now, |m| m.end_wish(Err(why)));
        }
        let me = self.me();
        let note = format!("shut down to start on {}, as {} asked", self.name(to), wish.by);
        self.change(id, now, |m| {
            m.excuse();
            (m.target, m.claim, m.running, m.left) = (Some(to), None, None, Some(Left { node: me, to: Some(to) }));
            m.under_way();
            m.note = note;
        })
    }

    fn still_wished(&self, id: u32, m: &Machine, to: u64, since: Ms, now: Ms) -> Result<(), String> {
        if m.wanted != Wanted::Running || m.gave_up || m.running.is_none() {
            return Err("it stopped before it could be moved".into());
        }
        if self.shut(self.me()) {
            return Err(format!("{} entered maintenance, which moves it by itself", self.name(self.me())));
        }
        if now >= since + WISH_PATIENCE {
            let late = self.can_move.get(&(id, to)).filter(|(a, _)| a.late).map_or(String::new(), |(a, _)| format!(": {}", a.why));
            return Err(format!("the move to {} could not begin within five minutes{late}", self.name(to)));
        }
        Ok(())
    }

    pub(super) fn send_live(&mut self, id: u32, to: u64, epoch: u64, last: u64, now: Ms) -> bool {
        let (here, there) = (self.name(self.me()), self.name(to));
        let still_armed = weak!(self, MoveWhileArmed);
        // RULE: from here on nobody else may start it, so it can lose its deadline.
        self.change(id, now, |m| {
            m.moving = Some(to);
            m.armed = still_armed;
            m.floor = m.floor.max(epoch).max(last);
            m.under_way();
            m.note = format!("being moved from {here} to {there}: not protected meanwhile");
        })
    }
}
