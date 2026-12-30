//! What a location keeps: its keys, wrapped with the recovery key.

use crate::{FORMAT, is_later, parse, write_whole};
use anyhow::{Context, Result, ensure};
use oxhive_backup::{Key, RecoveryKey, wrap};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const FILE: &str = "keys.json";
/// What a volume for them needs.
pub const VOLUME: u64 = 4 << 20;
const SLOT: usize = 1 << 20;
const PURPOSE: &str = "oxhive disks v1 recovery key";

/// Where a location has them.
#[derive(Clone, Copy, Debug)]
pub enum Place<'a> {
    /// In this folder, which only this node writes in.
    Folder(&'a Path),
    /// In a volume for nothing else, open to read and to write: two copies that take turns, so that
    /// a cut never takes both.
    Volume(&'a File),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Held {
    pub id: String,
    /// Wrapped with the recovery key.
    pub key: String,
}

/// More than one if several nodes had it, one after another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keys {
    format: u32,
    /// Goes up each time: the one that counts is the highest.
    turn: u64,
    pub(crate) keys: Vec<Held>,
}

pub(crate) fn wrapping(recovery: &RecoveryKey) -> Key {
    recovery.derive(PURPOSE)
}

pub(crate) fn name(id: &str) -> String {
    format!("key of the location {id}")
}

impl Keys {
    fn none() -> Self {
        Self { format: FORMAT, turn: 0, keys: vec![] }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn has(&self, id: &str) -> bool {
        self.keys.iter().any(|k| k.id == id)
    }

    pub(crate) fn put(&mut self, recovery: &Key, id: &str, key: &Key) -> Result<()> {
        let new = Held { id: id.into(), key: wrap::close(recovery, &name(id), &**key)? };
        self.keys.retain(|k| k.id != id);
        self.keys.push(new);
        Ok(())
    }

    /// With nothing of the node that made them.
    pub(crate) fn open(&self, recovery: &RecoveryKey) -> Result<Vec<(String, Key)>> {
        let with = wrapping(recovery);
        let open: Vec<_> = self.keys.iter().filter_map(|k| Some((k.id.clone(), wrap::open(&with, &name(&k.id), &k.key).ok()?))).collect();
        ensure!(!open.is_empty(), "that recovery key opens nothing here: it is of another node, or was changed for another one");
        Ok(open)
    }
}

fn slots(mut file: &File) -> Result<[Option<Result<Keys>>; 2]> {
    let mut one = |n: usize| -> Result<Option<Result<Keys>>> {
        let mut b = vec![0; SLOT];
        file.seek(SeekFrom::Start((n * SLOT) as u64))?;
        file.read_exact(&mut b)?;
        b.truncate(b.iter().position(|b| *b == 0).unwrap_or(SLOT));
        // The other one may be right, and older: what the later version did would be lost.
        ensure!(!is_later(&b), "the list of keys was written by a later version of Oxhive");
        Ok((!b.is_empty()).then(|| parse(&b, "the list of keys")))
    };
    Ok([one(0)?, one(1)?])
}

impl Place<'_> {
    /// None if it never had any. If they are there and cannot be read it is an error: whoever took
    /// it for none would write over them.
    pub fn read(&self) -> Result<Option<Keys>> {
        match self {
            Self::Folder(dir) => match std::fs::read(dir.join(FILE)) {
                Ok(b) => parse(&b, &format!("{}", dir.join(FILE).display())).map(Some),
                // Without the folder there is no drive, which is not the same as no keys.
                Err(e) if e.kind() == ErrorKind::NotFound && dir.is_dir() => Ok(None),
                Err(e) => Err(e).with_context(|| format!("cannot read {}", dir.join(FILE).display())),
            },
            Self::Volume(file) => {
                let found = slots(file).context("cannot read the volume of the keys")?;
                // The first time both are written before anything uses them.
                if found.iter().any(Option::is_none) && !found.iter().flatten().any(Result::is_ok) {
                    return Ok(None);
                }
                let (mut best, mut wrong) = (None::<Keys>, None);
                for s in found.into_iter().flatten() {
                    match s {
                        Ok(k) if best.as_ref().is_none_or(|b| b.turn < k.turn) => best = Some(k),
                        Ok(_) => {}
                        Err(e) => wrong = Some(e),
                    }
                }
                match (best, wrong) {
                    (None, Some(e)) => Err(e),
                    (best, _) => Ok(best),
                }
            }
        }
    }

    pub(crate) fn write(&self, keys: &Keys) -> Result<()> {
        let before = self.read()?.map_or(0, |k| k.turn);
        let new = Keys { turn: before + 1, ..keys.clone() };
        let bytes = serde_json::to_vec_pretty(&new)?;
        match self {
            Self::Folder(dir) => write_whole(&dir.join(FILE), &bytes)?,
            Self::Volume(file) => {
                let mut file = *file;
                ensure!(bytes.len() < SLOT, "there are too many keys");
                let turns = slots(file)?.map(|s| s.and_then(Result::ok).map(|k| k.turn));
                // To the end of the slot, so that nothing of what was there follows.
                let mut whole = bytes;
                whole.resize(SLOT, 0);
                // The best one is not touched. The first time there is none, and both are written.
                let which = if turns == [None, None] { 0..2 } else { let n = usize::from(turns[0] > turns[1]); n..n + 1 };
                for slot in which {
                    file.seek(SeekFrom::Start((slot * SLOT) as u64))?;
                    file.write_all(&whole)?;
                    file.sync_all()?;
                }
            }
        }
        ensure!(self.read()?.as_ref() == Some(&new), "the location did not keep its keys");
        Ok(())
    }

    pub(crate) fn read_or_none(&self) -> Result<Keys> {
        Ok(self.read()?.unwrap_or_else(Keys::none))
    }
}
