//! What the VM manager may ask. Everything is a number, an address or a card with a name of ours: nothing that a person
//! writes gets to a rule or to a program.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::Ipv4Addr;

pub const SOCKET: &str = "/run/oxhive-trace/vm.sock";
pub const MAX_QUESTION: u64 = 4 << 10;
pub const MAX_ANSWER: u64 = 16 << 10;
pub const MAX_TRY: u64 = 30;
pub const MAX_CAPTURE: u64 = 300;
pub const MAX_MIB: u64 = 100;

/// The interface of a card of a machine, as `oxhive-net` names them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Card(String);

impl TryFrom<String> for Card {
    type Error = String;
    fn try_from(s: String) -> std::result::Result<Self, String> {
        let hex = s.strip_prefix("oxt").is_some_and(|n| n.len() == 12 && n.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        if hex { Ok(Self(s)) } else { Err("that is not the card of a machine".into()) }
    }
}

impl From<Card> for String {
    fn from(c: Card) -> String {
        c.0
    }
}

impl Card {
    pub fn name(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Tcp(u16),
    Udp(u16),
    Icmp,
}

/// Which packets are looked at. An address that is not known is not written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub from_card: Option<Card>,
    pub to_card: Option<Card>,
    pub from: Option<Ipv4Addr>,
    pub to: Option<Ipv4Addr>,
    pub service: Service,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// Looks until it is clear what happens to one packet, or for `seconds`.
    Try { pair: Pair, seconds: u64 },
    /// Only what is of `mac`, the address of the card inside the machine. The file comes open with the question. Closing the connection ends it.
    Capture { card: Card, mac: [u8; 6], seconds: u64, mib: u64, whole: bool },
}

/// The line of the filter that dropped it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dropped {
    pub table: String,
    pub chain: String,
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reply {
    /// It took the connection, or answered.
    Yes,
    /// It said that nothing listens there.
    Refused,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tried {
    /// It left the card of the one who calls. Not known without that card.
    pub left: Option<bool>,
    pub dropped: Option<Dropped>,
    /// It was given to the card of the other one. Not known without that card.
    pub arrived: Option<bool>,
    /// The other one says that the address is its own. Not asked without its card and its address.
    pub has_address: Option<bool>,
    pub reply: Option<Reply>,
    pub seconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Time,
    Size,
    /// Its card is not there any more.
    Off,
    Asked,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Captured {
    pub packets: u64,
    pub bytes: u64,
    pub end: End,
}

/// `absent`: this module is not there or does not answer. `refused`: it does not do that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "message", rename_all = "lowercase")]
pub enum Fault {
    Absent(String),
    Refused(String),
    Failed(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
        let card = r#""oxt0123456789ab""#;
        assert!(read(&format!(r#"{{"op":"capture","card":{card},"mac":[2,0,0,0,0,1],"seconds":5,"mib":1,"whole":false}}"#)).is_ok());
        assert!(read(&format!(r#"{{"op":"try","seconds":5,"pair":{{"from_card":{card},"to_card":null,"from":null,"to":"192.0.2.1","service":{{"tcp":80}}}}}}"#)).is_ok());
        for bad in ["eth0", "oxt", "oxt0123456789aB", "oxt0123456789ab ", "oxt0123456789a\\\"", "oxb-lan", "../../x"] {
            assert!(read(&format!(r#"{{"op":"capture","card":"{bad}","mac":[2,0,0,0,0,1],"seconds":5,"mib":1,"whole":false}}"#)).is_err(), "{bad}");
        }
        for service in [r#""tcp/80""#, r#"{"tcp":"80; drop"}"#, r#"{"tcp":70000}"#, r#"{"sctp":1}"#] {
            assert!(read(&format!(r#"{{"op":"try","seconds":5,"pair":{{"from_card":{card},"to_card":null,"from":null,"to":null,"service":{service}}}}}"#)).is_err(), "{service}");
        }
        assert!(read(&format!(r#"{{"op":"try","seconds":5,"filter":"x","pair":{{"from_card":{card},"to_card":null,"from":null,"to":null,"service":"icmp"}}}}"#)).is_err());
    }
}
