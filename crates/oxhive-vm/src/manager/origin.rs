//! Machines brought from Proxmox VE, ESXi or vCenter. See docs/BRING.md.
//!
//! The other platform is only read. Its password is used once, to sign in, and is not kept; what it
//! gives back is only in memory, for whoever connected, and is forgotten after a while. Everything that
//! it says is of a stranger: names are only shown, and sizes are checked against what arrives.

use super::backup::{Busy, Job, blocking};
use super::import::{Facts, NewImport};
use super::*;
use crate::audit::note;
use crate::model::{Bus, CardModel};
use anyhow::ensure;
use door::{Door, Seen, Shut, Trust, parse_address};

mod choice;
mod door;
mod new_image;
mod proxmox;
mod vma;
mod vsphere;
#[cfg(test)]
mod tests;
pub use choice::{Asked, AskedOne, NewCard};
pub(super) use vma::Kept;
pub use vma::{BackupLook, is_backup_name};

const FORGET: Duration = Duration::from_secs(30 * 60);
const MAX_OPEN: usize = 8;
const KEEP_FREE: u64 = 1 << 30;
/// Machines that come at the same time. The others wait: the platforms attend only a few requests at once, and the drive here too.
const AT_ONCE: usize = 2;
/// After waiting so long for its turn, it is asked again how it is.
const OLD: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Proxmox,
    Vsphere,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewOrigin {
    pub kind: Kind,
    pub address: String,
    pub user: String,
    /// The password, or the secret of a token of Proxmox VE. It is not kept.
    pub password: String,
    /// SHA-256 of its certificate, if a person has looked at it there and it is that one.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewBring {
    #[serde(default)]
    pub id: Option<u32>,
    #[serde(default)]
    pub name: Option<String>,
    /// Images already in this node, one for each disk and in its order. If empty, the platform gives them.
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub locations: Vec<Option<String>>,
    /// Without this, all its cards, each with NAT and a new address.
    #[serde(default)]
    pub networks: Option<Vec<NewCard>>,
}

/// One of its machines, in the list.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Found {
    key: String,
    name: String,
    /// The node that has it.
    place: Option<String>,
    running: bool,
    cores: u32,
    memory_mib: u64,
    /// It cannot come at all.
    why_not: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct Detail {
    cores: u32,
    memory_mib: u64,
    uefi: bool,
    secure_boot: bool,
    tpm: bool,
    windows: bool,
    /// Of `systems`, if it says there one of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    os: Option<String>,
    disks: Vec<Disk>,
    cards: Vec<(u32, Card)>,
    /// What does not come.
    left: Vec<String>,
    /// The platform gives its disks now.
    fetch: bool,
    /// It can come with images of its disks.
    give: bool,
    why_not: Option<String>,
    /// What all its disks take there.
    #[serde(skip)]
    used: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Disk {
    name: String,
    size: Option<u64>,
    bus: Bus,
    /// Where it is there.
    there: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Card {
    model: Option<String>,
    address: Option<String>,
    network: Option<String>,
}

enum Session {
    Proxmox(proxmox::Session),
    Vsphere(vsphere::Session),
}

struct Origin {
    kind: Kind,
    door: Door,
    session: Session,
    /// `Proxmox VE 9.1`
    name: String,
    /// What the account can do besides looking.
    more: Vec<String>,
    /// Who connected: nobody else uses it.
    user: String,
    used: Mutex<Instant>,
    machines: RwLock<Vec<(Found, Option<Detail>)>>,
    /// Those that are arriving.
    busy: Mutex<BTreeMap<String, Arc<Coming>>>,
    /// How the last attempt of each one ended.
    ended: Mutex<BTreeMap<String, std::result::Result<u32, String>>>,
}

struct Coming {
    busy: Arc<Busy>,
    /// It is not its turn yet.
    waits: AtomicBool,
}

pub(super) struct Origins {
    open: Mutex<BTreeMap<String, Arc<Origin>>>,
    turns: Arc<tokio::sync::Semaphore>,
    /// The room that is promised to those that are on their way.
    held: Mutex<BTreeMap<u64, (choice::Needs, Arc<Busy>)>>,
    next: std::sync::atomic::AtomicU64,
}

impl Default for Origins {
    fn default() -> Self {
        Self { open: Default::default(), turns: Arc::new(tokio::sync::Semaphore::new(AT_ONCE)), held: Default::default(), next: Default::default() }
    }
}

// ---- What comes from outside ----

/// To be shown: without line breaks, or marks that change the order of what is around it.
fn tidy(text: &str, most: usize) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    text.chars().filter(|c| !odd(*c)).take(most).collect::<String>().trim().to_string()
}

/// One step of a path, whatever it has inside.
fn url_part(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { out.push(b as char) } else { out += &format!("%{b:02X}") }
        out
    })
}

