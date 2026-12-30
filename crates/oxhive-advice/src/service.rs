//! Goes round: what can be asked at once every ten minutes, and the history of each machine once a
//! day, one at a time and resting in between, because the machines come first.

use crate::cost::{Costs, costs};
use crate::history::{Digest, digest};
use crate::judge::{Advice, Facts, Location, Machine, Snapshot, Verdict, Volume, judge};
use crate::source::{self, Look, Source};
use crate::store::{Dismissal, Files, Settings, State};
use crate::whatif::{self, World};
use crate::{DAY, now, report};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ROUND: Duration = Duration::from_secs(600);
/// If the node did not answer, or has just started.
const AGAIN: Duration = Duration::from_secs(30);
/// The same, when nothing was read yet: both start together, and somebody may be looking.
const FIRST: Duration = Duration::from_secs(3);
/// Whoever opens the page or asks is not answered with anything older.
const RECENT: Duration = Duration::from_secs(60);
/// They do not wait longer: they are answered with what there is, and told.
const PATIENCE: Duration = Duration::from_secs(10);
/// Of the time it works on a history, how long it rests after it.
const REST: u32 = 3;
/// The ones that matter are first, and nobody reads more.
const SHOWN: usize = 200;

#[derive(Clone, Debug, Default)]
struct Read {
    at: u64,
    digest: Option<Digest>,
    snapshots: Option<Vec<Snapshot>>,
}

#[derive(Default)]
struct Inner {
    settings: Settings,
    state: State,
    /// About its own files.
    notes: Vec<String>,
    /// About what it reads.
    problem: Option<String>,
    look: Option<(u64, Look)>,
    /// When it last asked for everything.
    whole: Option<Instant>,
    /// When the last look that went well began.
    begun: Option<Instant>,
    /// Why what there is may no longer be true: the last look failed, or a part of it.
    old: Option<String>,
    /// `None` is the node.
    read: BTreeMap<Option<u32>, Read>,
    reading: Option<(usize, usize)>,
    facts: Facts,
    verdict: Verdict,
    costs: Option<Costs>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Reply {
    #[serde(flatten)]
    pub answer: whatif::Answer,
    /// When it looked at what it answers with.
    pub at: u64,
    /// Why that may no longer be true.
    pub old: Option<String>,
}

pub struct Service {
    inner: Mutex<Inner>,
    files: Files,
    source: Source,
    /// One look at a time, so that an older one never takes the place of a newer one.
    looking: tokio::sync::Mutex<()>,
    /// Where the alerts module leaves how to reach it.
    watch: PathBuf,
    wake: tokio::sync::Notify,
    beat: Mutex<Instant>,
}

const fn week(now: u64) -> u32 {
    // The first Monday was the 5 of January of 1970.
    ((now / DAY + 3) / 7) as u32
}

fn gather(look: &Look, read: &BTreeMap<Option<u32>, Read>) -> Facts {
    let backup = |id: u32| look.backups.as_ref()?.items.iter().filter(|b| b.vm == Some(id) && b.of.as_deref().is_none_or(|o| o == "own") && b.verified.as_ref().is_some_and(|v| v.damaged == 0)).map(|b| b.created).max();
    let machines = look.vms.iter().map(|v| {
        let r = read.get(&Some(v.id));
        Machine {
            id: v.id, name: v.settings.name.clone(), cores: v.settings.cores, memory_mib: v.settings.memory_mib, status: v.status.clone(), template: v.template,
            resizing: v.next.as_ref().map(|n| (n.cores, n.memory_mib)).filter(|n| *n != (v.settings.cores, v.settings.memory_mib)),
            autostart: v.settings.autostart.as_ref().is_some_and(|a| !a.is_null() && *a != Value::Bool(false)), cards: v.settings.networks.len(), disk_gib: v.disks.iter().map(|d| d.size_gib).sum(), maps: source::maps(&v.disks),
            digest: r.and_then(|r| r.digest.clone()), snapshots: r.and_then(|r| r.snapshots.clone()), last_backup: backup(v.id),
        }
    }).collect();
    let locations = look.storage.iter().flatten().map(|l| Location {
        name: l.name.clone(), total: l.total, free: l.free,
        unused: l.unused.iter().filter(|u| u.ours).map(|u| Volume { name: u.name.clone(), stored: u.stored, created: u.created }).collect(),
    }).collect();
    let used = |iso: &str| look.vms.iter().any(|v| v.settings.iso.as_deref() == Some(iso));
    Facts {
        node: look.node.hostname.clone().unwrap_or_else(|| "This node".into()), cores: look.node.cores, memory: look.node.memory_total,
        digest: read.get(&None).and_then(|r| r.digest.clone()), machines, locations,
        isos: look.isos.iter().flatten().filter(|i| !used(&i.name)).map(|i| (i.name.clone(), i.size)).collect(),
    }
}

/// This node and the ones it manages.
fn world(f: &Facts, look: &Look) -> World {
    let free = |s: Option<&Vec<source::Location>>| s?.iter().find(|l| l.name.is_none())?.free;
    let mut w = World::default();
    w.nodes.push(whatif::Node { name: f.node.clone(), cores: f.cores.into(), memory_mib: f.memory >> 20, memory: look.node.memory_for_machines(), disk_free: free(look.storage.as_ref()), away: None });
    w.machines = f.machines.iter().filter(|m| !m.template).map(|m| whatif::Machine {
        id: m.id, name: m.name.clone(), node: f.node.clone(), on: m.status != "stopped", cores: m.cores.into(), memory_mib: m.memory_mib,
        disk: m.digest.as_ref().and_then(Digest::space).map_or(m.disk_gib << 30, |s| s as u64), maps: m.maps,
    }).collect();
    for o in look.fleet.iter().flat_map(|f| &f.nodes).filter(|o| o.managed) {
        // Of one that was never read there is nothing to count.
        let Some(node) = &o.node else { continue };
        let away = (o.state != "ok").then(|| "it does not answer now".to_string());
        w.nodes.push(whatif::Node { name: o.name.clone(), cores: node.cores.into(), memory_mib: node.memory_total >> 20, memory: node.memory_for_machines(), disk_free: free(o.storage.as_ref()), away });
        w.machines.extend(o.vms.iter().flatten().filter(|v| !v.template).map(|v| whatif::Machine {
            id: v.id, name: v.settings.name.clone(), node: o.name.clone(), on: v.status != "stopped", cores: v.settings.cores.into(), memory_mib: v.settings.memory_mib,
            disk: v.disks.iter().map(|d| d.size_gib).sum::<u64>() << 30, maps: source::maps(&v.disks),
        }));
    }
    w
}

impl Inner {
    /// It was read, but had no history yet: it is not worth waiting a day to look again.
    fn unmeasured(&self, id: Option<u32>) -> bool {
        self.read.get(&id).is_some_and(|r| r.digest.as_ref().is_none_or(|d| d.days.is_empty()))
    }

