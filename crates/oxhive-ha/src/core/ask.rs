//! What people ask for, and what they are told. A request returns the change to write: whoever
//! asked sends it and learns whether it was accepted.

use super::*;
use crate::past::{Glance, LastStop};

impl Core {
    pub(super) fn writable(&self) -> Result<(), String> {
        if self.snap_at.is_none() || !self.snap.quorum { Err("there is no quorum: nothing shared can be changed now".into()) } else { Ok(()) }
    }

    pub fn protect(&self, id: u32, order: u32, now: Ms) -> Result<Say, String> {
        self.writable()?;
        if self.versions.contains_key(&machine_key(id)) {
            return Err("there is already a protected machine with that number".into());
        }
        let Some(Some(l)) = self.see(id, now) else {
            return Err("the VM manager of this node does not have it, or does not answer".into());
        };
        // Of one that is off, nobody could tell whether it runs unprotected on another node.
        match l.state {
            State::Running { .. } => {}
            State::Off { .. } => return Err("it is off: start it first, and protect it where it runs".into()),
            _ => return Err("it is being moved".into()),
        }
        for (n, (r, _)) in self.reports.iter().filter(|(n, _)| **n != self.me()) {
            let Some(o) = r.machines.iter().find(|o| o.identity == l.identity) else { continue };
            if o.running {
                return Err(format!("{} says that it also runs there", self.name(*n)));
            }
        }
        // Only the deadline would keep two copies apart. Of a node that does not say who it is, it is not known.
        for (n, (r, _)) in self.reports.iter().filter(|(n, _)| **n != self.me()) {
            if l.drives.iter().any(|d| self.drives.get(d).is_some_and(|who| r.drives.get(d) == Some(who))) {
                let (here, there) = (self.name(self.me()), self.name(*n));
                return Err(format!("{here} and {there} have the same host name for the NFS server with its disks, so it takes them for one computer and its locks do not keep them apart. Give each node a host name of its own, restart them, and protect it then"));
            }
        }
        let max = oxhive_placement::model::MAX_AMOUNT;
        if l.cpu > max || l.memory_mib > max {
            return Err("its size is out of range".into());
        }
        let m = Machine {
            identity: l.identity,
            name: clean(&l.name),
            cpu: l.cpu,
            memory_mib: l.memory_mib,
            order,
            target: Some(self.me()),
            ..Default::default()
        };
        Ok(write(machine_key(id), &m, self.version(&machine_key(id))))
    }

    pub(super) fn edit(&self, id: u32, f: impl FnOnce(&mut Machine)) -> Result<Say, String> {
        self.writable()?;
        let (mut m, version) = self.machines.get(&id).cloned().ok_or("that machine is not protected")?;
        f(&mut m);
        Ok(write(machine_key(id), &m, version))
    }

    pub fn unprotect_request(&self, id: u32) -> Result<Say, String> {
        self.edit(id, |m| {
            m.leaving = true;
            m.end_wish(Err("its protection was removed first".into()));
        })
    }

    /// Also clears previous failures.
    pub fn want(&self, id: u32, wanted: Wanted) -> Result<Say, String> {
        self.edit(id, |m| {
            m.wanted = wanted;
            if wanted == Wanted::Stopped {
                m.end_wish(Err("a person asked for it to be off".into()));
            }
            (m.gave_up, m.attempts, m.locked) = (false, 0, None);
            m.avoid.clear();
            m.note = if wanted == Wanted::Running { "a person asked for it to run" } else { "a person asked for it to be off" }.into();
        })
    }

