//! Where the state of a TPM is kept, beside the disks of its machine: see docs/design/tpm.md.
//!
//! It keeps bytes, whole, and knows nothing of who made them. There are two places with the same state. A change is flushed in
//! the first one before anybody is told that it is kept, and then goes to the second one, so that at any moment one of them is
//! whole and is not older than what was told.

// The process that uses it comes next.
#![allow(dead_code)]

use super::LARGEST;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One of the two places.
const PLACE: u64 = 2 << 20;
pub const SIZE: u64 = 2 * PLACE;
/// What is written is a multiple of this, as the store wants it.
const BLOCK: usize = 4096;
const MAGIC: &[u8; 8] = b"OxhvTPM\n";
const SUM: usize = 32;
/// The magic, the sum and the length of the rest.
const FRONT: usize = MAGIC.len() + SUM + 4;
const FORMAT: u32 = 1;

pub trait Medium: Send {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<()>;
    fn write_at(&mut self, at: u64, data: &[u8]) -> Result<()>;
    /// Returns once what was written before is on the drive.
    fn flush(&mut self) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Head {
    format: u32,
    /// Of the machine.
    identity: String,
    /// It only goes up.
    turn: u64,
    /// The program that made the state, and its version.
    by: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub turn: u64,
    pub by: String,
    pub bytes: Vec<u8>,
}

/// What there is in a place.
enum Found {
    Whole(State),
    /// Nothing that was finished.
    Broken,
}

fn packed(identity: &str, s: &State) -> Result<Vec<u8>> {
    ensure!(s.bytes.len() as u64 <= LARGEST, "the state of the TPM is too large to be one");
    let head = serde_json::to_vec(&Head { format: FORMAT, identity: identity.into(), turn: s.turn, by: s.by.clone() })?;
    let rest = [&(head.len() as u32).to_be_bytes()[..], &head, &s.bytes].concat();
    let len = (rest.len() as u32).to_be_bytes();
    let mut out = [&MAGIC[..], &sum(&len, &rest), &len, &rest].concat();
    out.resize(out.len().next_multiple_of(BLOCK), 0);
    ensure!(out.len() as u64 <= PLACE, "the state of the TPM does not fit in its place");
    Ok(out)
}

fn sum(len: &[u8], rest: &[u8]) -> [u8; SUM] {
    Sha256::new().chain_update(len).chain_update(rest).finalize().into()
}

/// A drive that cannot be read is an error, and never a broken state: the other place may have an older one.
fn read(m: &mut dyn Medium, place: u64, identity: &str) -> Result<Found> {
    let mut b = vec![0; BLOCK];
    m.read_at(place * PLACE, &mut b).context("the state of the TPM cannot be read")?;
    if &b[..MAGIC.len()] != MAGIC {
        return Ok(Found::Broken);
    }
    let len = u32::from_be_bytes(b[FRONT - 4..FRONT].try_into()?) as usize;
    let all = (FRONT + len).next_multiple_of(BLOCK);
    if all as u64 > PLACE {
        return Ok(Found::Broken);
    }
    if all > BLOCK {
        b.resize(all, 0);
        m.read_at(place * PLACE + BLOCK as u64, &mut b[BLOCK..]).context("the state of the TPM cannot be read")?;
    }
    let rest = &b[FRONT..FRONT + len];
    if b[MAGIC.len()..MAGIC.len() + SUM] != sum(&b[FRONT - 4..FRONT], rest) {
        return Ok(Found::Broken);
    }
    // From here on it is what somebody wrote.
    let (size, rest) = rest.split_first_chunk().context("the state of the TPM is not understood")?;
    let (head, bytes) = rest.split_at_checked(u32::from_be_bytes(*size) as usize).context("the state of the TPM is not understood")?;
    #[derive(Deserialize)]
    struct Format {
        format: u32,
    }
    let Format { format } = serde_json::from_slice(head).context("the state of the TPM is not understood")?;
    ensure!(format == FORMAT, "the state of the TPM was written by a later version of Oxhive: update this node");
    let head: Head = serde_json::from_slice(head).context("the state of the TPM is not understood")?;
    ensure!(head.identity == identity, "the state of the TPM that is there is of another machine");
    Ok(Found::Whole(State { turn: head.turn, by: head.by, bytes: bytes.to_vec() }))
}

fn both(m: &mut dyn Medium, identity: &str) -> Result<[Option<State>; 2]> {
    let mut one = |place| -> Result<_> {
        Ok(match read(m, place, identity)? {
            Found::Whole(s) => Some(s),
            Found::Broken => None,
        })
    };
    Ok([one(0)?, one(1)?])
}

fn latest(found: &[Option<State>; 2]) -> Result<State> {
    if let [Some(a), Some(b)] = found
        && a.turn == b.turn
        && a != b
    {
        bail!("there are two different states of the TPM with the same number, so it is not known which one is good");
    }
    let last = found.iter().flatten().max_by_key(|s| s.turn);
    last.cloned().context("the state of the TPM is damaged, and starting without it would lose what the machine sealed in it")
}

/// The state that there is, without changing anything.
pub fn look(m: &mut dyn Medium, identity: &str) -> Result<State> {
    latest(&both(m, identity)?)
}

/// That of a machine that runs. Only one at a time can have it: whoever opens it sees to that.
pub struct Volume<M> {
    medium: M,
    identity: String,
    turn: u64,
    /// What the first place has and the second one does not have yet.
    owed: Option<Vec<u8>>,
}

impl<M: Medium> Volume<M> {
    /// A new one, over whatever there was. Both places are whole when it returns, and `bytes` is empty for a TPM that never started.
    pub fn create(medium: M, identity: &str, by: &str, bytes: &[u8]) -> Result<Self> {
        let mut v = Self { medium, identity: identity.into(), turn: 0, owed: None };
        v.save(by, bytes)?;
        v.settle()?;
        Ok(v)
    }

    /// If only one place is good, or one is behind, the other one is written again before anything else.
    pub fn open(mut medium: M, identity: &str) -> Result<(Self, State)> {
        let found = both(&mut medium, identity)?;
        let last = latest(&found)?;
        let mut v = Self { medium, identity: identity.into(), turn: last.turn, owed: None };
        let text = packed(identity, &last)?;
        // The good one is not touched.
        for (place, f) in (0..).zip(&found) {
            if f.as_ref() != Some(&last) {
                v.write(place, &text)?;
            }
        }
        Ok((v, last))
    }

    /// Once it returns well, the state is kept. If it fails, the one of before or this one is.
    pub fn save(&mut self, by: &str, bytes: &[u8]) -> Result<()> {
        // The first place is only written while the second one has what was told to be kept.
        self.settle()?;
        let text = packed(&self.identity, &State { turn: self.turn + 1, by: by.into(), bytes: bytes.to_vec() })?;
        // Also if it fails: that number may be on the drive.
        self.turn += 1;
        self.write(0, &text)?;
        self.owed = Some(text);
        Ok(())
    }

    /// Writes the second place, if it is behind.
    pub fn settle(&mut self) -> Result<()> {
        if let Some(text) = self.owed.take()
            && let Err(e) = self.write(1, &text)
        {
            self.owed = Some(text);
            return Err(e);
        }
        Ok(())
    }

    fn write(&mut self, place: u64, text: &[u8]) -> Result<()> {
        self.medium.write_at(place * PLACE, text).and_then(|()| self.medium.flush()).context("the state of the TPM cannot be written")
    }
}

#[cfg(test)]
mod tests;
