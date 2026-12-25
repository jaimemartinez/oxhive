//! What the node keeps: the keys of its locations, wrapped with its own, and that one wrapped with
//! whatever opens the node.

use crate::place::{self, Place};
use crate::{DiskKey, FORMAT, Tag, new_id, parse, write_whole};
use anyhow::{Context, Result, bail, ensure};
use oxhive_backup::{Confirmed, Cost, Key, RecoveryKey, Secret, wrap};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const FILE: &str = "node.json";
const NODE: &str = "key of the node";
const RECOVERY: &str = "wrapping of the recovery key";

/// How the node opens after it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    /// Something outside wraps the key: the TPM.
    Sealed,
    Passphrase,
    /// A file of this node.
    File,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "lowercase", deny_unknown_fields)]
enum Opener {
    Sealed { blob: String },
    Passphrase { wrapped: wrap::ByPassphrase },
    File { path: PathBuf, key: String },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    /// Of its key.
    id: String,
    key: String,
    /// What it has there is still wrapped with an earlier recovery key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    behind: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    format: u32,
    opens: Opener,
    /// The key of the node wrapped with the recovery key.
    recovery: String,
    /// What the recovery key wraps with, for locations to come, wrapped with the key of the node.
    wrapping: String,
    /// When somebody last typed it and it was right, in Unix seconds.
    tried: u64,
    /// By the identity of each one.
    locations: BTreeMap<String, Location>,
    /// Keys of locations that others had before, by their id: only to open what is there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    others: BTreeMap<String, String>,
}

/// What wraps the key of the node with something that is not here, and says what it needs to open it.
pub type Seal<'a> = &'a dyn Fn(&[u8]) -> Result<String>;
pub type Unseal<'a> = &'a dyn Fn(&str) -> Result<Zeroizing<Vec<u8>>>;

