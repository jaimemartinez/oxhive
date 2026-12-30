//! Makes, confirms and undoes. What there was is on disk before anything is touched, so whatever
//! happens in the middle, power cuts too, it can be put back.

use crate::host::{Host, sync_folder};
use crate::proto::{Cards, Change, Ending, Fault, Last, MAX_CONFIRM, MIN_CONFIRM, Pending, Power, Result, Road, Seen, Step, THINGS, Thing, Verb, WITHIN, Want};
use crate::things;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Way {
    Forth,
    Back,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    id: String,
    way: Way,
    change: Change,
    by: String,
    /// Which start of the node it belongs to.
    boot: String,
    /// Seconds since that start, which nobody can set. Null: it is still being made.
    until: Option<u64>,
    /// The seconds that a person has, once the others reach the node again. Null: they do, or nobody has to say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    then: Option<u64>,
    /// When it began, in seconds since that start, and how many it was until the others reached the node again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    began: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quiet: Option<u64>,
}

impl Journal {
    fn left(&self) -> Option<u64> {
        if self.boot != boot()? { return None }
        self.until?.checked_sub(uptime()?).filter(|s| *s > 0)
    }
}

/// What a thing was like before the first change of ours, and how we left it.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Done {
    steps: Vec<Step>,
    wake: Vec<(Verb, String)>,
    /// Of the way to the node: how long it did not answer when this was made. Null: nobody measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quiet: Option<u64>,
}

struct Undone {
    /// What somebody else changed.
    left: Vec<String>,
    /// What was not put back on purpose.
    stays: Option<String>,
}

pub struct Keeper {
    pub host: Host,
    pub dir: PathBuf,
}

/// What was changed, and what it was before. Of a change in the middle, `journal.json`.
const LOG: &str = "log.jsonl";
const OLD_LOG: &str = "log.old.jsonl";
const MAX_LOG: u64 = 16 << 20;

/// Starts something apart that undoes a change if nobody confirms it.
pub type Guard<'a> = &'a dyn Fn(&str) -> std::result::Result<(), String>;

fn boot() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().into())
}

fn uptime() -> Option<u64> {
    std::fs::read_to_string("/proc/uptime").ok()?.split('.').next()?.parse().ok()
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(crate) fn failed(e: impl std::fmt::Display) -> Fault {
    Fault::Failed(e.to_string())
}

pub(crate) fn refused<T>(m: impl Into<String>) -> Result<T> {
    Err(Fault::Refused(m.into()))
}

fn in_time(seconds: u64, within: Option<u64>) -> Result<()> {
    if within.is_some_and(|w| !WITHIN.contains(&w)) {
        return refused(format!("the time to be reached again has to be between {} and {} seconds", WITHIN.start(), WITHIN.end()));
    }
    if (MIN_CONFIRM..=MAX_CONFIRM).contains(&seconds) { Ok(()) } else { refused(format!("the time to confirm has to be between {MIN_CONFIRM} and {MAX_CONFIRM} seconds")) }
}

fn random() -> std::io::Result<String> {
    use std::io::Read;
    let mut b = [0; 8];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

fn write(path: &Path, v: &impl Serialize) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(v)?)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    sync_folder(path)
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| failed(format!("{} is damaged: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(format!("{} cannot be read: {e}", path.display()))),
    }
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
        _ => sync_folder(path).map_err(failed),
    }
}

fn reversed(s: &Step) -> Step {
    match s.clone() {
        Step::File { path, before, after } => Step::File { path, before: after, after: before },
        Step::Unit { unit, before, after } => Step::Unit { unit, before: after, after: before },
        Step::Value { path, before, after } => Step::Value { path, before: after, after: before },
        Step::Zone { before, after } => Step::Zone { before: after, after: before },
    }
}

fn subject(s: &Step) -> &str {
    match s {
        Step::File { path, .. } | Step::Value { path, .. } => path,
        Step::Unit { unit, .. } => unit,
        Step::Zone { .. } => "the time zone",
    }
}

#[derive(PartialEq)]
enum Now {
    Before,
    After,
    Other,
}

impl Keeper {
    fn journal(&self) -> PathBuf {
        self.dir.join("journal.json")
    }

    fn done(&self, thing: Thing) -> PathBuf {
        self.dir.join(format!("done-{}.json", thing.name()))
    }

