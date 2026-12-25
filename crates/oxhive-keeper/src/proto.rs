//! What is asked and answered: one line of JSON each way, and one question per connection.

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub const SOCKET: &str = "/run/oxhive-keeper/vm.sock";
pub const MAX_QUESTION: u64 = 16 << 10;
pub const MAX_ANSWER: u64 = 4 << 20;
/// Time to confirm what can cut the way to the node, in seconds.
pub const MIN_CONFIRM: u64 = 30;
pub const MAX_CONFIRM: u64 = 900;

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
}

pub const THINGS: [Thing; 8] = [Thing::Time, Thing::Names, Thing::Ssh, Thing::Updates, Thing::Kernel, Thing::Services, Thing::Users, Thing::Firewall];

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
        Ok(())
    }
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
    pub sum: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub thing: Thing,
    pub points: Vec<String>,
    pub seconds: u64,
    pub by: String,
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub points: Vec<Point>,
    pub pending: Option<Pending>,
    pub last: Vec<Last>,
    /// What has changes of ours that can be undone.
    pub undo: Vec<Thing>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    Look { want: Want },
    /// The change that would repair those points. It touches nothing. `names` are of what the node
    /// needs to reach, to find them with other servers of names.
    Show { thing: Thing, points: Vec<String>, want: Want, names: Vec<String> },
    Make { thing: Thing, points: Vec<String>, want: Want, names: Vec<String>, sum: String, seconds: u64, by: String },
    Confirm { id: String, by: String },
    /// Undoes the one that waits for a confirmation.
    Drop { id: String, by: String },
    /// The change that would put a thing back as it was before the first of ours.
    Showback { thing: Thing },
    /// `seconds` counts for a change that is guarded.
    Back { thing: Thing, sum: String, seconds: u64, by: String },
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
        for bad in ["", r#"{"op":"run","command":"id"}"#, r#"{"op":"look","want":{"root":"yes"}}"#, r#"{"op":"look","want":{},"path":"/etc/shadow"}"#, r#"{"op":"look","want":{"dns":["a.example.com"]}}"#, r#"{"op":"showback","thing":"/etc"}"#] {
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
        assert!(Want { dns: vec!["0.0.0.0".parse().unwrap()], ..Want::default() }.check().is_err());
    }
}
