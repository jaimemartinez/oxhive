//! Backups that nobody can delete for some days, where whoever keeps them makes sure of it: a storage that locks each object,
//! or another server of ours.
//!
//! A backup uses pieces that older ones wrote, so each new one has to put off their dates. To ask for each piece in each copy
//! would cost more than the storage. So the pieces are locked for longer than the backups, by `slack`, and one is only asked for
//! again when that ran out: once every so many days, whatever the number of copies. Until when each one is locked is written
//! beside them, in `terms/`, so that nobody has to ask one by one. In a server of ours it is that server who reads those files, and
//! who counts, by its own clock.

use crate::key::{hex, random};
use crate::repo::{Disk, Id, MARK, Repo, SPARE};
use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const DAY: u64 = 86400;
/// Nobody can take this back, so a mistake must not last for ten years.
pub const LONGEST_LOCK: u32 = 366;
/// What is offered. An attacker is inside for two weeks before anybody notices, half of the times.
pub const USUAL_LOCK: u32 = 30;
pub(crate) const TERMS: &str = FOLDER;
pub const FOLDER: &str = "terms";
/// Between looking at the pieces and writing the record.
const MARGIN: u64 = 3600;
/// Of pieces in one file: 8 MB.
const IN_ONE: usize = 500_000;
/// More files than these are made one again.
const MANY: usize = 32;
/// Pieces that are asked for although they should be locked, each time.
const SAMPLE: usize = 8;

/// Seconds that a piece is locked for longer than a backup. With more, fewer requests and more space that cannot be freed.
pub fn slack(days: u32) -> u64 {
    u64::from((days / 2).clamp(1, 30)) * DAY
}

/// For how long is what arrives now locked: a backup, and a piece of one.
pub fn spans(days: u32) -> (u64, u64) {
    let d = u64::from(days) * DAY;
    (d, d + slack(days))
}

/// Enough of the name of a piece to tell it apart.
pub type Short = [u8; 16];

pub fn short(id: &[u8; 32]) -> Short {
    *id.first_chunk().expect("it is longer")
}

/// The contents of a file of `terms/`: until when, and which.
pub fn write_terms(all: &[(u64, Vec<Short>)]) -> Vec<u8> {
    let mut out = vec![];
    for (until, ids) in all {
        out.extend_from_slice(&until.to_le_bytes());
        out.extend_from_slice(&(ids.len() as u32).to_le_bytes());
        out.extend(ids.iter().flatten());
    }
    out
}

pub fn read_terms(mut bytes: &[u8]) -> Option<Vec<(u64, Vec<Short>)>> {
    let mut all = vec![];
    while !bytes.is_empty() {
        let (until, rest) = bytes.split_first_chunk::<8>()?;
        let (n, rest) = rest.split_first_chunk::<4>()?;
        let (ids, rest) = rest.split_at_checked((u32::from_le_bytes(*n) as usize).checked_mul(16)?)?;
        all.push((u64::from_le_bytes(*until), ids.as_chunks::<16>().0.to_vec()));
        bytes = rest;
    }
    Some(all)
}

#[derive(Default)]
pub(crate) struct Terms {
    read: bool,
    /// Until when, and when that was written: a piece written after that is another one.
    of: HashMap<Short, (u64, u64)>,
    /// Those of this process that no file says yet.
    unsaved: Vec<(Short, u64)>,
    files: Vec<String>,
}

/// What a cleanup did.
#[derive(Debug, Default, PartialEq)]
pub struct Cleaned {
    pub freed: u64,
    /// Bytes that nothing uses, and that nobody can delete yet.
    pub held: u64,
    /// When the last of those can be deleted.
    pub until: Option<u64>,
}

impl Repo {
    /// Days during which nobody can delete the backups that are added now, if the place makes sure of it.
    pub fn lock_days(&self) -> Result<Option<u32>> {
        self.at.lock_days()
    }