    /// A person has looked: `node`, which nobody hears, no longer runs it and is not going to. The lease that it may have is still waited for.
    pub fn start_elsewhere(&self, id: u32, node: u64, person: &str, now: Ms) -> Result<Say, String> {
        self.writable()?;
        let (m, _) = self.machines.get(&id).ok_or("that machine is not protected")?;
        // RULE: while its node is heard it is not a person who knows it better.
        if self.left_on(m, now) != Some(node) {
            let name = self.name(node);
            return Err(if m.target == Some(node) && self.answers(node, now) { format!("{name} answers, so it goes on with it by itself") } else { format!("it does not wait for anybody because of {name}: look at it again") });
        }
        let runs = |r: &Report| r.machines.iter().any(|l| l.identity == m.identity && l.running);
        if let Some((n, _)) = self.reports.iter().find(|(n, (r, _))| self.alive(**n, now) && runs(r)) {
            return Err(format!("{} says that it runs there", self.name(*n)));
        }
        let by: String = clean(person).chars().take(64).collect();
        let note = format!("{by} said that it no longer runs on {}", self.name(node));
        let floor = m.floor.max(self.snap.applied);
        self.edit(id, |m| {
            m.end_wish(Err(note.clone()));
            (m.target, m.moving, m.claim, m.running, m.left) = (None, None, None, None, None);
            // Nothing that was given before counts any more.
            (m.armed, m.floor, m.attempts, m.locked) = (true, floor, 0, None);
            m.avoid.clear();
            m.word = Some(Word { node, by, started: None, back: false });
            m.note = note;
        })
    }

    pub fn reorder(&self, id: u32, order: u32) -> Result<Say, String> {
        self.edit(id, |m| m.order = order)
    }

    pub fn is_protected(&self, id: u32) -> bool {
        self.machines.contains_key(&id)
    }

    pub fn start_maintenance(&self, plan: &str, yes: &Accepted, now: Ms) -> Result<Say, String> {
        self.start_emptying(plan, yes, None, now)
    }

    /// `leave`: who asks that the node leaves the cluster after it.
    pub fn start_emptying(&self, plan: &str, yes: &Accepted, leave: Option<String>, now: Ms) -> Result<Say, String> {
        self.writable()?;
        if self.maintenance.contains_key(&self.me()) {
            return Err("this node is already in maintenance or on its way".into());
        }
        let p = self.plan_for(now, leave.is_some()).ok_or("the plan is not ready: ask for it again")?;
        if p.id != plan {
            return Err("the plan has changed since it was shown: look at it again".into());
        }
        if !p.blockers.is_empty() || !p.risks.is_empty() && !yes.risk {
            return Err(p.summary);
        }
        if p.undecided.iter().any(|d| !yes.leave.contains(&d.id) && !yes.stop.contains(&d.id)) {
            return Err(format!("{}. Wait for it, or say which ones stay here (leave) or are shut down (stop)", p.summary));
        }
        if let Some(id) = yes.leave.iter().find(|id| yes.stop.contains(id) || !p.undecided.iter().any(|d| d.id == **id) && !p.stops.iter().any(|s| s.id == **id)) {
            return Err(format!("machine {id} cannot be left here: only one that is not decided, or that would be shut down"));
        }
        if let Some(id) = yes.stop.iter().find(|id| !p.undecided.iter().any(|d| d.id == **id && d.start_on.is_some())) {
            return Err(format!("machine {id} cannot be shut down like that: only one that is not decided, and that is known to be able to start on another node"));
        }
        // What was shown is what was accepted: nothing else is shut down.
        let mut restart: BTreeSet<u32> = p.stops.iter().map(|s| s.id).filter(|id| !yes.leave.contains(id)).collect();
        if !restart.is_empty() && !yes.stops {
            return Err(format!("{}. That has to be accepted apart, with accept_stops", p.summary));
        }
        restart.extend(&yes.stop);
        let cut = restart.intersection(&yes.cut).copied().collect();
        let m = Maintenance { phase: Phase::Draining, accept_risk: yes.risk, restart, cut, stay: yes.leave.clone(), waits: None, leave, note: "starting".into() };
        Ok(write(maintenance_key(self.me()), &m, self.version(&maintenance_key(self.me()))))
    }

