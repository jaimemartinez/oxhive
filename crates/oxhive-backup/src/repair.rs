//! Puts back what a backup lacks, from wherever it is still the same.
//!
//! The name of each piece says what it had, so nothing else can take its place: it does not matter how much
//! the place that it comes from has changed since, nor whether it is to be trusted.

use crate::CHUNK;
use crate::repo::{Backup, Disk, Id, Repo, Report, Writer, batch, chunks};
use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Pieces that each list names.
const LISTED: usize = CHUNK / 32;

/// Fills with what the disk of that name has there, and says whether there is such a place.
pub type ReadAt<'a> = dyn FnMut(&str, u64, &mut [u8]) -> Result<bool> + 'a;

/// What has to be put back in a repository.
struct Mender<'a> {
    w: Writer<'a>,
    stored: HashSet<Id>,
    back: HashSet<Id>,
}

impl<'a> Mender<'a> {
    fn new(repo: &'a Repo) -> Result<Self> {
        if repo.far() {
            // There what was found damaged is replaced only if it is older, and the clock of the storage counts seconds.
            std::thread::sleep(Duration::from_millis(1100));
        }
        // Those that were set aside are not among them.
        let stored = repo.stored()?.into_keys().collect();
        Ok(Self { w: Writer { repo, known: HashSet::new(), listed: false, new: vec![], batch: batch()?, added: 0, again: 0 }, stored, back: HashSet::new() })
    }

    fn lacks(&self, id: &Id) -> bool {
        *id != Id::ZERO && !self.stored.contains(id) && !self.back.contains(id)
    }

    /// Only if it is that piece.
    fn put(&mut self, id: &Id, data: &[u8]) -> Result<bool> {
        let same = self.w.repo.name(data) == *id;
        if same {
            self.w.put(data)?;
            self.back.insert(*id);
        }
        Ok(same)
    }

    /// The lists that it lacks: of each one the disk, and which of its lists it is.
    fn lists(&self, b: &Backup) -> Vec<(usize, usize, Id)> {
        let all = b.disks.iter().enumerate().flat_map(|(n, d)| d.index.iter().enumerate().map(move |(k, id)| (n, k, *id)));
        all.filter(|(_, _, id)| self.lacks(id)).collect()
    }

    /// The pieces that it lacks, of those lists that can be read.
    fn pieces(&self, b: &Backup) -> Vec<(usize, (u64, u64), Id)> {
        let mut out = vec![];
        for (n, d) in b.disks.iter().enumerate() {
            for (k, ids) in read_lists(self.w.repo, d).into_iter().enumerate() {
                let places = chunks(d.size).skip(k * LISTED);
                out.extend(ids.into_iter().flatten().zip(places).filter(|(id, _)| self.lacks(id)).map(|(id, at)| (n, at, id)));
            }
        }
        out
    }
}

/// Each list by itself: one that is lost says nothing of the others.
fn read_lists(repo: &Repo, d: &Disk) -> Vec<Option<Vec<Id>>> {
    d.index.iter().map(|id| Some(repo.load_index(id).ok()?.as_chunks::<32>().0.iter().map(|c| Id(*c)).collect())).collect()
}

impl Repo {
    /// Puts back what the backup `id` lacks and `other` still has, and says which pieces. It has to be verified
    /// again afterwards. The two can have different keys. `progress` can stop it.
    pub fn repair_from(&self, id: &str, other: &Repo, progress: &mut dyn FnMut() -> Result<()>) -> Result<HashSet<Id>> {
        ensure!(self.dir.canonicalize()? != other.dir.canonicalize()?, "a repository cannot repair itself");
        let _locks = (self.shared()?, other.shared()?);
        let (b, origin) = self.record(id)?;
        let mut m = Mender::new(self)?;
        let lists = m.lists(&b);
        if self.encrypted() || other.encrypted() {
            self.repair_renamed(&b, &origin, other, &mut m, &lists, progress)?;
        } else {
            for (_, _, id) in &lists {
                progress()?;
                if let Ok(data) = other.load(id) {
                    m.put(id, &data)?;
                }
            }
            m.w.sync()?;
            for (_, _, id) in m.pieces(&b) {
                progress()?;
                if m.lacks(&id) && let Ok(data) = other.load(&id) {
                    m.put(&id, &data)?;
                }
            }
        }
        m.w.sync()?;
        Ok(std::mem::take(&mut m.back))
    }

