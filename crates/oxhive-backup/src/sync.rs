//! Copies of backups in another repository.

use crate::key::hex;
use crate::repo::{Backup, Disk, Id, Repo, Writer, batch, chunks};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct Selection {
    /// Empty means all.
    pub owners: Vec<String>,
    /// How many of each owner, starting with the newest.
    pub newest: Option<usize>,
    /// Allows copying from an encrypted repository to one that is not.
    pub decrypt: bool,
    /// Those that need not be locked, as they are replaced by newer ones all the time: it would only fill the place.
    pub loose: Option<fn(&Backup) -> bool>,
}

/// Progress of the backup being copied, in bytes of its disks.
#[derive(Debug)]
pub struct Step<'a> {
    pub backup: &'a str,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Default)]
pub struct Synced {
    /// As they are in the destination.
    pub copied: Vec<Backup>,
    /// Ids in the destination of the copies that lacked something and are whole again.
    pub repaired: Vec<String>,
    pub already: usize,
    /// Backups of the source that cannot be read, and why. The others are copied anyway.
    pub failed: Vec<(String, anyhow::Error)>,
    /// Bytes written to the destination.
    pub added: u64,
    /// Chunks that did not arrive the first time, to a storage far away.
    pub again: usize,
}

impl Synced {
    /// Nobody would know otherwise that the storage, or the way to it, is what makes it slow.
    pub fn resent(&self) -> Option<String> {
        match self.again {
            0 => None,
            1 => Some("1 piece was sent again: the first time the storage or the network failed".into()),
            n => Some(format!("{n} pieces were sent again: the first time the storage or the network failed")),
        }
    }
}

impl Repo {
    /// Whether there is a copy of the backup with this origin.
    pub fn has_origin(&self, origin: &str) -> Result<bool> {
        Ok(self.ids()?.iter().any(|id| self.record(id).is_ok_and(|(_, o)| o == origin)))
    }

    /// Copies to `to` the selected backups it lacks, newest first, and repairs the copies with
    /// missing chunks. It never deletes anything. The marks that stop the rules go too. `progress` can cancel by failing; calling this
    /// again goes on from there.
    pub fn sync(&self, to: &Repo, what: &Selection, progress: &mut dyn FnMut(Step) -> Result<()>) -> Result<Synced> {
        ensure!(!self.is(to)?, "the source and the destination are the same repository");
        ensure!(
            !self.encrypted() || to.encrypted() || what.decrypt,
            "the destination is not encrypted, and the source is: that must be allowed explicitly (--decrypt)"
        );
        let locks = (self.shared()?, to.shared().context("cannot use the destination")?);
        // First: what comes after may take hours, and whoever uses the destination may delete meanwhile.
        for (whose, why) in self.holds()? {
            to.hold(&whose, &why)?;
        }
        let mut out = Synced::default();
        let mut from = vec![];
        for id in self.ids()? {
            match self.record(&id) {
                Ok(r) => from.push(r),
                Err(_) if !self.has(&id)? => {}
                Err(e) if self.is_away(&e) => return Err(e),
                Err(e) => out.failed.push((id, e)),
            }
        }
        from.sort_by(|(a, _), (b, _)| (b.created, &b.id).cmp(&(a.created, &a.id)));
        let copies: HashMap<String, Backup> = to.ids()?.iter().filter_map(|id| to.record(id).ok()).map(|(b, o)| (o, b)).collect();
        let known = to.usable()?;
        let mut c = Copy { from: self, w: Writer { repo: to, known, listed: true, new: vec![], batch: batch()?, added: 0, again: 0, loose: false }, names: HashMap::new() };
        for (b, origin) in &from {
            if !c.same_names()
                && let Some(copy) = copies.get(origin)
            {
                c.learn(b, copy);
            }
        }
        let mut count: HashMap<&str, usize> = HashMap::new();
        for (b, origin) in &from {
            let n = count.entry(&b.meta.owner).or_default();
            *n += 1;
            if what.newest.is_some_and(|max| *n > max) || !(what.owners.is_empty() || what.owners.contains(&b.meta.owner)) {
                continue;
            }
            let copy = copies.get(origin);
            let until = self.guard(&b.id)?.until;
            if let Some(copy) = copy {
                to.follow_guard(&copy.id, until)?;
            }
            if copy.is_some_and(|copy| c.whole(copy)) {
                out.already += 1;
                continue;
            }
            let loose = what.loose.is_some_and(|f| f(b));
            c.w.loose = loose;
            to.at.loose(c.w.batch, loose);
            let before = c.w.added;
            let disks = match c.disks(b, progress)? {
                Ok(d) => d,
                Err(e) if self.is_away(&e) => return Err(e),
                Err(e) => {
                    out.failed.push((b.id.clone(), e));
                    continue;
                }
            };
            c.w.sync()?;
            progress(Step { backup: &b.id, done: 1, total: 1 })?;
            if let Some(copy) = copy {
                let same = copy.disks.iter().map(|d| &d.index).eq(disks.iter().map(|d| &d.index));
                ensure!(same, "backup {} is not the same in the destination as {}", copy.id, b.id);
                out.repaired.push(copy.id.clone());
                continue;
            }
            // Those of one second stay in their order: their names have the fraction first.
            let part = b.id.rsplit('-').next().filter(|t| t.len() >= 16 && t.bytes().all(|c| c.is_ascii_hexdigit())).map_or("", |t| &t[..8]);
            let tag = format!("{part}{}", &hex(&to.name(origin.as_bytes()).0)[..16]);
            let id = match to.encrypted() {
                true => format!("{}-{tag}", b.created),
                false => format!("{}-{}-{tag}", b.meta.owner, b.created),
            };
            // If there is a record with this name, it is this same copy, but damaged.
            if to.record(&id).is_ok() {
                bail!("the destination has another backup called {id}");
            }
            let made = Backup { format: to.format(), id, disks, added: c.w.added - before, origin: Some(origin.clone()), ..b.clone() };
            let locked = if loose { None } else { to.keep(&made.disks)? };
            locks.1.check()?;
            // An earlier version of this program goes by the first one, and the place by the second.
            to.guard_new(&made.id, until.max(locked))?;
            to.write_record(&made, loose)?;
            if locked.is_some() {
                let there = to.at.locked_until(&Self::record_name(&made.id)?)?;
                // The two clocks may round in another way.
                ensure!(there.map(|t| t + 60) >= locked, "the copy {} was made, but the place does not lock it any more", made.id);
            }
            out.copied.push(made);
        }
        (out.added, out.again) = (c.w.added, c.w.again);
        Ok(out)
    }

}

