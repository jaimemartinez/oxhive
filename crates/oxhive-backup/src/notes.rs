//! Short notes that two servers leave each other in a repository that both use: who has a machine
//! now, who asks for it. Sealed like the records, so that whoever keeps the files cannot write
//! one, nor pass one for another.
//!
//! Those that begin with `ours-` are of the server that has the folder: `oxhive-far` lets no key
//! write them. The others are of the one that comes in with a key.

use crate::repo::Repo;
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeSet;
use std::io::ErrorKind;

const FOLDER: &str = "site";

fn path(name: &str) -> Result<String> {
    ensure!((1..=120).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'), "invalid name of a note");
    Ok(format!("{FOLDER}/{name}"))
}

impl Repo {
    pub fn put_note(&self, name: &str, what: &impl Serialize) -> Result<()> {
        let mut b = serde_json::to_vec(what)?;
        if let Some(k) = &self.keys {
            b = k.seal_record(FOLDER, name, &b)?;
        }
        self.at.write(&path(name)?, &b)
    }

    /// None is that there is none. Not being able to know is an error.
    pub fn note<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        // A folder whose drive is gone has no notes either, and that would mean something else.
        self.present()?;
        let mut b = match self.at.read(&path(name)?) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            b => b.with_context(|| format!("cannot read the note {name}"))?,
        };
        if let Some(k) = &self.keys {
            b = k.open_record(FOLDER, name, &b).with_context(|| format!("the note {name} is damaged or is not of this repository"))?;
        }
        Ok(Some(serde_json::from_slice(&b).with_context(|| format!("the note {name} is of another version"))?))
    }

    /// The names of all of them, at the cost of one question.
    pub fn notes(&self) -> Result<BTreeSet<String>> {
        Ok(self.list_if_any(FOLDER)?.into_iter().map(|(n, _)| n).collect())
    }

    pub fn drop_note(&self, name: &str) -> Result<()> {
        match self.at.remove(&path(name)?) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}
