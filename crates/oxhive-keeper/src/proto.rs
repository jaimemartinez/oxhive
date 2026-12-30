//! What is asked and answered: one line of JSON each way, and one question per connection.

use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::time::Duration;

pub const SOCKET: &str = "/run/oxhive-keeper/vm.sock";
pub const MAX_QUESTION: u64 = 16 << 10;
pub const MAX_ANSWER: u64 = 4 << 20;
/// Time to confirm what can cut the way to the node, in seconds.
pub const MIN_CONFIRM: u64 = 30;
pub const MAX_CONFIRM: u64 = 900;
/// Time for the others to be reached again, in seconds.
pub const WITHIN: std::ops::RangeInclusive<u64> = 3..=90;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Thing {
    Time,
    Names,
    Ssh,
    Updates,
    Kernel,
    Services,
    Users,
    Firewall,
    Way,
}

pub const THINGS: [Thing; 9] = [Thing::Time, Thing::Names, Thing::Ssh, Thing::Updates, Thing::Kernel, Thing::Services, Thing::Users, Thing::Firewall, Thing::Way];

impl Thing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Names => "names",
            Self::Ssh => "ssh",
            Self::Updates => "updates",
            Self::Kernel => "kernel",
            Self::Services => "services",
            Self::Users => "users",
            Self::Firewall => "firewall",
            Self::Way => "way",
        }
    }
}

/// What a site chooses. The rest is the same everywhere, and nothing here can make a node weaker:
/// there is no way to write that root enters with a password.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Want {
    /// Servers of time. Empty: the ones that there are.
    pub ntp: Vec<String>,
    /// Servers of names. Empty: the ones that there are.
    pub dns: Vec<IpAddr>,
    /// Whether equal memory of different machines is kept once. Null: it is not looked at.
    pub ksm: Option<bool>,
    /// The time zone that somebody chose, as `Europe/Madrid`. Null: nobody yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
}

/// As they are called in the list of the system. Whether it is there, the node knows.
pub fn is_zone(s: &str) -> bool {
    let part = |p: &str| p.starts_with(|c: char| c.is_ascii_alphabetic()) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b));
    s.len() <= 64 && s.split('/').all(part)
}

/// A name that can be looked up, or an address.
pub fn is_host(s: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.len() <= 63 && !p.starts_with('-') && !p.ends_with('-') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    s.parse::<IpAddr>().is_ok() || s.len() <= 253 && s.split('.').all(part) && s.bytes().any(|b| b.is_ascii_alphabetic())
}

impl Want {
    pub fn check(&self) -> std::result::Result<(), String> {
        if self.ntp.len() > 8 || self.dns.len() > 4 {
            return Err("at most 8 servers of time and 4 of names".into());
        }
        if let Some(bad) = self.ntp.iter().find(|s| !is_host(s)) {
            return Err(format!("{bad:?} is neither a name nor an address"));
        }
        if let Some(bad) = self.dns.iter().find(|a| a.is_unspecified() || a.is_multicast()) {
            return Err(format!("{bad} cannot be a server of names"));
        }
        if let Some(bad) = self.zone.iter().find(|z| !is_zone(z)) {
            return Err(format!("{bad:?} is not the name of a time zone"));
        }
        Ok(())
    }
}

/// Which cards the way to the node goes through: the one of today and the one that comes in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cards {
    pub card: String,
    pub with: String,
    #[serde(default, skip_serializing_if = "Mode::is_backup")]
    pub mode: Mode,
}

/// How the two cards of the way to the node work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// One, and the other waits.
    #[default]
    Backup,
    /// Both at once, as one group with the switch.
    Lacp,
}

impl Mode {
    fn is_backup(&self) -> bool {
        *self == Self::Backup
    }
}

/// A network card of the node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub name: String,
    pub mac: String,
    /// Null while it is off, because then nobody knows.
    pub cable: Option<bool>,
    /// Megabits per second.
    pub speed: Option<u32>,
    /// Why it cannot be the second card of the way to the node.
    pub why_not: Option<String>,
    /// Why it cannot work at once with the card of today, though it can wait for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_lacp: Option<String>,
    /// In a group of LACP: whether the switch works with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined: Option<bool>,
}

/// The way to the node: the network that it is reached through.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Road {
    /// The card, or the group of two.
    pub card: Option<String>,
    pub addresses: Vec<String>,
    /// The two cards, if it is a group. Empty if it is one card.
    pub group: Vec<Card>,
    /// How they work, if it is a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    /// The one of the group that works now, if the other one waits.
    pub active: Option<String>,
    /// The other cards of the node, if it is one card.
    pub others: Vec<Card>,
    /// Why it cannot be changed from here.
    pub why_not: Option<String>,
    /// The group has one card, which goes on speaking LACP with the switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one: Option<One>,
}

