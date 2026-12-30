//! What is chosen before a machine comes: its networks, and whether there is room for it and for the others that were asked for.

use super::super::backup::Busy;
use super::super::import::{card_for, same_drive};
use super::super::*;
use super::{AT_ONCE, Coming, Detail, KEEP_FREE, Origin, told};
use crate::model::{Card, CardMac, MAX_CARDS, Network};
use crate::shared::mac_of;
use std::collections::BTreeSet;

const MOST_AT_ONCE: usize = 200;

/// A network card of the machine there, and where it goes here.
#[derive(Clone, Debug, Deserialize)]
pub struct NewCard {
    /// Which of its cards, in the order in which it shows them, from 0.
    pub card: usize,
    /// With the hardware address (MAC) that it has there.
    #[serde(default)]
    pub keep_address: bool,
    #[serde(flatten)]
    pub network: Network,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    pub machines: Vec<AskedOne>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskedOne {
    pub machine: String,
    /// Images already in this node, if its disks come from them.
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub locations: Vec<Option<String>>,
    /// If it starts while its disks arrive.
    #[serde(default)]
    pub start: bool,
}

/// How much goes to each location. None is the data folder.
#[derive(Clone, Default)]
pub(super) struct Needs {
    disks: Vec<(Option<String>, u64)>,
    /// If it has more written later, its disks may take up to this.
    most: u64,
    /// What it takes in the data folder until its disks are made.
    meanwhile: u64,
}

fn is_taken(address: &str) -> Error {
    Error::conflict(format!("Another machine of this node, or one that is on its way, has the address {address}: let that card have a new one"))
}

/// What is promised to one that is on its way.
pub(super) struct OnItsWay {
    needs: Needs,
    addresses: Vec<String>,
    busy: Arc<Busy>,
}

impl Detail {
    /// The cards that it gets here. If nobody says it, all of them, each with NAT and another address.
    pub(super) fn cards_here(&self, chosen: Option<Vec<NewCard>>) -> Result<Vec<Card>> {
        let all = || (0..self.cards.len().min(MAX_CARDS)).map(|card| NewCard { card, keep_address: false, network: Network::default() }).collect();
        let chosen = chosen.unwrap_or_else(all);
        if chosen.len() > MAX_CARDS {
            return Err(Error::bad(format!("At most {MAX_CARDS} network cards")));
        }
        let mut seen = BTreeSet::new();
        chosen.into_iter().enumerate().map(|(i, c)| {
            let (_, there) = self.cards.get(c.card).ok_or_else(|| Error::bad("That machine does not have so many network cards"))?;
            if !seen.insert(c.card) {
                return Err(Error::bad("One of its network cards was chosen twice"));
            }
            let mac = if c.keep_address {
                let address = there.address.as_deref().and_then(mac_of).ok_or_else(|| Error::bad("One of its network cards has no hardware address that can be kept: let it have a new one"))?;
                Some(CardMac { of: CardMac::KEPT, address })
            } else {
                None
            };
            Ok(Card { slot: Some(i as u8), mac, hardware_address: None, seat: None, model: there.model.as_deref().and_then(card_for), network: c.network })
        }).collect()
    }

    fn size(&self) -> u64 {
        self.disks.iter().filter_map(|d| d.size).fold(0, u64::saturating_add)
    }

    /// What is written there, if it says it, and never more than its disks have.
    fn written(&self) -> u64 {
        self.used.unwrap_or(u64::MAX).min(self.size())
    }
}

impl Manager {
    /// Networks that this node has, and addresses that nobody else has here nor on its way. `own`: the one that they are for.
    pub(super) async fn check_cards(&self, cards: &[Card], own: &Held) -> Result<()> {
        let mut taken: BTreeSet<String> = self.entries().iter().flat_map(|e| { let vm = e.vm(); vm.all_cards().map(|c| vm.mac(c)).collect::<Vec<_>>() }).collect();
        taken.extend(self.origins.held.lock().unwrap().iter().filter(|(n, _)| **n != own.1).flat_map(|(_, h)| h.addresses.clone()));
        for c in cards.iter().filter_map(|c| c.mac.as_ref()) {
            if !taken.insert(c.address.clone()) {
                return Err(is_taken(&c.address));
            }
        }
        self.require_known_networks(cards).await
    }

