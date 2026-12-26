//! Node identity and keys, in files only their owner can read.

use crate::storage;
use crate::model::{Gone, PublicKey, NodeSpec, Peer, Secret, to_hex, from_hex};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Identity {
    pub id: u64,
    pub data: NodeSpec,
    pub private: Secret,
    pub public: PublicKey,
    /// Key shared by the whole cluster.
    pub psk: Secret,
    /// Nodes known when joining: they let us accept the leader before we have the state.
    pub seeds: BTreeMap<u64, Peer>,
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("the system provides no random numbers");
    b
}

/// A node's (private, public) key pair.
pub fn generate_keys() -> (Secret, PublicKey) {
    let k = snow::Builder::new(crate::noise::PATTERN.parse().expect("valid pattern"))
        .generate_keypair()
        .expect("the system provides no random numbers");
    (Secret(k.private.try_into().unwrap()), PublicKey(k.public.try_into().unwrap()))
}

fn node_path(data: &Path) -> PathBuf {
    data.join("node.json")
}

/// Whether this directory belongs to a node of a cluster.
pub fn node_exists(data: &Path) -> bool {
    node_path(data).exists()
}

pub fn log_path(data: &Path) -> PathBuf {
    data.join("raft.redb")
}

/// Beside the log, once this node knows that it was taken out of the cluster.
pub fn removed_path(log: &Path) -> PathBuf {
    log.with_extension("removed.json")
}

