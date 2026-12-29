//! Copies of a machine while it runs: they start from the instant in which it was, on the disks of
//! `copy_base.rs`, and the original does not notice.
//!
//! A copy believes that it is the original. Until it is another machine for the others its network
//! cards are connected to nothing: their cables seem to work, so that a fixed address shows, but no
//! packet leaves. Its agent gives it another name and another identity, and then it is restarted on
//! its networks. If that cannot be done, or it has a fixed address, a person decides.

use super::arrive::Note;
use super::copy_base::Shared;
use super::template::settings_for_copy;
use super::*;
use crate::access::{Permission::VmPower, What};
use crate::agent;
use crate::seed::{Address, Guest, hostname_from};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use oxhive_backup::Backup;

pub(super) const FILE: &str = "apart.json";
const MOST: u32 = 20;
/// Each one reads the same disks while it starts.
const AT_ONCE: usize = 2;
/// For the agent of a copy to answer since it started.
const PATIENCE: Duration = Duration::from_secs(300);
const WORK: Duration = Duration::from_secs(120);
/// For its network to have the addresses that do not depend on anybody, since its agent answers.
const NETWORK: Duration = Duration::from_secs(10);
/// The same for cards that are up already.
const SETTLED: Duration = Duration::from_secs(3);
const STEP: Duration = Duration::from_secs(1);

/// Its arguments are the new name and the new identity. What it finds that is fixed goes to its output.
const RENEW: &str = r#"
set -e
old=$(cat /etc/hostname 2>/dev/null || hostname)
printf '%s\n' "$1" > /etc/hostname
if [ -n "$old" ] && [ -f /etc/hosts ]; then
  short=${old%%.*}
  awk -v old="$old" -v short="$short" -v new="$1" '{ for (i = 2; i <= NF; i++) if ($i == old || $i == short) $i = new; print }' /etc/hosts > /etc/hosts.oxhive
  cat /etc/hosts.oxhive > /etc/hosts
  rm -f /etc/hosts.oxhive