    fn needs_of(&self, d: &Detail, asked: &AskedOne) -> Result<Needs> {
        storage::check_choice(&asked.locations, d.disks.len())?;
        let (size, written) = (d.size(), d.written());
        let given = !asked.images.is_empty();
        let mut disks = vec![];
        for (i, disk) in d.disks.iter().enumerate() {
            let own = disk.size.unwrap_or(0);
            let bytes = match asked.images.get(i) {
                Some(image) => storage::allocated(&self.image(image)?)?.min(own),
                // What it has written is known of all its disks together.
                None if size > 0 => (u128::from(own) * u128::from(written) / u128::from(size)) as u64,
                None => 0,
            };
            disks.push((storage::choice(&asked.locations, i).cloned().flatten(), bytes));
        }
        Ok(Needs { disks, most: size, meanwhile: if given || asked.start { 0 } else { written } })
    }

    /// Each drive with what has to fit there, counting those that are on their way.
    async fn places(&self, wanted: &[Needs], but: Option<u64>) -> Result<Vec<Value>> {
        let mut all: Vec<_> = wanted.iter().flat_map(|n| n.disks.clone()).collect();
        let mut meanwhile: Vec<u64> = wanted.iter().map(|n| n.meanwhile).filter(|n| *n > 0).collect();
        meanwhile.sort_unstable_by(|a, b| b.cmp(a));
        // They wait for their turn, so only the first ones are there at once.
        if let Some(more) = meanwhile.into_iter().take(AT_ONCE).reduce(u64::saturating_add) {
            all.push((None, more));
        }
        all.extend(self.origins.held.lock().unwrap().iter().filter(|(n, _)| Some(**n) != but).flat_map(|(_, OnItsWay { needs, busy, .. })| {
            let (done, total) = (busy.done.load(Ordering::Relaxed), busy.total.load(Ordering::Relaxed));
            // What has arrived takes its place already.
            let left = if total > 0 { 1. - (done as f64 / total as f64).min(1.) } else { 1. };
            needs.disks.iter().map(move |(l, n)| (l.clone(), (*n as f64 * left) as u64)).collect::<Vec<_>>()
        }));
        let mut out: Vec<(PathBuf, String, u64, u64)> = vec![];
        for (location, bytes) in all {
            let site = self.storage.site(location.as_deref())?;
            // Two locations may be in the same drive.
            if let Some(p) = out.iter_mut().find(|p| p.0 == site.root() || same_drive(&p.0, site.root())) {
                p.2 = p.2.saturating_add(bytes);
                continue;
            }
            out.push((site.root().to_path_buf(), site.words(), bytes, self.free_in(&site).await?));
        }
        Ok(out.into_iter().map(|(_, name, needs, free)| json!({ "place": name, "needs": needs, "free": free, "fits": needs.saturating_add(KEEP_FREE) <= free })).collect())
    }

    /// Whether there is room for all of them, before any of them comes.
    pub async fn origin_room(&self, id: &str, user: &str, asked: Asked) -> Result<Value> {
        let o = self.origin(id, user)?;
        if asked.machines.is_empty() || asked.machines.len() > MOST_AT_ONCE {
            return Err(Error::bad(format!("Choose from 1 to {MOST_AT_ONCE} machines")));
        }
        let mut needs = vec![];
        let mut listed = false;
        for a in &asked.machines {
            let (f, d) = o.detail(&a.machine, std::mem::replace(&mut listed, true)).await?;
            o.require_can(&d, a).map_err(|e| Error { message: format!("{}: {}", f.name, e.message), ..e })?;
            needs.push(self.needs_of(&d, a)?);
        }
        let places = self.places(&needs, None).await?;
        let most = needs.iter().map(|n| n.most).fold(0, u64::saturating_add);
        Ok(json!({ "fits": places.iter().all(|p| p["fits"] == true), "places": places, "most": most, "at_once": AT_ONCE }))
    }

