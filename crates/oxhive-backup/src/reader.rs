//! Reads a disk of a backup at any place, checking everything that it hands over.

use crate::repo::{Backup, CHUNK, Id, Repo, chunks};
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, Mutex};

/// Pieces that are kept in memory for each disk.
const KEPT: usize = 16;

pub struct Reader {
    repo: Arc<Repo>,
    name: String,
    pub size: u64,
    ids: Vec<Id>,
    /// The last ones, the most recent at the end.
    kept: Mutex<Vec<(usize, Arc<Vec<u8>>)>>,
    /// Nothing that is being read is cleaned meanwhile.
    _lock: Box<dyn crate::place::Held>,
}

impl Reader {
    pub fn open(repo: &Arc<Repo>, b: &Backup, disk: &str) -> Result<Self> {
        let lock = repo.shared()?;
        let d = b.disks.iter().find(|d| d.name == disk).with_context(|| format!("the backup has no {disk}"))?;
        Ok(Self { repo: repo.clone(), name: d.name.clone(), size: d.size, ids: repo.index(d)?, kept: Default::default(), _lock: lock })
    }

    /// Parts that were empty, sorted and joined: nothing has to be read to know it.
    pub fn zeros(&self) -> Vec<(u64, u64)> {
        let mut out: Vec<(u64, u64)> = vec![];
        for ((start, end), _) in chunks(self.size).zip(&self.ids).filter(|(_, id)| **id == Id::ZERO) {
            match out.last_mut() {
                Some(l) if l.1 == start => l.1 = end,
                _ => out.push((start, end)),
            }
        }
        out
    }

    /// Somewhere that is not empty.
    pub fn first_data(&self) -> Option<u64> {
        self.ids.iter().position(|id| *id != Id::ZERO).map(|n| (n * CHUNK) as u64)
    }

    fn chunk(&self, n: usize) -> Result<Arc<Vec<u8>>> {
        {
            let mut kept = self.kept.lock().unwrap();
            if let Some(i) = kept.iter().position(|k| k.0 == n) {
                let k = kept.remove(i);
                kept.push(k.clone());
                return Ok(k.1);
            }
        }
        let at = n * CHUNK;
        let data = self.repo.load(&self.ids[n]).with_context(|| format!("{} of the backup cannot be read at {at}", self.name))?;
        ensure!(data.len() as u64 == (self.size - at as u64).min(CHUNK as u64), "{} is damaged at {at}", self.name);
        let data = Arc::new(data);
        let mut kept = self.kept.lock().unwrap();
        if kept.len() == KEPT {
            kept.remove(0);
        }
        kept.push((n, data.clone()));
        Ok(data)
    }

    pub fn read(&self, mut at: u64, mut buf: &mut [u8]) -> Result<()> {
        ensure!(at.checked_add(buf.len() as u64).is_some_and(|end| end <= self.size), "{} ends before that", self.name);
        while !buf.is_empty() {
            let (n, skip) = ((at / CHUNK as u64) as usize, (at % CHUNK as u64) as usize);
            let len = buf.len().min(CHUNK - skip);
            let (now, rest) = buf.split_at_mut(len);
            if self.ids[n] == Id::ZERO {
                now.fill(0);
            } else {
                now.copy_from_slice(&self.chunk(n)?[skip..skip + len]);
            }
            (at, buf) = (at + len as u64, rest);
        }
        Ok(())
    }
}
