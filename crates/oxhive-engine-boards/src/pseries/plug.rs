// Spec: docs/engine-specs/pseries-machine.md, docs/engine-specs/pseries-calls.md
//! What comes and goes in a `pseries` machine while it runs: its cores. The cards and the bridges are of its buses.
//!
//! The guest lets go of what it is asked for by its connector; a machine that begins again finishes that by itself.
use super::cpus::Model;
use super::rtas::{Piece, Rtas};
use super::tree::Plan;
use super::{enters, lock};
use crate::board::{CorePlace, Cores, Processor, Thing, Value};
use crate::small::Build;
use oxhive_engine_base::{Options, Refused, Slot};
use oxhive_engine_chips::spapr_drc::{Act, Sort};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(super) struct Plugs {
    pub calls: Arc<Mutex<Rtas>>,
    pub plan: Arc<Plan>,
    pub ics: Arc<Slot>,
    /// As it was asked for, with its properties.
    pub model: String,
    /// Those that there are, by the place that they have among all: where each one is seen.
    pub all: BTreeMap<u32, String>,
}

/// What is seen of a core and of its threads: its first processor, and the node where it is. `servers` are the numbers of these for the interrupts.
pub(super) fn things(model: &Model, path: &str, (first, node): (u32, u32), servers: &[u32], late: bool) -> Vec<Thing> {
    let number = |kind, n: u32| Value::Number(kind, n.into());
    let mut values = Build::device([
        ("core-id", number("int", first)),
        ("nr-threads", number("int", servers.len() as u32)),
        ("node-id", number("int32", node)),
        ("pre-3.0-migration", Value::Yes(false)),
    ]);
    for (name, value) in &mut values {
        match name.as_str() {
            "hotplugged" => *value = Value::Yes(late),
            "hotpluggable" => *value = Value::Yes(true),
            _ => {}
        }
    }
    let mut all = vec![Thing { path: path.into(), kind: model.core(), values, slot: None }];
    all.extend(servers.iter().enumerate().map(|(t, server)| Thing {
        path: format!("{path}/thread[{t}]"),
        kind: model.thread(),
        values: Build::device([("start-powered-off", Value::Yes(true)), ("vcpu-id", number("int32", *server))]),
        slot: None,
    }));
    all
}
pub(super) fn processors(model: &str, path: &str, servers: &[u32]) -> Vec<Processor> {
    let one = |(t, server): (usize, &u32)| Processor { path: format!("{path}/thread[{t}]"), model: model.into(), options: vec![("vcpu-id", (*server).into())], lines: Vec::new() };
    servers.iter().enumerate().map(one).collect()
}

impl Plugs {
    /// The numbers of the threads of the core that has this place among all.
    fn servers(&self, n: u32) -> &[u32] {
        let threads = self.plan.threads as usize;
        self.plan.servers.chunks(threads.max(1)).nth(n as usize).unwrap_or_default()
    }
    /// Its connector.
    fn connector(&self, n: u32) -> u32 {
        Sort::Core.number(self.servers(n).first().copied().unwrap_or(0))
    }
}

impl Cores for Plugs {
    fn places(&self) -> Vec<CorePlace> {
        let threads = self.plan.threads;
        let count = self.plan.servers.len() as u32 / threads.max(1);
        let one = |n: u32| CorePlace { kind: self.plan.model.core(), processors: threads, props: vec![("core-id", (n * threads).into()), ("node-id", self.plan.nodes.of(n * threads).into())], path: self.all.get(&n).cloned() };
        (0..count).rev().map(one).collect()
    }

    fn plug(&mut self, kind: &str, path: &str, options: &Options) -> Result<(Vec<Thing>, Vec<Processor>), Refused> {
        let (threads, own) = (self.plan.threads, self.plan.model.core());
        if kind != own {
            return Err(Refused::new(format!("{kind}: the cores of this machine are {own}")));
        }
        if let Some((name, _)) = options.0.iter().find(|(n, _)| !["core-id", "nr-threads", "node-id"].contains(&n.as_str())) {
            return Err(Refused::new(format!("Property '{own}.{name}' not found")));
        }
        let id: u32 = options.fitting("core-id")?.ok_or_else(|| Refused::new(format!("{own}: core-id is needed")))?;
        if !id.is_multiple_of(threads) || id >= self.plan.servers.len() as u32 {
            return Err(Refused::new(format!("core-id={id}: it is a multiple of {threads}, and less than {}", self.plan.servers.len())));
        }
        if let Some(n) = options.fitting::<u32>("nr-threads")?.filter(|n| *n != threads) {
            return Err(Refused::new(format!("nr-threads={n}: the cores of this machine have {threads}")));
        }
        if let Some(n) = options.fitting::<i64>("node-id")?.filter(|n| *n != -1 && *n != self.plan.nodes.of(id).into()) {
            return Err(Refused::new(format!("node-id={n}: that core is of the node {}", self.plan.nodes.of(id))));
        }
        let n = id / threads;
        if self.all.contains_key(&n) {
            return Err(Refused::new(format!("core {id} is there already")));
        }
        let servers = self.servers(n).to_vec();
        let number = self.connector(n);
        {
            let mut calls = lock(&self.calls);
            calls.act(number, Act::Plug).map_err(|_| Refused::new(format!("there is no free connector {number:#x}")))?;
            let first = servers.first().copied().unwrap_or(0);
            calls.pieces.insert(number, Piece::new(&self.plan.core(n as usize, first)));
            calls.plugged(number);
        }
        self.all.insert(n, path.into());
        let mut processors = processors(&self.model, path, &servers);
        for (line, p) in (id as u16..).zip(&mut processors) {
            p.lines.push((self.ics.clone(), line, enters::INTERRUPT));
        }
        Ok((things(self.plan.model, path, (id, self.plan.nodes.of(id)), &servers, true), processors))
    }

    fn unplug(&mut self, path: &str) -> Result<bool, Refused> {
        let n = self.all.iter().find(|(_, p)| *p == path).map(|(n, _)| *n).ok_or_else(|| Refused::new(format!("there is no core at {path}")))?;
        if n == 0 {
            return Err(Refused::new("the first core cannot be taken out"));
        }
        let number = self.connector(n);
        lock(&self.calls).ask(number)
    }

    fn gone(&mut self) -> Vec<String> {
        let numbers: Vec<(u32, u32)> = self.all.keys().map(|n| (*n, self.connector(*n))).collect();
        let mut calls = lock(&self.calls);
        let gone: Vec<u32> = numbers.into_iter().filter(|(_, number)| !calls.is_there(*number)).map(|(n, _)| n).collect();
        gone.iter().filter_map(|n| self.all.remove(n)).collect()
    }
}
