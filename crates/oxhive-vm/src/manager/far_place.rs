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
use oxhive_backup::{Back, Bucket, History, Holds, Listed, Repo, Secret, Verified, history, lock_there, try_key, try_lock};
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
    /// For how many days nobody can delete each copy, not even with this key. Only in a storage with Object Lock: another Oxhive server
    /// decides that by itself. Null for none.
    #[serde(default)]
    lock_days: Option<u32>,
    /// First, all that was deleted or written over there from this moment on is put back as it was. Unix milliseconds, as in the `points`
    /// of `GET /backups/copy`.
    #[serde(default)]
    go_back: Option<u64>,
}

/// What was seen of the place when it was chosen, and what is wanted there.
#[derive(Clone, Default, Serialize, Deserialize)]
struct About {
    deletes: bool,
    replaces: bool,
    #[serde(default)]
    keep: Option<Keep>,
    #[serde(default)]
    lock: Option<Lock>,
}

/// What was seen of the lock of that place, and what was there after the last copy.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Lock {
    #[serde(flatten)]
    holds: Holds,
    /// When it was tried.
    tried: u64,
    /// Bytes that still fit, if the place says it.
    #[serde(default)]
    room: Option<u64>,
    /// Bytes that the copies of a day add.
    #[serde(default)]
    daily: u64,
    /// For each machine, until when its newest copy is locked.
    #[serde(default)]
    ends: BTreeMap<u32, u64>,
}

pub(super) struct Saved {
    pub file: PathBuf,
    pub key_file: PathBuf,
    pub name: String,
}

fn days(n: u64) -> String {
    if n == 1 { "1 day".into() } else { format!("{n} days") }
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

/// The place, what opens what is there, how many stay there, and to when to go back.
type Wanted = (Bucket, Option<String>, Option<Keep>, Option<u64>);

impl Destination {
    fn bucket(self, before: Option<&Bucket>) -> Result<Wanted> {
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
            // Turned off after it was on, what is deleted there must go on leaving nothing below.
            lock_days: self.lock_days.or(same.and_then(|b| b.lock_days).map(|_| 0)),
        };
        bucket.check().map_err(|e| Error::bad(format!("{e:#}")))?;
        Ok((bucket, given(self.opens), self.keep, self.go_back))
    }
}

/// It is tried, and not believed. If the storage does not do what was asked, it is not used.
fn lock_of(b: &Bucket) -> Result<Option<Lock>> {
    let asked = b.lock_days.unwrap_or(0);
    let bad = |e: anyhow::Error| Error::bad(format!("Nobody could be kept from deleting there: {e:#}"));
    let holds = match lock_there(b).map_err(bad)? {
        Some(_) if asked > 0 => return Err(Error::bad("That is another Oxhive server: for how long nobody can delete is chosen there, in Backups, \"From other servers\"")),
        Some(days) => Holds { ours: true, days, seen: vec![] },
        None if asked > 0 => try_lock(b, asked).map_err(bad)?,
        None => return Ok(None),
    };
    Ok(Some(Lock { holds, tried: now(), ..Default::default() }))
}

fn put_back(place: &Path, file: &Path, opens: Option<&str>, at: u64) -> Result<Back> {
    let bad = |e: anyhow::Error| Error::bad(format!("Nothing was changed: {e:#}"));
    let secret = match opens {
        Some(text) => Secret::parse(text).map_err(bad)?,
        None if file.exists() => Secret::from_file(file, &[])?,
        None => return Err(Error::bad("Give the passphrase or the recovery key of those copies")),
    };
    Repo::go_back(place, &secret, at).map_err(|e| Error::bad(format!("It could not go back: {e:#}")))
}

