//! The witness. It keeps a file for each pair of nodes and lets each of them read it all and write in its half. It knows
//! their public keys and their addresses, and nothing else: neither the names, nor the machines, nor who leads.

use crate::shelf::{self, BLOCK, Disk, Op};
use crate::wire::{Ask, BATCH, CONTROL, Code, Connection, HANDSHAKE, Key, Said, hex, keys, random, unhex};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;

/// Of 130 MB each at most, and usually some tens of KB.
pub const MAX_STORES: usize = 64;
/// Of the same node: one that votes, and another one while it is replaced.
const MAX_EACH: usize = 3;
const MAX_CODES: usize = 16;
const MAX_CONNECTIONS: usize = 512;
const MAX_HANDSHAKES: usize = 32;
/// A node asks several times each second while it leads, and never less than once every two seconds.
const IDLE: Duration = Duration::from_secs(60);

/// Readable only by its owner, and whole from the moment that it has its name.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    // `code` may be asked for by root, and the service, which has another user, has to read it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, fchown};
        let (of, mine) = (std::fs::metadata(path.parent().ok_or(ErrorKind::InvalidInput)?)?, f.metadata()?);
        if (of.uid(), of.gid()) != (mine.uid(), mine.gid()) && mine.uid() == 0 {
            fchown(&f, Some(of.uid()), Some(of.gid()))?;
        }
    }
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    if cfg!(unix) { std::fs::File::open(path.parent().ok_or(ErrorKind::InvalidInput)?)?.sync_all() } else { Ok(()) }
}

/// The folder of a witness: its key, its codes and its stores.
pub struct Folder(PathBuf);

impl Folder {
    pub fn open(dir: &Path) -> Result<Self> {
        for d in ["", "codes", "stores"] {
            std::fs::create_dir_all(dir.join(d)).with_context(|| format!("cannot create {}", dir.join(d).display()))?;
        }
        #[cfg(unix)]
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        Ok(Self(dir.to_path_buf()))
    }

    /// Made the first time.
    fn key(&self) -> Result<(Key, Key)> {
        let path = self.0.join("key");
        match std::fs::read_to_string(&path) {
            Ok(s) => {
                let b = unhex(s.trim()).filter(|b| b.len() == 64).context("the key of this witness is damaged")?;
                Ok((b[..32].try_into()?, b[32..].try_into()?))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let (private, public) = keys();
                write_private(&path, hex(&[private, public].concat()).as_bytes())?;
                Ok((private, public))
            }
            Err(e) => Err(e).context("cannot read the key of this witness"),
        }
    }

    fn codes(&self) -> Vec<PathBuf> {
        let all = std::fs::read_dir(self.0.join("codes")).into_iter().flatten().flatten().map(|e| e.path());
        all.filter(|p| p.extension().is_none()).collect()
    }

