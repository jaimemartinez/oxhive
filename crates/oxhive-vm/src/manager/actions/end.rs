//! The end of a machine that came from the catalogue: a rule of its project and not of a person, so it goes on when
//! whoever asked for it leaves. It tells before, shuts it down when its time comes and keeps it off until somebody
//! gives it more time. It deletes nothing.

use super::*;

/// With whose permission it works in `People`. No user is called like this.
pub(super) const PROJECT: &str = "";
const WEEK: u64 = 7 * 86400;
const DAY: u64 = 86400;
/// What its system has to shut down before it is said that it is still on.
const CLOSING: u64 = 300;
/// How often it is said again that one that has ended still takes space.
const MONTH: u64 = 30 * DAY;
const MOST_ENDS: usize = 5000;

/// What was decided for one machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Ending {
    pub date: Day,
    pub at: Hour,
    pub zone: String,
    pub project: String,
    /// The card of the catalogue that it came from.
    pub offer: String,
    /// What its disks cost in a month, in words, if there was a price.
    pub space: Option<String>,
}

/// The same, as it is now.
#[derive(Clone, Debug, Serialize)]
pub struct EndView {
    pub date: Day,
    /// Unix seconds; none if this node does not know the zone.
    pub at: Option<u64>,
    pub text: String,
    pub ended: bool,
    /// Somebody who decides about everybody stopped it.
    pub paused: bool,
    #[serde(skip)]
    pub project: String,
    #[serde(skip)]
    pub offer: String,
    #[serde(skip)]
    pub zone: String,
}

impl Rule {
    pub(super) fn is_end(&self) -> bool {
        matches!(self.when, When::End { .. })
    }

    /// When its time came, if it has.
    fn ended(&self, now: u64) -> Option<u64> {
        if !self.is_end() || self.paused {
            return None;
        }
        self.when.last(&Zone::named(&self.zone).ok()?, now).map(|e| e.at).filter(|at| self.skip != Some(*at))
    }

    fn end_view(&self, now: u64) -> Option<EndView> {
        let When::End { date, project, offer, .. } = &self.when else { return None };
        let zone = Zone::named(&self.zone).ok();
        let at = zone.as_ref().and_then(|z| self.when.next(z, 0)).map(|e| e.at);
        let text = zone.zip(at).map_or_else(|| date.words(), |(z, at)| z.words(at));
        Some(EndView { date: *date, at, text, ended: self.ended(now).is_some(), paused: self.paused, project: project.clone(), offer: offer.clone(), zone: self.zone.clone() })
    }
}

fn over<'a>(rules: &'a Rules, uid: &str) -> Option<(&'a String, &'a Rule)> {
    rules.iter().find(|(_, r)| r.is_end() && matches!(&r.on, Target::Machines(all) if all.contains_key(uid)))
}

impl Manager {
    /// Gives a machine its end, or another one: what the last one said does not count any more.
    pub(crate) fn set_end(&self, id: u32, end: &Ending) -> Result<()> {
        let now = now();
        let zone = Zone::named(&end.zone).map_err(Error::bad)?;
        let when = When::End { date: end.date, at: end.at, project: end.project.clone(), offer: end.offer.clone(), space: end.space.clone() };
        if when.next(&zone, now).is_none() {
            return Err(Error::bad("That moment has already passed"));
        }
        let e = self.entry(id)?;
        let uid = self.identify(&e).ok_or_else(|| Error::conflict(format!("Something else is being done with machine {id}: try again when it ends")))?;
        let name = e.vm().settings.name;
        let new = crate::auth::random_hex(8)?;
        self.change_actions(|rules, done| {
            let id_of = over(rules, &uid).map(|(id, _)| id.clone());
            if id_of.is_none() && rules.values().filter(|r| r.is_end()).count() >= MOST_ENDS {
                return Err(Error::conflict(format!("There are already {MOST_ENDS} machines with an end")));
            }
            let rid = id_of.unwrap_or(new);
            let title: String = format!("The end of {name}").chars().take(60).collect();
            let on = Target::Machines([(uid.clone(), Known { id, name })].into());
            rules.insert(rid.clone(), Rule { name: title, owner: None, on, when, zone: end.zone.clone(), cut_minutes: None, paused: false, skip: None, then: None });
            done.words.retain(|u, w| *u != uid || w.rule != rid);
            done.rules.insert(rid, Track { taken: now, ..Default::default() });
            Ok(())
        })?;
        // If it is being shut down now, it lets go.
        self.actions.newest.lock().unwrap().remove(&uid);
        Ok(())
    }

    /// Nothing for one without an end, and for all of them if the rules cannot be read: none is followed then.
    pub(crate) fn end_of(&self, id: u32) -> Option<EndView> {
        let uid = self.entry(id).ok()?.vm().identity?;
        over(&self.action_rules().ok()?, &uid)?.1.end_view(now())
    }

    pub(super) fn out_of_time(&self, uid: &str, now: u64) -> bool {
        self.data.join(RULES).exists() && self.action_rules().is_ok_and(|r| over(&r, uid).is_some_and(|(_, r)| r.ended(now).is_some()))
    }

    /// Before starting it, whoever asks.
    pub(in crate::manager) fn require_time(&self, vm: &Vm) -> Result<()> {
        if vm.identity.as_ref().is_some_and(|uid| self.out_of_time(uid, now())) {
            return Err(Error::conflict(ENDED));
        }
        Ok(())
    }

    /// For the alerts, which take them to their destinations: a week and a day before, and each month that it stays off.
    /// Whoever has just chosen a day of this week is not told of it as something new.
    pub(super) fn end_notices(&self, rules: &Rules, done: &Done, now: u64) -> Vec<Value> {
        let mut out = vec![];
        for (id, r) in rules.iter().filter(|(_, r)| r.is_end() && !r.paused) {
            let (When::End { project, space, .. }, Target::Machines(all), Ok(zone)) = (&r.when, &r.on, Zone::named(&r.zone)) else { continue };
            for vm in all.keys().filter_map(|uid| self.entry_of(uid)).map(|e| e.vm()) {
                let what = format!("{} ({}), of the project {project},", vm.settings.name, vm.id);
                if let Some(at) = r.ended(now) {
                    let on = self.entry(vm.id).is_ok_and(|e| e.runtime().is_some());
                    if on && now - at < CLOSING {
                        continue;
                    }
                    let cost = space.as_ref().map_or_else(|| "There is no price for what it takes".into(), |s| format!("Its disks cost up to {s} a month, at the prices of when it got its date"));
                    let state = if on { "is still on" } else { "is off" };
                    out.push(json!({ "subject": format!("{id}:over:{}", (now - at) / MONTH), "title": format!("The time of {} has ended", vm.settings.name),
                        "detail": format!("{what} ended on {} and {state}. It is not deleted: it stays until somebody gives it more time or deletes it. {cost}.", zone.words(at)) }));
                } else if let Some(at) = r.when.next(&zone, now).map(|e| e.at).filter(|at| at - now <= WEEK && r.skip != Some(*at)) {
                    let step = if at - now <= DAY { "day" } else { "week" };
                    if step == "week" && done.rules.get(id).is_some_and(|t| t.taken > at - WEEK) {
                        continue;
                    }
                    out.push(json!({ "subject": format!("{id}:{at}:{step}"), "title": format!("The time of {} ends soon", vm.settings.name),
                        "detail": format!("{what} is shut down on {}. Whoever uses it can ask to keep it longer.", zone.words(at)) }));
                }
            }
        }
        out
    }
}

pub(super) const ENDED: &str = "The time of this machine has ended. Ask to keep it longer, and then it can be started";