impl Manager {
    /// After each copy: what the page and the warnings say of the lock.
    fn look_at_lock(&self, to: &Repo) -> anyhow::Result<()> {
        let mut about = self.about_place();
        if !to.far() || about.lock.is_none() && to.lock_days()?.is_none() {
            return Ok(());
        }
        let mut lock = about.lock.unwrap_or_default();
        if lock.holds.ours || lock.tried == 0 {
            (lock.holds.ours, lock.holds.days, lock.tried) = (true, to.lock_days()?.unwrap_or(0), now());
        }
        lock.room = to.free()?;
        let owners = self.owners();
        let all = to.list()?.0;
        // Of a month, without the first day: that one is everything.
        let first = all.iter().map(|l| l.backup.created).min().unwrap_or(0);
        let since = (first + 86400).max(now().saturating_sub(30 * 86400));
        let sum: u64 = all.iter().filter(|l| l.backup.created >= since).map(|l| l.backup.added).sum();
        lock.daily = sum / (now().saturating_sub(since) / 86400).max(1);
        lock.ends = self.entries().iter().map(|e| e.vm().id).filter_map(|id| Some((id, all.iter().filter(|l| owners.is_own(&l.backup, id)).filter_map(|l| l.locked).max()?))).collect();
        about.lock = Some(lock);
        write_private(&self.data.join(ABOUT), &serde_json::to_vec(&about)?)
    }

    /// Of the copies that nobody can delete: that they end and nothing newer came, and that the place fills up.
    pub(super) fn locked_copies_notices(&self) -> Vec<Value> {
        let Some(lock) = self.second_place().filter(|s| s.is_far()).and_then(|_| self.about_place().lock) else { return vec![] };
        let mut out = vec![];
        let soon = now() + u64::from(lock.holds.days) * 86400 / 4;
        for e in self.entries() {
            let vm = e.vm();
            if let Some(end) = lock.ends.get(&vm.id).filter(|t| lock.holds.days > 0 && **t < soon) {
                let how = if *end > now() { format!("in {}", days((end - now()).div_ceil(86400))) } else { "already".into() };
                out.push(json!({ "subject": format!("lock-{}", vm.id), "title": format!("The last copy of machine {} that nobody can delete ends {how}", vm.settings.name), "detail": "No newer one has arrived. After that, whoever has the key of the second copy can delete it. See in Backups why nothing is copied." }));
            }
        }
        let left = lock.room.filter(|_| lock.daily > 0 && lock.holds.days > 0).map(|r| r / lock.daily);
        if let Some(left) = left.filter(|d| *d < 14) {
            out.push(json!({ "subject": "lock-room", "title": format!("The place of the second copy will be full in {}", days(left)), "detail": "What is locked there cannot be deleted to make room, by anybody. Give that place more space before then, or choose fewer days: that counts for the copies that are still to come." }));
        }
        out
    }

