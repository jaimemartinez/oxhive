//! What people ask for, and what they are told. A request returns the change to write: whoever
//! asked sends it and learns whether it was accepted.

use super::*;

impl Core {
    fn writable(&self) -> Result<(), String> {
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

    fn edit(&self, id: u32, f: impl FnOnce(&mut Machine)) -> Result<Say, String> {
        self.writable()?;
        let (mut m, version) = self.machines.get(&id).cloned().ok_or("that machine is not protected")?;
        f(&mut m);
        Ok(write(machine_key(id), &m, version))
    }

    pub fn unprotect_request(&self, id: u32) -> Result<Say, String> {
        self.edit(id, |m| m.leaving = true)
    }

    /// Also clears previous failures.
    pub fn want(&self, id: u32, wanted: Wanted) -> Result<Say, String> {
        self.edit(id, |m| {
            m.wanted = wanted;
            (m.gave_up, m.attempts) = (false, 0);
            m.avoid.clear();
            m.note = if wanted == Wanted::Running { "a person asked for it to run" } else { "a person asked for it to be off" }.into();
        })
    }

    pub fn reorder(&self, id: u32, order: u32) -> Result<Say, String> {
        self.edit(id, |m| m.order = order)
    }

    pub fn is_protected(&self, id: u32) -> bool {
        self.machines.contains_key(&id)
    }

    pub fn start_maintenance(&self, plan: &str, accept_risk: bool, now: Ms) -> Result<Say, String> {
        self.writable()?;
        if self.maintenance.contains_key(&self.me()) {
            return Err("this node is already in maintenance or on its way".into());
        }
        let p = self.plan(now).ok_or("the plan is not ready: ask for it again")?;
        if p.id != plan {
            return Err("the plan has changed since it was shown: look at it again".into());
        }
        if !p.blockers.is_empty() || !p.risks.is_empty() && !accept_risk {
            return Err(p.summary);
        }
        Ok(write(maintenance_key(self.me()), &Maintenance { phase: Phase::Draining, accept_risk, note: "starting".into() }, self.version(&maintenance_key(self.me()))))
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
        Ok(write(key, &Maintenance { phase: Phase::Ending, accept_risk: false, note: "ending".into() }, version))
    }

    // ---- Explaining ----

    pub fn problems(&self, now: Ms) -> Vec<String> {
        let mut v = vec![];
        if self.snap_at.is_none_or(|t| now >= t + self.s.lease / 2) {
            v.push(format!("the cluster module does not answer: {}", self.snap_error.as_deref().unwrap_or("not asked yet")));
        } else if !self.snap.quorum {
            v.push("there is no quorum. Protected machines stop when their lease ends; the others and the hosts carry on".into());
        }
        if !self.healthy(now) {
            v.push(format!("the VM manager does not answer: {}", self.local_error.as_deref().unwrap_or("not asked yet")));
        }
        v.extend(self.write_error.iter().map(|e| format!("the cluster refuses to write: {e}")));
        v.extend(self.unreadable.iter().map(|k| format!("the shared record {k} cannot be read, so nothing is done about it")));
        v
    }

    pub fn status(&self, now: Ms) -> Status {
        let node = |n: &crate::shared::NodeView| NodeStatus {
            id: n.id,
            name: n.name.clone(),
            alive: self.alive(n.id, now),
            maintenance: n.maintenance,
            text: match (n.maintenance, self.stable(n.id, now)) {
                (true, _) => self.maintenance.get(&n.id).map_or("in maintenance, set from outside this module: it receives nothing until somebody ends it".into(), |(m, _)| m.note.clone()),
                (_, Ok(())) => "it can receive machines".into(),
                (_, Err(e)) => format!("it receives no machines: {e}"),
            },
        };
        let machine = |(id, (m, _)): (&u32, &(Machine, u64))| {
            let (mut could_start_on, mut cannot) = (vec![], BTreeMap::new());
            for n in self.snap.nodes.iter().filter(|n| m.target != Some(n.id)) {
                match self.says_yes(*id, n.id) {
                    Ok(()) => could_start_on.push(n.name.clone()),
                    Err(e) => drop(cannot.insert(n.name.clone(), e)),
                }
            }
            MachineStatus { id: *id, record: m.clone(), text: self.explain(*id, m, &could_start_on, now), could_start_on, cannot }
        };
        Status {
            node: self.me(),
            problems: self.problems(now),
            coordinator: self.holder(COORDINATOR).map(|(n, _)| self.name(n)),
            nodes: self.snap.nodes.iter().map(node).collect(),
            machines: self.machines.iter().map(machine).collect(),
            maintenance: self.maintenance.iter().map(|(n, (m, _))| (*n, m.clone())).collect(),
        }
    }

    fn explain(&self, id: u32, m: &Machine, could: &[String], now: Ms) -> String {
        let place = m.target.map_or_else(|| "no node".into(), |t| self.name(t));
        let homeless = m.armed && m.wanted == Wanted::Running && !m.target.is_some_and(|t| self.alive(t, now));
        let mut text = if m.leaving {
            "its protection is being removed".to_string()
        } else if m.gave_up {
            format!("{}. It will not be tried again until a person asks for it", m.note)
        } else if let Some(w) = self.why.get(&id) {
            w.clone()
        } else if m.wanted == Wanted::Stopped {
            if m.note.is_empty() { "it is off, as asked".into() } else { m.note.clone() }
        } else if homeless {
            match self.world(now).place(Key::Protected(id), &self.s, &|n| self.says_yes(id, n)) {
                Ok(_) => format!("waiting to be assigned to a node: {}", m.note),
                Err(e) => format!("no node can start it: {e}"),
            }
        } else if m.running.is_some() {
            format!("it runs on {place}")
        } else if m.armed {
            format!("it is about to start on {place}: {}", m.note)
        } else if m.moving.is_some() {
            m.note.clone()
        } else {
            format!("it is not protected yet: {place} is preparing it")
        };
        if m.running.is_some() && m.armed && could.is_empty() {
            text += ". If that node failed, it could not start anywhere else";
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
    pub cannot: BTreeMap<String, String>,
}