    /// With what an older version forgot of a group with one card.
    fn changed(&self, thing: Thing) -> Result<Option<Done>> {
        let d = read(&self.done(thing))?;
        Ok(if d.is_none() && things::goes_on(&self.host, thing) { self.forgotten() } else { d })
    }

    fn forgotten(&self) -> Option<Done> {
        let steps = things::way_found(&self.host);
        (!steps.is_empty()).then(|| Done { steps, wake: vec![(Verb::Reload, "systemd-networkd.service".into())], quiet: None })
    }

    fn last(&self) -> PathBuf {
        self.dir.join("last.json")
    }

    pub(crate) fn lock(&self) -> Result<File> {
        std::fs::create_dir_all(&self.dir).map_err(failed)?;
        let f = File::create(self.dir.join("lock")).map_err(failed)?;
        rustix::fs::flock(&f, rustix::fs::FlockOperation::LockExclusive).map_err(failed)?;
        Ok(f)
    }

    // ---- Steps ----

    fn now(&self, s: &Step) -> std::result::Result<Now, String> {
        let h = &self.host;
        let tell = |b: bool, a: bool| if a { Now::After } else if b { Now::Before } else { Now::Other };
        Ok(match s {
            Step::File { path, before, after } => { let is = h.read(path)?; tell(is == *before, is == *after) }
            Step::Unit { unit, before, after } => { let is = h.unit(unit)?.map(|u| u.on); tell(is == Some(*before), is == Some(*after)) }
            Step::Value { path, before, after } => { let is = h.read(path)?.unwrap_or_default(); tell(is.trim() == before, is.trim() == after) }
            Step::Zone { before, after } => { let is = things::zone(h)?; tell(things::same_zone(&is, before), things::same_zone(&is, after)) }
        })
    }

    fn step(&self, s: &Step) -> std::result::Result<(), String> {
        match s {
            Step::File { path, after, .. } => self.host.write(path, after.as_deref()),
            Step::Unit { unit, after, .. } => self.host.turn(unit, *after),
            Step::Value { path, after, .. } => self.host.set(path, after),
            Step::Zone { after, .. } => self.host.ask("timedatectl", &["--no-ask-password", "set-timezone", after]).map(drop),
        }
    }

    /// One that does not run is not started for this.
    fn wake(&self, wake: &[(Verb, String)]) -> std::result::Result<(), String> {
        wake.iter().filter(|(_, u)| self.host.runs(u)).try_for_each(|(v, u)| self.host.ask("systemctl", &[if *v == Verb::Reload { "reload" } else { "restart" }, "--", u]).map(drop))
    }

