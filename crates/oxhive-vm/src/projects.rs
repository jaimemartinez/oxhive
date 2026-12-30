//! Projects: a tag with limits. What the machines accepted for that tag have together does not go
//! past them, and whoever may create machines with that tag does it alone.
//!
//! What is counted is what the machines and containers are given, on or off, not what they use at the moment.
//! A volume of containers counts as disk. The snapshots of a container do not, and each project says how many
//! each one may keep. What cannot be counted now is refused, never taken for nothing.

use crate::access::{Permission::*, What};
use crate::access_api::save;
use crate::api::App;
use crate::auth::{Auth, Change, Project, ProjectChange};
use crate::error::{Error, Result};
use crate::manager::{Manager, VmView};
use crate::model::{NewDisk, Settings};
use crate::users_api::me;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use oxhive_box::proto::is_box;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio::sync::OwnedMutexGuard;

/// The most that the machines and containers of a project have together. Null is without limit, and has to be written out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectLimits {
    #[serde(deserialize_with = "Option::deserialize")]
    pub machines: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cores: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub memory_mib: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub disk_gib: Option<u64>,
}

impl ProjectLimits {
    fn each(&self) -> [Option<u64>; 4] {
        [self.machines, self.cores, self.memory_mib, self.disk_gib]
    }

    pub fn is_empty(&self) -> bool {
        self.each().iter().all(Option::is_none)
    }
}

/// What a machine, or several, are given.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// And containers.
    machines: u64,
    /// In hundredths, because a container may have half of one.
    cores: u64,
    memory_mib: u64,
    disk_gib: u64,
}

impl Size {
    pub fn of_new(cores: u32, memory_mib: u64, disk_gib: u64) -> Self {
        Self { machines: 1, cores: cores.into(), memory_mib, disk_gib }
    }

    fn each(self) -> [u64; 4] {
        [self.machines, self.cores, self.memory_mib, self.disk_gib]
    }

    /// While it waits for its next start it counts as the largest of both.
    fn of(v: &VmView, disks: &[u64]) -> Self {
        let all = || [Some(v.settings()), v.next()].into_iter().flatten();
        Self {
            machines: 1,
            cores: all().map(|s| u64::from(s.cores) * 100).max().unwrap_or(0),
            memory_mib: all().map(|s| s.memory_mib).max().unwrap_or(0),
            disk_gib: disks.iter().fold(0, |n, d| n.saturating_add(*d)),
        }
    }

    pub fn new(s: &Settings, disks: &[NewDisk]) -> Self {
        Self { machines: 1, cores: u64::from(s.cores) * 100, memory_mib: s.memory_mib, disk_gib: disks.iter().fold(0, |n, d| n.saturating_add(d.size_gib)) }
    }

    /// `cpu` in hundredths of a processor.
    pub fn of_box(cpu: u64, memory_mib: u64, disk_gib: u64) -> Self {
        Self { machines: 1, cores: cpu, memory_mib, disk_gib }
    }

    fn view(self) -> Value {
        json!({ "machines": self.machines, "cores": cores(self.cores), "memory_mib": self.memory_mib, "disk_gib": self.disk_gib })
    }

    fn plus(self, o: Self) -> Self {
        let [machines, cores, memory_mib, disk_gib] = std::array::from_fn(|i| self.each()[i].saturating_add(o.each()[i]));
        Self { machines, cores, memory_mib, disk_gib }
    }
}

/// As a whole number if it is one, as it always was.
fn cores(hundredths: u64) -> Value {
    if hundredths.is_multiple_of(100) { json!(hundredths / 100) } else { json!(hundredths as f64 / 100.0) }
}

fn kind(id: Option<u32>) -> &'static str {
    if id.is_some_and(is_box) { "container" } else { "machine" }
}

/// None for one that has just been deleted.
fn size_of(m: &Manager, id: u32) -> Result<Option<(Size, Vec<u64>)>> {
    if is_box(id) {
        return Ok(m.box_size(id)?.map(|(cpu, memory, disk)| (Size::of_box(cpu, memory, disk), vec![])));
    }
    let Ok(v) = m.view(id) else { return Ok(None) };
    let disks = match m.largest_disks(id) {
        Err(e) if e.status == StatusCode::NOT_FOUND => return Ok(None),
        other => other?,
    };
    Ok(Some((Size::of(&v, &disks), disks)))
}

