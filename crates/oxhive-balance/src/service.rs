//! Goes round: reads the cluster, tells the others how this node is, judges with what all of them say, and does what
//! `mind` answers.

use crate::judge::{Reason, SLOW_DRIVE, Step, Verdict, judge, kept_off, unmet};
use crate::mind::{Act, Doing, MOST, Mind, START, settings, think, version};
use crate::model::{Check, DAY, MAX_RECORD, Pause, Report, SETTINGS, Seen, Settings, WORK, Went, report_key};
use crate::rest::{self, Advice, Past, advise};
use crate::source::Source;
use crate::write_private;
use oxhive_ha::driver::{Failure, http};
use oxhive_ha::model::{Machine as Guarded, Progress};
use oxhive_ha::shared::{Heard, HttpShared, Say, Shared};
use oxhive_placement::rules::{self, Book, Rule, Verdict as Possible};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TICK: Duration = Duration::from_secs(10);
const TELL: Duration = Duration::from_secs(300);
/// An answer of the VM managers is told soon, because somebody may be looking.
const TELL_SOON: Duration = Duration::from_secs(20);
/// How it was in the last weeks changes once every two hours, and what lives in it now and then.
const PAST: Duration = Duration::from_secs(1800);
/// How long so many of the last machines that left were stopped is kept.
const PAUSES: usize = 40;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Default)]
struct Inner {
    mind: Mind,
    problem: Option<String>,
    /// About measuring this node.
    own_problem: Option<String>,
    /// The most that a write has taken here since it was last told, and what was told.
    disk_ms: Option<u64>,
    told_ms: Option<u64>,
    /// Which nodes were not needed, worked out now and then.
    rest: Option<Advice>,
}

pub struct Service {
    inner: Mutex<Inner>,
    source: Source,
    shared: HttpShared,
    /// When each machine arrived here, by identity.
    seen: PathBuf,
    beat: Mutex<Instant>,
    start: Instant,
}

pub enum Refusal {
    /// It makes no sense, or cannot be.
    Bad(String),
    /// Somebody changed it before.
    Late(String),
    /// It is not known whether it was done, or the cluster cannot now.
    Away(String),
}

impl Service {
    pub fn new(source: Source, shared: HttpShared, seen: PathBuf) -> Arc<Self> {
        Arc::new(Self { inner: Mutex::default(), source, shared, seen, beat: Mutex::new(Instant::now()), start: Instant::now() })
    }

