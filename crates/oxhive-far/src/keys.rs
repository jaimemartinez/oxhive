//! Who can use this, and for what.

use crate::locks::{Clock, Locked, Promise};
use crate::shelf::Shelf;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum May {
    /// Read and add, and never delete nor replace a backup.
    Add,
    /// Delete too.
    All,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub key: String,
    pub secret: String,
    pub bucket: String,
    pub may: May,
    /// For everything in its bucket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most_gib: Option<u64>,
}

/// Where the other servers find this one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub name: String,
    pub port: u16,
}

impl Address {
    pub fn new(name: &str, port: u16) -> Result<Self> {
        let good = !name.is_empty() && name.len() <= 253 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b));
        ensure!(good && port > 0, "write only the name or the address of this node, and a port");
        ensure!(!name.contains(':') || name.parse::<std::net::Ipv6Addr>().is_ok(), "write only the name or the address of this node: the port goes apart");
        Ok(Self { name: name.into(), port })
    }

    pub fn url(&self) -> String {
        if self.name.contains(':') { format!("https://[{}]:{}", self.name, self.port) } else { format!("https://{}:{}", self.name, self.port) }
    }
}

/// All that the other server needs, in one line to paste there. Whoever has it can add backups.
pub fn code(k: &Key, a: &Address, certificate: &str) -> String {
    let all = serde_json::json!({ "url": a.url(), "bucket": k.bucket, "folder": "node", "key": k.key, "secret": k.secret, "ca": certificate });
    format!("oxhive-copies:{}", STANDARD.encode(all.to_string()))
}

/// A folder with `keys.json` and one more for each bucket.
pub struct Keys {
    dir: PathBuf,
    /// With the contents that the file had, to read it again when it changes.
    read: Mutex<(Vec<u8>, Vec<Key>)>,
    /// Why they cannot be known now, to say it once and not with each request.
    trouble: Mutex<Option<String>>,
}