/// What a project has, leaving one out.
fn total(m: &Manager, p: &Project, but: Option<u32>) -> Result<Size> {
    let mut out = Size::default();
    for id in p.vms.iter().filter(|id| Some(**id) != but) {
        out = out.plus(size_of(m, *id)?.map(|(s, _)| s).unwrap_or_default());
    }
    for v in &p.volumes {
        out.disk_gib = out.disk_gib.saturating_add(m.volume_size(v)?);
    }
    Ok(out)
}

/// What is about to change.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    Create(Size),
    Settings { cores: u64, memory_mib: u64 },
    /// A container, whose settings say all of it.
    Becomes(Size),
    AddDisk(u64),
    Resize(usize, u64),
}

impl Step {
    pub fn settings(s: &Settings) -> Self {
        Self::Settings { cores: u64::from(s.cores) * 100, memory_mib: s.memory_mib }
    }

    fn after(self, now: Size, disks: &[u64]) -> Size {
        match self {
            Self::Create(size) | Self::Becomes(size) => size,
            Self::Settings { cores, memory_mib } => Size { cores, memory_mib, ..now },
            Self::AddDisk(gib) => Size { disk_gib: now.disk_gib.saturating_add(gib), ..now },
            Self::Resize(index, gib) => match disks.get(index) {
                Some(d) => Size { disk_gib: now.disk_gib.saturating_add(gib.saturating_sub(*d)), ..now },
                None => now,
            },
        }
    }
}

/// Only what grows is refused: a project that is already past its limits can be made smaller.
fn fits(limits: &ProjectLimits, others: Size, now: Size, then: Size) -> std::result::Result<(), String> {
    let total = others.plus(then).each();
    for (i, limit) in limits.each().into_iter().enumerate() {
        let Some(limit) = limit else { continue };
        // Of the cores, hundredths.
        let part = if i == 1 { 100 } else { 1 };
        if then.each()[i] > now.each()[i] && total[i] > limit.saturating_mul(part) {
            let what = ["machines and containers", "cores", "MiB of memory", "GiB of disk"][i];
            let has = if i == 1 { cores(total[i]) } else { json!(total[i]) };
            return Err(format!("it would have {has} {what}, and its limit is {limit}"));
        }
    }
    Ok(())
}

/// The projects that limit one change of one machine, for whoever asks.
pub struct Bound {
    auth: Arc<Auth>,
    manager: Arc<Manager>,
    vm: Option<u32>,
    /// Of a machine that does not exist yet.
    joins: BTreeSet<String>,
    /// Whoever may do the same to every machine is not limited.
    free: bool,
    /// The projects whose numbers they may know.
    told: BTreeSet<String>,
}

impl Bound {
    fn new(app: &App, vm: Option<u32>, joins: BTreeSet<String>, free: bool) -> Self {
        let me = me();
        let told = app.auth.projects().into_keys().filter(|t| me.access.in_project(t)).collect();
        Self { auth: app.auth.clone(), manager: app.manager.clone(), vm, joins, free, told }
    }

    /// For a machine that there is.
    pub fn on(app: &App, vm: u32) -> Self {
        Self::new(app, Some(vm), BTreeSet::new(), me().access.may(VmConfigure, What::Node))
    }

    /// For a new one. Without permission over the whole node it has to be in a project of theirs.
    pub fn new_machine(app: &App, id: Option<u32>, s: &Settings) -> Result<Self> {
        let me = me();
        if me.access.may(VmCreate, What::Node) {
            return Ok(Self::new(app, None, BTreeSet::new(), true));
        }
        // A number that is refused would tell that there is a machine they do not see.
        if id.is_some() {
            return Err(Error { status: StatusCode::FORBIDDEN, message: "The number of the machine is chosen here: do not send one".into() });
        }
        let mine: BTreeSet<String> = me.access.projects().map(str::to_owned).collect();
        let joins: BTreeSet<String> = s.tags.iter().filter(|t| mine.contains(*t)).cloned().collect();
        if joins.is_empty() {
            let names = mine.into_iter().collect::<Vec<_>>().join(", ");
            return Err(Error::bad(format!("Say the project of the machine by its tag. You can create machines in: {names}")));
        }
        Ok(Self::new(app, None, joins, false))
    }

    /// For one that a card of the catalogue gives to that project, whoever asks for it.
    pub fn of_project(app: &App, tag: &str) -> Self {
        Self { told: [tag.into()].into(), ..Self::new(app, None, [tag.into()].into(), false) }
    }

