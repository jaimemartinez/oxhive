//! Reactions: the rules that wait for something to happen instead of for an hour. The design is in
//! docs/REACTIONS.md. What is heard waits in a file until its turn, and is written down as done
//! before anything is done: if this node ends in between, that time is lost and it is said.
//!
//! What a reaction does never causes another. Those that cause each other in a roundabout way end
//! with a rule that pauses itself, because it acted too often.

use super::events::{Ended, Heard, Plan as Todo, Past, Seat, Source, Time, decide};
use super::*;
use crate::access::Permission::VmSnapshot;
use crate::audit::{Audit, clean};
use crate::tasks::{State as TaskState, Task};
use crate::watch;

pub(super) const SEEN: &str = "actions-seen.json";
const TOLD: &str = "actions-told.json";
/// What waits, of all the rules and of each one. The rest is only counted.
const MOST_WAITING: usize = 200;
const MOST_OF_A_RULE: usize = 50;
const TIMES: usize = 10;
const SNAPSHOTS: usize = 5;
/// Lines of a message.
const LINES: usize = 20;
const CUT: &str = "Oxhive ended in the middle of it, so it is not known whether it was done, and it is not repeated";
const LEFT: &str = "Nothing to do: it was already so, or somebody decided something else later";

#[derive(Default)]
pub(super) struct Ears {
    /// Held while the file is changed. Whoever has it never waits for the users nor for the rules.
    turn: Mutex<()>,
    pub(super) bell: tokio::sync::Notify,
    /// The machines of the tasks under way, as they were when they began.
    begun: Mutex<HashMap<u64, Begun>>,
    snapshots: tokio::sync::Mutex<()>,
    wrong: Mutex<Option<String>>,
}

#[derive(Clone)]
struct Begun {
    seat: Seat,
    tags: Vec<String>,
    /// The rules that were waiting for something of it, with their owner, who could see it.
    rules: BTreeMap<String, String>,
}

/// Mine alone: neither the rules nor what was done at an hour.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Seen {
    pub(super) waiting: Vec<Heard>,
    pub(super) past: BTreeMap<String, Past>,
    next: u64,
    /// The alerts that there were the last time, since when, and whether they were silenced. None if nobody waits for them.
    alerts: Option<BTreeMap<String, (u64, bool)>>,
    looked: u64,
    /// The last record of the audit log that was looked at.
    records: Option<u64>,
}

/// The destinations that an administrator lets everybody use.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Told {
    everyone: BTreeSet<String>,
}

/// Something that happened, before knowing who waits for it.
struct Fact {
    what: Happening,
    how: How,
    at: u64,
    began: u64,
    of: Option<Begun>,
    why: Option<String>,
    /// Another copy of the same task: it is told, and nothing more is done to a machine.
    again: bool,
}

impl Seen {
    fn take_in(&mut self, heard: Vec<Heard>) {
        for h in heard {
            if self.waiting.len() >= MOST_WAITING || self.waiting.iter().filter(|w| w.rule == h.rule).count() >= MOST_OF_A_RULE {
                self.past.entry(h.rule).or_default().lost += 1;
            } else {
                self.waiting.push(h);
            }
        }
    }

    fn begin(&mut self, rule: &str, h: &Heard, touches: Option<String>, more: usize, end: Option<Ended>) -> u64 {
        self.next += 1;
        let words = if more > 0 { format!("{} and {more} more", h.words()) } else { h.words() };
        let p = self.past.entry(rule.into()).or_default();
        p.times.push(Time { no: self.next, at: h.at, words, vm: h.vm.clone(), touches, end });
        while p.times.len() > TIMES
            && let Some(i) = p.times.iter().position(|t| t.end.is_some())
        {
            p.times.remove(i);
        }
        self.next
    }
}

/// What is to be done, with the number of its line.
enum Work {
    Tell(Rule, Vec<Heard>, u64),
    Act(Rule, Heard),
}

fn ended(ok: bool, words: impl Into<String>) -> Ended {
    Ended { ok, words: words.into() }
}

impl Manager {
    // ---- What is written ----

    pub(super) fn actions_seen(&self) -> anyhow::Result<Seen> {
        let all: serde_json::Map<String, Value> = read(&self.data.join(SEEN))?.unwrap_or_default();
        serde_json::from_value(all.into()).with_context(|| format!("{SEEN} is damaged, or of a later version"))
    }

    pub(super) fn change_seen<T>(&self, f: impl FnOnce(&mut Seen) -> T) -> anyhow::Result<T> {
        let _one = self.actions.ears.turn.lock().unwrap();
        let mut seen = self.actions_seen()?;
        let before = seen.clone();
        let out = f(&mut seen);
        if seen != before {
            write_atomic(&self.data.join(SEEN), &serde_json::to_vec_pretty(&seen)?)?;
        }
        Ok(out)
    }

    /// A person paused it, let it go on, changed it or deleted it: nothing that waited is done.
    pub(super) fn begin_anew(&self, id: &str, keep: bool) -> Result<()> {
        // With a damaged file nothing waits.
        if !self.actions_seen().is_ok_and(|s| s != Seen::default()) {
            return Ok(());
        }
        self.change_seen(|seen| {
            seen.waiting.retain(|h| h.rule != id);
            if !keep {
                seen.past.remove(id);
            } else if let Some(p) = seen.past.get_mut(id) {
                (p.halted, p.lost) = (None, 0);
                p.acts.clear();
            }
        })?;
        Ok(())
    }

