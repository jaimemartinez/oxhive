//! A VM manager that only pretends: the reference of the contract in docs/HA.md. The tests use
//! it with virtual time, and over HTTP with real processes.

use crate::clock::Ms;
use crate::driver::{Ask, BoxFut, Driver, Failure, Got, Local, Machines, NodeRef, Off, State};
use crate::model::Answer;
use oxhive_placement::promise::Memory;
use axum::extract::{Path, State as With};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

/// The machines of one host. Times are those of its clock.
#[derive(Clone, Debug, Default)]
pub struct Host {
    pub machines: BTreeMap<u32, Local>,
    /// Machines it could start although they are not here yet: their disks are reachable.
    pub reachable: BTreeMap<u32, Local>,
    /// Epoch closed for each number that has no machine here.
    pub closed: BTreeMap<u32, u64>,
    /// Why it cannot start or receive a machine.
    pub cannot: BTreeMap<u32, String>,
    /// It answers whether it can start one from what it saw before, if it is told that nothing changed.
    pub remembers: bool,
    /// On their way to another host. If this one dies meanwhile, they do not start with it.
    pub leaving: BTreeSet<u32>,
    /// The next starts fail.
    pub broken: bool,
    /// Until when its server keeps the disks of each one locked.
    pub locked: BTreeMap<u32, Ms>,
    /// It says that they are free when they are not.
    pub misleads: bool,
    /// How long each one takes to start, and until when those that are starting.
    pub slow: BTreeMap<u32, Ms>,
    pub ready: BTreeMap<u32, Ms>,
    /// What runs cannot be moved away.
    pub stays: bool,
    /// Machines whose guard does not let go of them in time.
    pub held_fast: BTreeSet<u32>,
    /// Those whose guard does not answer the next time that it is asked to let go of them, and how much later it does it all the same.
    pub lets_go_late: BTreeMap<u32, Ms>,
    /// Those that were asked to: when each one does it, and the deadline that it has until then. The list goes on telling what it told.
    pub letting_go: BTreeMap<u32, (Ms, Ms)>,
    /// Machines whose guest does not shut down when it is asked.
    pub ignore: BTreeSet<u32>,
    /// How many of the next questions about moving each machine are not answered in time.
    pub late: BTreeMap<u32, u32>,
    /// Without deadlines there is nothing to hold on to when the other modules die.
    pub no_deadlines: bool,
    /// Who it is for the server of each drive.
    pub drives: BTreeMap<String, String>,
    /// A manager of before does not say it.
    pub for_machines: Option<Memory>,
}

pub fn machine(id: u32, memory_mib: u64) -> Local {
    let (identity, name) = (format!("uuid-{id}"), format!("m{id}"));
    Local { id, identity, name, cpu: 1, memory_mib, cpu_guaranteed: 0, memory_guaranteed: 0, disks_memory: 0, marked: false, epoch: 0, note: String::new(), drives: BTreeSet::new(), starting: false, seen: String::new(), starved: false, held: false, state: State::Off { why: Off::Idle } }
}

