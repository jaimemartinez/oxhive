//! What can be asked for without knowing about machines: the cards of the catalogue, which an administrator writes,
//! and what people ask for with them. Who may do each thing is asked by `requests_api.rs`; here is what is written
//! down, and that nothing is made twice.
//!
//! A request goes from waiting to being made only once and on disk, before anything is touched. If the server ends
//! in between it is said, and nobody makes it again by themselves.

use super::template::NewClone;
use super::*;
use crate::calendar::{Day, Zone};
use crate::model::{is_safe_name, is_tag};
use sha2::{Digest, Sha256};

const CATALOGUE: &str = "catalogue.json";
const REQUESTS: &str = "requests.json";
const MOST_OFFERS: usize = 100;
/// Those that ended are kept up to here.
const MOST_KEPT: usize = 1000;
/// Waiting, of one person.
const MOST_WAITING: usize = 20;
/// Nobody decided in this time: it is not approved.
const PATIENCE: u64 = 7 * 86400;
/// The longest time of a card, in days.
pub const MOST_DAYS: u32 = 3660;

#[derive(Default)]
pub struct Desk {
    /// Held while the files are changed.
    turn: Mutex<()>,
    /// One machine at a time is made from a template, whatever its project.
    making: tokio::sync::Mutex<()>,
}

/// One of the sizes to choose from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferSize {
    pub name: String,
    pub cores: u32,
    pub memory_mib: u64,
}

/// Where the machines of a project go, and whether somebody has to say yes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// Null for machines without a network card. It has to be written out.
    #[serde(deserialize_with = "Option::deserialize")]
    pub network: Option<String>,
    /// Null for the data folder. It has to be written out.
    #[serde(deserialize_with = "Option::deserialize")]
    pub location: Option<String>,
    /// Whether each request waits for somebody to approve it. Without it, what fits in the limits of the project is made at once.
    #[serde(default)]
    pub approval: bool,
}

/// A card of the catalogue, as it is written.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewOffer {
    name: String,
    /// What it is, in a sentence.
    about: String,
    /// Number of the template.
    template: u32,
    sizes: Vec<OfferSize>,
    /// The longest time that a machine gets at once, in days.
    days: u32,
    /// Name of the time zone of its dates, like `Europe/Madrid`.
    zone: String,
    /// The projects that see it, by their tag.
    projects: BTreeMap<String, Place>,
}

