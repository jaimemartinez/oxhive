//! A second copy of the backups far away: in S3-compatible storage or in another server through
//! `oxhive-far`. It is chosen in the page, tried before it is accepted, and what its key can do
//! there is shown as it was seen, not as somebody hoped.
//!
//! The passphrase is made here and never leaves. Each place has its own, which is not replaced
//! when another place is chosen: whoever goes back to the old one can still read it.

use super::backup::is_good;
use super::retain::{candidate, carry_out};
use super::*;
use crate::tasks::now;
use crate::tls::write_private;
use anyhow::ensure;
use oxhive_backup::retention::{Candidate, Keep, decide, spare};
use oxhive_backup::{Bucket, Listed, Repo, Secret, Verified, try_key};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const FILE: &str = "backup-place.json";
const ABOUT: &str = "backup-place.about.json";

/// Where to copy the backups, as somebody writes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    /// With `https://`, or `http://` in a network that nobody else can touch.
    url: String,
    bucket: String,
    /// Inside the bucket, so that several servers can share it.
    #[serde(default)]
    folder: String,
    #[serde(default)]
    region: Option<String>,
    /// Without it, the ones that it has now, while the address and the bucket are the same.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    secret: Option<String>,
    /// KiB each second of the copies that go there; null for all that there is.
    #[serde(default)]
    limit: Option<u32>,
    /// KiB each second of what is read from there, as when a machine is restored; null for all that
    /// there is, whatever `limit` says.
    #[serde(default)]
    limit_back: Option<u32>,
    /// Certificate of that server, in PEM, if no known authority signed it.
    #[serde(default)]
    ca: Option<String>,
    /// Passphrase or recovery key of the repository that is already there.
    #[serde(default)]
    opens: Option<String>,
    /// How many copies stay of what is deleted here; null keeps all of them.
    #[serde(default)]
    keep: Option<Keep>,
}

/// What was seen of the place when it was chosen, and what is wanted there.
#[derive(Clone, Default, Serialize, Deserialize)]
struct About {
    deletes: bool,
    replaces: bool,
    #[serde(default)]
    keep: Option<Keep>,
}

pub(super) struct Saved {
    pub file: PathBuf,
    pub key_file: PathBuf,
    pub name: String,
}

fn key_file(data: &Path, name: &str) -> PathBuf {
    let hash: String = Sha256::digest(name).iter().take(8).map(|b| format!("{b:02x}")).collect();
    data.join(format!("backup-place-{hash}.key"))
}

fn read(data: &Path) -> anyhow::Result<Option<Bucket>> {
    let file = data.join(FILE);
    if file.try_exists().context("cannot read backup-place.json")? { Bucket::read(&file).map(Some) } else { Ok(None) }
}

/// The place that somebody chose, if there is one.
pub(super) fn saved(data: &Path) -> Option<Saved> {
    match read(data) {
        Ok(b) => b.map(|b| Saved { file: data.join(FILE), key_file: key_file(data, &b.place()), name: b.place() }),
        Err(e) => {
            eprintln!("Warning: the second copy of the backups is not used: {e:#}");
            None
        }
    }
}

impl Destination {
    fn bucket(self, before: Option<&Bucket>) -> Result<(Bucket, Option<String>, Option<Keep>)> {
        let same = before.filter(|b| b.url == self.url.trim().trim_end_matches('/') && b.bucket == self.bucket.trim());
        let given = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        // Never the key of one place with the address of another.
        let (key, secret) = match (given(self.key), given(self.secret), same) {
            (Some(k), Some(s), _) => (k, s),
            (None, None, Some(b)) => (b.key.clone(), b.secret.clone()),
            _ => return Err(Error::bad("The key and its secret are needed, both of them")),
        };
        if self.keep.is_some_and(|k| !k.is_valid()) {
            return Err(Error::bad("Keep at least one copy, and at most 1000 of each kind"));
        }
        let bucket = Bucket {
            url: self.url.trim().trim_end_matches('/').into(),
            bucket: self.bucket.trim().into(),
            folder: self.folder.trim().trim_matches('/').into(),
            region: given(self.region).unwrap_or_else(|| "us-east-1".into()),
            key,
            secret,
            limit: self.limit,
            limit_back: self.limit_back,
            ca: given(self.ca).or_else(|| same.and_then(|b| b.ca.clone())),
        };
        bucket.check().map_err(|e| Error::bad(format!("{e:#}")))?;
        Ok((bucket, given(self.opens), self.keep))
    }
}