    fn is_live(path: &Path) -> bool {
        let until = std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse::<u64>().ok());
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(u64::MAX, |d| d.as_secs());
        // One that lasts too long is of a clock that was wrong.
        until.is_some_and(|u| now < u && u - now <= 3600)
    }

    /// `address`: where the nodes reach this computer.
    pub fn code(&self, address: &str, minutes: u64) -> Result<Code> {
        ensure!(crate::wire::valid_address(address), "the address must be host:port");
        for old in self.codes().into_iter().filter(|p| !Self::is_live(p)) {
            let _ = std::fs::remove_file(old);
        }
        ensure!(self.codes().len() < MAX_CODES, "too many codes are waiting: they end by themselves");
        let c = Code { secret: random(), key: self.key()?.1, address: address.into() };
        let until = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_secs() + minutes.clamp(1, 60) * 60;
        write_private(&self.0.join("codes").join(hex(&c.secret)), until.to_string().as_bytes())?;
        Ok(c)
    }

    /// Whatever happens next, it does not work again.
    fn spend(&self, secret: &str) -> bool {
        let given = secret.as_bytes();
        // All of them are looked at, and each one whole.
        let same = |p: &PathBuf| p.file_name().is_some_and(|n| bool::from(n.as_encoded_bytes().ct_eq(given)));
        let found: Vec<_> = self.codes().into_iter().filter(same).collect();
        found.first().is_some_and(|p| Self::is_live(p) && std::fs::remove_file(p).is_ok())
    }

    fn members(&self, store: &str) -> Option<[Key; 2]> {
        let s = std::fs::read_to_string(self.0.join("stores").join(store).join("members")).ok()?;
        let all: Vec<Key> = s.split_whitespace().filter_map(|k| unhex(k)?.try_into().ok()).collect();
        all.try_into().ok()
    }

    /// The stores that there are, and who may use each one.
    pub fn stores(&self) -> Vec<(String, [Key; 2])> {
        let all = std::fs::read_dir(self.0.join("stores")).into_iter().flatten().flatten();
        all.filter_map(|e| e.file_name().into_string().ok()).filter_map(|s| Some((s.clone(), self.members(&s)?))).collect()
    }

    fn new_store(&self, from: &Key, a: &Ask) -> Result<()> {
        let Ask::New { secret, store, members, first } = a else { anyhow::bail!("unknown request") };
        let key = |s: &String| -> Option<Key> { unhex(s)?.try_into().ok() };
        let (Some(id), Some(one), Some(two)) = (key(store), key(&members[0]), key(&members[1])) else { anyhow::bail!("malformed request") };
        let blocks = first.iter().map(|(at, b)| Some(Op::Write { at: *at, data: unhex(b)? })).collect::<Option<Vec<_>>>().context("malformed request")?;
        ensure!(one != two && [one, two].contains(from), "malformed request");
        ensure!(blocks.len() == 2 && blocks.iter().all(|b| matches!(b, Op::Write { data, .. } if data.len() == BLOCK)), "malformed request");
        let there = self.stores();
        // Asked again, because the answer was lost.
        let again = there.iter().any(|(s, m)| *s == hex(&id) && *m == [one, two]);
        let known = there.iter().any(|(_, m)| m.contains(from));
        let allowed = match secret {
            Some(s) => again || self.spend(s),
            None => known,
        };
        ensure!(allowed, "that code is unknown, was used or has ended: ask the witness for another one");
        if again {
            return Ok(());
        }
        ensure!(there.len() < MAX_STORES, "it keeps the votes of too many clusters already");
        ensure!([one, two].iter().all(|k| there.iter().filter(|(_, m)| m.contains(k)).count() < MAX_EACH), "it keeps too many votes of those nodes already");
        let at = self.0.join("stores").join(hex(&id));
        ensure!(!at.join("members").exists(), "that store exists already");
        std::fs::create_dir_all(&at)?;
        shelf::create(&at.join("votes"), &blocks, false)?;
        // It is there once this is.
        write_private(&at.join("members"), format!("{}\n{}\n", hex(&one), hex(&two)).as_bytes())?;
        Ok(())
    }

    fn forget(&self, from: &Key, store: &str) -> Result<()> {
        // It becomes a path.
        ensure!(unhex(store).is_some_and(|b| b.len() == 32), "malformed request");
        match self.members(store) {
            None => Ok(()),
            Some(m) => {
                ensure!(m.contains(from), "that store is of others");
                let at = self.0.join("stores").join(store);
                std::fs::remove_file(at.join("members"))?;
                Ok(std::fs::remove_dir_all(at)?)
            }
        }
    }
}

struct Witness {
    folder: Folder,
    private: Key,
    /// Those in use. Another connection of the same node uses the same one.
    open: Mutex<HashMap<Key, Arc<Disk>>>,
    /// Creating and forgetting, one at a time.
    changing: Mutex<()>,
}

impl Witness {
    fn is_known(&self, key: &Key) -> bool {
        self.folder.stores().iter().any(|(_, m)| m.contains(key))
    }

    fn change(&self, from: &Key, a: &Ask) -> Result<()> {
        let _alone = self.changing.lock().unwrap();
        match a {
            Ask::New { .. } => self.folder.new_store(from, a),
            Ask::Forget { store } => {
                self.folder.forget(from, store)?;
                if let Some(k) = unhex(store).and_then(|b| Key::try_from(b).ok()) {
                    self.open.lock().unwrap().remove(&k);
                }
                Ok(())
            }
        }
    }