    fn shared(&self) -> anyhow::Result<BTreeSet<String>> {
        Ok(read::<Told>(&self.data.join(TOLD))?.unwrap_or_default().everyone)
    }

    fn may_tell(&self, rights: &Rights, to: &str) -> bool {
        rights.rules() || self.shared().is_ok_and(|t| t.contains(to))
    }

    /// Whether everybody who makes rules may use that destination.
    pub fn share_destination(&self, name: &str, everyone: bool) -> Result<()> {
        let _one = self.actions.ears.turn.lock().unwrap();
        let mut told = self.shared()?;
        if if everyone { told.insert(name.into()) } else { told.remove(name) } {
            write_atomic(&self.data.join(TOLD), &serde_json::to_vec_pretty(&Told { everyone: told })?)?;
        }
        Ok(())
    }

    /// Of those that there are, the ones that whoever asks may use.
    pub fn destinations_for(&self, all: &Value, who: &Asker) -> Vec<Value> {
        let told = self.shared().unwrap_or_default();
        let admin = who.rights.rules();
        all.as_array().into_iter().flatten().filter_map(|d| {
            let name = d["name"].as_str()?;
            (admin || told.contains(name)).then(|| json!({ "name": name, "kind": d["kind"], "everyone": told.contains(name) }))
        }).collect()
    }

    // ---- What is heard ----

    pub(super) fn listen(self: &Arc<Self>, tasks: &Tasks) {
        let me = Arc::downgrade(self);
        tasks.tell(move |t, made| if let Some(m) = me.upgrade() { m.hear_task(t, made) });
    }

    pub(super) fn entry_of(&self, uid: &str) -> Option<Arc<Entry>> {
        self.entries().into_iter().find(|e| !uid.is_empty() && e.vm().identity.as_deref() == Some(uid))
    }

    /// Nothing for what is not a machine of ours, or belongs to the cluster.
    fn as_it_is(&self, id: u32) -> Option<Begun> {
        let e = self.entry(id).ok().filter(|e| !e.ha.is_marked())?;
        let vm = e.vm();
        let seat = Seat { uid: vm.identity.unwrap_or_default(), id, name: clean(&vm.settings.name) };
        Some(Begun { seat, tags: vm.settings.tags, rules: BTreeMap::new() })
    }

    pub(super) fn hear_task(&self, t: &Task, made: &[u32]) {
        let Some(what) = Happening::of_task(&t.action).filter(|_| t.by != Some(By::Reaction)) else { return };
        // Nothing waits for anything until there is a rule.
        let Ok(rules) = self.action_rules() else { return };
        let begun = self.actions.ears.begun.lock().unwrap().remove(&t.id);
        if !rules.values().any(|r| r.then.is_some()) || Happening::is_not_known(t) {
            return;
        }
        if t.ended.is_none() {
            let Some(mut b) = t.vm.and_then(|id| self.as_it_is(id)) else { return };
            let people = self.people_of(&rules);
            let sees = |r: &Rule| r.rights(&people).is_some_and(|x| x.sees(b.seat.id));
            b.rules = rules.iter().filter(|(_, r)| covers(&r.on, Some(&b)) && sees(r)).filter_map(|(id, r)| Some((id.clone(), r.owner.clone()?))).collect();
            self.actions.ears.begun.lock().unwrap().insert(t.id, b);
            return;
        }
        let (good, at) = (t.state == TaskState::Ok, t.ended.unwrap_or(t.started));
        let new: Vec<Begun> = made.iter().filter(|_| good).filter_map(|id| self.as_it_is(*id)).collect();
        let mut of: Vec<Option<Begun>> = if what.makes_one() && !made.is_empty() {
            if good { new.iter().cloned().map(Some).collect() } else { vec![None] }
        } else {
            // Of one that was going to be made, the number that it was going to have. Of one that was copied, once for each copy.
            vec![t.vm.and_then(|id| begun.or_else(|| self.as_it_is(id))); if good { made.len().max(1) } else { 1 }]
        };
        // A container, or a protected one. Without a machine there is only what could not be made.
        of.retain(|b| b.is_some() || !good && what.makes_one());
        if of.is_empty() {
            return;
        }
        let how = if good { How::Ok } else { How::Failed };
        let mut facts: Vec<Fact> = of.into_iter().enumerate().map(|(i, of)| Fact { what, how, at, began: t.started, of, why: t.message.clone().filter(|_| !good), again: i > 0 && !what.makes_one() }).collect();
        if what != Happening::Created {
            facts.extend(new.into_iter().map(|b| Fact { what: Happening::Created, how, at, began: t.started, of: Some(b), why: None, again: false }));
        }
        let heard = self.who_waits(&rules, facts, now());
        if heard.is_empty() {
            return;
        }
        match self.change_seen(|s| s.take_in(heard)) {
            Ok(()) => self.actions.ears.bell.notify_one(),
            Err(e) => eprintln!("Something that a rule waits for could not be noted: {e:#}"),
        }
    }

