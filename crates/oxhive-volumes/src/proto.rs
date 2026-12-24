//! What is asked and answered: one line of JSON each way, and one question per connection.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SOCKET: &str = "/run/oxhive-volumes/vm.sock";
/// Longest question. An answer can be longer: it may list many volumes.
pub const MAX_QUESTION: u64 = 4 << 10;
pub const MAX_ANSWER: u64 = 4 << 20;
/// Every volume starts with this, then the server that uses it.
pub const PREFIX: &str = "oxhive-";
pub const MIB: u64 = 1 << 20;
pub const MAX_SIZE: u64 = 256 << 40;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// The pools that the administrator allows, without looking at them.
    Pools {},
    /// The state of a pool and the volumes in it.
    Look { pool: String, server: String },
    /// Creates a volume full of zeros and opens it.
    Create { pool: String, volume: String, size: u64 },
    /// Activates it and gives access to its device.
    Open { pool: String, volume: String },
    /// Never makes it smaller.
    Grow { pool: String, volume: String, size: u64 },
    Delete { pool: String, volume: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Lvm,
    Zfs,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pool {
    pub name: String,
    pub kind: Kind,
    /// `group/pool` or the dataset.
    pub of: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    pub name: String,
    pub size: u64,
    /// What it takes up in the pool.
    pub used: u64,
    /// What was written to it, which is more if the pool compresses.
    pub data: u64,
    /// Unix seconds; 0 if it is not known.
    pub created: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// The one that the pool keeps whatever it is called.
    pub id: String,
    pub total: u64,
    /// What can still be written, counting the metadata that it needs.
    pub free: u64,
    pub warnings: Vec<String>,
    /// Those created here, of every server.
    pub volumes: Vec<Volume>,
    /// Where the open volumes of this pool are.
    pub folder: PathBuf,
    /// To be locked by the server that uses its volumes.
    pub lock: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// The question makes no sense or is not allowed.
    Refused,
    /// There is no such volume, or it is not ours.
    Missing,
    /// The pool is not there or does not answer.
    Absent,
    /// Something is using the volume.
    Busy,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub why: Why,
    pub message: String,
}

impl Fault {
    pub fn new(why: Why, message: impl Into<String>) -> Self {
        Self { why, message: message.into() }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fault {}

pub type Result<T> = std::result::Result<T, Fault>;

/// Lower case and digits only, so that it means nothing to any tool. LVM keeps for itself several
/// names with `_`.
fn plain(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len()) && !text.starts_with('-') && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn is_pool_name(name: &str) -> bool {
    plain(name, 32)
}

pub fn is_server(server: &str) -> bool {
    server.len() == 12 && server.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The server that a volume belongs to, if its name is one of ours.
pub fn server_of(volume: &str) -> Option<&str> {
    let (server, rest) = volume.strip_prefix(PREFIX)?.split_once('-')?;
    (is_server(server) && plain(rest, 48)).then_some(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_names_are_names() {
        assert_eq!(server_of("oxhive-0123456789ab-web-0-1f"), Some("0123456789ab"));
        for bad in ["", "root", "oxhive-", "oxhive-0123456789ab", "oxhive-0123456789ab-", "oxhive-0123456789AB-x", "oxhive-0123456789ab--x", "oxhive-0123456789ab-a_tdata",
            "oxhive-0123456789ab-a/b", "oxhive-0123456789ab-a b", "oxhive-0123456789ab-a@b", "oxhive-0123456789ab-..", "-oxhive-0123456789ab-a", "oxhive-0123456789ab-a\n"] {
            assert_eq!(server_of(bad), None, "{bad:?}");
        }
        assert_eq!(server_of(&format!("oxhive-0123456789ab-{}", "a".repeat(49))), None);
        assert!(is_pool_name("fast-1") && !is_pool_name("-a") && !is_pool_name("a/b") && !is_pool_name("..") && !is_pool_name("A"));
    }

    #[test]
    fn nothing_unknown_is_understood() {
        let read = |t: &str| serde_json::from_str::<Ask>(t);
        assert_eq!(read(r#"{"op":"pools"}"#).unwrap(), Ask::Pools {});
        for bad in [r#"{"op":"snapshot","pool":"a","volume":"b"}"#, r#"{"op":"delete","pool":"a"}"#, r#"{"op":"open","pool":"a","volume":"b","mode":"0666"}"#,
            r#"{"op":"grow","pool":"a","volume":"b","size":-1}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
