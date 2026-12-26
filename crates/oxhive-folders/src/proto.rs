//! What is asked and answered: one line of JSON each way, and one question per connection.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SOCKET: &str = "/run/oxhive-folders/vm.sock";
pub const MAX_QUESTION: u64 = 64 << 10;
pub const MAX_ANSWER: u64 = 1 << 20;
/// What VirtIO allows for the name that the guest asks for is 36.
pub const MAX_NAME: usize = 32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// The folders that the administrator allows, without looking inside.
    List {},
    /// Starts to serve one. It ends when whoever connects to its socket leaves.
    Open { name: String, write: bool },
    /// How those that were opened are.
    Look { ids: Vec<String> },
    /// Whether it is still there or not, there is nothing left of it.
    End { id: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    pub path: PathBuf,
    /// Whether a machine may write to it, if it is asked.
    pub write: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub folders: Vec<Folder>,
    /// The user whose permissions count.
    pub user: String,
    /// Why none can be served.
    pub missing: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    pub id: String,
    /// For one connection.
    pub socket: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Working,
    /// It has not finished a step for a while, and nothing says whether its drive is only slow.
    Slow,
    /// The same, for so long that it hardly comes back.
    Lost,
    /// It was stopped, or the drive under the folder does nothing for anybody.
    Stuck,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// The question makes no sense or is not allowed.
    Refused,
    /// It could not be done.
    Failed,
    /// There is nobody to ask.
    Absent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub why: Why,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Fault>;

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

/// It is also what the guest mounts.
pub fn is_name(s: &str) -> bool {
    (1..=MAX_NAME).contains(&s.len()) && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
