//! Cards on a bridge that somebody made in the node, outside Oxhive.
//!
//! The program that runs the machines has no permission over the network, so their interfaces are made here.
//! The bridge is of whoever made it: it is never made, changed nor deleted, and nothing of these cards is
//! written down. Each time come all those that there are, and what is not among them is taken away.

use crate::connections::{Connections, Part};
use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::host::Host;
use crate::manage::Limits;
use crate::model::{BRIDGE, Mac, OUTSIDE, fnv, is_safe_name};
use serde::{Deserialize, Serialize};

const MOST: usize = 4096;

/// Those of the machines that run or are about to.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct All {
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub vm: u32,
    pub mac: Mac,
    pub bridge: String,
    /// At most, at once. Without it, the usual.
    #[serde(default)]
    pub connections: Option<u32>,
}

impl Card {
    /// The interface that the machine opens.
    pub fn tap(&self) -> String {
        format!("{OUTSIDE}{:012x}", self.number())
    }

    fn number(&self) -> u64 {
        fnv(&[&self.vm.to_string(), &self.mac.to_string(), &self.bridge]) >> 16
    }

    /// A bridge without an address of its own takes the lowest one of what is joined to it. This is above any
    /// other, so that the one of the owner stays as it was.
    pub fn address(&self) -> String {
        let b = self.number().to_be_bytes();
        format!("fe:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", b[3], b[4], b[5], b[6], b[7])
    }
}

#[derive(Debug, Serialize)]
pub struct Reply {
    pub cards: Vec<Joined>,
    /// Interfaces that nobody asked for but some program still has open.
    pub left: usize,
}

#[derive(Debug, Serialize)]
pub struct Joined {
    pub vm: u32,
    pub mac: Mac,
    pub tap: Option<String>,
    pub mtu: u32,
    pub error: Option<String>,
    /// Absent if they are not followed here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<Connections>,
}

/// The MTU of each card, or why it has no interface, and how many were left because they are in use.
pub type Settled = (Vec<std::result::Result<u32, String>>, usize);

fn refused(c: &Card, limits: &Limits) -> Option<String> {
    if !is_safe_name(&c.bridge, 15) {
        return Some("that is not the name of a bridge".into());
    }
    if c.bridge.starts_with(BRIDGE) {
        return Some("it is one that Oxhive made for a network. Choose the network instead".into());
    }
    let not = limits.uplinks.as_ref().is_some_and(|l| !l.contains(&c.bridge));
    not.then(|| "whoever manages the node has not allowed it with `oxhive-net serve --uplinks`".into())
}

impl<H: Host> Engine<H> {
    pub fn outside(&self, all: &All, limits: &Limits) -> Result<Reply> {
        if all.cards.len() > MOST {
            return Err(Error::invalid(format!("At most {MOST} cards")));
        }
        let _lock = self.lock()?;
        let (good, bad): (Vec<_>, Vec<_>) = all.cards.iter().cloned().map(|c| (refused(&c, limits), c)).partition(|(no, _)| no.is_none());
        let good: Vec<Card> = good.into_iter().map(|(_, c)| c).collect();
        let (done, left) = self.host.outside(&good, limits.owner)?;
        let mut cards: Vec<_> = good.iter().zip(done).map(|(c, r)| {
            let (tap, mtu, error) = match r {
                Ok(mtu) => (Some(c.tap()), mtu, None),
                Err(e) => (None, 0, Some(e)),
            };
            Joined { vm: c.vm, mac: c.mac, tap, mtu, error, connections: None }
        }).collect();
        let there: Vec<_> = cards.iter().zip(&good).filter_map(|(j, c)| Some((j.tap.clone()?, c.connections))).collect();
        let counted = self.count(Part::Outside, &there);
        for j in &mut cards {
            j.connections = j.tap.as_ref().and_then(|t| counted.get(t).cloned());
        }
        cards.extend(bad.into_iter().map(|(no, c)| Joined { vm: c.vm, mac: c.mac, tap: None, mtu: 0, error: no, connections: None }));
        Ok(Reply { cards, left })
    }
}