impl Host {
    pub fn call(&mut self, now: Ms, ask: &Ask) -> Result<Got, Failure> {
        self.expire(now);
        let no = |m: &str| Err(Failure::Refused(m.into()));
        let whose = match ask {
            Ask::Extend { id, identity, .. } | Ask::Mark { id, identity, .. } | Ask::Shutdown { id, identity } => Some((id, identity)),
            Ask::Stop { id, identity, .. } | Ask::Free { id, identity, .. } | Ask::Migrate { id, identity, .. } | Ask::Hold { id, identity } => Some((id, identity)),
            _ => None,
        };
        if let Some((id, identity)) = whose
            && let Some(l) = self.machines.get_mut(id).filter(|l| l.identity != *identity)
        {
            return match ask {
                // It is not here, and an order to start it that is still on its way will be late.
                Ask::Stop { epoch, .. } | Ask::Free { epoch, .. } if l.epoch <= *epoch => {
                    l.epoch = *epoch;
                    Ok(Got::Done)
                }
                Ask::Stop { .. } | Ask::Free { .. } => no("it has a higher epoch"),
                _ => no("another machine has that number here"),
            };
        }
        match ask {
            Ask::List { .. } => {
                let machines = self.machines.values().map(|l| Local { starting: self.is_starting(l.id, now), ..l.clone() }).collect();
                Ok(Got::Machines(machines, self.drives.clone(), self.for_machines.clone()))
            }
            Ask::CanStart { id, seen, .. } if self.remembers && !seen.is_empty() && self.reachable.contains_key(id) => Ok(Got::Answer(Answer::yes())),
            Ask::CanStart { id, identity, .. } => {
                let free = self.locked.get(id).filter(|_| self.machines.contains_key(id)).map(|t| self.misleads || now >= *t);
                Ok(Got::Answer(Answer { free, ..self.can_start(*id, identity) }))
            }
            Ask::CanMove { id, .. } if self.late.get(id).is_some_and(|n| *n > 0) => {
                self.late.entry(*id).and_modify(|n| *n -= 1);
                Ok(Got::Answer(Answer { late: true, ..Answer::no("the other node does not answer in time") }))
            }
            Ask::CanMove { id, .. } => Ok(Got::Answer(match self.machines.get(id) {
                Some(_) if self.is_starting(*id, now) => Answer { late: true, ..Answer::no("it is still starting") },
                Some(_) if self.stays => Answer::no("the other node does not see its disk"),
                Some(l) if matches!(l.state, State::Running { .. }) && !l.held => Answer::yes(),
                _ => Answer::no("it is not running here"),
            })),
            Ask::Start { id, identity, epoch, until } => {
                let a = self.can_start(*id, identity);
                if !a.yes {
                    return no(&a.why);
                }
                if self.no_deadlines {
                    return no("this VM manager cannot give deadlines to machines");
                }
                // It is not of this host until it is really going to start.
                let mut l = match self.machines.get(id) {
                    Some(l) => l.clone(),
                    None => Local { epoch: self.closed.get(id).copied().unwrap_or(0), ..self.reachable[id].clone() },
                };
                if !matches!(l.state, State::Off { .. }) {
                    return no("it is already running or being moved");
                }
                if *epoch <= l.epoch {
                    return no("that epoch is closed");
                }
                (l.epoch, l.marked, l.starved) = (*epoch, true, false);
                self.leaving.remove(id);
                // The last thing looked at before launching it: the order may have waited in a queue. Its epoch
                // is used up.
                if now >= *until {
                    l.state = State::Off { why: Off::Idle };
                    self.machines.insert(*id, l);
                    return no("its deadline has already passed");
                }
                if self.broken {
                    l.note = "QEMU did not start".into();
                    l.state = State::Off { why: Off::Crashed };
                    self.machines.insert(*id, l);
                    return no("QEMU did not start");
                }
                if self.locked.get(id).is_some_and(|t| now < *t) {
                    l.note = "its disk is locked".into();
                    l.state = State::Off { why: Off::Crashed };
                    self.machines.insert(*id, l);
                    return Ok(Got::Locked("its disk is locked".into()));
                }
                self.letting_go.remove(id);
                l.note.clear();
                l.state = State::Running { until: Some(*until) };
                self.ready.insert(*id, now + self.slow.get(id).copied().unwrap_or(0));
                self.machines.insert(*id, l);
                Ok(Got::Done)
            }
            Ask::Extend { id, epoch, until, .. } => {
                if self.no_deadlines {
                    return no("this VM manager cannot give deadlines to machines");
                }
                let Some(l) = self.machines.get_mut(id) else { return no("it is not here") };
                if *epoch < l.epoch || *epoch == l.epoch && !l.marked {
                    return no("that epoch is closed");
                }
                if matches!(l.state, State::Moving | State::Moved { .. }) || l.held {
                    return no("it is being moved or was paused");
                }
                // What a guard is asked it attends in order: first it lets go, and then it is given another one.
                match self.letting_go.get(id) {
                    Some((at, _)) if now < *at => return no("the guard of the machine does not answer"),
                    Some(_) => {
                        self.letting_go.remove(id);
                        l.state = State::Running { until: None };
                    }
                    None => {}
                }
                // The others are told where its disks are.
                if let Some(why) = self.cannot.get(id).filter(|_| matches!(l.state, State::Off { .. })) {
                    return no(why);
                }
                (l.epoch, l.marked) = (*epoch, true);
                self.leaving.remove(id);
                if let State::Running { until: u } = &mut l.state {
                    *u = Some(u.map_or(*until, |u| u.max(*until)));
                }
                self.expire(now);
                Ok(Got::Done)
            }
            Ask::Mark { id, epoch, .. } => {
                let Some(l) = self.machines.get_mut(id) else { return no("it is not here") };
                if *epoch < l.epoch || *epoch == l.epoch && !l.marked {
                    return no("that epoch is closed");
                }
                if !matches!(l.state, State::Off { .. }) {
                    return no("it is running or being moved");
                }
                if let Some(why) = self.cannot.get(id) {
                    return no(why);
                }
                (l.epoch, l.marked) = (*epoch, true);
                self.leaving.remove(id);
                Ok(Got::Done)
            }
            Ask::Shutdown { id, .. } => {
                // It has no guest to ask.
                if self.is_starting(*id, now) {
                    self.machines.get_mut(id).unwrap().state = State::Off { why: Off::Ended };
                }
                Ok(Got::Done)
            }
            Ask::Stop { id, epoch, .. } => {
                let Some(l) = self.machines.get_mut(id) else { return self.close(*id, *epoch) };
                if l.epoch > *epoch {
                    return no("it has a higher epoch");
                }
                if matches!(l.state, State::Moving) {
                    return no("it is being moved");
                }
                l.epoch = *epoch;
                if matches!(l.state, State::Running { .. }) {
                    (l.state, l.held) = (State::Off { why: Off::Ended }, false);
                }
                Ok(Got::Done)
            }
            Ask::Hold { id, .. } => match self.machines.get_mut(id) {
                Some(l) if l.state == (State::Running { until: None }) => {
                    l.held = true;
                    Ok(Got::Done)
                }
                _ => no("it does not run here without a deadline"),
            },
            Ask::Free { id, epoch, .. } => {
                if self.is_starting(*id, now) {
                    return no("it is still starting");
                }
                if self.held_fast.contains(id) {
                    return no("what watches over it did not answer in time");
                }
                let Some(l) = self.machines.get_mut(id) else { return self.close(*id, *epoch) };
                if l.epoch > *epoch {
                    return no("it has a higher epoch");
                }
                if matches!(l.state, State::Moved { .. }) {
                    // Only on purpose: an order from before the move must not erase its trace.
                    if *epoch > l.epoch {
                        self.machines.remove(id);
                        self.closed.insert(*id, *epoch);
                    }
                    return Ok(Got::Done);
                }
                match self.letting_go.get(id) {
                    Some((at, _)) if now < *at => return no("what watches over it did not answer in time"),
                    Some(_) => drop(self.letting_go.remove(id)),
                    None => {}
                }
                if let State::Running { until: Some(until) } = l.state
                    && let Some(wait) = self.lets_go_late.remove(id)
                {
                    self.letting_go.insert(*id, (now + wait, until));
                    return no("what watches over it did not answer in time");
                }
                (l.epoch, l.marked) = (*epoch, false);
                if let State::Running { until } = &mut l.state {
                    *until = None;
                }
                Ok(Got::Done)
            }
            Ask::Migrate { id, .. } => {
                let Some(l) = self.machines.get_mut(id) else { return no("it is not here") };
                if self.stays || l.held {
                    return no("the other node does not answer, or it was paused");
                }
                if l.marked {
                    return no("it has a deadline: remove it first");
                }
                match l.state {
                    State::Running { until: None } => {
                        l.note.clear();
                        l.state = State::Moving;
                        self.leaving.insert(*id);
                        Ok(Got::Done)
                    }
                    State::Running { .. } => no("it has a deadline: remove it first"),
                    _ => no("it is not running"),
                }
            }
        }
    }