pub fn random(n: usize) -> Result<String> {
    let mut b = vec![0; n];
    getrandom::fill(&mut b).ok().context("there are no random numbers")?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

impl Keys {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let k = Self { dir: dir.into(), read: Default::default(), trouble: Default::default() };
        k.all()?;
        Ok(k)
    }

    /// Nobody else changes the keys meanwhile, of this process or of another: a key that was removed
    /// would come back. Beside `keys.json`, which is another file after each change.
    fn alone(&self) -> Result<File> {
        let f = only_ours().create(true).truncate(false).write(true).open(self.dir.join("keys.lock"))?;
        f.lock().context("cannot lock the list of keys")?;
        Ok(f)
    }

    fn all(&self) -> Result<Vec<Key>> {
        let text = std::fs::read(self.dir.join("keys.json"));
        let mut read = self.read.lock().unwrap();
        let text = match text {
            // Removing the last key leaves an empty list: what was there does not go by itself.
            Err(e) if e.kind() == ErrorKind::NotFound && read.0.is_empty() => return Ok(vec![]),
            t => t.context("cannot read keys.json")?,
        };
        if read.0 != text {
            *read = (text.clone(), serde_json::from_slice(&text).context("keys.json is damaged")?);
        }
        Ok(read.1.clone())
    }

    /// What was arriving when another process of this program ended. Only one has the folder.
    pub fn tidy(&self) -> Result<()> {
        for k in self.all()? {
            self.shelf(&k)?.tidy()?;
        }
        Ok(())
    }

    /// What nobody has to wait for any more, and the clock of what is locked.
    pub fn tick(&self) -> Result<()> {
        Clock::new(&self.dir).tick(&self.dir)
    }

    /// The time that counts here, if it is not that of the system.
    pub fn now(&self) -> Option<u64> {
        Clock::new(&self.dir).now()
    }

    /// An error is not that there is no such key: it is that nobody knows now.
    pub fn find(&self, key: &str) -> Result<Option<Key>> {
        let all = self.all();
        let now = all.as_ref().err().map(|e| format!("{e:#}"));
        let mut before = self.trouble.lock().unwrap();
        if *before != now {
            match &now {
                Some(e) => eprintln!("Error: nobody can come in, and they are told to try again: {e}"),
                None => eprintln!("The keys can be read again"),
            }
            *before = now;
        }
        Ok(all?.into_iter().find(|k| k.key == key))
    }

    pub fn shelf(&self, k: &Key) -> Result<Shelf> {
        let locked = Locked::read(&self.dir)?;
        let promise = locked.buckets.get(&k.bucket).cloned();
        let now = self.now();
        ensure!(promise.is_none() || now.is_some(), "the clock of what is locked was lost: it starts again with this program");
        Ok(Shelf { dir: self.dir.join(&k.bucket), adds_only: k.may == May::Add && !locked.deletes.contains(&k.key), most: k.most_gib.map(|g| g << 30), promise, now })
    }

    /// What was chosen for that bucket, if anything ever was.
    pub fn promise(&self, bucket: &str) -> Result<Option<Promise>> {
        Ok(Locked::read(&self.dir)?.buckets.remove(bucket))
    }

    /// Nobody can delete what arrives there for so many days, nor this server. With fewer than before, what is there stays as it was.
    pub fn lock(&self, bucket: &str, days: u32) -> Result<()> {
        let _alone = self.alone()?;
        let mut all = self.all()?;
        ensure!(all.iter().any(|k| k.bucket == bucket), "there is no bucket {bucket}");
        let mut locked = Locked::read(&self.dir)?;
        locked.choose(&self.dir, bucket, days)?;
        if locked.buckets.contains_key(bucket) {
            for k in all.iter_mut().filter(|k| k.bucket == bucket && k.may == May::All) {
                k.may = May::Add;
                locked.deletes.insert(k.key.clone());
            }
        }
        locked.write(&self.dir)?;
        self.write(&all)
    }

    /// Makes a key, and the bucket if there is none.
    pub fn add(&self, bucket: &str, may: May, most_gib: Option<u64>) -> Result<Key> {
        let good = (3..=63).contains(&bucket.len()) && bucket.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !bucket.starts_with('-');
        ensure!(good, "Name that server with 3 to 63 lowercase letters without accents, digits and hyphens, and do not begin with a hyphen");
        let _alone = self.alone()?;
        let mut all = self.all()?;
        let k = Key { key: format!("OX{}", random(9)?.to_uppercase()), secret: random(24)?, bucket: bucket.into(), may, most_gib };
        let mut there = k.clone();
        let mut locked = Locked::read(&self.dir)?;
        if may == May::All && locked.buckets.contains_key(bucket) {
            there.may = May::Add;
            locked.deletes.insert(k.key.clone());
            locked.write(&self.dir)?;
        }
        all.push(there);
        std::fs::create_dir_all(self.dir.join(bucket))?;
        self.write(&all)?;
        Ok(k)
    }

    pub fn remove(&self, key: &str) -> Result<()> {
        let _alone = self.alone()?;
        let mut all = self.all()?;
        let before = all.len();
        all.retain(|k| k.key != key);
        if all.len() == before {
            bail!("there is no key {key}");
        }
        self.write(&all)
    }

    pub fn list(&self) -> Result<Vec<Key>> {
        let (mut all, locked) = (self.all()?, Locked::read(&self.dir)?);
        all.iter_mut().filter(|k| locked.deletes.contains(&k.key)).for_each(|k| k.may = May::All);
        Ok(all)
    }

    pub fn address(&self) -> Option<Address> {
        serde_json::from_slice(&std::fs::read(self.dir.join("address.json")).ok()?).ok()
    }

    /// Makes the certificate too, and returns it.
    pub fn set_address(&self, a: &Address) -> Result<String> {
        let _alone = self.alone()?;
        let pem = crate::tls::certificate(&self.dir, std::slice::from_ref(&a.name))?;
        private(&self.dir.join("address.json"), &serde_json::to_vec(a)?)?;
        Ok(pem)
    }

    pub fn folder(&self, bucket: &str) -> PathBuf {
        self.dir.join(bucket)
    }

    fn write(&self, all: &[Key]) -> Result<()> {
        private(&self.dir.join("keys.json"), &serde_json::to_vec_pretty(all)?)
    }
}

fn only_ours() -> OpenOptions {
    let mut o = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o
}

/// Only for the user of this process, and whole or not at all.
pub fn private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    let mut f = only_ours().create_new(true).write(true).open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    // Until the folder is on the drive, a power cut brings back the one before.
    #[cfg(unix)]
    File::open(path.parent().context("no folder")?)?.sync_all()?;
    Ok(())
}
