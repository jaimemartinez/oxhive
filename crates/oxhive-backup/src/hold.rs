//! Marks that stop the rules that delete old backups, for one machine, until a person decides.
//!
//! They are beside the backups and not in the server that saw something wrong, so that every
//! server that uses the repository respects them, also when the machine moves from one to another.
//! They do not stop somebody who deletes a backup by hand; for that there is `protect`.

use crate::repo::{Repo, safe, sync_dir};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

const FOLDER: &str = "holds";

impl Repo {
    fn hold_path(&self, whose: &str) -> Result<PathBuf> {
        ensure!(safe(whose), "invalid name of a machine");
        Ok(self.dir.join(FOLDER).join(format!("{whose}.json")))
    }

    /// If there is one already it stays, because it says since when.
    pub fn hold(&self, whose: &str, why: &impl Serialize) -> Result<()> {
        let path = self.hold_path(whose)?;
        let mut bytes = serde_json::to_vec(why)?;
        if let Some(k) = &self.keys {
            bytes = k.seal_record(FOLDER, whose, &bytes)?;
        }
        let _one = self.guarding()?;
        if path.try_exists()? {
            return Ok(());
        }
        match fs::create_dir(self.dir.join(FOLDER)) {
            Ok(()) => sync_dir(&self.dir)?,
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        self.write(&path, &bytes)
    }

    /// That it is there is enough, whatever it says. Not being able to know is an error.
    pub fn is_held(&self, whose: &str) -> Result<bool> {
        let there = self.hold_path(whose)?.try_exists().context("cannot tell whether the backups of the machine are held")?;
        // A folder whose drive is gone has no marks either, and that would mean something else.
        self.present()?;
        Ok(there)
    }

    /// All of them and what they say, or None if one cannot be read: it counts all the same.
    pub fn holds(&self) -> Result<BTreeMap<String, Option<Value>>> {
        self.present()?;
        let files = match fs::read_dir(self.dir.join(FOLDER)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
            f => f.context("cannot read which backups are held")?,
        };
        let mut all = BTreeMap::new();
        for f in files {
            let f = f?;
            let name = f.file_name();
            let Some(whose) = name.to_str().and_then(|n| n.strip_suffix(".json")) else { continue };
            let stored = match fs::read(f.path()) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                b => b.ok(),
            };
            let body = stored.and_then(|b| match &self.keys {
                Some(k) => k.open_record(FOLDER, whose, &b).ok(),
                None => Some(b),
            });
            all.insert(whose.to_string(), body.and_then(|b| serde_json::from_slice(&b).ok()));
        }
        Ok(all)
    }

    pub fn release_hold(&self, whose: &str) -> Result<()> {
        let _one = self.guarding()?;
        match fs::remove_file(self.hold_path(whose)?) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).context("cannot release the backups of the machine"),
            Ok(()) => sync_dir(&self.dir.join(FOLDER)),
        }
    }
}