/// `32G`, as Proxmox VE writes them.
fn size(text: &str) -> Option<u64> {
    let (n, unit) = match text.chars().last()? {
        'K' => (&text[..text.len() - 1], 10),
        'M' => (&text[..text.len() - 1], 20),
        'G' => (&text[..text.len() - 1], 30),
        'T' => (&text[..text.len() - 1], 40),
        _ => (text, 0),
    };
    let n: f64 = n.parse().ok().filter(|n| *n > 0. && *n < 1e15)?;
    let bytes = n * (1u64 << unit) as f64;
    // More than any disk here can have.
    (bytes < (1u64 << 50) as f64).then_some(bytes as u64)
}

/// Never fills the drive: the machines that run need it.
fn enough(at: &Path, more: u64) -> anyhow::Result<()> {
    let free = storage::free_space(at.parent().unwrap_or(at))?;
    ensure!(free >= more.saturating_add(KEEP_FREE), "there is not enough space in the data folder of this node, where the disks arrive first. 1 GiB is always left free");
    Ok(())
}

impl Detail {
    /// The one that it gets here, by the first that it has there.
    fn card(&self) -> Option<CardModel> {
        self.cards.first().and_then(|(_, c)| super::import::card_for(c.model.as_deref()?))
    }

    /// What will be different for the system inside, said before.
    fn changes(&self) -> Vec<String> {
        let own;
        let mut out = vec![];
        let sata = self.disks.iter().any(|d| d.bus != Bus::Virtio);
        if sata && self.windows {
            out.push("Its disks will be SATA. Windows only starts if it already loads that driver: if it stops with INACCESSIBLE_BOOT_DEVICE, start it once in safe mode");
        } else if sata {
            out.push("Its disks will be SATA, and may have another name inside, such as /dev/sda. Most systems find them; one that names them by hand, or keeps only the drivers that it uses for starting, has to be corrected");
        }
        if !self.cards.is_empty() {
            let (it, one) = (if self.cards.len() == 1 { "Its network card" } else { "Its network cards" }, self.cards.len() == 1);
            let here = |c: &Card| c.model.as_deref().and_then(super::import::card_for).unwrap_or(CardModel::Virtio);
            let kinds: std::collections::BTreeSet<_> = self.cards.iter().map(|(_, c)| here(c).name()).collect();
            let as_was = self.cards.iter().all(|(_, c)| c.model.as_deref().is_some_and(|m| super::import::card_of(m) == Some(here(c))));
            own = format!("{it} will be {}, {}, and may have another name inside. If its network is set for the name or the address of the old card, as cloud-init leaves it, it starts without network until somebody enters by its screen and sets it again: have a user and a password for that",
                kinds.into_iter().collect::<Vec<_>>().join(" and "), if as_was { if one { "as it was there" } else { "as they were there" } } else { "which nearly every old system knows" });
            out.push(&own);
            if self.windows && self.cards.iter().any(|(_, c)| c.model.is_none()) {
                out.push("Windows has no driver for VirtIO: install it there before, or it will have no network until it is installed here");
            }
            if self.cards.iter().any(|(_, c)| here(c) != CardModel::Virtio) {
                out.push("If its system has the driver of VirtIO, that card is faster: it is chosen in the settings of the machine");
            }
            if self.cards.len() > crate::model::MAX_CARDS {
                out.push("It has more network cards than a machine can have here: only the first ones come");
            }
        }
        if self.uefi {
            out.push("The memory of its firmware (UEFI) does not come. If it does not find what to start from, choose its boot file by hand once");
        }
        if self.tpm {
            out.push("Its TPM is a new one. If the system uses BitLocker, have its recovery key at hand or suspend it there before");
        }
        out.push("The tools of the other platform that it has inside are of no use here. The QEMU guest agent is");
        out.into_iter().map(Into::into).collect()
    }
}