    /// One for each rule that waits for it.
    fn who_waits(&self, rules: &Rules, facts: Vec<Fact>, now: u64) -> Vec<Heard> {
        let waits = |f: &Fact, r: &Rule| r.when.event() == Some((f.what, f.how)) && !r.paused && !(f.again && r.then.as_ref().is_some_and(|t| t.what != Deed::Tell));
        let Ok(done) = self.actions_done() else { return vec![] };
        if !facts.iter().any(|f| rules.values().any(|r| waits(f, r))) {
            return vec![];
        }
        let people = self.people_of(rules);
        let mut out = vec![];
        for f in facts {
            for (id, r) in rules.iter().filter(|(_, r)| waits(&f, r)) {
                let before = f.of.as_ref().and_then(|b| b.rules.get(id)).cloned();
                // From before the rule, or before a person let it go on.
                if done.rules.get(id).is_some_and(|t| f.at < t.taken) || (before.is_none() && !covers(&r.on, f.of.as_ref())) {
                    continue;
                }
                let sees = f.of.as_ref().is_some_and(|b| r.rights(&people).is_some_and(|x| x.sees(b.seat.id)));
                let seen_by = before.or_else(|| r.owner.clone().filter(|_| sees));
                let why = f.why.as_ref().filter(|_| r.then.as_ref().is_some_and(|t| t.reason)).map(|w| {
                    // To whoever made the rule, so with what they may know.
                    if r.rights(&people).is_some_and(|x| x.everywhere()) { clean(w) } else { clean(&self.without_folders(w)) }
                });
                out.push(Heard { rule: id.clone(), what: f.what, how: f.how, at: f.at, began: f.began, noted: now, vm: f.of.as_ref().map(|b| b.seat.clone()), why, seen_by });
            }
        }
        out
    }

    /// What the alerts and the audit log say, only while a rule waits for it.
    pub(super) async fn look_around(&self, audit: &Arc<Audit>, now: u64) -> anyhow::Result<()> {
        let rules = self.action_rules()?;
        let waits = |s: Source| rules.values().any(|r| !r.paused && r.when.event().is_some_and(|e| e.0.source() == s));
        if !self.data.join(SEEN).exists() && !waits(Source::Alert) && !waits(Source::Record) {
            return Ok(());
        }
        if waits(Source::Alert) {
            let v = watch::alerts(&self.data).await;
            // Without an answer nothing is known, neither that they ended.
            if v["state"] == "ok" {
                self.hear_alerts(&rules, &v["data"], now)?;
            }
        } else if self.actions_seen()?.alerts.is_some() {
            self.change_seen(|s| s.alerts = None)?;
        }
        if waits(Source::Record) {
            self.hear_records(&rules, audit, now).await?;
        } else if self.actions_seen()?.records.is_some() {
            self.change_seen(|s| s.records = None)?;
        }
        Ok(())
    }

    pub(super) fn hear_alerts(&self, rules: &Rules, v: &Value, now: u64) -> anyhow::Result<()> {
        let seen = self.actions_seen()?;
        let since = |a: &Value| a["since"].as_u64().unwrap_or(now);
        let is: BTreeMap<String, (u64, bool)> = v["alerts"].as_array().into_iter().flatten().filter_map(|a| Some((a["key"].as_str()?.to_string(), (since(a), !a["silenced_until"].is_null())))).collect();
        let mut facts = vec![];
        if let Some(was) = &seen.alerts {
            let mut say = |key: &str, how: How, at: u64, why: Option<&Value>| {
                let Some((what, id)) = Happening::of_alert(key) else { return };
                let of = id.and_then(|id| self.as_it_is(id));
                if of.is_some() == id.is_some() {
                    // Of a machine that is off for its memory there is only that alert, and it also stopped without being asked to.
                    if (what, how) == (Happening::VmMemory, How::Begins) && id.and_then(|id| self.entry(id).ok()).is_some_and(|e| e.runtime().is_none()) {
                        facts.push(Fact { what: Happening::VmStopped, how, at, began: at, of: of.clone(), why: why.and_then(Value::as_str).map(str::to_string), again: false });
                    }
                    facts.push(Fact { what, how, at, began: at, of, why: why.and_then(Value::as_str).map(str::to_string), again: false });
                }
            };
            let find = |list: &str, key: &str| v[list].as_array().into_iter().flatten().find(|a| a["key"] == key).cloned().unwrap_or_default();
            // Its problem may be older, but the last time there was no alert.
            for (key, (at, quiet)) in &is {
                if !quiet && !was.get(key).is_some_and(|w| w.0 == *at) {
                    say(key, How::Begins, seen.looked.max(*at).min(now), Some(&find("alerts", key)["detail"]));
                }
            }
            for (key, (_, quiet)) in was {
                if !quiet && !is.contains_key(key) {
                    say(key, How::Ends, find("ended", key)["ended"].as_u64().unwrap_or(now).max(seen.looked).min(now), None);
                }
            }
        }
        let heard = self.who_waits(rules, facts, now);
        if heard.is_empty() && seen.alerts.as_ref() == Some(&is) && now < seen.looked + 60 && now >= seen.looked {
            return Ok(());
        }
        self.change_seen(|s| {
            (s.alerts, s.looked) = (Some(is), now);
            s.take_in(heard);
        })
    }

    async fn hear_records(&self, rules: &Rules, audit: &Arc<Audit>, now: u64) -> anyhow::Result<()> {
        let head = audit.head().seq;
        let last = self.actions_seen()?.records;
        if last == Some(head) {
            return Ok(());
        }
        let mut found = vec![];
        // The first time, only what comes from now on. A log that was begun again starts from there too.
        if let Some(last) = last.filter(|l| *l < head) {
            let audit = audit.clone();
            found = tokio::task::spawn_blocking(move || {
                let mut found = vec![];
                audit.read(|e| {
                    if e.id <= last {
                        return std::ops::ControlFlow::Break(());
                    }
                    if e.id <= head {
                        found.push(e);
                    }
                    std::ops::ControlFlow::Continue(())
                })?;
                anyhow::Ok(found)
            }).await??;
        }
        let (mut upto, mut facts) = (head, vec![]);
        for e in found.into_iter().rev() {
            // How it ends is not known yet: it is looked at again, with everything after it.
            if e.result == "running" && Happening::of_record(&e.action, "ok").is_some() {
                upto = e.id - 1;
                break;
            }
            if let Some(what) = Happening::of_record(&e.action, e.result) {
                facts.push(Fact { what, how: How::Happens, at: e.ended.unwrap_or(e.at), began: e.at, of: None, why: None, again: false });
            }
        }
        let heard = self.who_waits(rules, facts, now);
        self.change_seen(|s| {
            s.records = Some(upto);
            s.take_in(heard);
        })
    }

