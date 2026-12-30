//! Machines of another site that can go on in this one, and the plans to do it.
//!
//! A plan says which ones, in what order and with which networks here. It is carried out in three
//! ways: a rehearsal, with machines that have no network and are deleted at the end; a move, that
//! asks the other site to shut them down and send the last changes; and a takeover, for when the
//! other site is gone. The marks that keep a machine from being in both are explained in `away.rs`.

use super::away::{self, Note, READY};
use super::backup::blocking;
use crate::tls::write_private;
use super::*;
use crate::tasks::{Tasks, now};
use oxhive_backup::{Listed, Repo, Secret};
use std::collections::BTreeSet;

const PLANS: &str = "plans.json";
/// Beside: an earlier version refuses a plan with a field that it does not know.
const NAMES: &str = "plan-names.json";
const RUN: &str = "plan-run.json";
const RUNS: &str = "plan-runs.json";
const CAME: &str = "came.json";
const KEPT_RUNS: usize = 30;
const LOOK: Duration = Duration::from_secs(2);
/// For the other site to shut a machine down and send its last changes.
const HAND_OVER: Duration = Duration::from_secs(30 * 60);
/// For the other site to confirm that it let a machine go.
const CONFIRM: Duration = Duration::from_secs(if cfg!(test) { 30 } else { 60 });
const GUEST: Duration = Duration::from_secs(300);
/// A plan that was cut goes on by itself if it was so recently: later, what somebody decided then may
/// not be what they want now.
const RECENT: Duration = Duration::from_secs(3600);
/// If the plan itself were what ends this server, it would never stop.
const TIMES: u32 = 3;
const TIDY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const NOT_BACK: &str = "What this plan had asked for could not be given back yet, and may stay off there. This server goes on trying; what it had already taken has a button to give it back";

/// In the folder of a machine that came from the other site.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Came {
    site: String,
    identity: String,
    run: String,
    rehearsal: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanStep {
    /// Identities of the machines, which start one after another.
    pub machines: Vec<String>,
    /// Before the next step.
    #[serde(default)]
    pub wait_seconds: u32,
    /// Wait also until their guests answer.
    #[serde(default)]
    pub wait_guest: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub site: String,
    pub steps: Vec<PlanStep>,
    /// Networks of there, and which ones they are here. Empty is no network.
    #[serde(default)]
    pub networks: BTreeMap<String, String>,
}

/// How a machine is called here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameHere {
    /// Null for the one that it has there or, if somebody has it here, another one.
    #[serde(default)]
    pub name: Option<String>,
    /// Null for the one that it has there or, if somebody has it here, the first free one.
    #[serde(default)]
    pub number: Option<u32>,
}

/// By its identity.
type NamesHere = BTreeMap<String, NameHere>;

