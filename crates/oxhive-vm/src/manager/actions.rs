//! Scheduled actions: rules that start, shut down and restart machines at an hour. The design is in
//! docs/SCHEDULE.md, and the dates come from `calendar.rs`. Those that wait for something to happen
//! are the same rules with another `when`: what is only theirs is in `actions/react.rs`.
//!
//! Each time is done at most once: that it was taken is on disk before anything is touched. If this
//! node ends in between, that time is lost and it is said. A rule only acts at its times, so what a
//! person does after one of them stays until the next.

use super::*;
use crate::join::Joined;
use crate::access::{Permission::VmPower, Rights, What};
use crate::audit::{Actor, Doing, Draft, Outcome};
use crate::auth::{Auth, Standing};
use crate::calendar::{Day, Days, Hour, Moment, Note, Plan, Zone};
use crate::tasks::{By, Tasks};
use crate::users::{Access, Role};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::OnceLock;

mod end;
mod events;
mod follow;
mod react;
pub use end::{EndView, Ending};
pub use events::{Happening, How};
pub(super) use follow::{Answer, Older, Parcel};

const RULES: &str = "actions.json";
const DONE: &str = "actions-done.json";
/// Past its time, something that happens at one moment is not done any more.
const LATE: u64 = 600;
/// A clock that goes back by more than this was wrong before.
const WRONG_CLOCK: u64 = 86400;
const MOST_RULES: usize = 200;
const MOST_MACHINES: usize = 500;
/// Between the two hours of a rule: a guest needs some time to shut down.
const APART: u32 = 15;
const DATES: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Start,
    Stop,
    Restart,
}
use Act::{Restart, Start, Stop};

impl Act {
    /// The same names as the buttons: `watch.rs` knows by them that a machine was asked to stop.
    fn task(self) -> &'static str {
        match self {
            Start => "start",
            Stop => "shut down",
            Restart => "restart",
        }
    }

    fn record(self) -> &'static str {
        match self {
            Start => "rule.start",
            Stop => "rule.stop",
            Restart => "rule.restart",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Start => "Starts",
            Stop => "Shuts down",
            Restart => "Restarts",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum When {
    /// On from one hour to another, which is of the next day if it is earlier.
    Between { days: Days, from: Hour, to: Hour },
    Every { act: Act, days: Days, at: Hour },
    Once { act: Act, date: Day, at: Hour },
    /// The machine has no more time: it is shut down, and stays off until it gets another date. Only the catalogue
    /// makes these, and they are of the project of the machine.
    End {
        date: Day,
        at: Hour,
        project: String,
        /// The card that it came from.
        offer: String,
        /// What its disks cost in a month, in words.
        #[serde(default)]
        space: Option<String>,
    },
    /// When something happens in this node. What is done then is in `then`.
    Event { event: Happening, how: How },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Event {
    act: Act,
    at: u64,
    note: Option<Note>,
}

impl When {
    fn plans(&self) -> Vec<(Act, Plan)> {
        match self {
            Self::Between { days, from, to } => {
                let off = if to < from { days.after() } else { days.clone() };
                // The one that shuts down goes first: with both at once, because the clock jumped over the time between them, there is nothing to start.
                vec![(Stop, Plan::Weekly(off, *to)), (Start, Plan::Weekly(days.clone(), *from))]
            }
            Self::Every { act, days, at } => vec![(*act, Plan::Weekly(days.clone(), *at))],
            Self::Once { act, date, at } => vec![(*act, Plan::Once(*date, *at))],
            Self::End { date, at, .. } => vec![(Stop, Plan::Once(*date, *at))],
            Self::Event { .. } => vec![],
        }
    }

    fn all(&self, f: impl Fn(&Plan) -> Option<Moment>) -> Vec<Event> {
        self.plans().into_iter().filter_map(|(act, p)| f(&p).map(|m| Event { act, at: m.at, note: m.note })).collect()
    }

    fn next(&self, z: &Zone, after: u64) -> Option<Event> {
        self.all(|p| p.next(z, after)).into_iter().min_by_key(|e| e.at)
    }

    fn last(&self, z: &Zone, until: u64) -> Option<Event> {
        // The first of two that are equal, as above.
        self.all(|p| p.last(z, until)).into_iter().rev().max_by_key(|e| e.at)
    }

    fn event(&self) -> Option<(Happening, How)> {
        if let Self::Event { event, how } = self { Some((*event, *how)) } else { None }
    }

    fn holds(&self) -> bool {
        matches!(self, Self::Between { .. } | Self::End { .. })
    }

    fn check(&self) -> Result<()> {
        if let Self::Between { from, to, .. } = self {
            let on = (to.minutes() + 1440 - from.minutes()) % 1440;
            if on < APART || 1440 - on < APART {
                return Err(Error::bad(format!("Leave at least {APART} minutes on and {APART} minutes off")));
            }
        }
        Ok(())
    }

    fn words(&self) -> String {
        match self {
            Self::Between { days, from, to } => format!("On {} at {from}, off at {to}{}", days.words(), if to < from { " the next day" } else { "" }),
            Self::Every { act, days, at } => format!("{} {} at {at}", act.words(), days.words()),
            Self::Once { act, date, at } => format!("{} once, on {} at {at}", act.words(), date.words()),
            Self::End { date, at, project, .. } => format!("The time that the project {project} has it ends on {} at {at}. It is shut down, and not deleted", date.words()),
            Self::Event { event, how } => format!("When {}", event.words(*how, "a machine")),
        }
    }
}

/// As it was seen the last time, for when it is not here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    id: u32,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Target {
    /// By the identity of each one: a number may be of another tomorrow.
    Machines(BTreeMap<String, Known>),
    /// Those that have it when the time comes.
    Tag(String),
    /// Whatever its owner may see: only for events, and the only one for those that are not of a machine.
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deed {
    Start,
    Stop,
    Restart,
    Snapshot,
    /// A message to one of the destinations of the alerts.
    Tell,
}

impl Deed {
    fn act(self) -> Option<Act> {
        match self {
            Self::Start => Some(Start),
            Self::Stop => Some(Stop),
            Self::Restart => Some(Restart),
            Self::Snapshot | Self::Tell => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    uid: String,
    id: u32,
    name: String,
}

/// What is done when it happens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Then {
    what: Deed,
    /// Without it, over the machine of the event.
    on: Option<One>,
    destination: Option<String>,
    /// Whether the message says why it failed, which may name paths and servers.
    reason: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    name: String,
    /// With whose permission. None once they are not a user any more.
    owner: Option<String>,
    on: Target,
    when: When,
    zone: String,
    /// After how many minutes the power is cut to a machine that does not shut down. Never, without it.
    cut_minutes: Option<u32>,
    paused: bool,
    /// The time that somebody said not to do.
    skip: Option<u64>,
    /// Only of those that wait for an event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    then: Option<Then>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Trouble {
    id: u32,
    name: String,
    why: String,
}

/// How the last time went.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Last {
    at: u64,
    act: Act,
    /// Why nothing was done.
    #[serde(default)]
    why: Option<String>,
    #[serde(default)]
    done: usize,
    /// They were already so, or a person decided something else later.
    #[serde(default)]
    left: usize,
    #[serde(default)]
    trouble: Vec<Trouble>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Track {
    /// Nothing up to this moment is done any more.
    taken: u64,
    /// The time that is being done now.
    #[serde(default)]
    doing: Option<(u64, Act)>,
    #[serde(default)]
    last: Option<Last>,
    /// The notice that somebody has seen.
    #[serde(default)]
    dismissed: Option<String>,
    /// It has reached some machine, for whoever has it now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    had: bool,
}

/// The last thing that a rule said about a machine.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Word {
    at: u64,
    act: Act,
    rule: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Done {
    rules: BTreeMap<String, Track>,
    words: BTreeMap<String, Word>,
    /// When a person last used the power of each machine.
    hands: BTreeMap<String, u64>,
    /// The machines that went to another node and whose rules are on their way.
    leaving: BTreeMap<String, follow::Leaving>,
    /// What was said while a machine came, still to be done.
    owed: Vec<follow::Owed>,
}

/// A rule of a later version may say something that would be ignored here, so it is not followed: it
/// stays as it is written, and does not stop the others.
#[derive(Clone, Debug, Default, PartialEq)]
struct Rules {
    known: BTreeMap<String, Rule>,
    strange: BTreeMap<String, Value>,
}

impl std::ops::Deref for Rules {
    type Target = BTreeMap<String, Rule>;

    fn deref(&self) -> &Self::Target {
        &self.known
    }
}

impl std::ops::DerefMut for Rules {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.known
    }
}

type People = BTreeMap<String, Standing>;
/// Whether this node is being emptied, or stays empty.
pub type Emptying = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

#[derive(Clone, Copy)]
struct Pace {
    /// For a guest to shut down.
    wait: Duration,
    /// For what holds a machine to end, and between two looks.
    patience: Duration,
    look: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self { wait: Duration::from_secs(600), patience: Duration::from_secs(900), look: Duration::from_secs(10) }
    }
}

pub(super) struct Actions {
    /// Held while the files are changed, and never while the users are asked.
    turn: Mutex<()>,
    people: OnceLock<Arc<Auth>>,
    /// The newest time that is being done to each machine: an older one lets go.
    newest: Mutex<HashMap<String, u64>>,
    /// The time that each rule has still to do to each machine.
    waiting: Mutex<HashMap<(String, String), u64>>,
    /// The rules that went with each machine that has gone.
    went: Mutex<HashMap<String, BTreeSet<String>>>,
    starts: tokio::sync::Semaphore,
    restarts: tokio::sync::Semaphore,
    /// Why nothing can be done at all.
    wrong: Mutex<Option<String>>,
    pace: OnceLock<Pace>,
    ears: react::Ears,
}

impl Default for Actions {
    fn default() -> Self {
        Self { turn: Default::default(), people: Default::default(), newest: Default::default(), waiting: Default::default(), went: Default::default(), starts: tokio::sync::Semaphore::new(1), restarts: tokio::sync::Semaphore::new(4), wrong: Default::default(), pace: Default::default(), ears: Default::default() }
    }
}

/// Whoever asks for the rules or to change them.
pub struct Asker<'a> {
    pub name: &'a str,
    pub rights: &'a Rights,
    /// They are here, at the browser: neither a token nor somebody from another node.
    pub here: bool,
}