    /// The tags for which the new machine is accepted from the start.
    pub fn joins(&self) -> Vec<String> {
        self.joins.iter().cloned().collect()
    }

    fn projects(&self) -> BTreeMap<String, Project> {
        if self.free {
            return BTreeMap::new();
        }
        let mut all = self.auth.projects();
        all.retain(|t, p| self.joins.contains(t) || self.vm.is_some_and(|id| p.vms.contains(&id)));
        all
    }

    /// The most that this container may keep, if anything limits it.
    pub fn snapshots(&self) -> Option<u32> {
        self.projects().into_values().map(|p| p.snapshots).min()
    }

    /// To answer at once. What decides is the same inside `turn`.
    pub fn check(&self, step: Step) -> Result<()> {
        let all = self.projects();
        // Its limits may have been taken away while this waited.
        if self.joins.iter().any(|t| !all.contains_key(t)) {
            return Err(Error::conflict("That project no longer exists"));
        }
        let what = kind(self.vm);
        let (now, disks) = match self.vm {
            Some(id) if !all.is_empty() => size_of(&self.manager, id)?.ok_or_else(|| Error::not_found(format!("That {what} no longer exists")))?,
            _ => Default::default(),
        };
        let then = step.after(now, &disks);
        // What does not grow needs no count, so another one that is not known now does not stop it.
        if then.each().iter().zip(now.each()).all(|(then, now)| *then <= now) {
            return Ok(());
        }
        for (tag, p) in all {
            let others = total(&self.manager, &p, self.vm).map_err(|e| {
                // Not to whoever asks, who may not know of that machine.
                eprintln!("Warning: the project {tag} cannot be counted: {}", e.message);
                Error::conflict(format!("What the project of this {what} has cannot be counted now: the log of the server says why"))
            })?;
            if let Err(why) = fits(&p.limits, others, now, then) {
                return Err(Error::conflict(if self.told.contains(&tag) {
                    format!("This does not fit in the project {tag}: {why}")
                } else {
                    // The numbers would tell what the machines that they do not see have.
                    format!("This does not fit in the limits of the project of this {what}")
                }));
            }
        }
        Ok(())
    }

    /// Checked with every other change of the same projects waiting. It has to be held until the
    /// change can be counted.
    pub async fn turn(&self, step: Step) -> Result<Vec<OwnedMutexGuard<()>>> {
        let mut held = vec![];
        // Always in the same order, so that two never wait for each other.
        for tag in self.projects().into_keys() {
            held.push(self.auth.project_turn(&tag).lock_owned().await);
        }
        self.check(step)?;
        Ok(held)
    }

    /// Taking the tag off would take the machine out of what is counted.
    pub fn check_tags(&self, tags: &[String]) -> Result<()> {
        match self.projects().into_keys().find(|t| !tags.contains(t)) {
            Some(t) => Err(Error { status: StatusCode::FORBIDDEN, message: format!("The tag {t} is the project of this {}: only whoever may change every machine takes it off", kind(self.vm)) }),
            None => Ok(()),
        }
    }
}

/// The limits that the projects of this machine are past. It says so and prevents nothing: a machine that comes
/// from another node, or that starts here because its own is gone, is worth more than a limit.
pub fn past(auth: &Auth, m: &Manager, vm: u32) -> Vec<String> {
    let mut out = vec![];
    for (tag, p) in auth.projects().into_iter().filter(|(_, p)| p.vms.contains(&vm)) {
        let Ok(used) = total(m, &p, None) else { continue };
        let over = beyond(&p.limits, used);
        if !over.is_empty() {
            out.push(format!("The project {tag} is past the limit here: {}", over.join(", ")));
        }
    }
    out
}

fn beyond(limits: &ProjectLimits, used: Size) -> Vec<String> {
    let each = limits.each().into_iter().zip(used.each()).zip(["machines and containers", "cores", "MiB of memory", "GiB of disk"]);
    each.filter_map(|((l, n), what)| {
        // Of the cores, hundredths.
        let (part, has) = if what == "cores" { (100, cores(n)) } else { (1, json!(n)) };
        l.filter(|l| n > l.saturating_mul(part)).map(|l| format!("{has} {what} of {l}"))
    }).collect()
}

