//! The hardware address (MAC) that somebody chooses for a network card, instead of the one that Oxhive gives.
//!
//! What the network of a node lets a card do does not depend on it, but it is how a switch, a DHCP server, a license and the
//! groups of a network between nodes know a machine. So it takes whoever may administer the node, and it is never one that
//! another card has, nor one that would bring what somebody allowed to another machine.

use super::*;
use crate::access::{Permission::VmConfigure, What};
use crate::model::{Card, CardMac};
use crate::shared::mac_of;

pub(super) const ONLY_WHO: &str = "Only an administrator of the whole node can choose the hardware address of a card";

/// Those that the network module gives to what it puts in each network: its router and its services.
const OF_NETWORKS: [&str; 4] = ["02:6f:78:", "02:6f:79:", "02:6f:7a:", "02:6f:7b:"];

/// The cards of a machine before a change.
pub(super) struct Before<'a> {
    /// The ones that it has.
    pub now: &'a [Card],
    /// The ones that somebody who changes it sees: those that wait for its next start, if there are.
    pub seen: &'a [Card],
    /// Its system has the first ones now, and what changes waits.
    pub on: bool,
}

fn of_slot(l: &[Card], slot: Option<u8>) -> Option<&Card> {
    l.iter().find(|c| c.slot == slot)
}

/// Connected to the same thing, with other rules or not.
fn same_place(a: &Card, b: &Card) -> bool {
    a.network.describe() == b.network.describe()
}

fn chosen(c: &Card) -> bool {
    c.mac.as_ref().is_some_and(CardMac::is_chosen)
}

pub(super) fn may_choose() -> Result<()> {
    door::also(VmConfigure, What::Node).map_err(|e| Error { message: ONLY_WHO.into(), ..e })
}

/// Of the node itself: whoever had one of these on its bridge would take what is for the node.
fn of_the_node(at: &Path) -> Vec<(String, String)> {
    let all = std::fs::read_dir(at).into_iter().flatten().flatten();
    let own = all.filter(|e| ["device", "bridge", "bonding"].iter().any(|kind| e.path().join(kind).exists()));
    own.filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path().join("address")).ok()?.trim().to_ascii_lowercase()))).collect()
}

