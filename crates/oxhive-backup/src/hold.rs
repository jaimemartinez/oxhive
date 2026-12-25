//! Marks that stop the rules that delete old backups, for one machine, until a person decides.
//!
//! They are beside the backups and not in the server that saw something wrong, so that every
//! server that uses the repository respects them, also when the machine moves from one to another.
//! They do not stop somebody who deletes a backup by hand; for that there is `protect`.

use crate::repo::{Repo, safe};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::ErrorKind;

const FOLDER: &str = "holds";

fn path(whose: &str) -> Result<String> {
    ensure!(safe(whose), "invalid name of a machine");
    Ok(format!("{FOLDER}/{whose}.json"))
}

impl Repo {
    fn sealed_hold(&self, whose: &str, why: &impl Serialize) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(why)?;
        self.keys.as_ref().map_or(Ok(bytes.clone()), |k| k.seal_record(FOLDER, whose, &bytes))
    }

    /// None if it cannot be read.
    fn hold_text(&self, whose: &str, stored: Vec<u8>) -> Option<Value> {
        let body = match &self.keys {
            Some(k) => k.open_record(FOLDER, whose, &stored).ok()?,
            None => stored,
        };
        serde_json::from_slice(&body).ok()
    }

    /// If there is one already it stays, because it says since when.
    pub fn hold(&self, whose: &str, why: &impl Serialize) -> Result<()> {
        // Without the lock first: far away it costs, and nearly always there is nothing to do.
        if self.is_held(whose)? {
            return Ok(());
        }
        let _one = self.guarding()?;
        if self.is_held(whose)? {
            return Ok(());
        }
        self.at.write(&path(whose)?, &self.sealed_hold(whose, why)?)
    }

    /// With what the one there is says, if there is one that can be read.
    pub fn change_hold(&self, whose: &str, change: impl FnOnce(Option<Value>) -> Result<Value>) -> Result<()> {
        let path = path(whose)?;
        let one = self.guarding()?;
        let old = match self.at.read(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            b => self.hold_text(whose, b.context("cannot read why the backups of the machine are held")?),
        };
        let new = self.sealed_hold(whose, &change(old)?)?;
        one.check()?;
        self.at.write(&path, &new)
    }

    /// That it is there is enough, whatever it says. Not being able to know is an error.
    pub fn is_held(&self, whose: &str) -> Result<bool> {
        let there = self.at.exists(&path(whose)?).context("cannot tell whether the backups of the machine are held")?;
        // A folder whose drive is gone has no marks either, and that would mean something else.
        if !there {
            self.present()?;
        }
        Ok(there)
    }

    /// All of them and what they say, or None if one cannot be read: it counts all the same.
    pub fn holds(&self) -> Result<BTreeMap<String, Option<Value>>> {
        let mut all = BTreeMap::new();
        for (name, _) in self.list_if_any(FOLDER).context("cannot read which backups are held")? {
            let Some(whose) = name.strip_suffix(".json").filter(|w| safe(w)) else { continue };
            let stored = match self.at.read(&path(whose)?) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                b => b.ok(),
            };
            all.insert(whose.to_string(), stored.and_then(|b| self.hold_text(whose, b)));
        }
        Ok(all)
    }

    pub fn release_hold(&self, whose: &str) -> Result<()> {
        let _one = self.guarding()?;
        match self.at.remove(&path(whose)?) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            r => r.context("cannot release the backups of the machine"),
        }
    }
}