    /// Of what is not here, only the epoch is noted: the order to start it may be on its way.
    fn close(&mut self, id: u32, epoch: u64) -> Result<Got, Failure> {
        let last = self.closed.entry(id).or_default();
        if *last > epoch {
            return Err(Failure::Refused("it has a higher epoch".into()));
        }
        *last = epoch;
        Ok(Got::Done)
    }

    fn can_start(&self, id: u32, identity: &str) -> Answer {
        if let Some(why) = self.cannot.get(&id) {
            return Answer::no(why.clone());
        }
        match self.machines.get(&id).or_else(|| self.reachable.get(&id)) {
            None => Answer::no("its disks are not reachable from here"),
            Some(l) if l.identity != identity => Answer::no("another machine has that number here"),
            Some(l) if l.held => Answer::no("a copy of it is paused here"),
            Some(_) => Answer::yes(),
        }
    }

    /// Ends what has reached its deadline. In a real host nobody has to call it.
    pub fn expire(&mut self, now: Ms) {
        for l in self.machines.values_mut() {
            if let Some((at, until)) = self.letting_go.get(&l.id) {
                if matches!(l.state, State::Running { .. }) {
                    // Once it is let go nothing ends it, whatever the list says.
                    if until <= at && now >= *until {
                        l.state = State::Off { why: Off::Ended };
                    } else {
                        continue;
                    }
                }
                self.letting_go.remove(&l.id);
            }
            if matches!(l.state, State::Running { until: Some(u) } if now >= u) {
                l.state = State::Off { why: Off::Ended };
            }
        }
    }