    /// With what time it is.
    fn inner(&self) -> MutexGuard<'_, Inner> {
        let mut i = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (i.mind.clock, i.mind.wall) = (self.start.elapsed().as_secs(), now());
        i
    }

    fn alive(&self) {
        *self.beat.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    /// If it stops going round, the supervisor must restart it. A check may take a minute and a half.
    pub fn healthy(&self) -> bool {
        self.beat.lock().unwrap_or_else(|e| e.into_inner()).elapsed() < Duration::from_secs(300)
    }

    pub async fn run(self: Arc<Self>) {
        let (mut told, mut own): (Option<Instant>, Option<Report>) = (None, None);
        let mut news = false;
        let mut looked: Option<Instant> = None;
        loop {
            self.alive();
            if looked.is_none_or(|t| t.elapsed() >= PAST) {
                looked = Some(Instant::now());
                self.look_back().await;
                self.alive();
            }
            let wait = if news { TELL_SOON } else if own.is_none() { Duration::from_secs(30) } else { TELL };
            if told.is_none_or(|t| t.elapsed() >= wait) {
                // What was measured minutes ago is good enough to tell the rest.
                own = self.round(own.filter(|_| news)).await;
                (told, news) = (Some(Instant::now()), false);
            } else {
                self.read().await;
                self.clone().judge().await;
                // One that has just been moved, started or switched off is measured and told at once.
                if let Some(r) = &own && self.differs(r).await {
                    own = None;
                }
            }
            self.alive();
            news |= self.act().await;
            news |= self.check().await;
            news |= self.drive().await;
            tokio::time::sleep(TICK).await;
        }
    }

    /// Whether the machines here, or which of them run or are being moved, are no longer the ones of the report.
    pub async fn differs(&self, r: &Report) -> bool {
        self.source.here().await.is_ok_and(|now| now != r.machines.iter().map(|(i, m)| (i.clone(), (m.running, m.moving))).collect())
    }

    /// Tells the others how this node is, measuring it unless it is given, and judges with what they say.
    pub async fn round(self: &Arc<Self>, own: Option<Report>) -> Option<Report> {
        self.read().await;
        let own = match own {
            Some(r) => Some(r),
            None => {
                let r = self.source.measure().await;
                self.inner().own_problem = r.as_ref().err().map(|e| format!("This node cannot tell how it is: {e}"));
                r.ok()
            }
        };
        if let Some(r) = &own {
            self.remember().await;
            self.tell(r.clone()).await;
        }
        self.read().await;
        self.clone().judge().await;
        self.clone().rests().await;
        own
    }

    /// Tells the others how this node was in the last weeks. It is only for advice: it is tried again later.
    pub async fn look_back(&self) {
        let past = match self.source.past(now()).await {
            Ok(p) => p,
            Err(e) => return eprintln!("Warning: how this node was in the last weeks is not known: {e}"),
        };
        if !self.read().await {
            return;
        }
        let say = {
            let i = self.inner();
            let (Some(snap), Ok(value)) = (&i.mind.snap, serde_json::to_string(&past)) else { return };
            let key = rest::key(snap.id);
            // The same as before is not written again.
            if snap.records.get(&key).is_some_and(|r| r.value == value) {
                return;
            }
            Say::Put { expect: version(snap, &key), value: Some(value), key }
        };
        if let Err(Failure::Refused(e) | Failure::Unknown(e)) = self.shared.call(&say).await {
            eprintln!("Warning: how this node was in the last weeks could not be told to the others: {e}");
        }
    }

    /// With many machines it takes a while, and somebody may be asking.
    async fn rests(self: Arc<Self>) {
        let _ = tokio::task::spawn_blocking(move || {
            let (nodes, g, past) = {
                let i = self.inner();
                let Some((snap, g)) = i.mind.snap.as_ref().zip(i.mind.gathered(None)) else { return };
                let past: BTreeMap<u64, Past> = snap.nodes.iter().filter_map(|n| Some((n.id, serde_json::from_str(&snap.records.get(&rest::key(n.id))?.value).ok()?))).collect();
                (snap.nodes.clone(), g, past)
            };
            let a = advise(&nodes, &g, &past);
            self.inner().rest = Some(a);
        }).await;
    }

    /// With many machines it takes a while, and somebody may be asking.
    async fn judge(self: Arc<Self>) {
        let _ = tokio::task::spawn_blocking(move || {
            let task = self.inner().mind.task();
            let Some(t) = task else { return };
            let answer = think(t);
            self.inner().mind.thought(answer);
        }).await;
    }

    pub async fn read_again(self: &Arc<Self>) {
        self.read().await;
        self.clone().judge().await;
    }

    async fn read(&self) -> bool {
        let r = self.shared.call(&Say::Read).await;
        let mut i = self.inner();
        match r {
            Ok(Heard::Snapshot(s)) => {
                i.problem = None;
                i.mind.learn(*s);
                return true;
            }
            Ok(_) => {}
            Err(Failure::Refused(e) | Failure::Unknown(e)) => i.problem = Some(format!("The cluster module of this node does not answer: {e}")),
        }
        false
    }

    fn arrivals(&self, r: &mut Report) {
        let saved: Option<Seen> = std::fs::read(&self.seen).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let Some(new) = self.inner().mind.arrivals(r, saved.as_ref()) else { return };
        if saved.as_ref() != Some(&new) && let Ok(text) = serde_json::to_vec(&new) && let Err(e) = write_private(&self.seen, &text) {
            eprintln!("Warning: when each machine arrived is not remembered: {e:#}");
        }
    }

    /// How long each machine that left was stopped. The tasks say its number, and only this node knows whose it was.
    async fn remember(&self) {
        let path = self.seen.with_file_name("pauses.json");
        let mut kept: Vec<(u64, Pause)> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let before = kept.len();
        let Some(last) = self.source.left().await else { return };
        {
            let mut i = self.inner();
            i.mind.went.get_or_insert_default();
            for (task, vm, to, ms, at, took) in last.into_iter().rev() {
                let went = i.mind.went.get_or_insert_default().entry(vm).or_default();
                *went = at.max(*went);
                let Some(ms) = ms else { continue };
                // Those that were forgotten already do not come back.
                let old = before >= PAUSES && at <= kept[0].1.at;
                if !old && !kept.iter().any(|(t, p)| (*t, p.at) == (task, at)) {
                    let machine = i.mind.numbers.get(&vm).cloned();
                    let mib = machine.as_ref().and_then(|m| i.mind.copied(m, &to));
                    kept.push((task, Pause { machine, to, ms, at, took, mib }));
                }
            }
        }
        if kept.len() == before {
            return;
        }
        kept.sort_by_key(|(_, p)| p.at);
        kept.drain(..kept.len().saturating_sub(PAUSES));
        if let Ok(text) = serde_json::to_vec(&kept) && let Err(e) = write_private(&path, &text) {
            eprintln!("Warning: how long the moves stopped each machine is not remembered: {e:#}");
        }
    }

    /// How long the drive of this node takes for each write of the cluster. True if it is slow and nobody was told.
    async fn drive(&self) -> bool {
        let of = |f: &str| std::fs::read_to_string(self.shared.dir.join(f)).map(|s| s.trim().to_owned());
        let (Ok(addr), Ok(token)) = (of("api.addr"), of("api.token")) else { return false };
        let Ok(addr) = addr.parse() else { return false };
        let Ok((200, body)) = http(addr, "GET", "/v1/state", &token, None, self.shared.limit).await else { return false };
        let ms = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["consensus"]["disk_ms"].as_u64());
        let mut i = self.inner();
        i.disk_ms = i.disk_ms.max(ms);
        i.disk_ms.unwrap_or(0) >= SLOW_DRIVE && i.told_ms.unwrap_or(0) < SLOW_DRIVE
    }

    async fn tell(&self, mut r: Report) {
        self.drive().await;
        r.disk_ms = {
            let mut i = self.inner();
            i.told_ms = i.disk_ms.take();
            i.told_ms
        };
        r.pauses = std::fs::read(self.seen.with_file_name("pauses.json")).ok().and_then(|b| serde_json::from_slice::<Vec<(u64, Pause)>>(&b).ok()).unwrap_or_default().into_iter().map(|(_, p)| p).collect();
        r.at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        self.arrivals(&mut r);
        let say = {
            let mut i = self.inner();
            i.mind.answers(&mut r);
            let Some(snap) = &i.mind.snap else { return };
            let key = report_key(snap.id);
            Say::Put { expect: version(snap, &key), value: Some(fit(r)), key }
        };
        if let Err(Failure::Refused(e) | Failure::Unknown(e)) = self.shared.call(&say).await {
            self.inner().own_problem = Some(format!("What this node uses could not be told to the others: {e}"));
        }
    }

    /// What could not be asked is a no for a while: nothing is advised without knowing that it can be done.
    async fn answer(&self, id: u32, to: &str) -> Check {
        let a = self.source.check(id, to).await.unwrap_or_else(|e| Check { no: e, ..Default::default() });
        let short = |t: String| t.chars().take(300).collect::<String>();
        Check { no: short(a.no), people: a.people.map(short), ..a }
    }

    /// Asks about the first move advised for a machine of this node that nobody has asked about.
    pub async fn check(&self) -> bool {
        let next = {
            let i = self.inner();
            i.mind.to_ask().map(|(s, name)| (s.identity.clone(), s.id, s.to, name))
        };
        let Some((identity, id, to, name)) = next else { return false };
        let answer = self.answer(id, &name).await;
        let mut i = self.inner();
        let at = i.mind.clock;
        i.mind.checks.insert((identity, to), (answer, at));
        true
    }

    // ---- What it does without being asked, if somebody chose that ----

    /// The next step of what there is to do, if it is the turn of this node. Whether there is something to tell the others.
    pub async fn act(self: &Arc<Self>) -> bool {
        let may = self.inner().mind.may_act();
        if !may || !self.read().await {
            return false;
        }
        self.clone().judge().await;
        let act = self.inner().mind.act();
        let (mut work, expect, mut step) = match act {
            Act::Nothing => return false,
            Act::Write(w, v) => (w, v, None),
            Act::Begin(w, v, s) => (w, v, Some(s)),
        };
        // What was answered may be from half an hour ago, and who has the machine may have changed.
        if let Some(s) = &step {
            let name = self.inner().mind.snap.as_ref().and_then(|x| x.nodes.iter().find(|n| n.id == s.to).map(|n| n.name.clone()));
            let answer = match name {
                Some(n) => self.answer(s.id, &n).await,
                None => Check { no: "that node is no longer in the cluster".into(), ..Default::default() },
            };
            if let Some(w) = self.inner().mind.asked_again(&work, s, answer) {
                (*work, step) = (w, None);
            }
        }
        let withdrawn = step.is_none();
        let Ok(value) = serde_json::to_string(&work) else { return false };
        let before = Instant::now();
        let wrote = self.shared.call(&Say::Put { key: WORK.into(), value: Some(value), expect }).await;
        let (Some(s), Some(o)) = (step, &work.order) else { return withdrawn };
        let why = match wrote {
            Ok(_) if before.elapsed() < Duration::from_secs(START) => None,
            // Somebody wrote before.
            Err(Failure::Refused(_)) => return false,
            _ => Some("the cluster took too long to write it down, so it did not begin".to_string()),
        };
        let (n, at, late) = (o.n, o.at, why.is_some());
        self.inner().mind.doing = Some(Doing { n, at, end: why.map(Err) });
        if !late {
            println!("Moving {} by itself: {}", s.name, work.order.as_ref().map_or("", |o| &o.proposal.wrong));
            let me = self.clone();
            tokio::spawn(async move {
                let began = Instant::now();
                let end = me.carry(&s).await.map(|stopped| Went { stopped, took: began.elapsed().as_secs_f64().round() as u64 });
                let mut i = me.inner();
                if let Some(d) = i.mind.doing.as_mut().filter(|d| d.n == n && d.at == at) {
                    d.end = Some(end);
                }
            });
        }
        false
    }

    fn guarded(&self, id: u32) -> Option<(u64, Guarded)> {
        let i = self.inner();
        let r = i.mind.snap.as_ref()?.records.get(&format!("ha-vm-{id}"))?;
        Some((r.version, serde_json::from_str(&r.value).ok()?))
    }

    async fn carry(self: &Arc<Self>, s: &Step) -> Result<Option<u64>, String> {
        if !s.protected {
            let name = self.inner().mind.snap.as_ref().and_then(|x| x.nodes.iter().find(|n| n.id == s.to).map(|n| n.name.clone()));
            return self.source.carry(s.id, &s.identity, &name.ok_or("that node is no longer in the cluster")?).await;
        }
        let Some((version, _)) = self.guarded(s.id).filter(|(_, m)| m.identity == s.identity) else { return Err("it is no longer protected".into()) };
        let began = now();
        self.source.hand_over(s.id, s.to).await?;
        let (mut silent, mut done) = (0, None);
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            silent = if self.read().await { 0 } else { silent + 1 };
            // Of the record from before it was asked nothing is believed.
            match self.guarded(s.id) {
                None if silent == 0 => return Err("its protection was removed meanwhile".into()),
                Some((v, m)) if v > version => match m.wish {
                    // It is not over until it is protected again, although it may never be if that node cannot.
                    Some(w) if w.to == s.to && w.state == Progress::Done && !m.armed && done.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(60) => {}
                    Some(w) if w.to == s.to && w.state == Progress::Done => return Ok(self.source.stopped(s.id, began.saturating_sub(2)).await),
                    Some(w) if w.to == s.to && w.state == Progress::Failed => return Err(w.why),
                    Some(w) if w.to == s.to => {}
                    _ => return Err("somebody asked for something else meanwhile".into()),
                },
                _ if silent > 180 || now() > began + 2 * DAY => return Err("it is not known how it went".into()),
                _ => {}
            }
        }
    }

    // ---- What is asked of it ----

    pub fn view(&self) -> Value {
        let i = self.inner();
        let Some((snap, g)) = i.mind.snap.as_ref().zip(i.mind.gathered(None)) else {
            return json!({ "ready": false, "problems": [i.problem.clone().unwrap_or_else(|| "It has just started".into())] });
        };
        let (p, s, unmet) = (&g.picture, settings(snap), unmet(&g.picture));
        let nodes: Vec<Value> = snap.nodes.iter().map(|n| {
            let news = i.mind.known.get(&n.id);
            let fresh = news.filter(|k| i.mind.is_fresh(k)).and_then(|k| k.fresh);
            let node = &p.nodes[&n.id];
            let of = |v: f64, whole: f64| (v / whole.max(1e-9) * 1000.0).round() / 10.0;
            json!({
                "id": n.id, "name": n.name, "age": fresh.map(|t| i.mind.clock - t), "known": news.is_some(),
                "cpu": node.used.map(|u| u.cpu.map(|c| of(c, node.cores))), "memory": node.used.map(|u| u.memory.map(|m| of(m, node.memory_mib))),
                "left_out": news.map_or(0, |k| k.report.left_out),
            })
        }).collect();
        // Also the ones that are off: a rule may name them.
        let mut machines = BTreeMap::new();
        for (n, k) in &i.mind.known {
            for (identity, m) in &k.report.machines {
                let protected = p.machines.iter().any(|x| x.identity == *identity && x.protected());
                let e = machines.entry(identity.clone()).or_insert_with(|| json!({ "id": m.id, "name": m.name, "node": n, "running": m.running, "protected": protected }));
                if m.running && e["running"] == json!(false) {
                    *e = json!({ "id": m.id, "name": m.name, "node": n, "running": true, "protected": protected });
                }
            }
        }
        let mut problems = g.problems;
        problems.extend(i.problem.clone());
        problems.extend(i.own_problem.clone());
        let at = now();
        json!({
            "ready": true, "node": snap.id, "nodes": nodes, "machines": machines, "limit": s.limit, "hold": i.mind.hold(), "problems": problems,
            "proposals": i.mind.verdict().proposals, "stuck": i.mind.verdict().stuck, "auto": i.mind.view(snap),
            "put_away": s.dismissed.values().filter(|u| **u > at).count(),
            "rules": p.world.rules.rules, "version": version(snap, rules::RECORD), "unmet": unmet, "rest": i.rest,
        })
    }

    /// What would happen with these rules. The reason if they cannot be.
    pub fn preview(&self, list: Vec<Rule>) -> Result<Value, Refusal> {
        let book = Book { rules: list };
        book.valid().map_err(Refusal::Bad)?;
        // Only what is needed, and out of the lock: this may take a moment.
        let (nodes, g) = {
            let i = self.inner();
            let Some(snap) = &i.mind.snap else { return Err(Refusal::Away("There is no news of the cluster yet".into())) };
            (snap.nodes.iter().map(|n| n.id).collect(), i.mind.gathered(Some(&book)))
        };
        let Some(g) = g else { return Err(Refusal::Away("There is no news of the cluster yet".into())) };
        let mut warnings = vec![];
        match book.verdict(&nodes) {
            Possible::Possible => {}
            Possible::Impossible(names) if names.len() == 1 => return Err(Refusal::Bad(format!("The rule “{}” cannot be met with the {} nodes that there are. Add nodes, name fewer machines, or make it a preference", names[0], nodes.len()))),
            Possible::Impossible(names) => return Err(Refusal::Bad(format!("These rules contradict each other: {}. Without any one of them the rest could be met. Change one, or make it a preference", names.iter().map(|n| format!("“{n}”")).collect::<Vec<_>>().join(", ")))),
            Possible::Unknown => warnings.push("There are so many rules that it could not be checked whether all of them can be met at once.".to_string()),
        }
        warnings.extend(kept_off(&g.picture));
        let plan = if g.hold.is_some() { Verdict::default() } else { judge(&g.picture, MOST) };
        let moves: Vec<_> = plan.proposals.iter().filter(|p| p.reason != Reason::Work).map(|p| &p.title).collect();
        Ok(json!({ "warnings": warnings, "unmet": unmet(&g.picture), "moves": moves }))
    }

    pub async fn set_rules(self: &Arc<Self>, list: Vec<Rule>, expect: u64) -> Result<(), Refusal> {
        self.preview(list.clone())?;
        let value = Book { rules: list }.write().map_err(Refusal::Bad)?;
        self.put(Say::Put { key: rules::RECORD.into(), value: Some(value), expect }).await
    }

    async fn put(self: &Arc<Self>, say: Say) -> Result<(), Refusal> {
        let r = self.shared.call(&say).await;
        match r {
            Ok(_) => {
                self.read().await;
                self.clone().judge().await;
                Ok(())
            }
            Err(Failure::Refused(e)) if e.contains("has changed") => Err(Refusal::Late("Somebody has changed it meanwhile. Look at it again and repeat your change".into())),
            Err(Failure::Refused(e)) => Err(Refusal::Bad(e)),
            Err(Failure::Unknown(e)) => Err(Refusal::Away(format!("It is not known whether it was saved: {e}"))),
        }
    }

    /// Two people may put away two things at once: it is thought over again with what there is.
    async fn change(self: &Arc<Self>, f: impl Fn(&mut Settings)) -> Result<(), Refusal> {
        for last in [false, false, true] {
            self.read().await;
            let say = {
                let i = self.inner();
                let Some(snap) = i.mind.snap.as_ref().filter(|_| i.problem.is_none()) else { return Err(Refusal::Away("The cluster module does not answer".into())) };
                let mut s = settings(snap);
                f(&mut s);
                let at = now();
                s.dismissed.retain(|_, until| *until > at);
                s.valid().map_err(Refusal::Bad)?;
                let value = serde_json::to_string(&s).map_err(|e| Refusal::Bad(e.to_string()))?;
                Say::Put { key: SETTINGS.into(), value: Some(value), expect: version(snap, SETTINGS) }
            };
            match self.put(say).await {
                Err(Refusal::Late(_)) if !last => {}
                r => return r,
            }
        }
        Ok(())
    }

    pub async fn set_limit(self: &Arc<Self>, limit: u32) -> Result<(), Refusal> {
        self.change(|s| s.limit = limit).await
    }

    /// Whether what is advised is done by itself, between which minutes of the day in UTC, and also with protected ones.
    pub async fn set_way(self: &Arc<Self>, itself: bool, from: Option<u32>, to: Option<u32>, protected: bool, pause: u64) -> Result<(), Refusal> {
        self.change(|s| (s.itself, s.from, s.to, s.protected, s.pause, s.since) = (itself, from, to, protected, pause, now())).await
    }

    pub async fn dismiss(self: &Arc<Self>, key: &str) -> Result<(), Refusal> {
        if !self.inner().mind.verdict().proposals.iter().any(|p| p.key == key) {
            return Err(Refusal::Bad("That advice is no longer there".into()));
        }
        self.change(|s| s.dismissed.extend([(key.to_string(), now() + 30 * DAY)])).await
    }

    pub async fn restore(self: &Arc<Self>) -> Result<(), Refusal> {
        self.change(|s| s.dismissed.clear()).await
    }
}