    // ---- What is done ----

    /// Whether its owner may know today what happened.
    fn may_know(&self, r: &Rule, rights: &Rights, h: &Heard) -> bool {
        match (h.what.source(), &h.vm) {
            (Source::Record, _) => rights.rules(),
            (_, None) => rights.everywhere(),
            (_, Some(v)) => match self.entry_of(&v.uid) {
                Some(e) => rights.sees(e.vm().id) && !e.ha.is_marked(),
                None => h.seen_by.is_some() && h.seen_by == r.owner,
            },
        }
    }

    /// Takes what waits and begins to do it. What it gives back ends when that is done.
    pub(super) async fn react(self: &Arc<Self>, tasks: &Arc<Tasks>, emptying: &Emptying, now: u64) -> anyhow::Result<Vec<tokio::task::JoinHandle<()>>> {
        if !self.data.join(SEEN).exists() {
            return Ok(vec![]);
        }
        let rules = self.action_rules()?;
        let people = self.people_of(&rules);
        let (todo, halted) = self.change_seen(|seen| {
            seen.past.retain(|id, _| rules.contains_key(id) || rules.strange.contains_key(id));
            let already: BTreeSet<String> = seen.past.iter().filter(|(_, p)| p.halted.is_some()).map(|(id, _)| id.clone()).collect();
            let then = |h: &Heard| {
                let r = rules.get(&h.rule).filter(|r| !r.paused && r.when.event() == Some((h.what, h.how)) && !already.contains(&h.rule) && r.stopped(&people).is_none())?;
                r.then.as_ref().filter(|_| r.rights(&people).is_some_and(|x| self.may_know(r, x, h)))
            };
            let (plans, left) = decide(std::mem::take(&mut seen.waiting), then, &mut seen.past, now);
            seen.waiting = left;
            let (mut todo, mut halted) = (vec![], vec![]);
            for p in plans {
                match p {
                    Todo::Halt(id, why) => {
                        seen.past.entry(id.clone()).or_default().halted = Some(why.clone());
                        halted.push((id, why));
                    }
                    Todo::TooOld(h) => _ = seen.begin(&h.rule, &h, None, 0, Some(ended(false, "Nothing was done, because it was known more than 10 minutes later"))),
                    Todo::Tell(all, more) => {
                        let no = seen.begin(&all[0].rule, &all[0], None, all.len() - 1 + more as usize, None);
                        todo.push((no, all[0].rule.clone(), Work::Tell(rules[&all[0].rule].clone(), all, more)));
                    }
                    Todo::Act(h) => {
                        let r = rules[&h.rule].clone();
                        let touches = r.then.as_ref().and_then(|t| t.on.as_ref().map(|o| o.uid.clone())).or(h.vm.as_ref().map(|v| v.uid.clone()));
                        todo.push((seen.begin(&h.rule, &h, touches, 0, None), h.rule.clone(), Work::Act(r, h)));
                    }
                }
            }
            // A message says how many more there were; the others have only this.
            for (id, _) in rules.iter().filter(|(_, r)| r.then.as_ref().is_some_and(|t| t.what != Deed::Tell)) {
                if let Some(p) = seen.past.get_mut(id).filter(|p| p.lost > 0 && p.halted.is_none()) {
                    p.halted = Some(format!("{} more things happened at once than can wait, so it paused itself. It goes on when a person says so", std::mem::take(&mut p.lost)));
                    halted.push((id.clone(), p.halted.clone().unwrap_or_default()));
                }
            }
            (todo, halted)
        })?;
        for (id, why) in halted {
            self.halt(tasks, &id, &why).await?;
        }
        Ok(todo.into_iter().map(|(no, id, t)| {
            let (this, tasks, emptying) = (self.clone(), tasks.clone(), emptying.clone());
            tokio::spawn(async move {
                let end = match t {
                    Work::Tell(r, all, more) => this.tell_of(&tasks, &r, &all, more).await,
                    Work::Act(r, h) => this.do_then(&tasks, &emptying, &id, r, &h).await,
                };
                let written = this.change_seen(|s| {
                    if let Some(t) = s.past.get_mut(&id).and_then(|p| p.times.iter_mut().find(|t| t.no == no)) {
                        t.end = Some(end);
                    }
                });
                if let Err(e) = written {
                    eprintln!("Warning: how a rule went could not be written: {e:#}");
                }
                // Another one may be waiting for this machine.
                this.actions.ears.bell.notify_one();
            })
        }).collect())
    }

    async fn halt(&self, tasks: &Tasks, id: &str, why: &str) -> anyhow::Result<()> {
        self.change_seen(|s| s.past.entry(id.into()).or_default().halted = Some(why.into()))?;
        let r = self.change_actions(|rules, _| Ok(rules.get_mut(id).map(|r| {
            r.paused = true;
            r.clone()
        }))).map_err(|e| anyhow::anyhow!(e.message))?;
        if let Some(r) = r {
            tasks.audit.event(line("rule.halt", &r).field("why", why), Outcome::Ok).await;
        }
        Ok(())
    }