fi
if [ -e /etc/machine-id ]; then printf '%s\n' "$2" > /etc/machine-id; fi
if [ -f /var/lib/dbus/machine-id ] && [ ! -L /var/lib/dbus/machine-id ]; then printf '%s\n' "$2" > /var/lib/dbus/machine-id; fi
rm -f /var/lib/systemd/random-seed /var/lib/NetworkManager/secret_key /var/lib/NetworkManager/*.lease /var/lib/dhcp/*.leases /var/lib/dhclient/*.leases
grep -hE '^[[:space:]]*iface .* static' /etc/network/interfaces /etc/network/interfaces.d/* 2>/dev/null | sed 's/^/fixed=/' || true
grep -lE '^[[:space:]]*addresses:|^Address=|^method=manual|^IPADDR' /etc/netplan/* /etc/systemd/network/*.network /etc/NetworkManager/system-connections/* /etc/sysconfig/network-scripts/ifcfg-* 2>/dev/null | grep -v '/ifcfg-lo$' | sed 's/^/fixed=/' || true
sync
[ "$(cat /etc/hostname)" = "$1" ]
[ ! -e /etc/machine-id ] || [ "$(cat /etc/machine-id)" = "$2" ]
"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCopies {
    /// With several, each one gets a number after it.
    pub name: String,
    #[serde(default = "one")]
    pub count: u32,
    /// Without the permission to start machines they are made too, and left off.
    #[serde(default = "yes")]
    pub start: bool,
    /// They do not go on sharing the disks of the original.
    #[serde(default)]
    pub separate: bool,
    /// One for all the disks or one for each; if empty, where those of the original are.
    #[serde(default)]
    pub locations: Vec<Option<String>>,
}

fn one() -> u32 {
    1
}

fn yes() -> bool {
    true
}

impl NewCopies {
    fn names(&self) -> Vec<String> {
        if self.count == 1 { vec![self.name.clone()] } else { (1..=self.count).map(|n| format!("{}-{n}", self.name)).collect() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    /// For its agent to give it another identity.
    Waiting,
    /// That could not be done, or is not enough.
    Person,
    Done,
}

/// A copy that is not another machine for the others yet, or what it still has of the original.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Apart {
    state: State,
    why: Option<String>,
    /// It may be on its networks from its next start.
    joined: bool,
    /// The process that it has was started without them.
    out: bool,
    /// The initial configuration of the original, for its starts until then. With its own, cloud-init would do
    /// everything again, and wait minutes for a network that is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guest: Option<Guest>,
    /// What was changed, and what is still that of the original.
    changed: Vec<String>,
    same: Vec<String>,
}

pub(super) fn read(dir: &Path) -> Option<Apart> {
    let bytes = std::fs::read(dir.join(FILE)).ok()?;
    Some(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        eprintln!("Warning: {} is damaged, so its machine starts without network: {e}", dir.join(FILE).display());
        Apart { state: State::Person, why: Some("What is known of this copy cannot be read".into()), joined: false, out: true, guest: None, changed: vec![], same: vec![] }
    }))
}

impl Apart {
    fn new(s: &Settings, configured: bool, guest: Option<Guest>) -> Self {
        Self { state: State::Waiting, why: None, joined: s.networks.is_empty(), out: false, guest, changed: vec![], same: inherited(s, configured) }
    }

    fn write(&self, dir: &Path) -> Result<()> {
        write_atomic(&dir.join(FILE), &serde_json::to_vec(self)?)?;
        Ok(())
    }
}

/// Whether the machine that a backup was made of may be there too.
#[derive(Debug, PartialEq)]
pub(super) enum Original {
    Gone,
    Here(String),
    /// Why that cannot be known.
    Unknown(String),
}

/// For one restored from a backup, before it is adopted. It is that installation, so with its address it waits for a
/// person: its agent can change what is inside, but not that.
pub(super) fn set_restored(dir: &Path, vm: &Vm, original: Original) -> Result<()> {
    let why = match original {
        Original::Gone => return Ok(()),
        _ if in_nat(&vm.settings) => return Ok(()),
        Original::Here(at) if vm.address_of.is_some() => Some(format!("It was restored to keep the network address of its original, which still exists {at}, and only one of the two can use it at once")),
        Original::Here(_) => None,
        Original::Unknown(why) => Some(format!("It was restored from a backup, and its original may still exist: {why}")),
    };
    let mut a = Apart::new(&vm.settings, false, vm.guest.clone());
    a.state = if why.is_some() { State::Person } else { State::Waiting };
    a.why = why;
    // It comes in the backup.
    a.same.retain(|s| !s.contains("TPM"));
    a.write(dir)
}

/// Each card in NAT has a network of its own, where nobody else is.
pub(super) fn in_nat(s: &Settings) -> bool {
    s.networks.iter().all(|c| matches!(c.network, Network::User { .. }))
}

/// For the copy of a machine that is off, before it is adopted.
pub(super) fn set_apart(dir: &Path, s: &Settings) -> Result<()> {
    Apart::new(s, false, None).write(dir)
}

fn inherited(s: &Settings, configured: bool) -> Vec<String> {
    let mut all = vec![];
    if !configured {
        all.push("The host name and the identity of its system (machine-id)");
        all.push("The keys of its SSH server");
    }
    all.push("Its membership of a domain, if it is in one");
    all.push("Licences tied to the machine");
    all.push("Passwords, certificates and keys stored in its disks");
    if s.tpm {
        all.push("A disk encrypted with the TPM: the copy has a new one, so it asks for the recovery key");
    }
    all.into_iter().map(String::from).collect()
}

impl Entry {
    /// Its next start is without its networks.
    pub(super) fn is_apart(&self) -> bool {
        self.apart.read().unwrap().as_ref().is_some_and(|a| !a.joined)
    }

    /// It is running without them.
    pub(super) fn cards_are_out(&self) -> bool {
        self.runtime().is_some() && self.apart.read().unwrap().as_ref().is_some_and(|a| a.out)
    }

    /// Nobody on its networks has to know of it, on or off.
    pub(super) fn is_off_networks(&self) -> bool {
        self.is_apart() || self.cards_are_out()
    }

    /// It is running on its networks.
    pub(super) fn is_connected(&self) -> bool {
        self.runtime().is_some() && !self.cards_are_out()
    }

    /// The initial configuration that its next start sees.
    pub(super) fn seed(&self) -> Option<Guest> {
        match &*self.apart.read().unwrap() {
            Some(a) if !a.joined && a.guest.is_some() => a.guest.clone(),
            _ => self.vm().guest,
        }
    }

    pub(super) fn require_joined(&self) -> Result<()> {
        if self.is_apart() { Err(Error::conflict("This copy is not connected to its networks yet, because it may be taken for the original: connect it first")) } else { Ok(()) }
    }

    /// One that never started is only disks, as those of the original.
    pub(super) fn require_joined_or_new(&self) -> Result<()> {
        if self.apart.read().unwrap().as_ref().is_some_and(|a| !a.out && a.state == State::Waiting) { Ok(()) } else { self.require_joined() }
    }

    pub(super) fn apart_view(&self) -> Option<Value> {
        let a = self.apart.read().unwrap().clone()?;
        Some(json!({ "state": a.state, "why": a.why, "joined": a.joined, "connected": a.joined && self.runtime().is_some() && !self.cards_are_out(), "restarting": self.guest.returning.load(Ordering::SeqCst), "changed": a.changed, "same": a.same }))
    }
}

impl Manager {
    fn change_apart(&self, e: &Entry, change: impl FnOnce(&mut Apart)) -> Result<()> {
        let mut now = e.apart.write().unwrap();
        let Some(mut a) = now.clone() else { return Ok(()) };
        change(&mut a);
        write_atomic(&self.vm_dir(e.vm().id).join(FILE), &serde_json::to_vec(&a)?)?;
        *now = Some(a);
        Ok(())
    }

    /// Before a process starts: whether it has its networks. If this cannot be written, it does not start.
    pub(super) fn note_apart(&self, e: &Entry, out: bool) -> Result<()> {
        self.change_apart(e, |a| a.out = out)
    }

    /// Somebody says that it may be on its networks. Once it is, it is what says that they know what it still has of the original.
    pub(super) fn join(&self, e: &Entry) -> Result<bool> {
        let Some(a) = e.apart.read().unwrap().clone() else { return Ok(false) };
        if a.joined && !e.cards_are_out() {
            self.no_longer_apart(e);
        } else {
            self.change_apart(e, |a| (a.state, a.joined, a.why) = (State::Done, true, None))?;
        }
        self.check_ports();
        Ok(true)
    }

    pub(super) fn no_longer_apart(&self, e: &Entry) {
        let _ = std::fs::remove_file(self.vm_dir(e.vm().id).join(FILE));
        *e.apart.write().unwrap() = None;
    }

    /// It is asked to all the nodes that are paired with this one.
    pub(super) async fn original_of(&self, b: &Backup) -> Original {
        let owners = self.owners();
        let (id, of) = owners.of(b);
        if of == identity::Of::Own {
            return Original::Here(format!("on this node, as machine {}", id.unwrap_or_default()));
        }
        if owners.deleted(b).is_some() {
            // Nobody has to be asked.
            return Original::Gone;
        }
        let Some(uid) = owners.uid(b) else {
            // From before machines had an identity: only its number is known.
            let used = id.filter(|id| self.entry(*id).is_ok());
            return used.map_or(Original::Gone, |id| Original::Unknown(format!("its backup is from before machines had an identity, and there is a machine {id} here")));
        };
        let answers = futures_util::future::join_all(self.nodes.peers().into_iter().map(|p| async move { (self.is_at(&p, uid).await, p.name) })).await;
        let mut silent = vec![];
        for (has, name) in answers {
            match has {
                Some(true) => return Original::Here(format!("on node {name}")),
                Some(false) => {}
                None => silent.push(name),
            }
        }
        if silent.is_empty() { Original::Gone } else { Original::Unknown(format!("{} did not say whether it is there", silent.join(", "))) }
    }

    // ---- Making them ----

    /// All from the same instant. Says the machines, and what somebody has to know.
    pub async fn copy_running(self: &Arc<Self>, id: u32, new: NewCopies, modest: bool) -> Result<(Vec<u32>, String)> {
        if !cfg!(target_os = "linux") {
            return Err(Error::conflict("Copying a machine while it runs is only available on Linux"));
        }
        if !(1..=MOST).contains(&new.count) {
            return Err(Error::bad(format!("From 1 to {MOST} copies can be made at once")));
        }
        if !self.tools.nbd().is_file() {
            return Err(Error::conflict("This node cannot copy a machine while it runs: install qemu-nbd, which comes with qemu-img (package qemu-utils)"));
        }
        let e = self.entry(id)?;
        let op = self.turn_of(&e).await?;
        if !e.is_on() {
            return Err(Error::conflict("This machine is not running: copy it as a stopped one"));
        }
        e.require_idle()?;
        e.require_awake()?;
        e.require_settled()?;
        e.require_joined()?;
        self.require_free(&e)?;
        let old = e.vm();
        if old.disks.is_empty() {
            return Err(Error::bad("The machine has no disks"));
        }
        old.require_open("it cannot be copied while it runs yet: shut it down and copy it")?;
        if e.ha.is_marked() {
            return Err(Error::conflict("Other nodes may start this machine, which is protected by high availability, and its copies would be left without their disks: remove its protection first"));
        }
        if e.restored.read().unwrap().is_some() {
            return Err(Error::conflict("This machine was restored from a backup and what it had before is still kept: say first whether you keep the restored one or go back"));
        }
        storage::check_choice(&new.locations, old.disks.len())?;
        if let Some((place, free, _)) = self.tight(&old).await? {
            return Err(Error::conflict(format!("{} is filling up: {} MiB are free, and a machine takes up more while its copies share its disks", storage::capital(&place), free >> 20)));
        }
        // They are new, and there is no harm in having them off.
        let start = new.start && door::also(VmPower, What::Node).is_ok();
        let needed = (old.settings.memory_mib << 20).saturating_mul(new.count.into());
        let free = { let mut sys = self.sys.lock().unwrap(); sys.refresh_memory(); sys.available_memory() };
        if start && needed > free {
            return Err(Error::conflict(format!("Not enough free memory in the node: {} MiB are needed and there are {} MiB. Make fewer copies, or make them without starting them", needed >> 20, free >> 20)));
        }
        let mut dropped = false;
        let mut all = vec![];
        for name in new.names() {
            let mut settings = settings_for_copy(&old.settings, name);
            dropped |= modest && settings.drop_favours();
            if !self.without_returns().is_empty() {
                settings.give_back = None;
            }
            // It would write there as if it were the original, before it is another machine.
            settings.folders = None;
            // Said before anything is held.
            door::whole_machine(&mut Vm { settings: settings.clone(), ..old.clone() })?;
            settings.validate()?;
            all.push(settings);
        }

        // Nothing of this is noticed by the original.
        self.give_identity(&e)?;
        let old = e.vm();
        let (snapshot, created) = self.new_base(&old)?;
        let mut built = vec![];
        for settings in all {
            built.push(self.empty_copy(&old, settings, &new.locations).await?);
        }
        self.note_base(id, &snapshot)?;
        let mut made = vec![];
        let done = async {
            let rest = self.take_held(&e, &snapshot).await?;
            let vars = if old.settings.firmware == Firmware::Uefi { qemu::read_vars(&self.vm_dir(id)).ok() } else { None };
            for (dir, vm, _files) in built {
                if let Some(v) = &vars {
                    write_atomic(&qemu::vars_path(&dir.0), v)?;
                }
                let shared = Shared { original: id, identity: old.identity.clone(), snapshot: snapshot.clone(), disks: (0..old.disks.len()).map(|i| old.number(i)).collect(), separate: false };
                write_atomic(&dir.0.join(arrive::JOURNAL), &serde_json::to_vec(&Note::of_copy(shared, created))?)?;
                Apart::new(&vm.settings, vm.guest.is_some(), old.guest.clone()).write(&dir.0)?;
                made.push(self.adopt_new(dir, vm, None).await?);
            }
            Ok::<_, Error>(rest)
        }
        .await;
        drop(op);
        let mut said: Vec<String> = match done {
            Ok(rest) => rest.into_iter().collect(),
            // Those that were made are whole, and stay.
            Err(err) if !made.is_empty() => vec![format!("Only {} of {} copies were made: {}", made.len(), new.count, err.message)],
            Err(err) => {
                if let Err(more) = self.let_go_base(id, &snapshot).await {
                    eprintln!("Warning: what the copies were going to share of machine {id} is not deleted yet: {}", more.message);
                }
                return Err(err);
            }
        };
        if old.settings.folders.is_some() {
            said.push("They are made without the folders of the node that the original sees: whoever may share folders can give them to each one once it is connected".into());
        }
        if dropped {
            said.push("They are made with the normal importance and the same limits: giving a machine more than that is up to whoever may decide what each one gets of the node".into());
        }
        if new.start && !start {
            said.push(format!("They are made and left off: starting them needs \u{201c}{}\u{201d}", VmPower.about().text));
        }
        said.extend(self.finish_copies(&made, start, new.separate).await);
        Ok((made, said.join(". ")))
    }

    async fn finish_copies(self: &Arc<Self>, made: &[u32], start: bool, separate: bool) -> Vec<String> {
        let each = made.iter().copied().map(|id| async move {
            let mut wrong = vec![];
            if start && let Err(e) = self.start(id).await {
                wrong.push(format!("Machine {id} was made, but it did not start: {}", e.message));
            }
            if separate && let Err(e) = self.separate(id).await {
                wrong.push(format!("Machine {id} goes on sharing the disks of the original: {}", e.message));
            }
            wrong
        });
        futures_util::stream::iter(each).buffer_unordered(AT_ONCE).concat().await
    }

    /// Its disks have nothing yet, and say so.
    async fn empty_copy(self: &Arc<Self>, old: &Vm, settings: Settings, locations: &[Option<String>]) -> Result<(template::Building, Vm, Vec<storage::NewFile>)> {
        let dir = self.building()?;
        let guest = old.guest.as_ref().map(|g| g.renewed(hostname_from(&settings.name))).transpose()?;
        let (mut files, mut disks) = (vec![], old.disks.clone());
        for (i, d) in disks.iter_mut().enumerate() {
            let same = d.place.as_ref().map(|p| p.location.clone());
            let location = storage::choice(locations, i).cloned().unwrap_or(same);
            let file = self.allot(&dir.0, old.number(i), &settings.name, d.size_gib, location.as_deref(), false).await?;
            self.create_image(&file.path, Some(d.size_gib << 30), None, None).await?;
            self.set_mark(&file.path, true).await?;
            d.place = file.place.clone();
            files.push(file);
        }
        Ok((dir, Vm { settings, guest, disks, uuid: None, ..old.clone() }, files))
    }

    // ---- Until it is another machine ----

    /// One look at the copies that wait for their agent. Each one takes its time.
    pub(super) fn follow_apart(self: &Arc<Self>) {
        for e in self.entries() {
            let waits = e.apart.read().unwrap().as_ref().is_some_and(|a| a.state == State::Waiting && a.out && !a.joined);
            let id = e.vm().id;
            if !waits || e.runtime().is_none_or(|r| r.status != "running") || !self.bases.asked.lock().unwrap().insert(id) {
                continue;
            }
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(err) = this.make_another(&e).await {
                    eprintln!("The copy {id} could not be given its own identity: {}", err.message);
                }
                this.bases.asked.lock().unwrap().remove(&id);
            });
        }
    }

    fn leave_to_person(&self, e: &Entry, why: String) -> Result<()> {
        self.change_apart(e, |a| if !a.joined { (a.state, a.why) = (State::Person, Some(why)) })
    }

    async fn make_another(self: &Arc<Self>, e: &Arc<Entry>) -> Result<()> {
        let (vm, rt) = (e.vm(), e.runtime());
        let Some(rt) = rt else { return Ok(()) };
        let same_run = || self.is_current(e) && e.runtime().is_some_and(|r| r.pid == rt.pid);
        let begun = Instant::now();
        while !e.guest_speaks(&self.vm_dir(vm.id)).await {
            if !same_run() {
                return Ok(());
            }
            if begun.elapsed() > PATIENCE {
                return self.leave_to_person(e, "No guest agent answers in it, so nobody could give it another name and identity".into());
            }
            tokio::time::sleep(STEP * 2).await;
        }
        let answers = Instant::now();
        let system = self.ask_guest(e, "guest-get-osinfo", None).await.unwrap_or_default();
        if system["id"] == "mswindows" {
            return self.leave_to_person(e, "Windows only changes its identity with its own tool: change the name of this copy, or prepare it with sysprep, before connecting it".into());
        }
        let host = hostname_from(&vm.settings.name);
        let fixed = match self.renew(e, &host).await {
            _ if !same_run() => return Ok(()),
            Err(why) => return self.leave_to_person(e, format!("Its agent could not give it another name and identity: {why}")),
            Ok(fixed) => fixed,
        };
        self.change_apart(e, |a| {
            a.changed = vec![format!("Its host name is {host}"), "The identity of its system (machine-id) is new".into(), "It has forgotten the addresses that it was given".into()];
            a.same.retain(|s| !s.starts_with("The host name"));
        })?;
        if vm.guest.as_ref().is_some_and(|g| g.network != Address::Dhcp) {
            return self.leave_to_person(e, "Its initial configuration has the fixed address of the original: switch it off and change it there before connecting it".into());
        }
        let fixed = match fixed {
            Some(f) => Some(f),
            None => self.own_address(e, answers).await,
        };
        if !same_run() {
            return Ok(());
        }
        if let Some(f) = fixed {
            return self.leave_to_person(e, format!("It has a fixed address, which is the one of the original ({f}): change it from its screen before connecting it"));
        }
        self.join(e)?;
        // Only another process has the cards: a reset would not do.
        if self.reboot(vm.id).await.is_err() && same_run() {
            self.change_apart(e, |a| a.why = Some("It is another machine now, but its system does not shut down to be restarted on its networks. Switch it off and start it".into()))?;
        }
        Ok(())
    }

    /// Whatever it finds in it that gives it an address by itself.
    async fn renew(&self, e: &Entry, host: &str) -> std::result::Result<Option<String>, String> {
        let own = crate::auth::random_hex(16).map_err(|e| e.to_string())?;
        let run = json!({ "path": "/bin/sh", "arg": ["-c", RENEW, "oxhive", host, own], "capture-output": true });
        let pid = self.tell_guest(e, "guest-exec", run).await?["pid"].clone();
        let begun = Instant::now();
        loop {
            tokio::time::sleep(STEP).await;
            // Busy with somebody else, it is asked again.
            let said = self.tell_guest(e, "guest-exec-status", json!({ "pid": pid })).await.unwrap_or_default();
            if said["exited"] == true {
                let text = |k: &str| said[k].as_str().and_then(|t| STANDARD.decode(t).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                if said["exitcode"] != 0 {
                    let why = text("err-data").trim().lines().last().and_then(|l| agent::text(&json!(l)));
                    return Err(why.unwrap_or_else(|| "it did not say why".into()));
                }
                return Ok(text("out-data").lines().find_map(|l| agent::text(&json!(l.strip_prefix("fixed=")?))));
            }
            if begun.elapsed() > WORK {
                return Err("it takes too long".into());
            }
        }
    }

    /// Nobody gives addresses where its cards are, so any that it has is its own.
    async fn own_address(&self, e: &Entry, since: Instant) -> Option<String> {
        let vm = e.vm();
        let macs: Vec<_> = vm.settings.networks.iter().map(|c| vm.mac(c)).collect();
        let mut up = None::<Instant>;
        loop {
            let all = self.ask_guest(e, "guest-network-get-interfaces", None).await.unwrap_or_default();
            if let Some(a) = agent::addresses(&all, &macs).first() {
                return Some(a.ip.to_string());
            }
            // One that is up has at least the address that it makes for itself.
            let is_up = |mac: &String| all.as_array().into_iter().flatten().any(|i| i["hardware-address"].as_str().is_some_and(|h| h.eq_ignore_ascii_case(mac)) && i["ip-addresses"].as_array().is_some_and(|a| !a.is_empty()));
            up = macs.iter().all(is_up).then(|| up.unwrap_or_else(Instant::now));
            if since.elapsed() > NETWORK || up.is_some_and(|u| u.elapsed() > SETTLED) {
                return None;
            }
            tokio::time::sleep(STEP).await;
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests;
