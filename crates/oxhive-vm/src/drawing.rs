//! One order for all that somebody drew in the map of the networks: networks, groups of cards, networks between nodes and
//! the cards of machines and containers. It is looked at whole before anything is touched, and done in an order in which nothing
//! is left without where to be: first what is new, then who moves, and at the end what goes away.
//!
//! It gives no permission of its own. Each piece asks for the same as if it came alone, and is done by the same functions. The
//! safety of the networks goes on too: what could leave the node out of reach undoes itself unless it is confirmed, and nothing else is
//! done until then. If one step fails the rest is not tried, and `GET /networks/drawing` says which are done and which are not.

use crate::access::{Permission::*, What};
use crate::api::{Accepted, App};
use crate::audit::{Doing, note};
use crate::containers::{check_reach, settings_of};
use crate::error::{Error, Result};
use crate::manager::{Manager, careful, door, shared::NewShared};
use crate::model::{Card, Network, Settings};
use crate::networks::{CONFIRM_SECS, Net, net};
use crate::projects::{Bound, Step as Grows};
use crate::shared::SharedEdit;
use crate::users_api::{lacking, me};
use axum::{Json, extract::State};
use oxhive_box::proto::{Ask, BoxNetwork, Settings as BoxSettings, is_box};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Machines, containers and networks between nodes of one order. A larger change is made in parts, so that whoever reads what it will
/// do can read all of it.
const MOST: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drawing {
    /// Those of this node, as in `PUT /networks`. Without it they stay as they are. One that goes away may still have cards: those of
    /// `guests`, that leave it first.
    #[serde(default)]
    networks: Option<Drawn>,
    #[serde(default)]
    between: Vec<Between>,
    /// Machines and containers whose cards change.
    #[serde(default)]
    guests: Vec<Guest>,
    /// Goes on although the node could be left out of reach.
    #[serde(default)]
    accept_risk: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drawn {
    /// The one given by `GET /networks`.
    revision: String,
    intent: Value,
}

/// A network between nodes.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "lowercase", deny_unknown_fields)]
pub enum Between {
    Create { network: NewShared },
    Change { id: String, revision: String, change: SharedEdit },
    /// One that another node has just made may still be on its way, and it is waited for.
    /// `name` says what will come with it. Before the other node has made it there is no `id` yet, and it can only be looked at.
    Accept { #[serde(default)] id: String, name: String },
    /// This node leaves it, once nothing here is on it.
    Leave { id: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guest {
    id: u32,
    /// All its cards as they were shown, those that wait for its next start if some do. If they are others by now, nothing is done.
    had: Vec<Value>,
    /// All its cards as they have to be.
    networks: Vec<Value>,
}

// ---- What is known of the last one ----

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Waits,
    Doing,
    /// Done, and it undoes itself unless somebody confirms it.
    Confirm,
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
struct Told {
    text: String,
    state: Stage,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u32>,
    /// Why it failed, or what waits for the next start of a machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct Shown {
    by: String,
    ended: bool,
    /// The change of the networks that waits to be confirmed, and whether a person has to do it.
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm: Option<Value>,
    steps: Vec<Told>,
}

/// How the last order goes. Only one is done at a time.
#[derive(Default)]
pub struct Board {
    shown: Mutex<Option<Shown>>,
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Board {
    fn change(&self, f: impl FnOnce(&mut Shown)) {
        if let Some(s) = self.shown.lock().unwrap().as_mut() {
            f(s);
        }
    }

    fn step(&self, i: usize, state: Stage, note: Option<String>) {
        self.change(|s| {
            s.steps[i].state = state;
            s.steps[i].note = note;
        });
    }
}

/// If the task is cut, it is not said for ever that it goes on.
struct Ends<'a>(&'a Board);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.change(|s| (s.ended, s.confirm) = (true, None));
    }
}

// ---- Before anything is done ----

enum Work {
    /// `person`: it has a risk, and whoever confirms it has to have looked.
    Networks { revision: String, intent: Value, person: bool },
    Between(Between),
    /// `bound`: the limits of whoever asks. What was waiting for its next start comes with its cards, and it may be larger.
    Machine { id: u32, had: Vec<Card>, cards: Vec<Card>, bound: Bound },
    Container { id: u32, had: Vec<BoxNetwork>, cards: Vec<BoxNetwork> },
    /// What was left until nobody used it.
    Remove { networks: BTreeSet<String>, bonds: BTreeSet<String> },
}

struct Step {
    text: String,
    id: Option<u32>,
    work: Work,
}

#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    /// What the networks of this node do, as `POST /networks/preview` says it.
    impact: Value,
    /// What changes at once in each machine, and what waits.
    guests: Vec<Value>,
    /// What cannot be, each thing in words.
    problems: Vec<String>,
}

const GROUP: &str = "oxn-";

fn named(list: &Value) -> BTreeSet<String> {
    list.as_array().into_iter().flatten().filter_map(|n| n["name"].as_str().map(String::from)).collect()
}

fn list(names: &BTreeSet<String>) -> String {
    names.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
}

fn cards<T: serde::de::DeserializeOwned>(all: Vec<Value>) -> Result<Vec<T>> {
    all.into_iter().map(|c| serde_json::from_value(c).map_err(|e| Error::bad(format!("That is not a network card: {e}")))).collect()
}

fn of_box(n: &BoxNetwork) -> String {
    match n {
        BoxNetwork::Nat { .. } => "NAT".into(),
        BoxNetwork::Named { network, .. } => network.clone(),
    }
}

fn of_machine(n: &Network) -> String {
    match n {
        Network::User { .. } => "NAT".into(),
        Network::Bridge { bridge, .. } => bridge.clone(),
        Network::Named { network, .. } => network.clone(),
    }
}

/// `web: from office to cams`, with what is the same in both left out.
fn moved(name: &str, had: Vec<String>, mut has: Vec<String>) -> String {
    let mut left = vec![];
    for h in had {
        match has.iter().position(|x| *x == h) {
            Some(i) => drop(has.remove(i)),
            None => left.push(h),
        }
    }
    match (left.join(", "), has.join(", ")) {
        (from, to) if from.is_empty() && to.is_empty() => format!("Change the cards of {name}"),
        (from, to) if from.is_empty() => format!("Connect {name} to {to}"),
        (from, to) if to.is_empty() => format!("Disconnect {name} from {from}"),
        (from, to) => format!("Move {name} from {from} to {to}"),
    }
}

/// The networks as they are first, with those that go away and are still used, and what is left to take away at the end.
fn first(now: &Value, wanted: &Value, node: &str, used: &BTreeSet<String>) -> (Value, BTreeSet<String>, BTreeSet<String>) {
    let (mut intent, stay) = (wanted.clone(), named(&wanted["networks"]));
    let going: Vec<_> = now["networks"].as_array().into_iter().flatten().filter(|n| n["name"].as_str().is_some_and(|x| !stay.contains(x) && used.contains(x))).cloned().collect();
    let on: BTreeSet<_> = going.iter().filter_map(|n| n["kind"]["vlan"]["interfaces"][node].as_str()?.strip_prefix(GROUP).map(String::from)).collect();
    let is = |b: &Value, name: &str| b["node"] == node && b["name"] == name;
    let has = |name: &str| wanted["bonds"].as_array().into_iter().flatten().any(|b| is(b, name));
    let bonds: Vec<_> = now["bonds"].as_array().into_iter().flatten().filter(|b| b["node"] == node && b["name"].as_str().is_some_and(|x| on.contains(x) && !has(x))).cloned().collect();
    let names = (named(&going.clone().into()), named(&bonds.clone().into()));
    for (field, more) in [("networks", going), ("bonds", bonds)] {
        if more.is_empty() {
            continue;
        }
        let mut all = intent[field].as_array().cloned().unwrap_or_default();
        all.extend(more);
        intent[field] = all.into();
    }
    (intent, names.0, names.1)
}

fn over_networks() -> Result<()> {
    if me().access.may(NetworksManage, What::Node) { Ok(()) } else { Err(lacking(Some(NetworksManage))) }
}

/// Each one asks for the same as by itself. What somebody does not see answers like what does not exist.
fn over_guest(id: u32) -> Result<()> {
    let access = &me().access;
    if !access.sees(id) {
        return Err(Error::not_found(format!("{} {id} does not exist", if is_box(id) { "Container" } else { "Machine" })));
    }
    if access.may(VmConfigure, What::Machine(id)) { Ok(()) } else { Err(lacking(Some(VmConfigure))) }
}

const CHANGED: &str = "Somebody changed the network cards of";

/// Everything that can be known before touching anything. What cannot be is said together, and not one thing each time; without
/// permission it ends at once.
async fn plan(app: &App, d: Drawing) -> Result<Plan> {
    let m = &app.manager;
    if d.networks.is_none() && d.between.is_empty() && d.guests.is_empty() {
        return Err(Error::bad("There is nothing drawn"));
    }
    if d.guests.len() + d.between.len() > MOST {
        return Err(Error::bad(format!("At most {MOST} machines and networks between nodes can change at once: apply a part of it first")));
    }
    if d.networks.is_some() || !d.between.is_empty() {
        over_networks()?;
    }
    let ids: BTreeSet<_> = d.guests.iter().map(|g| g.id).collect();
    if ids.len() != d.guests.len() {
        return Err(Error::bad("A machine is twice in the order"));
    }
    ids.iter().try_for_each(|id| over_guest(*id))?;

    let mut p = Plan::default();
    let state = match net(app) {
        Ok(net) => net.call("GET", "/v1/vm/state", &Value::Null, 15).await,
        Err(e) => Err(e),
    };
    let state = match state {
        Ok(s) => Some(s),
        // Who only goes to NAT does not need it.
        Err(_) if d.networks.is_none() && d.between.is_empty() => None,
        Err(e) => return Err(e),
    };
    if state.as_ref().is_some_and(|s| !s["pending"].is_null()) {
        return Err(Error::conflict("There is a change of the networks that nobody has kept yet: keep it or undo it first"));
    }
    let wanted = d.networks.as_ref().map(|n| &n.intent).or(state.as_ref().map(|s| &s["intent"]));
    let mut there = wanted.map(|i| named(&i["networks"]));
    if let Some(t) = &mut there {
        t.extend(named(&m.shared_names()));
        t.extend(d.between.iter().filter_map(|b| match b {
            Between::Create { network } => Some(network.name().to_string()),
            Between::Accept { name, .. } => Some(name.clone()),
            _ => None,
        }));
    }
    let stay = wanted.map(|i| named(&i["networks"])).unwrap_or_default();
    let going: BTreeSet<_> = state.iter().flat_map(|s| named(&s["intent"]["networks"])).filter(|n| !stay.contains(n)).collect();

    let (mut guests, mut kept) = (vec![], BTreeSet::new());
    for g in d.guests {
        let id = g.id;
        // They are large, and a debug build has no room in the stack for all of them one inside another.
        match Box::pin(guest(app, g, there.as_ref(), &going)).await {
            Ok((step, told, uses)) => {
                kept.extend(uses.into_iter().map(|n| (id, n)));
                p.guests.push(told);
                guests.push(step);
            }
            Err(e) if e.status == axum::http::StatusCode::FORBIDDEN => return Err(e),
            Err(e) => p.problems.push(e.message),
        }
    }
    let mut remove = None;
    if let (Some(n), Some(state)) = (d.networks, state) {
        let mut used = BTreeSet::new();
        for port in state["ports"].as_array().into_iter().flatten() {
            let (vm, on) = (port["vm"].as_str().unwrap_or_default(), port["network"].as_str().unwrap_or_default().to_string());
            if !going.contains(&on) {
                continue;
            }
            let id = vm.strip_prefix("vm-").and_then(|v| v.parse::<u32>().ok());
            if !id.is_some_and(|id| ids.contains(&id) && !kept.contains(&(id, on.clone()))) {
                p.problems.push(format!("{on} cannot go away: {} is on it", id.filter(|id| me().access.sees(*id)).and_then(|id| name_of(app, id)).unwrap_or_else(|| "a machine that you do not see".into())));
            }
            used.insert(on);
        }
        let (intent, networks, bonds) = first(&state["intent"], &n.intent, state["node"].as_str().unwrap_or_default(), &used);
        m.check_groups(&net(app)?, &n.intent).await.unwrap_or_else(|e| p.problems.push(e.message));
        if state["revision"].as_str() != Some(&n.revision) {
            p.problems.push("Somebody changed the networks in the meantime. Look at them again before going on.".into());
        } else if p.problems.is_empty() {
            match net(app)?.call("POST", "/v1/vm/preview", &json!({ "revision": n.revision, "intent": intent }), 30).await {
                Ok(v) => p.impact = v,
                Err(e) => p.problems.push(e.message),
            }
        }
        let person = p.impact["risks"].as_array().is_some_and(|r| !r.is_empty());
        if person && !d.accept_risk {
            p.problems.push("The node could be left out of reach: that has to be accepted first".into());
        }
        if intent != state["intent"] {
            p.steps.push(Step { text: "Change the networks of this node".into(), id: None, work: Work::Networks { revision: n.revision, intent, person } });
        }
        if !networks.is_empty() {
            remove = Some(Step { text: format!("Delete {}", list(&networks)), id: None, work: Work::Remove { networks, bonds } });
        }
    }
    let (leave, come): (Vec<_>, Vec<_>) = d.between.into_iter().partition(|b| matches!(b, Between::Leave { .. }));
    let shared = m.shared_view().await;
    let called = |id: &str| shared["networks"].as_array().into_iter().flatten().find(|n| n["id"] == id).and_then(|n| n["definition"]["name"].as_str().map(String::from));
    let between = |b: Between| {
        let text = match &b {
            Between::Create { network } => format!("Create {} between nodes", network.name()),
            Between::Change { id, .. } => format!("Change {}", called(id).unwrap_or_else(|| "a network between nodes".into())),
            Between::Accept { name, .. } => format!("Accept {name}"),
            Between::Leave { id } => format!("Leave {}", called(id).unwrap_or_else(|| "a network between nodes".into())),
        };
        Step { text, id: None, work: Work::Between(b) }
    };
    p.steps.extend(come.into_iter().map(between));
    p.steps.extend(guests);
    p.steps.extend(leave.into_iter().map(between));
    p.steps.extend(remove);
    Ok(p)
}

fn name_of(app: &App, id: u32) -> Option<String> {
    if is_box(id) { app.manager.known_box(id).map(|b| b.settings.name) } else { app.manager.view(id).ok().map(|v| v.settings().name.clone()) }
}

/// What is done with one, what of it waits, and the networks that it goes on using.
async fn guest(app: &App, g: Guest, there: Option<&BTreeSet<String>>, going: &BTreeSet<String>) -> Result<(Step, Value, BTreeSet<String>)> {
    let (m, id) = (&app.manager, g.id);
    let (name, before, after, changes, work) = if is_box(id) {
        let (had, new) = (cards::<BoxNetwork>(g.had)?, cards::<BoxNetwork>(g.networks)?);
        let now = settings_of(m, id).await?;
        if now.networks != had {
            return Err(Error::conflict(format!("{CHANGED} {} in the meantime", now.name)));
        }
        let next = BoxSettings { networks: new.clone(), ..now.clone() };
        check_reach(Some(&now), &next)?;
        m.check_addresses(Some(id), &crate::manager::boxes::written(&now), &crate::manager::boxes::written(&next))?;
        let on = m.known_box(id).is_some_and(|b| b.state != oxhive_box::proto::State::Stopped);
        let why = on.then_some("A container has the cards that it started with");
        let changes = json!([{ "text": "Its network cards", "now": !on, "why": why }]);
        (now.name.clone(), had.iter().map(of_box).collect::<Vec<_>>(), new.iter().map(of_box).collect::<Vec<_>>(), changes, Work::Container { id, had, cards: new })
    } else {
        let (had, new) = (cards::<Card>(g.had)?, cards::<Card>(g.networks)?);
        let (view, (now, _)) = (m.view(id)?, m.in_front(id, true)?);
        if json!(now.networks) != json!(had) {
            return Err(Error::conflict(format!("{CHANGED} {} in the meantime", now.name)));
        }
        let mut next = Settings { networks: new.clone(), ..now.clone() };
        door::settings(Some(view.settings()), &mut next)?;
        next.validate().map_err(|e| Error { message: format!("{}: {}", now.name, e.message), ..e })?;
        m.check_addresses(Some(id), &crate::api::had_addresses(&view), &crate::manager::ports::written(&next))?;
        let bound = Bound::on(app, id);
        bound.check(Grows::settings(&next))?;
        let changes = m.preview(id, next).await?["changes"].take();
        let of = |l: &[Card]| l.iter().map(|c| of_machine(&c.network)).collect::<Vec<_>>();
        (now.name, of(&had), of(&new), changes, Work::Machine { id, had, cards: new, bound })
    };
    if let Some(n) = after.iter().find(|n| *n != "NAT" && !before.contains(n) && there.is_some_and(|t| !t.contains(*n))) {
        return Err(Error::conflict(format!("{name} cannot go to {n}: there is no network with that name on this node")));
    }
    // It goes on using it until it starts again, and until then it cannot be deleted.
    let late = changes.as_array().into_iter().flatten().any(|c| c["now"] == false);
    if let Some(n) = before.iter().find(|n| late && going.contains(*n)) {
        return Err(Error::conflict(format!("{n} cannot go away yet: {name} uses it until it is stopped. Stop it first, or leave {n} for later")));
    }
    let uses = after.iter().cloned().collect();
    Ok((Step { text: moved(&name, before, after), id: Some(id), work }, json!({ "id": id, "name": name, "changes": changes }), uses))
}

// ---- What is done ----

/// Changes the networks, and waits until somebody keeps the change or it undoes itself.
async fn networks(m: &Manager, net: &Net, i: usize, body: Value, person: bool) -> Result<()> {
    let state = async || net.call("GET", "/v1/vm/state", &Value::Null, 15).await;
    let (from, mut waited) = (body["change"]["revision"].clone(), false);
    net.call("POST", "/v1/vm/change", &body, 90).await?;
    m.networks_changed();
    let mut now = state().await?;
    let after = now["revision"].clone();
    if !now["pending"].is_null() {
        waited = true;
        m.drawing.step(i, Stage::Confirm, None);
        m.drawing.change(|s| s.confirm = Some(json!({ "id": now["pending"]["id"], "person": person })));
        let end = Instant::now() + Duration::from_secs(CONFIRM_SECS + 120);
        while !now["pending"].is_null() {
            if Instant::now() > end {
                return Err(Error::conflict("It is not known whether the change of the networks stays"));
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            // While it undoes itself the module may not answer.
            now = state().await.unwrap_or(now);
        }
        m.drawing.change(|s| s.confirm = None);
        m.networks_changed();
    }
    if now["revision"] != after || (waited && now["revision"] == from) {
        return Err(Error::conflict("The change of the networks was undone, because nobody confirmed that the node could still be reached"));
    }
    m.check_ports();
    m.ports_told().await
}

/// Until the other node has told this one.
async fn invited(m: &Manager, id: &str, name: &str) -> Result<()> {
    for _ in 0..60 {
        if let Some(n) = m.shared_view().await["networks"].as_array().into_iter().flatten().find(|n| n["id"] == id) {
            // What was looked at is what is accepted.
            return if n["definition"]["name"] == name { Ok(()) } else { Err(Error::conflict("It is another network between nodes: look at it in Networks")) };
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Err(Error::conflict("The other node has not told this one about that network yet"))
}

/// What waits for the next start of the machine, if something does.
async fn does(m: &Arc<Manager>, i: usize, work: Work) -> Result<Option<String>> {
    match work {
        Work::Networks { revision, intent, person } => {
            let net = m.net().ok_or_else(|| Error::conflict("The network module is not configured on this node"))?;
            networks(m, &net, i, json!({ "change": { "revision": revision, "intent": intent }, "accept_risk": person, "confirm_secs": CONFIRM_SECS }), person).await?;
        }
        Work::Remove { networks: gone, bonds } => {
            let net = m.net().ok_or_else(|| Error::conflict("The network module is not configured on this node"))?;
            // That nobody is on them any more.
            m.check_ports();
            m.ports_told().await?;
            let now = net.call("GET", "/v1/vm/state", &Value::Null, 15).await?;
            let mut intent = now["intent"].clone();
            for (field, names) in [("networks", &gone), ("bonds", &bonds)] {
                // A node without groups of cards does not say that field, and to ask for it by its name would write it.
                if let Some(all) = intent.get_mut(field).and_then(Value::as_array_mut) {
                    all.retain(|x| !x["name"].as_str().is_some_and(|n| names.contains(n)));
                }
            }
            let edit = json!({ "revision": now["revision"], "intent": intent });
            let risks = net.call("POST", "/v1/vm/preview", &edit, 30).await?["risks"].take();
            if let Some(r) = risks.as_array().filter(|r| !r.is_empty()) {
                let r: Vec<_> = r.iter().filter_map(Value::as_str).collect();
                return Err(Error::conflict(format!("Delete it in Networks, where what it risks is asked: {}", r.join(". "))));
            }
            networks(m, &net, i, json!({ "change": edit, "accept_risk": false, "confirm_secs": CONFIRM_SECS }), false).await?;
        }
        Work::Between(b) => {
            // A machine made a moment ago is already a card of its network.
            let _ = m.ports_told().await;
            match b {
                Between::Create { network } => drop(m.create_shared(network).await?),
                Between::Change { id, revision, change } => m.edit_shared(&id, &revision, change)?,
                Between::Accept { id, name } => {
                    invited(m, &id, &name).await?;
                    m.accept_shared(&id).await?;
                }
                Between::Leave { id } => m.leave_shared(&id)?,
            }
            m.check_ports();
            m.ports_told().await?;
        }
        Work::Machine { id, had, cards, bound } => {
            let (now, revision) = m.in_front(id, true)?;
            if json!(now.networks) != json!(had) {
                return Err(Error::conflict(format!("{CHANGED} it in the meantime")));
            }
            let next = Settings { networks: cards, ..now };
            let _turn = bound.turn(Grows::settings(&next)).await?;
            return careful::seen(Some(revision), Box::pin(m.change(id, next))).await.map(|said| said.filter(|s| s.contains("From its next start")));
        }
        Work::Container { id, had, cards } => {
            let _one = m.changing_box().await;
            let now = settings_of(m, id).await?;
            if now.networks != had {
                return Err(Error::conflict(format!("{CHANGED} it in the meantime")));
            }
            let on = m.known_box(id).is_some_and(|b| b.state != oxhive_box::proto::State::Stopped);
            m.change_box::<()>(Ask::Update { id, settings: BoxSettings { networks: cards, ..now } }, 60).await?;
            return Ok(on.then(|| "From its next start".into()));
        }
    }
    Ok(None)
}

/// One after another, and none after one that fails: what comes later may count on it.
async fn all(m: Arc<Manager>, steps: Vec<Step>) -> Result<Option<String>> {
    let _ends = Ends(&m.drawing);
    let texts: Vec<_> = steps.iter().map(|s| s.text.clone()).collect();
    note("steps", texts.clone());
    let mut waits = vec![];
    for (i, s) in steps.into_iter().enumerate() {
        m.drawing.step(i, Stage::Doing, None);
        // The record is of the whole order, and not of its last piece.
        match Doing::told().run(Box::pin(does(&m, i, s.work))).await {
            Ok(said) => {
                waits.extend(said.as_ref().map(|said| format!("{}: {said}", s.text)));
                m.drawing.step(i, Stage::Done, said);
            }
            Err(e) => {
                m.drawing.step(i, Stage::Failed, Some(e.message.clone()));
                note("done", i);
                let rest = if i + 1 < texts.len() { format!(". Not tried: {}", texts[i + 1..].join("; ")) } else { String::new() };
                return Err(Error { message: format!("{i} of {} done. {}: {}{rest}", texts.len(), s.text, e.message), ..e });
            }
        }
    }
    note("done", texts.len());
    Ok((!waits.is_empty()).then(|| waits.join(". ")))
}

// ---- Routes ----

/// What it would do, in order, and everything that keeps it from being done.
pub async fn check(State(app): State<App>, Json(mut d): Json<Drawing>) -> Result<Json<Value>> {
    // Here it is only said.
    d.accept_risk = true;
    let p = Box::pin(plan(&app, d)).await?;
    let steps: Vec<_> = p.steps.iter().map(|s| json!({ "text": s.text, "id": s.id })).collect();
    Ok(Json(json!({ "steps": steps, "networks": p.impact, "guests": p.guests, "problems": p.problems })))
}

pub async fn draw(State(app): State<App>, Json(d): Json<Drawing>) -> Result<Accepted> {
    let turn = app.manager.drawing.turn.clone().try_lock_owned().map_err(|_| Error::conflict("Another drawing is being applied on this node: wait until it ends"))?;
    if d.between.iter().any(|b| matches!(b, Between::Accept { id, .. } if id.is_empty())) {
        return Err(Error::bad("It is not known yet which network between nodes has to be accepted"));
    }
    let p = Box::pin(plan(&app, d)).await?;
    if !p.problems.is_empty() {
        return Err(Error::conflict(p.problems.join(". ")));
    }
    if p.steps.is_empty() {
        return Err(Error::bad("There is nothing to change"));
    }
    let steps = p.steps.iter().map(|s| Told { text: s.text.clone(), state: Stage::Waits, id: s.id, note: None }).collect();
    *app.manager.drawing.shown.lock().unwrap() = Some(Shown { by: me().user.clone(), ended: false, confirm: None, steps });
    Ok(app.run("draw the networks", None, move |m| async move {
        let _turn = turn;
        all(m, p.steps).await
    }))
}

/// How the last one goes, or null. Only for whoever gave the order and for those who see the whole node: it names machines.
pub async fn last(State(app): State<App>) -> Json<Value> {
    let shown = app.manager.drawing.shown.lock().unwrap().clone();
    let me = me();
    Json(json!(shown.filter(|s| me.access.everywhere() || s.by == me.user)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_away_waits_until_nobody_uses_it() {
        let net = |name: &str, on: &str| json!({ "name": name, "kind": { "vlan": { "vlan": 20, "interfaces": { "a": on } } } });
        let now = json!({ "networks": [net("old", "oxn-up"), net("free", "eno3"), net("lan", "eno2")], "bonds": [{ "node": "a", "name": "up", "cards": ["eno4", "eno5"] }] });
        let wanted = json!({ "networks": [net("new", "eno2")] });
        let (first, networks, bonds) = first(&now, &wanted, "a", &["old".to_string()].into());
        assert_eq!(named(&first["networks"]), ["new", "old"].map(String::from).into());
        assert_eq!(named(&first["bonds"]), ["up".to_string()].into(), "what it is on stays with it");
        assert_eq!((networks, bonds), (["old".to_string()].into(), ["up".to_string()].into()));
        assert_eq!(super::first(&now, &wanted, "a", &BTreeSet::new()).0, wanted, "in one step if nobody is on it");
    }

    #[test]
    fn a_move_is_said_in_words() {
        let say = |a: &[&str], b: &[&str]| moved("web", a.iter().map(|s| s.to_string()).collect(), b.iter().map(|s| s.to_string()).collect());
        assert_eq!(say(&["office"], &["cams"]), "Move web from office to cams");
        assert_eq!(say(&["office"], &["office", "cams"]), "Connect web to cams");
        assert_eq!(say(&["office", "NAT"], &["NAT"]), "Disconnect web from office");
        assert_eq!(say(&["office"], &["office"]), "Change the cards of web");
    }
}
