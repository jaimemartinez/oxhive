//! Asking for machines without knowing about them: the catalogue, the requests, and who says yes. What is written
//! down is in `manager/requests.rs`, and the end that each machine gets in `manager/actions/end.rs`.
//!
//! What a card gives was decided by the administrator who wrote it, so the node makes it by itself and not with
//! the permissions of whoever asks. Those are only what lets them ask, and they are looked at again when it is approved.

use crate::manager::careful::{along_here, mark};
use crate::access::{Permission::*, Rights, What};
use crate::advice;
use crate::api::{Accepted, App};
use crate::auth::{Identity, Standing};
use crate::calendar::{Day, Hour, Zone};
use crate::error::{Error, Result};
use crate::manager::actions::{EndView, Ending};
use crate::manager::requests::{Asked, NewOffer, Offer, Stage, Wanted};
use crate::projects::{Bound, Size, Step};
use crate::tasks::now;
use crate::users_api::me;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// When a machine is shut down on its last day.
const HOUR: &str = "20:00";
/// How much longer one gets at once when its card is not in the catalogue any more. Somebody has to approve it.
const WITHOUT_CARD: u32 = 90;

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/catalogue", get(catalogue))
        .route("/catalogue/{offer}", put(set_offer).delete(remove_offer))
        .route("/requests", get(list).post(ask))
        .route("/requests/price", post(price))
        .route("/requests/longer", post(longer))
        .route("/requests/{request}", delete(withdraw))
        .route("/requests/{request}/approve", post(approve))
        .route("/requests/{request}/refuse", post(refuse))
}

fn forbidden(m: &str) -> Error {
    Error { status: StatusCode::FORBIDDEN, message: m.into() }
}

fn hour() -> Hour {
    HOUR.to_string().try_into().expect("it is an hour")
}

/// Whoever could make it directly does not wait for anybody.
fn makes(r: &Rights, project: &str) -> bool {
    r.may(VmCreate, What::Node) || r.may(VmCreate, What::Project(project))
}

async fn blocked<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(along_here(work)).await?
}

// ---- The catalogue ----

async fn catalogue(State(app): State<App>) -> Result<Json<Value>> {
    let me = me();
    let all = me.access.rules();
    let mut out = vec![];
    for (id, o) in app.manager.offers()? {
        let mine: Vec<&String> = o.projects.keys().filter(|t| me.access.over_project(VmAsk, t)).collect();
        if mine.is_empty() && !all {
            continue;
        }
        let zone = Zone::named(&o.zone).ok();
        let last = zone.as_ref().and_then(|z| z.day(now())?.plus(o.days));
        let first = zone.as_ref().and_then(|z| z.day(now())?.plus(1));
        let approval = |t: &str| o.projects[t].approval && !makes(&me.access, t);
        let mut v = json!({
            "id": id, "name": o.name, "about": o.about, "sizes": o.sizes, "days": o.days, "zone": o.zone, "hour": HOUR, "first": first, "last": last, "key": app.manager.offer_takes_key(&o),
            "projects": mine.iter().map(|t| json!({ "tag": t, "approval": approval(t) })).collect::<Vec<_>>(),
            "wrong": app.manager.original(&o).err().map(|e| if all { e.message } else { "It gives nothing now. An administrator has to look at it".into() }),
        });
        if all {
            v["places"] = json!(o.projects);
            v["template"] = app.manager.offer_template(&o);
            v["revision"] = mark(&o).into();
        }
        out.push(v);
    }
    Ok(Json(json!({ "offers": out })))
}

