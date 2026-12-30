//! What a rule can wait for, where each thing is heard, and what is done with what was heard.
//! Nothing here looks at the disk or at the clock.

use super::*;

/// Something that happens in this node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Happening {
    Started,
    ShutDown,
    Restarted,
    Created,
    Deleted,
    Copied,
    Moved,
    Restored,
    Imported,
    Exported,
    Backup,
    Snapshot,
    VmStopped,
    VmMemory,
    BackupMissing,
    Attack,
    DiskSpace,
    Module,
    Audit,
    DriveFailing,
    DriveWorn,
    NodeMemory,
    NoData,
    SignInFailed,
    AccessChanged,
    NetworkChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// A task that ended well.
    Ok,
    Failed,
    /// An alert.
    Begins,
    Ends,
    /// Something of the audit log.
    Happens,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    /// The end of a task.
    Task,
    /// An alert of `oxhive-watch`, which already waits before believing it.
    Alert,
    /// The audit log. Anybody can cause some of it, so it only sends messages.
    Record,
}

/// Where it is heard, whether it is of a machine, and how it is said when it goes well or begins, and
/// when it fails or ends. `{}` is the machine.
const TABLE: [(Happening, Source, bool, &str, &str); 26] = [
    (Happening::Started, Source::Task, true, "{} starts", "{} cannot start"),
    (Happening::ShutDown, Source::Task, true, "{} is shut down", "{} does not shut down"),
    (Happening::Restarted, Source::Task, true, "{} is restarted", "{} cannot be restarted"),
    (Happening::Created, Source::Task, true, "{} is created", "{} cannot be created"),
    (Happening::Deleted, Source::Task, true, "{} is deleted", "{} cannot be deleted"),
    (Happening::Copied, Source::Task, true, "{} is copied", "{} cannot be copied"),
    (Happening::Moved, Source::Task, true, "{} moves to another node", "{} cannot move to another node"),
    (Happening::Restored, Source::Task, true, "{} is restored from a backup", "{} cannot be restored from a backup"),
    (Happening::Imported, Source::Task, true, "{} is brought from elsewhere", "{} cannot be brought from elsewhere"),
    (Happening::Exported, Source::Task, true, "{} is exported", "{} cannot be exported"),
    (Happening::Backup, Source::Task, true, "a backup of {} is made", "a backup of {} fails"),
    (Happening::Snapshot, Source::Task, true, "a snapshot of {} is made", "a snapshot of {} fails"),
    (Happening::VmStopped, Source::Alert, true, "{} stops without being asked to", "{} is no longer stopped without having been asked to"),
    (Happening::VmMemory, Source::Alert, true, "the system stops {} for its memory", ""),
    (Happening::BackupMissing, Source::Alert, true, "{} has no good recent backup", "{} has a good recent backup again"),
    (Happening::Attack, Source::Alert, true, "the last backup of {} looks like an attack", "the backups of {} no longer look like an attack"),
    (Happening::DiskSpace, Source::Alert, false, "a drive of the node runs out of space", "a drive of the node has space again"),
    (Happening::Module, Source::Alert, false, "a module of the node keeps failing", "a module of the node works again"),
    (Happening::Audit, Source::Alert, false, "the audit log cannot be written", "the audit log can be written again"),
    (Happening::DriveFailing, Source::Alert, false, "a drive is about to fail", "a drive no longer says that it is about to fail"),
    (Happening::DriveWorn, Source::Alert, false, "a drive is wearing out", "a drive no longer says that it is wearing out"),
    (Happening::NodeMemory, Source::Alert, false, "the node is almost without memory", "the node has memory again"),
    (Happening::NoData, Source::Alert, false, "there is no data to watch the node", "there is data to watch the node again"),
    (Happening::SignInFailed, Source::Record, false, "somebody fails to sign in", ""),
    (Happening::AccessChanged, Source::Record, false, "users, roles, projects or tokens are changed", ""),
    (Happening::NetworkChanged, Source::Record, false, "the networks are changed", ""),
];

/// The names of the tasks, which are what people read. One that ends in a space goes on with something else.
const TASKS: &[(&str, Happening)] = &[
    ("start", Happening::Started), ("start without its devices", Happening::Started), ("automatic start", Happening::Started), ("start without asking the other site", Happening::Started),
    ("shut down", Happening::ShutDown), ("force stop", Happening::ShutDown),
    ("restart", Happening::Restarted), ("reset", Happening::Restarted),
    ("create", Happening::Created), ("create Linux for ARM", Happening::Created), ("delete", Happening::Deleted), ("copy to ", Happening::Copied), ("copy as it is now to ", Happening::Copied), ("create linked machine ", Happening::Copied), ("migrate", Happening::Moved),
    ("restore backup ", Happening::Restored), ("restore second copy ", Happening::Restored), ("start a machine from backup ", Happening::Restored),
    ("import ", Happening::Imported), ("bring a machine", Happening::Imported), ("export", Happening::Exported),
    ("back up", Happening::Backup), ("automatic backup", Happening::Backup), (super::super::checks::CHECK, Happening::Backup), ("create snapshot", Happening::Snapshot), (crate::tasks::SNAPSHOT, Happening::Snapshot),
];

