//! Reads `oxhive-vm` through its public API, with a token that only opens what is used here.

use crate::model::{Check, Machine, Report, Used, pair};
use crate::rest::{Past, slots};
use oxhive_ha::driver::http;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

const MIB: f64 = 1048576.0;

/// One that left: the task, the number of the machine, where it went, the pause if it ran, when, and the seconds that it took.
pub type Left = (u64, u32, String, Option<u64>, u64, Option<u64>);

pub struct Source {
    pub vm: SocketAddr,
    pub token: String,
}

#[derive(Deserialize)]
struct Host {
    cores: u32,
    memory_total: u64,
    #[serde(default)]
    nfs: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Vm {
    id: u32,
    #[serde(default)]
    identity: Option<String>,
    settings: Settings,
    status: String,
    #[serde(default)]
    template: bool,
    #[serde(default)]
    migration: Option<Value>,
}

impl Vm {
    fn runs(&self) -> bool {
        self.status != "stopped"
    }
}

#[derive(Deserialize)]
struct Settings {
    name: String,
    cores: u32,
    memory_mib: u64,
    #[serde(default)]
    devices: Vec<Value>,
    #[serde(default)]
    folders: Option<Value>,
}

#[derive(Deserialize)]
struct Usage {
    step: u64,
    #[serde(default)]
    from: u64,
    series: BTreeMap<String, Option<Line>>,
}

#[derive(Deserialize)]
struct Line {
    average: Vec<Option<f32>>,
}

#[derive(Deserialize)]
struct Paired {
    nodes: Vec<Peer>,
}

#[derive(Deserialize)]
struct Peer {
    name: String,
    fingerprint: String,
    address: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    live: bool,
    #[serde(default)]
    used: u64,
    /// Locations where its disks would stay, because both nodes use them.
    #[serde(default)]
    stay: Option<Vec<String>>,
    /// People who would lose the machine there. Null is nobody, and one that does not say it is of another version.
    #[serde(default = "not_said")]
    people: Option<String>,
    reasons: Vec<String>,
}

fn not_said() -> Option<String> {
    Some("it is not known who would lose it, because its node has another version of Oxhive".into())
}

#[derive(Deserialize)]
struct Location {
    name: Option<String>,
    kind: Option<String>,
    #[serde(default)]
    problem: Option<String>,
}

#[derive(Deserialize)]
struct Task {
    id: u64,
    vm: Option<u32>,
    #[serde(default)]
    started: u64,
    #[serde(default)]
    ended: Option<u64>,
    state: String,
    message: Option<String>,
}

/// What takes time answers with the number of its task.
#[derive(Deserialize)]
struct Accepted {
    task: u64,
}

impl Task {
    fn stopped(&self) -> Option<u64> {
        self.message.as_ref()?.split_once("The machine was stopped for ")?.1.split_once(" ms")?.0.parse().ok()
    }
}

impl Usage {
    /// `cpu` is a percent of `cores`.
    fn used(&self, cores: f64) -> Option<Used> {
        let of = |name: &str| pair(self.step, &self.series.get(name)?.as_ref()?.average);
        Some(Used { cpu: of("cpu")?.map(|c| round(c * cores / 100.0)), memory: of("memory")?.map(|m| (m / MIB).round()) })
    }
}

/// Some of the names, and how many more.
fn names(of: &[&str]) -> String {
    let more = of.len().saturating_sub(3);
    format!("{}{}", of[..of.len() - more].join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

impl Source {
    async fn ask<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<Value>, limit: Duration) -> Result<T, String> {
        let (status, body) = http(self.vm, method, &format!("/api{path}"), &self.token, body, limit).await.map_err(|e| format!("oxhive-vm does not answer: {e}"))?;
        if !(200..300).contains(&status) {
            let said = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["message"].as_str().or(v["error"].as_str()).map(str::to_owned));
            return Err(said.unwrap_or_else(|| format!("oxhive-vm answered {path} with code {status}")));
        }
        serde_json::from_slice(&body).map_err(|_| format!("the answer of oxhive-vm to {path} is not understood"))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        self.ask("GET", path, None, Duration::from_secs(20)).await
    }

    /// The machines of this node, whether they run and whether they are being moved.
    pub async fn here(&self) -> Result<BTreeMap<String, (bool, bool)>, String> {
        let vms: Vec<Vm> = self.get("/vms").await?;
        Ok(vms.into_iter().filter(|v| !v.template).filter_map(|v| Some((v.identity.clone()?, (v.runs(), v.migration.is_some())))).collect())
    }

    /// How this node has been in the last hour. Without checks, rests or time: whoever asks knows them.
    pub async fn measure(&self) -> Result<Report, String> {
        let (host, vms): (Host, Vec<Vm>) = (self.get("/node").await?, self.get("/vms").await?);
        if host.cores == 0 || host.memory_total == 0 {
            return Err("the node has just started and has not measured itself yet".into());
        }
        let cores = f64::from(host.cores);
        let node: Usage = self.get("/node/metrics?range=hour").await?;
        let mut r = Report { cores, memory_mib: (host.memory_total as f64 / MIB).round(), used: node.used(cores), nfs: host.nfs.map(|n| n.to_string()), ..Default::default() };
        for v in vms.into_iter().filter(|v| !v.template) {
            let (running, moving) = (v.runs(), v.migration.is_some());
            let Some(identity) = v.identity else { continue };
            // One at a time: the machines come first.
            let used = if running { self.get::<Usage>(&format!("/vms/{}/metrics?range=hour", v.id)).await.ok().and_then(|u| u.used(v.settings.cores.into())) } else { None };
            r.machines.insert(identity, Machine { id: v.id, name: v.settings.name, cpu: v.settings.cores.into(), memory_mib: v.settings.memory_mib, running, moving, used, ..Default::default() });
        }
        Ok(r)
    }

    /// How this node has been in the last weeks, and what in it does not leave with the machines that run.
    pub async fn past(&self, now: u64) -> Result<Past, String> {
        let host: Host = self.get("/node").await?;
        let mut u: Usage = self.get("/node/metrics?range=month").await?;
        let cpu = u.series.remove("cpu").flatten().map(|l| l.average).unwrap_or_default();
        let cores = cpu.iter().map(|v| v.map(|c| round(f64::from(c) * f64::from(host.cores) / 100.0) as f32)).collect::<Vec<_>>();
        let (first, cores) = slots(u.from, u.step, &cores, now);
        // Without the prices, or the module that has them, there are only hours.
        let advice: Value = self.get("/advice/costs").await.unwrap_or_default();
        let prices = &advice["data"]["settings"]["prices"];
        let price = prices["energy_kwh"].as_f64().map(|k| (k, prices["currency"].as_str().unwrap_or_default().to_string()));
        Ok(Past { first, cores, lives: self.lives().await, watts: prices["idle_watts"].as_f64(), price })
    }

    async fn lives(&self) -> Option<Vec<String>> {
        let (vms, boxes): (Vec<Vm>, Value) = (self.get("/vms").await.ok()?, self.get("/containers").await.ok()?);
        let mut out = vec![];
        match boxes["state"].as_str() {
            Some("absent") => {}
            Some("ok") => match boxes["data"].as_array()?.len() {
                0 => {}
                1 => out.push("it has a container, which cannot be moved".to_string()),
                n => out.push(format!("it has {n} containers, which cannot be moved")),
            },
            _ => return None,
        }
        let mut say = |which: &dyn Fn(&Vm) -> bool, what: &str| {
            let of: Vec<&str> = vms.iter().filter(|v| which(v)).map(|v| v.settings.name.as_str()).collect();
            if !of.is_empty() {
                out.push(format!("{what}: {}", names(&of)));
            }
        };
        say(&|v| v.template, "templates that are only there");
        say(&|v| !v.template && !v.runs(), "machines that are off, which nobody could start");
        say(&|v| v.runs() && !v.settings.devices.is_empty(), "machines with a device of the node");
        say(&|v| v.runs() && v.settings.folders.as_ref().is_some_and(|f| f.as_array().is_none_or(|l| !l.is_empty())), "machines that see folders of the node");
        Some(out)
    }

    /// The fingerprint of a node, or why this one could not send it anything.
    async fn peer(&self, to: &str) -> Result<Result<String, String>, String> {
        let paired: Paired = self.get("/nodes").await?;
        Ok(match paired.nodes.into_iter().find(|p| p.name == to) {
            None => Err(format!("its node is not paired with {to}, with that same name")),
            Some(p) if p.address.is_none() => Err(format!("its node does not know the address of {to}")),
            Some(p) => Ok(p.fingerprint),
        })
    }

    async fn may(&self, id: u32, peer: &str) -> Result<Answer, String> {
        self.ask("POST", &format!("/vms/{id}/migrate/check"), Some(json!({ "node": peer })), Duration::from_secs(90)).await
    }

    /// Moves one that runs, and waits until it ends: the milliseconds that it was stopped, if they are known.
    pub async fn carry(&self, id: u32, identity: &str, to: &str) -> Result<Option<u64>, String> {
        if !self.get::<Vec<Vm>>("/vms").await?.iter().any(|v| v.id == id && v.identity.as_deref() == Some(identity) && v.runs() && v.migration.is_none()) {
            return Err("it is no longer there, is off or is already being moved".into());
        }
        let peer = self.peer(to).await??;
        let a = self.may(id, &peer).await?;
        if !a.reasons.is_empty() || !a.live {
            return Err(if a.reasons.is_empty() { "it could only be moved switched off".into() } else { a.reasons.join(". ") });
        }
        // What was asked is what is done, or it does not move.
        let disks = if a.stay.is_some_and(|s| !s.is_empty()) { "stay" } else { "copy" };
        let task = self.send(id, &peer, disks).await?;
        let mut silent = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            match self.get::<Task>(&format!("/tasks/{task}")).await {
                Ok(t) if t.state == "running" => silent = 0,
                Ok(t) if t.state == "ok" => return Ok(t.stopped()),
                Ok(t) => return Err(t.message.unwrap_or_else(|| "it is not said why".into())),
                // The VM manager may be starting again.
                Err(e) if silent >= 60 => return Err(format!("it is not known how it went: {e}")),
                Err(_) => silent += 1,
            }
        }
    }