pub fn removed(log: &Path) -> Result<Option<Gone>> {
    match std::fs::read(removed_path(log)) {
        Ok(b) => Ok(Some(serde_json::from_slice(&b).context("the note that says that this node was removed is damaged")?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("cannot read whether this node was removed"),
    }
}

/// What a node that was removed had of its cluster is kept in a folder of its own, so that it can be in another one.
pub fn put_aside(dir: &Path) -> Result<()> {
    if removed(&log_path(dir))?.is_none() {
        return Ok(());
    }
    let n = (1..).find(|n| !dir.join(format!("left-{n}")).exists()).context("no name is free")?;
    let to = dir.join(format!("left-{n}"));
    std::fs::create_dir(&to)?;
    // The note goes last: until then it is tried again.
    for f in [node_path(dir), log_path(dir), removed_path(&log_path(dir))] {
        match std::fs::rename(&f, to.join(f.file_name().context("without a name")?)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// The highest epoch with which this node started a protected machine, in any cluster. The VM manager keeps them beside this folder.
pub fn highest_epoch(dir: &Path) -> u64 {
    let read = |p: PathBuf| serde_json::from_slice::<serde_json::Value>(&std::fs::read(p).ok()?).ok()?["epoch"].as_u64();
    let all = dir.parent().and_then(|d| std::fs::read_dir(d.join("protected")).ok());
    all.into_iter().flatten().flatten().filter_map(|e| read(e.path())).max().unwrap_or(0)
}

/// Where the numbers of a new log begin: a millisecond has fewer entries than numbers, so a new one is above any before it.
pub fn new_index(dir: &Path) -> Result<u64> {
    let clock = std::time::SystemTime::now();
    // A clock without a battery goes back years, and then the numbers of an old cluster would be above these.
    let built = std::env::current_exe().and_then(|p| p.metadata()).and_then(|m| m.modified());
    ensure!(!built.is_ok_and(|b| clock < b), "the clock of this computer is wrong: it is before the day this program was made. Set it, and try again");
    let ms = clock.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    Ok(ms.max(highest_epoch(dir) + 1))
}

pub fn token_path(data: &Path) -> PathBuf {
    data.join("api.token")
}

/// Atomic, durable write; on Unix, with mode 0600 from the very start.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().context("path without a directory")?)?.sync_all()?;
    Ok(())
}

impl Identity {
    pub fn founder(data: NodeSpec) -> Self {
        let (private, public) = generate_keys();
        Self { id: 1, data, private, public, psk: Secret(random_bytes()), seeds: BTreeMap::new() }
    }

    pub fn peer(&self) -> Peer {
        Peer { address: self.data.address.clone(), key: self.public }
    }

    /// Fails if the directory already belongs to a cluster.
    pub fn ensure_unused(dir: &Path) -> Result<()> {
        if removed(&log_path(dir))?.is_some() {
            return Ok(());
        }
        ensure!(
            !node_path(dir).exists() && !log_path(dir).exists(),
            "this directory already holds cluster data; use another one"
        );
        Ok(())
    }

    /// `node.json` is written last: if it exists, so does everything else. `above` is only for the first node.
    pub fn save(&self, dir: &Path, above: Option<u64>) -> Result<()> {
        Self::ensure_unused(dir)?;
        put_aside(dir)?;
        match above {
            Some(n) => storage::create_above(&log_path(dir), n, self.id, self.peer())?,
            None => storage::create(&log_path(dir))?,
        }
        write_private(&token_path(dir), to_hex(&random_bytes::<32>()).as_bytes())?;
        write_private(&node_path(dir), &serde_json::to_vec_pretty(self)?)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let bytes = std::fs::read(node_path(dir))
            .context("this node does not belong to a cluster: run `init` or `join` first")?;
        if !log_path(dir).exists() {
            bail!("raft.redb is missing: starting without it could split the cluster. Restore it or join the node again");
        }
        // Without serde's detail, which could quote the contents.
        serde_json::from_slice(&bytes).ok().context("node.json is damaged")
    }
}

pub const INVITE_ID_LEN: usize = 8;

/// Single-use invite. Whoever holds it can join: it is a secret.
#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    pub id: [u8; INVITE_ID_LEN],
    pub secret: Secret,
    pub peer: Peer,
}

const PREFIX: &str = "oxh1-";

impl Invite {
    pub fn text(&self) -> String {
        let parts = [&self.id[..], &self.secret.0, &self.peer.key.0, self.peer.address.as_bytes()];
        format!("{PREFIX}{}", to_hex(&parts.concat()))
    }

    pub fn parse(s: &str) -> Result<Self> {
        let b = s.trim().strip_prefix(PREFIX).and_then(from_hex).filter(|b| b.len() > 72);
        let b = b.context("the invite is not valid: copy all of it")?;
        let peer = Peer { key: PublicKey(b[40..72].try_into()?), address: String::from_utf8(b[72..].to_vec())? };
        ensure!(crate::model::valid_address(&peer.address), "the invite is not valid: copy all of it");
        Ok(Self { id: b[..8].try_into()?, secret: Secret(b[8..40].try_into()?), peer })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_round_trip() {
        let peer = Peer { address: "[::1]:7000".into(), key: generate_keys().1 };
        let i = Invite { id: random_bytes(), secret: Secret(random_bytes()), peer };
        let t = i.text();
        assert!(Invite::parse(&t).unwrap() == i);
        for bad in ["", "oxh1-", "oxh1-zz", &t[..60], &t[..t.len() - 1]] {
            assert!(Invite::parse(bad).is_err());
        }
    }

    #[test]
    fn save_load_and_never_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let data = NodeSpec {
            name: "a".into(),
            address: "a:1".into(),
            domain: "d".into(),
            capacity: Default::default(),
        };
        let i = Identity::founder(data);
        i.save(d.path(), Some(7)).unwrap();
        assert_eq!(storage::last_known(&log_path(d.path())).unwrap().0, 7);
        assert_eq!(Identity::load(d.path()).unwrap().psk, i.psk);
        assert!(i.save(d.path(), None).is_err());
        assert!(!format!("{i:?}").contains(&to_hex(&i.psk.0)));
        #[cfg(unix)]
        for f in ["node.json", "api.token"] {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d.path().join(f)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_file(log_path(d.path())).unwrap();
        assert!(Identity::load(d.path()).is_err());
    }
}