pub(crate) const MISSING: &str = "there is no bridge with that name on this node";

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use crate::host::linux::{exec, ipv6};
    use crate::plan::ALIAS;
    use std::path::Path;

    fn read(link: &str, what: &str) -> Option<String> {
        std::fs::read_to_string(Path::new("/sys/class/net").join(link).join(what)).ok().map(|s| s.trim().to_string())
    }

    fn exists(link: &str) -> bool {
        Path::new("/sys/class/net").join(link).exists()
    }

    fn in_use(tap: &str) -> bool {
        read(tap, "carrier").as_deref() == Some("1")
    }

    fn remove(tap: &str) -> Result<String> {
        exec("ip", &["link", "del", "dev", tap], "")
    }

    pub fn settle(want: &[Card], owner: u32) -> Result<Settled> {
        let names: Vec<_> = want.iter().map(Card::tap).collect();
        let all = std::fs::read_dir("/sys/class/net")?.flatten().filter_map(|e| e.file_name().into_string().ok());
        let ours = all.filter(|n| n.starts_with(OUTSIDE) && read(n, "ifalias").as_deref() == Some(ALIAS));
        // One that is open is of a machine that is ending, or that is not known at this moment.
        let left = ours.filter(|n| !names.contains(n)).filter(|n| in_use(n) || remove(n).is_err()).count();
        Ok((want.iter().zip(&names).map(|(c, tap)| one(c, tap, owner)).collect(), left))
    }

    fn one(c: &Card, tap: &str, owner: u32) -> std::result::Result<u32, String> {
        let bridge = &c.bridge;
        let there = exists(tap);
        if there && read(tap, "ifalias").as_deref() != Some(ALIAS) {
            return Err(format!("there is already an interface {tap}, which Oxhive did not make"));
        }
        if !Path::new("/sys/class/net").join(bridge).join("bridge").exists() {
            // A machine that runs is not disturbed because its bridge is gone.
            return if there && in_use(tap) { Ok(mtu(tap)) } else { Err(MISSING.into()) };
        }
        let done = (|| {
            if !there {
                // With the MTU of the bridge before it is joined, because the bridge takes the smallest.
                let (address, mtu) = (c.address(), mtu(bridge));
                exec("ip", &["-batch", "-"], &format!("tuntap add dev {tap} mode tap user {owner}\nlink set dev {tap} alias {ALIAS}\nlink set dev {tap} address {address} mtu {mtu}\n"))?;
                ipv6(tap, false)?;
            }
            // Also if the bridge was made again meanwhile. Where somebody else put it, it stays.
            if !exists(&format!("{tap}/master")) {
                exec("ip", &["-batch", "-"], &format!("link set dev {tap} master {bridge}\nlink set dev {tap} up\n"))?;
            }
            Ok::<_, Error>(mtu(tap))
        })();
        done.map_err(|e| {
            if !there && read(tap, "ifalias").as_deref() == Some(ALIAS) {
                let _ = remove(tap);
            }
            e.to_string()
        })
    }

    fn mtu(link: &str) -> u32 {
        read(link, "mtu").and_then(|m| m.parse().ok()).unwrap_or(1500)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_card_has_an_interface_that_changes_nothing_of_the_bridge() {
        let card = |vm, bridge: &str| Card { vm, mac: "52:54:00:00:00:64".parse().unwrap(), bridge: bridge.into(), connections: None };
        let all = [card(100, "br0"), card(101, "br0"), card(100, "br1")].map(|c| c.tap());
        assert!(all.iter().all(|t| t.len() == 15 && t.starts_with("oxe")), "{all:?}");
        assert!(all[0] != all[1] && all[0] != all[2]);
        assert!(card(100, "br0").address().starts_with("fe:") && card(100, "br0").address().parse::<Mac>().is_ok());
    }

    #[test]
    fn a_bridge_of_oxhive_or_one_that_is_not_allowed_is_refused() {
        let no = |bridge: &str, only: Option<&str>| {
            let limits = Limits { uplinks: only.map(|o| [o.to_string()].into()), ..Limits::default() };
            refused(&Card { vm: 1, mac: "52:54:00:00:00:01".parse().unwrap(), bridge: bridge.into(), connections: None }, &limits)
        };
        assert_eq!(no("br0", None), None);
        assert_eq!(no("br0", Some("br0")), None);
        assert!(no("br0", Some("eno2")).unwrap().contains("--uplinks"));
        assert!(no("oxb-lan", None).unwrap().contains("Choose the network"));
        for bad in ["../x", "", "a b", "br0\nlink", "a-very-long-name-of-a-bridge"] {
            assert!(no(bad, None).is_some(), "{bad:?}");
        }
    }
}