    /// Orders the move, and says the number of its task.
    pub async fn send(&self, id: u32, peer: &str, disks: &str) -> Result<u64, String> {
        let t: Accepted = self.ask("POST", &format!("/vms/{id}/migrate"), Some(json!({ "node": peer, "disks": disks })), Duration::from_secs(30)).await?;
        Ok(t.task)
    }

    /// The state of a task, and what it says.
    pub async fn task(&self, id: u64) -> Result<(String, Option<String>), String> {
        self.get::<Task>(&format!("/tasks/{id}")).await.map(|t| (t.state, t.message))
    }

    /// The locations: name, kind and what is wrong with each.
    pub async fn drives(&self) -> Result<Vec<[Option<String>; 3]>, String> {
        Ok(self.get::<Vec<Location>>("/storage").await?.into_iter().map(|l| [l.name, l.kind, l.problem]).collect())
    }

    /// Asks high availability to move one that it protects. How it goes is in its record.
    pub async fn hand_over(&self, id: u32, to: u64) -> Result<(), String> {
        let (status, body) = http(self.vm, "POST", &format!("/api/ha/machines/{id}/move"), &self.token, Some(json!({ "to": to, "restart": false })), Duration::from_secs(40)).await.map_err(|e| format!("oxhive-vm does not answer: {e}"))?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        Err(serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["error"].as_str().map(str::to_owned)).unwrap_or_else(|| format!("it was refused with code {status}")))
    }

    /// The last machines that left. None if it does not say.
    pub async fn left(&self) -> Option<Vec<Left>> {
        let all: Vec<Task> = self.get("/tasks").await.ok()?;
        Some(all.iter().filter_map(|t| {
            let to = t.message.as_ref()?.strip_prefix("Now on ")?;
            Some((t.id, t.vm?, to.split_once(". The machine was").map_or(to, |(n, _)| n).to_owned(), t.stopped(), t.started, t.ended.map(|e| e.saturating_sub(t.started))))
        }).collect())
    }

    /// How long the last move of a machine that began since then stopped it.
    pub async fn stopped(&self, id: u32, since: u64) -> Option<u64> {
        let all: Vec<Task> = self.get("/tasks").await.ok()?;
        all.iter().filter(|t| t.vm == Some(id) && t.started >= since).max_by_key(|t| (t.stopped().is_some(), t.id))?.stopped()
    }

    /// Asks both nodes whether it can be moved. Nothing is changed.
    pub async fn check(&self, id: u32, to: &str) -> Result<Check, String> {
        let no = |why: String| Ok(Check { no: why, ..Default::default() });
        let peer = match self.peer(to).await? {
            Ok(p) => p,
            Err(why) => return no(why),
        };
        let a = self.may(id, &peer).await?;
        if !a.reasons.is_empty() {
            return no(a.reasons.join(". "));
        }
        if !a.live {
            return no("it could only be moved switched off".into());
        }
        let nfs = match a.stay.filter(|s| !s.is_empty()) {
            None => false,
            Some(stay) => match self.get::<Vec<Location>>("/storage").await {
                // If it cannot be known, it is as if they were in one.
                Err(_) => true,
                Ok(all) => {
                    let seen: Vec<_> = stay.iter().map(|s| all.iter().find(|l| l.name.as_ref() == Some(s))).collect();
                    // Part of a drive may still answer from memory, and what a halted machine uses says nothing.
                    if let Some((l, why)) = seen.iter().flatten().find_map(|l| Some((l.name.as_deref()?, l.problem.as_deref()?))) {
                        return no(format!("its drive {l} has a problem. {why}"));
                    }
                    seen.iter().any(|l| l.is_none_or(|l| l.kind.as_deref().is_none_or(|k| k.starts_with("nfs"))))
                }
            },
        };
        Ok(Check { no: String::new(), disks_mib: a.used.div_ceil(1 << 20), nfs, people: a.people.filter(|p| !p.is_empty()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_being_told_who_would_lose_it_is_not_nobody() {
        let people = |v| serde_json::from_value::<Answer>(v).unwrap().people;
        assert_eq!(people(json!({ "live": true, "reasons": [], "people": null })), None);
        assert_eq!(people(json!({ "live": true, "reasons": [], "people": "2 people would lose it" })).as_deref(), Some("2 people would lose it"));
        assert!(people(json!({ "live": true, "reasons": [] })).unwrap().contains("it is not known"));
    }
}