/// One of the two.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    /// Numbers of the machines.
    machines: Option<BTreeSet<u32>>,
    /// Those that have the tag, or are of the project, when the time comes.
    tag: Option<String>,
    /// Any that whoever asks may see. Only for events, and the only one for those that are not of a machine.
    #[serde(default)]
    all: bool,
}

/// What is done when something happens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewThen {
    what: Deed,
    /// Number of the machine that it is done to; null for the one of the event.
    #[serde(default)]
    machine: Option<u32>,
    /// Name of the destination of the alerts that is told.
    #[serde(default)]
    destination: Option<String>,
    /// Whether the message says why it failed, which may name paths and servers.
    #[serde(default)]
    reason: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAction {
    name: String,
    on: Chosen,
    when: When,
    /// Name of the time zone, like `Europe/Madrid`.
    zone: String,
    /// Minutes after which the power is cut to a machine that does not shut down; null for never.
    #[serde(default)]
    cut_minutes: Option<u32>,
    /// Only with `when.kind` `event`, which needs it.
    #[serde(default)]
    then: Option<NewThen>,
}

impl NewAction {
    pub fn destination(&self) -> Option<&str> {
        self.then.as_ref()?.destination.as_deref()
    }
}

/// What `want` changed of `seen`, over `now`: see `join.rs`.
fn joined(seen: &NewAction, now: &NewAction, want: &NewAction) -> (NewAction, Joined) {
    let mut j = Joined::default();
    let NewAction { name, on, when, zone, cut_minutes, then } = want;
    // Of machines chosen one by one, each is there or not. Between those, a tag and all of them, it is one thing or the other.
    let on = match (&seen.on.machines, &now.on.machines, &on.machines) {
        (Some(s), Some(n), Some(w)) => {
            let list = |x: &BTreeSet<u32>| x.iter().copied().collect::<Vec<_>>();
            Chosen { machines: Some(j.set("on", &list(s), &list(n), &list(w)).into_iter().collect()), ..on.clone() }
        }
        _ => j.one("on", &seen.on, &now.on, on),
    };
    let done = NewAction {
        name: j.one("name", &seen.name, &now.name, name),
        on,
        when: j.one("when", &seen.when, &now.when, when),
        zone: j.one("zone", &seen.zone, &now.zone, zone),
        cut_minutes: j.one("cut_minutes", &seen.cut_minutes, &now.cut_minutes, cut_minutes),
        then: j.one("then", &seen.then, &now.then, then),
    };
    (done, j)
}

/// How it went to change a rule for whoever says what they were shown.
pub enum Changed {
    /// With what others had changed, that stays.
    Saved(Joined),
    /// Both changed the same: what there is now, and all the rest put together.
    Clash(Joined, Box<(NewAction, NewAction)>),
}

struct Job {
    e: Arc<Entry>,
    uid: String,
}

/// A time that was taken, with what is left to do.
struct Due {
    id: String,
    rule: Rule,
    act: Act,
    at: u64,
    jobs: Vec<Job>,
    left: usize,
    trouble: Vec<Trouble>,
    why: Option<String>,
}

enum End {
    Done,
    Left,
    Not(String),
}

enum Ready {
    Yes,
    Already,
    Wait(String),
    No(String),
}

fn forbidden(why: &str) -> Error {
    Error { status: axum::http::StatusCode::FORBIDDEN, message: why.into() }
}

fn handles(rights: &Rights, id: u32) -> bool {
    rights.may(VmPower, What::Machine(id))
}

fn trouble(vm: &Vm, why: impl Into<String>) -> Trouble {
    Trouble { id: vm.id, name: vm.settings.name.clone(), why: why.into() }
}

fn several(list: &[Trouble]) -> String {
    let mut said: Vec<String> = list.iter().take(5).map(|t| format!("{} ({}): {}", t.name, t.id, t.why)).collect();
    if list.len() > 5 {
        said.push(format!("and {} more", list.len() - 5));
    }
    said.join(". ")
}

const AWAY: &str = "it is not on this node now";
const PROTECTED: &str = "it is protected by high availability, and rules do not reach those yet";

impl Rule {
    /// Why it does nothing, whatever the hour.
    fn stopped(&self, people: &People) -> Option<String> {
        let who = match &self.owner {
            None if self.is_end() => None,
            None => Some("Whoever made it is not a user here any more. It does nothing until somebody who may saves it again".into()),
            Some(o) => match people.get(o) {
                Some(Standing::Disabled) => Some(format!("The user {o}, with whose permission it works, is disabled")),
                Some(Standing::Gone) => Some(format!("The user {o}, with whose permission it works, does not exist")),
                // Of a list it is said machine by machine. Of a tag there would only be none, as if nobody had it.
                Some(Standing::Has(r)) if self.then.is_none() && matches!(self.on, Target::Tag(_)) && !r.may(VmPower, What::Something) => {
                    Some(format!("The user {o}, with whose permission it works, may not start or stop any machine now"))
                }
                _ => None,
            },
        };
        who.or_else(|| Zone::named(&self.zone).err().map(|e| format!("{e}. It does nothing until then")))
    }