impl Origin {
    fn view(&self, id: &str) -> Value {
        let list: Vec<_> = self.machines.read().unwrap().iter().map(|(f, _)| {
            let mut v = json!(f);
            v["arriving"] = json!(self.busy.lock().unwrap().get(&f.key).map(|c| {
                let mut v = c.busy.view();
                v["waiting"] = json!(c.waits.load(Ordering::Relaxed));
                v
            }));
            match self.ended.lock().unwrap().get(&f.key) {
                Some(Ok(id)) => v["here"] = json!({ "id": id }),
                Some(Err(why)) => v["failed"] = json!(why),
                None => {}
            }
            v
        }).collect();
        json!({ "id": id, "kind": self.kind, "host": self.door.host, "name": self.name, "more": self.more, "machines": list })
    }

    async fn ask_list(&self) -> anyhow::Result<()> {
        let list = match &self.session {
            Session::Proxmox(s) => s.list(&self.door).await?.into_iter().map(|f| (f, None)).collect(),
            Session::Vsphere(s) => s.list(&self.door).await?.into_iter().map(|(f, d)| (f, Some(d))).collect(),
        };
        *self.machines.write().unwrap() = list;
        Ok(())
    }

    /// How it is now, and not when it was listed: somebody may have started it. `listed`: it was listed just now.
    async fn detail(&self, key: &str, listed: bool) -> Result<(Found, Detail)> {
        if let (Session::Vsphere(_), false) = (&self.session, listed) {
            self.ask_list().await.map_err(told)?;
        }
        let known = self.machines.read().unwrap().iter().find(|(f, _)| f.key == key).cloned();
        let (f, d) = known.ok_or_else(|| Error::not_found("That machine is not there"))?;
        if let Some(why) = &f.why_not {
            return Err(Error::conflict(why.clone()));
        }
        let d = match (d, &self.session) {
            (Some(d), _) => d,
            (None, Session::Proxmox(s)) => s.detail(&self.door, &f).await.map_err(told)?,
            (None, _) => return Err(Error::not_found("That machine is not there")),
        };
        Ok((f, d))
    }
}

/// Of the other platform, and not a fault of ours.
fn told(e: anyhow::Error) -> Error {
    Error::conflict(storage::capital(&format!("{e:#}")))
}

/// While it exists, that machine is arriving.
struct Arriving(Arc<Origin>, String);

impl Drop for Arriving {
    fn drop(&mut self) {
        self.0.busy.lock().unwrap().remove(&self.1);
    }
}

impl Manager {
    /// Connects, or says which certificate a person has to look at. `here`: the tests have it in this computer.
    pub async fn open_origin(&self, new: NewOrigin, user: &str, here: bool) -> Result<Value> {
        let bad = |e: anyhow::Error| Error::bad(storage::capital(&format!("{e:#}")));
        ensure_text(&new.user, 200)?;
        ensure_text(&new.password, 1000)?;
        let (host, port) = parse_address(&new.address, if new.kind == Kind::Proxmox { 8006 } else { 443 }).map_err(bad)?;
        check_fingerprint(new.fingerprint.as_deref())?;
        let trust = new.fingerprint.clone().map_or(Trust::Authorities, Trust::Only);
        let door = Door::new(&host, port, trust, here).await.map_err(bad)?;
        note("address", format!("{host}:{port}"));
        match door.knock().await {
            Ok(()) => {}
            Err(Shut::Unknown(seen, why)) => return Ok(unknown_certificate(&seen, &why)),
            Err(Shut::Other(e)) => return Err(bad(e)),
        }
        let (session, name, more) = match new.kind {
            Kind::Proxmox => {
                let s = proxmox::Session::open(&door, &new.user, &new.password).await.map_err(bad)?;
                let (name, more) = s.about(&door).await.map_err(bad)?;
                (Session::Proxmox(s), name, more)
            }
            Kind::Vsphere => {
                let (s, name) = vsphere::Session::open(&door, &new.user, &new.password, here).await.map_err(bad)?;
                (Session::Vsphere(s), name, vec![])
            }
        };
        // It was accepted there, so it is the name of an account.
        note("account", new.user.as_str());
        if let Some(f) = &new.fingerprint {
            note("fingerprint", f.as_str());
        }
        let o = Origin { kind: new.kind, door, session, name, more, user: user.into(), ended: Default::default(), used: Mutex::new(Instant::now()), machines: Default::default(), busy: Default::default() };
        o.ask_list().await.map_err(bad)?;
        let id = crate::auth::random_hex(16)?;
        let view = o.view(&id);
        let mut all = self.origins.open.lock().unwrap();
        all.retain(|_, o| o.is_wanted());
        if all.len() >= MAX_OPEN {
            return Err(Error::conflict("There are too many connections with other platforms: close one"));
        }
        all.insert(id, Arc::new(o));
        Ok(view)
    }