    fn terms_read(&self, t: &mut Terms) -> Result<()> {
        if t.read {
            return Ok(());
        }
        let (files, span) = (self.at.terms()?, spans(self.at.lock_days()?.unwrap_or(0)).1);
        let next = Mutex::new(files.iter());
        let parts = std::thread::scope(|s| {
            let work = || {
                let mut mine = vec![];
                loop {
                    let Some((name, at)) = next.lock().unwrap().next() else { return Ok(mine) };
                    let bytes = match self.at.read(&format!("{TERMS}/{name}")) {
                        // It ended meanwhile.
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        b => b?,
                    };
                    let bytes = match &self.keys {
                        Some(k) if !self.at.counts() => k.open_record(TERMS, name, &bytes).ok(),
                        _ => Some(bytes),
                    };
                    // One that is not understood says nothing: its pieces are asked for again.
                    mine.push((*at, bytes.and_then(|b| read_terms(&b)).unwrap_or_default()));
                }
            };
            let jobs: Vec<_> = (0..16.min(files.len())).map(|_| s.spawn(work)).collect();
            jobs.into_iter().map(|j| j.join().expect("only does I/O")).collect::<Result<Vec<_>>>()
        })?;
        for (at, all) in parts.into_iter().flatten() {
            for (until, ids) in all {
                // A server of ours goes by when it arrived, and not by what somebody wrote in it.
                let until = if self.at.counts() { at + span } else { until };
                for id in ids {
                    let old = t.of.entry(id).or_insert((until, at));
                    *old = (*old).max((until, at));
                }
            }
        }
        (t.files, t.read) = (files.into_iter().map(|f| f.0).collect(), true);
        Ok(())
    }

    /// As far as it is known here. Without knowing it, it may be locked all the same.
    fn piece_until(&self, t: &Terms, id: &Id) -> Option<u64> {
        // The highest is that somebody else wrote it at the same time, and nobody knows how.
        let written = self.at.written(&id.0).filter(|w| *w != u64::MAX);
        let said = t.of.get(&short(&id.0));
        if self.at.counts() {
            // There what was asked for counts whoever wrote it, and what nobody asked not to lock is locked since it arrived.
            let own = written.and_then(|w| Some(w + spans(self.at.lock_days().ok().flatten()?).1));
            return own.max(said.map(|k| k.0));
        }
        said.filter(|k| written.is_some_and(|w| w <= k.1)).map(|k| k.0)
    }

    /// Pieces that have just been written, all of them locked if the place does that.
    pub(crate) fn just_written(&self, names: &[String]) -> Result<()> {
        if self.at.counts() {
            return Ok(());
        }
        let Some(days) = self.at.lock_days()? else { return Ok(()) };
        let mut t = self.terms.lock().unwrap();
        for id in names.iter().filter_map(|n| Id::parse(n.rsplit('/').next()?)) {
            if let Some(at) = self.at.written(&id.0).filter(|w| *w != u64::MAX) {
                // The answer comes a little after the date was put in the request.
                let until = at.saturating_sub(MARGIN / 4) + spans(days).1;
                t.of.insert(short(&id.0), (until, u64::MAX));
                t.unsaved.push((short(&id.0), until));
            }
        }
        Ok(())
    }