    async fn do_then(self: &Arc<Self>, tasks: &Arc<Tasks>, emptying: &Emptying, id: &str, r: Rule, h: &Heard) -> Ended {
        let Some(then) = r.then.clone() else { return ended(false, "It does nothing") };
        let Some((uid, known)) = then.on.map(|o| (o.uid, Known { id: o.id, name: o.name })).or(h.vm.clone().map(|v| (v.uid, Known { id: v.id, name: v.name }))) else { return ended(false, "It was of no machine") };
        // The rule keeps the name that it had when it was chosen.
        let known = self.entry_of(&uid).map(|e| e.vm()).map_or(known, |v| Known { id: v.id, name: clean(&v.settings.name) });
        let called = format!("{} ({})", known.name, known.id);
        let vm = known.id;
        let people = self.people_of(&Rules { known: [(id.to_string(), r.clone())].into(), ..Default::default() });
        let Some(rights) = r.rights(&people) else { return ended(false, "Whoever made it may do nothing here any more") };
        let done = match then.what.act() {
            Some(act) => {
                let (mut jobs, not) = self.reached(&Target::Machines([(uid.clone(), known)].into()), rights);
                match (jobs.pop(), self.when_it_counts(&uid, h)) {
                    (None, _) => End::Not(not.into_iter().next().map_or(AWAY.into(), |t| t.why)),
                    (_, None) => End::Left,
                    (Some(job), Some(at)) => {
                        let d = Due { id: id.into(), rule: r.clone(), act, at, jobs: vec![], left: 0, trouble: vec![], why: None };
                        self.do_its_part(tasks, emptying, &d, &job).await
                    }
                }
            }
            None => match self.entry_of(&uid) {
                None => End::Not(AWAY.into()),
                Some(e) => self.snapshot_by(tasks, (id, &r), &e, &uid, rights, h).await,
            },
        };
        match done {
            End::Done => ended(true, match then.what {
                Deed::Start => format!("{called} was started"),
                Deed::Stop => format!("{called} was shut down"),
                Deed::Restart => format!("{called} was restarted"),
                _ => format!("A snapshot of {called} was taken"),
            }),
            End::Left => ended(true, LEFT),
            End::Not(why) => {
                tasks.audit.event(Draft { vm: Some(tasks.audit.machine(vm)), ..line("rule.left", &r) }.field("why", why.clone()), Outcome::Failed).await;
                ended(false, format!("Not done with {called}: {why}"))
            }
        }
    }

    /// From when it counts against what others say of the same machine; nothing if they said something later.
    fn when_it_counts(&self, uid: &str, h: &Heard) -> Option<u64> {
        let hand = self.actions_done().ok()?.hands.get(uid).copied();
        let at = match hand {
            Some(t) if t < h.at => h.at,
            // What that person did is what happened.
            Some(t) if t <= h.began && h.vm.as_ref().is_some_and(|v| v.uid == uid) => t + 1,
            Some(_) => return None,
            None => h.at,
        };
        let mut newest = self.actions.newest.lock().unwrap();
        if newest.get(uid).is_some_and(|n| *n > at) {
            return None;
        }
        newest.insert(uid.into(), at);
        Some(at)
    }

    async fn snapshot_by(self: &Arc<Self>, tasks: &Arc<Tasks>, (id, r): (&str, &Rule), e: &Entry, uid: &str, rights: &Rights, h: &Heard) -> End {
        let vm = e.vm();
        if !rights.may(VmSnapshot, What::Machine(vm.id)) {
            return End::Not("whoever made the rule may not take snapshots of it any more".into());
        }
        if e.ha.is_marked() || vm.template {
            return End::Not(if vm.template { "it is a template now" } else { PROTECTED }.into());
        }
        let _one = self.actions.ears.snapshots.lock().await;
        let mine = match self.actions_seen() {
            Ok(s) => s.past.get(id).map(|p| p.snapshots.clone()).unwrap_or_default(),
            Err(e) => return End::Not(format!("{e:#}")),
        };
        let mut there: Vec<(String, String)> = vec![];
        for (of, name) in mine {
            let Some(e) = self.entry_of(&of) else { continue };
            match self.snapshots(e.vm().id).await {
                Ok(all) if all.iter().all(|s| s.name != name) => {}
                // One that cannot be looked at still counts.
                _ => there.push((of, name)),
            }
        }
        if there.len() >= SNAPSHOTS {
            let why = format!("It has already taken {SNAPSHOTS} snapshots that are still there, and it deletes none, so it paused itself");
            return match self.halt(tasks, id, &why).await {
                Ok(()) => End::Not(why),
                Err(e) => End::Not(format!("{e:#}")),
            };
        }
        let when = jiff::Timestamp::from_second(h.noted as i64).map(|t| t.strftime("%Y%m%d-%H%M%S").to_string()).unwrap_or_default();
        let taken: BTreeSet<String> = match self.snapshots(vm.id).await {
            Ok(all) => all.into_iter().map(|s| s.name).collect(),
            Err(e) => return End::Not(e.message),
        };
        // Two things may happen in the same second.
        let name = format!("rule-{when}-{}", id.get(..4).unwrap_or(id));
        let name = (2..).map(|n| format!("{name}-{n}")).find(|n| !taken.contains(n)).filter(|_| taken.contains(&name)).unwrap_or(name);
        there.push((uid.into(), name.clone()));
        // Before it is there: one more that is not does no harm.
        if let Err(e) = self.change_seen(|s| s.past.entry(id.into()).or_default().snapshots = there) {
            return End::Not(format!("{e:#}"));
        }
        let entry = tasks.audit.begin(Draft { vm: Some(tasks.audit.machine(vm.id)), ..line("rule.snapshot", r) }.field("name", name.clone()), false).await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (this, of) = (self.clone(), vm.id);
        let work = async move {
            let r = this.snapshot_create(of, &name).await;
            let _ = tx.send(r.as_ref().map(|_| ()).map_err(|e| e.message.clone()));
            r
        };
        Doing::new(Actor::System, None, Some(entry)).run(async { tasks.spawn_by(Some(By::Reaction), "create snapshot", Some(vm.id), "oxhive", work) }).await;
        match rx.await {
            Ok(Ok(())) => End::Done,
            Ok(Err(why)) => End::Not(why),
            Err(_) => End::Not("it failed halfway".into()),
        }
    }