async fn set_offer(State(app): State<App>, Path(offer): Path<String>, Json(n): Json<NewOffer>) -> Result<StatusCode> {
    blocked(move || app.manager.set_offer(&offer, n)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_offer(State(app): State<App>, Path(offer): Path<String>) -> Result<StatusCode> {
    app.manager.remove_offer(&offer)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- What it costs ----

/// Of each one in a month, as the module of the advice counts them; null if it is not there or does not know.
async fn prices(app: &App, sizes: &[(u64, u64)]) -> Value {
    if sizes.is_empty() {
        return Value::Null;
    }
    let body = json!({ "machines": sizes.iter().map(|(memory_mib, disk_gib)| json!({ "memory_mib": memory_mib, "disk_gib": disk_gib })).collect::<Vec<_>>() });
    advice::price(app, &body).await.unwrap_or(Value::Null)
}

/// The price of one, with what could not be counted beside it.
fn price_of(all: &Value, i: usize) -> Value {
    match all["months"].get(i) {
        Some(month) if !month.is_null() => json!({ "month": month, "currency": all["currency"], "missing": all["missing"] }),
        _ => Value::Null,
    }
}

/// What the disks alone cost, in words.
fn space_of(price: &Value) -> Option<String> {
    Some(format!("{:.2} {}", price["month"]["space"].as_f64()?, price["currency"].as_str()?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriceAsked {
    /// The card of the catalogue.
    offer: String,
    project: String,
    /// Name of one of the sizes of the card.
    size: String,
}

async fn price(State(app): State<App>, Json(p): Json<PriceAsked>) -> Result<Json<Value>> {
    let o = card(&app, &me(), &p.offer, &p.project)?;
    let size = o.size(&p.size)?;
    let disk = app.manager.offer_disk(&o)?;
    let fits = Bound::of_project(&app, &p.project).check(Step::Create(Size::of_new(size.cores, size.memory_mib, disk)));
    let all = prices(&app, &[(size.memory_mib, disk)]).await;
    Ok(Json(json!({ "price": price_of(&all, 0), "disk_gib": disk, "no_room": fits.err().map(|e| e.message) })))
}

// ---- Asking ----

/// A card that they may use for that project. One that they may not is as if it were not there.
fn card(app: &App, who: &Identity, offer: &str, project: &str) -> Result<Offer> {
    let o = app.manager.offered(offer)?;
    if !o.projects.contains_key(project) || !who.access.over_project(VmAsk, project) {
        return Err(Error::not_found("That card is not in the catalogue of that project"));
    }
    Ok(o)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewRequest {
    /// The card of the catalogue.
    offer: String,
    /// The project that it is for, by its tag.
    project: String,
    /// Name of one of the sizes of the card.
    size: String,
    /// The name of the machine.
    name: String,
    /// Its last day.
    until: Day,
    /// What it is for.
    why: String,
    /// A public SSH key that opens it, if its card takes one.
    #[serde(default)]
    key: Option<String>,
}

async fn ask(State(app): State<App>, Json(n): Json<NewRequest>) -> Result<Response> {
    let me = me();
    let (o, now) = (card(&app, &me, &n.offer, &n.project)?, now());
    let size = o.size(&n.size)?.clone();
    o.check_day(n.until, now)?;
    let key = n.key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    app.manager.check_offered(&o, &size, &n.name, key.is_some())?;
    let step = Step::Create(Size::of_new(size.cores, size.memory_mib, app.manager.offer_disk(&o)?));
    Bound::of_project(&app, &n.project).check(step)?;
    let waits = o.projects[&n.project].approval && !makes(&me.access, &n.project);
    let what = Wanted::Machine { offer: n.offer, stamp: o.stamp()?, size, name: n.name, until: n.until, key };
    let id = app.manager.add_request(&me.user, &n.project, what, &n.why, now)?;
    crate::audit::note("request", id.clone());
    if waits {
        return Ok(Json(json!({ "request": id, "waiting": true })).into_response());
    }
    Ok(at_once(&app, &id, &me.user).await?.into_response())
}

/// Of one that waits for nobody: if it cannot be made now, it does not stay waiting.
async fn at_once(app: &App, id: &str, by: &str) -> Result<Accepted> {
    let made = make(app, id, None, None).await;
    if made.is_err() {
        let _ = app.manager.withdraw_request(id, by, now());
    }
    made
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeepLonger {
    /// Number of the machine.
    vm: u32,
    /// Its new last day.
    until: Day,
    /// Why it is still needed.
    why: String,
}

async fn longer(State(app): State<App>, Json(n): Json<KeepLonger>) -> Result<Json<Value>> {
    let (me, now) = (me(), now());
    let gone = || Error::not_found("That machine does not exist, or has no end");
    let end = app.manager.end_of(n.vm).filter(|_| me.access.sees(n.vm)).ok_or_else(gone)?;
    if !me.access.may(VmPower, What::Machine(n.vm)) || !me.access.over_project(VmAsk, &end.project) {
        return Err(forbidden("You may not ask to keep this machine longer"));
    }
    let approval = match app.manager.offered(&end.offer) {
        Ok(o) if o.projects.contains_key(&end.project) => {
            o.check_day(n.until, now)?;
            o.projects[&end.project].approval
        }
        // Nobody says any more how long they may be.
        _ => {
            let today = Zone::named(&end.zone).map_err(Error::conflict)?.day(now);
            if today.is_none_or(|t| n.until <= t || t.plus(WITHOUT_CARD).is_none_or(|last| n.until > last)) {
                return Err(Error::bad(format!("Its card is not in the catalogue any more: choose a day after today and within {WITHOUT_CARD} days")));
            }
            true
        }
    };
    if n.until <= end.date {
        return Err(Error::bad("It already has that day, or a later one"));
    }
    let (view, uid) = (app.manager.view(n.vm)?, app.manager.identity_of(n.vm).ok_or_else(gone)?);
    let what = Wanted::Longer { uid, id: n.vm, name: view.settings().name.clone(), until: n.until };
    let id = app.manager.add_request(&me.user, &end.project, what, &n.why, now)?;
    crate::audit::note("request", id.clone());
    let waits = approval && !makes(&me.access, &end.project);
    if !waits {
        let _ = at_once(&app, &id, &me.user).await?;
    }
    Ok(Json(json!({ "request": id, "waiting": waits })))
}

async fn withdraw(State(app): State<App>, Path(request): Path<String>) -> Result<StatusCode> {
    app.manager.withdraw_request(&request, &me().user, now())?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Deciding ----

/// One that they may decide about: never one of their own.
fn to_decide(app: &App, id: &str) -> Result<(std::sync::Arc<Identity>, Asked)> {
    let me = me();
    let r = app.manager.requests(now())?.remove(id).filter(|r| me.access.over_project(VmApprove, &r.project));
    let r = r.ok_or_else(|| Error::not_found("That request does not exist"))?;
    if r.by == me.user {
        return Err(forbidden("Nobody decides about what they asked for: somebody else has to"));
    }
    // The request is forgotten some day, and the log is not.
    let (Wanted::Machine { name, .. } | Wanted::Longer { name, .. }) = &r.what;
    crate::audit::note("asked", name.as_str());
    crate::audit::note("by", r.by.as_str());
    Ok((me, r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    /// An earlier last day than the one that was asked for.
    #[serde(default)]
    until: Option<Day>,
}

async fn approve(State(app): State<App>, Path(request): Path<String>, Json(a): Json<Approval>) -> Result<Response> {
    let (me, _) = to_decide(&app, &request)?;
    Ok(make(&app, &request, Some(&me.user), a.until).await?.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    /// Whoever asked reads it.
    why: String,
}

async fn refuse(State(app): State<App>, Path(request): Path<String>, Json(r): Json<Refusal>) -> Result<StatusCode> {
    let (me, _) = to_decide(&app, &request)?;
    app.manager.refuse_request(&request, &me.user, &r.why, now())?;
    Ok(StatusCode::NO_CONTENT)
}

/// Why what was asked for cannot be made now, although somebody says yes.
fn stale(app: &App, r: &Asked) -> Option<String> {
    let Standing::Has(rights) = app.auth.standing(&r.by) else { return Some("Whoever asked for it is not a user any more, or is disabled".into()) };
    if !rights.over_project(VmAsk, &r.project) {
        return Some("Whoever asked for it may not ask in that project any more".into());
    }
    match &r.what {
        Wanted::Machine { offer, stamp, .. } => match app.manager.offered(offer) {
            Ok(o) if o.stamp().is_ok_and(|s| s == *stamp) => None,
            _ => Some("The card of the catalogue was changed or taken away after it was asked for".into()),
        },
        Wanted::Longer { uid, id, .. } if app.manager.identity_of(*id).as_ref() != Some(uid) => Some("That machine is not here any more".into()),
        Wanted::Longer { id, .. } if !rights.may(VmPower, What::Machine(*id)) => Some("Whoever asked for it may not use that machine any more".into()),
        Wanted::Longer { .. } => None,
    }
}

/// Does what was asked for, once. `by` is who approved it.
async fn make(app: &App, id: &str, by: Option<&str>, until: Option<Day>) -> Result<Accepted> {
    let r = app.manager.requests(now())?.remove(id).ok_or_else(|| Error::not_found("That request does not exist"))?;
    if r.now == Stage::Waiting
        && let Some(why) = stale(app, &r)
    {
        app.manager.lapse_request(id, &why, now())?;
        return Err(Error::conflict(format!("{why}. It has to be asked for again")));
    }
    match &r.what {
        Wanted::Machine { offer, size, name, until: day, .. } => {
            let o = app.manager.offered(offer)?;
            // It may have waited for days.
            o.check_day(until.unwrap_or(*day), now())?;
            app.manager.check_offered(&o, size, name, false)?;
            let disk = app.manager.offer_disk(&o)?;
            let step = Step::Create(Size::of_new(size.cores, size.memory_mib, disk));
            let bound = Bound::of_project(app, &r.project);
            // Without room it goes on waiting: somebody may make some.
            bound.check(step)?;
            let space = space_of(&price_of(&prices(app, &[(size.memory_mib, disk)]).await, 0));
            let r = app.manager.take_request(id, by, until, now())?;
            let (app2, id) = (app.clone(), id.to_string());
            Ok(app.run(&format!("make {} from the catalogue", name.escape_debug()), None, move |_| async move {
                // On its own, so that nobody is asking: the card says what it gets, and not whoever asks.
                let work = tokio::spawn(deliver(app2.clone(), r, o, bound, step, space));
                let made = work.await.unwrap_or_else(|e| Err(Error::from(anyhow::anyhow!("internal failure: {e}"))));
                let said = made.as_ref().map(|(id, uid)| (*id, uid.clone())).map_err(|e| e.message.clone());
                app2.manager.end_request(&id, said, now())?;
                let (vm, _) = made?;
                crate::audit::note("new", vm);
                Ok(())
            }))
        }
        Wanted::Longer { id: vm, until: day, .. } => {
            let end = app.manager.end_of(*vm).ok_or_else(|| Error::conflict("That machine has no end any more"))?;
            if until.unwrap_or(*day) <= end.date {
                return Err(Error::conflict("It already has that day, or a later one"));
            }
            let r = app.manager.take_request(id, by, until, now())?;
            let Wanted::Longer { uid, id: vm, name, until } = r.what else { return Err(Error::conflict("That request is another one now")) };
            let space = space_of(&price_of(&prices(app, &[(0, app.manager.largest_disks(vm)?.iter().sum())]).await, 0));
            let (app2, id) = (app.clone(), id.to_string());
            Ok(app.run(&format!("give {} until {}", name.escape_debug(), until.words()), Some(vm), move |m| async move {
                let given = blocked(move || m.set_end(vm, &Ending { date: until, at: hour(), zone: end.zone, project: end.project, offer: end.offer, space })).await;
                app2.manager.end_request(&id, given.as_ref().map(|()| (vm, uid)).map_err(|e| e.message.clone()), now())?;
                given
            }))
        }
    }
}

/// The machine is given to the project only once it has its end: nobody gets one without it.
async fn deliver(app: App, r: Asked, o: Offer, bound: Bound, step: Step, space: Option<String>) -> Result<(u32, String)> {
    let Wanted::Machine { offer, size, name, until, key, .. } = r.what else { return Err(Error::conflict("That request is not of a machine")) };
    let turn = bound.turn(step).await?;
    let m = &app.manager;
    let id = m.make_offered(&o, &r.project, &size, &name, key.as_deref()).await?;
    let end = Ending { date: until, at: hour(), zone: o.zone, project: r.project.clone(), offer, space };
    let (m2, auth, tags) = (m.clone(), app.auth.clone(), vec![r.project]);
    let given = blocked(move || {
        m2.set_end(id, &end)?;
        auth.accept(id, &tags)?;
        m2.identity_of(id).ok_or_else(|| Error::conflict("The machine has no identity"))
    }).await;
    match given {
        Ok(uid) => {
            drop(turn);
            Ok((id, uid))
        }
        Err(e) => {
            // It has just been made, and nobody was told of it.
            m.delete(id).await.map_err(|x| Error::conflict(format!("{}. The machine {id} was made and could not be taken away: {}", e.message, x.message)))?;
            Err(e)
        }
    }
}

// ---- What is shown ----

/// Those of whoever asks, and those that they decide about. Also the machines that have an end.
async fn list(State(app): State<App>) -> Result<Json<Value>> {
    let (me, now) = (me(), now());
    let person = !me.is_remote();
    let requests = app.manager.requests(now)?;
    let decides = |r: &Asked| person && me.access.over_project(VmApprove, &r.project);
    let shown: Vec<(&String, &Asked)> = requests.iter().filter(|(_, r)| person && r.by == me.user || decides(r)).collect();
    let offers = app.manager.offers()?;
    let mut sizes = vec![];
    let mut at = BTreeMap::new();
    for (id, r) in shown.iter().filter(|(_, r)| r.now == Stage::Waiting) {
        if let Wanted::Machine { offer, size, .. } = &r.what
            && let Some(disk) = offers.get(offer).and_then(|o| app.manager.offer_disk(o).ok())
        {
            at.insert(*id, sizes.len());
            sizes.push((size.memory_mib, disk));
        }
    }
    let all = prices(&app, &sizes).await;
    let card_name = |id: &str| offers.get(id).map_or_else(|| id.to_string(), |o| o.name.clone());
    // One that has the number today may be another machine.
    let is_here = |id: u32, uid: &str| app.manager.identity_of(id).as_deref() == Some(uid) && me.access.sees(id);
    let mut out: Vec<Value> = shown.iter().map(|(id, r)| {
        let mine = r.by == me.user;
        let mut v = json!({ "id": id, "by": r.by, "project": r.project, "why": r.why, "asked": r.asked, "stage": r.now, "mine": mine, "decide": r.now == Stage::Waiting && !mine && decides(r) && me.session.is_some() });
        match &r.what {
            Wanted::Machine { offer, size, name, until, .. } => {
                (v["kind"], v["offer"], v["size"], v["name"], v["until"]) = ("machine".into(), card_name(offer).into(), json!(size), json!(name), json!(until));
                v["price"] = at.get(id).map_or(Value::Null, |i| price_of(&all, *i));
                v["disk_gib"] = at.get(id).map_or(Value::Null, |i| sizes[*i].1.into());
            }
            Wanted::Longer { id: vm, name, until, uid } => {
                (v["kind"], v["name"], v["until"]) = ("longer".into(), json!(name), json!(until));
                v["machine"] = json!(is_here(*vm, uid).then_some(vm));
            }
        }
        match &r.now {
            Stage::Waiting => v["waits_for"] = json!(app.auth.who(|x| x.over_project(VmApprove, &r.project)).into_iter().filter(|n| *n != r.by).collect::<Vec<_>>()),
            Stage::Done { id: vm, uid, .. } => {
                v["machine"] = json!(is_here(*vm, uid).then_some(vm));
                // The number of one that is not here says nothing, and its identity is for the server.
                if let Some(s) = v["stage"].as_object_mut() {
                    s.remove("id");
                    s.remove("uid");
                }
            }
            _ => {}
        }
        if v["decide"] == true {
            // What whoever asks already got in this project.
            let has: Vec<&String> = requests.values().filter(|o| o.by == r.by && o.project == r.project).filter_map(|o| match (&o.what, &o.now) {
                (Wanted::Machine { name, .. }, Stage::Done { id, uid, .. }) if is_here(*id, uid) => Some(name),
                _ => None,
            }).collect();
            v["has"] = json!(has);
        }
        v
    }).collect();
    out.sort_by_key(|v| std::cmp::Reverse(v["asked"].as_u64()));
    Ok(Json(json!({ "requests": out, "ends": ends(&app, &me, &offers, now), "ask": person && me.session.is_some() })))
}

/// The machines that whoever asks sees and that have an end, the first to end before.
fn ends(app: &App, me: &Identity, offers: &BTreeMap<String, Offer>, now: u64) -> Vec<Value> {
    let mut all: Vec<(EndView, Value)> = app.manager.list().iter().filter(|v| me.access.sees(v.id())).filter_map(|v| {
        let e = app.manager.end_of(v.id())?;
        let can = me.session.is_some() && !me.is_remote() && me.access.may(VmPower, What::Machine(v.id())) && me.access.over_project(VmAsk, &e.project);
        let card = offers.get(&e.offer).filter(|o| o.projects.contains_key(&e.project));
        let last = Zone::named(&e.zone).ok().and_then(|z| z.day(now)?.plus(card.map_or(WITHOUT_CARD, |o| o.days)));
        let approval = card.is_none_or(|o| o.projects[&e.project].approval) && !makes(&me.access, &e.project);
        let shown = json!({ "vm": v.id(), "name": v.settings().name, "project": e.project, "end": e, "last": last, "approval": approval, "longer": can });
        Some((e, shown))
    }).collect();
    all.sort_by_key(|(e, _)| e.at);
    all.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_no_price_is_never_zero() {
        assert_eq!(price_of(&Value::Null, 0), Value::Null);
        let all = json!({ "currency": "EUR", "missing": ["The space: its price is not given"], "months": [{ "hardware": 2.0, "energy": null, "space": null }] });
        assert_eq!(price_of(&all, 1), Value::Null);
        let one = price_of(&all, 0);
        assert_eq!((one["month"]["hardware"].as_f64(), space_of(&one)), (Some(2.0), None));
        assert_eq!(space_of(&json!({ "month": { "space": 1.204 }, "currency": "EUR" })).unwrap(), "1.20 EUR");
        assert_eq!(hour().minutes(), 20 * 60);
    }
}
