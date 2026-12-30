//! What is asked and answered: one line of JSON each way, and one question per connection. A question never carries the name of a
//! device nor an order for a tool: only which drive, by its identity, and what was seen of it.

use serde::{Deserialize, Serialize};

pub const SOCKET: &str = "/run/oxhive-mirror/vm.sock";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    State {},
    /// Puts a drive in the mirror and fills it. `seal`: that of the drive as it was shown; if it is another one now, it is refused.
    /// `words`: what a person wrote to accept that what it has is lost. `old`: the one that it takes the place of, if that one is still there.
    Put { id: String, seal: String, #[serde(default)] words: String, #[serde(default)] old: Option<String> },
    /// Stops using a drive of the mirror, so that it can be taken out.
    Out { id: String },
    /// Compares both halves now, or stops doing it.
    Check { on: bool },
    /// Makes both halves the same again, after a check found places where they are not.
    Even {},
    /// Fills or compares as fast as it can, or without the machines noticing.
    Pace { fast: bool },
    /// Reads a drive for some seconds, so that its light says which one it is.
    Blink { id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// It has everything, and the node can start with it.
    Good,
    /// It is being filled. Alone it is of no use yet.
    Filling,
    /// It was away, and what it has is old. It is not used.
    Old,
    /// It was used without the other one, and the other without it.
    Apart,
    /// It is not there, or the system stopped using it because it failed.
    Gone,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Half {
    /// As in the drives of the node.
    pub id: String,
    /// Null if it is not there.
    pub name: Option<String>,
    pub model: String,
    pub serial: String,
    pub size: u64,
    /// Where to look for it in the server, if it is known: `bay 3`, `SATA port 1`.
    pub place: String,
    pub how: How,
    /// What of the partition to start with is not as it should be. Empty: it is right.
    pub start: Vec<String>,
    /// Whether the firmware has its entry. Null with BIOS, which has none.
    pub entry: Option<bool>,
    /// Places of 512 bytes that this half does not have: they could not be read when it was filled, or they could not be written.
    pub lost: u64,
    /// Unix seconds since when it is not there.
    pub since: Option<u64>,
    /// The node started from it.
    pub started: bool,
}

/// A drive that is not of the mirror.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Other {
    pub id: String,
    pub name: String,
    pub model: String,
    pub serial: String,
    pub size: u64,
    pub place: String,
    /// Why it cannot be put in the mirror. Empty: it can.
    pub refused: String,
    /// What it has.
    pub holds: Vec<String>,
    /// What a person has to write to accept losing it: `serial` (its last four characters) or `size`. Null: nothing would be lost.
    pub asks_for: Option<String>,
    /// Its size as it has to be written, when that is what is asked for.
    #[serde(default)]
    pub written: String,
    /// Of the drive and of what it has now.
    pub seal: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Doing {
    Filling,
    Comparing,
    Evening,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub doing: Doing,
    /// Bytes.
    pub done: u64,
    pub of: u64,
    /// Bytes each second, now.
    pub speed: u64,
    /// Seconds, at that speed.
    pub left: Option<u64>,
    pub fast: bool,
}

/// How the change of a drive goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub model: String,
    pub serial: String,
    /// `prepare`, `join`, `fill`, `start`, `done` or `stopped`.
    pub step: String,
    /// Why it stopped.
    pub why: String,
    pub began: u64,
    pub ended: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    /// Unix seconds of the end of the last one, or null.
    pub last: Option<u64>,
    /// Places of 512 bytes that were not the same in both halves.
    pub found: u64,
    /// It was begun and waits to go on.
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grave {
    Note,
    Warning,
    Critical,
}

/// Something that a person should know, in words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// It is the same while the same thing goes on: `gone`, `filling`, `start`, `differs`, `apart`, `lost`, `weak`, `old`, `stopped`.
    pub what: String,
    /// The serial number of the drive that it is about. Empty: of no one, or of whichever is not there.
    #[serde(default)]
    pub of: String,
    pub grave: Grave,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// How many halves it is made to have: with one, the second can be added.
    pub places: u32,
    /// Bytes that it keeps.
    pub size: u64,
    /// Whether the node goes on, with everything, if any one of its drives fails now.
    pub safe: bool,
    pub halves: Vec<Half>,
    pub others: Vec<Other>,
    /// The least that a new drive has to have.
    pub least: u64,
    pub work: Option<Work>,
    pub change: Option<Change>,
    pub check: Checked,
    pub says: Vec<Said>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_unknown_is_understood() {
        let read = |t: &str| serde_json::from_str::<Ask>(t);
        assert_eq!(read(r#"{"op":"put","id":"A","seal":"b"}"#).unwrap(), Ask::Put { id: "A".into(), seal: "b".into(), words: "".into(), old: None });
        assert!(read(r#"{"op":"state"}"#).is_ok());
        for bad in ["", "{}", r#"{"op":"put","id":"A"}"#, r#"{"op":"put","id":"A","seal":"b","device":"/dev/sda"}"#, r#"{"op":"run"}"#, r#"{"op":"state","x":1}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