    fn rights<'a>(&self, people: &'a People) -> Option<&'a Rights> {
        let who = if self.is_end() { end::PROJECT } else { self.owner.as_ref()? };
        match people.get(who)? {
            Standing::Has(r) => Some(r),
            _ => None,
        }
    }

    /// What there is to say of it, if there is.
    fn notice(&self, track: Option<&Track>, people: &People) -> Option<String> {
        if self.paused {
            return None;
        }
        if let Some(why) = self.stopped(people) {
            return Some(why);
        }
        let l = track?.last.as_ref()?;
        let when = Zone::named(&self.zone).map(|z| z.words(l.at)).unwrap_or_default();
        match &l.why {
            Some(why) => Some(format!("{when}: {why}")),
            None => (!l.trouble.is_empty()).then(|| format!("{when}. {}", several(&l.trouble))),
        }
    }
}

fn read<T: serde::de::DeserializeOwned + Default>(file: &Path) -> anyhow::Result<Option<T>> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).map(Some).with_context(|| format!("{name} is damaged, or of a later version")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {name}")),
    }
}

impl Manager {
    // ---- What is written ----

    /// Fails if the file is damaged: then nothing is done, and it is left as it is.
    fn action_rules(&self) -> anyhow::Result<Rules> {
        let mut out = Rules::default();
        for (id, v) in read::<BTreeMap<String, Value>>(&self.data.join(RULES))?.unwrap_or_default() {
            match Rule::deserialize(&v) {
                Ok(r) => _ = out.known.insert(id, r),
                Err(_) => _ = out.strange.insert(id, v),
            }
        }
        Ok(out)
    }

    fn actions_done(&self) -> anyhow::Result<Done> {
        // Of an empty list it would make one where nothing was done.
        let all: serde_json::Map<String, Value> = read(&self.data.join(DONE))?.unwrap_or_default();
        serde_json::from_value(all.into()).with_context(|| format!("{DONE} is damaged, or of a later version"))
    }

    fn save_done(&self, d: &Done) -> anyhow::Result<()> {
        write_atomic(&self.data.join(DONE), &serde_json::to_vec_pretty(d)?)
    }

    fn save_rules(&self, r: &Rules) -> anyhow::Result<()> {
        let mut all = r.strange.clone();
        for (id, r) in &r.known {
            all.insert(id.clone(), serde_json::to_value(r)?);
        }
        write_atomic(&self.data.join(RULES), &serde_json::to_vec_pretty(&all)?)
    }

    fn change_actions<T>(&self, f: impl FnOnce(&mut Rules, &mut Done) -> Result<T>) -> Result<T> {
        let _one = self.actions.turn.lock().unwrap();
        let (mut rules, mut done) = (self.action_rules()?, self.actions_done()?);
        let (before, was) = (rules.clone(), serde_json::to_vec(&done)?);
        let out = f(&mut rules, &mut done)?;
        // What was done goes first: a rule without it would only wait for its next time.
        if serde_json::to_vec(&done)? != was {
            self.save_done(&done)?;
        }
        if rules != before {
            self.save_rules(&rules)?;
        }
        Ok(out)
    }

    /// With whose permission the rules work. Whoever stops being a user leaves theirs without an owner:
    /// their name may be of somebody else later.
    pub fn use_people(self: &Arc<Self>, auth: &Arc<Auth>) {
        if self.actions.people.set(auth.clone()).is_ok() {
            let me = Arc::downgrade(self);
            // Before anybody can ask for anything.
            if let Err(e) = self.tell_lost_requests() {
                eprintln!("Warning: what was being made for the catalogue could not be looked at: {}", e.message);
            }
            auth.on_gone(Box::new(move |name| me.upgrade().map_or(Ok(()), |m| m.forget_owner(name))));
        }
    }

    fn forget_owner(&self, name: &str) -> Result<()> {
        self.forget_asker(name)?;
        let text = std::fs::read(self.data.join(RULES)).unwrap_or_default();
        // One that cannot be read only holds this up if it names them.
        if !String::from_utf8_lossy(&text).contains(&serde_json::to_string(name)?) {
            return Ok(());
        }
        self.change_actions(|rules, _| {
            rules.values_mut().filter(|r| r.owner.as_deref() == Some(name)).for_each(|r| r.owner = None);
            rules.strange.values_mut().filter(|r| r["owner"] == name).for_each(|r| r["owner"] = Value::Null);
            Ok(())
        })
    }

    /// The machine is being deleted.
    pub(super) fn forget_actions(&self, uid: &str) {
        if !self.data.join(RULES).exists() {
            return;
        }
        self.actions.newest.lock().unwrap().remove(uid);
        let done = self.change_actions(|rules, done| {
            for r in rules.values_mut() {
                if let Target::Machines(all) = &mut r.on {
                    all.remove(uid);
                }
            }
            rules.retain(|_, r| !r.is_end() || !matches!(&r.on, Target::Machines(all) if all.is_empty()));
            done.words.remove(uid);
            done.hands.remove(uid);
            done.owed.retain(|o| o.uid != uid);
            Ok(())
        });
        // No other machine gets its identity, so with a damaged file there is nothing to fear.
        if let Err(e) = done {
            eprintln!("Warning: a deleted machine stays in the scheduled actions: {}", e.message);
        }
    }

    /// A person used the power of a machine: it stays as they want until the next time of a rule.
    pub fn note_hand(&self, id: u32) {
        self.note_hand_at(id, now());
    }

    fn note_hand_at(&self, id: u32, at: u64) {
        let Some(uid) = self.entry(id).ok().and_then(|e| e.vm().identity).filter(|_| self.data.join(RULES).exists()) else { return };
        // What a person does with one whose time has ended does not give it more.
        if self.out_of_time(&uid, at) {
            return;
        }
        let noted = self.change_actions(|_, done| Ok(_ = done.hands.insert(uid, at)));
        if let Err(e) = noted {
            eprintln!("Warning: it could not be noted for the scheduled actions that somebody used the power of machine {id}: {}", e.message);
        }
    }

    /// Never with `turn` held: the users may be waiting for it.
    fn people_of(&self, rules: &Rules) -> People {
        let Some(auth) = self.actions.people.get() else { return People::new() };
        let owners: BTreeSet<&String> = rules.values().filter_map(|r| r.owner.as_ref()).collect();
        let mut all: People = owners.into_iter().map(|o| (o.clone(), auth.standing(o))).collect();
        if rules.values().any(Rule::is_end) {
            all.insert(end::PROJECT.into(), Standing::Has(Access { role: Role::Operator, vms: None }.into()));
        }
        all
    }

    // ---- Which machines ----

    /// Those that it would touch now, and those that it would not, with the reason.
    fn reached(&self, on: &Target, rights: &Rights) -> (Vec<Job>, Vec<Trouble>) {
        let (mut go, mut not) = (vec![], vec![]);
        let here = self.entries().into_iter().filter_map(|e| Some((e.vm().identity?, e)));
        let all: Vec<(String, Arc<Entry>)> = match on {
            Target::Tag(t) => here.filter(|(_, e)| { let vm = e.vm(); !vm.template && vm.settings.tags.contains(t) && handles(rights, vm.id) }).collect(),
            Target::All => vec![],
            Target::Machines(list) => {
                let mut here: HashMap<String, Arc<Entry>> = here.collect();
                let mut found = vec![];
                for (uid, known) in list {
                    match here.remove(uid) {
                        Some(e) => found.push((uid.clone(), e)),
                        None => not.push(Trouble { id: known.id, name: known.name.clone(), why: AWAY.into() }),
                    }
                }
                found
            }
        };
        for (uid, e) in all {
            let vm = e.vm();
            let why = if !handles(rights, vm.id) {
                "whoever made the rule may not start or stop it any more"
            } else if e.ha.is_marked() {
                PROTECTED
            } else if vm.template {
                "it is a template now"
            } else {
                go.push(Job { e, uid });
                continue;
            };
            not.push(trouble(&vm, why));
        }
        go.sort_by_key(|j| j.e.vm().id);
        (go, not)
    }