    /// Its server starts again, and asks each guard: one that let go has no deadline any more, and of one that does not answer it is not known.
    pub fn adopt(&mut self, now: Ms) {
        self.expire(now);
        for (id, (at, _)) in self.letting_go.clone() {
            let Some(l) = self.machines.get_mut(&id) else { continue };
            l.state = State::Running { until: None };
            if now >= at {
                l.marked = false;
                self.letting_go.remove(&id);
            }
        }
    }

    pub fn is_starting(&self, id: u32, now: Ms) -> bool {
        self.machines.get(&id).is_some_and(|l| matches!(l.state, State::Running { until: Some(_) })) && self.ready.get(&id).is_some_and(|t| now < *t)
    }

    pub fn runs(&self, id: u32) -> bool {
        self.machines.get(&id).is_some_and(|l| matches!(l.state, State::Running { .. } | State::Moving) && !l.held)
    }
}

/// Several hosts in one process, with real time.
#[derive(Default)]
pub struct Cloud {
    hosts: Mutex<BTreeMap<u64, Host>>,
}

impl Cloud {
    pub fn hosts(&self) -> MutexGuard<'_, BTreeMap<u64, Host>> {
        let mut h = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
        let now = crate::clock::now();
        h.values_mut().for_each(|h| h.expire(now));
        h
    }

    fn call(&self, node: u64, ask: &Ask) -> Result<Got, Failure> {
        let mut hosts = self.hosts();
        let host = hosts.get_mut(&node).ok_or(Failure::Unknown("no such host".into()))?;
        let r = host.call(crate::clock::now(), ask)?;
        match ask {
            // Its guests obey at once.
            Ask::Shutdown { id, .. } if host.ignore.contains(id) => {}
            Ask::Shutdown { id, .. } => {
                if let Some(l) = host.machines.get_mut(id).filter(|l| matches!(l.state, State::Running { .. })) {
                    l.state = State::Off { why: Off::Asked };
                }
            }
            Ask::Migrate { id, to, .. } => hand_over(&mut hosts, *id, node, to.id),
            _ => {}
        }
        Ok(r)
    }
}

