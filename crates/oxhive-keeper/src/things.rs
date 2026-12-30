//! What is looked at in a node, and the change that repairs each thing. A change is worked out here
//! and nowhere else: from outside only the names of the points come in.

mod firewall;
mod kernel;
pub mod keys;
mod names;
mod runtime;
mod services;
mod ssh;
mod time;
mod updates;
mod users;
mod way;

pub use firewall::{release, tend};
pub use way::{arrived, back as way_back, found as way_found, road, tend as tend_way};
pub use time::{same_zone, zone};

use crate::host::Host;
use crate::proto::{Arrival, Cards, Change, On, Point, Step, THINGS, Thing, Verb, Want};
use sha2::{Digest, Sha256};

/// How each file of ours begins. One that does not is of somebody, and is not touched.
pub const MARK: &str = "Written by Oxhive. Change it from its page \"How it should be\", where it can also be undone.";

/// Where there are files of ours. The unit opens these and nothing else of the system, and it does it when it starts:
/// one that comes later, with the package of SSH, stays closed until it starts again.
pub const FOLDERS: [&str; 4] = ["/etc/ssh/sshd_config.d", "/etc/systemd", "/etc/apt/apt.conf.d", "/etc/tmpfiles.d"];

type Step1<T> = Result<T, String>;

/// Before the points are put in their place.
fn point(id: &str, what: &str, should: impl Into<String>, why: &str) -> Point {
    Point { id: id.into(), what: what.into(), is: String::new(), should: should.into(), good: None, why: why.into(), notes: vec![], fix: false, unfixed: None }
}

/// How it is, and whether that is right.
fn told(mut p: Point, is: impl Into<String>, good: bool) -> Point {
    (p.is, p.good) = (is.into(), Some(good));
    p
}

fn unknown(mut p: Point, why: impl Into<String>) -> Point {
    p.is = "Not known".into();
    p.unfixed = Some(why.into());
    p
}

/// `why_not` is what keeps it from being repaired from here.
fn fixed(mut p: Point, why_not: Option<String>) -> Point {
    if p.good == Some(false) {
        (p.fix, p.unfixed) = (why_not.is_none(), why_not);
    }
    p
}

fn listed(l: &[String]) -> String {
    if l.is_empty() { "None".into() } else { l.join(", ") }
}

/// What a file of ours has now. An error if somebody else wrote it.
fn ours(h: &Host, path: &str) -> Step1<Option<String>> {
    match h.read(path)? {
        Some(t) if !t.lines().next().unwrap_or_default().contains(MARK) => Err(format!("{path} was written by somebody else, and it is where Oxhive would write")),
        t => Ok(t),
    }
}

pub fn look(h: &Host, thing: Thing, want: &Want) -> Vec<Point> {
    match thing {
        Thing::Time => time::look(h, want),
        Thing::Names => names::look(h, want),
        Thing::Ssh => ssh::look(h),
        Thing::Updates => updates::look(h),
        Thing::Kernel => kernel::look(h, want),
        Thing::Services => services::look(h),
        Thing::Users => users::look(h),
        Thing::Firewall => firewall::look(h),
        Thing::Way => way::look(h),
    }
}

pub fn look_all(h: &Host, want: &Want) -> Vec<Point> {
    THINGS.iter().flat_map(|t| look(h, *t, want)).collect()
}

/// What each thing works out.
#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    wake: Vec<(Verb, String)>,
    guarded: bool,
    warnings: Vec<String>,
    names: Vec<String>,
    arrival: Option<Arrival>,
}

impl Plan {
    fn file(&mut self, path: &str, before: Option<String>, after: String) {
        if before.as_deref() != Some(after.as_str()) {
            self.steps.push(Step::File { path: path.into(), before, after: Some(after) });
        }
    }

    fn unit(&mut self, h: &Host, unit: &str, after: On) -> Step1<()> {
        let u = h.unit(unit)?.ok_or_else(|| format!("{unit} is not installed"))?;
        if u.on != after {
            if !u.settable {
                return Err(format!("somebody decided that {unit} cannot start, or it is not one that can be turned on and off"));
            }
            self.steps.push(Step::Unit { unit: unit.into(), before: u.on, after });
        }
        Ok(())
    }
}

/// Of exactly what is going to be done, so that what was seen is what is accepted.
pub fn sealed(mut c: Change) -> Change {
    c.sum = String::new();
    let sum = Sha256::digest(serde_json::to_vec(&c).unwrap_or_default());
    c.sum = sum.iter().map(|b| format!("{b:02x}")).collect();
    c
}

/// Before it is offered: nobody should accept what cannot be written.
pub fn can_write(h: &Host, steps: &[Step]) -> Step1<()> {
    match steps.iter().find_map(|s| match s { Step::File { path, .. } if h.closed(path) => Some(path), _ => None }) {
        Some(p) => Err(format!("{p} cannot be written yet by the service that repairs. If its program was installed a moment ago, wait half a minute and try again: the service starts again by itself. If it goes on, look at whether the disk of the node can only be read, and restart oxhive-keeper")),
        None => Ok(()),
    }
}