    /// Whether a machine with that tag is out of reach only because of who made the rule.
    fn others_have(&self, tag: &String, rights: &Rights) -> bool {
        self.entries().iter().map(|e| e.vm()).any(|v| !v.template && v.settings.tags.contains(tag) && !handles(rights, v.id))
    }

    // ---- When the time comes ----

    /// Takes the times that have come. After this they are not done again, whatever happens.
    fn take_due(&self, now: u64, people: &People) -> anyhow::Result<Vec<Due>> {
        let _one = self.actions.turn.lock().unwrap();
        let (mut rules, mut done) = (self.action_rules()?, self.actions_done()?);
        let (was_rules, was_done) = (rules.clone(), serde_json::to_vec(&done)?);
        // Noted with a clock that was ahead: nobody would count until then.
        done.hands.values_mut().filter(|h| **h > now).for_each(|h| *h = now);
        done.rules.retain(|id, _| rules.contains_key(id) || rules.strange.contains_key(id));
        let mut due: Vec<Due> = vec![];
        // The node where they are now does this to them.
        let gone: BTreeSet<u32> = done.leaving.values().map(|l| l.id).collect();
        for (id, r) in rules.iter_mut() {
            // Without knowing what was done, only what comes from now on.
            let track = done.rules.entry(id.clone()).or_insert_with(|| Track { taken: now, ..Default::default() });
            if track.taken > now + WRONG_CLOCK {
                track.taken = now;
            }
            let Ok(zone) = Zone::named(&r.zone) else { continue };
            // Its owner changed since the users were asked.
            if r.paused || r.owner.as_ref().is_some_and(|o| !people.contains_key(o)) {
                continue;
            }
            let Some(ev) = r.when.last(&zone, now).filter(|e| e.at > track.taken) else { continue };
            track.taken = ev.at;
            if let Some(at) = r.skip.take_if(|at| *at <= ev.at)
                && at == ev.at
            {
                continue;
            }
            let mut d = Due { id: id.clone(), rule: r.clone(), act: ev.act, at: ev.at, jobs: vec![], left: 0, trouble: vec![], why: r.stopped(people) };
            if d.why.is_none() && now - ev.at > LATE && !r.when.holds() {
                d.why = Some("missed, because this node was off or Oxhive was not running".into());
            }
            match (&d.why, r.rights(people)) {
                (None, Some(rights)) => {
                    let (go, mut not) = self.reached(&r.on, rights);
                    if let Target::Tag(t) = &r.on {
                        // Only of one that reached some before: it would tell whoever makes one which tags others have.
                        if go.is_empty() && track.had && self.others_have(t, rights) {
                            d.why = Some("whoever made the rule may not start or stop the machines with that tag any more".into());
                            track.last = Some(Last { at: ev.at, act: ev.act, why: d.why.clone(), done: 0, left: 0, trouble: vec![] });
                            due.push(d);
                            continue;
                        }
                        track.had |= !go.is_empty();
                        // Nobody chose those one by one, and the page says which they are.
                        not.retain(|t| t.why != PROTECTED);
                    }
                    not.retain(|t| t.why != AWAY || !gone.contains(&t.id));
                    (d.jobs, d.trouble) = (go, not);
                    track.doing = Some((ev.at, ev.act));
                }
                _ => track.last = Some(Last { at: ev.at, act: ev.act, why: d.why.clone(), done: 0, left: 0, trouble: vec![] }),
            }
            due.push(d);
        }
        for o in std::mem::take(&mut done.owed) {
            let Some(r) = rules.get(&o.rule).filter(|r| !r.paused && r.stopped(people).is_none()) else { continue };
            let (Some(rights), Some(track)) = (r.rights(people), done.rules.get_mut(&o.rule)) else { continue };
            let id = self.entries().iter().map(|e| e.vm()).find(|v| v.identity.as_ref() == Some(&o.uid)).map_or(0, |v| v.id);
            let (jobs, trouble) = self.reached(&Target::Machines([(o.uid, Known { id, name: String::new() })].into()), rights);
            if now.saturating_sub(o.at) > LATE && !r.when.holds() {
                track.last = Some(Last { at: o.at, act: o.act, why: Some("missed for a machine that was coming from another node".into()), done: 0, left: 0, trouble: vec![] });
                continue;
            }
            if let Some(d) = due.iter_mut().find(|d| d.id == o.rule && d.at == o.at) {
                d.jobs.extend(jobs);
                continue;
            }
            track.doing.get_or_insert((o.at, o.act));
            due.push(Due { id: o.rule, rule: r.clone(), act: o.act, at: o.at, jobs, left: 0, trouble, why: None });
        }
        // Of each machine, only the last thing that was said.
        let mut wishes: HashMap<String, Vec<(u64, Act)>> = HashMap::new();
        let ends: HashMap<String, u64> = due.iter().filter(|d| d.rule.is_end()).flat_map(|d| d.jobs.iter().map(|j| (j.uid.clone(), d.at))).collect();
        for d in &due {
            d.jobs.iter().for_each(|j| wishes.entry(j.uid.clone()).or_default().push((d.at, d.act)));
        }
        for (uid, all) in &mut wishes {
            // Its end counts more than what any other rule says.
            if let Some(at) = ends.get(uid) {
                *all = vec![(*at, Stop)];
                continue;
            }
            // Restarting one that had to be started, and was not, is starting it.
            if all.iter().any(|w| w.1 == Start) && all.iter().all(|w| w.1 != Stop) {
                all.retain(|w| w.1 == Start);
            }
            let newest = all.iter().map(|w| w.0).max();
            all.retain(|w| Some(w.0) == newest);
        }
        let mut given = BTreeSet::new();
        for d in &mut due {
            for j in std::mem::take(&mut d.jobs) {
                let wish = &wishes[&j.uid];
                if wish.iter().any(|w| w.1 != wish[0].1) && wish.contains(&(d.at, d.act)) {
                    d.trouble.push(trouble(&j.e.vm(), "another rule says something else for the same minute, so nothing was done"));
                } else if wish[0] != (d.at, d.act) || done.hands.get(&j.uid).is_some_and(|h| *h >= d.at) || !given.insert(j.uid.clone()) {
                    d.left += 1;
                } else {
                    if d.act != Restart {
                        done.words.insert(j.uid.clone(), Word { at: d.at, act: d.act, rule: d.id.clone() });
                    }
                    d.jobs.push(j);
                }
            }
        }
        if serde_json::to_vec(&done)? != was_done {
            self.save_done(&done)?;
        }
        if rules != was_rules {
            self.save_rules(&rules)?;
        }
        let mut newest = self.actions.newest.lock().unwrap();
        due.iter().for_each(|d| d.jobs.iter().for_each(|j| _ = newest.insert(j.uid.clone(), d.at)));
        Ok(due)
    }

    /// Nothing newer was said about it, by a rule or by a person.
    fn still_wanted(&self, uid: &str, at: u64) -> bool {
        self.actions.newest.lock().unwrap().get(uid) == Some(&at) && self.actions_done().is_ok_and(|d| d.hands.get(uid).is_none_or(|h| *h < at))
    }

    async fn can_act(&self, e: &Entry, act: Act, emptying: &Emptying) -> Ready {
        let vm = e.vm();
        if !self.is_current(e) {
            return Ready::No("it was deleted".into());
        }
        if e.ha.is_marked() {
            return Ready::No(PROTECTED.into());
        }
        let status = e.runtime().map(|r| r.status);
        if act == Start && vm.identity.as_ref().is_some_and(|uid| self.out_of_time(uid, now())) {
            return Ready::No("its time has ended".into());
        }
        match (act, status.as_deref()) {
            (Start, Some("running" | "starting")) => return Ready::Already,
            (Stop, None) => {
                self.cancel_autostart(vm.id);
                return Ready::Already;
            }
            (Restart, None) => return Ready::Already,
            (_, Some("paused")) => return Ready::No("it is paused, and only a person resumes it".into()),
            (_, Some(s)) if !matches!(s, "running" | "starting") => return Ready::No(format!("it is not working: {s}")),
            _ => {}
        }
        if let Err(e) = e.require_read() {
            return Ready::No(e.message);
        }
        if act == Start && emptying().await {
            return Ready::No("this node is in maintenance".into());
        }
        match if e.is_leaving() { e.require_here() } else { e.require_idle() } {
            Ok(()) => Ready::Yes,
            Err(e) => Ready::Wait(e.message),
        }
    }

