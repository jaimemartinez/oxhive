//! How whoever has the disks and the one who understands them talk: through its input and output,
//! which is all that it has.
//!
//! From the reader: a letter, the length (4 bytes, little-endian) and that many bytes. `R` asks for
//! a piece of a disk (disk 4 bytes, place 8, length 4), `J` is part of the answer in JSON, `D` is
//! contents, `E` is why it failed and `Z` that it finished well. Without `E` nor `Z`, it was cut.
//! To the reader, for each `R`: 0 and the bytes, or 1, a length and why not.

use serde::{Deserialize, Serialize};

pub const MOST: usize = 8 << 20;

/// What it is asked for, as its only argument.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    /// Length of each disk.
    pub disks: Vec<u64>,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum What {
    /// The file systems that there are.
    Volumes,
    /// What is in a folder; without one, the first of the volume.
    List { volume: usize, node: Option<u64>, find: Option<String> },
    /// What there is in all the file systems that ransomware would leave.
    Survey,
    /// The contents of a file, after `{"size": …}`.
    File { volume: usize, node: u64 },
    /// A folder as a zip file, or some of the things in it.
    Zip { volume: usize, node: Option<u64>, only: Vec<u64> },
}