impl Manager {
    /// Held from before looking until it is written down: two that choose the same one at once do not both get it.
    pub(super) fn hold_addresses(&self) -> std::sync::MutexGuard<'_, ()> {
        self.addresses.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Gives each of `cards`, already numbered, its address: the one that is asked for, or the one that it had.
    pub(super) fn settle_addresses(&self, vm: &Vm, before: &Before, cards: &mut [Card]) -> Result<()> {
        let of = vm.address_of.unwrap_or(vm.id);
        let asked: Vec<_> = cards.iter_mut().map(|c| c.hardware_address.take()).collect();
        for c in cards.iter_mut() {
            let (now, Some(seen)) = (of_slot(before.now, c.slot), of_slot(before.seen, c.slot)) else { continue };
            // One that Oxhive gave because the card was going to another network goes away with that change.
            let undone = !chosen(seen) && now.is_some_and(|n| same_place(n, c) && !same_place(seen, c));
            if !undone {
                c.mac = seen.mac.clone();
            }
        }
        self.give_macs(vm, cards, before.now);
        let mut others = None;
        let mut picked = vec![false; cards.len()];
        for (i, a) in asked.iter().enumerate().filter_map(|(i, a)| Some((i, a.as_ref()?))) {
            let c = &mut cards[i];
            let now = of_slot(before.now, c.slot).filter(|n| same_place(n, c));
            if a.is_empty() {
                match now.filter(|n| !chosen(n)) {
                    // It is the one that it has, or a new card, which nobody chose anything for.
                    Some(n) => c.mac = n.mac.clone(),
                    None if !chosen(c) => {}
                    None => {
                        may_choose()?;
                        c.mac = None;
                        self.give_macs(vm, std::slice::from_mut(c), &[]);
                    }
                }
                continue;
            }
            let a = mac_of(a).ok_or_else(|| Error::bad("Invalid address of a network card"))?;
            if let Some(n) = now.filter(|n| vm.mac(n) == a) {
                c.mac = n.mac.clone();
                continue;
            }
            // It was already waiting for the next start.
            if vm.mac(c) == a && of_slot(before.seen, c.slot).is_some_and(|s| vm.mac(s) == a && same_place(s, c)) {
                continue;
            }
            may_choose()?;
            if others.is_none() {
                others = Some(self.addresses_of_others(vm)?);
            }
            self.require_free_address(&a, others.as_ref())?;
            c.mac = Some(CardMac { of, address: a });
            picked[i] = true;
        }
        // No two of the same machine have the same one. A new card, which nobody chose it for, gets another.
        let twice = |cards: &[Card], i: usize| {
            let (mine, slot) = (vm.mac(&cards[i]), cards[i].slot);
            (0..cards.len()).any(|j| j != i && vm.mac(&cards[j]) == mine) || before.on && before.now.iter().any(|n| n.slot != slot && vm.mac(n) == mine)
        };
        for i in 0..cards.len() {
            let new = of_slot(before.now, cards[i].slot).or(of_slot(before.seen, cards[i].slot)).is_none();
            if new && !picked[i] && twice(cards, i) {
                cards[i].mac = CardMac::random(of);
            }
        }
        if let Some(i) = (0..cards.len()).find(|i| picked[*i] && twice(cards, *i)) {
            let until = if before.on { ", or has it until it is switched off" } else { "" };
            return Err(Error::conflict(format!("Another card of this machine has the address {}{until}", vm.mac(&cards[i]))));
        }
        // One chosen where no group goes by it does not enter one when the card is moved.
        for c in cards.iter().filter(|c| chosen(c)) {
            if ![before.now, before.seen].iter().any(|l| of_slot(l, c.slot).is_some_and(|b| same_place(b, c) && vm.mac(b) == vm.mac(c))) {
                self.require_new_between_nodes(&vm.mac(c), &c.network)?;
            }
        }
        Ok(())
    }

    /// With the name of whose each one is.
    fn addresses_of_others(&self, vm: &Vm) -> Result<BTreeMap<String, String>> {
        let unknown = || Error::conflict("Not all the machines and containers of this node can be read now, so it is not known which addresses they have. The address of a card can be changed once they are");
        if !self.lost.is_empty() || self.entries().iter().any(|e| e.unread().is_some()) {
            return Err(unknown());
        }
        let mut all: BTreeMap<String, String> = self.box_macs().ok_or_else(unknown)?.into_iter().map(|m| (m.to_ascii_lowercase(), "A container of this node".into())).collect();
        for o in self.entries().into_iter().map(|e| e.vm()).chain(self.arriving()).filter(|o| o.id != vm.id) {
            all.extend(o.all_cards().map(|c| (o.mac(c), format!("Machine {}", o.id))));
        }
        all.extend(of_the_node(Path::new("/sys/class/net")).into_iter().map(|(name, mac)| (mac, format!("{name}, which is of the node itself,"))));
        Ok(all)
    }

    fn require_free_address(&self, a: &str, others: Option<&BTreeMap<String, String>>) -> Result<()> {
        if OF_NETWORKS.iter().any(|p| a.starts_with(p)) {
            return Err(Error::bad(format!("The address {a} is one of those that Oxhive gives to the routers of its networks: choose another")));
        }
        if let Some(who) = others.and_then(|o| o.get(a)) {
            return Err(Error::conflict(format!("{who} has the address {a} already: two with the same one would take each other's traffic")));
        }
        match self.known_between_nodes(a, None) {
            Some(why) => Err(Error::conflict(why)),
            None => Ok(()),
        }
    }

    fn require_new_between_nodes(&self, a: &str, network: &Network) -> Result<()> {
        let Network::Named { network, .. } = network else { return Ok(()) };
        match self.known_between_nodes(a, Some(network)) {
            Some(why) => Err(Error::conflict(why)),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