    async fn ask_to_end(&self, e: &Entry, uid: &str, at: u64, cut: Option<u32>) -> Result<Option<String>> {
        let id = e.vm().id;
        self.cancel_autostart(id);
        e.guest.returning.store(false, Ordering::SeqCst);
        let Some(pid) = ({ let _op = self.power_turn_of(e).await?; e.runtime() }).map(|r| r.pid) else { return Ok(None) };
        let (begun, wait) = (Instant::now(), self.pace().wait);
        // The usual wait is of 10 minutes.
        let limit = cut.map_or(wait, |m| (wait / 10) * m);
        const OTHER: &str = "Somebody decided something else meanwhile, so it is left alone";
        loop {
            if !self.still_wanted(uid, at) {
                return Ok(Some(OTHER.into()));
            }
            // In short turns: what a person decides counts at once.
            if self.leave(e, pid, limit.saturating_sub(begun.elapsed()).min(Duration::from_secs(15))).await? {
                return Ok(None);
            }
            if begun.elapsed() >= limit {
                break;
            }
        }
        let Some(m) = cut else {
            return Err(anyhow::anyhow!("The guest did not shut down within 10 minutes, so it was left running").into());
        };
        if !self.still_wanted(uid, at) || e.runtime().is_none_or(|r| r.pid != pid) {
            return Ok(Some(OTHER.into()));
        }
        self.stop(id).await?;
        Ok(Some(format!("The guest did not shut down within {}, so its power was cut, as its rule says", if m == 1 { "1 minute".into() } else { format!("{m} minutes") })))
    }

    fn pace(&self) -> Pace {
        *self.actions.pace.get_or_init(Pace::default)
    }

    /// One machine, as a task with its line in the audit log.
    async fn do_its_part(self: &Arc<Self>, tasks: &Arc<Tasks>, emptying: &Emptying, d: &Due, j: &Job) -> End {
        let (pace, begun) = (self.pace(), Instant::now());
        let mut turn = match d.act {
            // One after another, as when the node starts: after a power cut they may be many.
            Start => self.actions.starts.acquire().await.ok(),
            Restart => self.actions.restarts.acquire().await.ok(),
            Stop => None,
        };
        let mut mark = Some(self.actions.mark(&d.id, &j.uid, d.at));
        loop {
            if !self.is_current(&j.e) || !self.still_wanted(&j.uid, d.at) {
                match self.has_gone_with(&d.id, &j.uid) {
                    Some(true) => return End::Left,
                    Some(false) if self.is_current(&j.e) => return End::Left,
                    Some(false) => return End::Not("it is not on this node any more".into()),
                    None if begun.elapsed() >= pace.patience => return End::Not("it went to another node, which does not answer".into()),
                    None => {}
                }
                tokio::time::sleep(pace.look).await;
                continue;
            }
            match self.can_act(&j.e, d.act, emptying).await {
                Ready::Yes => break,
                Ready::Already => return End::Left,
                Ready::No(why) => return End::Not(why),
                Ready::Wait(why) if begun.elapsed() >= pace.patience => return End::Not(format!("it was busy for too long. {why}")),
                // The others do not wait for this one.
                Ready::Wait(_) => turn = None,
            }
            tokio::time::sleep(pace.look).await;
        }
        // Asking it twice to shut down does no harm, so until it does the other node may have to go on.
        mark.take_if(|_| d.act != Stop);
        let id = j.e.vm().id;
        let owner = d.rule.owner.clone().unwrap_or_default();
        let draft = Draft { vm: Some(tasks.audit.machine(id)), ..Draft::new(d.act.record(), Actor::System) }.field("rule", d.rule.name.clone()).field("owner", owner);
        let by = if d.rule.then.is_some() { By::Reaction } else { By::Schedule };
        let entry = tasks.audit.begin(draft, false).await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (this, e, uid, act, at, cut) = (self.clone(), j.e.clone(), j.uid.clone(), d.act, d.at, d.rule.cut_minutes);
        let work = async move {
            let r = match act {
                Start => this.start(id).await.map(|_| None),
                Stop => this.ask_to_end(&e, &uid, at, cut).await,
                Restart => this.reboot_within(id, this.pace().wait).await.map(|_| None),
            };
            // Somebody was faster.
            let r = match r {
                Err(_) if act == Start && e.runtime().is_some() => Ok(None),
                r => r,
            };
            let _ = tx.send(r.as_ref().map(|_| ()).map_err(|e| e.message.clone()));
            r
        };
        Doing::new(Actor::System, None, Some(entry)).run(async { tasks.spawn_by(Some(by), d.act.task(), Some(id), "oxhive", work) }).await;
        let end = rx.await;
        drop(turn);
        match end {
            Ok(Ok(())) => End::Done,
            Ok(Err(why)) => End::Not(why),
            Err(_) => End::Not("it failed halfway".into()),
        }
    }

    async fn carry_all(self: Arc<Self>, tasks: Arc<Tasks>, emptying: Emptying, mut d: Due) {
        let record = |id: &str, vm: Option<u32>, why: &str| {
            let draft = Draft { vm: vm.map(|id| tasks.audit.machine(id)), ..Draft::new(id, Actor::System) };
            let draft = draft.field("rule", d.rule.name.clone()).field("owner", d.rule.owner.clone().unwrap_or("nobody".into())).field("why", why);
            let audit = tasks.audit.clone();
            async move { audit.event(draft, Outcome::Failed).await }
        };
        if let Some(why) = &d.why {
            record("rule.missed", None, why).await;
            return;
        }
        for t in &d.trouble {
            record("rule.left", Some(t.id), &t.why).await;
        }
        let ends = join_all(d.jobs.iter().map(|j| self.do_its_part(&tasks, &emptying, &d, j))).await;
        let (mut done, mut bad) = (0, vec![]);
        for (j, end) in d.jobs.iter().zip(ends) {
            match end {
                End::Done => done += 1,
                End::Left => d.left += 1,
                End::Not(why) => {
                    let t = trouble(&j.e.vm(), why);
                    record("rule.left", Some(t.id), &t.why).await;
                    bad.push(t);
                }
            }
        }
        d.trouble.extend(bad);
        let last = Last { at: d.at, act: d.act, why: None, done, left: d.left, trouble: d.trouble };
        let written = self.change_actions(|_, all| {
            if let Some(t) = all.rules.get_mut(&d.id).filter(|t| t.doing.is_some_and(|x| x.0 == d.at)) {
                (t.doing, t.last) = (None, Some(last));
            }
            Ok(())
        });
        if let Err(e) = written {
            eprintln!("Warning: how the rule {} went could not be written: {}", d.rule.name, e.message);
        }
    }

    /// Does what has to be done at `now`. What it gives back ends when that is done.
    async fn act(self: &Arc<Self>, tasks: &Arc<Tasks>, emptying: &Emptying, now: u64) -> anyhow::Result<Vec<tokio::task::JoinHandle<()>>> {
        let rules = self.action_rules()?;
        if rules.is_empty() {
            return Ok(vec![]);
        }
        let people = self.people_of(&rules);
        for name in people.iter().filter(|(_, s)| matches!(s, Standing::Gone)).map(|(n, _)| n) {
            self.forget_owner(name).map_err(|e| anyhow::anyhow!(e.message))?;
        }
        let due = self.take_due(now, &people)?;
        Ok(due.into_iter().map(|d| tokio::spawn(self.clone().carry_all(tasks.clone(), emptying.clone(), d))).collect())
    }