    /// Keeps its room and the addresses of its cards while it comes, or says why it cannot.
    pub(super) async fn hold_room(self: &Arc<Self>, d: &Detail, asked: &AskedOne, cards: &[Card], coming: &Coming) -> Result<Held> {
        let needs = self.needs_of(d, asked)?;
        // Before looking, so that two that arrive at once count each other.
        let held = Held(Arc::downgrade(self), self.origins.next.fetch_add(1, Ordering::Relaxed));
        let addresses: Vec<_> = cards.iter().filter_map(|c| c.mac.as_ref().map(|m| m.address.clone())).collect();
        {
            // At once, so that of two with the same address the first one stays.
            let mut all = self.origins.held.lock().unwrap();
            if let Some(a) = addresses.iter().find(|a| all.values().any(|h| h.addresses.contains(a))) {
                return Err(is_taken(a));
            }
            all.insert(held.1, OnItsWay { needs: needs.clone(), addresses, busy: coming.busy.clone() });
        }
        // One that has just arrived is no longer on its way, and it is already here.
        self.check_cards(cards, &held).await?;
        let gib = |v: &Value| (v.as_u64().unwrap_or(0) as f64 / (1u64 << 30) as f64 * 10.).round() / 10.;
        match self.places(&[needs], Some(held.1)).await?.iter().find(|p| p["fits"] != true) {
            Some(p) => Err(Error::conflict(format!("There is not enough space in {}: it needs {} GiB with the others that are coming, and {} are free. 1 GiB is always left free", p["place"].as_str().unwrap_or_default(), gib(&p["needs"]), gib(&p["free"])))),
            None => Ok(held),
        }
    }
}

pub(super) struct Held(std::sync::Weak<Manager>, u64);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(m) = self.0.upgrade() {
            m.origins.held.lock().unwrap().remove(&self.1);
        }
    }
}

impl Origin {
    /// Until it is its turn, or it is cancelled.
    pub(super) async fn turn(&self, m: &Manager, coming: &Coming) -> Result<tokio::sync::OwnedSemaphorePermit> {
        let turns = m.origins.turns.clone().acquire_owned();
        let cancelled = async {
            while !coming.busy.cancelled() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let turn = tokio::select! {
            t = turns => t.map_err(|_| told(anyhow::anyhow!("this node is ending")))?,
            _ = cancelled => return Err(Error::conflict("Cancelled")),
        };
        coming.waits.store(false, Ordering::Relaxed);
        Ok(turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_address_of_a_card_is_kept() {
        assert_eq!(mac_of("00:50:56:AB:00:01").as_deref(), Some("00:50:56:ab:00:01"));
        assert_eq!(mac_of("00-50-56-ab-00-01").as_deref(), Some("00:50:56:ab:00:01"));
        for bad in ["", "00:50:56:ab:00", "00:50:56:ab:00:01:02", "01:00:5e:00:00:01", "ff:ff:ff:ff:ff:ff", "00:00:00:00:00:00", "00:50:56:ab:0:001", "00:50:56:ab:00:0g", "00:50:56:ab:00:+1", "00:50:56:ab:00:01,x=y"] {
            assert!(mac_of(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn each_card_goes_where_it_was_chosen() {
        let card = |model: &str, address: &str| super::super::Card { model: Some(model.into()), address: Some(address.into()), network: None, port_group: None };
        let d = Detail { cards: vec![(0, card("Vmxnet3", "00:50:56:00:00:01")), (1, card("E1000", "bad"))], ..Default::default() };
        let read = |v: Value| d.cards_here(Some(serde_json::from_value(v).unwrap()));
        let all = d.cards_here(None).unwrap();
        assert!(all.len() == 2 && all.iter().all(|c| c.mac.is_none() && matches!(c.network, Network::User { .. })));
        let two = read(json!([{ "card": 1, "mode": "named", "network": "lan" }, { "card": 0, "keep_address": true, "mode": "bridge", "bridge": "br0" }])).unwrap();
        assert_eq!(two.iter().map(|c| (c.slot, c.model.unwrap().name(), c.mac.as_ref().map(|m| m.address.as_str()))).collect::<Vec<_>>(),
            [(Some(0), crate::model::CardModel::E1000.name(), None), (Some(1), crate::model::CardModel::Vmxnet3.name(), Some("00:50:56:00:00:01"))]);
        for (bad, why) in [(json!([{ "card": 2, "mode": "user" }]), "so many"), (json!([{ "card": 0, "mode": "user" }, { "card": 0, "mode": "user" }]), "twice"), (json!([{ "card": 1, "keep_address": true, "mode": "user" }]), "cannot be kept")] {
            let e = read(bad).unwrap_err().message;
            assert!(e.contains(why) || why == "cannot be kept" && e.contains("no hardware address"), "{e}");
        }
        assert!(read(json!([])).unwrap().is_empty());
        assert!(serde_json::from_value::<Vec<NewCard>>(json!([{ "card": 0, "mode": "user", "seat": 3, "odd": 1 }])).is_err());
    }
}