/// A plan as somebody asks for it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPlan {
    pub site: String,
    pub steps: Vec<PlanStep>,
    /// Networks of there, and which ones they are here. Empty is no network.
    #[serde(default)]
    pub networks: BTreeMap<String, String>,
    /// Names and numbers here of its machines, by their identity. Null leaves them as they are.
    #[serde(default)]
    pub here: Option<BTreeMap<String, NameHere>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Way {
    Rehearse,
    Move,
    Take,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRun {
    pub way: Way,
    /// Somebody knows that the machines are not running there. Only to take them.
    #[serde(default)]
    pub other_is_off: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Turn {
    identity: String,
    name: String,
    /// `waiting`, `asked`, `handed`, `returned`, `starting`, `ready` or `failed`.
    state: String,
    /// When the other site was asked to shut it down.
    #[serde(default)]
    asked: Option<u64>,
    /// When its point was made, and how old it was when the plan began.
    point: Option<u64>,
    behind: Option<u64>,
    vm: Option<u32>,
    /// Seconds since the plan began.
    running: Option<u64>,
    ready: Option<u64>,
    /// Whether its guest answered. Null if nobody asked it.
    guest: Option<bool>,
    why: Option<String>,
    /// What is not as the plan said, although it started.
    #[serde(default)]
    note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Run {
    id: String,
    plan: String,
    site: String,
    way: Way,
    started: u64,
    ended: Option<u64>,
    ok: bool,
    seconds: u64,
    machines: Vec<Turn>,
    error: Option<String>,
    #[serde(default)]
    other_is_off: bool,
    #[serde(default)]
    cancelled: bool,
    /// Times that it went on by itself after this server ended.
    #[serde(default)]
    again: u32,
}

#[derive(Default)]
pub(super) struct Sites {
    open: Mutex<BTreeMap<String, Arc<Vault>>>,
    turn: tokio::sync::Mutex<()>,
    now: Mutex<Option<Run>>,
    stop: AtomicBool,
    file: Mutex<()>,
}

/// How a network is named in a plan. The ones of the node itself need nothing here.
fn network_key(n: &Network) -> Option<String> {
    match n {
        Network::User { .. } => None,
        Network::Bridge { bridge, .. } => Some(format!("bridge:{bridge}")),
        Network::Named { network, .. } => Some(format!("network:{network}")),
    }
}

/// The cards of a machine as they are here. An error if the plan does not say what to do with one.
fn translate(cards: Vec<crate::model::Card>, networks: &BTreeMap<String, String>) -> Result<Vec<crate::model::Card>> {
    let mut out = vec![];
    for mut c in cards {
        let Some(key) = network_key(&c.network) else {
            out.push(c);
            continue;
        };
        let to = networks.get(&key).ok_or_else(|| Error::conflict(format!("The plan does not say which network is {key} here")))?;
        c.network = match (to.split_once(':'), c.network) {
            (None, _) if to.is_empty() => continue,
            (Some(("bridge", b)), _) => Network::Bridge { bridge: b.into(), tap: None },
            (Some(("network", n)), Network::Named { addresses, any_address, dhcp_server, .. }) => Network::Named { network: n.into(), addresses, any_address, dhcp_server, tap: None },
            (Some(("network", n)), _) => Network::Named { network: n.into(), addresses: vec![], any_address: false, dhcp_server: false, tap: None },
            _ => return Err(Error::bad(format!("{to} is not a network: write bridge:NAME or network:NAME"))),
        };
        out.push(c);
    }
    Ok(out)
}

fn read_list<T: serde::de::DeserializeOwned + Default>(file: &Path) -> anyhow::Result<T> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{} is damaged", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// The name of before it was given another here or there, because somebody had it.
fn old_name(name: &str) -> &str {
    match name.rsplit_once("-restored") {
        Some((old, n)) if !old.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => old_name(old),
        _ => name,
    }
}

/// The identity that it had in the other site, unless it only came to be rehearsed.
pub(super) fn was(dir: &Path) -> Option<String> {
    came(dir).filter(|c| !c.rehearsal).map(|c| c.identity)
}

fn came(dir: &Path) -> Option<Came> {
    serde_json::from_slice(&std::fs::read(dir.join(CAME)).ok()?).ok()
}

fn identity_of(l: &Listed) -> Option<&str> {
    l.backup.meta.config["identity"].as_str()
}

/// The attempt in which this site took a machine, if it was not returned.
fn held(r: &Repo, identity: &str) -> anyhow::Result<Option<Note>> {
    let (t, back) = (r.note::<Note>(&away::taken(identity))?, r.note::<Note>(&away::returned(identity))?);
    Ok(t.filter(|t| back.is_none_or(|b| b.run != t.run)))
}

/// Of each machine, what can be started, from new to old.
fn points(all: Vec<Listed>) -> BTreeMap<String, Vec<Listed>> {
    let mut out: BTreeMap<String, Vec<Listed>> = BTreeMap::new();
    for l in all {
        // One that nobody read back may be used: each piece is checked when it is read.
        if let Some(i) = identity_of(&l).map(str::to_owned)
            && l.verified.as_ref().is_none_or(|v| v.damaged == 0)
        {
            out.entry(i).or_default().push(l);
        }
    }
    out
}

/// Of each machine whose number was given later to another, the last one that got it. Two that were
/// copied at the same time are two machines, and neither is the old one.
fn replaced(all: &BTreeMap<String, Vec<Listed>>) -> BTreeMap<&str, &str> {
    let times = |p: &[Listed]| Some((p.last()?.backup.created, p.first()?.backup.created));
    let mut by_number: BTreeMap<u64, Vec<(&str, u64, u64)>> = BTreeMap::new();
    for (i, points) in all {
        if let (Some(n), Some((first, last))) = (points.first().and_then(|p| p.backup.meta.config["id"].as_u64()), times(points)) {
            by_number.entry(n).or_default().push((i, first, last));
        }
    }
    let mut out = BTreeMap::new();
    for same in by_number.values() {
        let Some(newest) = same.iter().max_by_key(|m| m.2) else { continue };
        out.extend(same.iter().filter(|m| m.0 != newest.0 && m.2 < newest.1).map(|m| (m.0, newest.0)));
    }
    out
}

impl Manager {
    // ---- The copies of the other site ----

    fn site_key(&self, name: &str) -> PathBuf {
        self.data.join(format!("site-{name}.key"))
    }

    /// The first repository, or the one of a site that somebody opened.
    pub(super) fn vault_of(&self, site: Option<&str>) -> Result<Arc<Vault>> {
        let Some(name) = site else { return Ok(self.first.clone()) };
        let keys = self.received()?;
        let known = name.len() >= 3 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && keys.folder(name).is_dir();
        if !known {
            return Err(Error::not_found(format!("No server called {name} keeps its copies here")));
        }
        let key = self.site_key(name);
        if !key.exists() {
            return Err(Error::conflict(format!("The copies of {name} are encrypted: give their recovery key first")));
        }
        let mut open = self.sites.open.lock().unwrap();
        Ok(open.entry(name.into()).or_insert_with(|| Vault::site(&self.data, name, keys.folder(name).join("node"), key)).clone())
    }

    /// Keeps the key here, so that its machines can start in this site.
    pub async fn open_site(self: &Arc<Self>, name: String, secret: String) -> Result<()> {
        let dir = self.received()?.folder(&name).join("node");
        if !is_safe_name(&name, 63) || !dir.is_dir() {
            return Err(Error::not_found(format!("Nothing has arrived yet from a server called {name}")));
        }
        let (file, data) = (self.site_key(&name), self.data.clone());
        blocking(move || {
            let text = secret.trim().to_owned();
            let repo = vault::open_there(&data, &dir, &Secret::parse(&text)?)?;
            // From now on its server asks before it starts one of them.
            repo.put_note(READY, &Note::of("open"))?;
            write_private(&file, text.as_bytes())
        })
        .await
        .map_err(|e| Error::bad(storage::capital(&format!("{e:#}"))))?;
        self.sites.open.lock().unwrap().remove(&name);
        Ok(())
    }

    /// Their machines cannot start here any more. The copies stay, encrypted as they came.
    pub async fn close_site(self: &Arc<Self>, name: String) -> Result<()> {
        if let Some((id, _)) = self.came_from().into_iter().find(|(_, c)| c.site == name) {
            return Err(Error::conflict(format!("Machine {id} came from there: give it back first")));
        }
        let v = self.vault_of(Some(&name))?;
        blocking(move || v.get()?.drop_note(READY)).await?;
        std::fs::remove_file(self.site_key(&name))?;
        self.sites.open.lock().unwrap().remove(&name);
        Ok(())
    }

    fn came_from(&self) -> Vec<(u32, Came)> {
        self.entries().iter().map(|e| e.vm().id).filter_map(|id| Some((id, came(&self.vm_dir(id))?))).collect()
    }

    /// The one that goes on here, not one of a rehearsal.
    fn here(&self, site: &str, identity: &str) -> Option<u32> {
        self.came_from().into_iter().find(|(_, c)| !c.rehearsal && c.site == site && c.identity == identity).map(|(id, _)| id)
    }

    async fn site_points(self: &Arc<Self>, site: &str) -> Result<(BTreeMap<String, Vec<Listed>>, BTreeSet<String>)> {
        let v = self.vault_of(Some(site))?;
        Ok(blocking(move || {
            let r = v.get()?;
            Ok((points(r.list()?.0), r.notes()?))
        })
        .await?)
    }

    /// The sites, their machines and the plans.
    pub async fn sites_page(self: &Arc<Self>) -> Result<Value> {
        let mut sites = vec![];
        for k in self.received()?.list()? {
            let mut s = json!({ "name": k.bucket, "open": self.site_key(&k.bucket).exists(), "machines": [] });
            if s["open"] == true {
                match self.site_points(&k.bucket).await {
                    Err(e) => s["error"] = json!(e.message),
                    Ok((all, notes)) => {
                        let replaced = replaced(&all);
                        let (own, names) = (self.entries(), |n: &str| self.named(n));
                        s["machines"] = all.iter().map(|(identity, points)| {
                            let (last, config) = (&points[0], &points[0].backup.meta.config);
                            let cards: Vec<crate::model::Card> = serde_json::from_value(config["settings"]["networks"].clone()).unwrap_or_default();
                            json!({
                                "identity": identity, "number": config["id"], "name": last.backup.meta.label, "memory_mib": config["settings"]["memory_mib"],
                                "networks": cards.iter().filter_map(|c| network_key(&c.network)).collect::<BTreeSet<_>>(),
                                "lacks": serde_json::from_value::<Settings>(config["settings"].clone()).map_or_else(|_| Some("It is of a version of Oxhive that this node does not understand".into()), |s| self.lacking(&s)),
                                "people": self.left_from_a_copy(config, true),
                                "points": points.len(), "last": last.backup.created, "behind": now().saturating_sub(last.backup.created),
                                "taken": notes.contains(&away::taken(identity)), "here": self.here(&k.bucket, identity),
                                "replaced_by": replaced.get(identity.as_str()),
                                "old_name": old_name(&last.backup.meta.label), "old_name_of": names(old_name(&last.backup.meta.label)),
                                "number_free": config["id"].as_u64().is_some_and(|n| own.iter().all(|e| u64::from(e.vm().id) != n)),
                            })
                        }).collect();
                    }
                }
            }
            sites.push(s);
        }
        let mut runs: Vec<Run> = read_list(&self.data.join(RUNS))?;
        runs.reverse();
        let running = self.sites.now.lock().unwrap().clone();
        // It was cut, and somebody has to say what to do: some machines are off in both sites.
        let mut cut = Value::Null;
        if running.is_none()
            && let Some(r) = read_list::<Option<Run>>(&self.data.join(RUN))?
        {
            let off = self.off_in_both(&r).await.unwrap_or_else(|_| r.machines.iter().map(|t| t.name.clone()).collect());
            if !off.is_empty() {
                cut = json!({ "plan": r.plan, "site": r.site, "way": r.way, "why": r.error, "off": off });
            }
        }
        let (plans, names) = (self.plans()?, self.plan_names()?);
        let revisions: BTreeMap<_, _> = plans.iter().map(|(n, p)| (n, careful::mark(&(p, names.get(n))))).collect();
        Ok(json!({ "sites": sites, "plans": plans, "names": names, "revisions": revisions, "running": running, "cut": cut, "runs": runs }))
    }

    // ---- Plans ----

    fn plans(&self) -> anyhow::Result<BTreeMap<String, Plan>> {
        read_list(&self.data.join(PLANS))
    }

    fn plan_names(&self) -> anyhow::Result<BTreeMap<String, NamesHere>> {
        read_list(&self.data.join(NAMES))
    }

    /// The machine of this node with that name.
    fn named(&self, name: &str) -> Option<u32> {
        self.entries().iter().map(|e| e.vm()).find(|v| v.settings.name == name).map(|v| v.id)
    }

    /// The plan, and how its machines are called here. Nothing changes if any of it is wrong.
    pub fn set_plan_and_names(&self, name: &str, p: NewPlan) -> Result<()> {
        let (plan, here) = (Plan { site: p.site, steps: p.steps, networks: p.networks }, p.here);
        let of_plan: BTreeSet<&String> = plan.steps.iter().flat_map(|s| &s.machines).collect();
        for (i, h) in here.iter().flatten() {
            if !of_plan.contains(i) {
                return Err(Error::bad("There is a name for a machine that is not in the plan"));
            }
            if h.name.as_ref().is_some_and(|n| !is_safe_name(n, 63)) {
                return Err(Error::bad("Name the machines with letters, digits, dots, hyphens and underscores"));
            }
            if h.number.is_some_and(|n| !(MIN_ID..=MAX_ID).contains(&n)) {
                return Err(Error::bad(format!("The number of a machine must be between {MIN_ID} and {MAX_ID}")));
            }
        }
        let twice = |all: Vec<String>| all.iter().collect::<BTreeSet<_>>().len() != all.len();
        let chosen = || here.iter().flatten().map(|(_, h)| h);
        if twice(chosen().filter_map(|h| h.name.clone()).collect()) || twice(chosen().filter_map(|h| h.number).map(|n| n.to_string()).collect()) {
            return Err(Error::bad("Two machines of a plan cannot have the same name or number here"));
        }
        self.put_plan(name, Some(plan), here)
    }

    /// Why a machine cannot be called here as the plan says. `others`: how the rest of it is called.
    fn name_taken(&self, h: &NameHere, others: &[&str]) -> Option<String> {
        if let Some(n) = &h.name {
            if let Some(id) = self.named(n) {
                return Some(format!("the plan calls it {n} here, and machine {id} has that name"));
            }
            if others.contains(&n.as_str()) {
                return Some(format!("the plan calls it {n} here, and another machine of the plan has that name"));
            }
        }
        h.number.and_then(|n| self.pick_id(Some(n)).err()).map(|_| format!("the plan gives it the number {} here, and it is taken", h.number.unwrap_or_default()))
    }

    pub fn set_plan(&self, name: &str, plan: Option<Plan>) -> Result<()> {
        self.put_plan(name, plan, None)
    }

    /// Without `here`, its machines keep the names that they had.
    fn put_plan(&self, name: &str, plan: Option<Plan>, here: Option<NamesHere>) -> Result<()> {
        if !is_safe_name(name, 40) {
            return Err(Error::bad("Name the plan with letters, digits, dots, hyphens and underscores"));
        }
        if let Some(p) = &plan {
            self.vault_of(Some(&p.site))?;
            let all: Vec<&String> = p.steps.iter().flat_map(|s| &s.machines).collect();
            if p.steps.iter().any(|s| s.machines.is_empty()) || all.is_empty() {
                return Err(Error::bad("Each step needs a machine"));
            }
            if all.iter().collect::<BTreeSet<_>>().len() != all.len() {
                return Err(Error::bad("A machine can only be once in a plan"));
            }
            if p.steps.iter().any(|s| s.wait_seconds > 3600) {
                return Err(Error::bad("Wait an hour at most between steps"));
            }
            if all.iter().any(|i| i.len() > 80 || !i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
                return Err(Error::bad("That is not a machine of the other site"));
            }
        }
        let _one = self.sites.file.lock().unwrap();
        let (mut all, mut names) = (self.plans()?, self.plan_names()?);
        // Both are one thing for whoever writes it, so one revision is of both.
        careful::still(&all.get(name).map(|p| (p, names.get(name))))?;
        let had = names.remove(name);
        let mut mine = here.or_else(|| had.clone()).unwrap_or_default();
        match plan {
            Some(p) => {
                mine.retain(|i, h| *h != NameHere::default() && p.steps.iter().any(|s| s.machines.contains(i)));
                all.insert(name.into(), p);
            }
            None => {
                all.remove(name).ok_or_else(|| Error::not_found(format!("There is no plan called {name}")))?;
                mine.clear();
            }
        }
        write_atomic(&self.data.join(PLANS), &serde_json::to_vec_pretty(&all)?)?;
        if had.unwrap_or_default() != mine {
            if !mine.is_empty() {
                names.insert(name.into(), mine);
            }
            write_atomic(&self.data.join(NAMES), &serde_json::to_vec_pretty(&names)?)?;
        }
        Ok(())
    }

    pub fn cancel_plan(&self) -> Result<()> {
        if self.sites.now.lock().unwrap().is_none() {
            return Err(Error::conflict("No plan is running"));
        }
        self.sites.stop.store(true, Ordering::SeqCst);
        // If this server ends now, the next one does not go on with it.
        let _ = self.told(|r| r.cancelled = true);
        Ok(())
    }

    async fn one_plan(&self) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        // What is done between plans is short.
        tokio::time::timeout(Duration::from_secs(3), self.sites.turn.lock()).await.map_err(|_| Error::conflict("Another plan is running"))
    }

    fn told(&self, change: impl FnOnce(&mut Run)) -> anyhow::Result<()> {
        let mut now = self.sites.now.lock().unwrap();
        let run = now.as_mut().context("no plan is running")?;
        change(run);
        write_atomic(&self.data.join(RUN), &serde_json::to_vec(run)?)
    }

    fn told_of(&self, identity: &str, change: impl FnOnce(&mut Turn)) -> anyhow::Result<()> {
        self.told(|r| if let Some(t) = r.machines.iter_mut().find(|t| t.identity == identity) { change(t) })
    }

    fn go_on(&self) -> Result<()> {
        if self.sites.stop.load(Ordering::SeqCst) { Err(Error::conflict("Cancelled")) } else { Ok(()) }
    }

    pub async fn run_plan(self: &Arc<Self>, name: String, how: PlanRun) -> Result<()> {
        self.run_again(name, how, 0).await
    }

    /// What this node would need to start a machine. Said before the other site lets it go.
    fn lacking(&self, s: &Settings) -> Option<String> {
        let uefi = if s.firmware == Firmware::Uefi { self.firmware(s).map(|_| ()) } else { Ok(()) };
        self.check_security(s).and(uefi).err().map(|e| e.message)
    }

    async fn run_again(self: &Arc<Self>, name: String, how: PlanRun, again: u32) -> Result<()> {
        let _turn = self.one_plan().await?;
        let plan = self.plans()?.remove(&name).ok_or_else(|| Error::not_found(format!("There is no plan called {name}")))?;
        let names = self.plan_names()?.remove(&name).unwrap_or_default();
        let (mut all, notes) = self.site_points(&plan.site).await?;
        let started = now();
        let order: Vec<String> = plan.steps.iter().flat_map(|s| s.machines.clone()).collect();
        let labels: BTreeMap<String, String> = order.iter().filter_map(|i| Some((i.clone(), all.get(i)?.first()?.backup.meta.label.clone()))).collect();
        let mut machines = vec![];
        for i in &order {
            let last = all.get_mut(i).map(|p| p.remove(0));
            // Before anything is touched.
            let Some(last) = last else { return Err(Error::conflict("A machine of the plan has no copy here that can be used: change the plan")) };
            let vm = self.machine_in(&last.backup, false)?;
            if let Some(why) = self.lacking(&vm.settings) {
                return Err(Error::conflict(format!("{}: {why}", last.backup.meta.label)));
            }
            if how.way != Way::Rehearse {
                translate(vm.settings.networks, &plan.networks).map_err(|e| Error { message: format!("{}: {}", last.backup.meta.label, e.message), ..e })?;
            }
            // One that is off in both sites starts, even if it has to be called something else.
            if how.way != Way::Take && again == 0 && self.here(&plan.site, i).is_none() && !notes.contains(&away::taken(i))
                && let Some(h) = names.get(i)
            {
                let others: Vec<&str> = order.iter().filter(|o| *o != i && names.get(*o).is_none_or(|h| h.name.is_none())).filter_map(|o| labels.get(o)).map(String::as_str).collect();
                if let Some(why) = self.name_taken(h, &others) {
                    return Err(Error::conflict(format!("{}: {why}. Nothing was touched: change the plan", last.backup.meta.label)));
                }
            }
            let at = last.backup.created;
            machines.push(Turn { identity: i.clone(), name: last.backup.meta.label, state: "waiting".into(), asked: None, point: Some(at), behind: Some(started.saturating_sub(at)), vm: None, running: None, ready: None, guest: None, why: None, note: None });
        }
        self.sites.stop.store(false, Ordering::SeqCst);
        let clock = Instant::now();
        let run = Run { id: crate::auth::random_hex(8)?, plan: name, site: plan.site.clone(), way: how.way, started, ended: None, ok: false, seconds: 0, machines, error: None, other_is_off: how.other_is_off, cancelled: false, again };
        *self.sites.now.lock().unwrap() = Some(run.clone());
        self.told(|_| ())?;
        let mut done = self.carry_out(&plan, &names, &run, &order, how.other_is_off, clock).await;
        // What it took is what it took to start, not to clean up.
        let seconds = clock.elapsed().as_secs();
        if how.way == Way::Rehearse
            && let Err(e) = self.clear_rehearsals().await
        {
            done = Err(match done {
                Ok(()) => Error::conflict(format!("It ended well, but a machine of the rehearsal could not be deleted: {}", e.message)),
                Err(before) => before,
            });
        }
        let ended = { self.sites.now.lock().unwrap().take() }.context("no plan is running")?;
        let failed: Vec<&str> = ended.machines.iter().filter(|t| t.state == "failed").map(|t| t.name.as_str()).collect();
        if done.is_ok() && !failed.is_empty() {
            done = Err(Error::conflict(format!("These did not start: {}", failed.join(", "))));
        }
        self.write_end(Run { seconds, ok: done.is_ok(), error: done.as_ref().err().map(|e| e.message.clone()), ..ended })?;
        done
    }

    fn write_end(&self, run: Run) -> anyhow::Result<()> {
        let mut runs: Vec<Run> = read_list(&self.data.join(RUNS))?;
        runs.push(Run { ended: Some(now()), ..run });
        let extra = runs.len().saturating_sub(KEPT_RUNS);
        runs.drain(..extra);
        write_atomic(&self.data.join(RUNS), &serde_json::to_vec(&runs)?)?;
        let _ = std::fs::remove_file(self.data.join(RUN));
        Ok(())
    }

    async fn carry_out(self: &Arc<Self>, plan: &Plan, names: &NamesHere, run: &Run, order: &[String], other_is_off: bool, clock: Instant) -> Result<()> {
        // The ones that are here already are of an attempt before this one.
        let missing: Vec<String> = order.iter().filter(|i| self.here(&plan.site, i).is_none()).cloned().collect();
        let mut origins = BTreeMap::new();
        match run.way {
            Way::Rehearse => {}
            Way::Move => {
                let steps: Vec<Vec<String>> = plan.steps.iter().map(|s| s.machines.iter().filter(|i| missing.contains(i)).cloned().collect()).collect();
                origins = self.ask_for(&plan.site, &run.id, &steps).await?;
            }
            Way::Take => self.take(&plan.site, &run.id, &missing, other_is_off).await?,
        }
        for step in &plan.steps {
            for i in &step.machines {
                self.go_on()?;
                self.told_of(i, |t| t.state = "starting".into())?;
                // In a disaster the others are needed too.
                match self.start_here(plan, names, run, i, origins.get(i)).await {
                    Ok(id) => self.told_of(i, |t| (t.vm, t.running) = (Some(id), Some(clock.elapsed().as_secs())))?,
                    Err(e) => self.told_of(i, |t| (t.state, t.why) = ("failed".into(), Some(e.message)))?,
                }
            }
            let until = Instant::now() + Duration::from_secs(step.wait_seconds.into());
            let up: Vec<(String, u32)> = self.sites.now.lock().unwrap().iter().flat_map(|r| &r.machines).filter(|t| step.machines.contains(&t.identity) && t.state == "starting").filter_map(|t| Some((t.identity.clone(), t.vm?))).collect();
            for (i, id) in up {
                let answers = if step.wait_guest { Some(self.guest_answers(id).await?) } else { None };
                self.told_of(&i, |t| {
                    (t.state, t.guest, t.ready) = ("ready".into(), answers, Some(clock.elapsed().as_secs()));
                    if answers == Some(false) {
                        (t.state, t.why) = ("failed".into(), Some(format!("Its guest did not answer in {} minutes", GUEST.as_secs() / 60)));
                    }
                })?;
            }
            while Instant::now() < until {
                self.go_on()?;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        Ok(())
    }

    async fn guest_answers(&self, id: u32) -> Result<bool> {
        let (e, until) = (self.entry(id)?, Instant::now() + GUEST);
        while Instant::now() < until {
            self.go_on()?;
            if e.runtime().is_none() {
                return Ok(false);
            }
            if e.guest_speaks(&self.vm_dir(id)).await {
                return Ok(true);
            }
            tokio::time::sleep(LOOK).await;
        }
        Ok(false)
    }

    async fn start_here(self: &Arc<Self>, plan: &Plan, names: &NamesHere, run: &Run, identity: &str, origin: Option<&String>) -> Result<u32> {
        let rehearsal = run.way == Way::Rehearse;
        if !rehearsal && let Some(id) = self.here(&plan.site, identity) {
            let e = self.entry(id)?;
            if e.runtime().is_none()
                && let Err(err) = self.start_unseen(id).await
                // Somebody else was starting it.
                && e.runtime().is_none()
            {
                return Err(err);
            }
            return Ok(id);
        }
        let mut mine = self.site_points(&plan.site).await?.0.remove(identity).unwrap_or_default();
        if let Some(o) = origin {
            // The last one, with everything. Any other would lose something.
            mine.retain(|l| l.origin == *o);
        }
        let point = mine.into_iter().next().ok_or_else(|| Error::conflict("Its last copy is not here"))?;
        let (created, backup) = (point.backup.created, point.backup.id.clone());
        self.told_of(identity, |t| t.point = Some(created))?;
        let note = Came { site: plan.site.clone(), identity: identity.into(), run: run.id.clone(), rehearsal };
        let want = names.get(identity).cloned().unwrap_or_default();
        let free = |n: u32| self.pick_id(Some(n)).is_ok();
        // The numbers that the plan gives to others are theirs, although they come later.
        let kept: Vec<u32> = names.iter().filter(|(i, _)| *i != identity).filter_map(|(_, h)| h.number).collect();
        let number = want.number.filter(|n| free(*n)).or_else(|| {
            let own = point.backup.meta.config["id"].as_u64().and_then(|n| u32::try_from(n).ok());
            let open = |n: &u32| !kept.contains(n) && free(*n);
            if kept.is_empty() { None } else { own.filter(open).or_else(|| (MIN_ID..=MAX_ID).find(open)) }
        });
        let id = self.arrive_from(Some(&plan.site), backup, number, false, vec![], |vm, dir| {
            if let Some(n) = &want.name {
                vm.settings.name.clone_from(n);
            }
            if rehearsal {
                Self::isolate(vm);
            } else {
                vm.settings.networks = translate(std::mem::take(&mut vm.settings.networks), &plan.networks)?;
            }
            // They are of the other node, and nobody may be there to say that it starts without them.
            vm.settings.folders = None;
            // Before the machine exists: it is never here without saying where it came from.
            Ok(write_atomic(&dir.join(CAME), &serde_json::to_vec(&note)?)?)
        }).await?;
        let name = self.entry(id)?.vm().settings.name.clone();
        // It stays written, so without their names. A rehearsal is of nobody.
        let people = if rehearsal { None } else { self.left_from_a_copy(&point.backup.meta.config, false) };
        let other = [want.name.filter(|n| *n != name).map(|n| format!("the name {n} was taken here, so it is called {name}")), want.number.filter(|n| *n != id).map(|n| format!("the number {n} was taken here, so it has {id}"))];
        let other = other.into_iter().flatten().collect::<Vec<_>>().join(", and ");
        let other = [other, people.unwrap_or_default()].into_iter().filter(|t| !t.is_empty()).map(|t| storage::capital(&t)).collect::<Vec<_>>().join(". ");
        self.told_of(identity, |t| (t.vm, t.note) = (Some(id), (!other.is_empty()).then_some(other)))?;
        self.start_unseen(id).await?;
        Ok(id)
    }

    // ---- What is agreed with the other site ----

    async fn notes_for<T: Send + 'static>(self: &Arc<Self>, site: &str, f: impl FnOnce(&Repo) -> anyhow::Result<T> + Send + 'static) -> Result<T> {
        let v = self.vault_of(Some(site))?;
        Ok(blocking(move || f(&*v.get()?)).await?)
    }

    /// What was asked for or taken in this attempt is of the other site again. False if it could not
    /// be told.
    async fn undo(self: &Arc<Self>, site: &str, run: &str, which: Vec<String>) -> bool {
        let run = run.to_owned();
        let done = self.notes_for(site, move |r| {
            for i in &which {
                // It was of this site before this attempt, and it still is.
                if held(r, i)?.is_some_and(|t| t.run != run) {
                    r.drop_note(&away::wanted(i))?;
                    continue;
                }
                // In this order: a mark that is seen again was already returned.
                r.put_note(&away::returned(i), &Note::of(&run))?;
                r.drop_note(&away::taken(i))?;
                r.drop_note(&away::wanted(i))?;
            }
            Ok(())
        });
        done.await.inspect_err(|e| eprintln!("The machines that were asked of the other site could not be given back: {}", e.message)).is_ok()
    }

    async fn undone(self: &Arc<Self>, site: &str, run: &str, which: &[String], e: Error) -> Error {
        if self.undo(site, run, which.to_vec()).await { e } else { Error { message: format!("{}. {NOT_BACK}", e.message), ..e } }
    }

    /// The last step first. Those of a step shut down at the same time, so that a slow one holds only
    /// the steps after it.
    async fn ask_for(self: &Arc<Self>, site: &str, run: &str, steps: &[Vec<String>]) -> Result<BTreeMap<String, String>> {
        let (mut origins, mut asked) = (BTreeMap::new(), vec![]);
        for step in steps.iter().rev() {
            if let Err((one, e)) = self.ask_step(site, run, step, &mut asked, &mut origins).await {
                let told = self.undo(site, run, asked.clone()).await;
                let mut who = String::new();
                for i in &asked {
                    let _ = self.told_of(i, |t| {
                        if one.as_ref() == Some(i) {
                            (t.state, t.why) = ("failed".into(), Some(e.message.clone()));
                            who = format!("{}: ", t.name);
                        } else if told {
                            t.state = "returned".into();
                        }
                    });
                }
                return Err(Error { message: format!("{who}{}. {}", e.message, if told { "The machines that this plan had asked for go on in the other site" } else { NOT_BACK }), ..e });
            }
        }
        // From here on they are of this site.
        let (all, r) = (steps.concat(), run.to_owned());
        let marked = self.notes_for(site, move |repo| {
            for i in &all {
                if held(repo, i)?.is_none() {
                    repo.put_note(&away::taken(i), &Note::of(&r))?;
                }
                repo.drop_note(&away::wanted(i))?;
            }
            Ok(())
        });
        if let Err(e) = marked.await {
            return Err(self.undone(site, run, &steps.concat(), e).await);
        }
        Ok(origins)
    }

    /// The error says which one it is of, if it is of one. `asked` has all that may have to be undone.
    async fn ask_step(self: &Arc<Self>, site: &str, run: &str, step: &[String], asked: &mut Vec<String>, origins: &mut BTreeMap<String, String>) -> std::result::Result<(), (Option<String>, Error)> {
        let mut left = vec![];
        for i in step {
            self.go_on().map_err(|e| (None, e))?;
            asked.push(i.clone());
            match self.ask_for_one(site, run, i).await.map_err(|e| (Some(i.clone()), e))? {
                Some(o) => _ = origins.insert(i.clone(), o),
                None => left.push(i.clone()),
            }
        }
        let until = Instant::now() + HAND_OVER;
        while !left.is_empty() {
            self.go_on().map_err(|e| (None, e))?;
            for i in std::mem::take(&mut left) {
                match self.heard_from(site, run, &i).await.map_err(|e| (Some(i.clone()), e))? {
                    Some(o) => _ = origins.insert(i, o),
                    None if Instant::now() > until => return Err((Some(i), Error::conflict("The other site does not answer. If it is gone, take the machines over instead"))),
                    None => left.push(i),
                }
            }
            if !left.is_empty() {
                tokio::time::sleep(LOOK).await;
            }
        }
        Ok(())
    }

    /// Its last point, if it was of this site already.
    async fn ask_for_one(self: &Arc<Self>, site: &str, run: &str, identity: &str) -> Result<Option<String>> {
        // An earlier attempt was cut when it was of this site already.
        let i = identity.to_owned();
        let before = self.notes_for(site, move |r| Ok(match held(r, &i)? {
            Some(t) => Some(r.note::<Note>(&away::handed(&i))?.filter(|h| h.run == t.run).and_then(|h| h.origin)),
            None => None,
        }));
        match before.await? {
            Some(Some(o)) => {
                self.told_of(identity, |t| (t.state, t.behind) = ("handed".into(), Some(0)))?;
                return Ok(Some(o));
            }
            Some(None) => return Err(Error::conflict("This site already took it, without its last changes. Give it back first, or take it again")),
            None => {}
        }
        let (name, n) = (away::wanted(identity), Note::of(run));
        self.notes_for(site, move |r| r.put_note(&name, &n)).await?;
        self.told_of(identity, |t| (t.state, t.asked) = ("asked".into(), Some(now())))?;
        Ok(None)
    }

    /// Its last point, once it is handed over.
    async fn heard_from(self: &Arc<Self>, site: &str, run: &str, identity: &str) -> Result<Option<String>> {
        let i = identity.to_owned();
        let (h, x) = self.notes_for(site, move |r| Ok((r.note::<Note>(&away::handed(&i))?, r.note::<Note>(&away::refused(&i))?))).await?;
        if let Some(o) = h.filter(|n| n.run == run).and_then(|n| n.origin) {
            let there = o.clone();
            if !self.notes_for(site, move |r| r.has_origin(&there)).await? {
                return Err(Error::conflict("Its last copy did not arrive"));
            }
            self.told_of(identity, |t| (t.state, t.behind) = ("handed".into(), Some(0)))?;
            return Ok(Some(o));
        }
        match x.filter(|n| n.run == run) {
            Some(n) => Err(Error::conflict(format!("The other site did not hand it over: {}", n.why.unwrap_or_default()))),
            None => Ok(None),
        }
    }

    /// Without asking. The other site confirms that they are off its network, or somebody has said
    /// that it is off.
    async fn take(self: &Arc<Self>, site: &str, run: &str, which: &[String], other_is_off: bool) -> Result<()> {
        let (all, r) = (which.to_vec(), run.to_owned());
        let marked = self.notes_for(site, move |repo| all.iter().try_for_each(|i| repo.put_note(&away::taken(i), &Note::of(&r))));
        if let Err(e) = marked.await {
            return Err(self.undone(site, run, which, e).await);
        }
        if other_is_off {
            return Ok(());
        }
        let until = Instant::now() + CONFIRM;
        let confirmed = loop {
            let (all, r) = (which.to_vec(), run.to_owned());
            let left = self.notes_for(site, move |repo| {
                let mut left = 0;
                for i in &all {
                    left += usize::from(repo.note::<Note>(&away::yielded(i))?.is_none_or(|n| n.run != r));
                }
                Ok(left)
            });
            match left.await {
                Ok(0) => break Ok(()),
                Err(e) => break Err(e),
                Ok(n) if Instant::now() > until => break Err(Error::conflict(format!("The other site has not confirmed that it let {n} of the machines go. If you know that its server is off, say so and take them again"))),
                Ok(_) => {}
            }
            if let Err(e) = self.go_on() {
                break Err(e);
            }
            tokio::time::sleep(LOOK).await;
        };
        match confirmed {
            Err(e) => Err(self.undone(site, run, which, e).await),
            done => done,
        }
    }

    /// The other site can have the machine again. Whatever it did here must be gone by then, or
    /// there would be two.
    pub async fn give_back(self: &Arc<Self>, site: String, identity: String) -> Result<()> {
        let _turn = self.one_plan().await?;
        if let Some(id) = self.here(&site, &identity) {
            return Err(Error::conflict(format!("It is machine {id} here. To go back with its changes, copy it to the other site and move it there. To go back without them, delete it here first")));
        }
        let i = identity.clone();
        let Some(t) = self.notes_for(&site, move |r| r.note::<Note>(&away::taken(&i))).await? else {
            return Err(Error::conflict("This site does not have that machine"));
        };
        self.notes_for(&site, move |r| {
            r.put_note(&away::returned(&identity), &Note::of(&t.run))?;
            r.drop_note(&away::taken(&identity))?;
            r.drop_note(&away::wanted(&identity))
        })
        .await
    }

    /// Also those of a server that ended in the middle.
    async fn clear_rehearsals(self: &Arc<Self>) -> Result<()> {
        let mut failed = None;
        for (id, _) in self.came_from().into_iter().filter(|(_, c)| c.rehearsal) {
            let e = self.entry(id)?;
            let done = async {
                if e.runtime().is_some() {
                    self.stop(id).await?;
                }
                self.delete(id).await
            };
            if let Err(e) = done.await {
                failed = Some(e);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// Goes on with what this server left halfway when it ended, and from then on gives back what a
    /// plan could not.
    pub async fn follow_plans(self: Arc<Self>, tasks: Arc<Tasks>) {
        if let Some((cut, how)) = self.after_a_cut().await {
            let this = self.clone();
            let task = tasks.spawn("go on with a plan that was cut", None, "oxhive", async move { this.go_on_after(cut, how).await });
            tasks.finished(task).await;
        }
        loop {
            self.tidy_sites().await;
            tokio::time::sleep(TIDY).await;
        }
    }

    /// The plan that has to go on by itself. A rehearsal does not: its machines are deleted.
    async fn after_a_cut(self: &Arc<Self>) -> Option<(Run, PlanRun)> {
        let _turn = self.sites.turn.lock().await;
        if let Err(e) = self.clear_rehearsals().await {
            eprintln!("A machine of a rehearsal could not be deleted: {}", e.message);
        }
        let file = self.data.join(RUN);
        let r = read_list::<Option<Run>>(&file).unwrap_or_else(|e| { eprintln!("{e:#}"); None })?;
        // A clock that jumped to either side is not recent.
        let recent = file.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_else(|e| e.duration()) < RECENT);
        let why = if let Some(why) = &r.error {
            // Another server before this one decided it already.
            why.clone()
        } else if r.way == Way::Rehearse {
            "This server stopped in the middle".into()
        } else if r.cancelled {
            "Somebody cancelled it, and this server stopped before it ended".into()
        } else if r.again >= TIMES {
            format!("This server stopped {} times while it was carried out", r.again + 1)
        } else if !recent {
            "This server was stopped for more than an hour".into()
        } else {
            // That the other server is off was true then. For those that were not taken yet it is
            // not taken for true now: they could have started there meanwhile.
            let other_is_off = r.other_is_off && self.not_taken(&r).await.is_ok_and(|n| n == 0);
            let how = PlanRun { way: r.way, other_is_off };
            return Some((r, how));
        };
        self.leave_cut(r, why).await;
        None
    }

    async fn go_on_after(self: &Arc<Self>, cut: Run, how: PlanRun) -> Result<()> {
        let done = self.run_again(cut.plan.clone(), how, cut.again + 1).await;
        if let Err(e) = &done
            && let Ok(Some(r)) = read_list::<Option<Run>>(&self.data.join(RUN))
            && r.id == cut.id
        {
            // It did not even begin.
            self.leave_cut(r, e.message.clone()).await;
        }
        done
    }

    /// Nobody goes on with it. It waits for somebody only if it left machines off in both sites.
    async fn leave_cut(self: &Arc<Self>, r: Run, why: String) {
        let r = Run { error: Some(why), ..r };
        let off = self.off_in_both(&r).await;
        let done = match off {
            Ok(off) if off.is_empty() || r.way == Way::Rehearse => self.write_end(r),
            _ => serde_json::to_vec(&r).map_err(Into::into).and_then(|b| write_atomic(&self.data.join(RUN), &b)),
        };
        if let Err(e) = done {
            eprintln!("What happened to a plan that was cut could not be written: {e:#}");
        }
    }

    /// Names of the machines that are of this site and do not run in it.
    async fn off_in_both(self: &Arc<Self>, r: &Run) -> Result<Vec<String>> {
        let all: Vec<(String, String)> = r.machines.iter()
            .filter(|t| self.here(&r.site, &t.identity).and_then(|id| self.entry(id).ok()).is_none_or(|e| e.runtime().is_none()))
            .map(|t| (t.identity.clone(), t.name.clone())).collect();
        self.notes_for(&r.site, move |repo| {
            let mut off = vec![];
            for (i, name) in all {
                if held(repo, &i)?.is_some() {
                    off.push(name);
                }
            }
            Ok(off)
        })
        .await
    }

    async fn not_taken(self: &Arc<Self>, r: &Run) -> Result<usize> {
        let all: Vec<String> = r.machines.iter().map(|t| t.identity.clone()).collect();
        self.notes_for(&r.site, move |repo| all.iter().try_fold(0, |n, i| Ok(n + usize::from(held(repo, i)?.is_none())))).await
    }

    /// Between plans nothing is asked for: what is still asked for is of one that ended and could not
    /// say so, or that nobody goes on with. The other site can have it again.
    async fn tidy_sites(self: &Arc<Self>) {
        let Ok(_turn) = self.sites.turn.try_lock() else { return };
        let Ok(keys) = self.received().and_then(|r| r.list()) else { return };
        for site in keys.into_iter().map(|k| k.bucket).filter(|s| self.site_key(s).exists()) {
            // What fails was already said by whoever could not do it, and the page says it too.
            let _ = self.notes_for(&site, |r| {
                for name in r.notes()? {
                    let Some(i) = name.strip_prefix(&away::wanted("")) else { continue };
                    let Some(w) = r.note::<Note>(&name)? else { continue };
                    if held(r, i)?.is_none() {
                        // An old mark first, or it would count again when the next line replaces what
                        // says that it was returned.
                        r.drop_note(&away::taken(i))?;
                        r.put_note(&away::returned(i), &Note::of(&w.run))?;
                    }
                    r.drop_note(&name)?;
                }
                Ok(())
            }).await;
        }
    }

    pub(super) fn is_rehearsal(&self, id: u32) -> bool {
        came(&self.vm_dir(id)).is_some_and(|c| c.rehearsal)
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::super::replicas::tests::newest;
    use super::*;
    use crate::model::Card;
    use oxhive_far::{Far, Keys, May, tls};
    use tokio::task::JoinHandle;

    /// A system that waits for the power button and switches itself off.
    const GUEST_CODE: [u8; 28] = [
        0xfa, 0xba, 0x02, 0x06, 0xb8, 0x00, 0x01, 0xef, // hears the button
        0xba, 0x00, 0x06, 0xed, 0xf6, 0xc4, 0x01, 0x74, 0xf7, // was it pressed?
        0xba, 0x04, 0x06, 0xb8, 0x00, 0x20, 0xef, // off
        0xf4, 0xeb, 0xfd, 0x90,
    ];

    /// The machine 100 of `a` is copied to `b`, which has none of its own.
    struct Two {
        a: Lab,
        b: Lab,
        port: u16,
        /// Apart, so that its connections end with it.
        server: Option<tokio::runtime::Runtime>,
        /// Where the server of `b` carries out its plans, to end with all its threads.
        life: Option<tokio::runtime::Runtime>,
        follower: Option<JoinHandle<()>>,
        plans: Option<JoinHandle<()>>,
        twice: Arc<AtomicBool>,
        /// The servers that the watcher looks at, which change when one dies.
        seen: Arc<Mutex<(Arc<Manager>, Arc<Manager>)>>,
        watcher: JoinHandle<()>,
    }

    impl Two {
        async fn new() -> Self {
            Self::of(Lab::new().await, Lab::new().await).await
        }

        async fn of(a: Lab, b: Lab) -> Self {
            // It is what reads the copies when a machine arrives. The first test that needs it builds it, and that takes longer than any of the waits.
            tokio::task::spawn_blocking(|| files::own_program().map(drop)).await.unwrap().unwrap();
            b.0.delete(100).await.unwrap();
            let keys = Keys::open(&b.1.join("received")).unwrap();
            let k = keys.add("office", May::Add, None).unwrap();
            let (server, port) = Self::serve(keys, 0).await;
            let place = json!({ "url": format!("http://127.0.0.1:{port}"), "bucket": "office", "folder": "node", "key": k.key, "secret": k.secret });
            a.0.set_destination(serde_json::from_value(place).unwrap()).await.unwrap();
            let key = a.0.offer_key(Place::Copy, "me".into(), false).await.unwrap();
            a.0.create_repository(Place::Copy, "me".into(), key.clone(), false).await.unwrap();
            a.0.set_replica(100, Some(serde_json::from_value(json!({ "max_lag_minutes": 10, "hands_over": true })).unwrap())).await.unwrap();

            a.0.start(100).await.unwrap();
            a.runs(&GUEST_CODE).await;
            a.fill_from(1, 3, 8).await;
            a.0.replicate(100).await.unwrap();
            assert!(b.0.open_site("office".into(), "not the key".into()).await.is_err());
            b.0.open_site("office".into(), key).await.unwrap();
            let twice = Arc::new(AtomicBool::new(false));
            let seen = Arc::new(Mutex::new((a.0.clone(), b.0.clone())));
            let (both, t) = (seen.clone(), twice.clone());
            // Both on a network at the same time: never, at any moment.
            let watcher = tokio::spawn(async move {
                loop {
                    let (x, y) = both.lock().unwrap().clone();
                    let there = x.entry(100).is_ok_and(|e| e.runtime().is_some()) && !x.is_away(100);
                    let here = y.entries().iter().any(|e| { let v = e.vm(); e.runtime().is_some() && v.isolated.is_none() });
                    if here && there {
                        t.store(true, Ordering::SeqCst);
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
            Self { a, b, port, server: Some(server), life: Some(Self::life()), follower: None, plans: None, twice, seen, watcher }
        }

        fn life() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
        }

        fn follow(&mut self, on: bool) {
            if let Some(f) = self.follower.take() {
                f.abort();
            }
            self.follower = on.then(|| tokio::spawn(self.a.0.clone().follow_site()));
        }

        /// Whoever waits for its QEMU to end keeps the old server in memory. A process that ends takes
        /// its connections with it, and QEMU attends nobody else while one is open.
        async fn hang_up(m: &Manager) {
            for e in m.entries() {
                e.qmp.lock().await.close();
            }
        }

        /// The server of this site ends as it is, and another begins with its folder.
        async fn a_dies(&mut self) {
            self.follow(false);
            Self::hang_up(&self.a.0).await;
            self.a.0 = Lab::open(&self.a.1);
            self.seen.lock().unwrap().0 = self.a.0.clone();
            self.follow(true);
        }

        async fn b_dies(&mut self, plan: JoinHandle<Result<()>>) {
            plan.abort();
            let _ = plan.await;
            if let Some(f) = self.plans.take() {
                f.abort();
            }
            // What it was writing ends with it. A thread that went on would write over what the next
            // one says to the other site, and no process does that once it has ended.
            let (life, begun) = (self.life.replace(Self::life()).unwrap(), Instant::now());
            tokio::task::spawn_blocking(move || life.shutdown_timeout(Duration::from_secs(60))).await.unwrap();
            assert!(begun.elapsed() < Duration::from_secs(60), "something of the server that died goes on: {}", self.state().await);
            Self::hang_up(&self.b.0).await;
            self.b.0 = Lab::open(&self.b.1);
            self.seen.lock().unwrap().1 = self.b.0.clone();
        }

        /// What a server does by itself when it begins.
        fn b_begins(&mut self) {
            let tasks = Arc::new(Tasks::load(self.b.1.join("tasks.jsonl")));
            self.plans = Some(self.life.as_ref().unwrap().spawn(self.b.0.clone().follow_plans(tasks)));
        }

        async fn ended(&self, what: &str) -> Value {
            let begun = Instant::now();
            self.until(what, async || !self.b.1.join(RUN).exists() && !self.last_run().await.is_null()).await;
            println!("{what}: it ended {:.1} s after the server began", begun.elapsed().as_secs_f32());
            self.last_run().await
        }

        async fn goes_on_where_it_was(&self) {
            self.until("it goes on in its site", async || !self.a.0.is_away(100) && self.a.0.entry(100).unwrap().runtime().is_some()).await;
        }

        async fn until(&self, what: &str, f: impl AsyncFnMut() -> bool) {
            if !in_time(f).await {
                panic!("it did not happen: {what}. {}", self.state().await);
            }
        }

        /// Where the machine is for each site, and what the plan waits for.
        async fn state(&self) -> String {
            let read = |f: PathBuf| std::fs::read_to_string(f).unwrap_or_else(|e| e.to_string());
            let on = |m: &Manager| m.entries().iter().map(|e| format!("{} {}", e.vm().id, if e.runtime().is_some() { "runs" } else { "is off" })).collect::<Vec<_>>();
            let cut: Option<Run> = read_list(&self.b.1.join(RUN)).unwrap_or_default();
            let now = self.b.0.sites.now.lock().unwrap().clone();
            let mut out = format!(
                "The plan is {}. Its file: {}. The ones that ended: {}. Machines there: {:?}, here: {:?}. What the other site knows: {}",
                now.as_ref().map_or("not being carried out".into(), |r| format!("attempt {}", r.id)), read(self.b.1.join(RUN)), read(self.b.1.join(RUNS)), on(&self.a.0), on(&self.b.0), read(self.a.1.join("away.json")),
            );
            for t in now.or(cut).into_iter().flat_map(|r| r.machines) {
                let i = t.identity;
                let notes = self.b.0.notes_for("office", move |r| {
                    [away::wanted, away::taken, away::returned, away::handed, away::refused, away::yielded].iter().map(|name| Ok((name(&i), r.note::<Note>(&name(&i))?))).collect::<anyhow::Result<Vec<_>>>()
                });
                let waits = match (t.state.as_str(), t.vm) {
                    ("asked", _) => "the other site to say that this attempt has it",
                    ("handed", _) => "its mark that it is of this site",
                    ("starting", None) => "a machine made of its last copy",
                    ("starting", _) => "its QEMU",
                    _ => "nothing of it",
                };
                // What is stuck may hold this too.
                let notes = match tokio::time::timeout(Duration::from_secs(10), notes).await {
                    Ok(Ok(all)) => all.into_iter().filter_map(|(name, n)| Some(format!("{name} {:?}", n?))).collect::<Vec<_>>().join(", "),
                    Ok(Err(e)) => e.message,
                    Err(_) => "they do not answer".into(),
                };
                out += &format!(". {} is {}, waiting for {waits}. The notes: {notes}", t.name, t.state);
            }
            for e in self.b.0.entries() {
                out += &format!(". {}", Self::start_of(&self.b.0, &e));
            }
            out
        }

        /// How far the start of a machine went: what it wrote and how long ago, its programs, and what the threads of this one wait for.
        fn start_of(m: &Manager, e: &Entry) -> String {
            let read = |f: String| std::fs::read_to_string(f).unwrap_or_default().replace('\0', " ").trim().to_string();
            let (dir, begun) = (m.vm_dir(e.vm().id), !e.start.call_off());
            let mut files: Vec<_> = std::fs::read_dir(&dir).into_iter().flatten().flatten()
                .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?.elapsed().unwrap_or_default().as_secs(), f.file_name()))).collect();
            files.sort();
            let numbers = |at: &str| std::fs::read_dir(at).into_iter().flatten().flatten().filter_map(|f| f.file_name().to_str()?.parse::<u32>().ok()).collect::<Vec<_>>();
            let at = dir.to_string_lossy();
            let programs: Vec<_> = numbers("/proc").into_iter().map(|p| (p, read(format!("/proc/{p}/cmdline")), read(format!("/proc/{p}/wchan"))))
                .filter(|(_, said, _)| said.contains(&*at)).map(|(p, said, waits)| format!("{p} in {waits}: {}", said.chars().take(200).collect::<String>())).collect();
            let mut threads = BTreeMap::<String, usize>::new();
            for t in numbers("/proc/self/task") {
                *threads.entry(format!("{} in {}", read(format!("/proc/self/task/{t}/comm")), read(format!("/proc/self/task/{t}/wchan")))).or_default() += 1;
            }
            format!("Its start: {}, its turn: {}, arriving: {}, files and their age: {files:?}, qemu.log: {}, programs: {programs:?}, threads: {threads:?}",
                if begun { "none" } else { "under way" }, if e.op.try_lock().is_ok() { "free" } else { "taken" }, e.arriving().is_some(), read(format!("{at}/qemu.log")))
        }

        async fn at_step(&self, step: &str) {
            let begun = Instant::now();
            // The next steps may be too short to be seen.
            let seen = |s: &str| s == step || step == "handed" && s == "starting";
            while self.b.0.sites.now.lock().unwrap().as_ref().is_none_or(|r| !seen(&r.machines[0].state)) {
                if begun.elapsed() >= Duration::from_secs(120) {
                    panic!("never {step}. {}", self.state().await);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }

        fn begin(&self, way: Way) -> JoinHandle<Result<()>> {
            self.begin_if(way, false)
        }

        fn begin_if(&self, way: Way, other_is_off: bool) -> JoinHandle<Result<()>> {
            let b = self.b.0.clone();
            self.life.as_ref().unwrap().spawn(async move { b.run_plan("all".into(), PlanRun { way, other_is_off }).await })
        }

        /// Only in one site, and whole.
        async fn is_there(&self, what: &str) {
            assert_eq!(self.b.0.entries().len(), 1, "{what}");
            // A server that has just begun may take a moment to see that the QEMU which it found has ended. That both were never on is of the watcher.
            self.until(what, async || self.b.0.entries()[0].runtime().is_some() && self.a.0.entry(100).unwrap().runtime().is_none()).await;
            let there = newest(self.b.0.vault_of(Some("office")).unwrap()).await;
            self.a.0.backup(100, false).await.unwrap();
            assert_eq!(there, newest(self.a.0.first.clone()).await, "{what}");
            assert!(self.a.0.start(100).await.is_err(), "{what}");
            self.end();
        }

        async fn serve(keys: Keys, port: u16) -> (tokio::runtime::Runtime, u16) {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let (tx, rx) = tokio::sync::oneshot::channel();
            rt.spawn(async move {
                let l = loop {
                    // The one before may take an instant to go.
                    match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                        Ok(l) => break l,
                        Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                    }
                };
                tx.send(l.local_addr().unwrap().port()).unwrap();
                tls::serve(l, Far::new(keys), None).await.unwrap();
            });
            (rt, rx.await.unwrap())
        }

        async fn network(&mut self, on: bool) {
            if let Some(s) = self.server.take() {
                s.shutdown_background();
            }
            if on {
                let keys = Keys::open(&self.b.1.join("received")).unwrap();
                self.server = Some(Self::serve(keys, self.port).await.0);
            }
        }

        async fn plan(&self) {
            let machines = self.b.0.sites_page().await.unwrap()["sites"][0]["machines"].clone();
            assert_eq!((machines.as_array().unwrap().len(), &machines[0]["name"]), (1, &json!("lab")), "{machines}");
            let plan = json!({ "site": "office", "steps": [{ "machines": [machines[0]["identity"]], "wait_seconds": 1 }] });
            self.b.0.set_plan("all", Some(serde_json::from_value(plan).unwrap())).unwrap();
        }

        async fn run(&self, way: Way, other_is_off: bool) -> Result<()> {
            self.b.0.run_plan("all".into(), PlanRun { way, other_is_off }).await
        }

        async fn last_run(&self) -> Value {
            self.b.0.sites_page().await.unwrap()["runs"][0].clone()
        }

        fn end(&self) {
            assert!(!self.twice.load(Ordering::SeqCst), "both were running");
        }
    }

    impl Drop for Two {
        fn drop(&mut self) {
            for s in [self.server.take(), self.life.take()].into_iter().flatten() {
                s.shutdown_background();
            }
            self.watcher.abort();
            self.follow(false);
            if let Some(f) = self.plans.take() {
                f.abort();
            }
        }
    }

    impl Lab {
        /// It starts again with this system.
        async fn runs(&self, code: &[u8]) {
            let mut sector = code.to_vec();
            sector.resize(510, 0);
            sector.extend([0x55, 0xaa]);
            // Where a confined QEMU can read it.
            let file = reach::aside(&self.0.vm_dir(100)).join("sector");
            std::fs::write(&file, sector).unwrap();
            self.guest(0, &format!("write -s {} 0 512", file.to_string_lossy())).await;
            std::fs::remove_file(file).unwrap();
            // Not a reset: in the first instants of the firmware it can leave it stuck for ever.
            self.0.stop(100).await.unwrap();
            self.0.start(100).await.unwrap();
        }

        /// As `fill`, but not where the system is.
        async fn fill_from(&self, disk: usize, value: u8, mib: usize) {
            for at in 1..=mib {
                self.guest(disk, &format!("write -P {value} {at}M 1M")).await;
            }
        }
    }

    async fn in_time(mut f: impl AsyncFnMut() -> bool) -> bool {
        let begun = Instant::now();
        while !f().await {
            if begun.elapsed() >= Duration::from_secs(90) {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        true
    }

    async fn until(what: &str, f: impl AsyncFnMut() -> bool) {
        assert!(in_time(f).await, "it did not happen: {what}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_moves_without_losing_anything_and_comes_back() {
        let mut two = Two::new().await;
        two.plan().await;
        // The rehearsal leaves nothing, and the real one does not notice.
        two.run(Way::Rehearse, false).await.unwrap();
        let r = two.last_run().await;
        assert!(r["ok"] == true && r["machines"][0]["state"] == "ready", "{r}");
        assert!(two.b.0.entries().is_empty() && two.a.0.entry(100).unwrap().runtime().is_some());

        two.follow(true);
        two.a.guest(1, "write -P 42 200M 1M").await;
        two.run(Way::Move, false).await.unwrap();
        let r = two.last_run().await;
        assert!(r["ok"] == true && r["machines"][0]["behind"] == 0, "{r}");
        assert!(two.a.0.entry(100).unwrap().runtime().is_none());
        assert!(two.b.0.entries()[0].runtime().is_some());
        assert!(two.a.0.site_objection(100).unwrap().contains("has this machine"));
        // Nobody copies it from here now, and that is not being late.
        let file = two.a.1.join("replicas.json");
        let mut all: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        all.as_object_mut().unwrap().values_mut().for_each(|r| r["last"]["instant"] = json!(1));
        std::fs::write(&file, all.to_string()).unwrap();
        let v = two.a.0.replicas_view().await.unwrap()["100"].clone();
        assert!(v["there"] == true && v["late"] == false && v["lag"].is_null(), "{v}");
        // Read whole from the disks that it left, against what the other site started from.
        let there = newest(two.b.0.vault_of(Some("office")).unwrap()).await;
        two.a.0.backup(100, false).await.unwrap();
        assert_eq!(there, newest(two.a.0.first.clone()).await);

        // It does not start here, whoever asks, also with the network cut and another server.
        assert!(two.a.0.start(100).await.unwrap_err().message.contains("handed over"));
        two.network(false).await;
        assert!(two.a.0.start(100).await.is_err());
        let again = Lab::open(&two.a.1);
        assert!(again.start(100).await.unwrap_err().message.contains("handed over"));
        two.network(true).await;

        // A second time it goes on, and does not make another.
        two.run(Way::Move, false).await.unwrap();
        assert_eq!(two.b.0.entries().len(), 1);
        let identity = two.b.0.plans().unwrap()["all"].steps[0].machines[0].clone();
        let back = || two.b.0.give_back("office".into(), identity.clone());
        assert!(back().await.unwrap_err().message.contains("delete it here first"));
        let id = two.b.0.entries()[0].vm().id;
        two.b.0.stop(id).await.unwrap();
        two.b.0.delete(id).await.unwrap();
        back().await.unwrap();
        until("it starts in its site again", async || two.a.0.entry(100).unwrap().runtime().is_some()).await;
        assert!(!two.a.0.is_away(100));
        two.end();
    }

    /// It is shut down before its last changes are sent, so they come to an end, and nothing that it wrote until then is missing.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_writes_without_rest_moves_with_all_that_it_wrote() {
        let mut two = Two::new().await;
        two.plan().await;
        two.follow(true);
        let writes = tokio::spawn({
            let e = two.a.0.entry(100).unwrap();
            async move {
                let mut n = 0u32;
                // Until it is off.
                while e.runtime().is_some() {
                    let line = format!("qemu-io disk1 \"write -q -P {} {}M 1M\"", n % 251 + 1, n % 400);
                    if e.qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.is_err() {
                        break;
                    }
                    n += 1;
                }
                n
            }
        });
        two.run(Way::Move, false).await.unwrap();
        let r = two.last_run().await;
        let n = writes.await.unwrap();
        println!("It wrote {n} times. {r}");
        assert!(n > 20 && r["ok"] == true && r["machines"][0]["behind"] == 0, "{n} {r}");
        two.is_there("moved").await;
    }

    /// Both sites have a location with the same name, which keeps the disks in several nodes. There they
    /// cannot arrive while the machine runs, and a disaster is no moment to say no.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn one_with_replicated_disks_goes_on_in_the_other_site() {
        use super::super::storage::replicated::tests::served::{Site, safe};
        let (mut here, mut there) = (Site::new(3).await, Site::new(1).await);
        for i in 0..2 {
            here.d.lab.0.move_disk(100, i, safe("")).await.unwrap();
        }
        let a = std::mem::replace(&mut here.d.lab, Lab::new().await);
        let b = std::mem::replace(&mut there.d.lab, Lab::new().await);
        let mut two = Two::of(a, b).await;
        two.plan().await;
        two.run(Way::Rehearse, false).await.unwrap();
        assert!(two.b.0.entries().is_empty() && two.a.0.entry(100).unwrap().runtime().is_some());
        two.follow(true);
        two.a.guest(1, "write -P 42 200M 1M").await;
        two.run(Way::Move, false).await.unwrap();
        let r = two.last_run().await;
        assert!(r["ok"] == true && r["machines"][0]["behind"] == 0, "{r}");
        two.is_there("moved").await;
        let e = two.b.0.entries()[0].clone();
        assert!(e.vm().disks.iter().all(|d| d.place.is_none()), "{:?}", e.vm().disks);
        // Once it has everything, to where they were, without stopping.
        let id = e.vm().id;
        let arrivals = tokio::spawn(two.b.0.clone().follow_arrivals());
        until("its disks arrive", async || e.arriving().is_none()).await;
        arrivals.abort();
        two.b.0.move_disk(id, 1, safe("")).await.unwrap();
        assert!(e.runtime().is_some() && e.vm().disks[1].place.as_ref().is_some_and(|p| p.location == "safe"));
        two.b.0.stop(id).await.unwrap();
        two.end();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cut_where_it_goes_at_any_step_it_goes_on_by_itself() {
        for step in ["asked", "handed", "starting"] {
            let mut two = Two::new().await;
            two.plan().await;
            two.follow(true);
            two.a.guest(1, "write -P 42 200M 1M").await;
            let plan = two.begin(Way::Move);
            two.at_step(step).await;
            two.b_dies(plan).await;
            two.b_begins();
            let r = two.ended(step).await;
            assert!(r["ok"] == true && r["again"] == 1, "{step}: {r}");
            two.is_there(step).await;
        }
    }

    /// What somebody decided long ago, or did not want any more, is not done without them.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_old_or_cancelled_plan_does_not_go_on_by_itself() {
        for (step, cancelled) in [("asked", false), ("asked", true), ("starting", false)] {
            let mut two = Two::new().await;
            two.plan().await;
            two.follow(true);
            let plan = two.begin(Way::Move);
            two.at_step(step).await;
            two.b_dies(plan).await;
            let file = two.b.1.join(RUN);
            let mut r: Run = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            r.cancelled = cancelled;
            std::fs::write(&file, serde_json::to_vec(&r).unwrap()).unwrap();
            let hours = Duration::from_secs(if cancelled { 0 } else { 7200 });
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::SystemTime::now() - hours).unwrap();
            two.b_begins();
            let why = if cancelled { "cancelled" } else { "more than an hour" };
            if step == "asked" {
                // Nothing was taken: it is of the other site, and nobody has to do anything.
                let r = two.ended(step).await;
                assert!(r["ok"] == false && r["error"].as_str().unwrap().contains(why), "{r}");
                two.goes_on_where_it_was().await;
                assert!(two.b.0.entries().is_empty() && two.b.0.sites_page().await.unwrap()["cut"].is_null());
                two.end();
                continue;
            }
            // It is of this site and off in both, and that is said until somebody decides.
            let cut = async |two: &Two| two.b.0.sites_page().await.unwrap()["cut"].clone();
            until("it says why", async || cut(&two).await["why"].as_str().is_some_and(|w| w.contains(why))).await;
            assert_eq!(cut(&two).await["off"], json!(["lab"]));
            // Another server does not decide otherwise because the file is new.
            two.b_dies(tokio::spawn(async { Ok(()) })).await;
            two.b_begins();
            tokio::time::sleep(Duration::from_secs(4)).await;
            assert!(cut(&two).await["off"] == json!(["lab"]) && two.b.0.entries().iter().all(|e| e.runtime().is_none()));
            two.run(Way::Move, false).await.unwrap();
            assert!(cut(&two).await.is_null());
            two.is_there(step).await;
        }
    }

    /// The other site had shut it down, and this one cannot write that it is of the other again.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_could_not_be_given_back_is_given_back_later() {
        let mut two = Two::new().await;
        two.plan().await;
        two.follow(true);
        two.b_begins();
        let identity = two.a.0.entry(100).unwrap().vm().identity.unwrap();
        let plan = two.begin(Way::Move);
        let begun = Instant::now();
        while !std::fs::read_to_string(two.a.1.join("away.json")).is_ok_and(|t| t.contains("\"handed\"")) {
            assert!(begun.elapsed() < Duration::from_secs(120), "never handed");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // A folder where the note goes: it can be neither read nor written.
        let there = two.b.1.join("received/office/node/site").join(away::returned(&identity));
        std::fs::create_dir(&there).unwrap();
        two.b.0.cancel_plan().unwrap();
        let e = plan.await.unwrap().unwrap_err().message;
        assert!(e.contains("Cancelled") && e.contains("could not be given back yet"), "{e}");
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert!(two.a.0.is_away(100) && two.a.0.entry(100).unwrap().runtime().is_none(), "it cannot know");
        assert!(two.b.0.entries().is_empty());
        std::fs::remove_dir(&there).unwrap();
        two.goes_on_where_it_was().await;
        // And it can be moved as if nothing had happened.
        two.run(Way::Move, false).await.unwrap();
        two.is_there("after it was given back").await;
    }

    /// Its guest does not hear the button. Nobody waits for it once the plan is cancelled.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_nobody_asks_for_any_more_is_not_waited_for() {
        let mut two = Two::new().await;
        two.plan().await;
        two.a.runs(&[0xfa, 0xf4, 0xeb, 0xfd]).await;
        two.follow(true);
        let identity = two.a.0.entry(100).unwrap().vm().identity.unwrap();
        let plan = two.begin(Way::Move);
        until("leaving", async || std::fs::read_to_string(two.a.1.join("away.json")).is_ok_and(|t| t.contains("\"leaving\""))).await;
        two.b.0.cancel_plan().unwrap();
        assert!(plan.await.unwrap().unwrap_err().message.contains("Cancelled"));
        let i = identity.clone();
        let why = async || two.b.0.notes_for("office", { let i = i.clone(); move |r| r.note::<Note>(&away::refused(&i)) }).await.unwrap().and_then(|n| n.why);
        // Far less than what a guest has to shut down.
        until("it stops waiting", async || why().await.is_some_and(|w| w.contains("any more"))).await;
        assert!(two.a.0.entry(100).unwrap().runtime().is_some() && two.b.0.entries().is_empty());
        // It may still hear the button, so there it is not over. Whoever asks again does not wait for that.
        let run = || {
            let all: Value = serde_json::from_slice(&std::fs::read(two.a.1.join("away.json")).ok()?).ok()?;
            all[&identity]["run"].as_str().filter(|_| all[&identity]["state"] == "leaving").map(String::from)
        };
        let before = run().expect("it is still leaving");
        let plan = two.begin(Way::Move);
        until("the new attempt has it", async || run().is_some_and(|r| r != before)).await;
        two.b.0.cancel_plan().unwrap();
        assert!(plan.await.unwrap().unwrap_err().message.contains("Cancelled"));
        assert!(two.a.0.entry(100).unwrap().runtime().is_some() && two.b.0.entries().is_empty());
        two.end();
    }

    /// Three of a step, and one of them does not hear the button.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_guest_does_not_hold_the_others_of_its_step() {
        let mut two = Two::new().await;
        let a = two.a.0.clone();
        // The first of the step is the deaf one.
        a.stop(100).await.unwrap();
        for name in ["one", "two"] {
            let id = a.clone_vm(100, serde_json::from_value(json!({ "name": name })).unwrap()).await.unwrap();
            a.set_replica(id, Some(serde_json::from_value(json!({ "max_lag_minutes": 10, "hands_over": true })).unwrap())).await.unwrap();
            a.start(id).await.unwrap();
            a.replicate(id).await.unwrap();
        }
        a.start(100).await.unwrap();
        two.a.runs(&[0xfa, 0xf4, 0xeb, 0xfd]).await;
        let ids: Vec<u32> = a.entries().iter().map(|e| e.vm().id).collect();
        assert_eq!(ids.len(), 3);
        let all: Vec<String> = ids.iter().map(|i| a.entry(*i).unwrap().vm().identity.unwrap()).collect();
        let deaf = a.entry(100).unwrap().vm().identity.unwrap();
        let mut order = vec![deaf.clone()];
        order.extend(all.iter().filter(|i| **i != deaf).cloned());
        let plan = json!({ "site": "office", "steps": [{ "machines": order, "wait_seconds": 1 }] });
        let set = async |revision: &str| careful::with(revision, async { two.b.0.set_plan("all", Some(serde_json::from_value(plan.clone()).unwrap())) }).await;
        assert_eq!(set("other").await.unwrap_err().message, careful::SOMEBODY);
        set(&careful::mark(&())).await.unwrap();
        assert!(set(&careful::mark(&())).await.is_err(), "there is one with that name by now");
        let shown = || careful::mark(&(&two.b.0.plans().unwrap()["all"], two.b.0.plan_names().unwrap().get("all")));
        let before = shown();
        set(&before).await.unwrap();
        // Only how one of them is called here is a change too.
        let mut named = plan.clone();
        named["here"] = json!({ (deaf.clone()): { "name": "ledger" } });
        two.b.0.set_plan_and_names("all", serde_json::from_value(named).unwrap()).unwrap();
        assert_ne!(shown(), before);
        assert_eq!(set(&before).await.unwrap_err().message, careful::SOMEBODY);
        two.b.0.set_plan_and_names("all", serde_json::from_value({ let mut p = plan.clone(); p["here"] = json!({}); p }).unwrap()).unwrap();
        assert_eq!(shown(), before);
        two.follow(true);
        let plan = two.begin(Way::Move);
        let states = || two.b.0.sites.now.lock().unwrap().as_ref().map(|r| r.machines.iter().map(|t| t.state.clone()).collect::<Vec<_>>()).unwrap_or_default();
        // Long before the deaf one runs out of time.
        until("the others are handed over", async || states() == ["asked", "handed", "handed"]).await;
        let page = two.b.0.sites_page().await.unwrap();
        assert!(page["running"]["machines"][0]["asked"].as_u64().is_some_and(|t| now() - t < 90), "{page}");
        assert!(a.entry(100).unwrap().runtime().is_some() && two.b.0.entries().is_empty());
        two.b.0.cancel_plan().unwrap();
        assert!(plan.await.unwrap().unwrap_err().message.contains("go on in the other site"));
        let r = two.last_run().await;
        assert!(r["machines"].as_array().unwrap().iter().all(|t| t["state"] == "returned"), "{r}");
        until("they go on there", async || ids.iter().filter(|i| **i != 100).all(|i| !a.is_away(*i) && a.entry(*i).unwrap().runtime().is_some())).await;
        assert!(a.entry(100).unwrap().runtime().is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cut_where_it_was_at_any_step_it_ends_in_one_site() {
        for step in ["leaving", "handed"] {
            let mut two = Two::new().await;
            two.plan().await;
            two.follow(true);
            two.a.guest(1, "write -P 42 200M 1M").await;
            let plan = two.begin(Way::Move);
            let begun = Instant::now();
            while !std::fs::read_to_string(two.a.1.join("away.json")).is_ok_and(|t| t.contains(&format!("\"{step}\""))) {
                assert!(begun.elapsed() < Duration::from_secs(120), "never {step}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            two.a_dies().await;
            // Also from the beginning, if nothing had been given yet: the plan still waits for it.
            plan.await.unwrap().unwrap_or_else(|e| panic!("{step}: {}", e.message));
            two.is_there(step).await;
        }
    }

    /// The server that takes them over ends at each step, with the other site there and gone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_takeover_that_is_cut_goes_on_and_is_never_two() {
        for (gone, step) in [(false, "marked"), (false, "starting"), (true, "starting")] {
            let what = format!("{step}, the other site is {}", if gone { "gone" } else { "there" });
            let mut two = Two::new().await;
            two.plan().await;
            if gone {
                two.a.0.stop(100).await.unwrap();
            }
            let plan = two.begin_if(Way::Take, gone);
            if step == "marked" {
                // It is written that it is of this site, and the other has not said that it lets go.
                let i = two.a.0.entry(100).unwrap().vm().identity.unwrap();
                let there = two.b.1.join("received/office/node/site").join(away::taken(&i));
                until("it is written", async || there.exists()).await;
            } else {
                two.follow(!gone);
                two.at_step(step).await;
            }
            two.b_dies(plan).await;
            two.follow(!gone);
            two.b_begins();
            let r = two.ended(&what).await;
            assert!(r["ok"] == true && r["again"] == 1, "{what}: {r}");
            assert!(two.b.0.entries().len() == 1 && two.b.0.entries()[0].runtime().is_some(), "{what}");
            // It comes back, and does not start it.
            two.follow(true);
            until("it knows", async || two.a.0.is_away(100)).await;
            assert!(two.a.0.start(100).await.is_err(), "{what}");
            // Nothing was written after the last point.
            let there = newest(two.b.0.vault_of(Some("office")).unwrap()).await;
            if two.a.0.entry(100).unwrap().runtime().is_some() {
                two.a.0.stop(100).await.unwrap();
            }
            two.a.0.backup(100, false).await.unwrap();
            assert_eq!(there, newest(two.a.0.first.clone()).await, "{what}");
            two.end();
        }
    }

    /// A rehearsal does not go on by itself, and nothing of it stays.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rehearsal_that_is_cut_leaves_nothing() {
        for step in ["starting", "ready"] {
            let mut two = Two::new().await;
            two.plan().await;
            two.follow(true);
            let plan = two.begin(Way::Rehearse);
            two.at_step(step).await;
            if step == "starting" {
                until("it is there", async || !two.b.0.entries().is_empty()).await;
            }
            two.b_dies(plan).await;
            two.b_begins();
            let r = two.ended(step).await;
            assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("stopped in the middle"), "{r}");
            assert!(two.b.0.entries().is_empty() && std::fs::read_dir(two.b.1.join("vms")).unwrap().next().is_none(), "{step}");
            assert!(!two.a.0.is_away(100) && two.a.0.entry(100).unwrap().runtime().is_some(), "{step}");
            two.run(Way::Rehearse, false).await.unwrap();
            two.end();
        }
    }

    /// The network goes away in the middle and comes back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_without_network_for_a_while_ends_in_one_site() {
        for step in ["leaving", "handed"] {
            let mut two = Two::new().await;
            two.plan().await;
            two.follow(true);
            two.a.guest(1, "write -P 42 200M 1M").await;
            let plan = two.begin(Way::Move);
            let begun = Instant::now();
            while !std::fs::read_to_string(two.a.1.join("away.json")).is_ok_and(|t| t.contains(&format!("\"{step}\""))) {
                assert!(begun.elapsed() < Duration::from_secs(120), "never {step}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            two.network(false).await;
            tokio::time::sleep(Duration::from_secs(20)).await;
            two.network(true).await;
            match plan.await.unwrap() {
                Ok(()) => two.is_there(step).await,
                // It was not possible, so it goes on where it was.
                Err(e) => {
                    println!("{step}: {}", e.message);
                    two.goes_on_where_it_was().await;
                    assert!(two.b.0.entries().is_empty(), "{step}");
                    two.end();
                }
            }
        }
    }

    /// Coming back with what was done in the second site: the same way in the other direction.
    #[tokio::test(flavor = "multi_thread")]
    async fn it_comes_back_with_its_changes() {
        let mut two = Two::new().await;
        two.plan().await;
        let first = two.a.0.entry(100).unwrap().vm().identity;
        assert!(first.is_some());
        two.follow(true);
        two.run(Way::Move, false).await.unwrap();
        let id = two.b.0.entries()[0].vm().id;
        let arrivals = tokio::spawn(two.b.0.clone().follow_arrivals());
        until("its disks arrived", async || two.b.0.entry(id).unwrap().require_arrived().is_ok()).await;
        // Its work of these days.
        two.b.0.entry(id).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk1 \"write -P 77 201M 1M\"" }))).await.unwrap();

        let keys = Keys::open(&two.a.1.join("received")).unwrap();
        let k = keys.add("second", May::Add, None).unwrap();
        let (server, port) = Two::serve(keys, 0).await;
        let place = json!({ "url": format!("http://127.0.0.1:{port}"), "bucket": "second", "folder": "node", "key": k.key, "secret": k.secret });
        two.b.0.set_destination(serde_json::from_value(place).unwrap()).await.unwrap();
        let key = two.b.0.offer_key(Place::Copy, "me".into(), false).await.unwrap();
        two.b.0.create_repository(Place::Copy, "me".into(), key.clone(), false).await.unwrap();
        two.b.0.set_replica(id, Some(serde_json::from_value(json!({ "max_lag_minutes": 10, "hands_over": true })).unwrap())).await.unwrap();
        two.b.0.replicate(id).await.unwrap();
        two.a.0.open_site("second".into(), key).await.unwrap();
        let machines = two.a.0.sites_page().await.unwrap()["sites"][0]["machines"].clone();
        let plan = json!({ "site": "second", "steps": [{ "machines": [machines[0]["identity"]], "wait_seconds": 1 }] });
        two.a.0.set_plan("back", Some(serde_json::from_value(plan).unwrap())).unwrap();
        let follower = tokio::spawn(two.b.0.clone().follow_site());
        two.a.0.run_plan("back".into(), PlanRun { way: Way::Move, other_is_off: false }).await.unwrap();

        assert!(two.b.0.entry(id).unwrap().runtime().is_none() && two.b.0.start(id).await.is_err());
        let new = two.a.0.entries().iter().map(|e| e.vm().id).find(|i| *i != 100).unwrap();
        assert!(two.a.0.entry(new).unwrap().runtime().is_some() && two.a.0.entry(100).unwrap().runtime().is_none(), "beside the old one, which stays off");
        let named = |m: &Arc<Manager>, id: u32| m.entry(id).unwrap().vm().identity;
        assert_eq!(named(&two.a.0, 100), first, "the old one keeps its own");
        assert!(named(&two.a.0, new).is_none_or(|i| Some(&i) != first.as_ref() && Some(i) != named(&two.b.0, id)), "and the one that came is another");
        assert!(two.a.0.start(100).await.is_err());
        let there = newest(two.a.0.vault_of(Some("second")).unwrap()).await;
        two.b.0.backup(id, false).await.unwrap();
        assert_eq!(there, newest(two.b.0.first.clone()).await);
        assert_ne!(there, newest(two.b.0.vault_of(Some("office")).unwrap()).await, "with its changes");
        arrivals.abort();
        follower.abort();
        server.shutdown_background();
        two.end();
    }

    /// It had written that it lets the machine go, and ended before it said so.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_was_let_go_is_confirmed_by_the_next_server() {
        let mut two = Two::new().await;
        two.plan().await;
        let plan = two.begin(Way::Take);
        until("the plan begins", async || two.b.0.sites.now.lock().unwrap().is_some()).await;
        let run = two.b.0.sites.now.lock().unwrap().as_ref().unwrap().id.clone();
        let identity = two.a.0.entry(100).unwrap().vm().identity.unwrap();
        std::fs::write(two.a.1.join("away.json"), json!({ identity: { "state": "taken", "run": run, "since": 1, "ran": true } }).to_string()).unwrap();
        two.a_dies().await;
        plan.await.unwrap().unwrap();
        assert!(two.b.0.entries()[0].runtime().is_some());
        two.end();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_not_taken_without_its_site_letting_it_go() {
        let mut two = Two::new().await;
        two.plan().await;
        // Nobody confirms, so nothing starts, and nothing is left written.
        let e = two.run(Way::Take, false).await.unwrap_err().message;
        assert!(e.contains("has not confirmed"), "{e}");
        assert!(two.b.0.entries().is_empty());
        two.follow(true);
        until("it knows that it can be taken", async || two.a.0.can_be_taken(100)).await;
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert!(!two.a.0.is_away(100) && two.a.0.entry(100).unwrap().runtime().is_some());

        // It confirms once it is off the network.
        two.run(Way::Take, false).await.unwrap();
        assert!(two.a.0.is_away(100) && two.b.0.entries()[0].runtime().is_some());
        two.a.0.stop(100).await.unwrap();
        assert!(two.a.0.start(100).await.unwrap_err().message.contains("took this machine over"));
        two.end();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_was_off_asks_before_it_starts() {
        let mut two = Two::new().await;
        two.plan().await;
        two.follow(true);
        until("it knows that it can be taken", async || two.a.0.can_be_taken(100)).await;
        two.follow(false);
        // The site is lost. Somebody says so, and its machine goes on in the other.
        two.a.0.stop(100).await.unwrap();
        two.run(Way::Take, true).await.unwrap();
        // It comes back, first without network and then with it.
        two.network(false).await;
        let e = two.a.0.start(100).await.unwrap_err().message;
        assert!(e.contains("cannot be asked"), "{e}");
        two.network(true).await;
        let e = two.a.0.start(100).await.unwrap_err().message;
        assert!(e.contains("took this machine over"), "{e}");
        assert!(two.a.0.is_away(100), "and it remembers");
        two.end();
    }

    /// This site has no QEMU for ARM: that is known before the machine is asked for.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_could_not_start_here_is_not_asked_for() {
        let mut two = Two::new().await;
        let e = two.a.0.entry(100).unwrap();
        two.a.0.stop(100).await.unwrap();
        let mut vm = e.vm();
        (vm.settings.arch, vm.settings.firmware) = (Some(Arch::Aarch64), Firmware::Uefi);
        two.a.0.save(&e, vm).unwrap();
        two.a.0.replicate(100).await.unwrap();
        two.b.0 = Lab::open_with(&two.b.1, |t| t.arm = Default::default());
        two.plan().await;
        two.follow(true);
        let page = two.b.0.sites_page().await.unwrap();
        assert!(page["sites"][0]["machines"][0]["lacks"].as_str().unwrap().contains("qemu-system-arm"), "{page}");
        for way in [Way::Rehearse, Way::Move, Way::Take] {
            let e = two.run(way, way == Way::Take).await.unwrap_err().message;
            assert!(e.contains("lab: This node cannot run machines for ARM"), "{e}");
        }
        let notes = two.b.0.notes_for("office", |r| r.notes()).await.unwrap();
        assert!(!notes.iter().any(|n| n.starts_with("ours-") && n != READY), "{notes:?}");
        assert!(!two.a.0.is_away(100) && two.b.0.entries().is_empty());
    }

    /// A number that had three machines: only the last one is of now.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_is_told_from_those_that_had_its_number_before() {
        let two = Two::new().await;
        let old = two.a.0.entry(100).unwrap().vm().identity.unwrap();
        two.a.0.stop(100).await.unwrap();
        two.a.0.delete(100).await.unwrap();
        // Copies are told apart by their second.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let make = async |id: u32, name: &str| {
            let settings = serde_json::from_value(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
            two.a.0.create(Some(id), settings, vec![NewDisk { size_gib: 1, ..Default::default() }]).await.unwrap();
            two.a.0.set_replica(id, Some(serde_json::from_value(json!({ "max_lag_minutes": 10 })).unwrap())).await.unwrap();
            two.a.0.replicate(id).await.unwrap();
            two.a.0.entry(id).unwrap().vm().identity.unwrap()
        };
        let (new, other) = (make(100, "lab").await, make(101, "other").await);
        let page = two.b.0.sites_page().await.unwrap();
        let of = |i: &str| page["sites"][0]["machines"].as_array().unwrap().iter().find(|m| m["identity"] == i).unwrap()["replaced_by"].clone();
        assert_eq!((of(&old), of(&new), of(&other)), (json!(new), Value::Null, Value::Null), "{page}");
        // Of the same number and at the same time, as in two servers that share the place: both.
        let all = two.b.0.site_points("office").await.unwrap().0;
        let mut both: BTreeMap<String, Vec<Listed>> = all.into_iter().filter(|(i, _)| *i == old || *i == new).collect();
        assert_eq!(replaced(&both).len(), 1);
        let last = both[&new][0].backup.created;
        both.get_mut(&old).unwrap()[0].backup.created = last;
        assert!(replaced(&both).is_empty());
        two.end();
    }

    /// Deleted there, not copied any more, or of a server that begins again: it is said at once, and
    /// which one, instead of after what a guest may take to shut down.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_the_other_site_does_not_have_is_said_at_once() {
        for (what, says) in [("not copied", "not copied from there"), ("deleted", "It was deleted there"), ("unknown", "does not have it")] {
            let mut two = Two::new().await;
            two.plan().await;
            if what == "not copied" {
                two.a.0.set_replica(100, None).await.unwrap();
            } else {
                two.a.0.stop(100).await.unwrap();
                two.a.0.delete(100).await.unwrap();
            }
            if what == "unknown" {
                std::fs::remove_file(two.a.1.join("identities.json")).unwrap();
            }
            two.follow(true);
            let begun = Instant::now();
            let e = two.run(Way::Move, false).await.unwrap_err().message;
            assert!(e.starts_with("lab: The other site did not hand it over") && e.contains(says), "{what}: {e}");
            assert!(begun.elapsed() < Duration::from_secs(60), "{what}: {:?}", begun.elapsed());
            assert!(two.b.0.entries().is_empty() && two.last_run().await["machines"][0]["state"] == "failed", "{what}");
            if what == "not copied" {
                assert!(two.a.0.entry(100).unwrap().runtime().is_some() && !two.a.0.is_away(100));
            } else {
                // What nobody has there can go on here.
                two.run(Way::Take, true).await.unwrap();
                assert!(two.b.0.entries()[0].runtime().is_some(), "{what}");
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_nobody_lets_go_stays() {
        let mut two = Two::new().await;
        two.plan().await;
        two.a.0.set_replica(100, Some(serde_json::from_value(json!({ "max_lag_minutes": 10 })).unwrap())).await.unwrap();
        two.follow(true);
        let e = two.run(Way::Move, false).await.unwrap_err().message;
        assert!(e.starts_with("lab: ") && e.contains("nobody allowed") && e.contains("go on in the other site"), "{e}");
        assert!(two.b.0.entries().is_empty() && two.a.0.entry(100).unwrap().runtime().is_some() && !two.a.0.is_away(100));
        two.end();
    }

    #[test]
    fn the_old_name_is_the_one_of_before_it_was_taken() {
        for (name, old) in [("web", "web"), ("web-restored101", "web"), ("web-restored101-restored7", "web"), ("web-restored", "web-restored"), ("-restored3", "-restored3"), ("web-restored1a", "web-restored1a")] {
            assert_eq!(old_name(name), old);
        }
    }

    /// The person chooses how it is called here. If somebody has that name, a move and a rehearsal do not
    /// begin, and a takeover goes on with another one and says so.
    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_called_here_as_the_plan_says() {
        let two = Two::new().await;
        let (a, b) = (&two.a.0, &two.b.0);
        let of_b = async |name: &str| b.create(None, serde_json::from_value(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] })).unwrap(), vec![]).await.unwrap();
        let m = b.sites_page().await.unwrap()["sites"][0]["machines"][0].clone();
        let i = m["identity"].as_str().unwrap().to_owned();
        assert_eq!((&m["old_name"], &m["old_name_of"], &m["number_free"]), (&json!("lab"), &Value::Null, &json!(true)));
        let plan = |here: Value| serde_json::from_value::<NewPlan>(json!({ "site": "office", "steps": [{ "machines": [i] }], "here": here })).unwrap();
        let called = |name: &str, number: u32| json!({ (i.clone()): { "name": name, "number": number } });
        for bad in [called("no spaces", 500), called("web", 1), json!({ "somebody": { "name": "web" } })] {
            assert!(b.set_plan_and_names("all", plan(bad)).is_err());
        }
        assert!(b.plans().unwrap().is_empty(), "nothing was saved");
        b.set_plan_and_names("all", plan(called("web", 500))).unwrap();
        // What an earlier version reads has nothing new, and whoever does not say the names keeps them.
        assert!(!std::fs::read_to_string(two.b.1.join(PLANS)).unwrap().contains("web"));
        b.set_plan_and_names("all", plan(Value::Null)).unwrap();
        assert_eq!(b.sites_page().await.unwrap()["names"]["all"], called("web", 500));

        let web = of_b("web").await;
        for way in [Way::Rehearse, Way::Move] {
            let why = two.run(way, false).await.unwrap_err().message;
            assert!(why.contains(&format!("machine {web} has that name")) && why.contains("Nothing was touched"), "{why}");
        }
        assert!(!a.is_away(100) && a.entry(100).unwrap().runtime().is_some() && b.entries().len() == 1);
        b.delete(web).await.unwrap();
        two.run(Way::Rehearse, false).await.unwrap();
        let r = two.last_run().await;
        assert_eq!((&r["machines"][0]["vm"], &r["machines"][0]["note"]), (&json!(500), &Value::Null));

        // The other site is gone, and there is no time to change a plan.
        of_b("web").await;
        two.run(Way::Take, true).await.unwrap();
        let r = two.last_run().await;
        assert_eq!(r["machines"][0]["vm"], 500);
        assert_eq!(b.entry(500).unwrap().vm().settings.name, "web-restored500");
        assert_eq!(r["machines"][0]["note"], "The name web was taken here, so it is called web-restored500");
        b.set_plan("all", None).unwrap();
        assert!(b.plan_names().unwrap().is_empty());
    }

    /// Before it is asked for, and once it is here: whoever had it there does not have it because of that.
    #[tokio::test(flavor = "multi_thread")]
    async fn whoever_brings_it_from_another_site_knows_who_would_not_have_it() {
        use super::super::tags::lab::{follow, people};
        let mut two = Two::new().await;
        let root = ("root", None, "administrator", None);
        let said = async |two: &Two| two.b.0.sites_page().await.unwrap()["sites"][0]["machines"][0]["people"].clone();
        people(&two.b.0, &[root, ("eva.b", Some("e1"), "viewer", None), ("ana", None, "administrator", None), ("l", Some("l1"), "operator", None)]);
        let b = follow(&two.b.0, None);
        assert!(said(&two).await.as_str().unwrap().contains("does not say who has it there"), "a copy of before is not one that nobody has");
        people(&two.a.0, &[root, ("ana", None, "operator", Some(100)), ("eva", Some("e1"), "operator", Some(100)), ("leo", Some("l1"), "operator", Some(100)), ("all", None, "operator", None)]);
        follow(&two.a.0, None);
        // The newest one is told by the second in which it was made.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        two.a.0.replicate(100).await.unwrap();
        // The other ana is not that one, and leo has all of them here.
        let text = said(&two).await;
        assert_eq!(text, "in the other site it is of eva.b and 1 person or token whose name is not known here, who would not have it here, or not all of what they may do with it");
        two.plan().await;
        two.run(Way::Rehearse, false).await.unwrap();
        assert!(two.last_run().await["machines"][0]["note"].is_null());
        two.follow(true);
        two.run(Way::Move, false).await.unwrap();
        let r = two.last_run().await;
        let note = r["machines"][0]["note"].as_str().unwrap();
        assert!(r["ok"] == true && note.starts_with("In the other site it is of 1 person and 1 person or token") && !note.contains("eva"), "{r}");
        assert!(b.holders(two.b.0.entries()[0].vm().id).is_empty(), "what was said is what happened");
        two.end();
    }

    #[test]
    fn a_network_that_the_plan_does_not_name_stops_it() {
        let card = |network| Card { slot: Some(0), mac: None, hardware_address: None, seat: None, model: None, network };
        let cards = vec![card(Network::Bridge { bridge: "br0".into(), tap: None }), card(Network::User { forwards: vec![] })];
        assert!(translate(cards.clone(), &BTreeMap::new()).unwrap_err().message.contains("bridge:br0"));
        let to = |s: &str| BTreeMap::from([("bridge:br0".to_string(), s.to_string())]);
        assert_eq!(translate(cards.clone(), &to("")).unwrap().len(), 1, "without network, if somebody wants it so");
        assert_eq!(translate(cards.clone(), &to("bridge:lan")).unwrap()[0].network, Network::Bridge { bridge: "lan".into(), tap: None });
        assert_eq!(network_key(&translate(cards.clone(), &to("network:dmz")).unwrap()[0].network).unwrap(), "network:dmz");
        assert!(translate(cards, &to("dmz")).is_err());
    }
}