/// What fits in a record. The machines that use the least are the ones that matter the least here.
fn fit(mut r: Report) -> String {
    loop {
        let text = serde_json::to_string(&r).unwrap_or_default();
        if text.len() <= MAX_RECORD || r.machines.is_empty() {
            return text;
        }
        let mut all: Vec<(u64, String)> = r.machines.iter().map(|(i, m)| (m.used.map_or(0, |u| (u.cpu[0] * 1e3) as u64 + u.memory[0] as u64 / 100), i.clone())).collect();
        all.sort_unstable();
        for (_, i) in all.iter().take(all.len().div_ceil(10)) {
            r.machines.remove(i);
            r.left_out += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Machine;

    #[test]
    fn a_node_with_too_many_machines_tells_of_the_busiest() {
        let used = |c: usize| Some(crate::model::Used { cpu: [c as f64; 2], memory: [1.0; 2] });
        let machines = (0..2000).map(|i| (format!("{i:036}"), Machine { id: i as u32, name: "m".into(), running: true, used: used(i), ..Default::default() })).collect();
        let text = fit(Report { machines, ..Default::default() });
        let r: Report = serde_json::from_str(&text).unwrap();
        assert!(text.len() <= MAX_RECORD && r.machines.len() + r.left_out == 2000 && r.machines.len() > 200);
        assert!(r.machines.contains_key(&format!("{:036}", 1999)) && !r.machines.contains_key(&format!("{:036}", 0)));
    }
}