    async fn tell_of(&self, tasks: &Arc<Tasks>, r: &Rule, all: &[Heard], more: u64) -> Ended {
        let zone = Zone::named(&r.zone).ok();
        let rest = all.len().saturating_sub(LINES) + more as usize;
        let mut text = String::new();
        for h in all.iter().take(LINES) {
            let when = zone.as_ref().map(|z| z.words(h.at)).unwrap_or_default();
            let why = h.why.as_ref().map(|w| format!(" {w}")).unwrap_or_default();
            text += &format!("{when}: {}.{why}\n", h.words());
        }
        let mut text: String = text.chars().take(3800).collect();
        if rest > 0 {
            text += &format!("And {rest} more.\n");
        }
        let count = all.len() - 1 + more as usize;
        let title = format!("{}: {}{}", r.name, all[0].words(), if count > 0 { format!(" and {count} more") } else { String::new() });
        self.send(tasks, r, &title, text.trim_end()).await
    }

    async fn send(&self, tasks: &Arc<Tasks>, r: &Rule, title: &str, text: &str) -> Ended {
        let to = r.then.as_ref().and_then(|t| t.destination.clone()).unwrap_or_default();
        let people = self.people_of(&Rules { known: [(String::new(), r.clone())].into(), ..Default::default() });
        let mut sent = Err((false, "whoever made the rule may not use that destination any more".to_string()));
        if r.rights(&people).is_some_and(|x| self.may_tell(x, &to)) {
            let title: String = title.chars().filter(|c| !c.is_control()).take(200).collect();
            for turn in 0..3 {
                if turn > 0 {
                    tokio::time::sleep(self.pace().look).await;
                }
                sent = watch::tell(&self.data, &to, &title, text).await;
                // Only what surely did not arrive is sent again.
                if !matches!(sent, Err((true, _))) {
                    break;
                }
            }
        }
        let draft = line("rule.tell", r).field("to", to.clone());
        match sent {
            Ok(()) => {
                tasks.audit.event(draft, Outcome::Ok).await;
                ended(true, format!("{to} was told"))
            }
            Err((_, why)) => {
                tasks.audit.event(draft.field("why", clean(&why)), Outcome::Failed).await;
                ended(false, format!("{to} was not told: {why}"))
            }
        }
    }

    /// Only a message that says that it is a test: nothing is done to a machine.
    pub async fn try_action(&self, id: &str, who: &Asker<'_>, tasks: &Arc<Tasks>) -> Result<String> {
        require_here(who)?;
        let r = self.action_rules()?.get(id).filter(|r| self.may_touch(r, who)).cloned().ok_or_else(|| Error::not_found("That rule does not exist"))?;
        if r.then.as_ref().is_none_or(|t| t.what != Deed::Tell) {
            return Err(Error::bad("Only a rule that sends a message can be tried: the others would touch a machine"));
        }
        self.change_seen(|s| s.past.entry(id.into()).or_default().count(BTreeSet::new(), now()))?.map_err(|_| Error::conflict("It has already sent too many messages in an hour"))?;
        let end = self.send(tasks, &r, &format!("{}: this is a test", r.name), &format!("Somebody tried the rule {}. Nothing has happened.", r.name)).await;
        if end.ok { Ok(end.words) } else { Err(Error { status: axum::http::StatusCode::BAD_GATEWAY, message: end.words }) }
    }

    /// What was being done when this node ended.
    pub(super) async fn tell_lost_reactions(&self, tasks: &Tasks) -> anyhow::Result<()> {
        if !self.data.join(SEEN).exists() {
            return Ok(());
        }
        let rules = self.action_rules()?;
        let lost = self.change_seen(|s| {
            let mut lost = vec![];
            for (id, p) in &mut s.past {
                for t in p.times.iter_mut().filter(|t| t.end.is_none()) {
                    t.end = Some(ended(false, CUT));
                    lost.extend(rules.get(id).cloned());
                }
            }
            lost
        })?;
        for r in lost {
            tasks.audit.event(line("rule.missed", &r).field("why", CUT), Outcome::Failed).await;
        }
        Ok(())
    }

    /// One turn of the loop. What goes wrong here does not stop what is done at an hour.
    pub(super) async fn look_and_react(self: &Arc<Self>, tasks: &Arc<Tasks>, emptying: &Emptying) {
        let now = now();
        let looked = self.look_around(&tasks.audit, now).await;
        let wrong = match self.react(tasks, emptying, now).await {
            Err(e) => Some(format!("{e:#}")),
            Ok(_) => looked.err().map(|e| format!("{e:#}")),
        };
        let before = std::mem::replace(&mut *self.actions.ears.wrong.lock().unwrap(), wrong.clone());
        if wrong != before {
            eprintln!("Rules that wait for something: {}", wrong.as_deref().unwrap_or("everything is fine again"));
        }
    }