    fn origin(&self, id: &str, user: &str) -> Result<Arc<Origin>> {
        let mut all = self.origins.open.lock().unwrap();
        all.retain(|_, o| o.is_wanted());
        let o = all.get(id).filter(|o| o.user == user).cloned().ok_or_else(|| Error::not_found("That connection has ended: connect again"))?;
        *o.used.lock().unwrap() = Instant::now();
        Ok(o)
    }

    pub async fn origin_view(&self, id: &str, user: &str) -> Result<Value> {
        let o = self.origin(id, user)?;
        // While one arrives this is asked every moment, and the other platform has nothing new to say.
        if o.busy.lock().unwrap().is_empty() {
            o.ask_list().await.map_err(told)?;
        }
        Ok(o.view(id))
    }

    pub async fn origin_machine(&self, id: &str, key: &str, user: &str) -> Result<Value> {
        let o = self.origin(id, user)?;
        let (f, d) = o.detail(key, false).await?;
        let mut v = json!(d);
        v["cards"] = json!(d.cards.iter().map(|c| &c.1).collect::<Vec<_>>());
        v["changes"] = json!(d.changes());
        v["machine"] = json!(f);
        Ok(v)
    }

    /// Forgets it, and signs out where there is a way to.
    pub async fn close_origin(&self, id: &str, user: &str) -> Result<()> {
        let o = self.origin(id, user)?;
        if !o.busy.lock().unwrap().is_empty() {
            return Err(Error::conflict("A machine is arriving from there: wait for it or cancel it"));
        }
        self.origins.open.lock().unwrap().remove(id);
        if let Session::Vsphere(s) = &o.session {
            s.close(&o.door).await;
        }
        Ok(())
    }

    pub fn cancel_bring(&self, id: &str, key: &str, user: &str) -> Result<()> {
        let o = self.origin(id, user)?;
        let busy = o.busy.lock().unwrap().get(key).cloned();
        busy.ok_or_else(|| Error::conflict("That machine is not arriving"))?.busy.cancel();
        Ok(())
    }

    pub async fn bring(self: &Arc<Self>, id: &str, key: &str, user: &str, new: NewBring) -> Result<u32> {
        let o = self.origin(id, user)?;
        let coming = Arc::new(Coming { busy: Busy::new(Job::Import), waits: AtomicBool::new(true) });
        {
            let mut all = o.busy.lock().unwrap();
            if all.contains_key(key) {
                return Err(Error::conflict("That machine is already arriving"));
            }
            all.insert(key.into(), coming.clone());
        }
        o.ended.lock().unwrap().remove(key);
        let arriving = Arriving(o.clone(), key.into());
        let done = self.bring_one(&o, key, new, &coming).await;
        // Of what is not there nothing is kept: whoever asks writes the key.
        if o.machines.read().unwrap().iter().any(|(f, _)| f.key == key) {
            o.ended.lock().unwrap().insert(key.into(), done.as_ref().copied().map_err(|e| e.message.clone()));
        }
        drop(arriving);
        done
    }