/// Chosen by a person.
pub enum How<'a> {
    Sealed(Seal<'a>),
    Passphrase(&'a Secret, Cost),
    /// The file is made here, and must not exist.
    File(&'a Path),
}

pub enum With<'a> {
    Sealed(Unseal<'a>),
    /// A passphrase, or the recovery key instead of any other way.
    Secret(&'a Secret),
    /// The one that the node has written down.
    File,
}

impl Opener {
    fn new(how: How, node: &Key) -> Result<Self> {
        Ok(match how {
            How::Sealed(seal) => Self::Sealed { blob: seal(&**node)? },
            How::Passphrase(p, cost) => Self::Passphrase { wrapped: wrap::ByPassphrase::new(p, cost, NODE, node)? },
            How::File(path) => {
                let with = wrap::new_key()?;
                ensure!(path.is_absolute(), "write the complete path of the file");
                ensure!(std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound), "{} already exists", path.display());
                write_whole(path, oxhive_backup::hex(&*with).as_bytes())?;
                Self::File { path: path.into(), key: wrap::close(&with, NODE, &**node)? }
            }
        })
    }

    fn by(&self) -> By {
        match self {
            Self::Sealed { .. } => By::Sealed,
            Self::Passphrase { .. } => By::Passphrase,
            Self::File { .. } => By::File,
        }
    }
}

fn key_in(path: &Path) -> Result<Key> {
    let text = Zeroizing::new(std::fs::read(path).with_context(|| format!("cannot read the key file {}", path.display()))?);
    let mut key = Zeroizing::new([0; 32]);
    ensure!(text.len() == 64, "the key file {} is damaged", path.display());
    for (to, pair) in key.iter_mut().zip(text.as_chunks::<2>().0) {
        let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8).with_context(|| format!("the key file {} is damaged", path.display()));
        *to = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Ok(key)
}

/// The keys of this node, which nobody has opened yet.
#[derive(Clone)]
pub struct Closed {
    dir: PathBuf,
    node: Node,
}

/// The keys that a node has, open.
#[derive(Clone)]
pub struct Ring {
    dir: PathBuf,
    node: Node,
    key: Key,
}

/// The keys in a folder of the node. None if there never were any: if they cannot be read it is an
/// error, and nobody should make others.
pub fn look(dir: &Path) -> Result<Option<Closed>> {
    let file = dir.join(FILE);
    match std::fs::read(&file) {
        Ok(b) => Ok(Some(Closed { dir: dir.into(), node: parse(&b, &file.display().to_string())? })),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

impl Closed {
    pub fn by(&self) -> By {
        self.node.opens.by()
    }

    pub fn open(&self, with: With) -> Result<Ring> {
        let key = match (with, &self.node.opens) {
            (With::Secret(Secret::Recovery(r)), _) => wrap::open(&place::wrapping(r), NODE, &self.node.recovery).context("that is not the recovery key of this node")?,
            (With::Secret(p), Opener::Passphrase { wrapped }) => wrapped.open(p, NODE)?,
            (With::Sealed(unseal), Opener::Sealed { blob }) => Zeroizing::new(unseal(blob)?[..].try_into().context("what was unsealed is not a key")?),
            (With::File, Opener::File { path, key }) => wrap::open(&key_in(path)?, NODE, key).with_context(|| format!("the key file {} is not the one of this node", path.display()))?,
            _ => bail!("the keys of this node are not opened that way"),
        };
        // What was unsealed outside has not been checked by anybody yet.
        wrap::open(&key, RECOVERY, &self.node.wrapping).context("that key does not open the ones of this node")?;
        Ok(Ring { dir: self.dir.clone(), node: self.node.clone(), key })
    }
}

fn of_disk(by: &str) -> String {
    format!("key of a disk of {by}")
}

fn in_node(id: &str) -> String {
    format!("{} in the node", place::name(id))
}

impl Ring {
    /// The first keys of this node, in a folder that exists and that only its owner can read.
    pub fn create(dir: &Path, how: How, recovery: &Confirmed, now: u64) -> Result<Self> {
        ensure!(look(dir)?.is_none(), "this node already has its keys");
        let (key, with) = (wrap::new_key()?, place::wrapping(recovery.key()));
        let node = Node {
            format: FORMAT,
            opens: Opener::new(how, &key)?,
            recovery: wrap::close(&with, NODE, &*key)?,
            wrapping: wrap::close(&key, RECOVERY, &*with)?,
            tried: now,
            locations: Default::default(),
            others: Default::default(),
        };
        let mut ring = Self { dir: dir.into(), node: node.clone(), key };
        ring.save(node)?;
        Ok(ring)
    }

    fn save(&mut self, node: Node) -> Result<()> {
        write_whole(&self.dir.join(FILE), &serde_json::to_vec_pretty(&node)?)?;
        self.node = node;
        Ok(())
    }

    pub fn by(&self) -> By {
        self.node.opens.by()
    }

    /// The file that opens them, if it is that.
    pub fn key_file(&self) -> Option<&Path> {
        match &self.node.opens {
            Opener::File { path, .. } => Some(path),
            _ => None,
        }
    }

    pub fn tried(&self) -> u64 {
        self.node.tried
    }

    /// Locations where the recovery key of before still opens what there is, by their identity.
    pub fn behind(&self) -> Vec<&str> {
        self.node.locations.iter().filter(|(_, l)| l.behind).map(|(name, _)| name.as_str()).collect()
    }

    fn wrapping(&self) -> Result<Key> {
        wrap::open(&self.key, RECOVERY, &self.node.wrapping).context("the keys of this node are damaged")
    }

    fn unwrapped(&self, id: &str, stored: &str) -> Result<Key> {
        wrap::open(&self.key, &in_node(id), stored).context("the keys of this node are damaged")
    }

    /// Before the first disk in a location, and after each start: it leaves its key in both places.
    /// What there is and cannot be read, or nobody here can open, is never written over.
    pub fn prepare(&mut self, location: &str, at: Place) -> Result<()> {
        let mut there = at.read_or_none()?;
        let with = self.wrapping()?;
        if let Some(l) = self.node.locations.get(location) {
            if there.has(&l.id) && !l.behind {
                return Ok(());
            }
            there.put(&with, &l.id, &self.unwrapped(&l.id, &l.key)?)?;
            for (id, stored) in self.node.others.iter().filter(|(id, _)| there.has(id)).collect::<Vec<_>>() {
                there.put(&with, id, &self.unwrapped(id, stored)?)?;
            }
            at.write(&there)?;
            let mut node = self.node.clone();
            node.locations.get_mut(location).context("it is no longer there")?.behind = false;
            return self.save(node);
        }
        let (id, key) = (new_id()?, wrap::new_key()?);
        // First there: a key that only the node had would be lost with it.
        there.put(&with, &id, &key)?;
        at.write(&there)?;
        let mut node = self.node.clone();
        node.locations.insert(location.into(), Location { key: wrap::close(&self.key, &in_node(&id), &*key)?, id, behind: false });
        self.save(node)
    }

    /// The key of a new disk, and what the disk has to say.
    pub fn new_disk(&self, location: &str) -> Result<(DiskKey, Tag)> {
        let key = DiskKey(wrap::new_key()?);
        let tag = self.tag_for(location, &key)?;
        Ok((key, tag))
    }

    /// What a disk with that key has to say in a location.
    pub fn tag_for(&self, location: &str, key: &DiskKey) -> Result<Tag> {
        let l = self.node.locations.get(location).context("that location has no key yet")?;
        Ok(Tag::new(&l.id, wrap::close(&self.unwrapped(&l.id, &l.key)?, &of_disk(&l.id), &*key.0)?))
    }

    /// Whether what it needs is here.
    pub fn can(&self, tag: &Tag) -> bool {
        self.node.locations.values().any(|l| l.id == tag.by) || self.node.others.contains_key(&tag.by)
    }

    pub fn disk(&self, tag: &Tag) -> Result<DiskKey> {
        let ours = self.node.locations.values().find(|l| l.id == tag.by).map(|l| &l.key);
        let stored = ours.or_else(|| self.node.others.get(&tag.by)).context("this node does not have the key of that disk: it was encrypted by another one. Open its location with the recovery key of that one")?;
        Ok(DiskKey(wrap::open(&self.unwrapped(&tag.by, stored)?, &of_disk(&tag.by), &tag.key).context("the wrapped key of the disk is damaged")?))
    }

    /// Learns the keys of a location that another node has or had, with the recovery key of that
    /// node. There, nothing changes. Returns how many.
    pub fn learn(&mut self, at: Place, recovery: &RecoveryKey) -> Result<usize> {
        let found = at.read()?.context("nothing was ever encrypted there")?.open(recovery)?;
        let mut node = self.node.clone();
        for (id, key) in &found {
            if node.locations.values().all(|l| l.id != *id) {
                node.others.insert(id.clone(), wrap::close(&self.key, &in_node(id), &**key)?);
            }
        }
        self.save(node)?;
        Ok(found.len())
    }

    /// The same for a location that is of this node from now on: they open there with its recovery
    /// key, and no longer with the one of before.
    pub fn adopt(&mut self, at: Place, recovery: &RecoveryKey) -> Result<usize> {
        // Here first: from the next step on, the other recovery key opens them no longer.
        let known = self.learn(at, recovery)?;
        let (mut there, with) = (at.read()?.context("nothing was ever encrypted there")?, self.wrapping()?);
        for (id, key) in there.open(recovery)? {
            there.put(&with, &id, &key)?;
        }
        at.write(&there)?;
        Ok(known)
    }

    /// Whether what somebody typed is the recovery key of this node.
    pub fn try_recovery(&mut self, typed: &Secret, now: u64) -> Result<()> {
        let Secret::Recovery(r) = typed else { bail!("a recovery key starts with oxhive-recovery") };
        ensure!(place::wrapping(r) == self.wrapping()?, "that is not the recovery key of this node");
        let node = Node { tried: now, ..self.node.clone() };
        self.save(node)
    }

    /// Another recovery key from now on. Each location has it after `prepare`; until then, what there
    /// is there still opens with the one of before (`behind`).
    pub fn renew_recovery(&mut self, new: &Confirmed, now: u64) -> Result<()> {
        let with = place::wrapping(new.key());
        let mut node = Node { recovery: wrap::close(&with, NODE, &*self.key)?, wrapping: wrap::close(&self.key, RECOVERY, &*with)?, tried: now, ..self.node.clone() };
        node.locations.values_mut().for_each(|l| l.behind = true);
        self.save(node)
    }

    /// Another way of opening the node. No disk is touched. Returns the key file of before, if there
    /// was one: it is of no use any more.
    pub fn change(&mut self, how: How) -> Result<Option<PathBuf>> {
        let node = Node { opens: Opener::new(how, &self.key)?, ..self.node.clone() };
        let before = self.key_file().map(Path::to_path_buf);
        self.save(node)?;
        Ok(before)
    }
}