impl Manager {
    fn about_place(&self) -> About {
        std::fs::read(self.data.join(ABOUT)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// For the page, without secrets. Null if the second copy is a folder.
    pub(super) fn destination(&self) -> Value {
        if !self.second_place().is_some_and(|s| s.is_far()) {
            return Value::Null;
        }
        let Ok(Some(b)) = read(&self.data) else { return Value::Null };
        let a = self.about_place();
        json!({ "url": b.url, "bucket": b.bucket, "folder": b.folder, "region": b.region, "limit": b.limit, "limit_back": b.limit_back, "own_certificate": b.ca.is_some(), "deletes": a.deletes, "replaces": a.replaces, "keep": a.keep })
    }

    /// Tries the place and only then uses it. Says what the key can do there, and whether there
    /// is a repository already.
    pub async fn set_destination(self: &Arc<Self>, d: Destination) -> Result<Value> {
        if self.second_place().is_some_and(|s| !s.is_far()) {
            return Err(Error::conflict("The second copy is in the folder that the server was given with --backup-copy-dir. Take that option away first"));
        }
        let Ok(_one) = self.copies.turn.try_lock() else { return Err(Error::conflict("The backups are being copied now: cancel it, or wait until it ends")) };
        let (bucket, opens, keep) = d.bucket(read(&self.data)?.as_ref())?;
        let data = self.data.clone();
        let (powers, exists) = tokio::task::spawn_blocking(move || -> Result<_> {
            let powers = try_key(&bucket).map_err(|e| Error::bad(format!("It does not work: {e:#}")))?;
            // Everything is tried with the new one before the one there is now is touched.
            let new = data.join("backup-place.new");
            write_private(&new, &serde_json::to_vec_pretty(&bucket)?)?;
            let exists = match Repo::header(&new) {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            let file = key_file(&data, &bucket.place());
            if exists {
                match (&opens, file.exists()) {
                    (Some(text), _) => {
                        let secret = Secret::parse(text).map_err(|e| Error::bad(format!("{e:#}")))?;
                        Repo::open_existing(&new, Some(&secret)).map_err(|e| Error::bad(format!("{e:#}")))?;
                        write_private(&file, text.as_bytes())?;
                    }
                    (None, true) => _ = Repo::open_existing(&new, Some(&Secret::from_file(&file, &[])?))?,
                    (None, false) => return Err(Error::conflict("There is already a repository there: give its passphrase or its recovery key to use it, or choose another folder")),
                }
            } else if !file.exists() {
                let mut bytes = [0; 24];
                getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
                write_private(&file, bytes.iter().map(|b| format!("{b:02x}")).collect::<String>().as_bytes())?;
            }
            write_private(&data.join(ABOUT), &serde_json::to_vec(&About { deletes: powers.deletes, replaces: powers.replaces, keep })?)?;
            bucket.write_beside(&data.join(FILE))?;
            std::fs::rename(&new, data.join(FILE))?;
            storage::sync_folder(&data.join(FILE))?;
            Ok((powers, exists))
        })
        .await??;
        self.use_place(saved(&self.data));
        self.look_at_second().await;
        self.copies.wake.notify_one();
        Ok(json!({ "deletes": powers.deletes, "replaces": powers.replaces, "exists": exists }))
    }

    /// Stops copying there. Nothing is deleted there, nor the passphrase here.
    pub fn forget_destination(&self) -> Result<()> {
        if !self.second_place().is_some_and(|s| s.is_far()) {
            return Err(Error::conflict("There is no place far away to forget"));
        }
        self.copies.cancel();
        std::fs::remove_file(self.data.join(FILE))?;
        storage::sync_folder(&self.data.join(FILE))?;
        self.use_place(None);
        self.copies.wake.notify_one();
        Ok(())
    }

    fn use_place(&self, s: Option<Saved>) {
        let v = s.map(|s| Vault::far_away(&self.data, s));
        let fresh = second_copy::Copies::load(&self.data, v.as_deref());
        *self.copies.known.lock().unwrap() = fresh.known.into_inner().unwrap();
        *self.copies.seen.lock().unwrap() = json!({ "state": "checking" });
        *self.second.write().unwrap() = v;
    }

    /// Deletes copies that the rule of that place does not want. Only of machines of this node,
    /// only of backups that are not here any more, and never while a machine looks attacked.
    pub(super) fn tidy_copies(&self, from: &Repo, to: &Repo) -> anyhow::Result<()> {
        let about = self.about_place();
        let Some(keep) = about.keep.filter(|_| to.far() && about.deletes) else { return Ok(()) };
        let owners = self.owners();
        let mut held = HashSet::new();
        for vm in self.entries().iter().map(|e| e.vm()) {
            // Without an identity, no copy is known to be of it.
            if let Some(uid) = &vm.identity && (from.is_held(uid)? || to.is_held(uid)?) {
                held.insert(vm.id);
            }
        }
        let (mine, unreadable) = from.list()?;
        // One that cannot be read here may be needed from there.
        ensure!(unreadable.is_empty(), "no old copy is deleted while the record of a backup here cannot be read");
        let here: HashSet<&str> = mine.iter().map(|l| l.origin.as_str()).collect();
        let mut there = to.list()?;
        let mut deleted = false;
        // A copy is only read back when somebody asks for it: what counts is that nobody found it damaged.
        let good = |v: &Option<Verified>| v.is_none() || is_good(v);
        let needed = |l: &Listed| l.guard.reason().is_some() || here.contains(l.origin.as_str());
        for id in self.entries().iter().map(|e| e.vm().id).filter(|id| !held.contains(id)) {
            // The newest ones stay, although they are gone here.
            let points = |all: &[Listed]| replicas::point_fates(all, |b| owners.is_own(b, id), needed);
            deleted |= !carry_out(to, &mut there, points, is_good, || Ok(false))?.is_empty();
            let others = |all: &[Listed]| {
                let mine: Vec<&Listed> = all.iter().filter(|l| owners.is_own(&l.backup, id) && !replicas::is_point(&l.backup)).collect();
                let of = |l: &&Listed| Candidate { good: good(&l.verified), guarded: needed(l), ..candidate(l) };
                let mut fates = decide(mine.iter().map(of).collect(), &keep, now());
                let whole: HashSet<&str> = mine.iter().filter(|l| is_good(&l.verified)).map(|l| l.backup.id.as_str()).collect();
                spare(&mut fates, |c| whole.contains(c.id.as_str()));
                fates
            };
            deleted |= !carry_out(to, &mut there, others, good, || Ok(false))?.is_empty();
        }
        if deleted {
            to.clean()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use oxhive_far::{Far, Keys, May, tls};

    async fn there(m: &Arc<Manager>) -> Vec<String> {
        let v = m.vault(Place::Copy).unwrap();
        backup::blocking(move || Ok(v.get()?.list()?.0.into_iter().map(|l| l.backup.id).collect())).await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_place_is_tried_before_it_is_used_and_gives_back_what_it_got() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let keys = Keys::open(&lab.1.join("received")).unwrap();
        let k = keys.add("office", May::All, None).unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let server = tokio::spawn(async move { tls::serve(l, Far::new(keys), None).await.unwrap() });
        let place = |secret: &str, opens: Option<&str>| -> Destination {
            serde_json::from_value(json!({ "url": url, "bucket": "office", "folder": "node", "key": k.key, "secret": secret, "opens": opens, "keep": Keep::last(1) })).unwrap()
        };
        let e = m.set_destination(place("not the secret", None)).await.unwrap_err().message;
        assert!(e.contains("does not work") && m.second_place().is_none(), "{e}");
        let r = m.set_destination(place(&k.secret, None)).await.unwrap();
        assert_eq!(r, json!({ "deletes": true, "replaces": true, "exists": false }));
        let key = m.offer_key(Place::Copy, "me".into(), false).await.unwrap();
        m.create_repository(Place::Copy, "me".into(), key.clone(), false).await.unwrap();

        // How fast each way is said apart, and it is not lost with the server.
        assert_eq!(m.destination()["limit_back"], Value::Null);
        let slow: Destination = serde_json::from_value(json!({ "url": url, "bucket": "office", "folder": "node", "limit": 100_000, "limit_back": 50_000, "keep": Keep::last(1) })).unwrap();
        m.set_destination(slow).await.unwrap();
        let d = m.destination();
        assert_eq!((&d["limit"], &d["limit_back"]), (&json!(100_000), &json!(50_000)));
        assert!(saved(&lab.1).is_some() && read(&lab.1).unwrap().unwrap().limit_back == Some(50_000));
        m.set_destination(place(&k.secret, None)).await.unwrap();
        assert_eq!(m.destination()["limit_back"], Value::Null);

        // Its own rule, which does not touch what is still here.
        m.set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(1), protect_days: None }).unwrap();
        let round = async |value| {
            m.start(100).await.unwrap();
            lab.fill(0, value, 8).await;
            m.stop(100).await.unwrap();
            m.backup(100, true).await.unwrap();
            m.copy_backups().await.unwrap();
        };
        round(1).await;
        round(2).await;
        assert_eq!(there(&m).await.len(), 1);
        // While the machine is held, nothing goes there either.
        let uid = m.uid_of(100).unwrap();
        m.repo(move |r| r.hold(&uid, &json!({ "backup": "b", "created": 1, "at": 1, "reasons": ["x"] }))).await.unwrap();
        round(3).await;
        let old = m.backups().await.unwrap()["items"][1]["id"].as_str().unwrap().to_string();
        m.delete_backup(Place::First, old).await.unwrap();
        m.copy_backups().await.unwrap();
        assert_eq!(there(&m).await.len(), 2);
        m.accept_looks(100).await.unwrap();
        m.copy_backups().await.unwrap();
        let left = there(&m).await;
        assert_eq!(left.len(), 1);

        // This node loses its passphrase: the recovery key opens it, and nothing else does.
        m.forget_destination().unwrap();
        assert!(m.second_place().is_none());
        assert_eq!(m.set_destination(place(&k.secret, None)).await.unwrap()["exists"], true, "it still had it");
        m.forget_destination().unwrap();
        let bucket = place(&k.secret, None).bucket(None).unwrap().0;
        std::fs::remove_file(key_file(&lab.1, &bucket.place())).unwrap();
        let e = m.set_destination(place(&k.secret, None)).await.unwrap_err().message;
        assert!(e.contains("give its passphrase"), "{e}");
        assert!(m.set_destination(place(&k.secret, Some("another passphrase"))).await.is_err() && m.second_place().is_none());
        m.set_destination(place(&k.secret, Some(&key))).await.unwrap();
        // And the machine comes back whole from there.
        let new = m.restore_from(Place::Copy, left[0].clone(), None, true, vec![]).await.unwrap();
        lab.same_disks(100, new).await;
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_last_whole_copy_far_away_stays() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let keys = Keys::open(&lab.1.join("received")).unwrap();
        let k = keys.add("office", May::All, None).unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let server = tokio::spawn(async move { tls::serve(l, Far::new(keys), None).await.unwrap() });
        let place = json!({ "url": url, "bucket": "office", "folder": "node", "key": k.key, "secret": k.secret, "keep": Keep::last(1) });
        m.set_destination(serde_json::from_value(place).unwrap()).await.unwrap();
        let key = m.offer_key(Place::Copy, "me".into(), false).await.unwrap();
        m.create_repository(Place::Copy, "me".into(), key, false).await.unwrap();
        m.set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(1), protect_days: None }).unwrap();
        let round = async || {
            m.backup(100, true).await.unwrap();
            m.copy_backups().await.unwrap();
        };
        round().await;
        let first = there(&m).await;
        m.verify_backup(Place::Copy, first[0].clone()).await.unwrap();
        // The new one is known to be whole here, but nobody read it there.
        round().await;
        let both = there(&m).await;
        assert!(both.len() == 2 && both.contains(&first[0]), "the only copy that was read and is whole was deleted");
        let new = both.into_iter().find(|b| *b != first[0]).unwrap();
        m.verify_backup(Place::Copy, new.clone()).await.unwrap();
        m.copy_backups().await.unwrap();
        assert_eq!(there(&m).await, [new], "there is another now");
        server.abort();
    }
}