    pub(super) fn deaf(&self) -> Option<String> {
        self.actions.ears.wrong.lock().unwrap().clone()
    }

    // ---- What people do with them ----

    pub(super) fn reaction_from(&self, n: &NewAction, name: &str, who: &Asker) -> Result<Rule> {
        let (Some((event, how)), Some(new)) = (n.when.event(), &n.then) else {
            return Err(Error::bad("What waits for something to happen needs an event and what to do then, and the rest needs an hour"));
        };
        if !event.hows().contains(&how) {
            return Err(Error::bad("That does not happen in that way"));
        }
        if n.cut_minutes.is_some() {
            return Err(Error::bad("Only a rule with an hour can cut the power"));
        }
        // Anybody can cause some of these from outside.
        if event.source() == Source::Record && new.what != Deed::Tell {
            return Err(Error::bad("Something of the audit log can only send a message, and never touches a machine"));
        }
        if (new.what == Deed::Tell) != new.destination.is_some() || new.what == Deed::Tell && new.machine.is_some() {
            return Err(Error::bad("A message needs a destination, and the rest needs a machine"));
        }
        let may = |id: u32| match new.what {
            Deed::Tell => true,
            Deed::Snapshot => who.rights.may(VmSnapshot, What::Machine(id)),
            _ => handles(who.rights, id),
        };
        let machine = |id: u32, touched: bool| {
            if oxhive_box::proto::is_box(id) {
                return Err(Error::bad(format!("{id} is a container, and rules do not reach those yet: neither what happens to one, also in the alerts, nor doing something to it")));
            }
            let e = self.entry(id).ok().filter(|_| who.rights.sees(id)).ok_or_else(|| Error::not_found(format!("Machine {id} does not exist")))?;
            let vm = e.vm();
            if touched && !may(id) {
                return Err(forbidden(&format!("You may not do that to machine {id}")));
            }
            if e.ha.is_marked() || vm.template {
                return Err(Error::conflict(format!("Machine {id} cannot be here: {}", if vm.template { "it is a template" } else { PROTECTED })));
            }
            let uid = self.identify(&e).ok_or_else(|| Error::conflict(format!("Something else is being done with machine {id}: try again when it ends")))?;
            Ok(One { uid, id, name: vm.settings.name })
        };
        let over_itself = new.what != Deed::Tell && new.machine.is_none();
        let on = match (&n.on.machines, &n.on.tag, n.on.all) {
            (None, None, true) => Target::All,
            (None, Some(t), false) if crate::model::is_tag(t) => Target::Tag(t.clone()),
            (Some(ids), None, false) if (1..=MOST_MACHINES).contains(&ids.len()) => {
                Target::Machines(ids.iter().map(|id| machine(*id, over_itself).map(|o| (o.uid, Known { id: o.id, name: o.name }))).collect::<Result<_>>()?)
            }
            _ => return Err(Error::bad(format!("Choose from 1 to {MOST_MACHINES} machines, a tag or all of them"))),
        };
        if !event.is_of_a_machine() {
            if on != Target::All {
                return Err(Error::bad("That is not of a machine, so there is none to choose"));
            }
            if over_itself {
                return Err(Error::bad("That is not of a machine: choose the one to act on"));
            }
            if !(if event.source() == Source::Record { who.rights.rules() } else { who.rights.everywhere() }) {
                return Err(forbidden("You may not see that of this node"));
            }
        }
        if over_itself && (matches!((event, how), (Happening::Deleted | Happening::Moved, How::Ok))) {
            return Err(Error::bad("That machine is not here any more when it happens: choose another one"));
        }
        if let Some(to) = &new.destination && !self.may_tell(who.rights, to) {
            return Err(forbidden("An administrator has to let everybody use that destination first"));
        }
        let then = Then { what: new.what, on: new.machine.map(|id| machine(id, true)).transpose()?, destination: new.destination.clone(), reason: new.reason && new.what == Deed::Tell };
        Ok(Rule { name: name.into(), owner: Some(who.name.into()), on, when: n.when.clone(), zone: n.zone.clone(), cut_minutes: None, paused: false, skip: None, then: Some(then) })
    }

    // ---- What is shown ----

    /// Those whose events reach it now.
    pub(super) fn followed(&self, on: &Target, rights: &Rights) -> Vec<Vm> {
        let all = self.entries().into_iter().filter(|e| !e.ha.is_marked()).filter_map(|e| self.as_it_is(e.vm().id).filter(|b| covers(on, Some(b)) && rights.sees(b.seat.id)).map(|_| e.vm()));
        let mut all: Vec<Vm> = all.filter(|v| !v.template).collect();
        all.sort_by_key(|v| v.id);
        all
    }

