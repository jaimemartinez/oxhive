//! Apply, confirm and revert. Every change first leaves a journal on disk: if something
//! fails or the process dies halfway, the previous state can be restored.

use crate::compile::{NodeConfig, Tap, compile};
use crate::error::{Error, Result};
use crate::host::{Env, Host};
pub use crate::kept::Saved;
use crate::kept::{read_journal, write_journal};
use crate::model::{Desired, Key, VXLAN_OVERHEAD};
use crate::plan::{Joined, LinkKind, NodeState, Step, plan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Which files say what is in effect: each is written anew every time. The number is `APPLIED`.
#[cfg(target_os = "linux")]
pub(crate) type Stamp = ([Option<(u64, u64, i64, i64)>; 2], u64);

/// How many times this process has put the networks as they are declared. With the drive full the files stay
/// as they were, and whoever waits for the networks still has to know.
static APPLIED: AtomicU64 = AtomicU64::new(0);

pub const MIN_CONFIRM: u64 = 2;
pub const MAX_CONFIRM: u64 = 3600;
/// What a question waits for a change that is being made.
const SETTLES: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    id: String,
    previous: NodeState,
    /// Interfaces this change creates.
    creating: BTreeSet<String>,
    /// Physical interfaces attached before or after the change.
    physical: BTreeSet<String>,
    next: Saved,
    /// Seconds since 1970. `None`: the change is still being applied.
    deadline: Option<u64>,
    /// The same in seconds since the node started, which nobody can set.
    #[serde(default)]
    until: Option<u64>,
    /// Which start of the node it belongs to: what was done does not outlive it.
    #[serde(default)]
    boot: Option<String>,
}

impl Journal {
    fn is_of_another_boot(&self) -> bool {
        self.boot.is_some() && self.boot != boot()
    }