/// The names of the alerts, and the ones that are not offered are those that several nodes see at once.
const ALERTS: &[(&str, Happening)] = &[
    ("vm_stopped", Happening::VmStopped), ("vm_memory", Happening::VmMemory), ("backup", Happening::BackupMissing), ("attack", Happening::Attack), ("disk_space", Happening::DiskSpace), ("module", Happening::Module),
    ("audit", Happening::Audit), ("drive_failing", Happening::DriveFailing), ("drive_worn", Happening::DriveWorn), ("node_memory", Happening::NodeMemory), ("no_data", Happening::NoData),
];

impl Happening {
    fn row(self) -> &'static (Happening, Source, bool, &'static str, &'static str) {
        TABLE.iter().find(|r| r.0 == self).expect("every event is in the table")
    }

    pub(super) fn source(self) -> Source {
        self.row().1
    }

    pub(super) fn is_of_a_machine(self) -> bool {
        self.row().2
    }

    pub(super) fn hows(self) -> &'static [How] {
        match self.source() {
            Source::Task => &[How::Ok, How::Failed],
            // It ends when somebody has seen it, which says nothing of the memory.
            Source::Alert if self == Self::VmMemory => &[How::Begins],
            Source::Alert => &[How::Begins, How::Ends],
            Source::Record => &[How::Happens],
        }
    }

    /// `of` is how the machine is called there.
    pub(super) fn words(self, how: How, of: &str) -> String {
        let (.., good, bad) = *self.row();
        if matches!(how, How::Failed | How::Ends) { bad } else { good }.replace("{}", of)
    }

    /// Whether it leaves a machine that was not here.
    pub(super) fn makes_one(self) -> bool {
        matches!(self, Self::Created | Self::Restored | Self::Imported)
    }

    pub(super) fn of_task(name: &str) -> Option<Self> {
        // It begins like a copy.
        if name == "copy to the other site all the time" {
            return None;
        }
        TASKS.iter().find(|(n, _)| if n.ends_with(' ') { name.starts_with(n) } else { name == *n }).map(|t| t.1)
    }

    /// An automatic backup that nobody has read yet: when it is, the task that reads it says whether there is one.
    pub(super) fn is_not_known(t: &crate::tasks::Task) -> bool {
        t.action == "automatic backup" && t.state == crate::tasks::State::Ok
    }

    /// From `rule:subject`.
    pub(super) fn of_alert(key: &str) -> Option<(Self, Option<u32>)> {
        let (rule, subject) = key.split_once(':')?;
        let what = ALERTS.iter().find(|a| a.0 == rule)?.1;
        if what.is_of_a_machine() { Some((what, Some(subject.parse().ok()?))) } else { Some((what, None)) }
    }

    pub(super) fn of_record(action: &str, result: &str) -> Option<Self> {
        if action == crate::audit::actions::LOGIN {
            return (result != "ok").then_some(Self::SignInFailed);
        }
        if result != "ok" {
            return None;
        }
        match action.split('.').next()? {
            "user" | "role" | "group" | "token" | "project" | "tag" => Some(Self::AccessChanged),
            "network" => Some(Self::NetworkChanged),
            _ => None,
        }
    }

    /// For the page to choose from.
    pub(super) fn all() -> Value {
        TABLE.iter().map(|(w, s, vm, ..)| {
            let of = if w.makes_one() { "a machine" } else { "one of its machines" };
            json!({ "event": w, "machine": vm, "only_tells": *s == Source::Record, "alert": *s == Source::Alert, "hows": w.hows().iter().map(|h| json!({ "how": h, "words": w.words(*h, of) })).collect::<Vec<_>>() })
        }).collect()
    }
}

// ---- What is decided ----

/// Older than this, it only sends its message.
pub(super) const OLD: u64 = 600;
/// What happens within it goes in one message.
pub(super) const TOGETHER: u64 = 30;
pub(super) const HOUR: u64 = 3600;
pub(super) const MOST_OF_ONE: usize = 3;
pub(super) const MOST_OF_ALL: usize = 20;

/// The machine of an event, as it was then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Seat {
    pub(super) uid: String,
    pub(super) id: u32,
    pub(super) name: String,
}

/// Something that happened and that a rule waits for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Heard {
    pub(super) rule: String,
    pub(super) what: Happening,
    pub(super) how: How,
    pub(super) at: u64,
    /// When what ended then had begun.
    pub(super) began: u64,
    /// When it was heard here.
    pub(super) noted: u64,
    pub(super) vm: Option<Seat>,
    /// Only if the rule asks for it.
    #[serde(default)]
    pub(super) why: Option<String>,
    /// Who could see the machine when it began, for when it is not here any more.
    #[serde(default)]
    pub(super) seen_by: Option<String>,
}