/// By its identity: a number may be of another machine tomorrow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Original {
    uid: String,
    id: u32,
    name: String,
    /// Of what it was when the card was written.
    stamp: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub name: String,
    pub about: String,
    template: Original,
    pub sizes: Vec<OfferSize>,
    pub days: u32,
    pub zone: String,
    pub projects: BTreeMap<String, Place>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Wanted {
    Machine {
        offer: String,
        /// Of the card that the person saw.
        stamp: String,
        size: OfferSize,
        name: String,
        until: Day,
        /// A public SSH key, never a secret.
        key: Option<String>,
    },
    Longer { uid: String, id: u32, name: String, until: Day },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Stage {
    Waiting,
    /// `by` is who approved it, if it had to be.
    Making { at: u64, by: Option<String> },
    Done { at: u64, by: Option<String>, id: u32, uid: String },
    Refused { at: u64, by: String, why: String },
    /// Nobody decided, or what was asked for is not the same any more.
    Lapsed { at: u64, why: String },
    Failed { at: u64, by: Option<String>, why: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    pub by: String,
    pub project: String,
    pub what: Wanted,
    /// What it is for.
    pub why: String,
    pub asked: u64,
    pub now: Stage,
}

pub const OTHER_CARD: &str = "The card of the catalogue was changed or taken away after it was asked for";

type Offers = BTreeMap<String, Offer>;
type Requests = BTreeMap<String, Asked>;

fn read<T: serde::de::DeserializeOwned + Default>(file: &Path) -> Result<T> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| Error::conflict(format!("{name} is damaged, or of a later version, so nothing can be asked for or approved until it is repaired: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

fn digest(v: &impl Serialize) -> Result<String> {
    Ok(Sha256::digest(serde_json::to_vec(v)?).iter().map(|b| format!("{b:02x}")).collect())
}

fn line(what: &str, s: &str, most: usize) -> Result<String> {
    let s = s.trim();
    if (1..=most).contains(&s.chars().count()) && !s.chars().any(char::is_control) {
        return Ok(s.into());
    }
    Err(Error::bad(format!("{what} takes one line of up to {most} characters")))
}

pub fn reason(s: &str) -> Result<String> {
    line("The reason", s, 300)
}

impl Offer {
    pub fn stamp(&self) -> Result<String> {
        digest(self)
    }

    pub fn size(&self, name: &str) -> Result<&OfferSize> {
        self.sizes.iter().find(|s| s.name == name).ok_or_else(|| Error::bad("That card does not have that size"))
    }

    /// The day has to be from tomorrow to the longest time of the card, counted from today.
    pub fn check_day(&self, until: Day, now: u64) -> Result<()> {
        let today = Zone::named(&self.zone).map_err(Error::conflict)?.day(now).ok_or_else(|| Error::conflict("The clock of this node is wrong"))?;
        let last = today.plus(self.days).ok_or_else(|| Error::bad("That day is too far"))?;
        if until <= today || until > last {
            return Err(Error::bad(format!("Choose a day after today and up to {}", last.words())));
        }
        Ok(())
    }
}

impl Asked {
    /// Why it cannot be decided any more, without writing it.
    fn lapsed(&self, now: u64) -> Option<String> {
        (self.now == Stage::Waiting && now >= self.asked.saturating_add(PATIENCE)).then(|| "Nobody decided in 7 days".into())
    }

    fn ends(&self) -> bool {
        !matches!(self.now, Stage::Waiting | Stage::Making { .. })
    }
}

fn settled(all: &mut Requests, now: u64) {
    for r in all.values_mut() {
        if let Some(why) = r.lapsed(now) {
            r.now = Stage::Lapsed { at: now, why };
        }
    }
    while all.len() > MOST_KEPT {
        let Some(oldest) = all.iter().filter(|(_, r)| r.ends()).min_by_key(|(_, r)| r.asked).map(|(id, _)| id.clone()) else { return };
        all.remove(&oldest);
    }
}

impl Manager {
    // ---- The catalogue ----

    pub fn offers(&self) -> Result<Offers> {
        read(&self.data.join(CATALOGUE))
    }

    pub fn offered(&self, id: &str) -> Result<Offer> {
        self.offers()?.remove(id).ok_or_else(|| Error::not_found("That card is not in the catalogue"))
    }

    fn stamp_of(vm: &Vm) -> Result<String> {
        // Its words and where its disks are change nothing of what is given.
        let settings = Settings { name: String::new(), note: String::new(), tags: vec![], autostart: None, ..vm.settings.clone() };
        let disks: Vec<(usize, u64)> = vm.disks.iter().enumerate().map(|(i, d)| (vm.number(i), d.size_gib)).collect();
        digest(&(settings, disks, &vm.guest))
    }

    /// The template of a card, if it is still the one that the administrator chose.
    pub fn original(&self, o: &Offer) -> Result<Vm> {
        let vm = self.entries().into_iter().map(|e| e.vm()).find(|v| v.identity.as_ref() == Some(&o.template.uid));
        let why = match &vm {
            None => "its template is not here any more",
            Some(v) if !v.template => "what it copied is not a template now",
            Some(v) if v.isolated.is_some() => "its template has its cards taken away",
            Some(v) if Self::stamp_of(v)? != o.template.stamp => "its template was changed",
            Some(v) => return Ok(v.clone()),
        };
        Err(Error::conflict(format!("The card “{}” gives nothing now: {why}. An administrator has to look at it and save it again", o.name)))
    }

    /// The GiB of the disks of what a card gives.
    pub fn offer_disk(&self, o: &Offer) -> Result<u64> {
        Ok(self.original(o)?.disks.iter().fold(0, |n, d| n.saturating_add(d.size_gib)))
    }

    /// Whether it can be made at all, before anybody waits for it.
    pub fn check_offered(&self, o: &Offer, size: &OfferSize, name: &str, key: bool) -> Result<()> {
        let vm = self.original(o)?;
        if key && vm.guest.is_none() {
            return Err(Error::bad("This card takes no key: its system asks who comes in in its own way"));
        }
        Settings { name: name.into(), cores: size.cores, memory_mib: size.memory_mib, ..vm.settings }.validate()
    }

    pub(crate) fn identity_of(&self, id: u32) -> Option<String> {
        self.entry(id).ok()?.vm().identity
    }

    pub fn offer_takes_key(&self, o: &Offer) -> bool {
        self.original(o).is_ok_and(|v| v.guest.is_some())
    }

    pub fn offer_template(&self, o: &Offer) -> Value {
        let now = self.entries().into_iter().map(|e| e.vm()).find(|v| v.identity.as_ref() == Some(&o.template.uid));
        json!({ "id": now.as_ref().map_or(o.template.id, |v| v.id), "name": now.map_or_else(|| o.template.name.clone(), |v| v.settings.name) })
    }

    pub fn set_offer(&self, id: &str, n: NewOffer) -> Result<()> {
        if !is_safe_name(id, 40) || id.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(Error::bad("Invalid name of a card: up to 40 lowercase letters, digits, '.', '-' or '_'"));
        }
        let (name, about) = (line("The name of the card", &n.name, 60)?, line("What the card is", &n.about, 200)?);
        Zone::named(&n.zone).map_err(Error::bad)?;
        if !(1..=MOST_DAYS).contains(&n.days) {
            return Err(Error::bad(format!("The longest time goes from 1 to {MOST_DAYS} days")));
        }
        if !(1..=6).contains(&n.sizes.len()) {
            return Err(Error::bad("Write from 1 to 6 sizes"));
        }
        if n.projects.is_empty() || n.projects.len() > 200 {
            return Err(Error::bad("Choose at least one project"));
        }
        for (tag, p) in &n.projects {
            if !is_tag(tag) || [&p.network, &p.location].into_iter().flatten().any(|n| !is_safe_name(n, 64)) {
                return Err(Error::bad("That name is not valid"));
            }
        }
        let e = self.entry(n.template)?;
        let uid = self.identify(&e).ok_or_else(|| Error::conflict("Something else is being done with that template: try again when it ends"))?;
        let vm = e.vm();
        if !vm.template {
            return Err(Error::conflict("Choose a template: turn the machine into one first"));
        }
        if vm.guest.as_ref().is_some_and(|g| g.network != crate::seed::Address::Dhcp) {
            return Err(Error::conflict("That template has a fixed network address, and every machine made from it would have the same"));
        }
        let mut seen = BTreeSet::new();
        for s in &n.sizes {
            line("The name of a size", &s.name, 30)?;
            if !seen.insert(&s.name) {
                return Err(Error::bad("Two sizes have the same name"));
            }
            Settings { cores: s.cores, memory_mib: s.memory_mib, ..vm.settings.clone() }.validate()?;
        }
        let template = Original { uid, id: vm.id, stamp: Self::stamp_of(&vm)?, name: vm.settings.name };
        let new = Offer { name, about, template, sizes: n.sizes, days: n.days, zone: n.zone, projects: n.projects };
        self.change_offers(|all| {
            all.insert(id.into(), new);
            if all.len() > MOST_OFFERS { Err(Error::conflict(format!("At most {MOST_OFFERS} cards"))) } else { Ok(()) }
        })
    }

    pub fn remove_offer(&self, id: &str) -> Result<()> {
        self.change_offers(|all| all.remove(id).map(drop).ok_or_else(|| Error::not_found("That card is not in the catalogue")))
    }

    fn change_offers(&self, f: impl FnOnce(&mut Offers) -> Result<()>) -> Result<()> {
        let one = self.desk.turn.lock().unwrap();
        let mut all = self.offers()?;
        f(&mut all)?;
        write_atomic(&self.data.join(CATALOGUE), &serde_json::to_vec_pretty(&all)?)?;
        drop(one);
        // Whoever asked for what a card said before knows it now, and not when somebody tries to approve it.
        let old = |r: &Asked| r.now == Stage::Waiting && matches!(&r.what, Wanted::Machine { offer, stamp, .. } if all.get(offer).is_none_or(|o| o.stamp().is_ok_and(|s| s != *stamp)));
        let now = now();
        if self.requests(now).is_ok_and(|r| r.values().any(old)) {
            self.change_requests(now, |all| {
                all.values_mut().filter(|r| old(r)).for_each(|r| r.now = Stage::Lapsed { at: now, why: OTHER_CARD.into() });
                Ok(())
            })?;
        }
        Ok(())
    }

    // ---- What was asked for ----

    pub fn requests(&self, now: u64) -> Result<Requests> {
        let mut all: Requests = read(&self.data.join(REQUESTS))?;
        settled(&mut all, now);
        Ok(all)
    }

    fn change_requests<T>(&self, now: u64, f: impl FnOnce(&mut Requests) -> Result<T>) -> Result<T> {
        let _one = self.desk.turn.lock().unwrap();
        let mut all = self.requests(now)?;
        let out = f(&mut all)?;
        write_atomic(&self.data.join(REQUESTS), &serde_json::to_vec_pretty(&all)?)?;
        Ok(out)
    }

    pub fn add_request(&self, by: &str, project: &str, what: Wanted, why: &str, now: u64) -> Result<String> {
        let why = line("What it is for", why, 300)?;
        if let Wanted::Machine { key: Some(k), .. } = &what {
            crate::seed::check_key(k)?;
        }
        let id = crate::auth::random_hex(8)?;
        self.change_requests(now, |all| {
            let mine = || all.values().filter(|r| r.by == by && r.now == Stage::Waiting);
            if mine().count() >= MOST_WAITING {
                return Err(Error::conflict(format!("You already have {MOST_WAITING} requests waiting")));
            }
            if let Wanted::Longer { uid, .. } = &what
                && all.values().any(|r| !r.ends() && matches!(&r.what, Wanted::Longer { uid: u, .. } if u == uid))
            {
                return Err(Error::conflict("Somebody already asked to keep this machine longer, and it is waiting"));
            }
            all.insert(id.clone(), Asked { by: by.into(), project: project.into(), what, why, asked: now, now: Stage::Waiting });
            settled(all, now);
            Ok(())
        })?;
        Ok(id)
    }

    /// From now on it is being made, and nobody else makes it. `until` is an earlier day than the one asked for.
    pub fn take_request(&self, id: &str, by: Option<&str>, until: Option<Day>, now: u64) -> Result<Asked> {
        self.change_requests(now, |all| {
            let r = all.get_mut(id).ok_or_else(|| Error::not_found("That request does not exist"))?;
            if r.now != Stage::Waiting {
                return Err(Error::conflict("That request is not waiting any more: look at how it is now"));
            }
            let (Wanted::Machine { until: day, .. } | Wanted::Longer { until: day, .. }) = &mut r.what;
            if let Some(u) = until {
                if u > *day {
                    return Err(Error::bad("Approve it until the day that was asked for, or an earlier one"));
                }
                *day = u;
            }
            r.now = Stage::Making { at: now, by: by.map(Into::into) };
            Ok(r.clone())
        })
    }

    /// How it went. It is written even if the request was taken away meanwhile.
    pub fn end_request(&self, id: &str, made: std::result::Result<(u32, String), String>, now: u64) -> Result<()> {
        self.change_requests(now, |all| {
            if let Some(r) = all.get_mut(id)
                && let Stage::Making { by, .. } = &r.now
            {
                let by = by.clone();
                r.now = match made {
                    Ok((id, uid)) => Stage::Done { at: now, by, id, uid },
                    Err(why) => Stage::Failed { at: now, by, why },
                };
            }
            Ok(())
        })
    }

    pub fn refuse_request(&self, id: &str, by: &str, why: &str, now: u64) -> Result<()> {
        let why = reason(why)?;
        self.close_request(id, Stage::Refused { at: now, by: by.into(), why }, now)
    }

    pub fn lapse_request(&self, id: &str, why: &str, now: u64) -> Result<()> {
        self.close_request(id, Stage::Lapsed { at: now, why: why.into() }, now)
    }

    fn close_request(&self, id: &str, to: Stage, now: u64) -> Result<()> {
        self.change_requests(now, |all| match all.get_mut(id) {
            None => Err(Error::not_found("That request does not exist")),
            Some(r) if r.now == Stage::Waiting => {
                r.now = to;
                Ok(())
            }
            Some(_) => Err(Error::conflict("That request is not waiting any more: look at how it is now")),
        })
    }

    /// Whoever asked does not want it any more.
    pub fn withdraw_request(&self, id: &str, by: &str, now: u64) -> Result<()> {
        self.change_requests(now, |all| match all.get(id).filter(|r| r.by == by) {
            None => Err(Error::not_found("That request does not exist")),
            Some(r) if r.now == Stage::Waiting => Ok(_ = all.remove(id)),
            Some(_) => Err(Error::conflict("That request is not waiting any more: look at how it is now")),
        })
    }

    /// Their name may be of somebody else tomorrow, who asked for nothing.
    pub(super) fn forget_asker(&self, name: &str) -> Result<()> {
        let text = std::fs::read(self.data.join(REQUESTS)).unwrap_or_default();
        // One that cannot be read only holds this up if it names them.
        if !String::from_utf8_lossy(&text).contains(&serde_json::to_string(name)?) {
            return Ok(());
        }
        let now = now();
        self.change_requests(now, |all| {
            for r in all.values_mut().filter(|r| r.by == name) {
                r.by = String::new();
                if r.now == Stage::Waiting {
                    r.now = Stage::Lapsed { at: now, why: "Whoever asked for it is not a user any more".into() };
                }
            }
            Ok(())
        })
    }

    /// What was being made when the server ended.
    pub fn tell_lost_requests(&self) -> Result<()> {
        if !self.data.join(REQUESTS).exists() {
            return Ok(());
        }
        let now = now();
        self.change_requests(now, |all| {
            for r in all.values_mut() {
                if let Stage::Making { by, .. } = &r.now {
                    let why = "Oxhive ended in the middle of it, and it is not repeated: an administrator has to look at whether the machine was made".into();
                    r.now = Stage::Failed { at: now, by: by.clone(), why };
                }
            }
            Ok(())
        })
    }

    /// Makes what a card gives. Nothing of the settings comes from whoever asks but the name and their key.
    pub async fn make_offered(self: &Arc<Self>, o: &Offer, project: &str, size: &OfferSize, name: &str, key: Option<&str>) -> Result<u32> {
        let place = o.projects.get(project).ok_or_else(|| Error::conflict("That card is not for that project any more"))?;
        let _one = self.desk.making.lock().await;
        let template = self.original(o)?;
        let new = NewClone { id: None, name: name.into(), linked: true, guest: None, locations: vec![place.location.clone(); template.disks.len()] };
        self.clone_changed(template.id, new, |vm| {
            // It may have been changed while this waited for it.
            if vm.identity.as_ref() != Some(&o.template.uid) || Self::stamp_of(&Vm { settings: self.entry(template.id)?.vm().settings, ..vm.clone() })? != o.template.stamp {
                return Err(Error::conflict("The template of that card was changed meanwhile"));
            }
            let s = &mut vm.settings;
            (s.cores, s.memory_mib, s.tags) = (size.cores, size.memory_mib, vec![project.into()]);
            // They would be of whoever wrote the template, and not of the project.
            (s.folders, s.resources, s.autostart, s.give_back) = (None, None, None, None);
            // A new card, with every protection.
            s.networks = place.network.iter().map(|n| serde_json::from_value(json!({ "mode": "named", "network": n }))).collect::<serde_json::Result<_>>()?;
            s.number_cards(&[]);
            if let Some(k) = key {
                let g = vm.guest.as_mut().ok_or_else(|| Error::conflict("The template of that card has no initial configuration, so it cannot take a key"))?;
                g.let_in(k)?;
            }
            Ok(true)
        }).await.map(|(id, _)| id)
    }
}