    /// Time to confirm it. Nothing if it ran out or it is still being applied.
    fn left(&self) -> Option<u64> {
        let left = match (self.until, uptime()) {
            _ if self.is_of_another_boot() => return None,
            (Some(u), Some(n)) => u.checked_sub(n),
            _ => self.deadline?.checked_sub(now()),
        };
        left.filter(|s| *s > 0)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    pub steps: Vec<Step>,
    pub warnings: Vec<String>,
    /// Reasons why the risk has to be accepted.
    pub risks: Vec<String>,
    pub taps: Vec<Tap>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Pending {
    pub id: String,
    /// None left: it can no longer be confirmed, and it is being undone.
    pub seconds: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Applied {
    pub changed: bool,
    pub warnings: Vec<String>,
    /// If present, the change will undo itself unless confirmed in time.
    pub pending: Option<Pending>,
    pub taps: Vec<Tap>,
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub accept_risk: bool,
    /// Also ask for confirmation when switches or uplinks change without a known risk.
    pub always_confirm: bool,
    pub confirm_secs: u64,
}

/// Starts an independent watcher that reverts the change if nobody confirms it.
pub type Guard<'a> = &'a dyn Fn(&str) -> Result<()>;

pub struct Engine<H> {
    pub host: H,
    pub dir: PathBuf,
    pub node: String,
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn boot() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().into())
}

/// The clock may be wrong until the network works, and then change at once.
fn uptime() -> Option<u64> {
    std::fs::read_to_string("/proc/uptime").ok()?.split('.').next()?.parse().ok()
}

/// Atomic replacement: after a power cut there is the old file or the new one, never half.
pub(crate) fn write_atomic(path: &Path, v: &impl Serialize) -> Result<()> {
    write_whole(path, &serde_json::to_vec_pretty(v)?)
}

pub(crate) fn write_whole(path: &Path, text: &[u8]) -> Result<()> {
    let done = replace(path, text);
    // Nothing new to write: a full drive does not matter then. It is tried anyway, because others look at when it was written.
    if done.is_err() && std::fs::read(path).is_ok_and(|b| b == text) {
        return Ok(());
    }
    done
}

fn replace(path: &Path, text: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    std::io::Write::write_all(&mut f, text)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| Error::internal(format!("{} is damaged: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The private key of this node and its public one. The first never leaves the node.
pub(crate) fn read_key(path: &Path) -> Result<([u8; 32], Key)> {
    let private: [u8; 32] = std::fs::read(path)?.try_into().map_err(|_| Error::internal(format!("{} is damaged", path.display())))?;
    Ok((private, Key(curve25519_dalek::MontgomeryPoint::mul_base_clamped(private).0)))
}

/// Why a card cannot be part of a bond. It would stop doing whatever it does now.
fn unfit(env: &Env, card: &str, bond: &str) -> Option<String> {
    let Some(i) = env.ifaces.get(card) else { return Some(format!("There is no interface {card} on this node")) };
    // Those of our own switches and groups are taken out of them first.
    let ours = |m: &String| m == bond || m.starts_with(crate::model::BRIDGE) || m.starts_with(crate::model::BOND);
    if let Some(m) = i.master.as_ref().filter(|m| !ours(m)) {
        return Some(format!("{card} already belongs to {m}; leaving it alone"));
    }
    if let Some(why) = env.protected.get(card) {
        return Some(format!("{card} {why}: the node needs it for itself, so it cannot be part of a group"));
    }
    env.keepers.get(card).map(|k| format!("{card} is kept by {k}, which would take it out of the group. Take it out of there first"))
}

/// Checks the plan against what is foreign. Returns the risks that need consent.
pub fn check(want: &NodeState, steps: &[Step], env: &Env) -> Result<Vec<String>> {
    let mut errors = Vec::new();
    let mut risks = Vec::new();
    if env.foreign_table {
        errors.push(format!("There is already an nftables table {} that is not Oxhive's; leaving it alone", crate::rules::TABLE));
    }
    let mut parent = |name: &str, need: u32| match env.ifaces.get(name) {
        // Its size was checked with the declaration.
        None if want.links.get(name).is_some_and(|l| matches!(l.kind, LinkKind::Bond { .. })) => {}
        None => errors.push(format!("There is no interface {name} on this node")),
        Some(i) if i.mtu < need => errors.push(format!("{name} has MTU {} and {need} is needed", i.mtu)),
        Some(_) => {}
    };
    let mut missing_ip = Vec::new();
    for l in want.links.values() {
        match &l.kind {
            LinkKind::Bridge | LinkKind::Bond { .. } | LinkKind::Tap { .. } | LinkKind::Cable | LinkKind::Door | LinkKind::Front | LinkKind::Mesh | LinkKind::Tunnel { .. } | LinkKind::Giver => {}
            LinkKind::Vlan { parent: p, .. } => parent(p, l.mtu),
            LinkKind::Vxlan { local, .. } => match env.addresses.get(local) {
                Some(i) => parent(i, l.mtu + VXLAN_OVERHEAD),
                None => missing_ip.push(format!("This node does not have the declared IP {local}")),
            },
        }
    }
    for (i, b) in &want.attached {
        parent(i, want.links[b].mtu);
    }
    errors.extend(missing_ip);
    for s in steps {
        match s {
            Step::Create { name, .. } if env.ifaces.contains_key(name) => {
                errors.push(format!("There is already an interface {name} that Oxhive did not create; leaving it alone"));
            }
            Step::Delete { name } if env.in_use.contains(name) => {
                errors.push(format!("{name} is the network card of a running machine; shut it down first"));
            }
            Step::Delete { name } if env.members.contains_key(name) => {
                errors.push(format!("{name} has machines connected ({}); disconnect them first", env.members[name].join(", ")));
            }
            Step::Delete { name } if name.starts_with(crate::model::BOND) => {
                let deleted = |n: &String| steps.iter().any(|s| matches!(s, Step::Delete { name } if name == n));
                if let Some(u) = env.uppers.get(name).into_iter().flatten().find(|u| !deleted(u)) {
                    errors.push(format!("{name} is used by {u}, which Oxhive did not create; remove it first"));
                }
                if let Some(why) = env.protected.get(name) {
                    risks.push(format!("{name} {why}: removing it may cut off your access to the node"));
                }
            }
            Step::Join { iface, bond } => {
                errors.extend(unfit(env, iface, bond));
                let deleted = |n: &String| steps.iter().any(|s| matches!(s, Step::Delete { name } if name == n));
                if let Some(u) = env.uppers.get(iface).into_iter().flatten().find(|u| !deleted(u)) {
                    errors.push(format!("{iface} is used by {u} and cannot be part of a group"));
                }
            }
            Step::Attach { iface, .. } => {
                // If it already hangs from one of our switches, the plan detaches it first.
                let moved = steps.iter().any(|s| matches!(s, Step::Detach { iface: d } if d == iface));
                if let Some(m) = env.ifaces.get(iface).and_then(|i| i.master.as_ref()).filter(|_| !moved) {
                    errors.push(format!("{iface} already belongs to {m}; leaving it alone"));
                }
                if let Some(why) = env.protected.get(iface) {
                    risks.push(format!("{iface} {why}: attaching it to a switch may cut off your access to the node"));
                }
            }
            _ => {}
        }
    }
    if errors.is_empty() { Ok(risks) } else { Err(Error::Conflict(errors.join("\n"))) }
}

impl<H: Host> Engine<H> {
    fn journal(&self) -> PathBuf {
        self.dir.join("change.json")
    }

    pub fn key_file(dir: &Path) -> PathBuf {
        dir.join("nodes.key")
    }

    /// Public key by which the other nodes know this one. The first time, it is made.
    pub fn key(&self) -> Result<Key> {
        Self::key_at(&Self::key_file(&self.dir))
    }

    pub(crate) fn key_at(path: &Path) -> Result<Key> {
        if !path.exists() {
            let mut private = [0; 32];
            getrandom::fill(&mut private).map_err(|e| Error::internal(e.to_string()))?;
            let tmp = path.with_extension(format!("{}.tmp", crate::api::random_hex(8)?));
            let mut create = std::fs::OpenOptions::new();
            create.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o600);
            let mut f = create.open(&tmp)?;
            std::io::Write::write_all(&mut f, &private)?;
            f.sync_all()?;
            drop(f);
            // If another process made one meanwhile, that one stays.
            let made = std::fs::hard_link(&tmp, path);
            std::fs::remove_file(&tmp)?;
            made.or_else(|e| if path.exists() { Ok(()) } else { Err(e) })?;
        }
        Ok(read_key(path)?.1)
    }

    /// One change at a time, across processes too.
    pub(crate) fn lock(&self) -> Result<File> {
        let f = File::create(self.dir.join("lock"))?;
        f.lock()?;
        Ok(f)
    }

    /// The same, if nobody else has it.
    #[cfg(target_os = "linux")]
    pub(crate) fn lock_now(&self) -> Result<Option<File>> {
        let f = File::create(self.dir.join("lock"))?;
        match f.try_lock() {
            Ok(()) => Ok(Some(f)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// A change is being made, or waits for its confirmation.
    #[cfg(target_os = "linux")]
    pub(crate) fn changing(&self) -> bool {
        self.journal().exists()
    }

    /// One was cut halfway, and what there has to be is only known once it is undone.
    #[cfg(target_os = "linux")]
    pub(crate) fn halfway(&self) -> Result<bool> {
        Ok(read_journal::<Journal>(&self.journal())?.is_some_and(|j| j.deadline.is_none()))
    }

    /// The change waiting for confirmation and the time it has left. It goes on being that until it is undone: without it,
    /// between the end of its time and that moment it would look like one that somebody kept.
    pub fn pending(&self) -> Result<Option<Pending>> {
        let j = read_journal::<Journal>(&self.journal())?.filter(|j| j.deadline.is_some() && !j.is_of_another_boot());
        Ok(j.map(|j| Pending { seconds: j.left().unwrap_or(0), id: j.id }))
    }

    /// What the node should look like now: also a change that is not confirmed yet.
    pub(crate) fn in_effect(&self) -> Result<Option<Saved>> {
        let j = read_journal::<Journal>(&self.journal())?.filter(|j| j.deadline.is_some() && !j.is_of_another_boot());
        Ok(j.map(|j| j.next).or(self.current()?))
    }

    /// What the kernel does at this moment. While a change is being made or undone it is neither the
    /// one before nor the one after, so it waits for it to end, but not for one that does not.
    pub(crate) fn settled(&self) -> Result<Option<Saved>> {
        let (lock, start) = (File::create(self.dir.join("lock"))?, std::time::Instant::now());
        while let Err(e) = lock.try_lock() {
            match e {
                std::fs::TryLockError::Error(e) => return Err(e.into()),
                _ if start.elapsed() > SETTLES => return Err(Error::conflict("The networks are being changed. Ask again in a moment")),
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        if read_json::<Journal>(&self.journal())?.is_some_and(|j| j.left().is_none()) {
            return Err(Error::conflict("A change of the networks is being undone. Ask again in a moment"));
        }
        self.in_effect()
    }

    /// Changes whenever `in_effect` may, whichever process did it, and costs much less.
    #[cfg(target_os = "linux")]
    pub(crate) fn stamp(&self) -> Stamp {
        use std::os::unix::fs::MetadataExt;
        // First the number: read after the files, it could tell a change that they do not have yet.
        let applied = APPLIED.load(Ordering::Relaxed);
        ([self.journal(), self.saved()].map(|p| std::fs::metadata(p).ok().map(|m| (m.ino(), m.len(), m.mtime(), m.mtime_nsec()))), applied)
    }

    /// Physical interfaces that the last applied declaration attached to a switch.
    pub(crate) fn attached_before(&self) -> Result<(BTreeSet<String>, bool)> {
        let Some(s) = self.current()? else { return Ok(Default::default()) };
        let cfg = compile(&s.desired, &self.node)?;
        Ok((cfg.state.attached.into_keys().collect(), s.accept_risk))
    }

    /// Cards of the node that the last applied declaration uses whole, in a switch or in a bond.
    pub(crate) fn taken_before(&self) -> Result<BTreeSet<String>> {
        let Some(s) = self.current()? else { return Ok(Default::default()) };
        let state = compile(&s.desired, &self.node)?.state;
        Ok(state.attached.into_keys().chain(state.joined.into_keys()).collect())
    }

    pub(crate) fn read_for(&self, cfg: &NodeConfig) -> Result<(NodeState, Env)> {
        let mut known = self.taken_before()?;
        known.extend(cfg.state.attached.keys().chain(cfg.state.joined.keys()).cloned());
        self.host.read(&known)
    }

    /// Fits what is declared to the cards that there are. A card of a bond that broke does not stop
    /// anything, because that is what a bond is for; and, when the node starts, one that is missing
    /// does not leave the networks of the others without being made. Returns what is missing.
    pub(crate) fn settle(&self, state: &mut NodeState, env: &Env, restoring: bool) -> Result<Vec<(String, String)>> {
        let known = self.current()?.map(|s| s.desired).unwrap_or_default();
        let mut missing = Vec::new();
        state.joined.retain(|card, Joined { bond, .. }| {
            let why = if known.bond(&self.node, bond).is_none_or(|b| !b.cards.contains(card)) {
                None
            } else if !env.ifaces.contains_key(card) {
                Some(format!("The card {card} of the group {bond} is not on this node"))
            } else {
                unfit(env, card, bond).filter(|_| restoring && env.ifaces[card].master.as_ref() != Some(bond))
            };
            missing.extend(why.iter().map(|w| (bond.clone(), w.clone())));
            why.is_none()
        });
        let there = |i: &String, links: &BTreeSet<String>| env.ifaces.contains_key(i) || links.contains(i);
        if restoring {
            let links: BTreeSet<_> = state.links.keys().cloned().collect();
            state.links.retain(|name, l| match &l.kind {
                LinkKind::Vlan { parent, .. } if !there(parent, &links) => {
                    missing.push((name.clone(), format!("There is no interface {parent} on this node")));
                    false
                }
                _ => true,
            });
            state.attached.retain(|i, _| there(i, &links) || { missing.push((i.clone(), format!("There is no interface {i} on this node"))); false });
        }
        // Turned off, nothing over it works. If another program keeps it, that one decides.
        let parents = state.links.values().filter_map(|l| if let LinkKind::Vlan { parent, .. } = &l.kind { Some(parent) } else { None });
        let joined = state.joined.iter().filter(|(c, j)| env.ifaces.get(*c).is_some_and(|i| i.master.as_ref() == Some(&j.bond))).map(|(c, _)| c);
        let off = |i: &&String| env.ifaces.get(*i).is_some_and(|x| !x.up) && !env.keepers.contains_key(*i);
        state.cards = parents.chain(state.attached.keys()).chain(joined).filter(off).map(|i| (i.clone(), true)).collect();
        Ok(missing)
    }

    fn prepare(&self, desired: &Desired, restoring: bool) -> Result<(NodeConfig, NodeState, Preview)> {
        let mut cfg = compile(desired, &self.node)?;
        let (actual, env) = self.read_for(&cfg)?;
        let missing = self.settle(&mut cfg.state, &env, restoring)?;
        let p = plan(&actual, &cfg.state);
        let risks = check(&cfg.state, &p.steps, &env)?;
        let mut warnings = p.warnings;
        warnings.extend(missing.into_iter().map(|(_, why)| why));
        warnings.extend(desired.warnings());
        let clashes = crate::clash::clashes(desired, &self.node, &env);
        warnings.extend(clashes.warnings);
        // One that was already like this does not stop other changes, nor the start of the node.
        let before = self.current()?.map(|s| s.desired).unwrap_or_default();
        let old = |n: &str| restoring || desired.network(n).is_some() && desired.network(n) == before.network(n);
        let (known, new): (Vec<_>, Vec<_>) = clashes.errors.into_iter().partition(|(n, _)| old(n));
        warnings.extend(known.into_iter().map(|(_, why)| why));
        if !new.is_empty() {
            return Err(Error::Conflict(new.into_iter().map(|(_, why)| why).collect::<Vec<_>>().join("\n")));
        }
        warnings.extend(env.warnings);
        let parents = cfg.state.links.values().filter_map(|l| if let LinkKind::Vlan { parent, .. } = &l.kind { Some(parent) } else { None });
        let used: BTreeSet<_> = parents.chain(cfg.state.attached.keys()).collect();
        for (i, k) in used.into_iter().filter(|i| env.ifaces.get(*i).is_some_and(|i| !i.up)).filter_map(|i| Some((i, env.keepers.get(i)?))) {
            warnings.push(format!("{i} is turned off, and only {k} may turn it on"));
        }
        for s in &p.steps {
            if let Step::Attach { iface, .. } = s
                && let Some(k) = env.keepers.get(iface)
            {
                warnings.push(format!("{iface} is kept by {k}, which may take it out of the switch when it starts again"));
            }
        }
        let preview = Preview { steps: p.steps, warnings, risks, taps: cfg.taps.clone() };
        Ok((cfg, actual, preview))
    }

    pub fn preview(&self, desired: &Desired) -> Result<Preview> {
        Ok(self.prepare(desired, false)?.2)
    }

    pub fn apply(&self, desired: &Desired, opts: &Options, guard: Guard) -> Result<Applied> {
        // What cannot be given is not in a declaration, so nobody took it out of this one.
        self.apply_with(|now| Ok(Desired { broken: now.map(|n| n.broken).unwrap_or_default(), ..desired.clone() }), opts, guard)
    }

    /// `make` gets the last applied declaration, which nobody else can change meanwhile.
    pub fn apply_with(&self, make: impl FnOnce(Option<Desired>) -> Result<Desired>, opts: &Options, guard: Guard) -> Result<Applied> {
        if (opts.accept_risk || opts.always_confirm) && !(MIN_CONFIRM..=MAX_CONFIRM).contains(&opts.confirm_secs) {
            return Err(Error::invalid(format!("The time to confirm must be between {MIN_CONFIRM} and {MAX_CONFIRM} seconds")));
        }
        let _lock = self.lock()?;
        self.recover_locked()?;
        let desired = make(self.current()?.map(|s| s.desired))?;
        self.apply_inner(&desired, opts, Some(guard))
    }

    /// After a reboot: puts back what was last applied. If it involved a risk, it was
    /// confirmed at the time.
    pub fn restore(&self) -> Result<Option<Applied>> {
        let _lock = self.lock()?;
        self.recover_locked()?;
        let Some(s) = self.current()? else { return Ok(None) };
        self.apply_inner(&s.desired, &Options { accept_risk: s.accept_risk, ..Options::default() }, None).map(Some)
    }

    /// With the lock held.
    fn apply_inner(&self, desired: &Desired, opts: &Options, guard: Option<Guard>) -> Result<Applied> {
        let (cfg, previous, p) = self.prepare(desired, guard.is_none())?;
        if !p.risks.is_empty() && !opts.accept_risk {
            return Err(Error::Conflict(format!(
                "{}\nIf this is what you want, accept the risk explicitly; the change will undo itself unless you confirm it.",
                p.risks.join("\n")
            )));
        }
        // An accepted risk stands as long as no further interface is attached.
        let (before, accepted) = self.attached_before()?;
        let now_attached: BTreeSet<_> = cfg.state.attached.keys().cloned().collect();
        let kept_risk = accepted && !now_attached.is_empty() && now_attached.is_subset(&before);
        let mut physical = &self.taken_before()? | &now_attached;
        physical.extend(cfg.state.joined.keys().cloned());
        let next = Saved { desired: desired.clone(), accept_risk: !p.risks.is_empty() || kept_risk };
        if p.steps.is_empty() {
            self.save(&next)?;
            return Ok(Applied { changed: false, warnings: p.warnings, pending: None, taps: p.taps });
        }
        let links = p.steps.iter().any(|s| s.subject().is_some());
        let confirm = !p.risks.is_empty() || (opts.always_confirm && links);
        let timer = guard.filter(|_| confirm).map(|g| (opts.confirm_secs, g));
        let pending = self.execute(&p.steps, &cfg.state, previous, physical, next, timer, None)?;
        Ok(Applied { changed: true, warnings: p.warnings, pending, taps: p.taps })
    }

    /// Runs the steps so that a failure, or a crash, at any point restores `previous`.
    ///
    /// With `before`, it also goes back if the node no longer has the addresses or the way out
    /// that it had there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute(
        &self,
        steps: &[Step],
        want: &NodeState,
        mut previous: NodeState,
        physical: BTreeSet<String>,
        next: Saved,
        timer: Option<(u64, Guard)>,
        before: Option<&Env>,
    ) -> Result<Option<Pending>> {
        let creating = steps.iter().filter_map(|s| if let Step::Create { name, .. } = s { Some(name.clone()) } else { None });
        // Only the cards that are touched go back to how they were. In a bond, it decides.
        let touched = |n: &String| steps.iter().any(|s| matches!(s, Step::Turn { iface, .. } | Step::Join { iface, .. } | Step::Leave { iface } if iface == n));
        let joined = &previous.joined;
        previous.cards.retain(|n, _| touched(n) && !joined.contains_key(n));
        let mut j = Journal { id: crate::api::random_hex(8)?, previous, creating: creating.collect(), physical, next, deadline: None, until: None, boot: boot() };
        if let Err(e) = write_journal(&self.journal(), &j) {
            // After a reboot with the drive full, the network has to be there. What is put back is what is
            // saved, so cut halfway it is only put back again.
            let same = self.current()?.is_some_and(|s| s.desired == j.next.desired);
            if timer.is_some() || before.is_some() || !same {
                return Err(e);
            }
            eprintln!("WARNING: putting the network back without noting it first: {e}");
        }
        if let Some((_, guard)) = &timer
            && let Err(e) = guard(&j.id)
        {
            std::fs::remove_file(self.journal())?;
            return Err(Error::internal(format!("Not applying the change without a watcher to undo it: {e}")));
        }
        if let Err(e) = self.host.run(steps).and_then(|()| self.verify(want, &j.physical, before)) {
            return Err(match self.undo(&j) {
                Ok(()) => Error::internal(format!("Could not apply; the previous state has been restored: {e}")),
                Err(u) => Error::internal(format!("Could not apply ({e}) nor fully go back ({u}). Try again with 'revert'.")),
            });
        }
        Ok(match timer {
            Some((seconds, _)) => {
                (j.deadline, j.until) = (Some(now() + seconds), uptime().map(|u| u + seconds));
                write_journal(&self.journal(), &j)?;
                Some(Pending { id: j.id, seconds })
            }
            None => {
                self.commit(&j)?;
                None
            }
        })
    }

    fn commit(&self, j: &Journal) -> Result<()> {
        if let Err(e) = self.save(&j.next) {
            if self.current()?.is_none_or(|s| s.desired != j.next.desired) {
                return Err(e);
            }
            eprintln!("WARNING: the network is as it was saved, but this could not be noted: {e}");
        }
        APPLIED.fetch_add(1, Ordering::Relaxed);
        match std::fs::remove_file(self.journal()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// What counts is what the kernel says, not that the commands succeeded.
    fn verify(&self, want: &NodeState, physical: &BTreeSet<String>, before: Option<&Env>) -> Result<()> {
        let (state, env) = self.host.read(physical)?;
        if let Some(b) = before
            && let Some(lost) = b.protected.keys().find(|i| !env.protected.contains_key(*i))
        {
            return Err(Error::internal(format!("with this change the node loses its way through {lost}")));
        }
        let left = plan(&state, want).steps;
        if left.is_empty() {
            return Ok(());
        }
        let left: Vec<_> = left.iter().map(|s| s.command().1.lines().next().unwrap_or_default().to_string()).collect();
        Err(Error::internal(format!("the node is not in the expected state; still missing: {}", left.join("; "))))
    }

    fn undo(&self, j: &Journal) -> Result<()> {
        if j.is_of_another_boot() {
            // The kernel forgot all of it. What there was before is what is saved.
            std::fs::remove_file(self.journal())?;
            return Ok(());
        }
        let (mut state, env) = self.host.read(&(&j.creating | &j.physical))?;
        // One that is gone cannot go back, and does not keep the others from doing it.
        let mut previous = j.previous.clone();
        previous.joined.retain(|c, _| env.ifaces.contains_key(c));
        previous.cards.retain(|c, _| env.ifaces.contains_key(c));
        // Half-created things are always deleted, even if the previous state had an equal one.
        // Uplinks first, then switches.
        let mut names: Vec<_> = j.creating.iter().filter(|n| state.links.contains_key(*n)).cloned().collect();
        names.sort_by_key(|n| std::cmp::Reverse(state.links[n].kind.floor()));
        let detach = state.attached.iter().filter(|(_, b)| names.contains(b)).map(|(i, _)| Step::Detach { iface: i.clone() });
        let leave = state.joined.iter().filter(|(_, j)| names.contains(&j.bond)).map(|(i, _)| Step::Leave { iface: i.clone() });
        let mut steps: Vec<_> = detach.chain(leave).collect();
        steps.extend(names.into_iter().map(|name| Step::Delete { name }));
        steps.iter().for_each(|s| s.apply_to(&mut state));
        steps.extend(plan(&state, &previous).steps);
        self.host.run(&steps)?;
        self.verify(&previous, &j.physical, None)?;
        std::fs::remove_file(self.journal())?;
        Ok(())
    }

    /// Undoes a change left halfway or whose time ran out. If it can still be confirmed,
    /// returns its identifier.
    pub fn recover(&self) -> Result<Option<String>> {
        let _lock = self.lock()?;
        match read_journal::<Journal>(&self.journal())? {
            Some(j) if j.left().is_some() => Ok(Some(j.id)),
            _ => self.recover_locked().map(|()| None),
        }
    }

    pub(crate) fn recover_locked(&self) -> Result<()> {
        match read_journal::<Journal>(&self.journal())? {
            None => Ok(()),
            Some(j) if j.left().is_some() => {
                Err(Error::conflict(format!("There is an unconfirmed change ({}). Confirm or revert it before applying another.", j.id)))
            }
            Some(j) => self.undo(&j),
        }
    }

    pub fn confirm(&self, id: &str) -> Result<()> {
        let _lock = self.lock()?;
        match read_journal::<Journal>(&self.journal())? {
            Some(j) if j.id == id && j.left().is_some() => self.commit(&j),
            _ => Err(Error::conflict("That change is no longer pending: it was confirmed or undone")),
        }
    }

    /// Returns whether there was anything to undo.
    pub fn revert(&self) -> Result<bool> {
        let _lock = self.lock()?;
        let j = read_journal::<Journal>(&self.journal())?;
        j.map(|j| self.undo(&j)).transpose().map(|r| r.is_some())
    }

    /// Watcher body: waits for the deadline and undoes the change if still unconfirmed.
    pub fn watch(&self, id: &str) -> Result<()> {
        let mut attempts = 0;
        loop {
            let wait = {
                let _lock = self.lock()?;
                match read_journal::<Journal>(&self.journal())? {
                    Some(j) if j.id == id => match j.left() {
                        Some(s) => s,
                        None => match self.undo(&j) {
                            Err(_) if attempts < 10 => {
                                attempts += 1;
                                1
                            }
                            r => return r,
                        },
                    },
                    _ => return Ok(()),
                }
            };
            // In short naps, so it also ends soon after a confirmation.
            std::thread::sleep(Duration::from_secs(wait.min(1)));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::host::Simulated;

    /// Remote access, the services and the addresses wait for this to go on.
    #[test]
    fn it_is_known_that_the_networks_are_back_also_with_the_drive_full() {
        let dir = std::env::temp_dir().join(format!("oxhive-back-{}", crate::api::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let e = Engine { host: Simulated::default(), dir: dir.clone(), node: "a".into() };
        let d = serde_json::from_value(serde_json::json!({ "nodes": [{ "name": "a", "ip": "0.0.0.0", "mtu": 1500 }], "networks": [{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.4.0.0/24"] }], "ports": [] })).unwrap();
        e.apply(&d, &Options::default(), &|_| Ok(())).unwrap();
        for full in [false, true] {
            e.host.0.lock().unwrap().0 = NodeState::default();
            if full {
                std::fs::create_dir(dir.join("applied.tmp")).unwrap();
                std::fs::create_dir(dir.join("change.tmp")).unwrap();
            }
            let (files, applied) = e.stamp();
            assert!(e.restore().unwrap().unwrap().changed);
            let after = e.stamp();
            assert!(after.0 == files || !full, "the drive was not full");
            assert!(after.0 != files || full, "a file that is written says so");
            assert!(after.1 > applied);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