    fn batch(&self, from: &Key, b: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let denied = || io::Error::new(ErrorKind::PermissionDenied, "this node has no vote here");
        let (store, rest) = b.split_first_chunk::<32>().ok_or_else(denied)?;
        // Looked at each time: it may have been forgotten.
        let members = self.folder.members(&hex(store)).ok_or_else(denied)?;
        let half = members.iter().position(|m| m == from).ok_or_else(denied)?;
        let ops = shelf::decode(rest)?;
        shelf::check(&ops, Some(half))?;
        let disk = {
            let mut open = self.open.lock().unwrap();
            match open.get(store) {
                Some(d) => d.clone(),
                None => {
                    let d = Arc::new(Disk::open(&self.folder.0.join("stores").join(hex(store)).join("votes"), false)?);
                    open.insert(*store, d.clone());
                    d
                }
            }
        };
        disk.run(&ops)
    }
}

async fn attend(s: TcpStream, w: Arc<Witness>, handshake: tokio::sync::OwnedSemaphorePermit) -> io::Result<()> {
    let (mut c, key) = timeout(HANDSHAKE, Connection::accept(s, &w.private)).await??;
    let look = |w: &Arc<Witness>| {
        let w = w.clone();
        async move { spawn_blocking(move || w.is_known(&key)).await.unwrap_or(false) }
    };
    let mut known = look(&w).await;
    let mut first = timeout(HANDSHAKE, c.receive(known)).await??;
    drop(handshake);
    loop {
        let (kind, rest) = first.split_first().map(|(k, r)| (*k, r.to_vec())).ok_or(ErrorKind::InvalidData)?;
        let at = w.clone();
        let answer = spawn_blocking(move || match kind {
            CONTROL => {
                let done = serde_json::from_slice::<Ask>(&rest).context("malformed request").and_then(|a| at.change(&key, &a));
                if let Err(e) = &done {
                    eprintln!("WARNING: a request was refused: {e:#}");
                }
                serde_json::to_vec(&done.map_or_else(|e| Said::No(format!("{e:#}")), |_| Said::Done)).unwrap_or_default()
            }
            BATCH if known => shelf::encode_done(&at.batch(&key, &rest)),
            _ => shelf::encode_done(&Err(ErrorKind::PermissionDenied.into())),
        });
        let answer = answer.await.map_err(io::Error::other)?;
        timeout(IDLE, c.send(&answer)).await??;
        known = look(&w).await;
        // Whoever has no store has nothing more to say.
        if !known {
            return Ok(());
        }
        first = timeout(IDLE, c.receive(known)).await??;
    }
}