    /// Each repository names the pieces with its own key. A backup and its copy list the same ones in the same
    /// order, and that says which one is which.
    fn repair_renamed(&self, b: &Backup, origin: &str, other: &Repo, m: &mut Mender, lists: &[(usize, usize, Id)], progress: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        let theirs: HashMap<String, Backup> = other.ids()?.iter().filter_map(|id| other.record(id).ok()).map(|(b, o)| (o, b)).collect();
        // With this one first: it is the only one that has everything.
        let mut pairs: Vec<(Backup, &Backup)> = theirs.get(origin).map(|t| (b.clone(), t)).into_iter().collect();
        for id in self.ids()? {
            if id != b.id && let Ok((mine, o)) = self.record(&id) && let Some(t) = theirs.get(&o) {
                pairs.push((mine, t));
            }
        }
        let each = |m: &mut dyn FnMut(Id, Id)| {
            for (mine, copy) in &pairs {
                for (x, y) in mine.disks.iter().zip(&copy.disks).filter(|(x, y)| x.size == y.size) {
                    for (x, y) in read_lists(self, x).into_iter().zip(read_lists(other, y)) {
                        x.into_iter().flatten().zip(y.into_iter().flatten()).for_each(|(x, y)| m(x, y));
                    }
                }
            }
        };
        if !lists.is_empty() && let Some(copy) = theirs.get(origin) {
            // What each of theirs is called here, so as to read only those that nobody else has.
            let mut names = HashMap::from([(Id::ZERO, Id::ZERO)]);
            each(&mut |x, y| _ = names.insert(y, x));
            for (n, k, id) in lists {
                let Some(ids) = copy.disks.get(*n).and_then(|d| Some(other.load_index(d.index.get(*k)?).ok()?.as_chunks::<32>().0.to_vec())) else { continue };
                let mut list = Vec::with_capacity(ids.len() * 32);
                for y in ids.into_iter().map(Id) {
                    progress()?;
                    let known = names.get(&y).copied().filter(|x| !m.lacks(x));
                    let x = match known {
                        Some(x) => x,
                        None => {
                            // Without it there is no list, but what was put back until here serves.
                            let Ok(data) = other.load(&y) else { break };
                            let x = self.name(&data);
                            if m.lacks(&x) {
                                m.put(&x, &data)?;
                            }
                            names.insert(y, x);
                            x
                        }
                    };
                    list.extend_from_slice(&x.0);
                }
                m.put(id, &list)?;
            }
            m.w.sync()?;
        }
        let wanted: HashSet<Id> = m.pieces(b).into_iter().map(|(_, _, id)| id).collect();
        if wanted.is_empty() {
            return Ok(());
        }
        let mut from: HashMap<Id, Id> = HashMap::new();
        each(&mut |x, y| if wanted.contains(&x) { from.entry(x).or_insert(y); });
        for (x, y) in from {
            progress()?;
            if let Ok(data) = other.load(&y) {
                m.put(&x, &data)?;
            }
        }
        Ok(())
    }

    /// The same with what a disk has now. The lists are not in any disk.
    pub fn repair_with(&self, id: &str, read: &mut ReadAt) -> Result<HashSet<Id>> {
        let _lock = self.shared()?;
        let b = self.get(id)?;
        let mut m = Mender::new(self)?;
        let mut buf = vec![0; CHUNK];
        for (n, (start, end), id) in m.pieces(&b) {
            let buf = &mut buf[..(end - start) as usize];
            // It may be in several places, and only one of them the same as it was.
            if m.lacks(&id) && read(&b.disks[n].name, start, buf)? {
                m.put(&id, buf)?;
            }
        }
        m.w.sync()?;
        Ok(std::mem::take(&mut m.back))
    }

    /// Reads what `before` found damaged or could not read, and not what it read well a moment ago.
    pub fn verify_repaired(&self, id: &str, before: &Report, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<Report> {
        self.verify_after(id, Some((before.read.clone(), before.rest_at)), progress)
    }
}
