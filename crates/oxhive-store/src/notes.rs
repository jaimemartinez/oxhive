//! Small texts that every node of a location keeps, such as the configuration of a machine that
//! another node may have to start. Each one has an epoch, which belongs to a single writer, and
//! within it a number that grows. It is kept once more than half of the nodes have it, and read by
//! asking more than half: the highest one counts.

use crate::daemon::save;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const MAX_NOTE: usize = 2 << 20;
const MAX_NOTES: usize = 8000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub name: String,
    pub epoch: u64,
    pub turn: u64,
    pub text: String,
}

impl Note {
    pub fn newer(&self, old: &Self) -> bool {
        (self.epoch, self.turn) > (old.epoch, old.turn)
    }
}

pub fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Those of a location in this node.
pub struct Notes(PathBuf);

impl Notes {
    pub fn of(store: &Path, pool: &str) -> Self {
        Self(store.join("notes").join(pool))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}.json"))
    }

    pub fn get(&self, name: &str) -> io::Result<Option<Note>> {
        match std::fs::read(self.file(name)) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| io::Error::other(format!("damaged file {}: {e}", self.file(name).display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn names(&self) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(&self.0) else { return vec![] };
        dir.flatten().filter_map(|f| Some(f.file_name().to_str()?.strip_suffix(".json")?.to_string())).filter(|n| valid(n)).collect()
    }

    /// False if there is a newer one. A repeated one is well kept. One at a time. If the one that is
    /// here is damaged it may have been newer, so no other one takes its place: see `mend`.
    pub fn put(&self, note: &Note) -> io::Result<bool> {
        if !valid(&note.name) || note.text.len() > MAX_NOTE {
            return Err(io::Error::other("invalid note"));
        }
        match self.get(&note.name)? {
            Some(old) if old == *note => return Ok(true),
            Some(old) if !note.newer(&old) => return Ok(false),
            None if self.names().len() >= MAX_NOTES => return Err(io::Error::other("there are too many notes")),
            _ => {}
        }
        std::fs::create_dir_all(&self.0)?;
        save(&self.file(&note.name), note)?;
        Ok(true)
    }

    /// Puts in the place of a damaged one what more than half of the nodes, without this one, say.
    pub fn mend(&self, name: &str, latest: Option<&Note>) -> io::Result<()> {
        match (self.get(name), latest) {
            (Ok(_), _) => Ok(()),
            (Err(_), Some(n)) => save(&self.file(name), n),
            (Err(_), None) => std::fs::remove_file(self.file(name)),
        }
    }

    pub fn remove(&self, name: &str) {
        let _ = std::fs::remove_file(self.file(name));
    }

    pub fn forget(&self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_one_stays() {
        let dir = std::env::temp_dir().join(format!("oxhive-notes-{:x}", crate::random().unwrap()));
        let notes = Notes::of(&dir, "p1");
        let note = |epoch, turn, text: &str| Note { name: "machine-1".into(), epoch, turn, text: text.into() };
        assert!(notes.get("machine-1").unwrap().is_none());
        assert!(notes.put(&note(3, 1, "a")).unwrap() && notes.put(&note(3, 1, "a")).unwrap());
        assert!(!notes.put(&note(3, 1, "b")).unwrap() && !notes.put(&note(2, 9, "b")).unwrap());
        assert!(notes.put(&note(3, 2, "c")).unwrap() && notes.put(&note(4, 0, "d")).unwrap());
        assert_eq!((notes.get("machine-1").unwrap(), notes.names()), (Some(note(4, 0, "d")), vec!["machine-1".to_string()]));
        std::fs::write(notes.file("machine-1"), b"{").unwrap();
        // It may have been newer than any other one.
        assert!(notes.get("machine-1").is_err() && notes.put(&note(5, 0, "e")).is_err());
        notes.mend("machine-1", Some(&note(5, 0, "e"))).unwrap();
        notes.mend("machine-1", None).unwrap();
        assert_eq!(notes.get("machine-1").unwrap(), Some(note(5, 0, "e")));
        assert!(notes.put(&Note { name: "../x".into(), ..note(1, 1, "") }).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