    fn think(&mut self, now: u64) {
        let Some((_, look)) = &self.look else { return };
        self.facts = gather(look, &self.read);
        self.verdict = judge(&self.facts, &mut self.state, now);
        self.costs = costs(&self.facts, &self.settings, &self.state, now);
    }

    /// What it is worth in a month, at the prices that were given.
    fn worth(&self, a: &Advice) -> Option<f64> {
        let p = &self.settings.prices;
        let hardware = p.hardware.zip(p.years).map(|(h, y)| h / y / 12.0 * a.frees.memory / self.facts.memory.max(1) as f64);
        let space = p.space_tib.map(|s| s * a.frees.space / 2f64.powi(40));
        let sum = hardware.unwrap_or(0.0) + space.unwrap_or(0.0);
        (sum > 0.0).then_some(sum)
    }
}

impl Service {
    pub fn open(dir: &std::path::Path, watch: PathBuf, source: Source) -> Arc<Self> {
        let files = Files { settings: dir.join("settings.json"), state: dir.join("state.json") };
        let (settings, state, notes) = files.load(now());
        notes.iter().for_each(|n| eprintln!("Warning: {n}"));
        let inner = Inner { settings, state, notes, ..Default::default() };
        Arc::new(Self { inner: Mutex::new(inner), files, source, looking: Default::default(), watch, wake: tokio::sync::Notify::new(), beat: Mutex::new(Instant::now()) })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn alive(&self) {
        *self.beat.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    /// If it stops going round, the supervisor must restart it.
    pub fn healthy(&self) -> bool {
        self.beat.lock().unwrap_or_else(|e| e.into_inner()).elapsed() < 3 * ROUND
    }

    /// Without the file it goes on in memory, and says so.
    fn save(&self) {
        const NOTE: &str = "What was said and put away cannot be saved";
        let mut i = self.inner();
        let r = Files::save(&self.files.state, &i.state);
        i.notes.retain(|n| !n.starts_with(NOTE));
        if let Err(e) = r {
            i.notes.push(format!("{NOTE}, so a restart would forget it: {e:#}"));
        }
    }

    pub async fn run(self: Arc<Self>) {
        loop {
            self.round().await;
            // A minute at a time, to look at the power that it uses.
            let until = Instant::now() + {
                let i = self.inner();
                if i.look.is_none() { FIRST } else if i.problem.is_some() || i.unmeasured(None) { AGAIN } else { ROUND }
            };
            while Instant::now() < until {
                self.alive();
                if let Ok(Some(w)) = tokio::task::spawn_blocking(source::watts).await {
                    let mut i = self.inner();
                    let day = i.state.watts.entry((now() / DAY) as u32).or_default();
                    *day = (day.0 + w, day.1 + 1);
                }
                if tokio::time::timeout(Duration::from_secs(60).min(until - Instant::now()), self.wake.notified()).await.is_ok() {
                    break;
                }
            }
        }
    }

    pub async fn round(&self) {
        self.alive();
        let due = {
            let _one = self.looking.lock().await;
            self.see(None).await
        };
        let Some(due) = due else { return };
        for (n, id) in due.iter().enumerate() {
            self.inner().reading = Some((n, due.len()));
            self.alive();
            let started = Instant::now();
            self.read(*id).await;
            tokio::time::sleep(started.elapsed().min(Duration::from_secs(10)) * REST).await;
        }
        {
            let mut i = self.inner();
            i.reading = None;
            i.think(now());
        }
        self.save();
        self.weekly(now()).await;
    }

    /// For somebody who is waiting: looks again, and only at the machines and the nodes if the rest is recent and
    /// nothing changed. If it cannot, what there was stays, and it is said that it is old.
    pub async fn fresh(&self) {
        let asked = Instant::now();
        let look = async {
            let _one = self.looking.lock().await;
            let recent = {
                let i = self.inner();
                // Somebody else waited for the same.
                if i.begun.is_some_and(|b| b >= asked) {
                    return;
                }
                i.look.as_ref().filter(|_| i.whole.is_some_and(|w| w.elapsed() < RECENT)).map(|l| l.1.clone())
            };
            self.see(recent).await;
        };
        if tokio::time::timeout(PATIENCE, look).await.is_err() {
            self.inner().old = Some(format!("the node did not answer in {} s", PATIENCE.as_secs()));
        }
        // The history of a machine that was not there before is read by the round.
        let i = self.inner();
        let new = i.look.iter().flat_map(|l| &l.1.vms).any(|v| !v.template && !i.read.contains_key(&Some(v.id)));
        if new && i.reading.is_none() {
            self.wake.notify_one();
        }
    }

    /// Looks, and says of which ones the history has to be read. None if it could not. Needs `looking`.
    async fn see(&self, recent: Option<Look>) -> Option<Vec<Option<u32>>> {
        let begun = Instant::now();
        let (mut look, whole) = match self.source.look(recent.as_ref()).await {
            Ok(l) => l,
            // What was known goes on being shown, with its date.
            Err(e) => {
                let mut i = self.inner();
                (i.problem, i.old) = (Some(format!("{e:#}")), Some(format!("{e:#}")));
                return None;
            }
        };
        let at = now();
        Some({
            let mut i = self.inner();
            i.problem = None;
            i.old = None;
            if look.fleet.is_none() {
                // Without news of the others, they are still there.
                look.fleet = i.look.as_mut().and_then(|l| l.1.fleet.take());
                i.old = look.problems.iter().find(|p| p.contains("the other nodes")).cloned();
            }
            i.begun = Some(begun);
            if whole {
                i.whole = Some(begun);
            }
            let sizes: Vec<(u32, u32)> = look.vms.iter().map(|v| (v.id, v.settings.cores)).collect();
            i.state.sized(&sizes, at);
            for l in look.storage.iter().flatten() {
                if let (Some(name), Some(total), Some(free)) = (&l.name, l.total, l.free) {
                    i.state.place(name, total.saturating_sub(free), at);
                }
            }
            i.read.retain(|id, _| id.is_none_or(|id| look.vms.iter().any(|v| v.id == id)));
            // Another machine with a number that was used before.
            let before: BTreeMap<u32, Option<String>> = i.look.iter().flat_map(|l| &l.1.vms).map(|v| (v.id, v.identity.clone())).collect();
            for v in look.vms.iter().filter(|v| before.get(&v.id).is_some_and(|b| b.is_some() && *b != v.identity)) {
                let end = format!(":{}", v.id);
                i.read.remove(&Some(v.id));
                i.state.dismissed.retain(|k, _| !k.ends_with(&end));
                i.state.said.retain(|k, _| !k.ends_with(&end));
            }
            let all = [None].into_iter().chain(look.vms.iter().filter(|v| !v.template).map(|v| Some(v.id)));
            let on = |id: Option<u32>| look.vms.iter().all(|v| Some(v.id) != id || v.status != "stopped");
            let due = all.filter(|id| i.read.get(id).is_none_or(|r| r.at + DAY <= at || r.at > at) || i.unmeasured(*id) && on(*id)).collect();
            i.look = Some((at, look));
            i.think(at);
            due
        })
    }

    async fn read(&self, id: Option<u32>) {
        let history = self.source.history(id).await;
        let snapshots = match id {
            Some(id) => self.source.snapshots(id).await.ok(),
            None => None,
        };
        let at = now();
        let mut i = self.inner();
        let sized = id.and_then(|id| i.state.sizes.get(&id)).map_or(0, |s| s.since);
        let old = i.read.remove(&id).unwrap_or_default();
        // What fails now is asked again in the next round, and what was known stays.
        let new = match history {
            Ok((year, month)) => Read { at, digest: Some(digest(&year, Some(&month), sized, at)), snapshots: snapshots.or(old.snapshots) },
            Err(_) => Read { at: old.at, digest: old.digest, snapshots: snapshots.or(old.snapshots) },
        };
        i.read.insert(id, new);
    }

    /// Something was done about one of them, or somebody wants everything read again.
    pub fn refresh(&self, vm: Option<u32>) {
        let mut i = self.inner();
        for (id, r) in &mut i.read {
            if vm.is_none() || *id == vm || id.is_none() {
                r.at = 0;
            }
        }
        drop(i);
        self.wake.notify_one();
    }

    pub fn view(&self) -> Value {
        let i = self.inner();
        let v = &i.verdict;
        let advice: Vec<Value> = v.advice.iter().take(SHOWN).map(|a| {
            let mut x = serde_json::to_value(a).unwrap_or_default();
            // So that what is asked for is never done to another machine with its number.
            if let Some(id) = x["action"]["vm"].as_u64() {
                x["action"]["uid"] = i.look.iter().flat_map(|l| &l.1.vms).find(|v| u64::from(v.id) == id).and_then(|v| v.identity.clone()).into();
            }
            x["worth"] = i.worth(a).map(|w| (w * 100.0).round() / 100.0).into();
            x
        }).collect();
        let mut problems = i.notes.clone();
        problems.extend(i.problem.clone());
        problems.extend(i.look.iter().flat_map(|l| l.1.problems.clone()));
        json!({
            "at": i.look.as_ref().map(|l| l.0), "old": i.old, "reading": i.reading.map(|(done, all)| json!({ "done": done, "all": all })),
            "node": i.facts.node, "nodes": i.look.as_ref().map(|(_, l)| world(&i.facts, l).nodes.iter().map(|n| json!({ "name": n.name, "cores": n.cores, "memory_mib": n.memory_mib })).collect::<Vec<_>>()),
            "advice": advice, "more": v.advice.len().saturating_sub(SHOWN), "resources": v.resources, "unknown": v.unknown,
            "dismissed": v.dismissed.iter().map(|(k, d)| json!({ "key": k, "title": d.title, "by": d.by, "reason": d.reason, "at": d.at })).collect::<Vec<_>>(),
            "problems": problems, "since": i.facts.digest.as_ref().and_then(|d| Some(d.days.first()?.day)), "currency": i.settings.prices.currency,
        })
    }

    pub fn costs(&self) -> Value {
        let i = self.inner();
        json!({ "settings": i.settings, "costs": i.costs, "alerts": self.watch.join("api.addr").exists() })
    }

    /// Nothing without a single price.
    pub fn price(&self, sizes: &[crate::cost::Size]) -> Option<crate::cost::Prices> {
        let i = self.inner();
        Some(crate::cost::price(i.costs.as_ref()?, &i.facts, &i.settings, sizes))
    }

    pub fn set(&self, s: Settings) -> Result<(), String> {
        s.check()?;
        let mut i = self.inner();
        Files::save(&self.files.settings, &s).map_err(|e| format!("{e:#}"))?;
        if s.weekly && !i.settings.weekly {
            i.state.told = Some(week(now()));
        }
        i.settings = s;
        i.think(now());
        drop(i);
        self.save();
        Ok(())
    }

    pub fn dismiss(&self, key: &str, by: &str, reason: &str) -> Result<(), String> {
        if reason.chars().count() > 200 {
            return Err("The reason is too long: at most 200 letters".into());
        }
        let mut i = self.inner();
        let at = now();
        let a = i.verdict.advice.iter().find(|a| a.key == key).ok_or("That advice is no longer there")?;
        let d = Dismissal { at, by: by.into(), reason: reason.trim().into(), title: a.title.clone(), measure: a.measure.clone(), ends: a.ends, seen: at };
        i.state.dismissed.insert(key.into(), d);
        i.think(at);
        drop(i);
        self.save();
        Ok(())
    }

    pub fn restore(&self, key: &str) -> Result<(), String> {
        let mut i = self.inner();
        i.state.dismissed.remove(key).ok_or("That advice was not put away")?;
        i.think(now());
        drop(i);
        self.save();
        Ok(())
    }

    pub fn ask(&self, q: &whatif::Question) -> Result<Reply, String> {
        let (w, at, old) = {
            let i = self.inner();
            let (at, look) = i.look.as_ref().ok_or_else(|| match &i.old {
                Some(why) => format!("Nothing was read yet: {why}"),
                None => "Nothing was read yet. Try again in a moment".into(),
            })?;
            (world(&i.facts, look), *at, i.old.clone())
        };
        let answer = w.ask(q).map_err(|e| match &old {
            Some(why) if e.starts_with("There is no") => format!("{e}. It could not look again, so it may be there by now: {why}"),
            _ => e,
        })?;
        Ok(Reply { answer, at, old })
    }

    pub fn report(&self, what: &str) -> Option<String> {
        let i = self.inner();
        i.look.as_ref()?;
        Some(match what {
            "machines" => report::machines(&i.facts, i.costs.as_ref(), now()),
            "advice" => report::advice(&i.verdict),
            _ => return None,
        })
    }

    /// On Mondays from seven (UTC), or as soon as it can if the node was off.
    pub async fn weekly(&self, at: u64) {
        let this = week(at);
        let (title, text) = {
            let i = self.inner();
            let early = at / DAY % 7 == 4 && at % DAY < 7 * 3600;
            // With half of the machines read, it would say that nothing is wrong.
            let known = i.look.is_some() && i.problem.is_none() && i.read.values().any(|r| r.digest.is_some());
            if !i.settings.weekly || i.state.told.is_some_and(|t| t >= this) || early || !known {
                return;
            }
            report::summary(&i.facts, &i.verdict)
        };
        const NOTE: &str = "The weekly summary could not be sent";
        let r = self.tell(&title, &text).await;
        let mut i = self.inner();
        i.notes.retain(|n| !n.starts_with(NOTE));
        match r {
            Ok(()) => i.state.told = Some(this),
            Err(e) => i.notes.push(format!("{NOTE}, and it will be tried again: {e:#}")),
        }
        drop(i);
        self.save();
    }

    async fn tell(&self, title: &str, text: &str) -> Result<()> {
        let read = |f: &str| std::fs::read_to_string(self.watch.join(f)).context("the alerts module is not running");
        let addr: std::net::SocketAddr = read("api.addr")?.trim().parse().context("the address of the alerts module is damaged")?;
        ensure!(addr.ip().is_loopback(), "the alerts module is not on this machine");
        self.source.tell(addr, read("notice.token")?.trim(), &json!({ "title": title, "text": text })).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_begin_on_monday() {
        // 20 811 is a Thursday, and 20 808 its Monday.
        assert_eq!(20_808 % 7, 4);
        assert_eq!(week(20_808 * DAY), week(20_814 * DAY + DAY - 1));
        assert_eq!(week(20_807 * DAY) + 1, week(20_808 * DAY));
    }
}