    /// A machine that waits because it cannot leave without stopping, or that was left here, may be shut down, and with `cut` its power may
    /// be cut if it does not do it.
    pub fn accept_restart(&self, node: u64, id: u32, cut: bool) -> Result<Say, String> {
        self.writable()?;
        let key = maintenance_key(node);
        let Some((m, version)) = self.maintenance.get(&node).filter(|(m, _)| m.phase == Phase::Draining && (m.waits == Some(id) || m.stay.contains(&id))) else {
            return Err("that machine is not waiting for this".into());
        };
        if m.restart.contains(&id) && !cut {
            return Err("it has already been asked to shut down and does not: accept that its power is cut, with accept_power_cut, or shut it down from inside".into());
        }
        let what = if m.restart.contains(&id) { "cut the power of" } else { "shut down" };
        let mut m = Maintenance { waits: None, note: format!("a person accepted to {what} the machine that waited"), ..m.clone() };
        m.restart.insert(id);
        m.stay.remove(&id);
        if cut {
            m.cut.insert(id);
        }
        Ok(write(key, &m, *version))
    }

    /// Cancels it halfway or ends it. What was moved stays where it is.
    pub fn stop_maintenance(&self, node: u64) -> Result<Say, String> {
        self.writable()?;
        let key = maintenance_key(node);
        // Its flag may be on without a record: set by hand, or by an order that arrived too late.
        if !self.versions.contains_key(&key) && !self.flagged(node) {
            return Err("that node is not in maintenance".into());
        }
        let version = self.version(&key);
        let restart = self.maintenance.get(&node).map(|(m, _)| m.restart.clone()).unwrap_or_default();
        Ok(write(key, &Maintenance { phase: Phase::Ending, accept_risk: false, restart, cut: BTreeSet::new(), stay: BTreeSet::new(), waits: None, leave: None, note: "ending".into() }, version))
    }

    // ---- Explaining ----

    pub fn problems(&self, now: Ms) -> Vec<String> {
        let mut v = vec![];
        if self.snap_at.is_none_or(|t| now >= t + self.s.lease / 2) {
            v.push(format!("the cluster module does not answer: {}", self.snap_error.as_deref().unwrap_or("not asked yet")));
        } else if !self.snap.quorum {
            v.push("there is no quorum. Protected machines stop when their lease ends; the others and the hosts carry on".into());
        } else {
            v.extend(self.unsaved().map(|e| format!("{e}. If a node failed now, its machines might not start elsewhere. Look at the disks of the nodes that vote")));
        }
        if !self.healthy(now) {
            v.push(format!("the VM manager does not answer: {}", self.local_error.as_deref().unwrap_or("not asked yet")));
        }
        v.extend(self.write_error.iter().map(|e| format!("the cluster refuses to write: {e}")));
        if self.unreadable.contains(oxhive_placement::rules::RECORD) {
            v.push("the rules between machines cannot be read, so machines start as if there were none".into());
        }
        v.extend(self.unreadable.iter().filter(|k| *k != oxhive_placement::rules::RECORD).map(|k| format!("the shared record {k} cannot be read, so nothing is done about it")));
        v
    }

    /// Why nothing can be promised although there is a majority. What is under way goes on trying:
    /// a change that is saved is what ends this.
    pub(super) fn unsaved(&self) -> Option<String> {
        (self.snap.quorum && !self.snap.consensus.saves).then(|| "there is a majority, but it does not save the changes in time".into())
    }

    /// What does not stop this module, but takes away part of what it promises.
    fn warnings(&self, now: Ms) -> Vec<String> {
        let mut v: Vec<_> = self.abstainers().map(|n| format!("{n} is in the cluster but does not vote yet: start it, or wait for it to catch up")).collect();
        v.extend(self.no_node_to_spare(now));
        let w = self.world(now);
        let theirs: BTreeSet<u64> = self.machines.values().filter(|(m, _)| m.wanted == Wanted::Running && !m.gave_up).filter_map(|(m, _)| m.target).collect();
        v.extend(theirs.into_iter().filter_map(|n| w.beyond(n)));
        for (id, (m, _)) in self.machines.iter().filter(|(_, (m, _))| m.locked == Some(Locked::Long)) {
            v.push(format!("{} ({id}) does not start. {}", m.name, m.note));
        }
        for (id, (m, _)) in &self.machines {
            v.extend(self.left_on(m, now).map(|node| format!("{} ({id}): {}", m.name, self.waits_for_a_person(node))));
        }
        v
    }

