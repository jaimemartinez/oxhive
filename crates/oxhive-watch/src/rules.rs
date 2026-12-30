//! What counts as a problem. Each rule says what it found and, just as important, what it
//! could not look at: an alert without data is neither raised nor ended.

use crate::config::Rules;
use crate::source::{Connections, Container, Ended, Feed, FileSystem, Notice, Observation, Peer, Reading, Vm};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    VmStopped,
    VmMemory,
    VmSpace,
    Groups,
    ContainerStopped,
    ContainerSpace,
    DiskSpace,
    CopiesAtRisk,
    CopiesStopped,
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
    NodeMemory,
    Scheduled,
    Qemu,
    Locks,
    CopyChanged,
    MachineAccess,
    Connections,
    ClusterRoom,
    AccessLost,
    Ups,
    Mirror,
    PageCertificate,
    Clock,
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
    pub const ALL: [Rule; 34] = [Rule::VmStopped, Rule::VmMemory, Rule::VmSpace, Rule::Groups, Rule::ContainerStopped, Rule::ContainerSpace, Rule::DiskSpace, Rule::CopiesAtRisk, Rule::CopiesStopped, Rule::Backup, Rule::BackupStore, Rule::Attack, Rule::Module, Rule::Node, Rule::Cluster, Rule::ClusterDisk, Rule::ClusterMargin, Rule::Audit, Rule::DriveFailing, Rule::DriveWorn, Rule::NodeMemory, Rule::Scheduled, Rule::Qemu, Rule::Locks, Rule::CopyChanged, Rule::MachineAccess, Rule::Connections, Rule::ClusterRoom, Rule::AccessLost, Rule::Ups, Rule::Mirror, Rule::PageCertificate, Rule::Clock, Rule::NoData];

    pub fn spec(self) -> Spec {
        let (name, label, critical, hold, clear) = match self {
            Rule::VmStopped => ("vm_stopped", "Machine stopped without being asked to", true, 30, 30),
            // The machine may be back in seconds, and it is the same again an hour later.
            Rule::VmMemory => ("vm_memory", "Machine stopped for its memory", true, 0, 0),
            // It is what the guest says, and nothing of the node is in danger.
            Rule::VmSpace => ("vm_space", "Disk inside a machine almost full", false, 300, 600),
            Rule::Groups => ("groups", "Machine out of its groups of the firewall", false, 60, 0),
            Rule::ContainerStopped => ("container_stopped", "Container ended or does not stay up", true, 60, 60),
            Rule::ContainerSpace => ("container_space", "Disk or volume of a container almost full", true, 300, 600),
            Rule::DiskSpace => ("disk_space", "Disk space running out", true, 300, 600),
            Rule::CopiesAtRisk => ("copies_at_risk", "Disks without all their copies", true, 60, 60),
            Rule::CopiesStopped => ("copies_stopped", "Disks stopped for lack of nodes", true, 30, 60),
            Rule::Backup => ("backup", "Backup missing or damaged", false, 60, 60),
            Rule::BackupStore => ("backup_store", "Backups cannot be read", false, 60, 60),
            Rule::Attack => ("attack", "Backups look like an attack", true, 0, 60),
            Rule::Module => ("module", "Module keeps failing", false, 60, 300),
            Rule::Node => ("node", "Node does not answer", true, 120, 60),
            Rule::Cluster => ("cluster", "Cluster does not save changes", true, 60, 60),
            Rule::ClusterDisk => ("cluster_disk", "Disk too slow for the cluster", false, 60, 300),
            Rule::ClusterMargin => ("cluster_margin", "Cluster that stands no more failures", false, 60, 60),
            Rule::Audit => ("audit", "Audit log not written, or not reaching its log server", true, 60, 60),
            Rule::DriveFailing => ("drive_failing", "Drive about to fail", true, 0, 3600),
            Rule::DriveWorn => ("drive_worn", "Drive wearing out", false, 60, 3600),
            // What fills it in seconds is told by its end. The machines are asked for memory back before it gets here.
            Rule::NodeMemory => ("node_memory", "Node almost without memory", true, 30, 300),
            Rule::Scheduled => ("scheduled", "Scheduled action not done", false, 0, 60),
            // A server that has just started has not asked it to its machines yet.
            Rule::Qemu => ("qemu", "QEMU with a fault that loses data", false, 60, 300),
            // The locations are looked at once a minute, and not yet when the server has just started.
            Rule::Locks => ("locks", "Protected machine where there are no locks", false, 60, 300),
            Rule::CopyChanged => ("copy_changed", "Configuration that the cluster does not know", true, 0, 60),
            Rule::MachineAccess => ("machine_access", "Machine without the access it had", false, 60, 60),
            // It has already waited for ten minutes without one refused.
            Rule::Connections => ("connections", "Card at its limit of open connections", false, 0, 60),
            Rule::ClusterRoom => ("cluster_room", "Little room left in the cluster", false, 60, 600),
            Rule::AccessLost => ("access_lost", "Machine that came without its people", false, 0, 60),
            // The battery does not wait for anybody. That it does not answer already waited for a minute.
            Rule::Ups => ("ups", "Power of the node, as its UPS says", false, 0, 30),
            // The service that says it starts again with each update. Filling a drive is told by a note that is not critical.
            Rule::Mirror => ("mirror", "Drives of the system", false, 30, 30),
            Rule::PageCertificate => ("page_certificate", "Certificate of the page about to end", false, 60, 60),
            // A node that has just started is not in time yet, and it is looked at every quarter of an hour.
            Rule::Clock => ("clock", "Clock of the node not in time", false, 1800, 0),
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
    /// Alerts that are critical although their rule is not.
    pub critical: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SeenVm {
    /// Seen running, and nobody has asked it to stop since.
    running: bool,
    since: u64,
}

/// A machine that the system ended for memory.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Short {
    name: String,
    at: u64,
    own: bool,
    why: String,
    times: u32,
    /// Off since then.
    off: bool,
    /// Somebody has seen it, or it was too long ago.
    over: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SeenBox {
    since: u64,
    /// Somebody said that it is meant to be stopped, and it has not run since.
    accepted: bool,
}

/// What has to be remembered between observations, also across restarts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    vms: BTreeMap<u32, SeenVm>,
    short: BTreeMap<u32, Short>,
    boxes: BTreeMap<u32, SeenBox>,
    /// Automatic backups: their interval and since when.
    schedule: Option<(u64, u64)>,
    /// (time, free bytes) of each store, one every few minutes.
    space: BTreeMap<String, Space>,
    /// The same of the file systems inside the machines that are half full or more. It is not kept: there may be many, and
    /// after a restart it is only the forecast that has to wait.
    #[serde(skip)]
    inside: BTreeMap<(u32, String), Space>,
    /// Since when each node is in maintenance, and since when it does not answer.
    maintenance: BTreeMap<u64, u64>,
    away: BTreeMap<u64, u64>,
    /// What each machine that runs took of the node lately, to say which one grew.
    took: BTreeMap<u32, Took>,
    pub hostname: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Space {
    total: u64,
    samples: VecDeque<(u64, u64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Took {
    /// Another start is another process.
    started: Option<u64>,
    /// (time, bytes), one each minute.
    samples: VecDeque<(u64, u64)>,
}

/// For how long who grew is looked at.
const LATELY: u64 = 1800;
/// Less than this is no growth.
const GREW: u64 = 64 << 20;

const SAMPLE: u64 = 300;
const HOUR: u64 = 3600;
const LONG: u64 = 6 * HOUR;
/// What lasts the alert of a machine that is back.
const DAY: u64 = 24 * HOUR;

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
        memory_ends(&mut f, m, obs.at, feed);
        machines(&mut f, cfg, m, obs.at, feed);
        inside(&mut f, cfg, m, obs.at, feed, active);
        containers(&mut f, m, obs.at, feed, active);
        space(&mut f, cfg, m, obs.at, feed, active);
        copies(&mut f, feed);
        backups(&mut f, m, obs.at, feed);
        node_memory(&mut f, m, obs.at, feed, active);
        drives(&mut f, feed);
        told(&mut f, Rule::Scheduled, &feed.actions);
        told(&mut f, Rule::Qemu, &feed.qemu);
        told(&mut f, Rule::Locks, &feed.locks);
        told(&mut f, Rule::Ups, &feed.ups);
        told(&mut f, Rule::Mirror, &feed.mirror);
        told(&mut f, Rule::PageCertificate, &feed.certificate);
        told(&mut f, Rule::Clock, &feed.clock);
        known(&mut f, feed);
        told(&mut f, Rule::AccessLost, &feed.access);
        if let Some(a) = &feed.audit {
            f.known.insert(Rule::Audit);
            if a.failing {
                let detail = "Who does what is not being recorded, so nothing can be deleted and no permission changed until it is. The reason is in the output of the machine manager.";
                f.problems.push(Problem { rule: Rule::Audit, subject: "log".into(), title: "The audit log cannot be written".into(), detail: detail.into(), acceptable: false });
            }
            if a.away.is_some() {
                let detail = "It is still written on this node, and what is missing there will be sent. Until then, whoever takes this node could erase it. The reason is in Audit.";
                f.problems.push(Problem { rule: Rule::Audit, subject: "away".into(), title: "The audit log does not reach the log server".into(), detail: detail.into(), acceptable: false });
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

/// Apart from `machines`: that it is back does not mean that there is memory now.
fn memory_ends(f: &mut Findings, m: &mut Memory, now: u64, feed: &Feed) {
    f.known.insert(Rule::VmMemory);
    for d in &feed.memory_ends {
        let s = m.short.entry(d.id).or_default();
        if s.at != d.at {
            let times = if s.over { 1 } else { s.times + 1 };
            *s = Short { name: d.name.clone(), at: d.at, own: d.own, why: d.why.clone(), times, off: true, over: false };
        }
    }
    m.short.retain(|id, s| {
        let v = feed.vms.iter().find(|v| v.id == *id);
        s.off &= v.is_some_and(|v| !v.stop_asked && matches!(v.status.as_str(), "stopped" | "starting" | "unknown"));
        let recent = now.saturating_sub(s.at) < DAY;
        s.over |= !s.off && !recent;
        if !s.over {
            let title = if s.own { format!("The system stopped machine {}: its process took too much memory", s.name) } else { format!("The system stopped machine {} for lack of memory", s.name) };
            let mut detail = s.why.clone();
            if s.times > 1 {
                detail += &format!(" It has happened {} times since this alert began.", s.times);
            }
            match v {
                _ if s.off => detail += " Its page says how much was in use and who had it.",
                Some(v) if v.status == "running" => detail += " It is running again.",
                Some(_) => {}
                None => detail += " It is no longer on this node.",
            }
            if !s.own {
                detail += " Shut down or move something, or give a machine less memory, or it may happen again.";
            }
            f.problems.push(Problem { rule: Rule::VmMemory, subject: id.to_string(), title, detail, acceptable: true });
        }
        !s.over || recent || feed.memory_ends.iter().any(|d| d.id == *id)
    });
}

/// From here on there is still time to look at it: nothing is left out yet.
const CROWDED: f64 = 0.8;

/// What the cluster knows of the protected machines.
fn known(f: &mut Findings, feed: &Feed) {
    f.known.extend([Rule::CopyChanged, Rule::MachineAccess]);
    let mut problem = |rule, v: &Vm, title: String, detail: String| f.problems.push(Problem { rule, subject: v.id.to_string(), title, detail, acceptable: rule == Rule::CopyChanged && v.copy_behind.is_none() });
    for v in &feed.vms {
        if let Some(why) = &v.copy_behind {
            problem(Rule::CopyChanged, v, format!("Machine {} would start on another node as it was before", v.name), format!("Its last changes could not be given to the nodes that would start it if this one failed: {why}. It is tried again every few seconds. Until then, do not count on what was changed in its settings or its disks if this node fails."));
        } else if v.copy_changed {
            problem(Rule::CopyChanged, v, format!("Machine {} was started with a configuration that the cluster does not know", v.name), "The configuration that its node left in the shared location is not the one that it told the cluster. Either somebody changed it there, or that node wrote it while it was cut off, or it could not write there its last changes. The machine runs, and who has access to it does not come from there. Look at its settings and at its disks, and at who can write in that location. When it is as it should be, say it here.".into());
        }
        if v.access_unread {
            problem(Rule::MachineAccess, v, format!("Machine {} waits for the cluster to say who has access to it", v.name), "It was started here because its node failed, and the cluster has not been read since. Until then its tags give no access and it is in no group of the networks, so nothing that the rules allow to those groups counts for it. It is tried again every few seconds. If it cannot wait, accept the tag here, in Users, Roles and groups, and add it to its groups in Networks: that is kept.".into());
        } else if let Some(why) = &v.no_access {
            problem(Rule::MachineAccess, v, format!("Machine {} is without the access that its tags gave", v.name), format!("It was started here because its node failed, and {why}. Whoever had it by a tag does not see it until an administrator accepts the tag here, in Users, Roles and groups."));
        }
    }
    if let Some(full) = feed.shelf_full {
        f.known.insert(Rule::ClusterRoom);
        if full >= CROWDED {
            f.problems.push(Problem { rule: Rule::ClusterRoom, subject: "access".into(), title: "The cluster is running out of room for who has access".into(), detail: format!("{:.0}% of what it keeps for that is taken. When it is full, the machines that are protected or changed from then on lose the access given by tags if their node fails, until somebody accepts it again. High availability has its own room and goes on. Take off tags that nobody uses.", full.min(1.0) * 100.0), acceptable: false });
        }
    }
}

fn machines(f: &mut Findings, cfg: &Rules, m: &mut Memory, now: u64, feed: &Feed) {
    f.known.insert(Rule::VmStopped);
    f.known.insert(Rule::Groups);
    f.known.insert(Rule::Connections);
    feed.vms.iter().for_each(|v| crowded(f, "Machine", v.id, &v.name, v.connections.as_ref()));
    for (v, l) in feed.vms.iter().filter_map(|v| Some((v, v.left_groups.as_ref().filter(|l| !l.groups.is_empty())?))) {
        let (one, all) = (l.groups.len() == 1, l.groups.join(", "));
        let came = l.why.as_ref().map_or_else(|| format!("It came from {}", l.from), |why| format!("It was restored ({why})"));
        let detail = format!("{came} and is no longer in the {} {all}, so nothing that the rules allow to {} counts for it. Networks offers to put it back, or to leave it out.",
            if one { "group" } else { "groups" }, if one { "that group" } else { "those groups" });
        f.problems.push(Problem { rule: Rule::Groups, subject: v.id.to_string(), title: format!("Machine {} is not in the groups where it was", v.name), detail, acceptable: false });
    }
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
                // One alert for each end is enough.
                let told = m.short.get(&v.id).is_some_and(|s| s.off) && !cfg.disabled.iter().any(|d| covers(d, &key(Rule::VmMemory, v.id)));
                seen.running &= !v.stop_asked && !told;
                if seen.running && let Some(why) = &v.ended {
                    problem(format!("Machine {} was ended by the system or from outside", v.name), why);
                } else if seen.running {
                    problem(format!("Machine {} stopped by itself", v.name), "Nobody asked Oxhive to stop it: it was switched off from inside, or QEMU or the node failed.");
                }
            }
            "io-error" => problem(format!("Machine {} is halted by a disk error", v.name), "QEMU paused it because it could not read or write its disks, often for lack of space."),
            "second-copy" => problem(format!("Two copies of machine {} ran at once", v.name), "Another node started it while it still ran here, because somebody said that it did not. Both wrote on its disk, which may be damaged. The copy of this node is paused and writes nothing more. Look at the disk of the one that runs, restore a backup if it is damaged, and then force stop the one of this node."),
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

/// Seconds without one refused, to say that it is over.
const CROWD: u64 = 600;

fn crowded(f: &mut Findings, what: &str, id: u32, name: &str, c: Option<&Connections>) {
    let Some(c) = c.filter(|c| c.ago.is_some_and(|s| s < CROWD)) else { return };
    let detail = format!("One of its cards has {} open connections in the node, which is all that it may have, or opens new ones faster than that allows. The ones that are open go on, and new ones do not begin. If it serves many people, raise the limit in its settings. If it does not, look at which of its programs opens so many.", c.limit);
    f.problems.push(Problem { rule: Rule::Connections, subject: id.to_string(), title: format!("{what} {name} cannot open more connections"), detail, acceptable: false });
}

/// Starts in a row after which one that comes back by itself is told: the waits between the first ones are of seconds.
const FELL: u32 = 3;
/// Percent of its disk or of a volume, to start and to end.
const FULL: (u64, u64) = (90, 85);

fn why(e: &Ended) -> String {
    match e {
        Ended { problem: Some(p), .. } => p.trim_end_matches('.').into(),
        Ended { out_of_memory: true, .. } => "It used all the memory that it may use".into(),
        Ended { signal: Some(s), .. } => format!("It ended because of signal {s}"),
        Ended { code: Some(c), .. } => format!("It ended by itself with code {c}"),
        _ => "It ended, and how is not known: nobody was looking".into(),
    }
}

/// With this much free there is time, whatever the percentage says: a tenth of a large disk is a lot of room.
const ROOMY: (u64, u64) = (20 << 30, 30 << 30);

/// The file systems inside each machine: one alert for the machine, with all of them.
fn inside(f: &mut Findings, cfg: &Rules, m: &mut Memory, now: u64, feed: &Feed, active: &BTreeSet<String>) {
    f.known.insert(Rule::VmSpace);
    // One that is off for a while goes on where it was.
    m.inside.retain(|(id, path), _| feed.vms.iter().any(|v| v.id == *id && v.file_systems.as_ref().is_none_or(|l| l.iter().any(|s| s.path == *path && s.used >= s.total / 2))));
    for v in &feed.vms {
        let Some(all) = &v.file_systems else {
            f.unknown.insert(key(Rule::VmSpace, v.id));
            continue;
        };
        let on = active.contains(&key(Rule::VmSpace, v.id));
        let (full, roomy) = if on { (FULL.1, ROOMY.1) } else { (FULL.0, ROOMY.0) };
        let mut said: Vec<(&FileSystem, String)> = vec![];
        for s in all.iter().filter(|s| s.total > 0 && s.used >= s.total / 2) {
            let free = s.total.saturating_sub(s.used);
            let history = m.inside.entry((v.id, s.path.clone())).or_default();
            history.add(now, s.total, free);
            let soon = history.forecast(now, free).filter(|h| *h < cfg.disk_full_hours as f64 * if on { 2.0 } else { 1.0 });
            if soon.is_some() || (u128::from(s.used) * 100 / u128::from(s.total) >= full.into() && free < roomy) {
                let when = soon.map_or(String::new(), |h| format!(", and at the present rate it will be full in about {:.0} hours", h.max(1.0)));
                said.push((s, format!("{} has {} free of {}{when}.", s.path, size(free), size(s.total))));
            }
        }
        if said.is_empty() {
            continue;
        }
        said.sort_by_key(|(s, _)| s.total.saturating_sub(s.used));
        let title = if let [(s, _)] = said.as_slice() { format!("{} in machine {} is almost full", s.path, v.name) } else { format!("{} disks in machine {} are almost full", said.len(), v.name) };
        let detail = format!("{} It is what its system says. When it is full, its programs cannot write. Delete there what is not needed, or give the disk more size in the page of the machine, and then make the file system larger from inside.", said.iter().take(4).map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" "));
        f.problems.push(Problem { rule: Rule::VmSpace, subject: v.id.to_string(), title, detail, acceptable: false });
    }
}

fn containers(f: &mut Findings, m: &mut Memory, now: u64, feed: &Feed, active: &BTreeSet<String>) {
    f.known.extend([Rule::ContainerStopped, Rule::ContainerSpace]);
    let Some(boxes) = &feed.boxes else {
        if let Some(e) = &feed.boxes_error {
            let detail = format!("{}. Those that were running go on, but until it answers nobody is watching them.", e.trim_end_matches('.'));
            f.problems.push(Problem { rule: Rule::NoData, subject: "containers".into(), title: "The containers module does not answer".into(), detail, acceptable: false });
        }
        for id in m.boxes.keys() {
            f.unknown.extend([key(Rule::ContainerStopped, id), key(Rule::Backup, id), key(Rule::Connections, id)]);
        }
        f.unknown.extend(active.iter().filter(|k| covers(Rule::ContainerSpace.spec().name, k)).cloned());
        return;
    };
    m.boxes.retain(|id, _| boxes.iter().any(|b| b.id == *id));
    for b in boxes {
        let seen = m.boxes.entry(b.id).or_insert(SeenBox { since: now, accepted: false });
        seen.accepted &= b.state == "stopped";
        crowded(f, "Container", b.id, &b.name, b.connections.as_ref());
        if let Some((title, detail, acceptable)) = fallen(b).filter(|p| !(p.2 && seen.accepted)) {
            f.problems.push(Problem { rule: Rule::ContainerStopped, subject: b.id.to_string(), title, detail, acceptable });
        }
        let own = (b.id.to_string(), format!("The disk of container {}", b.name), "give it a larger disk in its settings and restart it", b.disk);
        let volumes = b.volumes.iter().map(|(v, room)| (format!("{}:{v}", b.id), format!("Volume {v} of container {}", b.name), "copy it to a larger volume", *room));
        for (subject, what, cure, room) in std::iter::once(own).chain(volumes) {
            // Of one that is stopped it is not measured.
            let Some((used, total)) = room.filter(|r| r.1 > 0) else {
                f.unknown.insert(key(Rule::ContainerSpace, subject));
                continue;
            };
            let limit = if active.contains(&key(Rule::ContainerSpace, &subject)) { FULL.1 } else { FULL.0 };
            if used.saturating_mul(100) / total >= limit {
                let detail = format!("{} free of {}. When it is full, its programs cannot write. Delete what is not needed, or {cure}.", size(total.saturating_sub(used)), size(total));
                f.problems.push(Problem { rule: Rule::ContainerSpace, subject, title: format!("{what} is almost full"), detail, acceptable: false });
            }
        }
    }
}

/// What is wrong with how it runs, how it is told, and whether a person may say that it is meant to be so.
fn fallen(b: &Container) -> Option<(String, String, bool)> {
    if b.state == "paused" {
        return Some((format!("Container {} waits for space", b.name), "The drive of the node is almost full. It goes on by itself when there is room.".into(), false));
    }
    if b.tries >= FELL {
        let why = b.ended.as_ref().map_or("It ended by itself".into(), why);
        return Some((format!("Container {} does not stay up", b.name), format!("{why}. It was started again {} times and it did not last ten minutes. Its output usually says the reason.", b.tries), false));
    }
    if b.state != "stopped" || b.busy {
        return None;
    }
    if let Some(e) = &b.start_failed {
        return Some((format!("Container {} did not start with the node", b.name), format!("{}.", e.trim_end_matches('.')), true));
    }
    // It comes back by itself; it finished its work; or whoever started it was already told why it could not.
    let e = b.ended.as_ref().filter(|e| !e.asked && !b.restart && e.problem.is_none() && (e.code != Some(0) || e.out_of_memory))?;
    Some((format!("Container {} ended by itself", b.name), format!("{}. Nothing starts it again, because its settings do not ask for it. Its output usually says the reason.", why(e)), true))
}

fn space(f: &mut Findings, cfg: &Rules, m: &mut Memory, now: u64, feed: &Feed, active: &BTreeSet<String>) {
    f.known.insert(Rule::DiskSpace);
    // The drive of the backups cannot be measured while it does not answer.
    if feed.backups.is_none() {
        f.unknown.extend(["backups", "backups:files"].map(|s| key(Rule::DiskSpace, s)));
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
            detail += if s.name == "containers" { " When it is almost full, the containers wait until there is room." } else { " A machine that cannot write is paused." };
            f.problems.push(Problem { rule: Rule::DiskSpace, subject: s.name.clone(), title: format!("The drive of {of} is running out of space"), detail, acceptable: false });
        } else if let Some((left, all)) = s.files_left {
            // A drive with a lot of space that takes no more files is as full as another. If it lacks both, one alert is enough.
            let subject = format!("{}:files", s.name);
            let least = cfg.disk_free_percent * if active.contains(&key(Rule::DiskSpace, &subject)) { 1.2 } else { 1.0 };
            let percent = left as f64 / all.max(1) as f64 * 100.0;
            if percent < least {
                let detail = format!("{left} more fit, of {all} ({percent:.0}%), although it has {} free. Without any left nothing new can be written there{}. How many fit was decided when it was formatted: delete what is not needed, or take part of it to another drive.", size(s.free), if s.name == "backups" { ", and each backup needs thousands" } else { "" });
                f.problems.push(Problem { rule: Rule::DiskSpace, subject, title: format!("The drive of {of} is running out of files"), detail, acceptable: false });
            }
        }
    }
}

/// Before the system has to end a machine: `VmMemory` is when it did.
fn node_memory(f: &mut Findings, m: &mut Memory, now: u64, feed: &Feed, active: &BTreeSet<String>) {
    let on = || feed.vms.iter().filter(|v| v.memory_used > 0);
    m.took.retain(|id, _| on().any(|v| v.id == *id));
    for v in on() {
        let t = m.took.entry(v.id).or_default();
        if t.started != v.started || t.samples.back().is_some_and(|s| s.0 > now) {
            *t = Took { started: v.started, samples: VecDeque::new() };
        }
        if t.samples.back().is_none_or(|s| now - s.0 >= 60) {
            t.samples.push_back((now, v.memory_used));
        }
        t.samples.retain(|s| s.0 + LATELY >= now);
    }
    let n = &feed.node;
    if n.memory_total == 0 {
        return;
    }
    f.known.insert(Rule::NodeMemory);
    let free = n.memory_total.saturating_sub(n.memory_used);
    // A twentieth, but what is little for a small node is not a lot of GiB in a large one.
    let least = (n.memory_total / 20).clamp(192 << 20, 2 << 30);
    if free >= least * if active.contains(&key(Rule::NodeMemory, "memory")) { 2 } else { 1 } {
        return;
    }
    let grew = on().map(|v| (v.memory_used.saturating_sub(m.took[&v.id].samples.iter().map(|s| s.1).min().unwrap_or(0)), v)).filter(|(more, _)| *more >= GREW).max_by_key(|(more, v)| (*more, v.memory_used));
    let who = match grew {
        Some((more, v)) => format!("Machine {} grew the most in the last {} minutes: {} more, and it takes {}.", v.name, LATELY / 60, size(more), size(v.memory_used)),
        None => match on().max_by_key(|v| v.memory_used) {
            Some(v) => format!("No machine grew in the last {} minutes. The one with the most is {}, with {}.", LATELY / 60, v.name, size(v.memory_used)),
            None => "No machine takes any of it: it is something else on the node.".into(),
        },
    };
    let detail = format!("{} free of {}. {who} Shut down or move something, or the system will stop a machine when there is none left.", size(free), size(n.memory_total));
    f.problems.push(Problem { rule: Rule::NodeMemory, subject: "memory".into(), title: "The node is almost without memory".into(), detail, acceptable: false });
}

/// What the machine manager says in words.
fn told(f: &mut Findings, rule: Rule, all: &Option<Vec<Notice>>) {
    let Some(all) = all else { return };
    f.known.insert(rule);
    f.critical.extend(all.iter().filter(|n| n.critical).map(|n| key(rule, &n.subject)));
    f.problems.extend(all.iter().map(|n| Problem { rule, subject: n.subject.clone(), title: n.title.clone(), detail: n.detail.clone(), acceptable: false }));
}

/// The locations kept in several nodes. Two rules, for the same reason as the drives.
fn copies(f: &mut Findings, feed: &Feed) {
    f.known.extend([Rule::CopiesAtRisk, Rule::CopiesStopped]);
    for s in &feed.stores {
        let Some(health) = &s.copies else { continue };
        let of = s.name.strip_prefix("location-").unwrap_or(&s.name);
        let (rule, title, detail) = match health.as_str() {
            "at_risk" => (Rule::CopiesAtRisk, format!("Disks in {of} do not have all their copies"), "They work, but if another node fails now they stop or are lost. They are completed by themselves when the node that is missing comes back or is replaced."),
            "stopped" => (Rule::CopiesStopped, format!("Disks in {of} are stopped"), "Their machines wait. The page of storage says what each disk needs."),
            "complete" if s.problem.is_none() => continue,
            // Getting better is not being well.
            _ => {
                f.unknown.extend([key(Rule::CopiesAtRisk, &s.name), key(Rule::CopiesStopped, &s.name)]);
                continue;
            }
        };
        f.problems.push(Problem { rule, subject: s.name.clone(), title, detail: detail.into(), acceptable: false });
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
        let boxes = (d.containers && feed.boxes.as_ref().is_some_and(|b| !b.is_empty())).then(|| "the containers".to_string());
        let on: Vec<String> = d.locations.iter().map(|l| l.as_ref().map_or("the machines".into(), |l| format!("storage location {l}"))).chain(boxes).collect();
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
    f.critical.extend(b.notices.iter().filter(|n| n.critical).map(|n| key(Rule::BackupStore, &n.subject)));
    f.known.insert(Rule::Attack);
    for (id, why) in &b.suspicious {
        let machine = feed.vms.iter().find(|v| v.id == *id).map(|v| format!("machine {}", v.name));
        let container = || feed.boxes.iter().flatten().find(|b| b.id == *id).map(|b| format!("container {}", b.name));
        let name = machine.or_else(container).unwrap_or_else(|| format!("machine {id}"));
        let detail = format!("{why}. None of its backups is deleted by its rule until somebody looks at them, in Backups.");
        f.problems.push(Problem { rule: Rule::Attack, subject: id.to_string(), title: format!("The last backup of {name} looks like an attack"), detail, acceptable: false });
    }
    f.known.insert(Rule::Backup);
    m.schedule = b.every_hours.map(|h| match m.schedule {
        Some((before, since)) if before == h => (h, since),
        _ => (h, now),
    });
    // Since when each one is known, if the automatic backups are also for it.
    let machines = feed.vms.iter().map(|v| (v.id, format!("Machine {}", v.name), (v.disks > 0).then(|| m.vms.get(&v.id).map_or(now, |s| s.since))));
    let containers = feed.boxes.iter().flatten().map(|c| (c.id, format!("Container {}", c.name), Some(m.boxes.get(&c.id).map_or(now, |s| s.since))));
    for (id, name, seen) in machines.chain(containers) {
        let own = b.vms.get(&id).cloned().unwrap_or_default();
        let mut problem = |title: String, detail: String| f.problems.push(Problem { rule: Rule::Backup, subject: id.to_string(), title, detail, acceptable: false });
        if own.damaged > 0 {
            let rest = if own.good > 0 { format!("{} good ones remain.", own.good) } else { "There is no good one.".into() };
            problem(format!("{name} has a damaged backup"), format!("{} did not pass the check. {rest} Check the drive, make a new backup and delete the damaged one.", own.damaged));
            continue;
        }
        let (Some((hours, since)), Some(seen)) = (m.schedule, seen) else { continue };
        // Counted from when it could have had one, and with time for a retry.
        let from = own.last_good.unwrap_or(0).max(since).max(seen);
        let limit = hours * HOUR + (hours * HOUR / 2).clamp(2 * HOUR, 24 * HOUR);
        if now.saturating_sub(from) > limit {
            let last = own.last_good.map_or("It has no good backup at all.".into(), |t| format!("The last good one is from {}.", crate::utc(t)));
            problem(format!("{name} has no recent backup"), format!("{last} One is due every {hours} hours."));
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

    /// Somebody has seen it: not a problem until it happens again.
    pub fn accept_memory(&mut self, id: u32) {
        if let Some(s) = self.short.get_mut(&id) {
            s.over = true;
        }
    }

    pub fn accept_box(&mut self, id: u32) {
        if let Some(b) = self.boxes.get_mut(&id) {
            b.accepted = true;
        }
    }
}