impl Heard {
    pub(super) fn words(&self) -> String {
        let of = self.vm.as_ref().map_or("a machine".into(), |v| format!("{} ({})", v.name, v.id));
        self.what.words(self.how, &of)
    }
}

/// One of the last times of a rule. Without an end it is under way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Time {
    pub(super) no: u64,
    /// When it happened.
    pub(super) at: u64,
    pub(super) words: String,
    pub(super) vm: Option<Seat>,
    /// The machine that is touched.
    #[serde(default)]
    pub(super) touches: Option<String>,
    #[serde(default)]
    pub(super) end: Option<Ended>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Ended {
    pub(super) ok: bool,
    pub(super) words: String,
}

/// What each rule did, to know when it is too much.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Past {
    /// Of the last hour: when, and because of which machines or over which one.
    pub(super) acts: Vec<(u64, BTreeSet<String>)>,
    /// From old to new.
    pub(super) times: Vec<Time>,
    /// Those that did not fit and are still to be said.
    pub(super) lost: u64,
    /// Why it paused itself.
    pub(super) halted: Option<String>,
    /// Its snapshots: the machine and the name.
    pub(super) snapshots: Vec<(String, String)>,
}

impl Past {
    /// Counts one more, unless it is too many.
    pub(super) fn count(&mut self, machines: BTreeSet<String>, now: u64) -> std::result::Result<(), String> {
        // One in the future was noted with a wrong clock.
        self.acts.retain(|a| a.0 <= now && a.0 + HOUR > now);
        if self.acts.len() >= MOST_OF_ALL {
            return Err(format!("It acted {MOST_OF_ALL} times within an hour, so it paused itself. It goes on when a person says so"));
        }
        if machines.iter().any(|m| self.acts.iter().filter(|a| a.1.contains(m)).count() >= MOST_OF_ONE) {
            return Err(format!("It acted {MOST_OF_ONE} times within an hour with the same machine, as when things cause each other, so it paused itself. It goes on when a person says so"));
        }
        self.acts.push((now, machines));
        Ok(())
    }

    fn is_busy_with(&self, uid: &str) -> bool {
        self.times.iter().any(|t| t.end.is_none() && t.touches.as_deref() == Some(uid))
    }
}

/// What is done, already counted.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Plan {
    Tell(Vec<Heard>, u64),
    Act(Heard),
    /// It is only said that nothing was done.
    TooOld(Heard),
    Halt(String, String),
}

/// What is done now with what waits, and what goes on waiting. `then` gives what each rule does, or
/// nothing for what is not to be done any more.
pub(super) fn decide<'a>(waiting: Vec<Heard>, then: impl Fn(&Heard) -> Option<&'a Then>, past: &mut BTreeMap<String, Past>, now: u64) -> (Vec<Plan>, Vec<Heard>) {
    let (mut plans, mut left) = (vec![], vec![]);
    let mut together: BTreeMap<String, Vec<Heard>> = BTreeMap::new();
    let mut halted = BTreeSet::new();
    let mut touched = BTreeSet::new();
    for h in waiting {
        let Some(t) = then(&h).filter(|_| !halted.contains(&h.rule)) else { continue };
        if t.what == Deed::Tell {
            together.entry(h.rule.clone()).or_default().push(h);
            continue;
        }
        let Some(uid) = t.on.as_ref().map(|m| &m.uid).or(h.vm.as_ref().map(|v| &v.uid)).cloned() else { continue };
        let p = past.entry(h.rule.clone()).or_default();
        if now.saturating_sub(h.at) > OLD {
            plans.push(Plan::TooOld(h));
        } else if p.is_busy_with(&uid) || touched.contains(&(h.rule.clone(), uid.clone())) {
            left.push(h);
        } else if let Err(why) = p.count([uid.clone()].into(), now) {
            halted.insert(h.rule.clone());
            left.retain(|l: &Heard| l.rule != h.rule);
            plans.push(Plan::Halt(h.rule, why));
        } else {
            touched.insert((h.rule.clone(), uid));
            plans.push(Plan::Act(h));
        }
    }
    for (rule, all) in together {
        // With a clock that went back they would wait for ever.
        if all.iter().all(|h| h.noted <= now && h.noted + TOGETHER > now) {
            left.extend(all);
            continue;
        }
        let p = past.entry(rule.clone()).or_default();
        match p.count(all.iter().filter_map(|h| h.vm.as_ref()).map(|v| v.uid.clone()).collect(), now) {
            Ok(()) => plans.push(Plan::Tell(all, std::mem::take(&mut p.lost))),
            Err(why) => plans.push(Plan::Halt(rule, why)),
        }
    }
    (plans, left)
}