/// A group of LACP with one card.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct One {
    /// The switch speaks LACP with it, or it is not known. While it does, the group is not taken away.
    pub heard: bool,
    /// The seconds without an answer when the group was made. Null: nobody measured it.
    pub quiet: Option<u64>,
}

/// Where the node has to be after a change of the way to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Arrival {
    pub link: String,
    /// The card of the group that has to be the one that works.
    pub through: Option<String>,
    /// Both cards have to work with the switch at once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub both: bool,
    pub addresses: Vec<String>,
    pub gateways: Vec<String>,
}

/// One thing that is looked at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// `ssh.password`: the thing and what of it.
    pub id: String,
    pub what: String,
    pub is: String,
    pub should: String,
    /// Null if it could not be known.
    pub good: Option<bool>,
    pub why: String,
    pub notes: Vec<String>,
    /// It can be repaired from here. If not and it is not good, `unfixed` says why.
    pub fix: bool,
    pub unfixed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Step {
    /// A whole file; null is that there is none.
    File { path: String, before: Option<String>, after: Option<String> },
    /// A service: whether it starts with the node, and whether it runs now.
    Unit { unit: String, before: On, after: On },
    /// A value of the kernel, which lasts until the node restarts.
    Value { path: String, before: String, after: String },
    /// The time zone of the node.
    Zone { before: String, after: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct On {
    pub enabled: bool,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verb {
    Reload,
    Restart,
}

/// The exact change. What is accepted is its `sum`, so nobody accepts one that they did not see.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub thing: Thing,
    pub points: Vec<String>,
    pub steps: Vec<Step>,
    /// The services that read those files again.
    pub wake: Vec<(Verb, String)>,
    /// It can cut the way to the node: it undoes itself unless somebody confirms it.
    pub guarded: bool,
    /// What whoever accepts it should know.
    pub warnings: Vec<String>,
    /// Names that have to be found afterwards.
    pub names: Vec<String>,
    /// Only of the way to the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<Arrival>,
    /// The light of the only card goes and comes, and a switch may make it wait before it lets it speak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<Dark>,
    pub sum: String,
}

/// How long a switch makes a card wait, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dark {
    /// The seconds without an answer when the group was made, which was the same for the switch. Null: nobody measured it.
    pub quiet: Option<u64>,
}

impl Change {
    /// For how long it is looked at whether it works before it is put back.
    pub fn patience(&self) -> Duration {
        Duration::from_secs(match self.thing {
            Thing::Way if self.asks() => 70,
            Thing::Way => 20,
            _ => 8,
        })
    }

    /// Whether somebody gives the address. Many switches let a card speak half a minute after it gets light, and
    /// whoever asks waits twice as long each time: at 1, 3, 7, 15, 31 and 63 seconds.
    pub(crate) fn asks(&self) -> bool {
        self.steps.iter().any(|s| matches!(s, Step::File { before, after, .. } if [before, after].into_iter().flatten().any(|t| gives(t))))
    }
}

/// Whether these settings of systemd-networkd ask for the address.
pub fn gives(text: &str) -> bool {
    text.lines().any(|l| l.strip_prefix("DHCP=").is_some_and(|v| !matches!(v.trim(), "no" | "false" | "0" | "off")))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub thing: Thing,
    pub points: Vec<String>,
    pub seconds: u64,
    pub by: String,
    /// It only counts as proved by whoever confirms it through one of these. Empty: through any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<IpAddr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ending {
    Made,
    Confirmed,
    /// Nobody confirmed it in time, or the node or the service restarted.
    Expired,
    /// Somebody undid it before confirming it.
    Dropped,
    /// It was undone later.
    Returned,
}

/// How the last change of a thing ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Last {
    pub thing: Thing,
    pub points: Vec<String>,
    pub how: Ending,
    /// Unix seconds.
    pub at: u64,
    pub by: String,
    /// What could not be put back, because somebody changed it meanwhile.
    pub left: Vec<String>,
    /// What was not put back on purpose, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stays: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub points: Vec<Point>,
    pub pending: Option<Pending>,
    pub last: Vec<Last>,
    /// What has changes of ours that can be undone.
    pub undo: Vec<Thing>,
    #[serde(default)]
    pub way: Option<Road>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Power {
    Restart,
    Off,
}

/// What comes with the package and is off until somebody wants it. There are no others, and which service each one is
/// is only written in this program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// Networks of one's own, and the cards that go by a bridge of the node.
    Networks,
    Containers,
}