/// The instant in which a machine changes hands.
pub fn hand_over(hosts: &mut BTreeMap<u64, Host>, id: u32, from: u64, to: u64) {
    if !hosts.contains_key(&to) {
        return;
    }
    let Some(l) = hosts.get_mut(&from).and_then(|h| h.machines.get_mut(&id)).filter(|l| l.state == State::Moving) else { return };
    let arriving = Local { state: State::Running { until: None }, marked: false, epoch: 0, note: String::new(), ..l.clone() };
    l.state = State::Moved { to };
    hosts.get_mut(&from).unwrap().leaving.remove(&id);
    let there = hosts.get_mut(&to).unwrap();
    let epoch = there.machines.get(&id).map(|l| l.epoch).or(there.closed.get(&id).copied()).unwrap_or(0);
    // Whatever start of it was cut short there is over.
    there.ready.remove(&id);
    there.machines.insert(id, Local { epoch, ..arriving });
}

/// One of the hosts, as its own node sees it.
pub struct Simulated {
    pub cloud: Arc<Cloud>,
    pub node: u64,
}

impl Driver for Simulated {
    fn call<'a>(&'a self, ask: &'a Ask) -> BoxFut<'a, Result<Got, Failure>> {
        Box::pin(async { self.cloud.call(self.node, ask) })
    }
}

/// The same over HTTP: what a real VM manager has to serve.
pub fn router(host: Arc<Simulated>, token: String) -> Router {
    let list = async |With((h, token)): With<(Arc<Simulated>, String)>, headers: HeaderMap| -> Response {
        if !allowed(&headers, &token) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        reply(h.cloud.call(h.node, &Ask::List { given: None }))
    };
    let order = async |With((h, token)): With<(Arc<Simulated>, String)>, Path((id, what)): Path<(u32, String)>, headers: HeaderMap, Json(b): Json<Value>| -> Response {
        if !allowed(&headers, &token) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let n = |k: &str| b[k].as_u64().unwrap_or_default();
        let identity = b["identity"].as_str().unwrap_or_default().to_string();
        let to = NodeRef { id: b["to"]["id"].as_u64().unwrap_or_default(), name: b["to"]["name"].as_str().unwrap_or_default().into() };
        let ask = match what.as_str() {
            "can-start" => Ask::CanStart { id, identity, seen: b["seen"].as_str().unwrap_or_default().into() },
            "can-move" => Ask::CanMove { id, to },
            "start" => Ask::Start { id, identity, epoch: n("epoch"), until: n("until") },
            "extend" => Ask::Extend { id, identity, epoch: n("epoch"), until: n("until") },
            "mark" => Ask::Mark { id, identity, epoch: n("epoch") },
            "shutdown" => Ask::Shutdown { id, identity },
            "stop" => Ask::Stop { id, identity, epoch: n("epoch") },
            "free" => Ask::Free { id, identity, epoch: n("epoch"), to: None },
            "hold" => Ask::Hold { id, identity },
            "migrate" => Ask::Migrate { id, identity, to },
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        reply(h.cloud.call(h.node, &ask))
    };
    Router::new().route("/ha/machines", get(list)).route("/ha/machines/{id}/{what}", post(order)).with_state((host, token))
}

fn allowed(headers: &HeaderMap, token: &str) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {token}"))
}

fn reply(r: Result<Got, Failure>) -> Response {
    match r {
        Ok(Got::Machines(machines, drives, for_machines)) => Json(Machines { now: crate::clock::now(), machines, highest: 0, drives, for_machines }).into_response(),
        Ok(Got::Answer(a)) => Json(a).into_response(),
        Ok(Got::Done) => Json(json!({})).into_response(),
        Ok(Got::Locked(m)) => (StatusCode::LOCKED, Json(json!({ "message": m }))).into_response(),
        Err(Failure::Refused(m)) => (StatusCode::CONFLICT, Json(json!({ "message": m }))).into_response(),
        Err(Failure::Unknown(m)) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "message": m }))).into_response(),
    }
}