    fn make(&self, c: &Change, want: Option<&Want>, within: Option<u64>) -> std::result::Result<(), String> {
        let limit = within.map_or(Duration::MAX, Duration::from_secs);
        let began = Instant::now();
        let found = things::names_found(&self.host, c);
        for s in &c.steps {
            if self.now(s)? == Now::Other {
                return Err(format!("{} changed a moment ago", subject(s)));
            }
        }
        // First the files: a service that is turned on already reads the new ones.
        let (files, rest): (Vec<_>, Vec<_>) = c.steps.iter().partition(|s| matches!(s, Step::File { .. }));
        files.into_iter().try_for_each(|s| self.step(s))?;
        things::test_files(&self.host, c)?;
        rest.into_iter().try_for_each(|s| self.step(s))?;
        things::settle(&self.host, c)?;
        self.wake(&c.wake)?;
        things::settled(&self.host, c);
        // Services take a moment to do what they were told.
        let (since, mut asked) = (Instant::now(), Duration::ZERO);
        loop {
            let r = self.works(c, &found, want);
            if r.is_err() && things::ask_again(&self.host, c, since.elapsed(), asked) {
                asked = since.elapsed();
            }
            if r.is_ok() || since.elapsed() > c.patience() || began.elapsed() >= limit || things::hopeless(&self.host, c, since.elapsed()) { return r }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn works(&self, c: &Change, found: &[String], want: Option<&Want>) -> std::result::Result<(), String> {
        if !c.names.is_empty() {
            let after = things::names_found(&self.host, c);
            if let Some(n) = found.iter().find(|n| !after.contains(n)) {
                return Err(format!("{n} was found before, and with these servers of names it is not"));
            }
            if after.is_empty() && want.is_some() {
                return Err(format!("these servers of names do not find any of {}", c.names.join(", ")));
            }
        }
        if let Some(a) = &c.arrival {
            things::arrived(&self.host, a)?;
        }
        want.map_or(Ok(()), |w| things::verify(&self.host, c, w))
    }

    /// From any point in the middle. What somebody else changed meanwhile is left as it is, and told.
    fn unmake(&self, j: &Journal) -> std::result::Result<Undone, String> {
        let (c, mut left) = (&j.change, vec![]);
        let stays = things::stays(&self.host, c, boot().is_none_or(|b| b != j.boot));
        let (keep, go): (Vec<_>, Vec<_>) = c.steps.iter().partition(|s| stays.contains(&subject(s)));
        for s in go.into_iter().rev() {
            match self.now(s)? {
                Now::Before => {}
                Now::After => self.step(&reversed(s))?,
                // Half done: a service that was turned on and did not start.
                Now::Other if matches!(s, Step::Unit { .. }) => self.step(&reversed(s))?,
                Now::Other => left.push(format!("{}: somebody changed it meanwhile", subject(s))),
            }
        }
        things::settle(&self.host, c)?;
        self.wake(&c.wake)?;
        things::settled(&self.host, c);
        if keep.is_empty() {
            return Ok(Undone { left, stays: None });
        }
        // It is of ours, and it can be undone later.
        write(&self.done(c.thing), &Done { steps: keep.into_iter().cloned().collect(), wake: c.wake.clone(), quiet: j.quiet }).map_err(|e| e.to_string())?;
        Ok(Undone { left, stays: Some(things::stays_said(&self.host)) })
    }

    // ---- Changes ----

    fn say(&self, j: &Journal, how: Ending, by: &str, u: Undone) {
        let mut all: Vec<Last> = read(&self.last()).ok().flatten().unwrap_or_default();
        all.retain(|l| l.thing != j.change.thing);
        all.push(Last { thing: j.change.thing, points: j.change.points.clone(), how, at: now(), by: by.into(), left: u.left, stays: u.stays });
        if let Err(e) = write(&self.last(), &all) {
            eprintln!("Warning: how the change ended is not written down: {e}");
        }
    }

    fn record(&self, j: &Journal, what: &str, by: &str, more: serde_json::Value) -> std::io::Result<()> {
        println!("{what}: {} (asked by {})", j.change.points.join(", "), if by.is_empty() { "nobody" } else { by });
        self.write_down(serde_json::json!({ "at": now(), "id": j.id, "what": what, "way": j.way, "points": j.change.points, "by": by, "more": more }))
    }

    /// What was done, by this process and not by whoever asks: the VM manager can neither change it nor keep it from being written.
    /// Who asked is what the manager says.
    pub(crate) fn write_down(&self, line: serde_json::Value) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let at = self.dir.join(LOG);
        if std::fs::metadata(&at).is_ok_and(|m| m.len() > MAX_LOG) {
            std::fs::rename(&at, self.dir.join(OLD_LOG))?;
        }
        let mut f = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(&at)?;
        f.write_all(format!("{line}\n").as_bytes())?;
        f.sync_all()?;
        sync_folder(&at)
    }

    /// After it was done there is no way back for a disk that is full: it is told.
    fn note(&self, j: &Journal, what: &str, by: &str, more: serde_json::Value) {
        if let Err(e) = self.record(j, what, by, more) {
            eprintln!("Warning: {what} is not in the record of changes: {e}");
        }
    }

    /// The whole record, the oldest first.
    pub fn log(&self) -> String {
        [OLD_LOG, LOG].iter().filter_map(|f| std::fs::read_to_string(self.dir.join(f)).ok()).collect()
    }

    /// With the lock.
    fn undo(&self, j: &Journal, how: Ending, by: &str) -> Result<Vec<String>> {
        let u = self.unmake(j).map_err(failed)?;
        remove(&self.journal())?;
        let left = u.left.clone();
        self.note(j, if how == Ending::Dropped { "dropped" } else { "expired" }, by, serde_json::json!(left.iter().chain(&u.stays).collect::<Vec<_>>()));
        self.say(j, how, by, u);
        Ok(left)
    }

    /// With the lock. It becomes how things are, and can be undone later.
    fn commit(&self, j: &Journal, how: Ending, by: &str) -> Result<()> {
        let (c, path) = (&j.change, self.done(j.change.thing));
        if j.way == Way::Back {
            // Of the way, the card that stays in its group is undone later.
            let rest = read::<Done>(&path)?.filter(|_| things::goes_on(&self.host, c.thing)).map(|mut d| { d.steps.retain(|s| !c.steps.iter().any(|x| subject(x) == subject(s))); d });
            match rest {
                Some(d) => write(&path, &d).map_err(failed)?,
                None => remove(&path)?,
            }
        } else {
            // What was measured is of the first time: a card that comes in later leaves nobody without an answer.
            let mut d = match read::<Done>(&path)? {
                Some(d) => d,
                // Only the second card came in, to a group whose record is gone.
                None if c.thing == Thing::Way && c.steps.len() == 1 => self.forgotten().unwrap_or(Done { steps: vec![], wake: vec![], quiet: None }),
                None => Done { steps: vec![], wake: vec![], quiet: j.quiet },
            };
            for new in &c.steps {
                match (d.steps.iter_mut().find(|s| subject(s) == subject(new)), new) {
                    (None, _) => d.steps.push(new.clone()),
                    // The oldest "before" is kept, if nobody else came in between.
                    (Some(Step::File { after, .. }), Step::File { after: a, .. }) => after.clone_from(a),
                    (Some(Step::Unit { after, .. }), Step::Unit { after: a, .. }) => *after = *a,
                    (Some(Step::Value { after, .. }), Step::Value { after: a, .. }) => after.clone_from(a),
                    (Some(Step::Zone { after, .. }), Step::Zone { after: a, .. }) => after.clone_from(a),
                    (Some(s), _) => *s = new.clone(),
                }
            }
            // One that was chosen as it was has nothing to undo.
            d.steps.retain(|s| !matches!(s, Step::Zone { before, after } if things::same_zone(before, after)));
            d.wake.extend(c.wake.iter().filter(|w| !d.wake.contains(w)).cloned().collect::<Vec<_>>());
            if d.steps.is_empty() { remove(&path)? } else { write(&path, &d).map_err(failed)? }
        }
        remove(&self.journal())?;
        self.note(j, if how == Ending::Confirmed { "confirmed" } else { "made" }, by, serde_json::Value::Null);
        // It was already there, and it is that which was confirmed.
        self.say(j, if j.way == Way::Back { Ending::Returned } else { how }, by, Undone { left: vec![], stays: None });
        Ok(())
    }

    /// With the lock.
    fn go(&self, change: Change, way: Way, want: Option<&Want>, by: &str, seconds: Option<(u64, Guard)>, within: Option<u64>) -> Result<Option<Pending>> {
        let mut j = Journal { id: random().map_err(failed)?, way, change, by: by.into(), boot: boot().ok_or_else(|| failed("the kernel does not say which start this is"))?, until: None, then: None, began: uptime(), quiet: None };
        // Before it is done, and if it cannot be written it is not done.
        self.record(&j, "begun", by, serde_json::json!(j.change.steps)).map_err(|e| failed(format!("nothing was changed, because it cannot be written down: {e}")))?;
        write(&self.journal(), &j).map_err(failed)?;
        if let Some((_, guard)) = &seconds
            && let Err(e) = guard(&j.id)
        {
            remove(&self.journal())?;
            return Err(failed(format!("nothing was changed, because nobody would undo it: {e}")));
        }
        let time = || uptime().ok_or_else(|| failed("the kernel does not say the time"));
        let began = time()?;
        if let Err(e) = self.make(&j.change, want, within) {
            self.note(&j, "failed", by, serde_json::json!(e));
            return Err(failed(match self.unmake(&j) {
                Ok(u) => {
                    remove(&self.journal())?;
                    match (u.left.is_empty(), u.stays) {
                        (true, None) => format!("it was not possible, and all is as it was: {e}"),
                        (true, Some(s)) => format!("it was not possible: {e}. {s}"),
                        (false, s) => format!("it was not possible: {e}. This is not as it was: {}", s.into_iter().chain(u.left).collect::<Vec<_>>().join("; ")),
                    }
                }
                Err(u) => format!("it was not possible: {e}. Nor to put it back, which will be tried again: {u}"),
            }));
        }
        match seconds {
            Some((s, _)) => {
                (j.until, j.then) = match within {
                    Some(w) => (Some(began + w), Some(s)),
                    None => (Some(time()? + s), None),
                };
                if let Err(e) = write(&self.journal(), &j) {
                    self.undo(&j, Ending::Expired, by)?;
                    return Err(failed(e));
                }
                Ok(Some(self.pending(&j, j.left().unwrap_or(0))))
            }
            None => self.commit(&j, Ending::Made, by).map(|()| None),
        }
    }

    fn pending(&self, j: &Journal, seconds: u64) -> Pending {
        Pending { id: j.id.clone(), thing: j.change.thing, points: j.change.points.clone(), seconds, by: j.by.clone(), through: j.change.arrival.iter().flat_map(|a| &a.addresses).filter_map(|a| a.split('/').next()?.parse().ok()).collect() }
    }

    /// With the lock. Nothing goes on top of a change that waits, or that was left in the middle.
    fn free(&self) -> Result<()> {
        match read::<Journal>(&self.journal())? {
            None => Ok(()),
            Some(j) if j.left().is_some() => refused("another change waits for somebody to confirm it. Confirm it or undo it first"),
            Some(j) => self.undo(&j, Ending::Expired, "").map(drop),
        }
    }

    // ---- What is asked ----

    pub fn look(&self, want: &Want) -> Result<Seen> {
        want.check().map_err(Fault::Refused)?;
        // It does not wait for a change that is being made: the journal is whole at any moment.
        let j = read::<Journal>(&self.journal())?;
        Ok(Seen {
            points: things::look_all(&self.host, want),
            pending: j.and_then(|j| j.left().map(|s| self.pending(&j, s))),
            last: read(&self.last())?.unwrap_or_default(),
            undo: THINGS.into_iter().filter(|t| self.done(*t).exists() || things::goes_on(&self.host, *t)).collect(),
            way: Some(self.road()),
        })
    }

    fn road(&self) -> Road {
        let mut r = things::road(&self.host);
        if let Some(one) = &mut r.one {
            one.quiet = read::<Done>(&self.done(Thing::Way)).ok().flatten().and_then(|d| d.quiet);
        }
        r
    }

    pub fn show(&self, thing: Thing, points: &[String], want: &Want, names: &[String], cards: Option<&Cards>) -> Result<Change> {
        want.check().map_err(Fault::Refused)?;
        things::plan(&self.host, thing, points, want, names, cards).map_err(Fault::Refused)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn make_it(&self, thing: Thing, points: &[String], want: &Want, names: &[String], cards: Option<&Cards>, sum: &str, seconds: u64, within: Option<u64>, by: &str, guard: Guard) -> Result<Option<Pending>> {
        in_time(seconds, within)?;
        let _lock = self.lock()?;
        self.free()?;
        let c = self.show(thing, points, want, names, cards)?;
        if c.sum != sum {
            return refused("the node is not as when this change was shown. Look at it again");
        }
        let timer = c.guarded.then_some((seconds, guard));
        self.go(c, Way::Forth, Some(want), by, timer, within)
    }

    /// Said by whoever knows it. Until then the change is undone in seconds, and nobody has to be looking.
    pub fn reached(&self, id: &str) -> Result<Pending> {
        let _lock = self.lock()?;
        match read::<Journal>(&self.journal())? {
            Some(mut j) if j.id == id && j.left().is_some() => {
                if let Some(s) = j.then.take() {
                    let now = uptime().ok_or_else(|| failed("the kernel does not say the time"))?;
                    (j.until, j.quiet) = (Some(now + s), j.began.and_then(|b| now.checked_sub(b)));
                    write(&self.journal(), &j).map_err(failed)?;
                }
                Ok(self.pending(&j, j.left().unwrap_or(0)))
            }
            _ => refused("that change does not wait any more: it was confirmed, or it was undone"),
        }
    }

    /// Through systemd, as the button of the computer. It says no while something holds it up, like an installation of packages.
    pub fn power(&self, how: Power, by: &str) -> Result<()> {
        let verb = match how { Power::Restart => "reboot", Power::Off => "poweroff" };
        println!("{by} asked for {verb}");
        self.host.ask("systemctl", &["--no-ask-password", verb]).map(drop).map_err(Fault::Failed)
    }

    pub fn confirm(&self, id: &str, by: &str) -> Result<()> {
        let _lock = self.lock()?;
        match read::<Journal>(&self.journal())? {
            Some(j) if j.id == id && j.then.is_some() => refused("it is not known yet whether the node reaches its cluster. If it does not in some seconds, the change is undone"),
            Some(j) if j.id == id && j.left().is_some() => self.commit(&j, Ending::Confirmed, by),
            _ => refused("that change does not wait any more: it was confirmed, or it was undone"),
        }
    }

    pub fn drop_it(&self, id: &str, by: &str) -> Result<Vec<String>> {
        let _lock = self.lock()?;
        match read::<Journal>(&self.journal())? {
            Some(j) if j.id == id && j.until.is_some() => self.undo(&j, Ending::Dropped, by),
            _ => refused("that change does not wait any more: it was confirmed, or it was undone"),
        }
    }

    pub fn show_back(&self, thing: Thing) -> Result<Change> {
        let Some(d) = self.changed(thing)? else { return refused("Oxhive changed nothing there") };
        let mut steps = vec![];
        for s in d.steps.iter().rev() {
            match self.now(s).map_err(failed)? {
                Now::Before => {}
                Now::After => steps.push(reversed(s)),
                // After a restart the kernel has what it is told to have at the start, which is the file.
                Now::Other => return refused(format!("somebody changed {} after Oxhive did, so it is not touched", subject(s))),
            }
        }
        if steps.is_empty() {
            remove(&self.done(thing))?;
            return refused("it is already as it was before Oxhive changed it");
        }
        things::can_write(&self.host, &steps).map_err(Fault::Refused)?;
        let warnings = match thing {
            Thing::Ssh => vec!["Whoever is connected stays connected.".into()],
            Thing::Firewall => vec!["All that was closed from here is open again.".into()],
            _ => vec![],
        };
        let c = Change { thing, points: vec![format!("{}.back", thing.name())], steps, wake: d.wake, guarded: things::guarded_back(thing), warnings, names: vec![], arrival: None, dark: None, sum: String::new() };
        Ok(things::sealed(if thing == Thing::Way { things::way_back(&self.host, c, d.quiet).map_err(Fault::Refused)? } else { c }))
    }

    pub fn back(&self, thing: Thing, sum: &str, seconds: u64, within: Option<u64>, by: &str, guard: Guard) -> Result<Option<Pending>> {
        in_time(seconds, within)?;
        let _lock = self.lock()?;
        self.free()?;
        let c = self.show_back(thing)?;
        if c.sum != sum {
            return refused("the node is not as when this change was shown. Look at it again");
        }
        let timer = c.guarded.then_some((seconds, guard));
        self.go(c, Way::Back, None, by, timer, within)
    }

    // ---- When nobody says anything ----

    /// At the start. What was left in the middle, what ran out of time and what is of before the node
    /// restarted is undone. Returns the one that still waits.
    pub fn recover(&self) -> Result<Option<String>> {
        let _lock = self.lock()?;
        match read::<Journal>(&self.journal())? {
            Some(j) if j.left().is_some() => Ok(Some(j.id)),
            Some(j) => self.undo(&j, Ending::Expired, "").map(|_| None),
            None => Ok(None),
        }
    }

    /// The firewall follows the programs of the node. Never in the middle of a change.
    pub fn tend(&self) -> Result<bool> {
        let _lock = self.lock()?;
        if let Err(e) = things::tend_way(&self.host) {
            eprintln!("A group of cards that is not used was not taken away: {e}");
        }
        things::tend(&self.host).map_err(failed)
    }

    /// The one who waits, in a process apart: if the service falls, it goes on.
    pub fn watch(&self, id: &str) -> Result<()> {
        let mut tries = 0;
        loop {
            {
                let _lock = self.lock()?;
                let Some(j) = read::<Journal>(&self.journal())?.filter(|j| j.id == id) else { return Ok(()) };
                if j.left().is_none() {
                    match self.undo(&j, Ending::Expired, "") {
                        Err(e) if tries < 20 => { tries += 1; eprintln!("Not undone yet: {e}") }
                        r => return r.map(drop),
                    }
                }
            }
            // In short naps, so it also ends soon after a confirmation.
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
