//! What counts as a problem. Each rule says what it found and, just as important, what it
//! could not look at: an alert without data is neither raised nor ended.

use crate::config::Rules;
use crate::source::{Feed, Observation, Peer, Reading};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    VmStopped,
    DiskSpace,
    Backup,
    BackupStore,
    Attack,
    Module,
    Node,
    Cluster,
    ClusterDisk,
    ClusterMargin,
    Audit,
    DriveFailing,
    DriveWorn,
    NoData,
}

/// Below the 400 ms that docs/HA.md promises, so that there is time to act.
const SLOW_DISK_MS: u64 = 250;
/// A node that is off for its maintenance is news only after this: an update of all of them, one by one, says nothing.
const LONG_MAINTENANCE: u64 = 1800;

pub struct Spec {
    pub name: &'static str,
    pub label: &'static str,
    pub critical: bool,
    /// Seconds a problem must last before it is an alert.
    pub hold: u64,
    /// Seconds it must be gone before the alert ends.
    pub clear: u64,
}

impl Rule {
    pub const ALL: [Rule; 14] = [Rule::VmStopped, Rule::DiskSpace, Rule::Backup, Rule::BackupStore, Rule::Attack, Rule::Module, Rule::Node, Rule::Cluster, Rule::ClusterDisk, Rule::ClusterMargin, Rule::Audit, Rule::DriveFailing, Rule::DriveWorn, Rule::NoData];

    pub fn spec(self) -> Spec {
        let (name, label, critical, hold, clear) = match self {
            Rule::VmStopped => ("vm_stopped", "Machine stopped without being asked to", true, 30, 30),
            Rule::DiskSpace => ("disk_space", "Disk space running out", true, 300, 600),
            Rule::Backup => ("backup", "Backup missing or damaged", false, 60, 60),
            Rule::BackupStore => ("backup_store", "Backups cannot be read", false, 600, 60),
            Rule::Attack => ("attack", "Backups look like an attack", true, 0, 60),
            Rule::Module => ("module", "Module keeps failing", false, 60, 300),
            Rule::Node => ("node", "Node does not answer", true, 120, 60),
            Rule::Cluster => ("cluster", "Cluster does not save changes", true, 60, 60),
            Rule::ClusterDisk => ("cluster_disk", "Disk too slow for the cluster", false, 60, 300),
            Rule::ClusterMargin => ("cluster_margin", "Cluster that stands no more failures", false, 60, 60),
            Rule::Audit => ("audit", "Audit log cannot be written", true, 60, 60),
            Rule::DriveFailing => ("drive_failing", "Drive about to fail", true, 0, 3600),
            Rule::DriveWorn => ("drive_worn", "Drive wearing out", false, 60, 3600),
            Rule::NoData => ("no_data", "No data to watch", true, 120, 30),
        };
        Spec { name, label, critical, hold, clear }
    }

    /// From `rule` or `rule:subject`.
    pub fn of(target: &str) -> Option<Self> {
        let name = target.split(':').next()?;
        Self::ALL.into_iter().find(|r| r.spec().name == name)
    }
}

/// `target` names one alert or a whole rule.
pub fn covers(target: &str, key: &str) -> bool {
    key == target || key.strip_prefix(target).is_some_and(|rest| rest.starts_with(':'))
}

pub struct Problem {
    pub rule: Rule,
    pub subject: String,
    pub title: String,
    pub detail: String,
    /// A person may say that it is meant to be so.
    pub acceptable: bool,
}

#[derive(Default)]
pub struct Findings {
    pub problems: Vec<Problem>,
    /// Rules that could look at their data this time.
    pub known: BTreeSet<Rule>,
    /// Alerts to leave as they are, although their rule had data.
    pub unknown: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SeenVm {
    /// Seen running, and nobody has asked it to stop since.
    running: bool,
    since: u64,
}

/// What has to be remembered between observations, also across restarts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    vms: BTreeMap<u32, SeenVm>,
    /// Automatic backups: their interval and since when.
    schedule: Option<(u64, u64)>,
    /// (time, free bytes) of each store, one every few minutes.
    space: BTreeMap<String, Space>,
    /// Since when each node is in maintenance, and since when it does not answer.
    maintenance: BTreeMap<u64, u64>,
    away: BTreeMap<u64, u64>,
    pub hostname: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Space {
    total: u64,
    samples: VecDeque<(u64, u64)>,
}

const SAMPLE: u64 = 300;
const HOUR: u64 = 3600;
const LONG: u64 = 6 * HOUR;

impl Space {
    fn add(&mut self, now: u64, total: u64, free: u64) {
        // Another drive, or a clock that went back: the past says nothing.
        if self.total != total || self.samples.back().is_some_and(|s| s.0 > now) {
            *self = Self { total, samples: VecDeque::new() };
        }
        if self.samples.back().is_none_or(|s| now - s.0 >= SAMPLE) {
            self.samples.push_back((now, free));
        }
        while self.samples.front().is_some_and(|s| s.0 + LONG + SAMPLE < now) {
            self.samples.pop_front();
        }
    }

