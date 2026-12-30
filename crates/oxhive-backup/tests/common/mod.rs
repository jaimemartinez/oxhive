#![allow(dead_code)] // each test file uses a part

use oxhive_backup::{Backup, CHUNK, Confirmed, Cost, Meta, RecoveryKey, Repo, Secret, Source};
use std::fs;
use std::path::{Path, PathBuf};

/// The tests of `encrypted.rs` use encrypted repositories.
pub const ENCRYPTED: bool = matches!(env!("CARGO_CRATE_NAME").as_bytes(), b"encrypted");
/// Nearly free: there is nothing to protect here.
pub const CHEAP: Cost = Cost { memory_kib: 8, passes: 1 };

pub fn secret(text: &str) -> Secret {
    Secret::parse(&format!("only for tests {text}")).unwrap()
}

/// A recovery key and its text.
pub fn recovery() -> (Confirmed, String) {
    let key = RecoveryKey::generate().unwrap();
    let text = key.reveal().to_string();
    (key.confirm(&text).unwrap(), text)
}

pub fn encrypted(dir: &Path, passphrase: &str) -> Repo {
    if dir.join("format.json").exists() {
        return Repo::open_existing(dir, Some(&secret(passphrase))).unwrap();
    }
    Repo::create_encrypted(dir, &secret(passphrase), &recovery().0, CHEAP).unwrap()
}

pub fn open(dir: &Path) -> Repo {
    if ENCRYPTED { encrypted(dir, "a") } else { Repo::open(dir).unwrap() }
}

/// `Repo` has no `Debug`, so that keys never end up in a log.
pub fn error<T>(r: anyhow::Result<T>) -> String {
    format!("{:#}", r.err().expect("it had to fail"))
}

pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("oxhive-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        Self(p)
    }

    pub fn chunks(&self) -> Vec<PathBuf> {
        let shards = fs::read_dir(self.0.join("chunks")).unwrap();
        shards.flat_map(|s| fs::read_dir(s.unwrap().path()).unwrap()).map(|f| f.unwrap().path()).collect()
    }

    /// All the pieces, also those that have no name yet.
    pub fn left(&self) -> usize {
        self.chunks().len() + fs::read_dir(self.0.join("tmp")).unwrap().count()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A test beside this one that starts a process keeps for an instant the locks that were open.
pub fn cleaned(r: &Repo) -> u64 {
    let start = std::time::Instant::now();
    loop {
        match r.clean().unwrap() {
            Some(n) => return n,
            None => assert!(start.elapsed().as_secs() < 10, "somebody uses it"),
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub fn meta() -> Meta {
    Meta { owner: "100".into(), label: "test".into(), automatic: false, config: serde_json::json!({ "a": 1 }) }
}

pub fn source(data: &[u8]) -> Source<'_> {
    Source {
        name: "disk-0".into(),
        size: data.len() as u64,
        zeros: vec![],
        base: None,
        read: Box::new(move |at, buf| {
            buf.copy_from_slice(&data[at as usize..at as usize + buf.len()]);
            Ok(())
        }),
    }
}

pub fn save(r: &Repo, data: &[u8]) -> Backup {
    r.create(meta(), vec![source(data)], &mut |_| Ok(())).unwrap()
}

pub fn verify(r: &Repo, id: &str) -> usize {
    r.verify(id, &mut |_| Ok(())).unwrap().damage.len()
}

/// Pseudo-random, so it does not compress; `seed` tells the chunks apart.
pub fn noise(chunks: usize, seed: u64) -> Vec<u8> {
    let mut out = vec![0; chunks * CHUNK];
    let mut h = blake3::Hasher::new();
    h.update(&seed.to_le_bytes());
    h.finalize_xof().fill(&mut out);
    out
}

pub fn flip(path: &Path, at: usize) {
    let mut b = fs::read(path).unwrap();
    let at = at.min(b.len() - 1);
    b[at] ^= 1;
    fs::write(path, b).unwrap();
}