    /// Before the record of a backup: nobody can delete now what it needs for as long as the backup itself. Says until when that
    /// is, or nothing if the place does not do it.
    pub(crate) fn keep(&self, disks: &[Disk]) -> Result<Option<u64>> {
        let Some(days) = self.at.lock_days()? else { return Ok(None) };
        let mut ids = HashSet::new();
        for d in disks {
            ids.extend(&d.index);
            ids.extend(self.index(d)?);
        }
        ids.remove(&Id::ZERO);
        let mut t = self.terms.lock().unwrap();
        self.terms_read(&mut t)?;
        let (backup, piece) = spans(days);
        let now = self.at.now();
        let need = now + backup + MARGIN;
        let (good, old): (Vec<Id>, Vec<Id>) = ids.into_iter().partition(|id| self.piece_until(&t, id).is_some_and(|u| u >= need));
        if self.at.counts() {
            for part in old.chunks(IN_ONE) {
                let body = write_terms(&[(now + piece, part.iter().map(|id| short(&id.0)).collect())]);
                self.at.write(&format!("{TERMS}/{}", hex(&random::<12>()?)), &body)?;
            }
            t.of.extend(old.iter().map(|id| (short(&id.0), (now + piece, u64::MAX))));
            return Ok(Some(now + backup));
        }
        // Without these two nothing opens the rest.
        for f in [MARK, SPARE] {
            if self.at.locked_until(f)?.is_none_or(|u| u < need) {
                self.at.retain(&[f.into()], now + piece)?;
            }
        }
        self.renew(&mut t, &old, now + piece)?;
        // What is written beside says what was asked for. The storage says what there is.
        let mut sample = vec![];
        for _ in 0..SAMPLE.min(good.len()) {
            sample.push(good[u32::from_le_bytes(random()?) as usize % good.len()]);
        }
        for id in sample {
            let until = self.at.locked_until(&Self::chunk_name(&id))?;
            if until.is_none_or(|u| u < now + backup) {
                t.of.clear();
                self.renew(&mut t, &good, now + piece)?;
                let until = self.at.locked_until(&Self::chunk_name(&id))?;
                ensure!(until.is_some_and(|u| u >= now + backup), "the storage does not lock any more what is asked for");
                break;
            }
        }
        self.save_terms(&mut t, now)?;
        Ok(Some(now + backup))
    }

    fn renew(&self, t: &mut Terms, ids: &[Id], until: u64) -> Result<()> {
        self.at.retain(&ids.iter().map(Self::chunk_name).collect::<Vec<_>>(), until)?;
        for id in ids {
            t.of.insert(short(&id.0), (until, u64::MAX));
            t.unsaved.push((short(&id.0), until));
        }
        Ok(())
    }

    fn save_terms(&self, t: &mut Terms, now: u64) -> Result<()> {
        if t.unsaved.is_empty() {
            return Ok(());
        }
        let mut old = vec![];
        if t.files.len() >= MANY {
            old = std::mem::take(&mut t.files);
            t.unsaved = self.stored()?.keys().filter_map(|id| Some((short(&id.0), self.piece_until(t, id).filter(|u| *u > now)?))).collect();
        }
        // Those that end on the same day go together, with the date of the first one.
        let mut all = std::mem::take(&mut t.unsaved);
        all.sort_by_key(|(_, u)| *u);
        for part in all.chunks(IN_ONE) {
            let groups: Vec<(u64, Vec<Short>)> = part.chunk_by(|a, b| a.1 / DAY == b.1 / DAY).map(|g| (g[0].1, g.iter().map(|x| x.0).collect())).collect();
            let (name, mut body) = (hex(&random::<12>()?), write_terms(&groups));
            if let Some(k) = &self.keys {
                body = k.seal_record(TERMS, &name, &body)?;
            }
            self.at.write(&format!("{TERMS}/{name}"), &body)?;
            t.files.push(name);
        }
        for name in old {
            // The dates only matter for what is asked for: with one that stays nothing is lost.
            let _ = self.at.remove(&format!("{TERMS}/{name}"));
        }
        Ok(())
    }

    /// Whether nobody can delete that piece now, and until when, without asking.
    pub(crate) fn held_pieces(&self) -> Result<impl Fn(&Id) -> Option<u64> + '_> {
        let mut t = Terms::default();
        self.terms_read(&mut t)?;
        let now = self.at.now();
        Ok(move |id: &Id| self.piece_until(&t, id).filter(|u| *u > now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dates_come_back_as_they_were_written() {
        let all = vec![(7, vec![[1; 16], [2; 16]]), (u64::MAX, vec![]), (9, vec![[3; 16]])];
        assert_eq!(read_terms(&write_terms(&all)), Some(all.clone()));
        let bytes = write_terms(&all);
        assert!((1..bytes.len()).filter(|n| read_terms(&bytes[..*n]).is_some()).count() == 2, "only between one and the next");
        assert!(read_terms(&[0xff; 12]).is_none());
    }

    #[test]
    fn pieces_are_locked_for_longer_than_backups() {
        assert_eq!([1, 2, 30, 60, 366].map(|d| slack(d) / DAY), [1, 1, 15, 30, 30]);
        assert!((1..=LONGEST_LOCK).all(|d| slack(d) > 2 * MARGIN));
    }
}