/// Those of whoever asks, with what there is in each one.
pub async fn list(State(app): State<App>) -> Result<Json<Value>> {
    let access = &me().access;
    let mut out = vec![];
    for (tag, p) in app.auth.projects().into_iter().filter(|(t, _)| access.in_project(t)) {
        // Null if it is not known now, which is not that it has nothing.
        let used = total(&app.manager, &p, None).map(Size::view).inspect_err(|e| eprintln!("Warning: the project {tag} cannot be counted: {}", e.message)).ok();
        let create = access.may(VmCreate, What::Project(&tag));
        let copies: u64 = p.vms.iter().filter(|id| is_box(**id)).map(|id| app.manager.box_snapshots_size(*id)).sum();
        out.push(json!({ "tag": tag, "limits": p.limits, "used": used, "create": create, "snapshots": p.snapshots, "snapshot_bytes": copies }));
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewLimits {
    limits: ProjectLimits,
    /// The most snapshots that each container of the project keeps: 8 if nobody said another number. Without it, as it was.
    #[serde(default)]
    snapshots: Option<u32>,
    /// The one of `POST /access/preview`: if this no longer does the same, it is refused.
    #[serde(default)]
    seen: Option<String>,
}

pub async fn set(State(app): State<App>, Path(tag): Path<String>, Json(b): Json<NewLimits>) -> Result<StatusCode> {
    let what = format!("change the limits of the project {}", tag.escape_debug());
    save(&app, what, Change { project: Some(ProjectChange { tag, limits: Some(b.limits), snapshots: b.snapshots }), ..Default::default() }, b.seen).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(State(app): State<App>, Path(tag): Path<String>) -> Result<StatusCode> {
    let what = format!("remove the limits of the project {}", tag.escape_debug());
    save(&app, what, Change { project: Some(ProjectChange { tag, limits: None, snapshots: None }), ..Default::default() }, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(machines: u64, cores: u64, memory_mib: u64, disk_gib: u64) -> Size {
        Size { machines, cores: cores * 100, memory_mib, disk_gib }
    }

    #[test]
    fn only_what_grows_past_a_limit_is_refused() {
        let limits = ProjectLimits { machines: Some(2), cores: Some(4), memory_mib: None, disk_gib: Some(100) };
        let (none, one) = (Size::default(), size(1, 2, 1024, 50));
        assert!(fits(&limits, one, none, one).is_ok(), "up to the limit itself");
        assert!(fits(&limits, one, none, size(1, 3, 0, 0)).unwrap_err().contains("5 cores"));
        assert!(fits(&limits, one, none, size(1, 1, u64::MAX, 51)).unwrap_err().contains("101 GiB"));
        assert!(fits(&limits, size(2, 0, 0, 0), none, size(1, 0, 0, 0)).is_err());
        assert!(fits(&limits, one, none, size(1, 1, 0, u64::MAX)).is_err(), "it does not wrap around");
        // Half a core of a container is not nothing, nor a whole one.
        let half = |n: u64| Size::of_box(n * 50, 0, 0);
        assert!(fits(&limits, one, none, half(4)).is_ok());
        assert!(fits(&limits, one, none, half(5)).unwrap_err().contains("4.5 cores, and its limit is 4"));
        // Already past them, because the limits came later.
        let past = size(5, 9, 0, 500);
        assert!(fits(&limits, past, one, size(1, 1, 9999, 50)).is_ok());
        assert!(fits(&limits, past, one, size(1, 3, 0, 50)).is_err());
    }

    #[test]
    fn what_is_past_a_limit_is_said() {
        let limits = ProjectLimits { machines: Some(2), cores: Some(4), memory_mib: None, disk_gib: Some(100) };
        assert!(beyond(&limits, size(2, 4, 9999, 100)).is_empty());
        assert_eq!(beyond(&limits, size(3, 4, 9999, 101)), ["3 machines and containers of 2", "101 GiB of disk of 100"]);
        assert_eq!(beyond(&limits, Size::of_box(450, 0, 0)), ["4.5 cores of 4"]);
    }

    #[test]
    fn a_disk_counts_as_the_largest_it_can_be_again() {
        // The first one has 10 now.
        let disks = [50, 5];
        let now = size(1, 1, 64, 55);
        assert_eq!(Step::Resize(0, 40).after(now, &disks), now);
        assert_eq!(Step::Resize(0, 60).after(now, &disks).disk_gib, 65);
        assert_eq!(Step::Resize(1, 6).after(now, &disks).disk_gib, 56);
        assert_eq!(Step::Resize(7, 6).after(now, &disks), now);
        assert_eq!(Step::AddDisk(u64::MAX).after(now, &disks).disk_gib, u64::MAX);
    }
}