    /// What was being done when this node ended.
    async fn tell_lost_actions(&self, tasks: &Tasks) -> Result<()> {
        if !self.data.join(DONE).exists() {
            return Ok(());
        }
        let why = "Oxhive ended in the middle of it, so it is not known how far it got, and it is not repeated: look at how the machines are";
        let lost = self.change_actions(|rules, done| {
            let mut lost = vec![];
            for (id, t) in &mut done.rules {
                if let Some((at, act)) = t.doing.take() {
                    t.last = Some(Last { at, act, why: Some(why.into()), done: 0, left: 0, trouble: vec![] });
                    lost.extend(rules.get(id).map(|r| (r.name.clone(), r.owner.clone())));
                }
            }
            Ok(lost)
        })?;
        for (name, owner) in lost {
            tasks.audit.event(Draft::new("rule.missed", Actor::System).field("rule", name).field("owner", owner.unwrap_or("nobody".into())).field("why", why), Outcome::Failed).await;
        }
        Ok(())
    }

    pub async fn schedule_actions(self: Arc<Self>, tasks: Arc<Tasks>, emptying: Emptying) {
        // What the last server or the last boot left has to be known first.
        self.adopt().await;
        self.listen(&tasks);
        let mut told = self.tell_lost_actions(&tasks).await.is_ok();
        let mut told_too = false;
        loop {
            if !told_too {
                told_too = self.tell_lost_reactions(&tasks).await.is_ok();
            }
            if !told {
                told = self.tell_lost_actions(&tasks).await.is_ok();
            }
            let wrong = self.act(&tasks, &emptying, now()).await.err().map(|e| format!("{e:#}"));
            let before = std::mem::replace(&mut *self.actions.wrong.lock().unwrap(), wrong.clone());
            if wrong != before {
                eprintln!("Scheduled actions: {}", wrong.as_deref().unwrap_or("everything is fine again"));
            }
            self.look_and_react(&tasks, &emptying).await;
            // Sooner if something happens that a rule waits for.
            let _ = tokio::time::timeout(Duration::from_secs(10), self.actions.ears.bell.notified()).await;
        }
    }

    // ---- When the node starts ----

    /// What the rules want of each machine now, unless a person said something later: whether it is
    /// on and, if so, whether that is until another hour.
    pub(super) fn wanted_by_rules(&self, now: u64) -> BTreeMap<String, (Act, bool)> {
        let (Ok(rules), Ok(done)) = (self.action_rules(), self.actions_done()) else { return BTreeMap::new() };
        let people = self.people_of(&rules);
        let mut said: BTreeMap<String, Vec<(u64, Act, bool)>> = BTreeMap::new();
        for (id, r) in rules.iter().filter(|(_, r)| !r.paused && r.stopped(&people).is_none()) {
            let Some(rights) = r.rights(&people) else { continue };
            // One that has not been looked at yet, because the node was off.
            let taken = done.rules.get(id).map_or(now, |t| t.taken);
            let new = Zone::named(&r.zone).ok().filter(|_| r.when.holds()).and_then(|z| r.when.last(&z, now)).filter(|e| e.at > taken && r.skip != Some(e.at));
            for j in self.reached(&r.on, rights).0 {
                let word = done.words.get(&j.uid).filter(|w| w.rule == *id).map(|w| (w.at, w.act));
                if let Some((at, act)) = new.map(|e| (e.at, e.act)).or(word) {
                    said.entry(j.uid).or_default().push((at, act, r.when.holds()));
                }
            }
        }
        said.into_iter().filter_map(|(uid, all)| {
            let last = *all.iter().max_by_key(|w| w.0)?;
            let clear = all.iter().all(|w| w.0 != last.0 || w.1 == last.1) && done.hands.get(&uid).is_none_or(|h| *h < last.0);
            clear.then_some((uid, (last.1, last.2)))
        }).collect()
    }

    // ---- What people do with them ----

    fn action_from(&self, n: &NewAction, who: &Asker, now: u64) -> Result<Rule> {
        let name = n.name.trim();
        if !(1..=60).contains(&name.chars().count()) || name.chars().any(char::is_control) {
            return Err(Error::bad("Give it a name of up to 60 characters"));
        }
        n.when.check()?;
        if matches!(n.when, When::End { .. }) {
            return Err(Error::bad("The end of a machine is decided when it is asked for, and changed by asking to keep it longer"));
        }
        let zone = Zone::named(&n.zone).map_err(Error::bad)?;
        if n.when.event().is_some() || n.then.is_some() || n.on.all {
            return self.reaction_from(n, name, who);
        }
        if n.when.next(&zone, now).is_none() {
            return Err(Error::bad("That moment has already passed"));
        }
        if let Some(m) = n.cut_minutes {
            if !n.when.plans().iter().any(|p| p.0 == Stop) {
                return Err(Error::bad("Only a rule that shuts down can cut the power"));
            }
            if !(1..=120).contains(&m) {
                return Err(Error::bad("The power is cut after 1 to 120 minutes"));
            }
        }
        let on = match (&n.on.machines, &n.on.tag) {
            (Some(_), Some(_)) | (None, None) => return Err(Error::bad("Choose some machines or a tag")),
            (None, Some(t)) if crate::model::is_tag(t) => Target::Tag(t.clone()),
            (None, Some(_)) => return Err(Error::bad("That is not a tag")),
            (Some(ids), None) => {
                if ids.is_empty() || ids.len() > MOST_MACHINES {
                    return Err(Error::bad(format!("Choose from 1 to {MOST_MACHINES} machines, or a tag")));
                }
                let mut all = BTreeMap::new();
                for id in ids {
                    let e = self.entry(*id).ok().filter(|_| who.rights.sees(*id)).ok_or_else(|| Error::not_found(format!("Machine {id} does not exist")))?;
                    let vm = e.vm();
                    if !handles(who.rights, *id) {
                        return Err(forbidden(&format!("You may not start or stop machine {id}")));
                    }
                    if e.ha.is_marked() || vm.template {
                        return Err(Error::conflict(format!("Machine {id} cannot be here: {}", if vm.template { "it is a template" } else { PROTECTED })));
                    }
                    let uid = self.identify(&e).ok_or_else(|| Error::conflict(format!("Something else is being done with machine {id}: try again when it ends")))?;
                    all.insert(uid, Known { id: *id, name: vm.settings.name });
                }
                Target::Machines(all)
            }
        };
        Ok(Rule { name: name.into(), owner: Some(who.name.into()), on, when: n.when.clone(), zone: n.zone.clone(), cut_minutes: n.cut_minutes, paused: false, skip: None, then: None })
    }

    /// Whether they may see it, pause it and delete it. To change it they also have to be here.
    fn may_touch(&self, r: &Rule, who: &Asker) -> bool {
        if who.here && r.owner.as_deref() == Some(who.name) || who.rights.rules() {
            return true;
        }
        // Whoever uses the machine does not take its end away.
        if r.is_end() {
            return false;
        }
        if r.then.as_ref().is_some_and(|t| t.on.as_ref().is_some_and(|m| self.entry_of(&m.uid).is_none_or(|e| !handles(who.rights, e.vm().id)))) {
            return false;
        }
        let ids: Vec<u32> = match &r.on {
            // Only its owner and whoever decides about everybody.
            Target::All => vec![],
            Target::Tag(t) => self.entries().iter().map(|e| e.vm()).filter(|v| v.settings.tags.contains(t)).map(|v| v.id).collect(),
            Target::Machines(all) => {
                let here: HashMap<String, u32> = self.entries().iter().map(|e| e.vm()).filter_map(|v| Some((v.identity?, v.id))).collect();
                let found: Vec<u32> = all.keys().filter_map(|uid| here.get(uid).copied()).collect();
                if found.len() < all.len() { vec![] } else { found }
            }
        };
        !ids.is_empty() && ids.iter().all(|id| handles(who.rights, *id))
    }