    /// Said once for all the machines, with what a person can do about it.
    fn no_node_to_spare(&self, now: Ms) -> Option<String> {
        let voters: Vec<_> = self.snap.nodes.iter().filter(|n| n.voter).collect();
        let third = self.third();
        let missing = voters.iter().filter(|n| !self.answers(n.id, now)).map(|n| n.name.as_str());
        let missing: Vec<_> = missing.chain(third.filter(|(_, answers)| !answers).map(|(title, _)| title)).collect();
        let total = voters.len() + usize::from(third.is_some());
        let left = total - missing.len();
        if !self.snap.quorum || left * 2 <= total || (left - 1) * 2 > total {
            return None;
        }
        let (now, then) = if missing.is_empty() {
            let todo = match self.snap.nodes.len() {
                2 => "Add a third node, or give the third vote to a shared drive or to a witness",
                0 | 1 => "Add nodes until there are three, or one and a shared drive or a witness with the third vote",
                _ => "It takes three nodes that vote",
            };
            (format!("only {total} of the nodes vote"), todo.to_string())
        } else {
            // Another node would raise the majority as well, so it is no way out.
            let of = if third.is_some() { "votes" } else { "nodes that vote" };
            (format!("{} of the {total} {of} {} not answer: {}", missing.len(), if missing.len() == 1 { "does" } else { "do" }, missing.join(", ")), format!("Bring {} back", missing.join(" or ")))
        };
        Some(format!("{now}. If one more of them failed, no machine would start elsewhere and the protected ones would stop. {then}"))
    }

    /// The third vote that is in a drive or in a witness, and whether it is there.
    fn third(&self) -> Option<(&str, bool)> {
        self.snap.third.as_ref().filter(|t| t.votes).map(|t| (t.title.as_str(), t.answers && !t.spoilt))
    }

    fn abstainers(&self) -> impl Iterator<Item = &str> {
        self.snap.nodes.iter().filter(|n| !n.voter).map(|n| n.name.as_str())
    }

    /// Why nothing could be decided if that node were lost now.
    pub(super) fn no_majority_without(&self, node: u64, now: Ms) -> Option<String> {
        let voters = self.snap.nodes.iter().filter(|n| n.voter || weak!(self, CountTheSilent));
        let (total, left) = (voters.clone().count(), voters.filter(|n| n.id != node && self.answers(n.id, now)).count());
        if let Some((title, answers)) = self.third() {
            let (total, left) = (total + 1, left + usize::from(answers));
            let silent = if answers { "" } else { ", which does not answer" };
            return (left * 2 <= total).then(|| format!("without {} only {left} of the {total} votes would be left, which is not a majority: the other ones are of the nodes and of {title}{silent}", self.name(node)));
        }
        let quiet: Vec<_> = self.abstainers().collect();
        (left * 2 <= total).then(|| {
            let mut e = format!("without {} only {left} of the {total} nodes that vote would be left, which is not a majority", self.name(node));
            if !quiet.is_empty() {
                e += &format!(" ({} does not vote yet)", quiet.join(", "));
            }
            e
        })
    }