struct Copy<'a> {
    from: &'a Repo,
    w: Writer<'a>,
    /// Chunk of the source → the same one in the destination, where another key names it.
    names: HashMap<Id, Id>,
}

impl Copy<'_> {
    fn same_names(&self) -> bool {
        !self.from.encrypted() && !self.w.repo.encrypted()
    }

    /// A backup and its copy list the same chunks in the same order. That tells which ones are
    /// there without reading the data.
    fn learn(&mut self, b: &Backup, copy: &Backup) {
        for (x, y) in b.disks.iter().zip(&copy.disks) {
            if let (Ok(x), Ok(y)) = (self.from.index(x), self.w.repo.index(y))
                && x.len() == y.len()
            {
                self.names.extend(x.into_iter().zip(y));
            }
        }
    }

    fn whole(&self, copy: &Backup) -> bool {
        let has = |id: &Id| *id == Id::ZERO || self.w.known.contains(id);
        copy.disks.iter().all(|d| d.index.iter().all(has) && self.w.repo.index(d).is_ok_and(|ids| ids.iter().all(has)))
    }

    /// The outer error stops everything: the destination or a cancellation. The inner one is
    /// about this backup in the source.
    fn disks(&mut self, b: &Backup, progress: &mut dyn FnMut(Step) -> Result<()>) -> Result<Result<Vec<Disk>>> {
        let indexes: Vec<Vec<Id>> = match b.disks.iter().map(|d| self.from.index(d)).collect() {
            Ok(i) => i,
            Err(e) => return Ok(Err(e)),
        };
        let used = |(d, ids): (&Disk, &Vec<Id>)| -> u64 {
            chunks(d.size).zip(ids).filter(|(_, id)| **id != Id::ZERO).map(|((s, e), _)| e - s).sum()
        };
        let total = b.disks.iter().zip(&indexes).map(used).sum();
        let (mut done, mut disks) = (0, vec![]);
        for (d, ids) in b.disks.iter().zip(indexes) {
            let mut list = Vec::with_capacity(ids.len() * 32);
            for ((start, end), id) in chunks(d.size).zip(ids) {
                if id == Id::ZERO {
                    list.extend_from_slice(&id.0);
                    continue;
                }
                let there = if self.same_names() { Some(id) } else { self.names.get(&id).copied() };
                let new = match there.filter(|n| self.w.known.contains(n)) {
                    Some(n) => n,
                    None => {
                        let data = match self.from.load(&id) {
                            Ok(data) if data.len() as u64 == end - start => data,
                            Ok(_) => return Ok(Err(anyhow::anyhow!("{} is damaged at {start}", d.name))),
                            Err(e) => return Ok(Err(self.from.wrong(e, format!("{} is damaged at {start}", d.name)))),
                        };
                        self.w.put(&data).context("cannot write to the destination")?
                    }
                };
                self.names.insert(id, new);
                list.extend_from_slice(&new.0);
                done += end - start;
                progress(Step { backup: &b.id, done, total })?;
            }
            let index = list.chunks(crate::CHUNK).map(|c| self.w.put(c)).collect::<Result<_>>();
            disks.push(Disk { name: d.name.clone(), size: d.size, index: index.context("cannot write to the destination")? });
        }
        Ok(Ok(disks))
    }
}