    fn change_action<T>(&self, id: &str, who: &Asker, f: impl FnOnce(&mut Rule, &mut Track) -> Result<T>) -> Result<T> {
        self.change_actions(|rules, done| {
            let r = rules.get_mut(id).filter(|r| self.may_touch(r, who)).ok_or_else(|| Error::not_found("That rule does not exist"))?;
            f(r, done.rules.entry(id.into()).or_insert_with(|| Track { taken: now(), ..Default::default() }))
        })
    }

    pub fn add_action(&self, n: &NewAction, who: &Asker) -> Result<String> {
        require_here(who)?;
        let now = now();
        let rule = self.action_from(n, who, now)?;
        let id = crate::auth::random_hex(8)?;
        self.change_actions(|rules, done| {
            if rules.values().filter(|r| !r.is_end()).count() >= MOST_RULES {
                return Err(Error::conflict(format!("There are already {MOST_RULES} rules")));
            }
            rules.insert(id.clone(), rule);
            done.rules.insert(id.clone(), Track { taken: now, ..Default::default() });
            Ok(())
        })?;
        Ok(id)
    }

    /// As whoever changes it would ask for it.
    fn as_asked(&self, r: &Rule, who: &Asker) -> NewAction {
        let on = match &r.on {
            Target::All => Chosen { machines: None, tag: None, all: true },
            Target::Tag(t) => Chosen { machines: None, tag: Some(t.clone()), all: false },
            Target::Machines(all) => {
                let here = all.iter().map(|(uid, k)| self.entry_of(uid).map_or(k.id, |e| e.vm().id)).filter(|id| who.rights.sees(*id));
                Chosen { machines: Some(here.collect()), tag: None, all: false }
            }
        };
        let machine = |o: &One| self.entry_of(&o.uid).map_or(o.id, |e| e.vm().id);
        let then = r.then.as_ref().map(|t| NewThen { what: t.what, machine: t.on.as_ref().map(machine), destination: t.destination.clone(), reason: t.reason });
        NewAction { name: r.name.clone(), on, when: r.when.clone(), zone: r.zone.clone(), cut_minutes: r.cut_minutes, then }
    }

    /// Whoever changes it answers for it from then on. With what they were `seen`, what others changed since stays.
    pub fn set_action(&self, id: &str, n: &NewAction, seen: Option<&NewAction>, who: &Asker) -> Result<Changed> {
        require_here(who)?;
        for _ in 0..20 {
            let was = self.action_rules()?.get(id).filter(|r| self.may_touch(r, who)).cloned().ok_or_else(|| Error::not_found("That rule does not exist"))?;
            let before = self.as_asked(&was, who);
            let (n, j) = seen.map_or_else(|| (n.clone(), Joined::default()), |seen| joined(seen, &before, n));
            if !j.clashes.is_empty() {
                return Ok(Changed::Clash(j, Box::new((before, n))));
            }
            let now = now();
            // The users are asked here, and not while the files are held.
            let new = self.action_from(&n, who, now)?;
            let done = self.change_action(id, who, |r, t| {
                if r.is_end() {
                    return Err(Error::conflict("This is the end of a machine: it gets another date by asking to keep it longer"));
                }
                if seen.is_some() && self.as_asked(r, who) != before {
                    return Ok(false);
                }
                *r = Rule { paused: r.paused, ..new };
                *t = Track { taken: now, ..Default::default() };
                Ok(true)
            })?;
            if done {
                crate::audit::note("changed", crate::join::marks(&joined(&before, &n, &before).1.theirs));
                self.begin_anew(id, false)?;
                return Ok(Changed::Saved(j));
            }
        }
        Err(Error::conflict("Somebody else is changing this rule all the time: try again"))
    }

    pub fn remove_action(&self, id: &str, who: &Asker) -> Result<()> {
        if !(who.rights.rules() && self.action_rules()?.strange.contains_key(id)) {
            self.change_action(id, who, |_, _| Ok(()))?;
        }
        self.change_actions(|rules, done| {
            rules.remove(id);
            rules.strange.remove(id);
            done.rules.remove(id);
            Ok(())
        })?;
        self.begin_anew(id, false)
    }

    /// Going on begins with the next time: nothing of what passed meanwhile is done.
    pub fn pause_action(&self, id: &str, paused: bool, who: &Asker) -> Result<()> {
        if !paused {
            require_here(who)?;
        }
        self.change_action(id, who, |r, t| {
            if !paused && r.paused {
                (t.taken, t.last) = (now(), None);
            }
            r.paused = paused;
            Ok(())
        })?;
        self.begin_anew(id, true)
    }

    /// Leaves out its next time, which has to be the one that the person saw; or, with none, does not leave it out.
    pub fn skip_action(&self, id: &str, at: Option<u64>, who: &Asker) -> Result<()> {
        self.change_action(id, who, |r, _| {
            let next = Zone::named(&r.zone).ok().and_then(|z| r.when.next(&z, now())).map(|e| e.at);
            if at.is_some() && at != next {
                return Err(Error::conflict("That is not its next time any more: look again"));
            }
            r.skip = at;
            Ok(())
        })
    }

    pub fn dismiss_action(&self, id: &str, who: &Asker) -> Result<()> {
        let people = self.people_of(&self.action_rules()?);
        let seen = self.actions_seen().unwrap_or_default();
        self.change_action(id, who, |r, t| {
            t.dismissed = self.notice_of(id, r, Some(t), &seen, &people);
            Ok(())
        })
    }

    // ---- What is shown ----

    fn events(when: &When, z: &Zone, from: u64, skip: Option<u64>) -> Vec<Value> {
        let mut at = from;
        let next = std::iter::from_fn(|| when.next(z, at).inspect(|e| at = e.at));
        next.take(DATES).map(|e| json!({ "at": e.at, "act": e.act, "text": z.words(e.at), "note": e.note, "skipped": skip == Some(e.at) })).collect()
    }

    fn show_trouble(list: Vec<Trouble>, who: &Asker) -> Vec<Value> {
        list.into_iter().filter(|t| who.rights.sees(t.id)).map(|t| json!(t)).collect()
    }

    fn show_action(&self, (id, r): (&str, &Rule), t: Option<&Track>, seen: &react::Seen, people: &People, who: &Asker, now: u64) -> Value {
        let zone = Zone::named(&r.zone).ok();
        let (reach, left) = r.rights(people).filter(|_| r.then.is_none()).map(|rights| self.reached(&r.on, rights)).unwrap_or_default();
        let mut numbers: Vec<u32> = reach.iter().map(|j| j.e.vm().id).collect();
        if r.then.is_some() {
            numbers = r.rights(people).map(|rights| self.followed(&r.on, rights)).unwrap_or_default().into_iter().map(|v| v.id).collect();
        }
        numbers.retain(|id| who.rights.sees(*id));
        let on = match &r.on {
            Target::Tag(t) => json!({ "tag": t }),
            Target::All => json!({ "all": true }),
            Target::Machines(all) => {
                let here: HashMap<String, Vm> = self.entries().iter().map(|e| e.vm()).filter_map(|v| Some((v.identity.clone()?, v))).collect();
                let now = |(uid, k): (&String, &Known)| here.get(uid).map_or((k.id, k.name.clone(), false), |v| (v.id, v.settings.name.clone(), true));
                json!({ "machines": all.iter().map(now).filter(|(id, ..)| who.rights.sees(*id)).map(|(id, name, here)| json!({ "id": id, "name": name, "here": here })).collect::<Vec<_>>() })
            }
        };
        let next = zone.as_ref().map(|z| Self::events(&r.when, z, now, r.skip)).unwrap_or_default();
        let notice = self.notice_of(id, r, t, seen, people);
        let last = t.and_then(|t| t.last.as_ref()).map(|l| json!({ "at": l.at, "text": zone.as_ref().map(|z| z.words(l.at)), "act": l.act, "why": l.why, "done": l.done, "left": l.left, "trouble": Self::show_trouble(l.trouble.clone(), who) }));
        let mut out = json!({
            "id": id, "revision": super::careful::mark(&self.as_asked(r, who)), "name": r.name, "owner": r.owner, "on": on, "when": r.when, "words": r.when.words(), "zone": r.zone, "cut_minutes": r.cut_minutes, "paused": r.paused,
            "over": zone.is_some() && next.is_empty() && r.then.is_none(), "next": next, "machines": numbers, "left": Self::show_trouble(left, who), "stopped": r.stopped(people), "last": last,
            "doing": t.is_some_and(|t| t.doing.is_some()), "notice": notice.filter(|n| t.is_none_or(|t| t.dismissed.as_ref() != Some(n))).is_some(),
        });
        if let Some(then) = &r.then {
            self.show_reaction(&mut out, (id, r), then, seen, who, zone.as_ref());
        }
        out
    }

