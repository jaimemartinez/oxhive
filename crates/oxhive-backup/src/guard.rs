//! Backups that cannot be deleted yet: protected until a date, or in use by somebody.
//!
//! It is kept in a file of its own, written before the record of the backup, so there is no
//! moment in which a backup that had to be protected is not. It stops whoever deletes through
//! this library: the server, its accounts, its retention and the command. It does not stop
//! somebody who can delete files in the folder; see README.md.

use crate::repo::{Repo, now, sync_dir};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

const DAY: u64 = 86400;
/// Ten years. A stolen account must not be able to fill the drive for ever.
pub const LONGEST: u64 = 3653 * DAY;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guard {
    /// Unix seconds. It can only be put off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
    /// Who needs it now and since when, such as a machine that is running from it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub users: BTreeMap<String, u64>,
    /// The file is there and cannot be read: it counts as protected, without a date.
    #[serde(skip)]
    pub unreadable: bool,
}

fn span(secs: u64) -> String {
    match secs {
        0..=3600 => "1 hour".into(),
        s if s < 2 * DAY => format!("{} hours", s.div_ceil(3600)),
        s => format!("{} days", s.div_ceil(DAY)),
    }
}

impl Guard {
    /// Why it cannot be deleted now.
    pub fn reason(&self) -> Option<String> {
        if self.unreadable {
            return Some("its protection cannot be read, so it counts as protected until its date is set again".into());
        }
        if let Some(user) = self.users.keys().next() {
            return Some(format!("it is in use by {user}"));
        }
        let now = steady();
        self.until.filter(|t| *t > now).map(|t| format!("it is protected for {} more, and nobody can shorten that", span(t - now)))
    }
}

/// The time as far as protection is concerned: a clock put forward while this process works does
/// not end it. After a restart there is nothing to compare with, and the clock is believed.
pub(crate) fn steady() -> u64 {
    static START: OnceLock<(u64, Instant)> = OnceLock::new();
    let (wall, at) = START.get_or_init(|| (now(), Instant::now()));
    slower(now(), *wall, at.elapsed().as_secs())
}

fn slower(now: u64, start: u64, elapsed: u64) -> u64 {
    // The second is because both are rounded.
    now.min(start + elapsed + 1)
}

impl Repo {
    fn guard_path(&self, id: &str) -> Result<PathBuf> {
        self.manifest_path(id)?;
        Ok(self.dir.join("guards").join(format!("{id}.json")))
    }

    /// One at a time, also among processes: nobody deletes what another is protecting.
    pub(crate) fn guarding(&self) -> Result<File> {
        self.present()?;
        let f = OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("guards.lock"))?;
        f.lock().context("cannot lock the protection of the backups")?;
        Ok(f)
    }

    pub fn guard(&self, id: &str) -> Result<Guard> {
        let stored = match fs::read(self.guard_path(id)?) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Guard::default()),
            Err(e) => return Err(e).context("cannot read the protection of the backup"),
        };
        let body = match &self.keys {
            Some(k) => k.open_record("guards", id, &stored).ok(),
            None => Some(stored),
        };
        let read = body.and_then(|b| serde_json::from_slice(&b).ok());
        Ok(read.unwrap_or(Guard { unreadable: true, ..Default::default() }))
    }

    fn write_guard(&self, id: &str, g: &Guard) -> Result<()> {
        let path = self.guard_path(id)?;
        let mut bytes = serde_json::to_vec(g)?;
        if let Some(k) = &self.keys {
            bytes = k.seal_record("guards", id, &bytes)?;
        }
        // Repositories of earlier versions do not have the folder.
        match fs::create_dir(self.dir.join("guards")) {
            Ok(()) => sync_dir(&self.dir)?,
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        self.write(&path, &bytes)
    }

    /// Before the backup has a record. A date that has passed needs nothing.
    pub(crate) fn guard_new(&self, id: &str, until: Option<u64>) -> Result<()> {
        let Some(until) = until.filter(|t| *t > steady()) else { return Ok(()) };
        let _one = self.guarding()?;
        self.write_guard(id, &Guard { until: Some(until), ..Default::default() })
    }

    /// Nobody can delete the backup before `until`, which can be put off later but not brought forward.
    pub fn protect(&self, id: &str, until: u64) -> Result<()> {
        ensure!(until <= steady() + LONGEST, "a backup can be protected for ten years at most");
        ensure!(until > steady(), "that date has already passed");
        let _one = self.guarding()?;
        ensure!(self.manifest_path(id)?.exists(), "backup {id} does not exist");
        let g = self.guard(id)?;
        ensure!(g.until.is_none_or(|t| until >= t), "it is already protected for longer, and that cannot be shortened");
        self.write_guard(id, &Guard { until: Some(until), unreadable: false, ..g })
    }

    /// A copy is protected for at least as long as what it was copied from.
    pub(crate) fn follow_guard(&self, id: &str, until: Option<u64>) -> Result<()> {
        let Some(until) = until.filter(|t| *t > steady()) else { return Ok(()) };
        if self.guard(id)?.until.is_none_or(|t| t < until) { self.protect(id, until) } else { Ok(()) }
    }

    /// Notes that `user` needs the backup, until `leave`.
    pub fn enter(&self, id: &str, user: &str) -> Result<()> {
        let _one = self.guarding()?;
        ensure!(self.manifest_path(id)?.exists(), "backup {id} does not exist");
        let mut g = self.guard(id)?;
        ensure!(!g.unreadable, "the protection of backup {id} cannot be read");
        if g.users.insert(user.into(), now()).is_some() {
            return Ok(());
        }
        self.write_guard(id, &g)
    }

    pub fn leave(&self, id: &str, user: &str) -> Result<()> {
        let _one = self.guarding()?;
        let mut g = self.guard(id)?;
        if g.users.remove(user).is_none() {
            return Ok(());
        }
        if g == Guard::default() { self.drop_guard(id) } else { self.write_guard(id, &g) }
    }

    fn drop_guard(&self, id: &str) -> Result<()> {
        match fs::remove_file(self.guard_path(id)?) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Deletes the record, unless something forbids it. What only it used is freed by `clean`.
    pub fn delete(&self, id: &str) -> Result<()> {
        let path = self.manifest_path(id)?;
        let _one = self.guarding()?;
        if let Some(why) = self.guard(id)?.reason() {
            bail!("Backup {id} cannot be deleted: {why}");
        }
        fs::remove_file(&path).with_context(|| format!("cannot delete backup {id}"))?;
        sync_dir(&self.dir.join("backups"))?;
        let _ = fs::remove_file(self.dir.join("verified").join(format!("{id}.json")));
        self.drop_guard(id)
    }

    /// Those of backups that were never finished. Only while nobody makes one.
    pub(crate) fn clean_guards(&self) -> Result<()> {
        let _one = self.guarding()?;
        let Ok(all) = fs::read_dir(self.dir.join("guards")) else { return Ok(()) };
        for f in all {
            let f = f?;
            if !self.dir.join("backups").join(f.file_name()).exists() {
                fs::remove_file(f.path())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_put_forward_does_not_end_it() {
        assert_eq!(slower(1000, 900, 100), 1000);
        assert_eq!(slower(9_000_000, 900, 100), 1001);
        assert_eq!(slower(500, 900, 100), 500, "nor does it matter that it goes back: it only lasts longer");
        let g = |until| Guard { until: Some(until), ..Default::default() }.reason();
        assert!(g(now() - 5).is_none());
        assert!(g(now() + 90 * DAY).unwrap().contains("90 days") && g(now() + 3700).unwrap().contains("2 hours"));
    }
}