/// Only points that are wrong now, and that can be repaired.
pub fn plan(h: &Host, thing: Thing, points: &[String], want: &Want, names: &[String], cards: Option<&Cards>) -> Step1<Change> {
    let seen = look(h, thing, want);
    let mut points = points.to_vec();
    points.sort();
    points.dedup();
    if points.is_empty() {
        return Err("nothing was chosen".into());
    }
    // One card is not wrong, so there is no point to repair: whoever asks for two chooses them.
    for id in points.iter().filter(|_| thing != Thing::Way) {
        let p = seen.iter().find(|p| p.id == *id).ok_or("that is not one of the things that are looked at")?;
        if p.good == Some(true) && id != "time.zone" {
            return Err(format!("{} is already as it should be", p.what));
        }
        if !p.fix {
            return Err(format!("{} cannot be repaired from here: {}", p.what, p.unfixed.as_deref().unwrap_or("it is not known how it is")));
        }
    }
    let p = match thing {
        Thing::Time => time::plan(h, &points, want)?,
        Thing::Names => names::plan(h, want, names)?,
        Thing::Ssh => ssh::plan(h, &points)?,
        Thing::Updates => updates::plan(h, &points)?,
        Thing::Kernel => kernel::plan(h, want)?,
        Thing::Services => services::plan(h, &points)?,
        Thing::Users => return Err("users are only looked at".into()),
        Thing::Firewall => firewall::plan(h, &points)?,
        Thing::Way => way::plan(h, &points, cards)?,
    };
    if p.steps.is_empty() {
        return Err("Oxhive already changed what it can, and something else decides it. The notes say what is known".into());
    }
    can_write(h, &p.steps)?;
    Ok(sealed(Change { thing, points, steps: p.steps, wake: p.wake, guarded: p.guarded, warnings: p.warnings, names: p.names, arrival: p.arrival, dark: None, sum: String::new() }))
}

/// Whether undoing it later waits for a confirmation too: what there was before may not lead to the node any more.
/// To undo SSH or the firewall only opens, so nobody is left out by that.
pub fn guarded_back(thing: Thing) -> bool {
    matches!(thing, Thing::Names | Thing::Way)
}

/// Before the services read the files again: a mistake there would leave the node without them.
pub fn test_files(h: &Host, c: &Change) -> Step1<()> {
    match c.thing {
        Thing::Ssh => ssh::test(h),
        Thing::Firewall if h.exists(firewall::FILE) => firewall::test(h),
        _ => Ok(()),
    }
}

/// Nobody else reads the file of the firewall: it is given to the kernel here, forth and back.
pub fn settle(h: &Host, c: &Change) -> Step1<()> {
    match c.thing {
        Thing::Firewall => firewall::load(h),
        Thing::Way => {
            way::aside(h);
            way::tidy(h).map(drop)
        }
        _ => Ok(()),
    }
}

/// The files of a change that stay when it is undone, because without them the node would not be reached for long.
/// `restarted`: the node did since the change was begun.
pub fn stays(h: &Host, c: &Change, restarted: bool) -> &'static [&'static str] {
    if c.thing == Thing::Way { way::stays(h, &c.steps, restarted) } else { &[] }
}

/// Whether something of ours stays there to be undone later.
pub fn goes_on(h: &Host, thing: Thing) -> bool {
    thing == Thing::Way && way::alone(h)
}

pub fn stays_said(h: &Host) -> String {
    way::stays_said(h)
}

/// After the services were told.
pub fn settled(h: &Host, c: &Change) {
    if c.thing == Thing::Way {
        way::settled(h);
    }
}

/// Whether the address of the node was asked for once more. `since` the change was made, and `last` the last time that it was.
pub fn ask_again(h: &Host, c: &Change, since: std::time::Duration, last: std::time::Duration) -> bool {
    c.asks() && c.arrival.as_ref().is_some_and(|a| way::ask_again(h, a, since, last))
}

/// Whether there is no point in waiting for the rest.
pub fn hopeless(h: &Host, c: &Change, since: std::time::Duration) -> bool {
    c.arrival.as_ref().is_some_and(|a| a.both) && since >= way::ANSWERS && way::agreed(h).is_err()
}

/// What has to work before and after. Of the names that were found before, all of them.
pub fn names_found(h: &Host, c: &Change) -> Vec<String> {
    // At once: with servers that do not answer, each one takes a while.
    std::thread::scope(|s| {
        let all: Vec<_> = c.names.iter().map(|n| (n, s.spawn(move || names::finds(h, n)))).collect();
        all.into_iter().filter_map(|(n, t)| t.join().is_ok_and(|found| found).then(|| n.clone())).collect()
    })
}

/// What counts is how the node is now, not that nothing failed.
pub fn verify(h: &Host, c: &Change, want: &Want) -> Step1<()> {
    let now = look(h, c.thing, want);
    for id in &c.points {
        // It takes minutes to be in time, and that it runs was seen already.
        if id == "time.synced" {
            continue;
        }
        let p = now.iter().find(|p| p.id == *id);
        // An old service that is off is not told of any more.
        if p.is_none() && services::is_off(h, id)? {
            continue;
        }
        if p.is_none_or(|p| p.good != Some(true)) {
            let is = p.map_or("not known", |p| p.is.as_str());
            return Err(format!("{} is still not as it should be ({is}): something else in the node decides it", p.map_or(id.as_str(), |p| p.what.as_str())));
        }
    }
    Ok(())
}