    pub fn status(&self, now: Ms) -> Status {
        // What the others do is only known through the majority.
        let alone = !self.snap.quorum;
        let node = |n: &crate::shared::NodeView| NodeStatus {
            id: n.id,
            name: n.name.clone(),
            alive: self.answers(n.id, now) || alone && n.id == self.me() && self.healthy(now),
            maintenance: self.shut(n.id),
            text: match (self.shut(n.id), self.stable(n.id, now)) {
                (true, _) => self.maintenance.get(&n.id).map_or("in maintenance, set from outside this module: it receives nothing until somebody ends it".into(), |(m, _)| m.note.clone()),
                _ if alone && n.id == self.me() => "it answers, but it does not reach a majority of the nodes, so it can decide nothing".into(),
                _ if alone => format!("nothing is heard of it from {}, which does not reach a majority of the nodes", self.name(self.me())),
                (_, Ok(())) => "it can receive machines".into(),
                (_, Err(e)) => format!("it receives no machines: {e}"),
            },
        };
        let world = self.world(now);
        let machine = |(id, (m, _)): (&u32, &(Machine, u64))| {
            let (mut could_start_on, mut cannot) = (vec![], BTreeMap::new());
            let undecided = self.unsaved().or_else(|| m.target.and_then(|t| self.no_majority_without(t, now)));
            for n in self.snap.nodes.iter().filter(|n| m.target != Some(n.id)) {
                let yes = if self.shut(n.id) { Err("it is in maintenance".into()) } else if let Some(e) = &undecided { Err(e.clone()) } else { self.says_yes(*id, n.id).and_then(|()| world.forbids(Key::Protected(*id), n.id)) };
                match yes {
                    Ok(()) => could_start_on.push(n.name.clone()),
                    Err(e) => drop(cannot.insert(n.name.clone(), e)),
                }
            }
            let undecided = undecided.is_some();
            let unasked = self.snap.nodes.iter().any(|n| m.target != Some(n.id) && !self.shut(n.id) && self.could_start(*id, n.id).late);
            let elsewhere = if !could_start_on.is_empty() || undecided { Some(true) } else { (!unasked).then_some(false) };
            MachineStatus { id: *id, stopped: None, left_on: self.left_on(m, now), record: m.clone(), text: self.explain(*id, m, elsewhere, now), could_start_on, cannot, undecided }
        };
        Status {
            node: self.me(),
            problems: self.problems(now),
            warnings: self.warnings(now),
            coordinator: self.holder(COORDINATOR).map(|(n, _)| self.name(n)),
            nodes: self.snap.nodes.iter().map(node).collect(),
            machines: self.machines.iter().map(machine).collect(),
            maintenance: self.maintenance.iter().map(|(n, (m, _))| (*n, m.clone())).collect(),
        }
    }

    /// For the memory of when they stopped.
    pub fn glance(&self, now: Ms) -> Vec<Glance> {
        let me = self.me();
        let doubt = |id: &u32, t: u64| if t == me { self.local.get(id).is_some_and(|l| matches!(l.state, State::Off { .. })) } else { !self.alive(t, now) };
        let one = |(id, (m, _)): (&u32, &(Machine, u64))| Glance {
            record: m.clone(),
            node: m.target.map(|t| self.name(t)).unwrap_or_default(),
            doubt: m.target.is_some_and(|t| doubt(id, t)),
        };
        self.machines.iter().map(one).collect()
    }

    /// For people: why this node ends one now. The order itself does not depend on it.
    pub fn why_it_ends(&self, id: u32, now: Ms) -> String {
        let here = self.name(self.me());
        let kept = self.holds(&machine_key(id), now).is_some_and(|o| now < self.run_until(o));
        match self.machines.get(&id).map(|(m, _)| m) {
            _ if !kept => format!("{here} could not renew its lease"),
            _ if self.shutting.contains_key(&id) => format!("it did not shut down within {} s", self.s.shutdown / 1000),
            Some(m) if m.target != Some(self.me()) => m.note.clone(),
            _ => String::new(),
        }
    }

    /// The node that it is leaving, while that one still has it.
    fn being_shut_down(&self, id: u32, m: &Machine, now: Ms) -> Option<String> {
        let from = m.left.as_ref().filter(|l| l.to.is_some() && l.to == m.target)?.node;
        let there = m.armed && m.running.is_none() && m.wanted == Wanted::Running && self.holder(&machine_key(id)).is_some_and(|(n, _)| n == from);
        (there && self.answers(from, now)).then(|| self.name(from))
    }

    /// Without a deadline only a person can know whether it still runs on a node that nobody hears.
    pub(crate) fn left_on(&self, m: &Machine, now: Ms) -> Option<u64> {
        let open = !m.armed && m.wanted == Wanted::Running && !m.gave_up && !m.leaving;
        m.target.filter(|t| open && *t != self.me() && self.snap.quorum && !self.alive(*t, now))
    }

    fn waits_for_a_person(&self, node: u64) -> String {
        let name = self.name(node);
        let had = "It was being moved, or had just been protected, so it had no deadline: it may still run there, and no other node starts it";
        if self.snap.nodes.iter().any(|n| n.id == node) {
            format!("it waits for a person since {name} stopped answering. {had}. If {name} comes back, it goes on there")
        } else {
            format!("it waits for a person since {name} was removed from the cluster. {had}")
        }
    }