    fn reaction_words(&self, r: &Rule, then: &Then) -> String {
        let name = |uid: &str, name: &str| self.entry_of(uid).map_or_else(|| name.to_string(), |e| e.vm().settings.name);
        let of = match &r.on {
            Target::Machines(all) => match all.first_key_value() {
                Some((uid, k)) if all.len() == 1 => name(uid, &k.name),
                _ => format!("one of {} machines", all.len()),
            },
            Target::Tag(t) => format!("a machine with the tag {t}"),
            Target::All => "a machine".into(),
        };
        let what = r.when.event().map(|(e, h)| e.words(h, &of)).unwrap_or_default();
        let on = then.on.as_ref().map_or("it".into(), |o| name(&o.uid, &o.name));
        let deed = match then.what {
            Deed::Start => format!("start {on}"),
            Deed::Stop => format!("shut down {on}"),
            Deed::Restart => format!("restart {on}"),
            Deed::Snapshot => format!("take a snapshot of {on}"),
            Deed::Tell => format!("tell {}", then.destination.as_deref().unwrap_or("nobody")),
        };
        format!("When {what}, {deed}")
    }

    pub(super) fn show_reaction(&self, out: &mut Value, (id, r): (&str, &Rule), then: &Then, seen: &Seen, who: &Asker, zone: Option<&Zone>) {
        let on = then.on.as_ref().map(|o| match self.entry_of(&o.uid) {
            Some(e) => json!({ "id": e.vm().id, "name": e.vm().settings.name, "here": true }),
            None => json!({ "id": o.id, "name": o.name, "here": false }),
        });
        let past = seen.past.get(id);
        let shown = |t: &&Time| t.vm.as_ref().is_none_or(|v| match self.entry_of(&v.uid) {
            Some(e) => who.rights.sees(e.vm().id),
            None => who.rights.rules() || r.owner.as_deref() == Some(who.name),
        });
        let times: Vec<Value> = past.iter().flat_map(|p| p.times.iter().rev()).filter(shown)
            .map(|t| json!({ "at": t.at, "text": zone.map(|z| z.words(t.at)), "words": t.words, "ok": t.end.as_ref().map(|e| e.ok), "end": t.end.as_ref().map(|e| &e.words) })).collect();
        out["words"] = self.reaction_words(r, then).into();
        out["then"] = json!({ "what": then.what, "machine": on, "destination": then.destination, "reason": then.reason });
        out["times"] = times.into();
        out["halted"] = json!(past.and_then(|p| p.halted.as_ref()));
        out["doing"] = past.is_some_and(|p| p.times.iter().any(|t| t.end.is_none())).into();
    }

    pub(super) fn preview_reaction(&self, r: &Rule, who: &Asker, tasks: &Tasks) -> Value {
        let machines: Vec<Value> = self.followed(&r.on, who.rights).iter().map(|v| json!({ "id": v.id, "name": v.settings.name })).collect();
        let (event, how) = r.when.event().expect("it was just checked");
        // Of the machines that are made the number is not kept, and the rest is not a task.
        let would = (event.source() == Source::Task && !event.makes_one()).then(|| {
            let is = |t: &Task| Happening::of_task(&t.action) == Some(event) && !Happening::is_not_known(t) && t.by != Some(By::Reaction) && t.state == if how == How::Ok { TaskState::Ok } else { TaskState::Error };
            tasks.list().iter().filter(|t| is(t) && tasks.is_of_now(t) != Some(false)).filter_map(|t| self.as_it_is(t.vm?)).filter(|b| covers(&r.on, Some(b)) && who.rights.sees(b.seat.id)).count()
        });
        let of_machine = event.is_of_a_machine();
        json!({ "words": r.then.as_ref().map(|t| self.reaction_words(r, t)), "next": [], "machines": if of_machine { machines } else { vec![] }, "left": [], "against": [], "would": would, "of_machine": of_machine })
    }

    pub(super) fn notice_of(&self, id: &str, r: &Rule, t: Option<&Track>, seen: &Seen, people: &People) -> Option<String> {
        if r.then.is_none() {
            return r.notice(t, people);
        }
        let past = seen.past.get(id);
        if let Some(why) = past.and_then(|p| p.halted.clone()) {
            return Some(why);
        }
        if r.paused {
            return None;
        }
        r.stopped(people).or_else(|| {
            let last = past?.times.iter().rev().find(|t| t.end.is_some())?;
            let end = last.end.as_ref().filter(|e| !e.ok)?;
            let when = Zone::named(&r.zone).map(|z| z.words(last.at)).unwrap_or_default();
            Some(format!("{when}, {}. {}", last.words, end.words))
        })
    }

    /// The rules over this machine that stay here if it goes to another node.
    pub(super) fn reactions_lost(&self, rules: &Rules, uid: &str, vm: &Vm, people: &People) -> Vec<String> {
        let one = |r: &Rule| matches!(&r.on, Target::Machines(all) if all.contains_key(uid)) || matches!(&r.on, Target::Tag(t) if vm.settings.tags.contains(t)) || r.then.as_ref().is_some_and(|t| t.on.as_ref().is_some_and(|o| o.uid == uid));
        let works = |r: &&Rule| !r.paused && r.stopped(people).is_none() && one(r);
        rules.values().filter(works).filter_map(|r| Some(format!("This rule stays here and stops working for it: {}. Rules that wait for something to happen only see their own node", self.reaction_words(r, r.then.as_ref()?)))).collect()
    }

}

/// Whether what happens to that machine, or to none, is of the rule.
fn covers(on: &Target, of: Option<&Begun>) -> bool {
    match (on, of) {
        (Target::All, _) => true,
        (Target::Machines(all), Some(b)) => all.contains_key(&b.seat.uid),
        (Target::Tag(t), Some(b)) => b.tags.contains(t),
        (_, None) => false,
    }
}

fn line(action: &str, r: &Rule) -> Draft {
    Draft::new(action, Actor::System).field("rule", r.name.clone()).field("owner", r.owner.clone().unwrap_or("nobody".into()))
}