    /// What was deleted or written over there, if the place still has it, and to when it can go back with the passphrase of this node.
    pub(super) async fn lost_there(&self) -> History {
        let Ok(Some(b)) = read(&self.data) else { return Default::default() };
        if self.about_place().lock.is_none() {
            return Default::default();
        }
        let file = key_file(&self.data, &b.place());
        tokio::task::spawn_blocking(move || history(&b, Secret::from_file(&file, &[]).ok().as_ref()).unwrap_or_default()).await.unwrap_or_default()
    }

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
        json!({ "url": b.url, "bucket": b.bucket, "folder": b.folder, "region": b.region, "limit": b.limit, "limit_back": b.limit_back, "own_certificate": b.ca.is_some(), "deletes": a.deletes, "replaces": a.replaces, "keep": a.keep, "lock_days": b.lock_days.filter(|d| *d > 0), "lock": a.lock })
    }

    /// Tries the place and only then uses it. Says what the key can do there, and whether there
    /// is a repository already.
    pub async fn set_destination(self: &Arc<Self>, d: Destination) -> Result<Value> {
        if self.second_place().is_some_and(|s| !s.is_far()) {
            return Err(Error::conflict("The second copy is in the folder that the server was given with --backup-copy-dir. Take that option away first"));
        }
        let Ok(_one) = self.copies.turn.try_lock() else { return Err(Error::conflict("The backups are being copied now: cancel it, or wait until it ends")) };
        let (bucket, opens, keep, go_back) = d.bucket(read(&self.data)?.as_ref())?;
        let data = self.data.clone();
        let (powers, exists, lock, back) = tokio::task::spawn_blocking(move || -> Result<_> {
            let powers = try_key(&bucket).map_err(|e| Error::bad(format!("It does not work: {e:#}")))?;
            // Everything is tried with the new one before the one there is now is touched.
            let new = data.join("backup-place-new.json");
            write_private(&new, &serde_json::to_vec_pretty(&bucket)?)?;
            bucket.write_beside(&new)?;
            let lock = lock_of(&bucket)?;
            let file = key_file(&data, &bucket.place());
            let back = go_back.map(|at| put_back(&new, &file, opens.as_deref(), at)).transpose()?;
            let exists = match Repo::header(&new) {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            // What opens the copies went or changed: to when it can go back, the newest first. The page makes a button of each date.
            let lost = || {
                let secret = match &opens {
                    Some(text) => Secret::parse(text).ok(),
                    None => Secret::from_file(&file, &[]).ok(),
                };
                let all = history(&bucket, secret.as_ref()).unwrap_or_default();
                if !all.changes.iter().any(|c| c.keys) {
                    return None;
                }
                let points: Vec<String> = all.points.iter().map(|p| format!("{} ({} backup{})", oxhive_backup::s3::iso_ms(p.at), p.backups, if p.backups == 1 { "" } else { "s" })).collect();
                let what = if secret.is_none() {
                    "Give their passphrase or their recovery key, and it says to when it can go back".into()
                } else if points.is_empty() {
                    "That passphrase or recovery key opens none of it: give the one that those copies had".into()
                } else {
                    format!("Go back to what there was just before {}", points.join(" or "))
                };
                Some(format!("What opens the copies that were there was deleted or changed, and it is still below. {what}. Or choose another folder"))
            };
            let with_lost = |e: anyhow::Error| Error::bad(format!("{e:#}{}", lost().map(|w| format!(". {w}")).unwrap_or_default()));
            if !exists && let Some(why) = lost() {
                return Err(Error::conflict(why));
            }
            if exists {
                match (&opens, file.exists()) {
                    (Some(text), _) => {
                        let secret = Secret::parse(text).map_err(|e| Error::bad(format!("{e:#}")))?;
                        Repo::open_existing(&new, Some(&secret)).map_err(with_lost)?;
                        write_private(&file, text.as_bytes())?;
                    }
                    (None, true) => _ = Repo::open_existing(&new, Some(&Secret::from_file(&file, &[])?)).map_err(with_lost)?,
                    (None, false) => return Err(Error::conflict("There is already a repository there: give its passphrase or its recovery key to use it, or choose another folder")),
                }
            } else if !file.exists() {
                let mut bytes = [0; 24];
                getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
                write_private(&file, bytes.iter().map(|b| format!("{b:02x}")).collect::<String>().as_bytes())?;
            }
            write_private(&data.join(ABOUT), &serde_json::to_vec(&About { deletes: powers.deletes, replaces: powers.replaces, keep, lock: lock.clone() })?)?;
            bucket.write_beside(&data.join(FILE))?;
            std::fs::rename(&new, data.join(FILE))?;
            storage::sync_folder(&data.join(FILE))?;
            let _ = std::fs::remove_file(Bucket::beside(&new));
            Ok((powers, exists, lock, back))
        })
        .await??;
        self.use_place(saved(&self.data));
        self.look_at_second().await;
        self.copies.wake.notify_one();
        Ok(json!({ "deletes": powers.deletes, "replaces": powers.replaces, "exists": exists, "lock": lock, "back": back }))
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
        self.look_at_lock(to)?;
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
        assert_eq!((&r["deletes"], &r["replaces"], &r["exists"], &r["back"]), (&json!(true), &json!(true), &json!(false), &Value::Null));
        assert_eq!((&r["lock"]["ours"], &r["lock"]["days"]), (&json!(true), &json!(0)), "nobody chose any days there");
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

    #[tokio::test(flavor = "multi_thread")]
    async fn for_how_long_nobody_can_delete_is_chosen_by_whoever_keeps_the_copies() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        // The same node receives and sends.
        let sender = |v: Value| m.add_sender(serde_json::from_value(v).unwrap());
        assert!(sender(json!({ "name": "office", "change": true, "lock_days": 30 })).is_err(), "there is nobody with that name");
        assert!(sender(json!({ "name": "office", "address": "127.0.0.1", "deletes": true, "lock_days": 4000 })).is_err());
        assert_eq!(m.senders().await.unwrap()["items"], json!([]), "nothing stays of what was refused");
        sender(json!({ "name": "office", "address": "127.0.0.1", "deletes": true, "lock_days": 30 })).unwrap();
        let keys = m.received().unwrap();
        let k = keys.list().unwrap().remove(0);
        let secret = serde_json::from_slice::<Value>(&std::fs::read(lab.1.join("received/keys.json")).unwrap()).unwrap().to_string();
        let secret = secret.split("\"secret\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let server = tokio::spawn(async move { tls::serve(l, Far::new(keys), None).await.unwrap() });
        let place = |days: Option<u32>| -> Destination {
            serde_json::from_value(json!({ "url": url, "bucket": "office", "folder": "node", "key": k.key, "secret": secret, "keep": Keep::last(1), "lock_days": days })).unwrap()
        };
        let e = m.set_destination(place(Some(5))).await.unwrap_err().message;
        assert!(e.contains("is chosen there") && m.second_place().is_none(), "{e}");
        let r = m.set_destination(place(None)).await.unwrap();
        assert_eq!((&r["deletes"], &r["lock"]["ours"], &r["lock"]["days"]), (&json!(true), &json!(true), &json!(30)));
        let key = m.offer_key(Place::Copy, "me".into(), false).await.unwrap();
        m.create_repository(Place::Copy, "me".into(), key, false).await.unwrap();
        m.set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(1), protect_days: None }).unwrap();
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
            m.copy_backups().await.unwrap();
        }
        // The rule of that place wants one, and it does not fail for having to leave them.
        let there = m.copies().await.unwrap();
        let items = there["items"].as_array().unwrap();
        assert!(items.len() == 3 && there["changes"] == json!([]), "{there}");
        for c in items {
            assert!(c["locked_until"].as_u64().unwrap().abs_diff(now() + 30 * 86400) < 600, "{c}");
        }
        let e = m.delete_backup(Place::Copy, items[0]["id"].as_str().unwrap().into()).await.unwrap_err().message;
        assert!(e.contains("cannot be deleted"), "{e}");
        assert!(m.locked_copies_notices().is_empty());
        // Somebody changes what opens them. Shortly before that is offered, and pressed.
        let file = lab.1.join(FILE);
        let mine = Secret::from_file(&key_file(&lab.1, &Bucket::read(&file).unwrap().place()), &[]).unwrap();
        tokio::task::spawn_blocking(move || Repo::open_existing(&file, Some(&mine)).unwrap().set_passphrase(&Secret::parse("whoever took over the node").unwrap(), Default::default()).unwrap()).await.unwrap();
        let there = m.copies().await.unwrap();
        assert!(there["changes"].as_array().unwrap().len() == 1 && there["points"].as_array().unwrap().len() == 1 && there["points"][0]["backups"] == 3, "{there}");
        let e = m.set_destination(place(None)).await.unwrap_err().message;
        assert!(e.contains("Go back to what there was just before") && e.contains("(3 backups)"), "{e}");
        let mut back = place(None);
        back.go_back = there["points"][0]["at"].as_u64();
        assert_eq!(m.set_destination(back).await.unwrap()["back"]["backups"], 3);
        let there = m.copies().await.unwrap();
        assert!(there["items"].as_array().unwrap().len() == 3 && there["points"] == json!([]), "{there}");
        // Whoever keeps them sees it too. Fewer days are for what is still to come.
        sender(json!({ "name": "office", "change": true, "lock_days": 7 })).unwrap();
        let s = m.senders().await.unwrap()["items"][0].clone();
        assert!(s["lock_days"] == 7 && s["locked_until"].as_u64().unwrap() > now() + 29 * 86400, "{s}");
        // Nothing new came for a long time, and it fills up.
        let mut about = m.about_place();
        let lock = about.lock.as_mut().unwrap();
        lock.ends.insert(100, now() + 3600);
        (lock.daily, lock.room) = (10, Some(35));
        write_private(&lab.1.join(ABOUT), &serde_json::to_vec(&about).unwrap()).unwrap();
        let told = m.locked_copies_notices();
        assert!(told.len() == 2 && told[0]["title"].as_str().unwrap().ends_with("ends in 1 day") && told[1]["title"].as_str().unwrap().ends_with("full in 3 days"), "{told:?}");
        server.abort();
    }
}