    /// Hours until it is full, according to the last `window` seconds. Needs data from at least `min`.
    fn hours_left(&self, now: u64, free: u64, window: u64, min: u64) -> Option<f64> {
        let (at, before) = *self.samples.iter().find(|s| s.0 + window >= now)?;
        let (secs, used) = (now - at, before.checked_sub(free)?);
        (secs >= min && used > 0).then_some(free as f64 / used as f64 * secs as f64 / HOUR as f64)
    }

    /// The most optimistic of the long and the short view: one big copy is not a trend, and
    /// neither is what stopped growing hours ago.
    fn forecast(&self, now: u64, free: u64) -> Option<f64> {
        let long = self.hours_left(now, free, LONG, 3 * HOUR)?;
        let short = self.hours_left(now, free, HOUR, HOUR / 2)?;
        Some(long.max(short))
    }
}

pub fn size(bytes: u64) -> String {
    let (mut n, mut unit) = (bytes as f64, 0);
    while n >= 1024.0 && unit < 4 {
        n /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(unit > 2 && n < 100.0);
    format!("{n:.digits$} {}", ["B", "KiB", "MiB", "GiB", "TiB"][unit])
}

/// `active` are the alerts under way, for the rules that end later than they start.
pub fn evaluate(cfg: &Rules, m: &mut Memory, supervised: bool, obs: &Observation, active: &BTreeSet<String>) -> Findings {
    let mut f = Findings::default();
    f.known.insert(Rule::NoData);
    let mut silent = |subject: &str, title: &str, why: &str| {
        let detail = format!("{why}. Until it answers, nobody is watching what it reports.");
        f.problems.push(Problem { rule: Rule::NoData, subject: subject.into(), title: title.into(), detail, acceptable: false });
    };
    match &obs.vm {
        Reading::Ok(_) => {}
        Reading::Absent => silent("vm", "The machine manager does not answer", "It is not running"),
        Reading::Error(e) => silent("vm", "The machine manager does not answer properly", e),
    }
    match &obs.supervisor {
        // Somebody may well run the modules without a supervisor.
        Reading::Absent if supervised => silent("supervisor", "The supervisor does not answer", "It is not where expected"),
        Reading::Error(e) => silent("supervisor", "The supervisor does not answer properly", e),
        _ => {}
    }
    if let Reading::Error(e) = &obs.cluster {
        silent("cluster", "The cluster module does not answer", e);
    }

    if let Reading::Ok(feed) = &obs.vm {
        if let Some(h) = &feed.node.hostname {
            m.hostname.clone_from(h);
        }
        machines(&mut f, m, obs.at, feed);
        space(&mut f, cfg, m, obs.at, feed, active);
        backups(&mut f, m, obs.at, feed);
        drives(&mut f, feed);
        if let Some(a) = &feed.audit {
            f.known.insert(Rule::Audit);
            if a.failing {
                let detail = "Who does what is not being recorded, so nothing can be deleted and no permission changed until it is. The reason is in the output of the machine manager.";
                f.problems.push(Problem { rule: Rule::Audit, subject: "log".into(), title: "The audit log cannot be written".into(), detail: detail.into(), acceptable: false });
            }
        }
    }
    if let Reading::Ok(modules) = &obs.supervisor {
        f.known.insert(Rule::Module);
        for x in modules {
            // The supervisor forgets the failures after a while of good health.
            if x.state == "failed" || x.failures >= 3 || x.healthy == Some(false) {
                let why = match &x.last_exit {
                    _ if x.waits_for_drive => "One of its threads waits for a drive that does not answer. It is not restarted, because it could not end: look at the drives of this node.".into(),
                    _ if x.silent_since.is_some() => "It is working, but so slowly that it does not answer. The node may be short of memory or of processor, or its drive may be slow.".into(),
                    Some(e) => format!("It failed {} times in a row. Last exit: {e}", x.failures),
                    None => "It is running but does not answer".into(),
                };
                f.problems.push(Problem { rule: Rule::Module, subject: x.name.clone(), title: if x.waits_for_drive { format!("Module {} is waiting for a drive", x.name) } else if x.silent_since.is_some() { format!("Module {} does not answer", x.name) } else { format!("Module {} keeps failing", x.name) }, detail: why, acceptable: false });
            }
        }
    }
    if let Reading::Ok(c) = &obs.cluster {
        f.known.insert(Rule::Node);
        let still = |old: &mut BTreeMap<u64, u64>, now: &dyn Fn(&Peer) -> bool| *old = c.nodes.iter().filter(|n| now(n)).map(|n| (n.id, old.get(&n.id).copied().unwrap_or(obs.at))).collect();
        still(&mut m.maintenance, &|n| n.maintenance);
        still(&mut m.away, &|n| c.missing.contains(&n.name));
        for n in c.nodes.iter().filter(|n| !n.up && !n.maintenance) {
            let detail = format!("Its cluster port, {}, does not accept connections from {}.", n.address, m.hostname);
            f.problems.push(Problem { rule: Rule::Node, subject: n.id.to_string(), title: format!("Node {} does not answer", n.name), detail, acceptable: false });
        }
        if let Some(ms) = c.consensus.disk_ms {
            f.known.insert(Rule::ClusterDisk);
            if ms >= SLOW_DISK_MS {
                let detail = format!("Each write of the cluster takes {:.2} s there. When it was measured, up to 0.4 s no protected machine would have been stopped. Somewhere between that and 1 s they begin to be stopped when the leader of the cluster fails, although nothing is wrong with them. Find what keeps that disk busy, or move the data of the cluster to a faster one.", ms as f64 / 1000.0);
                f.problems.push(Problem { rule: Rule::ClusterDisk, subject: "disk".into(), title: format!("The disk of {} is too slow for the cluster", m.hostname), detail, acceptable: false });
            }
        }
        if let Some(all) = c.failures_tolerated_with_all.filter(|_| c.quorum) {
            f.known.insert(Rule::ClusterMargin);
            let (planned, lost): (Vec<_>, Vec<_>) = c.nodes.iter().filter(|n| c.missing.contains(&n.name)).partition(|n| n.maintenance);
            let long = planned.iter().any(|n| m.away.get(&n.id).is_some_and(|t| obs.at.saturating_sub(*t) >= LONG_MAINTENANCE));
            if all > 0 && c.failures_tolerated == 0 && (long || !lost.is_empty()) {
                let names = |l: &[&Peer]| l.iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join(", ");
                let since: Vec<_> = planned.iter().map(|n| format!("{} is in maintenance since {}.", n.name, crate::utc(m.maintenance.get(&n.id).copied().unwrap_or(obs.at)))).collect();
                let then = "if one more node fails there is no majority: the protected machines stop on every node, and none starts elsewhere";
                let (title, detail) = if lost.is_empty() {
                    (format!("No other node may fail during the maintenance of {}", names(&planned)), format!("{} Nothing is wrong with the cluster, but until it is back, {then}. When the work is done, switch it on and end its maintenance.", since.join(" ")))
                } else {
                    let also = if since.is_empty() { String::new() } else { format!(" {}", since.join(" ")) };
                    ("The next failure of a node stops the protection".into(), format!("Not answering: {}.{also} Now, {then}. With all its nodes the cluster stands {all} at once.", names(&lost)))
                };
                f.problems.push(Problem { rule: Rule::ClusterMargin, subject: "nodes".into(), title, detail, acceptable: false });
            }
        }
        // Without a majority nothing is asked to be saved, so it says nothing.
        if let Some(saves) = c.consensus.saves.filter(|_| c.quorum) {
            f.known.insert(Rule::Cluster);
            if !saves {
                let disk = c.consensus.disk_ms.map_or(String::new(), |ms| format!(" The disk of {} takes {:.1} s for each write.", m.hostname, ms as f64 / 1000.0));
                let detail = format!("Most of its nodes answer, but changes are not saved in time. While it lasts no machine starts on another node, and the protected ones stop when they cannot renew their lease.{disk} Look at the disks of the nodes that vote.");
                f.problems.push(Problem { rule: Rule::Cluster, subject: "saves".into(), title: "The cluster does not save changes".into(), detail, acceptable: false });
            }
        }
    }
    f
}

fn machines(f: &mut Findings, m: &mut Memory, now: u64, feed: &Feed) {
    f.known.insert(Rule::VmStopped);
    m.vms.retain(|id, _| feed.vms.iter().any(|v| v.id == *id));
    for v in &feed.vms {
        let seen = m.vms.entry(v.id).or_insert(SeenVm { running: false, since: now });
        let mut problem = |title: String, detail: &str| {
            f.problems.push(Problem { rule: Rule::VmStopped, subject: v.id.to_string(), title, detail: detail.into(), acceptable: v.status == "stopped" });
        };
        if v.crashes >= 3 && matches!(v.status.as_str(), "running" | "starting" | "stopped") {
            // Here or on another node, it is started each time: without this nobody would know.
            problem(format!("Machine {} stops by itself again and again", v.name), "It has done so 3 times or more in the last hour on this node. High availability starts it each time, and prefers another node from then on: see Availability for where it is. If it also stops there, the fault is probably in the machine: look at its screen and at its log.");
            seen.running = v.status == "running";
            continue;
        }
        match v.status.as_str() {
            "stopped" if v.waiting => {
                f.unknown.insert(key(Rule::VmStopped, v.id));
            }
            "stopped" => {
                seen.running &= !v.stop_asked;
                if seen.running {
                    problem(format!("Machine {} stopped by itself", v.name), "Nobody asked Oxhive to stop it: it was switched off from inside, or QEMU or the node failed.");
                }
            }
            "io-error" => problem(format!("Machine {} is halted by a disk error", v.name), "QEMU paused it because it could not read or write its disks, often for lack of space."),
            "disk-locked" => problem(format!("Machine {} does not start: its disk is open somewhere else", v.name), "Its network drive has refused it for more than 5 minutes, so it does not look like the lock of a node that failed. Another program may have the disk open: look for it on the nodes that use that drive. It is tried again every 10 seconds."),
            "disk-silent" => problem(format!("Machine {} does not start: its drive does not answer", v.name), "It has been so for more than 5 minutes. Look at the drive of its disks and at its connection. It is tried again every 10 seconds."),
            "guest-panicked" | "internal-error" => problem(format!("Machine {} is halted", v.name), "Its system failed and it no longer runs."),
            // Still unknown whether it will really run.
            "starting" => {}
            "unknown" => {
                f.unknown.insert(key(Rule::VmStopped, v.id));
            }
            _ => seen.running = true,
        }
    }
}

fn space(f: &mut Findings, cfg: &Rules, m: &mut Memory, now: u64, feed: &Feed, active: &BTreeSet<String>) {
    f.known.insert(Rule::DiskSpace);
    // The drive of the backups cannot be measured while it does not answer.
    if feed.backups.is_none() {
        f.unknown.insert(key(Rule::DiskSpace, "backups"));
    } else {
        m.space.retain(|name, _| feed.stores.iter().any(|s| s.name == *name));
    }
    for s in &feed.stores {
        let of = s.name.strip_prefix("location-").map_or(format!("the {}", s.name), |l| format!("storage location {l}"));
        if let Some(why) = &s.problem {
            f.problems.push(Problem { rule: Rule::DiskSpace, subject: s.name.clone(), title: format!("The drive of {of} is not available"), detail: format!("{why}."), acceptable: false });
            continue;
        }
        let history = m.space.entry(s.name.clone()).or_default();
        history.add(now, s.total, s.free);
        // It takes more to end than to start, so that it does not go back and forth.
        let on = active.contains(&key(Rule::DiskSpace, &s.name));
        let percent = s.free as f64 / s.total.max(1) as f64 * 100.0;
        let hours = history.forecast(now, s.free);
        let limit = cfg.disk_full_hours as f64 * if on { 2.0 } else { 1.0 };
        let low = percent < cfg.disk_free_percent * if on { 1.2 } else { 1.0 };
        let soon = hours.filter(|h| *h < limit);
        if low || soon.is_some() {
            let mut detail = format!("{} free of {} ({percent:.0}%).", size(s.free), size(s.total));
            if let Some(h) = soon {
                detail += &format!(" At the present rate it will be full in about {:.0} hours.", h.max(1.0));
            }
            detail += " A machine that cannot write is paused.";
            f.problems.push(Problem { rule: Rule::DiskSpace, subject: s.name.clone(), title: format!("The drive of {of} is running out of space"), detail, acceptable: false });
        }
    }
}

/// Two rules, so that one that goes from bad to worse is told again.
fn drives(f: &mut Findings, feed: &Feed) {
    let Some(all) = &feed.drives else { return };
    f.known.extend([Rule::DriveFailing, Rule::DriveWorn]);
    for d in all {
        let name = d.model.as_ref().map_or(d.name.clone(), |m| format!("{} ({m})", d.name));
        let (rule, title, act) = match d.health.as_str() {
            "failing" => (Rule::DriveFailing, format!("Drive {name} is about to fail"), "Back up what is on it now, move it to another drive and replace this one."),
            "worn" => (Rule::DriveWorn, format!("Drive {name} is wearing out"), "Have another one ready and move what matters before it fails."),
            // It is still what it was until it says otherwise.
            "unknown" => {
                f.unknown.extend([key(Rule::DriveFailing, &d.id), key(Rule::DriveWorn, &d.id)]);
                continue;
            }
            _ => continue,
        };
        let on: Vec<String> = d.locations.iter().map(|l| l.as_ref().map_or("the machines".into(), |l| format!("storage location {l}"))).collect();
        let on = if on.is_empty() { String::new() } else { format!(" On it: {}.", on.join(", ")) };
        f.problems.push(Problem { rule, subject: d.id.clone(), title, detail: format!("{}.{on} {act}", d.why.join(". ")), acceptable: false });
    }
}

fn backups(f: &mut Findings, m: &mut Memory, now: u64, feed: &Feed) {
    f.known.insert(Rule::BackupStore);
    let mut store = |subject: &str, title: &str, detail: String| {
        f.problems.push(Problem { rule: Rule::BackupStore, subject: subject.into(), title: title.into(), detail, acceptable: false });
    };
    let Some(b) = &feed.backups else {
        let why = feed.backups_error.clone().unwrap_or_else(|| "The reason is not known".into());
        store("location", "The backups cannot be read", why);
        f.unknown.insert(key(Rule::BackupStore, "records"));
        return;
    };
    if b.unreadable > 0 {
        store("records", "Some backups are unreadable", format!("The record of {} cannot be read.", if b.unreadable == 1 { "1 backup".into() } else { format!("{} backups", b.unreadable) }));
    }
    for n in &b.notices {
        store(&n.subject, &n.title, n.detail.clone());
    }
    f.known.insert(Rule::Attack);
    for (id, why) in &b.suspicious {
        let name = feed.vms.iter().find(|v| v.id == *id).map_or_else(|| id.to_string(), |v| v.name.clone());
        let detail = format!("{why}. None of its backups is deleted by its rule until somebody looks at them, in Backups.");
        f.problems.push(Problem { rule: Rule::Attack, subject: id.to_string(), title: format!("The last backup of machine {name} looks like an attack"), detail, acceptable: false });
    }
    f.known.insert(Rule::Backup);
    m.schedule = b.every_hours.map(|h| match m.schedule {
        Some((before, since)) if before == h => (h, since),
        _ => (h, now),
    });
    for v in &feed.vms {
        let own = b.vms.get(&v.id).cloned().unwrap_or_default();
        let mut problem = |title: String, detail: String| f.problems.push(Problem { rule: Rule::Backup, subject: v.id.to_string(), title, detail, acceptable: false });
        if own.damaged > 0 {
            let rest = if own.good > 0 { format!("{} good ones remain.", own.good) } else { "There is no good one.".into() };
            problem(format!("Machine {} has a damaged backup", v.name), format!("{} did not pass the check. {rest} Check the drive, make a new backup and delete the damaged one.", own.damaged));
            continue;
        }
        let Some((hours, since)) = m.schedule.filter(|_| v.disks > 0) else { continue };
        // Counted from when it could have had one, and with time for a retry.
        let seen = m.vms.get(&v.id).map_or(now, |s| s.since);
        let from = own.last_good.unwrap_or(0).max(since).max(seen);
        let limit = hours * HOUR + (hours * HOUR / 2).clamp(2 * HOUR, 24 * HOUR);
        if now.saturating_sub(from) > limit {
            let last = own.last_good.map_or("It has no good backup at all.".into(), |t| format!("The last good one is from {}.", crate::utc(t)));
            problem(format!("Machine {} has no recent backup", v.name), format!("{last} One is due every {hours} hours."));
        }
    }
}

pub fn key(rule: Rule, subject: impl std::fmt::Display) -> String {
    format!("{}:{subject}", rule.spec().name)
}

impl Memory {
    /// Its being stopped is fine: not a problem until it runs again.
    pub fn accept_stop(&mut self, id: u32) {
        if let Some(v) = self.vms.get_mut(&id) {
            v.running = false;
        }
    }
}