/// How a part is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartSeen {
    pub part: Part,
    /// It starts with the node.
    pub enabled: bool,
    pub active: bool,
    /// The packages without which it is not turned on.
    pub missing: Vec<String>,
    /// While there is something here it is not turned off.
    pub used: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// How the parts that come turned off are.
    Parts {},
    /// Turns one on, now and in each start of the node, or off.
    Turn { part: Part, on: bool, by: String },
    /// The whole node goes, in order: systemd shuts the machines down first.
    Power { how: Power, by: String },
    Look { want: Want },
    /// The change that would repair those points. It touches nothing. `names` are of what the node
    /// needs to reach, to find them with other servers of names.
    Show { thing: Thing, points: Vec<String>, want: Want, names: Vec<String>, #[serde(default, skip_serializing_if = "Option::is_none")] cards: Option<Cards> },
    Make { thing: Thing, points: Vec<String>, want: Want, names: Vec<String>, sum: String, seconds: u64, by: String, #[serde(default, skip_serializing_if = "Option::is_none")] cards: Option<Cards>,
        /// The seconds from the change in which it has to be said that the node was reached. If not, it is undone.
        #[serde(default, skip_serializing_if = "Option::is_none")] within: Option<u64> },
    /// The node is where it was for the others: from now on it only waits for a person.
    Reached { id: String },
    Confirm { id: String, by: String },
    /// Undoes the one that waits for a confirmation.
    Drop { id: String, by: String },
    /// The change that would put a thing back as it was before the first of ours.
    Showback { thing: Thing },
    /// `seconds` counts for a change that is guarded.
    Back { thing: Thing, sum: String, seconds: u64, by: String, #[serde(default, skip_serializing_if = "Option::is_none")] within: Option<u64> },
}

/// `absent`: this module is not there or does not answer. `failed`: it could not do it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "message", rename_all = "lowercase")]
pub enum Fault {
    Absent(String),
    Refused(String),
    Failed(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Absent(m) | Self::Refused(m) | Self::Failed(m)) = self;
        f.write_str(m)
    }
}

impl std::error::Error for Fault {}

pub type Result<T> = std::result::Result<T, Fault>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_unknown_is_understood() {
        let read = |t: &str| serde_json::from_str::<Ask>(t);
        assert!(read(r#"{"op":"look","want":{}}"#).is_ok());
        assert_eq!(read(r#"{"op":"turn","part":"networks","on":true,"by":"ana"}"#).unwrap(), Ask::Turn { part: Part::Networks, on: true, by: "ana".into() });
        for unit in ["ssh", "oxhive-net", "oxhive-net.service", "networks.service", "Networks", "containers ssh", "../networks", "--now", ""] {
            let ask = serde_json::json!({ "op": "turn", "part": unit, "on": true, "by": "ana" }).to_string();
            assert!(read(&ask).is_err(), "{ask}");
        }
        for bad in ["", r#"{"op":"turn","part":["networks","ssh"],"on":true,"by":"ana"}"#, r#"{"op":"turn","part":"networks","unit":"ssh.service","on":true,"by":"ana"}"#, r#"{"op":"turn","part":"networks","on":"yes","by":"ana"}"#, r#"{"op":"parts","part":"ssh"}"#, r#"{"op":"run","command":"id"}"#, r#"{"op":"look","want":{"root":"yes"}}"#, r#"{"op":"look","want":{},"path":"/etc/shadow"}"#, r#"{"op":"look","want":{"dns":["a.example.com"]}}"#, r#"{"op":"showback","thing":"/etc"}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_server_cannot_carry_anything_else() {
        let ntp = |s: &str| Want { ntp: vec![s.into()], ..Want::default() }.check().is_ok();
        for good in ["time.example.com", "192.0.2.1", "2001:db8::1", "ntp1"] {
            assert!(ntp(good), "{good}");
        }
        for bad in ["", "a b", "a\nRootDistanceMaxSec=9", "-a", "a..b", "a#b", "300.1.1.1", "ñ.example.com", &"a.".repeat(200)] {
            assert!(!ntp(bad), "{bad:?}");
        }
        let zone = |s: &str| Want { zone: Some(s.into()), ..Want::default() }.check().is_ok();
        for good in ["UTC", "Europe/Madrid", "America/Argentina/Buenos_Aires", "America/Port-au-Prince", "Etc/GMT+5"] {
            assert!(zone(good), "{good}");
        }
        for bad in ["", "/etc/passwd", "../../etc/passwd", "Europe/", "Europe//Madrid", "Europe/..", "-h", "--help", "a b", "a\n", "Bogotá"] {
            assert!(!zone(bad), "{bad:?}");
        }
        assert!(Want { dns: vec!["0.0.0.0".parse().unwrap()], ..Want::default() }.check().is_err());
    }
}