    /// `elsewhere`: whether another node could start it, or nothing if one has not said it.
    fn explain(&self, id: u32, m: &Machine, elsewhere: Option<bool>, now: Ms) -> String {
        let place = m.target.map_or_else(|| "no node".into(), |t| self.name(t));
        let homeless = m.armed && m.wanted == Wanted::Running && !m.target.is_some_and(|t| self.answers(t, now));
        let mut text = if m.leaving {
            "its protection is being removed".to_string()
        } else if m.gave_up {
            format!("{}. It will not be tried again until a person asks for it", m.note)
        } else if let Some(node) = self.left_on(m, now) {
            self.waits_for_a_person(node)
        } else if let Some(from) = self.being_shut_down(id, m, now).filter(|_| self.maintenance.values().any(|(x, _)| x.waits == Some(id) && x.restart.contains(&id))) {
            format!("it was asked to shut down and has not done it, so it goes on running on {from}. It starts on {place} once it is off")
        } else if let Some(from) = self.being_shut_down(id, m, now) {
            format!("it is being shut down on {from}, which may take up to {} s, and then it starts on {place}", self.s.shutdown / 1000)
        } else if let Some(w) = self.why.get(&id) {
            w.clone()
        } else if let Some(w) = m.target.filter(|t| self.answers(*t, now)).and_then(|t| self.reports.get(&t)?.0.stuck.get(&id)) {
            // Its node knows it, and it may not run there.
            w.clone()
        } else if m.wanted == Wanted::Stopped {
            if m.note.is_empty() { "it is off, as asked".into() } else { m.note.clone() }
        } else if m.locked.is_some() {
            m.note.clone()
        } else if homeless {
            match self.world(now).place(Key::Protected(id), &self.s, &|n| self.says_yes(id, n)) {
                Ok(_) => format!("waiting to be assigned to a node: {}", m.note),
                Err(e) => format!("no node can start it: {e}"),
            }
        } else if m.running.is_some() && (m.armed || m.moving.is_some()) {
            format!("it runs on {place}")
        } else if m.armed {
            format!("it is about to start on {place}: {}", m.note)
        } else if m.moving.is_some() {
            m.note.clone()
        } else if m.note.is_empty() {
            format!("it is not protected yet: {place} is preparing it")
        } else {
            format!("it is not protected yet: {}", m.note)
        };
        if m.running.is_some() && m.armed {
            text += match elsewhere {
                Some(true) => "",
                Some(false) => ". If that node failed, it could not start anywhere else",
                None => ". It is not known yet whether another node could start it if that one failed",
            };
        }
        if let Some(w) = m.word.as_ref().filter(|w| w.back) {
            let from = self.name(w.node);
            text += &format!(". It was also running on {from} when another node started it, so two copies wrote on its disk. The one of {from} is paused, and a person has to look at the disk before switching it off");
        }
        text
    }
}

fn write(key: String, m: &impl Serialize, expect: u64) -> Say {
    Say::Put { key, value: Some(serde_json::to_string(m).expect("records are plain data")), expect }
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub node: u64,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    /// Who decides where machines go.
    pub coordinator: Option<String>,
    pub nodes: Vec<NodeStatus>,
    pub machines: Vec<MachineStatus>,
    pub maintenance: BTreeMap<u64, Maintenance>,
}

#[derive(Clone, Debug, Serialize)]
pub struct NodeStatus {
    pub id: u64,
    pub name: String,
    pub alive: bool,
    pub maintenance: bool,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MachineStatus {
    pub id: u32,
    #[serde(flatten)]
    pub record: Machine,
    pub text: String,
    pub could_start_on: Vec<String>,
    /// Its node, which does not answer or was removed while it had no deadline: it may still run there, so nobody starts it until a person looks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_on: Option<u64>,
    /// If its node failed, too few would be left to decide anything: `warnings` says it once for all.
    pub undecided: bool,
    pub cannot: BTreeMap<String, String>,
    /// The core does not know it: it comes from `past`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<LastStop>,
}
