//! The life of an alert: it lasts, it is told once when it starts and once when it ends.
//!
//! Pure logic over a clock given from outside. Everything it must remember is one document,
//! saved whole, so that an alert and the messages about it can never disagree after a crash.

use crate::INTERVAL;
use crate::added::Destination;
use crate::config::Config;
use crate::rules::{self, Memory, Rule, covers};
use crate::source::{Observation, SourceState, Task};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Alerts that start or end within these seconds travel in the same message.
const GROUP: u64 = 30;
const HISTORY: usize = 100;
/// Messages waiting for a destination; beyond that, the oldest is dropped.
const QUEUE: usize = 200;
const GIVE_UP: u64 = 3 * 86400;
const MAX_WAIT: u64 = 3600;
pub const MAX_SILENCE: u64 = 30 * 86400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub key: String,
    pub rule: Rule,
    pub title: String,
    pub detail: String,
    pub critical: bool,
    /// First seen (Unix seconds).
    pub since: u64,
    /// Since when it is an alert; until then it is only a suspicion.
    pub fired: Option<u64>,
    pub ended: Option<u64>,
    /// Seconds seen as a problem, not counting the time nobody was looking.
    held: u64,
    /// Seconds seen without the problem.
    clear: Option<u64>,
    /// Told to somebody, who must also be told when it ends.
    notified: bool,
    /// Its data is missing: this is the last thing known.
    pub stale: bool,
    pub acceptable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Silence {
    pub id: u64,
    /// `rule` or `rule:subject`.
    pub target: String,
    pub until: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub key: String,
    /// `started` or `ended`.
    pub status: String,
    pub severity: String,
    pub title: String,
    pub detail: String,
    pub started: u64,
    pub ended: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// The same in every attempt, so that a receiver can discard repeats.
    pub id: String,
    pub at: u64,
    pub node: String,
    pub test: bool,
    pub alerts: Vec<Event>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub destination: String,
    pub message: Message,
    attempts: u32,
    next: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Delivery {
    pub sent: u64,
    /// Given up, or pushed out of a full queue.
    pub dropped: u64,
    pub last_sent: Option<u64>,
    /// Cleared by the next success.
    pub error: Option<String>,
    pub error_at: Option<u64>,
}

pub struct Failure {
    pub text: String,
    /// The receiver understood and refused: insisting for days is useless.
    pub refused: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    alerts: BTreeMap<String, Alert>,
    history: VecDeque<Alert>,
    silences: Vec<Silence>,
    outbox: Vec<Event>,
    outbox_since: u64,
    queue: Vec<Item>,
    deliveries: BTreeMap<String, Delivery>,
    memory: Memory,
    next_silence: u64,
    /// Finished tasks still in the log that were already counted; `None` before the first look.
    counted: Option<BTreeSet<(u64, u64)>>,
    tasks_ok: u64,
    tasks_failed: u64,
}

pub struct Engine {
    pub config: Config,
    /// A supervisor started us, so it must be there.
    pub supervised: bool,
    state: State,
    last_tick: Option<u64>,
    /// Where the destinations are written down, to tell whoever wants to add one.
    pub config_file: String,
    /// Shown with the alerts: what the administrator must know about the watch itself.
    pub notes: Vec<String>,
}

fn event(a: &Alert) -> Event {
    Event {
        key: a.key.clone(),
        status: if a.ended.is_some() { "ended" } else { "started" }.into(),
        severity: if a.critical { "critical" } else { "warning" }.into(),
        title: a.title.clone(),
        detail: a.detail.clone(),
        started: a.since,
        ended: a.ended,
    }
}

impl State {
    fn end(&mut self, key: &str, now: u64, detail: Option<String>) {
        let Some(mut a) = self.alerts.remove(key) else { return };
        if a.fired.is_none() {
            return;
        }
        (a.ended, a.stale) = (Some(now), false);
        if let Some(d) = detail {
            a.detail = d;
        }
        if a.notified {
            let before = self.outbox.len();
            self.outbox.retain(|e| e.key != a.key || e.status != "started");
            // If its start has not left yet, nobody needs to know about either.
            if self.outbox.len() == before {
                self.push(event(&a), now);
            }
        }
        self.history.push_front(a);
        self.history.truncate(HISTORY);
    }

    fn push(&mut self, e: Event, now: u64) {
        if self.outbox.is_empty() {
            self.outbox_since = now;
        }
        self.outbox.push(e);
    }

    fn enqueue(&mut self, destination: &str, message: Message) {
        if self.queue.iter().filter(|i| i.destination == destination).count() >= QUEUE
            && let Some(i) = self.queue.iter().position(|i| i.destination == destination)
        {
            self.queue.remove(i);
            self.deliveries.entry(destination.into()).or_default().dropped += 1;
        }
        self.queue.push(Item { destination: destination.into(), message, attempts: 0, next: 0 });
    }

    fn count(&mut self, tasks: &[Task]) {
        let done: BTreeSet<_> = tasks.iter().filter(|t| t.ok.is_some()).map(|t| (t.id, t.started)).collect();
        if let Some(before) = &self.counted {
            for t in tasks.iter().filter(|t| !before.contains(&(t.id, t.started))) {
                match t.ok {
                    Some(true) => self.tasks_ok += 1,
                    Some(false) => self.tasks_failed += 1,
                    None => {}
                }
            }
        }
        self.counted = Some(done);
    }
}

impl Engine {
    pub fn new(config: Config, supervised: bool) -> Self {
        Self { config, supervised, state: State::default(), last_tick: None, config_file: String::new(), notes: vec![] }
    }

    pub fn restore(&mut self, saved: &[u8]) -> serde_json::Result<()> {
        let mut state: State = serde_json::from_slice(saved)?;
        let names = self.destinations();
        state.queue.retain(|i| names.contains(&i.destination));
        state.deliveries.retain(|n, _| names.contains(n));
        self.state = state;
        Ok(())
    }

    pub fn save(&self) -> Vec<u8> {
        serde_json::to_vec(&self.state).expect("the state is always serialisable")
    }

    pub fn destinations(&self) -> Vec<String> {
        self.config.webhooks.iter().map(|w| w.name.clone()).chain(self.config.email.iter().map(|e| e.name.clone())).collect()
    }

    pub fn add(&mut self, d: Destination) {
        match d {
            Destination::Webhook(w) => self.config.webhooks.push(w),
            Destination::Email(e) => self.config.email.push(e),
        }
    }

    /// Those added from the page.
    pub fn added(&self) -> Vec<Destination> {
        let hooks = self.config.webhooks.iter().filter(|w| w.page).cloned().map(Destination::Webhook);
        hooks.chain(self.config.email.iter().filter(|e| e.page).cloned().map(Destination::Email)).collect()
    }

    /// With what was waiting for it.
    pub fn remove(&mut self, name: &str) {
        self.config.webhooks.retain(|w| !w.page || w.name != name);
        self.config.email.retain(|e| !e.page || e.name != name);
        self.state.queue.retain(|i| i.destination != name);
        self.state.deliveries.remove(name);
    }

    pub fn tick(&mut self, obs: &Observation) {
        let now = obs.at;
        // Time nobody was looking (asleep, closed, clock corrected) does not count as lasting.
        let dt = self.last_tick.map_or(0, |t| now.saturating_sub(t).min(2 * INTERVAL));
        self.last_tick = Some(now);
        let s = &mut self.state;
        if let Some(feed) = obs.vm.ok() {
            s.count(&feed.tasks);
        }
        let active: BTreeSet<String> = s.alerts.values().filter(|a| a.fired.is_some()).map(|a| a.key.clone()).collect();
        let mut found = rules::evaluate(&self.config.rules, &mut s.memory, self.supervised, obs, &active);
        let disabled = &self.config.rules.disabled;
        found.problems.retain(|p| !disabled.iter().any(|d| covers(d, &rules::key(p.rule, &p.subject))));

        let mut present = BTreeSet::new();
        for p in found.problems {
            let (key, spec) = (rules::key(p.rule, &p.subject), p.rule.spec());
            let known = s.alerts.contains_key(&key);
            let a = s.alerts.entry(key.clone()).or_insert_with(|| Alert {
                key: key.clone(), rule: p.rule, title: String::new(), detail: String::new(), critical: spec.critical,
                since: now, fired: None, ended: None, held: 0, clear: None, notified: false, stale: false, acceptable: false,
            });
            a.critical = spec.critical || found.critical.contains(&key);
            a.held += if known { dt } else { 0 };
            (a.title, a.detail, a.acceptable, a.clear, a.stale) = (p.title, p.detail, p.acceptable, None, false);
            if a.fired.is_none() && a.held >= spec.hold {
                a.fired = Some(now);
            }
            present.insert(key);
        }
        for key in s.alerts.keys().filter(|k| !present.contains(*k)).cloned().collect::<Vec<_>>() {
            let a = s.alerts.get_mut(&key).expect("listed above");
            let off = disabled.iter().any(|d| covers(d, &key));
            if !off && (!found.known.contains(&a.rule) || found.unknown.contains(&key)) {
                a.stale = true;
                continue;
            }
            a.stale = false;
            let clear = a.clear.map_or(0, |c| c + dt);
            a.clear = Some(clear);
            if off || a.fired.is_none() || clear >= a.rule.spec().clear {
                s.end(&key, now, None);
            }
        }
        self.notify(now);
    }

    fn notify(&mut self, now: u64) {
        let names = self.destinations();
        let s = &mut self.state;
        s.silences.retain(|x| x.until > now);
        // Without anybody to tell, it stays pending in case a destination is added.
        if !names.is_empty() {
            let silences = &s.silences;
            let mut started = vec![];
            for a in s.alerts.values_mut().filter(|a| a.fired.is_some() && !a.notified) {
                if !silences.iter().any(|x| covers(&x.target, &a.key)) {
                    a.notified = true;
                    started.push(event(a));
                }
            }
            started.into_iter().for_each(|e| s.push(e, now));
        }
        let waited = now.checked_sub(s.outbox_since).is_none_or(|w| w >= GROUP);
        if !s.outbox.is_empty() && waited {
            let alerts = std::mem::take(&mut s.outbox);
            let Ok(id) = crate::random_hex(12) else {
                s.outbox = alerts;
                return;
            };
            let message = Message { id, at: now, node: s.memory.hostname.clone(), test: false, alerts };
            names.iter().for_each(|n| s.enqueue(n, message.clone()));
        }
    }

    // ---- Deliveries, in order for each destination ----

    /// The oldest message for `destination`, if it is time to try it.
    pub fn next(&self, destination: &str, now: u64) -> Option<Item> {
        let item = self.state.queue.iter().find(|i| i.destination == destination)?;
        // The second case is a clock that went back.
        (item.next <= now || item.next > now + 2 * MAX_WAIT).then(|| item.clone())
    }

    /// `noise`, from 0 to 1, spreads the retries of several nodes.
    pub fn delivered(&mut self, destination: &str, id: &str, result: Result<(), Failure>, now: u64, noise: f64) {
        let s = &mut self.state;
        let Some(at) = s.queue.iter().position(|i| i.destination == destination && i.message.id == id) else { return };
        let stats = s.deliveries.entry(destination.into()).or_default();
        match result {
            Ok(()) => {
                s.queue.remove(at);
                stats.sent += 1;
                (stats.last_sent, stats.error, stats.error_at) = (Some(now), None, None);
            }
            Err(f) => {
                let item = &mut s.queue[at];
                item.attempts += 1;
                let wait = (10u64 << (item.attempts - 1).min(9)).min(MAX_WAIT);
                item.next = now + wait + (wait as f64 * 0.2 * noise) as u64;
                (stats.error, stats.error_at) = (Some(f.text), Some(now));
                if (f.refused && item.attempts >= 8) || item.message.at + GIVE_UP < now || item.message.test && item.attempts >= 3 {
                    s.queue.remove(at);
                    stats.dropped += 1;
                }
            }
        }
    }

    // ---- What a person can do ----

    pub fn silence(&mut self, target: &str, minutes: u64, reason: &str, now: u64) -> Result<u64, String> {
        if Rule::of(target).is_none() || target.len() > 100 {
            return Err("Unknown rule".into());
        }
        if minutes == 0 || minutes * 60 > MAX_SILENCE {
            return Err("A silence lasts from 1 minute to 30 days".into());
        }
        let reason: String = reason.trim().chars().filter(|c| !c.is_control()).take(200).collect();
        let s = &mut self.state;
        s.next_silence += 1;
        // One per target: the new one replaces the previous one.
        s.silences.retain(|x| x.target != target);
        s.silences.push(Silence { id: s.next_silence, target: target.into(), until: now + minutes * 60, reason });
        Ok(s.next_silence)
    }

    pub fn unsilence(&mut self, id: u64) -> bool {
        let before = self.state.silences.len();
        self.state.silences.retain(|x| x.id != id);
        self.state.silences.len() < before
    }

    /// Ends the alert of a machine or a container that is meant to be stopped, or of a lack of memory that somebody has seen.
    pub fn accept(&mut self, key: &str, now: u64) -> Result<(), String> {
        let of = |rule: &str| key.strip_prefix(rule)?.strip_prefix(':')?.parse::<u32>().ok();
        let (memory, machine, container) = (of("vm_memory"), of("vm_stopped"), of("container_stopped"));
        let (Some(id), Some(a)) = (memory.or(machine).or(container), self.state.alerts.get(key)) else { return Err("There is no such alert, or it cannot be accepted".into()) };
        if !a.acceptable {
            return Err(if container.is_none() { "The machine is halted, not stopped: it needs attention" } else { "The container is not simply stopped: it needs attention. Stop it if it is not meant to run" }.into());
        }
        let why = if memory.is_some() {
            self.state.memory.accept_memory(id);
            "Accepted: somebody has seen it."
        } else if machine.is_some() {
            self.state.memory.accept_stop(id);
            "Accepted: the machine is meant to be stopped."
        } else {
            self.state.memory.accept_box(id);
            "Accepted: the container is meant to be stopped."
        };
        self.state.end(key, now, Some(why.into()));
        Ok(())
    }

    pub fn test(&mut self, destination: &str, now: u64) -> Result<(), String> {
        if !self.destinations().iter().any(|d| d == destination) {
            return Err("There is no such destination".into());
        }
        let id = crate::random_hex(12).map_err(|e| e.to_string())?;
        let alert = Event {
            key: "test".into(), status: "started".into(), severity: "warning".into(), title: "Test message".into(),
            detail: "If you can read this, alerts reach this destination. Nothing is wrong.".into(), started: now, ended: None,
        };
        let message = Message { id, at: now, node: self.state.memory.hostname.clone(), test: true, alerts: vec![alert] };
        self.state.enqueue(destination, message);
        Ok(())
    }

    /// Something to tell that is not an alert: it goes to every destination, or only to `one`, and it does not end.
    pub fn notice(&mut self, one: Option<&str>, title: &str, text: &str, now: u64) -> Result<(), String> {
        let fits = |s: &str, most: usize| !s.trim().is_empty() && s.chars().count() <= most && !s.chars().any(|c| c.is_control() && c != '\n');
        if !fits(title, 200) || title.contains('\n') || !fits(text, 4000) {
            return Err("A notice needs a title of a line and a text, of at most 200 and 4000 letters".into());
        }
        let mut all = self.destinations();
        all.retain(|d| one.is_none_or(|one| one == d));
        if all.is_empty() {
            return Err("There is nobody to tell: no destination is configured".into());
        }
        let id = crate::random_hex(12).map_err(|e| e.to_string())?;
        let e = Event { key: "notice".into(), status: "notice".into(), severity: "note".into(), title: title.into(), detail: text.into(), started: now, ended: None };
        let message = Message { id, at: now, node: self.state.memory.hostname.clone(), test: false, alerts: vec![e] };
        all.iter().for_each(|d| self.state.enqueue(d, message.clone()));
        Ok(())
    }

    // ---- What is shown ----

    /// Alerts under way, without mere suspicions.
    pub fn firing(&self) -> impl Iterator<Item = &Alert> {
        self.state.alerts.values().filter(|a| a.fired.is_some())
    }

    pub fn tasks(&self) -> (u64, u64) {
        (self.state.tasks_ok, self.state.tasks_failed)
    }

    pub fn delivery(&self, destination: &str) -> (Delivery, usize) {
        let queued = self.state.queue.iter().filter(|i| i.destination == destination).count();
        (self.state.deliveries.get(destination).cloned().unwrap_or_default(), queued)
    }

    pub fn view(&self, checked: Option<u64>, sources: &[SourceState], backups_scheduled: Option<bool>, now: u64) -> Value {
        let silenced = |a: &Alert| self.state.silences.iter().find(|x| x.until > now && covers(&x.target, &a.key)).map(|x| x.until);
        let alerts: Vec<Value> = self
            .firing()
            .map(|a| {
                json!({ "key": a.key, "title": a.title, "detail": a.detail, "critical": a.critical, "since": a.since, "stale": a.stale,
                    "silenced_until": silenced(a), "acceptable": a.acceptable })
            })
            .collect();
        let ended: Vec<Value> =
            self.state.history.iter().map(|a| json!({ "key": a.key, "title": a.title, "since": a.since, "ended": a.ended })).collect();
        let hooks = self.config.webhooks.iter().map(|w| (&w.name, w.chat.as_ref().map_or("Webhook", |c| c.service.label()), w.host(), w.page));
        let mail = self.config.email.iter().map(|e| (&e.name, "E-mail", e.to.join(", "), e.page));
        let destinations: Vec<Value> = hooks
            .chain(mail)
            .map(|(name, kind, target, page)| {
                let (d, queued) = self.delivery(name);
                json!({ "name": name, "kind": kind, "target": target, "page": page, "queued": queued, "last_sent": d.last_sent, "error": d.error, "error_at": d.error_at, "dropped": d.dropped })
            })
            .collect();
        let rules: Vec<Value> = Rule::ALL
            .iter()
            .map(|r| r.spec())
            .map(|s| json!({ "name": s.name, "label": s.label, "disabled": self.config.rules.disabled.iter().any(|d| d == s.name) }))
            .collect();
        json!({
            "checked": checked, "sources": sources, "backups_scheduled": backups_scheduled, "notes": self.notes, "config_file": self.config_file, "from_page": true,
            "alerts": alerts, "ended": ended, "silences": self.state.silences, "destinations": destinations, "rules": rules,
        })
    }
}