    async fn bring_one(self: &Arc<Self>, o: &Arc<Origin>, key: &str, new: NewBring, coming: &Arc<Coming>) -> Result<u32> {
        let (mut f, mut d) = o.detail(key, false).await?;
        let asked = AskedOne { machine: key.into(), images: new.images, locations: new.locations };
        o.require_can(&d, &asked)?;
        storage::check_choice(&asked.locations, d.disks.len())?;
        let networks = d.cards_here(new.networks)?;
        self.check_cards(&networks).await?;
        // Before anything arrives, what can be known.
        let import = NewImport { id: new.id, locations: asked.locations.clone(), networks: Some(networks), ..Default::default() };
        facts(&f, &d, new.name.as_ref()).settings(self, &import)?;
        if let Some(id) = import.id {
            self.pick_id(Some(id))?;
        }
        let _held = self.hold_room(&d, &asked, coming).await?;
        let began = Instant::now();
        let _turn = o.turn(self, coming).await?;
        if began.elapsed() > OLD {
            (f, d) = o.detail(key, false).await?;
            o.require_can(&d, &asked)?;
            self.check_cards(import.networks.as_deref().unwrap_or_default()).await?;
        }
        let facts = facts(&f, &d, new.name.as_ref());
        if !asked.images.is_empty() {
            return self.import_disks(asked.images, facts, import, coming.busy.clone()).await;
        }
        let Session::Vsphere(s) = &o.session else { return Err(Error::bad(NOT_GIVEN)) };
        let dir = self.building()?;
        let files = s.fetch(&o.door, key, &d.disks, &dir.0, &coming.busy).await.map_err(told)?;
        // It took a while, and another one with the same address may be here by now.
        self.check_cards(import.networks.as_deref().unwrap_or_default()).await?;
        let made = self.import_files(files, facts, import, &coming.busy).await;
        blocking(move || { drop(dir); Ok(()) }).await?;
        // What they were made from is still there.
        made.map(|(id, _)| id)
    }
}

const NOT_GIVEN: &str = "Proxmox VE has no way to give a disk to an account that only reads: export its disks to files there, bring them to this node, and say which one is which";

fn facts(f: &Found, d: &Detail, name: Option<&String>) -> Facts {
    Facts {
        name: name.unwrap_or(&f.name).clone(),
        cores: d.cores,
        memory_mib: d.memory_mib,
        uefi: d.uefi,
        secure_boot: d.secure_boot,
        tpm: d.tpm,
        windows: d.windows,
        bus: if d.disks.iter().all(|d| d.bus == Bus::Virtio) { Bus::Virtio } else { Bus::Sata },
        card: d.card(),
        os: d.os.clone(),
        sizes: d.disks.iter().map(|d| d.size).collect(),
    }
}

fn check_fingerprint(f: Option<&str>) -> Result<()> {
    match f {
        Some(f) if f.chars().filter(char::is_ascii_hexdigit).count() != 64 => Err(Error::bad("The fingerprint has 64 hexadecimal digits")),
        _ => Ok(()),
    }
}

impl Origin {
    fn require_can(&self, d: &Detail, asked: &AskedOne) -> Result<()> {
        let refuse = |why: &str| Err(Error::conflict(why));
        if d.disks.is_empty() {
            return refuse("That machine has no disks");
        }
        if d.disks.len() > crate::model::MAX_DISKS {
            return refuse("That machine has more disks than one can have here");
        }
        if !asked.images.is_empty() {
            if asked.images.len() != d.disks.len() {
                return Err(Error::bad(format!("That machine has {} disks: choose an image for each one", d.disks.len())));
            }
            return if d.give { Ok(()) } else { refuse(d.why_not.as_deref().unwrap_or("It cannot come")) };
        }
        match self.session {
            Session::Proxmox(_) => Err(Error::bad(NOT_GIVEN)),
            Session::Vsphere(_) if !d.fetch => refuse(d.why_not.as_deref().unwrap_or("Its disks cannot be read")),
            Session::Vsphere(_) => Ok(()),
        }
    }

    /// Something arrives from it, or somebody used it not long ago.
    fn is_wanted(&self) -> bool {
        !self.busy.lock().unwrap().is_empty() || self.used.lock().unwrap().elapsed() < FORGET
    }
}

fn ensure_text(text: &str, most: usize) -> Result<()> {
    if text.is_empty() || text.len() > most || text.contains(['\r', '\n', '\0']) {
        return Err(Error::bad("Write the user and its password, or a token and its secret"));
    }
    Ok(())
}

fn unknown_certificate(seen: &Seen, why: &str) -> Value {
    json!({ "certificate": seen, "why": storage::capital(why) })
}