/// Until it is cancelled.
pub async fn serve(listener: TcpListener, dir: &Path) -> Result<()> {
    let folder = Folder::open(dir)?;
    let private = folder.key()?.0;
    let w = Arc::new(Witness { folder, private, open: Default::default(), changing: Default::default() });
    let (handshakes, connections) = (Arc::new(Semaphore::new(MAX_HANDSHAKES)), Arc::new(Semaphore::new(MAX_CONNECTIONS)));
    let mut tasks = JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        let s = match listener.accept().await {
            Ok((s, _)) => s,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // Those not known yet have their own quota.
        let (Ok(handshake), Ok(slot)) = (handshakes.clone().try_acquire_owned(), connections.clone().try_acquire_owned()) else { continue };
        let w = w.clone();
        tasks.spawn(async move {
            let _slot = slot;
            let _ = attend(s, w, handshake).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shelf::{HALF, SIZE};
    use crate::wire::once;

    fn first() -> Vec<(u64, String)> {
        [0, HALF].map(|at| (at, hex(&[1; BLOCK]))).to_vec()
    }

    async fn witness() -> (tempfile::TempDir, String, tokio::task::JoinHandle<()>) {
        let d = tempfile::tempdir().unwrap();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap().to_string();
        let dir = d.path().to_path_buf();
        Folder::open(&dir).unwrap().key().unwrap();
        (d, at, tokio::spawn(async move { serve(l, &dir).await.unwrap() }))
    }

    #[tokio::test]
    async fn a_code_pairs_once_and_each_node_has_its_half() {
        let (d, at, _serving) = witness().await;
        let folder = Folder::open(d.path()).unwrap();
        let code = Code::parse(&folder.code(&at, 10).unwrap().text()).unwrap();
        let (a, b, other) = (keys(), keys(), keys());
        let store: Key = random();
        let new = |secret: Option<&Code>, store: &Key, who: [&Key; 2]| Ask::New { secret: secret.map(|c| hex(&c.secret)), store: hex(store), members: who.map(|k| hex(k)), first: first() };
        let ask = async |me: &(Key, Key), a: &Ask| once(&at, &code.key, &me.0, a).await.map_err(|e| format!("{e:#}"));

        // Without a code, or with another one, nothing.
        assert!(ask(&a, &new(None, &store, [&a.1, &b.1])).await.unwrap_err().contains("unknown"));
        let wrong = Code { secret: [7; 16], ..code.clone() };
        assert!(ask(&a, &new(Some(&wrong), &store, [&a.1, &b.1])).await.is_err());
        // For others, neither, and it does not spend it.
        assert!(ask(&other, &new(Some(&code), &store, [&a.1, &b.1])).await.is_err());
        ask(&a, &new(Some(&code), &store, [&a.1, &b.1])).await.unwrap();
        ask(&a, &new(Some(&code), &store, [&a.1, &b.1])).await.expect("the answer may have been lost");
        assert!(ask(&other, &new(Some(&code), &random(), [&other.1, &b.1])).await.is_err(), "it was used");

        let write = |at, x| vec![Op::Write { at, data: vec![x; BLOCK] }, Op::Read { at: SIZE / 2, len: BLOCK as u32 }];
        let mut one = Connection::open(&at, &code.key, &a.0).await.unwrap();
        let mut two = Connection::open(&at, &code.key, &b.0).await.unwrap();
        assert_eq!(two.batch(&store, &write(HALF, 5)).await.unwrap(), [vec![], vec![5; BLOCK]]);
        assert_eq!(one.batch(&store, &write(0, 6)).await.unwrap()[1], vec![5; BLOCK]);
        assert!(one.batch(&store, &write(HALF, 6)).await.unwrap_err().to_string().contains("the other node"));
        let mut third = Connection::open(&at, &code.key, &other.0).await.unwrap();
        assert!(third.batch(&store, &write(0, 6)).await.is_err());
        assert!(ask(&other, &Ask::Forget { store: hex(&store) }).await.is_err());

        // Another one for the same nodes needs no code, and there is an end to that.
        let next: Key = random();
        ask(&b, &new(None, &next, [&a.1, &b.1])).await.unwrap();
        ask(&b, &new(None, &random(), [&a.1, &b.1])).await.unwrap();
        assert!(ask(&b, &new(None, &random(), [&a.1, &b.1])).await.unwrap_err().contains("too many"));
        ask(&b, &Ask::Forget { store: hex(&store) }).await.unwrap();
        assert!(one.batch(&store, &write(0, 6)).await.is_err());
        assert!(one.batch(&next, &write(0, 6)).await.is_ok());
        // Another key at that address is noticed.
        assert!(Connection::open(&at, &keys().1, &a.0).await.is_err());
        assert_eq!(folder.stores().len(), 2);
    }

    #[test]
    fn a_code_ends() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::open(d.path()).unwrap();
        let c = f.code("host:7443", 10).unwrap();
        assert!(Code::parse(&c.text()).unwrap() == c && Code::parse(&c.text()[..60]).is_err());
        std::fs::write(d.path().join("codes").join(hex(&c.secret)), "5").unwrap();
        assert!(!f.spend(&hex(&c.secret)));
        assert!(!f.spend("../key") && !f.spend(""));
        f.code("host:7443", 10).unwrap();
        assert_eq!(f.codes().len(), 1);
        assert!(f.code("host", 10).is_err());
    }
}