    /// Those that whoever asks may touch.
    pub fn actions_view(&self, who: &Asker) -> Value {
        let (rules, done) = match self.action_rules().and_then(|r| Ok((r, self.actions_done()?))) {
            Ok(both) => both,
            Err(e) => return json!({ "wrong": format!("{e:#}. No rule is followed until it is repaired, or taken away"), "rules": [] }),
        };
        let seen = self.actions_seen().unwrap_or_default();
        let (people, now) = (self.people_of(&rules), now());
        let mine = rules.iter().filter(|(_, r)| self.may_touch(r, who));
        let odd: Vec<Value> = strange(&rules).filter(|_| who.rights.rules()).map(|(id, name)| json!({ "id": id, "name": name })).collect();
        json!({ "wrong": *self.actions.wrong.lock().unwrap(), "deaf": self.deaf(), "strange": odd, "events": Happening::all(), "rules": mine.map(|(id, r)| self.show_action((id.as_str(), r), done.rules.get(id), &seen, &people, who, now)).collect::<Vec<_>>() })
    }

    /// What a rule would do, and the ones that say something else at the same minute.
    pub fn preview_action(&self, n: &NewAction, except: Option<&str>, who: &Asker, tasks: &Tasks) -> Result<Value> {
        let now = now();
        let rule = self.action_from(n, who, now)?;
        if rule.then.is_some() {
            return Ok(self.preview_reaction(&rule, who, tasks));
        }
        let zone = Zone::named(&rule.zone).map_err(Error::bad)?;
        let (go, left) = self.reached(&rule.on, who.rights);
        let mine: BTreeSet<&String> = go.iter().map(|j| &j.uid).collect();
        let rules = self.action_rules()?;
        let people = self.people_of(&rules);
        let mut against = vec![];
        for (_, o) in rules.iter().filter(|(id, o)| Some(id.as_str()) != except && !o.paused && o.stopped(&people).is_none()) {
            let (Ok(z), Some(rights)) = (Zone::named(&o.zone), o.rights(&people)) else { continue };
            if !self.reached(&o.on, rights).0.iter().any(|j| mine.contains(&j.uid)) {
                continue;
            }
            let mut at = now;
            // Some weeks, so that those of only one day a week also meet.
            let clash = std::iter::from_fn(|| rule.when.next(&zone, at).inspect(|e| at = e.at)).take(100).find(|e| o.when.last(&z, e.at).is_some_and(|x| x.at == e.at && x.act != e.act));
            if let Some(e) = clash {
                against.push(json!({ "name": if self.may_touch(o, who) { Some(&o.name) } else { None }, "text": zone.words(e.at) }));
            }
        }
        let machines: Vec<Value> = go.iter().map(|j| j.e.vm()).map(|v| json!({ "id": v.id, "name": v.settings.name })).collect();
        Ok(json!({ "words": rule.when.words(), "next": Self::events(&rule.when, &zone, now, None), "machines": machines, "left": Self::show_trouble(left, who), "against": against }))
    }

    /// What comes next for one machine. Whoever sees it sees its times, and only the names of the rules that they may touch.
    pub fn actions_of(&self, id: u32, who: &Asker) -> Result<Value> {
        let uid = self.entry(id)?.vm().identity.unwrap_or_default();
        let (Ok(rules), Ok(done)) = (self.action_rules(), self.actions_done()) else { return Ok(json!({ "next": [], "wrong": true })) };
        let (people, now) = (self.people_of(&rules), now());
        let mut next = vec![];
        for (rid, r) in rules.iter().filter(|(_, r)| !r.paused && r.stopped(&people).is_none()) {
            let (Ok(z), Some(rights)) = (Zone::named(&r.zone), r.rights(&people)) else { continue };
            if !self.reached(&r.on, rights).0.iter().any(|j| j.uid == uid) {
                continue;
            }
            let after = r.skip.filter(|s| *s > now).unwrap_or(now);
            if let Some(e) = r.when.next(&z, after) {
                let mine = self.may_touch(r, who);
                let bad = done.rules.get(rid).and_then(|t| t.last.as_ref()).and_then(|l| l.trouble.iter().find(|t| t.id == id)).map(|t| t.why.clone());
                next.push((e.at, json!({ "at": e.at, "act": e.act, "text": z.words(e.at), "zone": r.zone, "words": r.when.words(), "rule": mine.then_some(&r.name), "trouble": bad })));
            }
        }
        next.sort_by_key(|n| n.0);
        Ok(json!({ "next": next.into_iter().map(|n| n.1).collect::<Vec<_>>(), "wrong": false, "end": self.end_of(id) }))
    }

    /// For the alerts: one for each rule that could not do something, until it can or somebody has seen it.
    pub fn action_notices(&self) -> Vec<Value> {
        let read = self.action_rules().and_then(|r| Ok((r, self.actions_done()?)));
        let wrong = self.actions.wrong.lock().unwrap().clone();
        let mut out: Vec<Value> = read.as_ref().err().map(|e| format!("{e:#}")).or(wrong).into_iter().map(|e| json!({ "subject": "rules", "title": "No scheduled action is being done", "detail": format!("{e}.") })).collect();
        if let Some(why) = self.deaf() {
            out.push(json!({ "subject": "events", "title": "No rule that waits for something to happen is followed", "detail": format!("{why}.") }));
        }
        if let Ok((rules, done)) = read {
            let seen = self.actions_seen().unwrap_or_default();
            let people = self.people_of(&rules);
            out.extend(self.end_notices(&rules, now()));
            for (id, name) in strange(&rules) {
                out.push(json!({ "subject": id, "title": format!("The rule {name} is not followed"), "detail": "It was made by a later version of Oxhive, and it stays in its file as it is. The others go on." }));
            }
            for (id, r) in rules.iter() {
                let t = done.rules.get(id);
                if let Some(n) = self.notice_of(id, r, t, &seen, &people).filter(|n| t.is_none_or(|t| t.dismissed.as_ref() != Some(n))) {
                    out.push(json!({ "subject": id, "title": format!("The rule {} did not do everything", r.name), "detail": format!("{n}.") }));
                }
            }
        }
        out
    }
}

/// Those of a later version, by what they are called.
fn strange(rules: &Rules) -> impl Iterator<Item = (&String, &str)> {
    rules.strange.iter().map(|(id, v)| (id, v["name"].as_str().unwrap_or(id)))
}

fn require_here(who: &Asker) -> Result<()> {
    if who.here {
        return Ok(());
    }
    Err(forbidden("Rules are made and changed only from the web interface of this node, by one of its users: a token or another node could stop being valid, and the rule would go on"))
}

#[cfg(test)]
mod tests;
