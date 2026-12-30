//! Locations whose disks are kept in several nodes, through `oxhive-store`.
//!
//! As with volumes, what is inside is the same qcow2 image as in a file, so snapshots, backups
//! and copies do not change. The disk is the socket that the store has for it, and only one node
//! at a time can have it: see docs/REPLICATED.md.

use super::*;
use super::Site as SiteOf;
use oxhive_store::BLOCK;
use oxhive_store::api::{self, Ask, Disk as Replicated, FORGIVEN, Fault, Member, Pool, PoolState, PutAside, Safety, Share, stop_note};
use oxhive_store::notes::Note;

const CHANGE: Duration = Duration::from_secs(40);
/// How long QEMU waits for the store to come back before pausing the machine.
const RECONNECT: u32 = 300;
/// For the store to say how a disk is, once it is back.
const LOOKS: Duration = Duration::from_secs(20);
/// Between the clocks of two nodes, in seconds.
const CLOCKS: u64 = 60;

/// Data folders of nodes whose machines do not wait that long.
#[cfg(test)]
static HURRIED: Mutex<Vec<(PathBuf, u32)>> = Mutex::new(vec![]);

fn reconnect(_path: &Path) -> u32 {
    #[cfg(test)]
    if let Some((_, wait)) = HURRIED.lock().unwrap().iter().find(|(d, _)| _path.starts_with(d)) {
        return *wait;
    }
    RECONNECT
}

/// The names under which the machines that run here have their disks.
pub(super) type Sessions = Mutex<HashMap<PathBuf, String>>;

/// By its name.
pub(crate) fn is_replicated(path: &Path) -> bool {
    api::is_disk(path)
}

/// Whether the place for the image has a fixed size, unlike a file.
pub(in crate::manager) fn is_fixed(path: &Path) -> bool {
    is_volume(path) || is_replicated(path)
}

/// Where an image is, for the commands of QEMU.
pub(in crate::manager) fn file_of(path: &Path, session: Option<&str>) -> Value {
    if !is_replicated(path) {
        return json!({ "driver": driver_of(path), "filename": path.to_string_lossy() });
    }
    json!({ "driver": "nbd", "server": { "type": "unix", "path": path.to_string_lossy() }, "export": session.unwrap_or_default(), "reconnect-delay": reconnect(path) })
}

/// How a QEMU says that it has a replicated disk: the name by which it asked for it, empty if with none, and its path. It is
/// `nbd+unix:///NAME?socket=PATH`, as it is, without escaping anything. A confined one was given the connection already open,
/// and says its options, with what we called that connection: the path (`qmp/sockets.rs`), or a number if it started with it.
fn named(file: &str) -> Option<(String, Option<PathBuf>)> {
    if let Some(rest) = file.strip_prefix("nbd+unix:///") {
        let (session, path) = rest.split_once("?socket=")?;
        return Some((session.into(), Some(path.into())));
    }
    let all: Value = serde_json::from_str(file.strip_prefix("json:")?).ok()?;
    let of = if all["file"].is_object() { &all["file"] } else { &all };
    let path = of["server.str"].as_str().filter(|p| p.starts_with('/')).map(PathBuf::from);
    (of["driver"] == "nbd").then(|| (of["export"].as_str().unwrap_or_default().into(), path))
}

/// Whether what a QEMU says that it has open is this disk.
pub(in crate::manager) fn is_open_as(file: &str, disk: &Path) -> bool {
    if is_replicated(disk) { named(file).is_some_and(|(_, p)| p.as_deref() == Some(disk)) } else { Path::new(file) == disk }
}

/// GiB that an image can have in `bytes` of a disk, besides `snapshots` of when it had `old` GiB. Each one may end up keeping a whole copy.
fn most(bytes: u64, old: u64, snapshots: u64) -> u64 {
    let left = bytes.saturating_sub(volumes::room(old << 30).saturating_mul(snapshots));
    (1..=left >> 30).rev().find(|g| volumes::room(g << 30) <= left).unwrap_or(0)
}

/// By which a machine on its way here has a disk. Not the same for all of them: once its device is gone QEMU only says the
/// name, and another disk with it would pass for this one.
fn name_of(id: &str, disk: u64) -> String {
    format!("{id}-{disk:x}")
}

/// The name by which it has it, from all that it has open.
fn session_in(nodes: &Value, path: &Path) -> Option<String> {
    let mut all = nodes.as_array()?.iter().filter_map(|n| named(n["file"].as_str()?));
    all.find(|(s, p)| !s.is_empty() && p.as_deref() == Some(path)).map(|(s, _)| s)
}

/// The same from the device of the disk, for a QEMU that started with it.
fn session_at(blocks: &Value, device: &str) -> Option<String> {
    let b = blocks.as_array()?.iter().find(|b| b["device"] == device)?;
    named(b["inserted"]["file"].as_str()?).map(|(s, _)| s).filter(|s| !s.is_empty())
}

/// The same for its command line, with a prefix for each option.
pub(crate) fn file_options(path: &Path, session: Option<&str>) -> String {
    fn flat(name: &str, v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| flat(&format!("{name}.{k}"), v, out)),
            Value::String(s) if s.is_empty() => {}
            Value::String(s) => out.push(format!("{name}={}", qemu::esc(Path::new(s)))),
            v => out.push(format!("{name}={v}")),
        }
    }
    let mut out = vec![];
    flat("file", &file_of(path, session), &mut out);
    out.join(",")
}

/// `LOCATION:COPIES/FAILURES`, or the location alone, whose disks are then as it says.
pub(super) fn split(location: &str) -> (&str, Option<&str>) {
    location.split_once(':').map_or((location, None), |(l, p)| (l, Some(p)))
}

/// The ways of keeping a disk that these nodes allow, from the safest.
fn choices(p: &Pool) -> Vec<(u32, u32)> {
    let (data, total) = (p.members.iter().filter(|m| !m.witness).count() as u32, p.members.len() as u32);
    let fits = |(c, f): &(u32, u32)| *c <= data && api::needs_witness(*c, *f).is_ok_and(|w| c + u32::from(w) <= total);
    [(5, 2), (4, 2), (3, 1), (2, 1), (2, 0), (1, 0)].into_iter().filter(fits).collect()
}

/// What the location says is asked of the first way that reaches it, or of the best there is.
fn policy(text: Option<&str>, p: &Pool) -> Result<(u32, u32)> {
    let Some(text) = text else {
        let all = choices(p);
        return Ok(all.iter().find(|c| c.1 == p.failures).or(all.first()).copied().unwrap_or((1, 0)));
    };
    let read = |(c, f): (&str, &str)| Some((c.parse().ok()?, f.parse().ok()?));
    let (copies, failures) = text.split_once('/').and_then(read).ok_or_else(|| Error::bad("Say how many copies and how many failures they survive, as in 3/1"))?;
    api::needs_witness(copies, failures).map_err(|e| Error::bad(capital(&e)))?;
    Ok((copies, failures))
}

/// Blocks one after another that the same node had since the same time.
fn runs(all: &[PutAside]) -> Vec<Vec<&PutAside>> {
    let mut sorted: Vec<&PutAside> = all.iter().collect();
    sorted.sort_by_key(|a| (a.written, a.node, a.kept, a.at, a.part, a.place));
    let mut out: Vec<Vec<&PutAside>> = vec![];
    for a in sorted {
        let goes = |l: &&PutAside| (l.written, l.node, l.kept) == (a.written, a.node, a.kept) && l.at.is_some_and(|at| a.at == Some(at + BLOCK as u64));
        match out.last_mut() {
            Some(r) if r.last().is_some_and(goes) => r.push(a),
            _ => out.push(vec![a]),
        }
    }
    out.sort_by_key(|r| (r[0].at.is_none(), r[0].at, r[0].written));
    out
}

fn holder(a: &PutAside, names: &HashMap<u32, String>) -> Option<String> {
    a.node.map(|n| names.get(&n).cloned().unwrap_or_else(|| format!("node {n}")))
}

fn seen(all: &[PutAside]) -> String {
    use sha2::{Digest, Sha256};
    let mut names: Vec<(u64, u64)> = all.iter().map(|a| (a.part, a.place)).collect();
    names.sort_unstable();
    let mut h = Sha256::new();
    names.iter().for_each(|(part, place)| h.update(format!("{part} {place}\n")));
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn moment(at: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(at as i64).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC", t.year(), t.month() as u8, t.day(), t.hour(), t.minute(), t.second())
}

/// A file inside a tar.
fn entry(out: &mut Vec<u8>, name: &str, data: &[u8]) {
    let mut h = [0u8; 512];
    let mut put = |at: usize, text: &str| h[at..at + text.len()].copy_from_slice(text.as_bytes());
    put(0, name);
    put(100, "0000600");
    put(108, "0000000");
    put(116, "0000000");
    put(124, &format!("{:011o}", data.len()));
    put(136, "00000000000");
    put(148, "        ");
    put(156, "0");
    put(257, "ustar\0");
    put(263, "00");
    let sum: u32 = h.iter().map(|b| *b as u32).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    out.extend(h);
    out.extend(data);
    out.resize(out.len().next_multiple_of(512), 0);
}

/// Everything that was put aside, with a list that says what each file is and how to use it.
fn bundle(disk: &str, all: &[PutAside], data: &HashMap<(u64, u64), Vec<u8>>, names: &HashMap<u32, String>) -> Vec<u8> {
    let mut text = format!("What was put aside of the replicated disk {disk}\n\nThe last confirmed version of these parts of the disk was lost. Each file has what one node still had there,\nolder or newer than what was lost, exactly as it was written. The disk does not use it.\n\nTo try one, on a copy of the image of the disk and never on the disk itself:\n  dd if=FILE of=COPY bs={BLOCK} seek=PLACE conv=notrunc\n\n");
    let mut files = vec![];
    for r in runs(all) {
        let get = |a: &&PutAside| data.get(&(a.part, a.place)).filter(|d| d.len() == BLOCK);
        // Those that cannot be read split the run.
        let mut at = 0;
        while at < r.len() {
            let whole: Vec<u8> = r[at..].iter().map_while(get).flatten().copied().collect();
            let Some(start) = r[at].at.filter(|_| !whole.is_empty()) else {
                text += &format!("Cannot be read any more: {}\n", r[at].at.map_or("a block, and it is not known which one".into(), |a| format!("the block at byte {a}")));
                at += 1;
                continue;
            };
            let name = format!("at-{start}-from-{}-{}.raw", r[at].written, r[at].node.unwrap_or(0));
            text += &format!("{name}\n  PLACE {}, {} bytes from byte {start} of the image. {} had it, from a use of the disk that began {}.\n  It was put aside in the one that began {}.\n", start / BLOCK as u64, whole.len(), holder(r[at], names).unwrap_or_default(), moment(r[at].written), moment(r[at].kept));
            at += whole.len() / BLOCK;
            files.push((name, whole));
        }
    }
    let mut out = vec![];
    entry(&mut out, "README.txt", text.as_bytes());
    files.iter().for_each(|(name, d)| entry(&mut out, name, d));
    out.resize(out.len() + 1024, 0);
    out
}

fn refused(e: Fault) -> Error {
    Error::conflict(capital(&e.message))
}

/// What a location can still take, and in all, counting each copy.
fn room(p: &PoolState) -> (u64, u64) {
    let data = |slot| p.share.pool.members.iter().any(|m| m.slot == slot && !m.witness);
    let mut works: Vec<(u64, u64)> = p.nodes.iter().filter(|n| data(n.slot) && n.connected && n.problem.is_none()).map(|n| (n.free, n.total)).collect();
    works.sort_unstable_by(|a, b| b.cmp(a));
    let copies = policy(None, &p.share.pool).map_or(1, |p| p.0 as usize);
    works.get(copies.min(works.len()).wrapping_sub(1)).copied().unwrap_or_default()
}

impl Site {
    fn state(&self, data: &Path) -> anyhow::Result<PoolState> {
        let all: Vec<PoolState> = api::ask(data, &Ask::Status {}, PATIENCE - Duration::from_secs(1)).map_err(|e| anyhow::anyhow!("{} is not available: {e}", self.words()))?;
        all.into_iter().find(|p| Some(&p.share.pool.id) == self.spec.replicated.as_ref()).ok_or_else(|| anyhow::anyhow!("{} is not available: the store of this node does not know it", self.words()))
    }

    /// Blocks, but not for ever.
    pub(super) fn look_at_store(&self, files: &[PathBuf]) -> anyhow::Result<Space> {
        let p = self.state(self.store())?;
        // None is that it is missing, and an image takes something: 0 is that it is not known.
        let stored = |f: &PathBuf| p.disks.iter().find(|(d, _)| f.file_name().is_some_and(|n| n == Replicated::file(d.id).as_str())).map(|(_, s)| s.stored.unwrap_or(0));
        let mut notes = vec![];
        for n in &p.nodes {
            if let Some(e) = &n.problem {
                let name = p.share.pool.members.iter().find(|m| m.slot == n.slot).map_or("?", |m| &m.name);
                notes.push(format!("{name} {e}"));
            }
        }
        let (free, total) = room(&p);
        let health = p.disks.iter().map(|d| d.1.safety).max_by_key(|s| match s {
            Safety::Complete => 0,
            Safety::Rebuilding => 1,
            Safety::Unknown => 2,
            Safety::AtRisk => 3,
            Safety::Stopped => 4,
        });
        let away = |m: &&Member| !p.nodes.iter().any(|n| n.slot == m.slot && (n.connected || n.connecting));
        let several = json!({
            "failures": p.share.pool.failures, "health": health.unwrap_or(Safety::Complete),
            "forgotten": p.disks.iter().any(|d| d.1.forgotten),
            "aside": p.asides.values().sum::<u64>() * BLOCK as u64,
            "choices": choices(&p.share.pool).into_iter().map(|(copies, failures)| json!({ "copies": copies, "failures": failures })).collect::<Vec<_>>(),
            "nodes": p.share.pool.members.iter().map(|m| &m.name).collect::<Vec<_>>(),
            "connecting": p.nodes.iter().any(|n| n.connecting),
            "away": p.share.pool.members.iter().filter(away).map(|m| &m.name).collect::<Vec<_>>(),
        });
        Ok(Space { free, total, files: files.iter().map(stored).collect(), notes, several: Some(several), ..Default::default() })
    }

    /// The data folder. The sockets are in `store/disks/POOL` in it.
    fn store(&self) -> &Path {
        self.spec.path.ancestors().nth(3).unwrap_or(&self.spec.path)
    }

    async fn ask_store<T: serde::de::DeserializeOwned + Send + 'static>(&self, question: Ask) -> std::result::Result<T, Fault> {
        ask(self.store(), question).await
    }

    pub(super) async fn remove_replicated(&self, id: u64) -> Option<std::io::Result<()>> {
        match self.ask_store::<bool>(Ask::Delete { disk: id, mine: true }).await {
            Err(e) if e.absent => None,
            Ok(false) => {
                eprintln!("Warning: the replicated disk {id:012x} was not deleted: a machine of another node had it last, or has it now");
                Some(Ok(()))
            }
            Err(e) if e.message.contains("no such") => Some(Ok(())),
            done => Some(done.map(drop).map_err(|e| std::io::Error::other(e.message))),
        }
    }
}

async fn ask<T: serde::de::DeserializeOwned + Send + 'static>(data: &Path, question: Ask) -> std::result::Result<T, Fault> {
    let data = data.to_path_buf();
    let answer = aside(CHANGE + Duration::from_secs(1), move || api::ask(&data, &question, CHANGE)).await;
    answer.unwrap_or_else(|| Err(Fault::absent("the store (oxhive-store) does not answer")))
}

impl Manager {
    /// What the store says of every location, with the machine of each disk.
    pub async fn replicated_page(&self) -> Result<Value> {
        let name = sysinfo::System::host_name().filter(|n| is_safe_name(n, 63)).unwrap_or_else(|| "this-node".into());
        let node = json!({ "name": name, "fingerprint": self.nodes.fingerprint });
        let all = match ask::<Vec<PoolState>>(&self.data, Ask::Status {}).await {
            Err(e) if e.absent => return Ok(json!({ "running": false, "node": node, "problem": capital(&e.message), "locations": [] })),
            all => all.map_err(refused)?,
        };
        let owners: HashMap<String, (u32, usize)> = self.entries().iter().map(|e| e.vm()).flat_map(|v| {
            let id = v.id;
            v.disks.into_iter().enumerate().filter_map(move |(i, d)| Some((d.place?.file, (id, i))))
        }).collect();
        let mut out = vec![];
        for p in all {
            let disks: Vec<Value> = p.disks.iter().map(|(d, s)| {
                let owner = owners.get(&Replicated::file(d.id));
                json!({ "disk": d, "state": s, "file": Replicated::file(d.id), "machine": owner.map(|o| o.0), "index": owner.map(|o| o.1), "aside": p.asides.get(&d.id).map_or(0, |n| n * BLOCK as u64) })
            }).collect();
            out.push(json!({ "id": p.share.pool.id, "name": p.share.pool.name, "rev": p.share.pool.rev, "failures": p.share.pool.failures, "folder": p.share.folder, "capacity_mib": p.share.capacity_mib, "me": p.me, "members": p.share.pool.members, "nodes": p.nodes, "disks": disks }));
        }
        Ok(json!({ "running": true, "node": node, "locations": out }))
    }

    /// This node starts to be part of a replicated location, or learns that it has changed.
    ///
    /// `drive` is one of its locations in a folder, or the data folder. That and the space are only
    /// chosen when it joins.
    pub async fn join_replicated(&self, pool: Pool, drive: Option<&str>, capacity_mib: Option<u64>) -> Result<()> {
        check_name(&pool.name)?;
        let _one = self.create.lock().await;
        let (id, name) = (pool.id.clone(), pool.name.clone());
        let old = self.storage.sites().into_iter().find(|s| s.spec.name.eq_ignore_ascii_case(&name));
        if old.as_ref().is_some_and(|s| s.spec.replicated.as_ref() != Some(&id)) {
            return Err(Error::conflict(format!("There is already a location called {name}")));
        }
        let known = ask::<Vec<PoolState>>(&self.data, Ask::Status {}).await.map_err(refused)?.into_iter().find(|p| p.share.pool.id == id);
        let share = match (known, capacity_mib) {
            (Some(p), _) => Share { pool, ..p.share },
            (None, None) => return Err(Error::bad("Say how much space this node gives")),
            (None, Some(capacity_mib)) => {
                let site = self.storage.site(drive)?;
                if site.spec.pool.is_some() || site.spec.replicated.is_some() {
                    return Err(Error::bad("The copies can only be in a location that is a folder"));
                }
                let (here, server) = (site.clone(), self.storage.server.clone());
                let space = aside(PATIENCE, move || here.look(&server, &[])).await.context("the drive does not answer")??;
                if space.free >> 20 < capacity_mib {
                    return Err(Error::conflict(format!("Only {} GiB are free there", space.free >> 30)));
                }
                let folder = if drive.is_some() { site.spec.path.join("oxhive-store") } else { self.data.join("store/copies") };
                std::fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
                Share { pool, folder, capacity_mib }
            }
        };
        ask::<bool>(&self.data, Ask::Join { share }).await.map_err(refused)?;
        if old.is_some() {
            return Ok(());
        }
        let path = self.data.join(api::DISKS).join(&id);
        self.keep_location(Spec { name, path, id: id.clone(), pool: None, safe_writes: Default::default(), safely: None, replicated: Some(id) }).await
    }

    pub async fn leave_replicated(&self, name: &str) -> Result<()> {
        let site = self.storage.site(Some(name)).map_err(|e| Error::not_found(e.message))?;
        let Some(id) = site.spec.replicated.clone() else { return Err(Error::bad("That location is not replicated")) };
        self.forget_location(name).await?;
        match ask::<bool>(&self.data, Ask::Leave { pool: id }).await {
            Err(e) if !e.message.contains("no such location") => {
                // It is still there, so it has to be seen.
                let _one = self.create.lock().await;
                self.keep_location(site.spec.clone()).await?;
                Err(refused(e))
            }
            _ => Ok(()),
        }
    }

    /// Of a disk that is stopped until somebody decides, because of what was forgotten.
    pub async fn go_on_replicated(&self, location: &str, file: &str) -> Result<()> {
        let site = self.storage.site(Some(location)).map_err(|e| Error::not_found(e.message))?;
        let disk = Replicated::parse(file).filter(|_| site.spec.replicated.is_some()).ok_or_else(|| Error::not_found("There is no such replicated disk"))?;
        site.ask_store::<bool>(Ask::GoOn { disk }).await.map(drop).map_err(refused)
    }

    /// Whether somebody decided, after `since`, that a disk goes on without what only one node had. An error if it cannot be known, or if the disk
    /// cannot be used now.
    pub(in crate::manager) async fn is_given_up(&self, file: &Path, number: usize, since: u64) -> Result<bool> {
        let site = self.storage.site_of(file);
        let not_yet = |why: String| Error::conflict(format!("The machine is not resumed yet, and nothing is lost by waiting: disk {number}, in {}, {why}", site.words()));
        let id = file.file_name().and_then(|n| Replicated::parse(n.to_str()?)).ok_or_else(|| Error::not_found("There is no such replicated disk"))?;
        let until = Instant::now() + LOOKS;
        let state = loop {
            let all = site.ask_store::<Vec<PoolState>>(Ask::Status {}).await.map_err(|e| not_yet(format!("cannot be used now: {}", e.message)))?;
            let state = all.into_iter().flat_map(|p| p.disks).find(|(d, _)| d.id == id).map(|(_, s)| s);
            match state {
                Some(s) if s.forgotten || !matches!(s.safety, Safety::Unknown | Safety::Stopped) => break s,
                // One that has just come back has not joined the other nodes yet.
                Some(s) if s.safety == Safety::Stopped && Instant::now() > until => return Err(not_yet(format!("cannot be used now: {}", s.words))),
                _ if Instant::now() > until => return Err(not_yet("does not say yet how it is".into())),
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        };
        if state.forgotten {
            return Err(not_yet("waits for somebody to decide in the storage page".into()));
        }
        // Of more than half of the nodes: this one may have been away when it was decided.
        let note = self.read_note(&site, stop_note(id)).await.map_err(|e| not_yet(format!("cannot be used now: {e:#}")))?;
        Ok(note.is_some_and(|n| n.text.starts_with(FORGIVEN) && n.epoch + CLOCKS >= since))
    }

    async fn asides(&self, location: &str, file: &str) -> Result<(Arc<SiteOf>, u64, Vec<PutAside>)> {
        let site = self.storage.site(Some(location)).map_err(|e| Error::not_found(e.message))?;
        let disk = Replicated::parse(file).filter(|_| site.spec.replicated.is_some()).ok_or_else(|| Error::not_found("There is no such replicated disk"))?;
        let all = site.ask_store(Ask::Asides { disk }).await.map_err(refused)?;
        Ok((site, disk, all))
    }

    /// Of the nodes of the location of a disk.
    async fn names_of(&self, disk: u64) -> Result<HashMap<u32, String>> {
        let all = ask::<Vec<PoolState>>(&self.data, Ask::Status {}).await.map_err(refused)?;
        let p = all.into_iter().find(|p| p.disks.iter().any(|d| d.0.id == disk));
        Ok(p.map(|p| p.share.pool.members.into_iter().map(|m| (m.slot, m.name)).collect()).unwrap_or_default())
    }

    /// What was put aside of a disk, for whoever has to decide what to do with it. `seen` names all of it, so that
    /// nothing is discarded that was not there to be seen.
    pub async fn aside_replicated(&self, location: &str, file: &str) -> Result<Value> {
        let (_, disk, all) = self.asides(location, file).await?;
        let names = self.names_of(disk).await?;
        let list: Vec<Value> = runs(&all).iter().map(|r| json!({ "at": r[0].at, "bytes": r.len() * BLOCK, "node": holder(r[0], &names), "written": r[0].written, "kept": r[0].kept })).collect();
        Ok(json!({ "bytes": all.len() * BLOCK, "seen": seen(&all), "runs": list }))
    }

    pub async fn aside_file(&self, location: &str, file: &str) -> Result<Vec<u8>> {
        let (site, disk, all) = self.asides(location, file).await?;
        if all.is_empty() {
            return Err(Error::not_found("Nothing is put aside of that disk"));
        }
        let names = self.names_of(disk).await?;
        let mut data = HashMap::new();
        for some in all.iter().filter(|a| a.at.is_some()).map(|a| (a.part, a.place)).collect::<Vec<_>>().chunks(64) {
            if let Ok(d) = site.ask_store::<Vec<u8>>(Ask::TakeAside { disk, pieces: some.to_vec() }).await {
                data.extend(some.iter().copied().zip(d.as_chunks::<BLOCK>().0.iter().map(|b| b.to_vec())));
                continue;
            }
            // One that cannot be read does not take the others with it.
            for p in some {
                match site.ask_store::<Vec<u8>>(Ask::TakeAside { disk, pieces: vec![*p] }).await {
                    Ok(d) => _ = data.insert(*p, d),
                    Err(e) if e.absent => return Err(refused(e)),
                    Err(_) => {}
                }
            }
        }
        Ok(bundle(file, &all, &data, &names))
    }

    pub async fn discard_aside(&self, location: &str, file: &str, what: &str) -> Result<()> {
        let (site, disk, all) = self.asides(location, file).await?;
        if seen(&all) != what {
            return Err(Error::conflict("What is put aside has changed since you looked. Look at it again before discarding it"));
        }
        site.ask_store::<bool>(Ask::DiscardAside { disk, pieces: all.iter().map(|a| (a.part, a.place)).collect() }).await.map(drop).map_err(refused)
    }

    /// Deletes a disk that no machine of this node has. Those of others are only known when they
    /// use it, so it is up to whoever asks.
    pub async fn delete_replicated(&self, location: &str, file: &str) -> Result<()> {
        let site = self.storage.site(Some(location)).map_err(|e| Error::not_found(e.message))?;
        let id = Replicated::parse(file).filter(|_| site.spec.replicated.is_some()).ok_or_else(|| Error::not_found("There is no such replicated disk"))?;
        let _one = self.create.lock().await;
        let spot = Spot { location: Some(location.into()), file: file.into() };
        if self.is_wanted(&spot) {
            return Err(Error::conflict("That disk is in use"));
        }
        site.ask_store::<bool>(Ask::Delete { disk: id, mine: false }).await.map(drop).map_err(refused)
    }

    pub(super) async fn allot_replicated(self: &Arc<Self>, site: &Arc<Site>, index: usize, name: &str, size_gib: u64, wanted: Option<&str>) -> Result<NewFile> {
        let pool = site.spec.replicated.clone().unwrap_or_default();
        let (here, data) = (site.clone(), self.data.clone());
        let p = aside(PATIENCE, move || here.state(&data)).await.context("the store (oxhive-store) does not answer")??;
        let (copies, failures) = policy(wanted, &p.share.pool)?;
        let d: Replicated = site.ask_store(Ask::Create { pool, label: format!("{name}-{index}"), size_gib, copies, failures }).await.map_err(refused)?;
        let file = Replicated::file(d.id);
        let (path, place) = (site.file(&file), Place { location: site.spec.name.clone(), file, ..Default::default() });
        // The store finishes on its own what it begins, so if we die here somebody has to delete a disk
        // without machine: the page shows it.
        let held = self.hold(vec![Self::spot(0, index, &Some(place.clone()), false)])?;
        Ok(NewFile { path, place: Some(place), _held: held })
    }

    /// Before a disk grows to `size_gib`. What QEMU sees of a replicated one has a size that is fixed when it is created, from the
    /// one that it had then, and its snapshots are inside too: an image that needs more would stop its machine once it is written.
    pub(in crate::manager) async fn require_room_to_grow(&self, e: &Entry, vm: &Vm, index: usize, size_gib: u64) -> Result<()> {
        let path = self.disk_file(vm, index)?;
        let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(Replicated::parse) else { return Ok(()) };
        let all = ask::<Vec<PoolState>>(&self.data, Ask::Status {}).await.map_err(refused)?;
        let room = all.iter().flat_map(|p| &p.disks).find(|(d, _)| d.id == id).map(|(d, _)| d.blocks() * BLOCK as u64).context("the store of this node does not know that disk")?;
        let snapshots = match e.runtime() {
            Some(_) => e.block_devices(vm.disks.len()).await?.remove(index).snapshots,
            None => self.disk_snapshots(&self.drive(vm.number(index), path).await?.path).await?,
        }.len() as u64;
        let d = &vm.disks[index];
        let old = d.size_gib.max(d.place.as_ref().and_then(|p| p.widest).unwrap_or(0));
        let most = most(room, old, snapshots);
        if size_gib <= most {
            return Ok(());
        }
        let can = if most > d.size_gib { format!("can grow up to {most} GiB") } else { "cannot grow".into() };
        let (kept, delete) = if snapshots == 0 { (String::new(), "") } else { (format!(", and what its snapshots may need ({snapshots}) comes out of it too"), "delete snapshots, or ") };
        Err(Error::conflict(format!("Where it is, this disk {can}: its room was fixed when it was created there{kept}. To make it larger, {delete}move it to another location, make it larger there and move it back")))
    }

    /// For the state of the TPM of a machine: one more disk, in as many nodes as `like`.
    pub(in crate::manager) async fn allot_beside(self: &Arc<Self>, site: &Arc<Site>, name: &str, like: &str) -> Result<NewFile> {
        let id = Replicated::parse(like).context("that disk is not replicated")?;
        let all = ask::<Vec<PoolState>>(&self.data, Ask::Status {}).await.map_err(refused)?;
        let (pool, rules) = all.iter().flat_map(|p| &p.disks).find(|(d, _)| d.id == id).map(|(d, _)| (d.pool.clone(), d.rules.clone())).context("the store of this node does not know that disk")?;
        let d: Replicated = site.ask_store(Ask::Create { pool, label: format!("{name}-tpm"), size_gib: 1, copies: rules.copies, failures: rules.failures }).await.map_err(refused)?;
        let file = Replicated::file(d.id);
        let (path, place) = (site.file(&file), Place { location: site.spec.name.clone(), file, ..Default::default() });
        let held = self.hold(vec![Self::spot(0, 0, &Some(place.clone()), false)])?;
        Ok(NewFile { path, place: Some(place), _held: held })
    }

    /// The replicated disks of a machine, by the number that the store gives them. That of its TPM too: whoever has them has it.
    fn replicated_disks(&self, vm: &Vm) -> Result<Vec<(PathBuf, u64)>> {
        let files = self.disk_files(vm)?.into_iter().chain(self.tpm_file(vm)?);
        Ok(files.filter_map(|f| Some((f.clone(), Replicated::parse(f.file_name()?.to_str()?)?))).collect())
    }

    /// Whether this node could start the machine with the latest data of its replicated disks, once
    /// it is decided that nobody else has it. Changes nothing.
    pub(in crate::manager) async fn can_open_replicated(&self, vm: &Vm) -> Result<()> {
        for (_, disk) in self.replicated_disks(vm)? {
            ask::<bool>(&self.data, Ask::CanOpen { disk, guard: Some(u64::MAX) }).await.map_err(refused)?;
        }
        Ok(())
    }

    /// Whether a machine of another node has any of its replicated disks: false if that node does not answer, and none if nobody
    /// has them. An error if that is not known: a disk that cannot be asked about cannot be used either.
    pub(in crate::manager) async fn has_elsewhere(&self, vm: &Vm) -> Result<Option<bool>> {
        let mut had = None;
        for (_, disk) in self.replicated_disks(vm)? {
            match ask::<bool>(&self.data, Ask::CanOpen { disk, guard: None }).await {
                Ok(_) => {}
                Err(e) if e.message.contains("in use on") => had = Some(had == Some(true) || !e.message.contains("does not answer")),
                Err(e) => return Err(refused(e)),
            }
        }
        Ok(had)
    }

    /// For a machine that is on its way here: its QEMU reads the disks through the node that has
    /// them, and what it writes waits until `take_followed`. `id` tells one move from another.
    pub(in crate::manager) async fn follow_replicated(&self, vm: &Vm, id: &str) -> Result<()> {
        for (path, disk) in self.replicated_disks(vm)? {
            let session = name_of(id, disk);
            ask::<bool>(&self.data, Ask::Follow { disk, session: session.clone() }).await.map_err(refused)?;
            self.storage.sessions.lock().unwrap().insert(path, session);
        }
        Ok(())
    }

    /// As much work as `take_followed`, to know how long it will take.
    pub(in crate::manager) async fn rehearse_replicated(&self, vm: &Vm) -> Result<()> {
        let mut all = tokio::task::JoinSet::new();
        for (_, disk) in self.replicated_disks(vm)? {
            let data = self.data.clone();
            all.spawn(async move { ask::<bool>(&data, Ask::Rehearse { disk }).await });
        }
        while let Some(done) = all.join_next().await {
            done.context("internal failure")?.map_err(refused)?;
        }
        Ok(())
    }

    /// The node that had them has given the machine up for good. All at once: the guest is stopped. If one is not
    /// taken, the others may have been. Without an answer of any of them, that is what is told.
    pub(in crate::manager) async fn take_followed(&self, e: &Entry) -> std::result::Result<(), Fault> {
        let files = self.replicated_disks(&e.vm()).map_err(|e| e.message)?;
        #[cfg(test)]
        if tests::is_silent(&self.data) {
            return Err(Fault::absent("the store (oxhive-store) does not answer"));
        }
        let told: Option<Vec<_>> = files.iter().map(|(path, disk)| Some((*disk, self.session_of(path)?))).collect();
        let disks = match told {
            Some(l) => l,
            // Taken by another name, its QEMU could not write in them. It is asked again until it says it.
            None => self.names_in(e, files).await.map_err(|e| Fault::absent(e.message))?,
        };
        #[cfg(test)]
        let disks = disks.into_iter().enumerate().map(|(i, (disk, session))| (disk, if tests::is_refused(&self.data, i) { String::new() } else { session })).collect();
        self.take_all(disks).await
    }

    async fn take_all(&self, disks: Vec<(u64, String)>) -> std::result::Result<(), Fault> {
        let (mut all, mut no) = (tokio::task::JoinSet::new(), None::<Fault>);
        for (disk, session) in disks {
            let data = self.data.clone();
            all.spawn(async move { ask::<bool>(&data, Ask::Open { disk, session, guard: None, force: true }).await });
        }
        while let Some(done) = all.join_next().await {
            if let Err(f) = done.unwrap_or_else(|e| Err(Fault::absent(format!("internal failure: {e}"))))
                && no.as_ref().is_none_or(|n| f.absent && !n.absent)
            {
                no = Some(f);
            }
        }
        no.map_or(Ok(()), Err)
    }

    /// The names by which a QEMU has these disks, as it says them: Oxhive may have started again since it gave them, and
    /// be another version.
    async fn names_in(&self, e: &Entry, files: Vec<(PathBuf, u64)>) -> Result<Vec<(u64, String)>> {
        let vm = e.vm();
        let (nodes, blocks) = (e.qmp("query-named-block-nodes", Some(json!({ "flat": true }))).await?, e.qmp("query-block", None).await?);
        let all = self.disk_files(&vm)?;
        let mut disks = vec![];
        for (path, disk) in files {
            let device = || all.iter().position(|f| *f == path).and_then(|i| session_at(&blocks, &qemu::disk_name(&vm, i)));
            let of_tpm = || Some(&path).filter(|p| !all.contains(p)).and_then(|_| crate::tpm::session(&self.vm_dir(vm.id)));
            let session = session_in(&nodes, &path).or_else(device).or_else(|| self.session_of(&path)).or_else(of_tpm).ok_or_else(|| Error::conflict(format!("QEMU does not say how it has {}", path.display())))?;
            self.storage.sessions.lock().unwrap().insert(path, session.clone());
            disks.push((disk, session));
        }
        Ok(disks)
    }

    /// The machine did not get to run at the other node, which may have taken any of its disks: this one takes them again, for
    /// the QEMU that has it stopped.
    pub(in crate::manager) async fn take_back(&self, e: &Entry) -> Result<()> {
        let files = self.replicated_disks(&e.vm())?;
        if files.is_empty() {
            return Ok(());
        }
        self.take_all(self.names_in(e, files).await?).await.map_err(refused)
    }

    /// A person says that the machine is this node's, whatever the other did with it.
    pub(in crate::manager) async fn keep_replicated(&self, vm: &Vm) -> Result<()> {
        for (_, disk) in self.replicated_disks(vm)? {
            ask::<bool>(&self.data, Ask::Keep { disk }).await.map_err(refused)?;
        }
        Ok(())
    }

    // ---- What other nodes have to know of a machine ----

    pub(in crate::manager) async fn read_note(&self, site: &SiteOf, name: String) -> anyhow::Result<Option<Note>> {
        site.ask_store(Ask::Get { pool: site.mark().into(), name }).await.map_err(|e| anyhow::anyhow!(e.message))
    }

    /// Kept once more than half of the nodes have it. Refused if there is one with a higher epoch.
    pub(in crate::manager) async fn write_note(&self, site: &SiteOf, name: String, epoch: u64, text: String) -> anyhow::Result<()> {
        let turn = self.read_note(site, name.clone()).await?.filter(|n| n.epoch == epoch).map_or(0, |n| n.turn) + 1;
        let note = Note { name, epoch, turn, text };
        site.ask_store::<bool>(Ask::Put { pool: site.mark().into(), note }).await.map(drop).map_err(|e| anyhow::anyhow!(e.message))
    }

    /// Takes the replicated disks for a machine about to start. With `epoch`, of whoever decides
    /// where it runs, even if the node that had them does not answer; and from then on nobody
    /// with a lower one can.
    pub(in crate::manager) async fn open_replicated(&self, vm: &Vm, epoch: Option<u64>) -> Result<()> {
        for (path, disk) in self.replicated_disks(vm)? {
            self.take_replicated(path, disk, epoch).await?;
        }
        Ok(())
    }

    /// The same for one disk, if it is replicated.
    pub(in crate::manager) async fn open_one(&self, path: &Path) -> Result<()> {
        self.take_one(path, None).await
    }

    /// The same, in the turn of whoever decides where its machine runs.
    pub(in crate::manager) async fn take_one(&self, path: &Path, epoch: Option<u64>) -> Result<()> {
        match path.file_name().and_then(|n| n.to_str()).and_then(Replicated::parse) {
            Some(disk) => self.take_replicated(path.into(), disk, epoch).await,
            None => Ok(()),
        }
    }

    async fn take_replicated(&self, path: PathBuf, disk: u64, epoch: Option<u64>) -> Result<()> {
        let session = crate::auth::random_hex(12)?;
        ask::<bool>(&self.data, Ask::Open { disk, session: session.clone(), guard: epoch, force: false }).await.map_err(refused)?;
        self.storage.sessions.lock().unwrap().insert(path, session);
        Ok(())
    }

    /// How the disks of each location kept in several nodes are now. The rest is looked at once a minute, and here
    /// that is late: another node completes a disk two minutes after nobody has it.
    pub async fn copies_now(&self) -> HashMap<String, Value> {
        let mut out = HashMap::new();
        for s in self.storage.sites().into_iter().filter(|s| s.is_replicated()) {
            let seen = s.probe(&self.storage.server, vec![]).await;
            out.insert(s.spec.name.clone(), seen.ok().and_then(|s| s.several).map_or(json!("unknown"), |s| s["health"].clone()));
        }
        out
    }

    /// By which nodes a QEMU has a disk open, if it is asked before its device goes: then only the name is left.
    pub(in crate::manager) async fn opened_as(&self, e: &Entry, device: &str, disk: &Path) -> Result<impl Fn(&str) -> bool + use<>> {
        let its = if is_replicated(disk) { session_at(&e.qmp("query-block", None).await?, device).or_else(|| self.session_of(disk)) } else { None };
        let disk = disk.to_path_buf();
        Ok(move |file: &str| is_open_as(file, &disk) || its.as_ref().is_some_and(|its| named(file).is_some_and(|(s, path)| path.is_none() && s == *its)))
    }

    pub(in crate::manager) fn session_of(&self, path: &Path) -> Option<String> {
        self.storage.sessions.lock().unwrap().get(path).cloned()
    }
}

#[cfg(test)]
pub(in crate::manager) mod tests {
    use super::*;

    /// Data folders of nodes whose store refuses to give the disks of a machine that arrives, from this one on.
    static REFUSED: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(vec![]);

    pub(super) fn is_refused(data: &Path, disk: usize) -> bool {
        REFUSED.lock().unwrap().iter().any(|(d, from)| d == data && disk >= *from)
    }

    /// Data folders of nodes whose store does not answer the next time that a machine that arrives needs its disks.
    static SILENT: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

    pub(super) fn is_silent(data: &Path) -> bool {
        let mut all = SILENT.lock().unwrap();
        all.iter().position(|d| d == data).map(|i| all.remove(i)).is_some()
    }

    #[test]
    fn a_qemu_says_how_it_has_a_disk() {
        let nodes = json!([{ "file": "/a.qcow2" }, { "node-name": "x" }, { "file": "nbd+unix:///ab12?socket=/d/store/disks/p/1.nbd" }]);
        assert_eq!(session_in(&nodes, Path::new("/d/store/disks/p/1.nbd")).as_deref(), Some("ab12"));
        assert_eq!(session_in(&nodes, Path::new("/d/store/disks/p/2.nbd")), None);
        // As QEMU 8.2 says it: with no name, and confined, given by us and since it started.
        let disk = Path::new("/a b%20/store/disks/p1/00000000004d.nbd");
        let given = |export: &str, fd: &str| format!(r#"json:{{"driver": "qcow2", "file": {{"server.str": "{fd}", "driver": "nbd", "export": "{export}", "server.type": "fd"}}}}"#);
        let (open, with) = (format!("nbd+unix:///?socket={}", disk.display()), given("", &disk.to_string_lossy()));
        assert!(is_open_as(&open, disk) && is_open_as(&with, disk));
        for other in ["nothing".into(), disk.display().to_string(), format!("{open}.nbd"), format!("nbd+unix:///?socket=/x{}", disk.display()), given("", "7"), with.replace("4d", "4e"), with.replace("nbd\", \"export", "file\", \"export")] {
            assert!(!is_open_as(&other, disk), "{other}");
        }
        assert!(is_open_as("/a.qcow2", Path::new("/a.qcow2")) && !is_open_as("/a.qcow2", Path::new("/b/a.qcow2")));
        assert_eq!(session_in(&json!([{ "file": given("ab12", &disk.to_string_lossy()) }]), disk).as_deref(), Some("ab12"));
        let blocks = json!([{ "device": "disk0", "inserted": { "file": given("cd34", "7") } }, { "device": "disk1" }]);
        assert_eq!((session_at(&blocks, "disk0").as_deref(), session_at(&blocks, "disk1")), (Some("cd34"), None));
    }

    #[test]
    fn what_was_put_aside_comes_out_as_it_was() {
        let one = |block: Option<u64>, place, written| PutAside { part: 1, place, at: block.map(|b| b * BLOCK as u64), node: block.map(|_| 2), written, kept: 2_000_000_000 };
        let all = [one(Some(8), 4, 7), one(Some(7), 2, 7), one(Some(9), 6, 7), one(Some(8), 8, 5), one(None, 10, 0)];
        assert_eq!(runs(&all).iter().map(|r| r.iter().map(|a| a.place).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec![2, 4, 6], vec![8], vec![10]]);
        let mut other = all.clone();
        other.reverse();
        assert_eq!(seen(&all), seen(&other));
        assert_ne!(seen(&all), seen(&all[1..]));
        // The last one of the run is no longer there.
        let data = [(4, 40u8), (2, 20), (8, 80)].map(|(p, v)| ((1, p), vec![v; BLOCK])).into();
        let tar = bundle("x", &all, &data, &[(2, "two".to_string())].into());
        assert!(tar.len().is_multiple_of(512));
        let (mut at, mut files) = (0, vec![]);
        while tar[at] != 0 {
            let h = &tar[at..at + 512];
            let text = |r: std::ops::Range<usize>| String::from_utf8(h[r].iter().copied().take_while(|b| *b != 0).collect()).unwrap();
            let len = usize::from_str_radix(&text(124..136), 8).unwrap();
            let sum: u32 = h.iter().enumerate().map(|(i, b)| if (148..156).contains(&i) { 32 } else { *b as u32 }).sum();
            assert_eq!(u32::from_str_radix(&text(148..154), 8).unwrap(), sum);
            files.push((text(0..100), tar[at + 512..at + 512 + len].to_vec()));
            at += 512 + len.next_multiple_of(512);
        }
        assert_eq!(files.len(), 3);
        let readme = String::from_utf8(files[0].1.clone()).unwrap();
        assert!(readme.contains("PLACE 7, 8192 bytes") && readme.contains("two had it") && readme.contains(&format!("the block at byte {}", 9 * BLOCK)) && readme.contains("not known which one"), "{readme}");
        assert_eq!(files[1], (format!("at-{}-from-7-2.raw", 7 * BLOCK), [vec![20; BLOCK], vec![40; BLOCK]].concat()));
        assert_eq!(files[2], (format!("at-{}-from-5-2.raw", 8 * BLOCK), vec![80; BLOCK]));
    }

    #[test]
    fn policies_and_options() {
        assert_eq!(split("safe:3/1"), ("safe", Some("3/1")));
        assert_eq!(split("safe"), ("safe", None));
        let pool = |data: u32, all: u32, failures| {
            let member = |slot| Member { slot, fingerprint: slot.to_string(), name: slot.to_string(), address: "x:1".into(), witness: slot > data, replaced: false, place: String::new() };
            Pool { id: "p".into(), name: "p".into(), rev: 1, members: (1..=all).map(member).collect(), failures }
        };
        assert_eq!([(1, 1, 0), (2, 2, 0), (2, 2, 1), (2, 3, 1), (3, 3, 1), (3, 3, 0), (4, 5, 2), (5, 5, 2)].map(|(d, t, f)| policy(None, &pool(d, t, f)).unwrap()), [(1, 0), (2, 0), (2, 0), (2, 1), (3, 1), (2, 0), (4, 2), (5, 2)]);
        assert_eq!(policy(Some("2/1"), &pool(5, 5, 1)).unwrap(), (2, 1));
        for bad in ["", "3", "3/2", "a/b", "-1/0", "9/1"] {
            assert!(policy(Some(bad), &pool(5, 5, 1)).is_err(), "{bad}");
        }
        let disk = Path::new("/data/store/disks/p1/00000000004d.nbd");
        let text = file_options(disk, Some("s1"));
        for part in ["file.driver=nbd", "file.export=s1", "file.server.type=unix", "file.server.path=/data/store/disks/p1/00000000004d.nbd", "file.reconnect-delay=300"] {
            assert!(text.contains(part), "{text}");
        }
        assert_eq!(file_options(Path::new("/a,b.qcow2"), None), "file.driver=file,file.filename=/a,,b.qcow2");
    }

    #[test]
    fn the_largest_that_fits_counts_its_snapshots() {
        let room = |first: u64| (first * api::ROOM + 16) << 30;
        assert_eq!([(1, 0), (10, 0), (100, 0)].map(|(first, n)| most(room(first), first, n)), [31, 175, 1615]);
        // 10 GiB, later 100, with snapshots of after it grew.
        assert_eq!([1, 2].map(|n| most(room(10), 100, n)), [75, 0]);
        assert_eq!(most(room(10), 10, 15), 24);
        for (bytes, old, n) in [(room(10), 10, 3), (room(1), 1, 20), (room(4096), 9000, 7), (0, 1, 0)] {
            let g = most(bytes, old, n);
            let taken = |g: u64| volumes::room(g << 30) + n * volumes::room(old << 30);
            assert!((g == 0 || taken(g) <= bytes) && taken(g + 1) > bytes, "{bytes} {old} {n}: {g}");
        }
    }

    // ---- With the service, as another process ----

    #[cfg(unix)]
    pub(in crate::manager) mod served {
        use super::super::super::tests::{Drives, message};
        use super::*;
        use crate::manager::backup::tests::Lab;
        use crate::manager::move_disk::tests::{SECTORS, check_guest, check_rounds, grows_and_moves, install_guest, install_rounds, until_written, writes};
        use oxhive_store::daemon::{Daemon, Options};
        use std::process::{Child, Command, Stdio};
        use std::sync::atomic::{AtomicU32, Ordering};

        /// The service itself, for the tests below: this program again, with only this in it.
        #[test]
        #[ignore = "a part of the tests below"]
        fn serves() {
            let [data, at] = ["OXHIVE_TEST_STORE", "OXHIVE_TEST_STORE_AT"].map(|v| std::env::var(v).unwrap());
            std::thread::spawn(|| {
                let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
                std::process::exit(0);
            });
            let rt = tokio::runtime::Runtime::new().unwrap();
            let d = rt.block_on(async {
                let d = Daemon::start(Options::new(data.into())).unwrap();
                let l = tokio::net::TcpListener::bind(at).await.unwrap();
                tokio::spawn(oxhive_store::link::serve(l, d.identity(), d.clone()));
                d
            });
            d.control().unwrap();
        }

        /// A free one that the system gives to nobody by itself: another test could take one of those before the service begins, or while it is off.
        fn free_address() -> String {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            loop {
                let n = std::process::id().wrapping_mul(97).wrapping_add(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
                let at = format!("127.0.0.1:{}", 12_000 + n % 18_000);
                if std::net::TcpListener::bind(&at).is_ok() {
                    return at;
                }
            }
        }

        struct Store(PathBuf, String, Option<Child>);

        /// A free address that the system gives to nobody by itself: another test could take one of those before the service begins, or
        /// while it is off.
        fn free_address() -> String {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            loop {
                let n = std::process::id().wrapping_mul(97).wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
                let at = format!("127.0.0.1:{}", 12_000 + n % 18_000);
                if std::net::TcpListener::bind(&at).is_ok() {
                    return at;
                }
            }
        }

        impl Store {
            async fn start(&mut self) {
                let me = std::env::current_exe().unwrap();
                let mut c = Command::new(me);
                let log = self.0.join("store-said.txt");
                let said = || std::fs::File::options().create(true).append(true).open(&log).unwrap();
                c.args(["--ignored", "--exact", "manager::storage::replicated::tests::served::serves", "--nocapture"]).env("OXHIVE_TEST_STORE", &self.0).env("OXHIVE_TEST_STORE_AT", &self.1);
                self.2 = Some(c.stdin(Stdio::piped()).stdout(said()).stderr(said()).spawn().unwrap());
                let start = Instant::now();
                while let Err(why) = ask::<Vec<PoolState>>(&self.0, Ask::Status {}).await {
                    let ended = self.2.as_mut().unwrap().try_wait().unwrap();
                    assert!(start.elapsed() < Duration::from_secs(60) && ended.is_none(), "the service at {} does not start: {why:?}, {ended:?}, {}", self.1, std::fs::read_to_string(&log).unwrap());
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }

            /// As kill -9.
            fn kill(&mut self) {
                if let Some(mut c) = self.2.take() {
                    c.kill().unwrap();
                    c.wait().unwrap();
                }
            }
        }

        impl Drop for Store {
            fn drop(&mut self) {
                self.kill();
            }
        }

        /// The laboratory with the location `safe`, in this many nodes. The rest have a manager
        /// without machines.
        pub(in crate::manager) struct Site {
            pub d: Drives,
            others: Vec<Lab>,
            stores: Vec<Store>,
        }

        impl Site {
            pub(in crate::manager) async fn new(nodes: usize) -> Self {
                let d = Drives::new().await;
                let mut others = vec![];
                for _ in 1..nodes {
                    others.push(Lab::new().await);
                }
                let labs: Vec<&Lab> = std::iter::once(&d.lab).chain(&others).collect();
                let ports: Vec<String> = labs.iter().map(|_| free_address()).collect();
                let members: Vec<Member> = labs.iter().zip(&ports).enumerate().map(|(i, (l, at))| Member { slot: i as u32 + 1, fingerprint: l.0.nodes.fingerprint.clone(), name: format!("n{}", i + 1), address: at.clone(), witness: false, replaced: false, place: String::new() }).collect();
                let doors: Vec<_> = labs.iter().map(|_| {
                    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                    l.set_nonblocking(true).unwrap();
                    let at = l.local_addr().unwrap().to_string();
                    (l, at)
                }).collect();
                let mut stores = vec![];
                for (l, at) in labs.iter().zip(&ports) {
                    for m in members.iter().filter(|m| m.fingerprint != l.0.nodes.fingerprint) {
                        let there = labs.iter().position(|l| l.0.nodes.fingerprint == m.fingerprint).unwrap();
                        l.0.nodes.pair(crate::nodes::Peer { name: m.name.clone(), fingerprint: m.fingerprint.clone(), address: Some(doors[there].1.clone()) }).unwrap();
                    }
                    let mut s = Store(l.1.clone(), at.clone(), None);
                    s.start().await;
                    stores.push(s);
                }
                for (l, (door, _)) in labs.iter().zip(doors) {
                    let tasks = Arc::new(crate::tasks::Tasks::load(l.1.join("tasks.jsonl")));
                    tokio::spawn(l.0.clone().serve_nodes(tokio::net::TcpListener::from_std(door).unwrap(), tasks.clone()));
                    tokio::spawn(l.0.clone().follow_moves(tasks));
                    let pool = Pool { id: "p1".into(), name: "safe".into(), rev: 1, members: members.clone(), failures: 1 };
                    l.0.join_replicated(pool, None, Some(4096)).await.unwrap();
                }
                let s = Self { d, others, stores };
                s.until("the nodes see each other", |p| p.nodes.iter().all(|n| n.connected && n.problem.is_none() && n.free > 0)).await;
                s
            }

            async fn pool(&self) -> Option<PoolState> {
                ask::<Vec<PoolState>>(&self.d.lab.1, Ask::Status {}).await.ok()?.pop()
            }

            async fn until(&self, what: &str, f: impl Fn(&PoolState) -> bool) {
                let start = Instant::now();
                while !self.pool().await.is_some_and(|p| f(&p)) {
                    assert!(start.elapsed() < Duration::from_secs(90), "too long until {what}: {:?}", self.pool().await);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }

            /// The same machine in another node, as whoever shares its configuration would leave it.
            async fn elsewhere(&mut self, node: usize) -> Arc<Manager> {
                let l = &mut self.others[node - 2];
                l.0.disconnect().await;
                let (from, to) = (self.d.lab.0.vm_dir(100), l.0.vm_dir(100));
                std::fs::remove_dir_all(&to).unwrap();
                std::fs::create_dir(&to).unwrap();
                for f in std::fs::read_dir(from).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|x| x == "json")) {
                    std::fs::copy(&f, to.join(f.file_name().unwrap())).unwrap();
                }
                let _ = std::fs::remove_file(to.join("runtime.json"));
                l.0 = Lab::open(&l.1);
                l.0.clone()
            }
        }

        pub(in crate::manager) fn safe(policy: &str) -> Option<String> {
            Some(format!("safe{policy}"))
        }

        /// What it costs that each write says its own error. With `--release --ignored --nocapture`, and nothing else running.
        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "only measures"]
        async fn what_a_copy_costs() {
            let s = Site::new(3).await;
            let (m, from) = (&s.d.lab.0, s.d.root.0.join("from.raw"));
            const MIB: usize = 1024;
            let f = std::fs::File::create(&from).unwrap();
            assert!(Command::new("head").args(["-c", &format!("{MIB}M"), "/dev/urandom"]).stdout(f).status().unwrap().success());
            let source = format!("driver=raw,file.driver=file,file.filename={}", qemu::esc(&from));
            let mut all = HashMap::<&str, Vec<f64>>::new();
            for i in 0..8 {
                // One and the other in turns, and the first one changes.
                let how = if (i + i / 2) % 2 == 0 { "writeback" } else { "writethrough" };
                let new = m.allot(&m.vm_dir(100), 50 + i, "test", 1, Some("safe"), false).await.unwrap();
                m.create_image(&new.path, Some((MIB as u64) << 20), None, None).await.unwrap();
                let t = Instant::now();
                qemu::img(&m.tools, ["convert", "-t", how, "-n", "--image-opts", &source, "--target-image-opts", &qemu::image_options(&new.path)]).await.unwrap();
                let speed = MIB as f64 * 1.048576 / t.elapsed().as_secs_f64();
                println!("{how}: {speed:.0} MB/s");
                all.entry(how).or_default().push(speed);
                assert_eq!(qemu::img(&m.tools, ["compare", "--image-opts", &source, &qemu::image_options(&new.path)]).await.unwrap().trim(), "Images are identical.");
            }
            for (how, mut speeds) in all {
                speeds.sort_by(f64::total_cmp);
                println!("{how}: {speeds:.0?}, middle {:.0} MB/s", (speeds[1] + speeds[2]) / 2.0);
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_replicated_disk_does_what_the_others_do() {
            let s = Site::new(3).await;
            let (d, m) = (&s.d, s.d.lab.0.clone());
            m.start(100).await.unwrap();
            d.lab.guest(0, "write -P 1 0 4M").await;
            // There and back while it runs, and there again.
            m.move_disk(100, 0, safe("")).await.unwrap();
            d.lab.guest(0, "write -P 2 1M 1M").await;
            assert!(is_replicated(&m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap()));
            m.move_disk(100, 0, None).await.unwrap();
            d.lab.guest(0, "write -P 3 2M 1M").await;
            m.move_disk(100, 0, safe(":2/1")).await.unwrap();
            d.lab.guest(0, "write -P 4 3M 1M").await;
            s.until("the ones left behind are deleted", |p| p.disks.len() == 1).await;
            let p = s.pool().await.unwrap();
            assert_eq!((p.disks[0].0.rules.copies, p.disks[0].0.rules.failures, p.disks[0].0.at.witness.is_some()), (2, 1, true));
            let new = serde_json::from_value(json!({ "size_gib": 1, "location": "safe" })).unwrap();
            let no = message(m.add_disk(100, new)).await;
            assert!(no.contains("machine off"), "{no}");
            assert_eq!(s.pool().await.unwrap().disks.len(), 1, "refused before creating it");
            m.snapshot_create(100, "live").await.unwrap();
            m.backup(100, false).await.unwrap();
            m.stop(100).await.unwrap();
            d.holds(0, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]).await;

            m.start(100).await.unwrap();
            d.lab.guest(0, "write -P 5 0 1M").await;
            m.stop(100).await.unwrap();
            m.snapshot_create(100, "off").await.unwrap();
            m.resize_disk(100, 0, 2).await.unwrap();
            d.holds(0, &[(0, 5), (1, 2), (1500, 0)]).await;
            // Stopped, with its snapshots, to other copies and out.
            m.move_disk(100, 0, safe(":3/1")).await.unwrap();
            m.move_disk(100, 0, Some("a".into())).await.unwrap();
            m.move_disk(100, 0, safe("")).await.unwrap();
            m.snapshot_delete(100, "off").await.unwrap();
            m.snapshot_rollback(100, "live").await.unwrap();
            d.holds(0, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]).await;
            m.snapshot_delete(100, "live").await.unwrap();

            // Over itself, and what it had is kept until somebody decides.
            let backup = d.lab.newest().await["id"].as_str().unwrap().to_string();
            m.start(100).await.unwrap();
            d.lab.guest(0, "write -P 8 0 4M").await;
            m.stop(100).await.unwrap();
            for no in [message(m.put_back(backup.clone(), vec![], true)).await, message(m.run_backup(backup.clone(), None, true, vec![], true, false)).await] {
                assert!(no.contains("Disk 0 goes to safe") && no.contains("later without stopping"), "{no}");
            }
            assert_eq!(s.pool().await.unwrap().disks.len(), 1, "refused before beginning");
            m.put_back(backup.clone(), vec![], false).await.unwrap();
            assert!(is_replicated(&m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap()));
            m.clean_leftovers().await;
            assert_eq!(s.pool().await.unwrap().disks.len(), 2, "it can still go back");
            d.holds(0, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]).await;
            m.start(100).await.unwrap();
            m.stop(100).await.unwrap();
            m.go_back(100).await.unwrap();
            d.holds(0, &[(0, 8), (3, 8), (4, 0)]).await;
            m.put_back(backup.clone(), vec![0], false).await.unwrap();
            m.keep_restored(100).await.unwrap();
            d.holds(0, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 0)]).await;
            s.until("what it had is deleted", |p| p.disks.len() == 1).await;
            // One made with the machine off has the same.
            m.backup(100, false).await.unwrap();
            let off = d.lab.newest().await["id"].as_str().unwrap().to_string();
            assert_ne!(off, backup);
            let id = m.restore_backup(off, None, true, vec![None]).await.unwrap();
            let files = [100, id].map(|id| m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap().into_os_string());
            qemu::img(&m.tools, ["compare".into(), files[0].clone(), files[1].clone()]).await.unwrap();
            m.delete(id).await.unwrap();
            // From the backup at once, and there while it runs.
            tokio::spawn(m.clone().follow_arrivals());
            let quick = m.run_backup(backup.clone(), None, true, vec![None], true, false).await.unwrap();
            let start = Instant::now();
            while m.entry(quick).unwrap().arriving().is_some() {
                assert!(start.elapsed() < Duration::from_secs(120), "its disks do not arrive");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            m.move_disk(quick, 0, safe("")).await.unwrap();
            m.stop(quick).await.unwrap();
            m.delete(quick).await.unwrap();

            // From it, a copy and a linked one.
            let restored = m.restore_backup(backup, None, true, vec![safe(""), None]).await.unwrap();
            let file = |id: u32| m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap();
            let same = async |a: u32, b: u32| qemu::img(&m.tools, ["compare".into(), file(a).into_os_string(), file(b).into_os_string()]).await.map(drop);
            assert!(is_replicated(&file(restored)));
            same(100, restored).await.unwrap();
            m.set_template(100, true).await.unwrap();
            let make = async |v: Value| m.clone_vm(100, serde_json::from_value(v).unwrap()).await.unwrap();
            let copy = make(json!({ "name": "copy" })).await;
            assert!(is_replicated(&file(copy)));
            // One made from a template cannot depend on it here, but it can come complete.
            assert!(message(m.clone_vm(100, serde_json::from_value(json!({ "name": "no", "linked": true })).unwrap())).await.contains("depend"));
            m.set_template(restored, false).await.unwrap();
            m.move_disk(restored, 0, None).await.unwrap();
            m.set_template(restored, true).await.unwrap();
            let linked = m.clone_vm(restored, serde_json::from_value(json!({ "name": "linked", "linked": true })).unwrap()).await.unwrap();
            assert!(message(m.move_disk(linked, 0, safe(""))).await.contains("depends"));
            m.start(linked).await.unwrap();
            m.move_disk(linked, 0, safe("")).await.unwrap();
            m.stop(linked).await.unwrap();
            assert!(is_replicated(&file(linked)));
            same(100, copy).await.unwrap();
            same(100, linked).await.unwrap();

            let all = m.replicated_page().await.unwrap();
            assert_eq!(all["locations"][0]["disks"].as_array().unwrap().iter().filter(|d| d["machine"].is_u64()).count(), 3, "{all}");
            assert!(message(m.leave_replicated("safe")).await.contains("disks"));
            for id in [linked, copy, restored, 100] {
                m.delete(id).await.unwrap();
            }
            m.clean_leftovers().await;
            s.until("nothing is left", |p| p.disks.is_empty()).await;
        }

        /// It would be taken, and its machine would stop once what is written goes past the end of the room.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_disk_does_not_grow_past_its_room() {
            let s = Site::new(3).await;
            let (d, m) = (&s.d, s.d.lab.0.clone());
            let size = || m.entry(100).unwrap().vm().disks[0].size_gib;
            let seen = || async {
                let drive = m.drive(0, m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap()).await.unwrap();
                let v: Value = serde_json::from_str(&qemu::img(&m.tools, ["info".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "--output=json".as_ref(), drive.path.as_os_str()]).await.unwrap()).unwrap();
                v["virtual-size"].as_u64().unwrap() >> 30
            };
            m.move_disk(100, 0, safe("")).await.unwrap();
            // Both with the machine off and on.
            for on in [false, true] {
                if on { m.start(100).await.unwrap() }
                let no = message(m.resize_disk(100, 0, 40)).await;
                assert!(no.contains("up to 31 GiB") && no.contains("move it back") && !no.contains("snapshots"), "{no}");
                assert_eq!(size(), 1);
            }
            m.snapshot_create(100, "s").await.unwrap();
            let no = message(m.resize_disk(100, 0, 31)).await;
            assert!(no.contains("up to 30 GiB") && no.contains("may need (1)"), "{no}");
            m.stop(100).await.unwrap();
            assert_eq!(seen().await, 1, "refused before anything is changed");
            assert_eq!(message(m.resize_disk(100, 0, 31)).await, no);
            m.resize_disk(100, 0, 30).await.unwrap();
            // Another one could need all that is left.
            m.snapshot_create(100, "t").await.unwrap();
            let no = message(m.resize_disk(100, 0, 31)).await;
            assert!(no.contains("cannot grow") && no.contains("delete snapshots"), "{no}");
            for one in ["s", "t"] { m.snapshot_delete(100, one).await.unwrap() }
            m.resize_disk(100, 0, 31).await.unwrap();
            assert_eq!((size(), seen().await), (31, 31));
            assert!(message(m.resize_disk(100, 0, 40)).await.contains("cannot grow"));
            // As it says: elsewhere, and back.
            m.move_disk(100, 0, None).await.unwrap();
            m.resize_disk(100, 0, 40).await.unwrap();
            m.move_disk(100, 0, safe("")).await.unwrap();
            m.start(100).await.unwrap();
            m.resize_disk(100, 0, 500).await.unwrap();
            d.lab.guest(0, "write -P 7 499G 1M").await;
            m.stop(100).await.unwrap();
            assert_eq!((size(), seen().await), (500, 500));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn the_guest_does_not_notice_that_the_service_dies() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            install_guest(&s.d).await;
            m.move_disk(100, 0, safe("")).await.unwrap();
            m.start(100).await.unwrap();
            // The one of this node, which has the disk, and the others.
            for (i, n) in [0, 1, 0, 2, 0].into_iter().enumerate() {
                until_written(&m, (i as u32 + 1) * 200).await;
                s.stores[n].kill();
                tokio::time::sleep(Duration::from_millis(500)).await;
                assert_eq!(serde_json::to_value(m.view(100).unwrap()).unwrap()["status"], "running");
                s.stores[n].start().await;
            }
            until_written(&m, 1200).await;
            // Its memory put away, it goes on although the service that has its disks is another one by then.
            m.suspend(100).await.unwrap();
            s.stores[0].kill();
            s.stores[0].start().await;
            m.start(100).await.unwrap();
            until_written(&m, 100).await;
            m.stop(100).await.unwrap();
            check_guest(&s.d, 1300).await;
            s.until("it is complete", |p| p.disks.iter().all(|d| d.1.safety == Safety::Complete)).await;
            assert_eq!(m.copies_now().await["safe"], "complete");
            // What the alerts read, long before anybody completes it.
            s.stores[1].kill();
            s.until("it is told", |p| p.disks.iter().all(|d| d.1.safety == Safety::AtRisk)).await;
            assert_eq!(m.copies_now().await["safe"], "at_risk");
        }

        /// How long QEMU waits for the service, and how long that is away, in seconds.
        const WAITS: u32 = 5;
        const AWAY: u64 = 15;

        /// A machine that goes round its disk, paused because the service was away for longer than QEMU waits, and the service back.
        async fn away_too_long(confined: bool) -> Site {
            let mut s = Site::new(3).await;
            HURRIED.lock().unwrap().push((s.d.lab.1.clone(), WAITS));
            install_rounds(&s.d).await;
            s.d.lab.0.move_disk(100, 0, safe("")).await.unwrap();
            if confined {
                s.d.lab.0.disconnect().await;
                s.d.lab.0 = Lab::open_with(&s.d.lab.1, |t| t.confine = crate::confine::Mode::Required);
            }
            let m = s.d.lab.0.clone();
            m.start(100).await.unwrap();
            until_written(&m, 700).await;
            let e = m.entry(100).unwrap();
            s.stores[0].kill();
            let since = Instant::now();
            while e.qmp("query-status", None).await.unwrap()["status"] != "io-error" {
                assert!(since.elapsed() < Duration::from_secs(u64::from(WAITS) + 60), "it is not paused");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(since.elapsed() >= Duration::from_secs(u64::from(WAITS) - 1), "it did not wait");
            m.refresh(&e).await;
            let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
            assert!(v["problem"].as_str().unwrap().contains("Nothing was lost") && v["problem_stays"] == false && v["problem_unknown"] == false, "{v}");
            let said = m.command(100, "cont").await.unwrap_err().message;
            assert!(said.contains("not resumed yet") && e.failed.lock().unwrap().is_none(), "{said}");
            tokio::time::sleep(Duration::from_secs(AWAY).saturating_sub(since.elapsed())).await;
            println!("the service was away for {:?}", since.elapsed());
            s.stores[0].start().await;
            s
        }

        async fn goes_on_where_it_was(confined: bool) {
            let s = away_too_long(confined).await;
            let m = s.d.lab.0.clone();
            let (e, had) = (m.entry(100).unwrap(), writes(&m).await);
            let pid = e.runtime().unwrap().pid;
            assert!(had < SECTORS.into());
            m.command(100, "cont").await.unwrap();
            // One that was asked again may count twice, so it is waited for until it has nothing more to write.
            until_written(&m, SECTORS).await;
            let mut last = 0;
            while last != writes(&m).await {
                last = writes(&m).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
            assert!(v["status"] == "running" && v["problem"].is_null() && e.runtime().unwrap().pid == pid && e.failed.lock().unwrap().is_none(), "{v}");
            m.stop(100).await.unwrap();
            check_rounds(&s.d).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_machine_goes_on_where_it_was_after_its_service_was_away_too_long() {
            goes_on_where_it_was(false).await;
        }

        #[cfg(target_os = "linux")]
        #[tokio::test(flavor = "multi_thread")]
        async fn a_confined_one_goes_on_too_after_its_service_was_away_too_long() {
            goes_on_where_it_was(true).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn it_does_not_go_on_where_it_was_if_some_data_was_given_up() {
            let s = away_too_long(false).await;
            let m = s.d.lab.0.clone();
            let file = m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap();
            let (site, id) = (m.storage.site_of(&file), Replicated::parse(file.file_name().unwrap().to_str().unwrap()).unwrap());
            let now = crate::tasks::now();
            // Decided before it started, it has nothing to do with it.
            assert!(!m.is_given_up(&file, 0, now).await.unwrap());
            m.write_note(&site, stop_note(id), now, format!("{FORGIVEN}1")).await.unwrap();
            assert!(!m.is_given_up(&file, 0, now + 2 * CLOCKS).await.unwrap());
            let said = m.command(100, "cont").await.unwrap_err().message;
            assert!(said.contains("only one node had"), "{said}");
            let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
            assert!(v["status"] == "paused" && v["problem_stays"] == true, "{v}");
            m.stop(100).await.unwrap();
            m.start(100).await.unwrap();
            until_written(&m, 100).await;
            m.stop(100).await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_machine_starts_on_another_node_when_its_own_dies() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            // Both disks, or nothing would be left of the machine elsewhere.
            m.move_disk(100, 0, safe("")).await.unwrap();
            m.move_disk(100, 1, safe(":2/1")).await.unwrap();
            m.start(100).await.unwrap();
            s.d.lab.guest(0, "write -P 6 0 8M").await;
            s.d.lab.guest(0, "flush").await;
            let other = s.elsewhere(2).await;
            let vm = other.entry(100).unwrap().vm();
            // It is in use there.
            assert!(other.can_open_replicated(&vm).await.is_ok(), "whoever asks has to know that it is off there");
            let text = message(other.start(100)).await;
            assert!(text.contains("n1") || text.contains("use"), "{text}");
            // The node goes away, but not its machine: it cannot write any more.
            s.stores[0].kill();
            assert!(other.open_replicated(&vm, None).await.is_err(), "nobody said that the other one is gone");
            other.can_open_replicated(&vm).await.unwrap();
            other.open_replicated(&vm, Some(7)).await.unwrap();
            assert!(message(other.open_replicated(&vm, Some(6))).await.contains("epoch") || other.open_replicated(&vm, Some(6)).await.is_err());
            other.start(100).await.unwrap();
            let l = &s.others[0];
            l.guest(0, "write -P 7 4M 8M").await;
            l.guest(0, "flush").await;
            // The first one comes back, with its machine still wanting to write.
            s.stores[0].start().await;
            tokio::spawn({
                let e = m.entry(100).unwrap();
                async move { e.qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk0 \"write -P 9 0 1M\"" }))).await.is_ok() }
            });
            tokio::time::sleep(Duration::from_secs(3)).await;
            m.kill_for_test(100).await;
            other.stop(100).await.unwrap();
            s.until("the first one is up to date", |p| p.disks.len() == 2 && p.disks.iter().all(|d| d.1.safety == Safety::Complete)).await;
            // It can come home, with what was written elsewhere.
            m.open_replicated(&vm, Some(8)).await.unwrap();
            m.start(100).await.unwrap();
            m.stop(100).await.unwrap();
            s.d.holds(0, &[(0, 6), (3, 6), (4, 7), (11, 7), (12, 0)]).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_disk_that_grew_comes_and_goes_whole() {
            for running in [true, false] {
                let s = Site::new(3).await;
                grows_and_moves(&s.d, &[safe(""), None], running).await;
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn an_old_description_does_not_take_the_disks_with_it() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            for i in 0..2 {
                m.move_disk(100, i, safe("")).await.unwrap();
            }
            m.start(100).await.unwrap();
            s.d.lab.guest(0, "write -P 6 0 4M").await;
            m.stop(100).await.unwrap();
            // It runs in the second node from now on, and there it is off.
            let other = s.elsewhere(2).await;
            other.start(100).await.unwrap();
            s.others[0].guest(0, "write -P 7 0 1M").await;
            other.stop(100).await.unwrap();
            m.delete(100).await.unwrap();
            m.clean_leftovers().await;
            assert!(m.storage.leftovers.lock().unwrap().is_empty(), "it is not tried again");
            assert_eq!(s.pool().await.unwrap().disks.len(), 2);
            other.start(100).await.unwrap();
            other.stop(100).await.unwrap();
            other.delete(100).await.unwrap();
            other.clean_leftovers().await;
            s.until("its own node deletes them", |p| p.disks.is_empty()).await;
        }

        /// All its disks in several nodes, and nothing with its number in the second one.
        async fn ready_to_go(s: &Site) -> Arc<Manager> {
            let (m, other) = (&s.d.lab.0, &s.others[0].0);
            other.delete(100).await.unwrap();
            for i in 0..m.entry(100).unwrap().vm().disks.len() {
                m.move_disk(100, i, safe("")).await.unwrap();
            }
            other.clone()
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_running_machine_moves_and_its_disks_stay() {
            let s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            install_guest(&s.d).await;
            let other = ready_to_go(&s).await;
            m.start(100).await.unwrap();
            until_written(&m, 200).await;
            let asked = m.check_migration(100, &other.nodes.fingerprint, None, None).await.unwrap();
            assert_eq!((&asked["stay"], &asked["used"], &asked["reasons"], &asked["why_copied"]), (&json!(["safe"]), &json!(0), &json!([]), &Value::Null), "{asked}");
            let asked = m.check_migration(100, &other.nodes.fingerprint, None, Some(crate::manager::Disks::Copy)).await.unwrap();
            assert!(asked["stay"].is_null() && asked["used"].as_u64() > Some(0) && asked["reasons"] == json!([]), "{asked}");
            // Without saying anything of the disks. Drives of tests are slow, so the pause may be long.
            let trip = |to: &Manager| serde_json::from_value(json!({ "node": to.nodes.fingerprint, "pause_ms": 1500 })).unwrap();
            println!("{}", m.migrate(100, trip(&other)).await.unwrap());
            assert!(m.entry(100).is_err());
            until_written(&other, 200).await;
            assert_eq!(s.pool().await.unwrap().disks.len(), 2, "nothing was copied");
            // And home, while the service of a node that keeps a copy is dying.
            println!("{}", other.migrate(100, trip(&m)).await.unwrap());
            until_written(&m, 200).await;
            m.stop(100).await.unwrap();
            check_guest(&s.d, 600).await;
            m.start(100).await.unwrap();
            m.stop(100).await.unwrap();
            // Off, only its settings go.
            println!("{}", m.migrate(100, trip(&other)).await.unwrap());
            assert!(m.entry(100).is_err());
            assert_eq!(s.pool().await.unwrap().disks.len(), 2, "nothing was copied");
            other.start(100).await.unwrap();
            until_written(&other, 20).await;
            other.stop(100).await.unwrap();
            println!("{}", other.migrate(100, trip(&m)).await.unwrap());
            m.start(100).await.unwrap();
            // Whoever wants a copy says so.
            let copy = serde_json::from_value(json!({ "node": other.nodes.fingerprint, "pause_ms": 1500, "disks": "copy" })).unwrap();
            println!("{}", m.migrate(100, copy).await.unwrap());
            until_written(&other, 20).await;
            assert!(other.entry(100).unwrap().vm().disks.iter().all(|d| d.place.is_none()));
            m.clean_leftovers().await;
            s.until("the old ones are gone", |p| p.disks.is_empty()).await;
            other.stop(100).await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn the_disks_of_a_machine_that_came_are_told_apart() {
            let s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            m.start(100).await.unwrap();
            let trip = serde_json::from_value(json!({ "node": other.nodes.fingerprint, "pause_ms": 1500 })).unwrap();
            println!("{}", m.migrate(100, trip).await.unwrap());
            let e = other.entry(100).unwrap();
            let files = other.disk_files(&e.vm()).unwrap();
            assert_eq!(files.len(), 2);
            let names: Vec<String> = files.iter().map(|f| other.session_of(f).unwrap()).collect();
            assert!(names[0] != names[1] && names.iter().all(|n| n.len() <= 64), "{names:?}");
            let nodes = e.qmp("query-named-block-nodes", Some(json!({ "flat": true }))).await.unwrap();
            // The same that its QEMU says, whether or not it was given them already open.
            other.storage.sessions.lock().unwrap().clear();
            let said = other.names_in(&e, other.replicated_disks(&e.vm()).unwrap()).await.unwrap();
            assert_eq!(said.into_iter().map(|(_, n)| n).collect::<Vec<_>>(), names, "{nodes}");
            // As one that started confined says it: with a number instead of the path.
            let left = |n: &str| format!(r#"json:{{"server.str": "7", "driver": "nbd", "export": "{n}", "server.type": "fd"}}"#);
            for (i, f) in files.iter().enumerate() {
                let its = other.opened_as(&e, &format!("disk{i}"), f).await.unwrap();
                assert!(its(&left(&names[i])) && !its(&left(&names[1 - i])), "disk {i}: {names:?}");
                let open: Vec<&str> = nodes.as_array().unwrap().iter().filter_map(|n| n["file"].as_str()).filter(|f| its(f)).collect();
                assert!(!open.is_empty() && open.iter().all(|o| named(o).is_some_and(|(n, _)| n == names[i])), "disk {i}: {open:?}");
            }
            // Both are its own: what it writes in each one stays there.
            let l = &s.others[0];
            for i in 0..2 {
                l.guest(i, &format!("write -P {} 0 1M", 5 + i)).await;
                l.guest(i, "flush").await;
            }
            other.stop(100).await.unwrap();
        }

        #[cfg(target_os = "linux")]
        #[tokio::test(flavor = "multi_thread")]
        async fn a_machine_is_copied_while_it_runs() {
            use crate::manager::copy_live::tests::{has, separated};
            let s = Site::new(3).await;
            let (d, m) = (&s.d, s.d.lab.0.clone());
            m.move_disk(100, 0, safe("")).await.unwrap();
            m.start(100).await.unwrap();
            d.lab.guest(0, "write -P 7 0 2M").await;
            // One in the same location, and one in a folder.
            let copy = |l: Value| serde_json::from_value(json!({ "name": "copy", "locations": l })).unwrap();
            let made = async |l: Value| {
                let (ids, said) = m.copy_running(100, copy(l), false).await.unwrap();
                assert!(m.entry(ids[0]).unwrap().runtime().is_some(), "{said}");
                ids[0]
            };
            let there = made(json!([])).await;
            let folder = made(json!([null])).await;
            assert_eq!([there, folder].map(|id| is_replicated(&m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap())), [true, false]);
            d.lab.guest(0, "write -P 8 0 2M").await;
            for id in [there, folder] {
                assert!(has(&m, id, 0, 1, 7).await, "{id}");
                separated(&m, id).await;
                assert!(has(&m, id, 0, 1, 7).await && has(&m, 100, 0, 1, 8).await, "{id}");
                m.stop(id).await.unwrap();
            }
            m.stop(100).await.unwrap();
        }

        /// It is given its disks already open, so what QEMU says of them is something else.
        #[cfg(target_os = "linux")]
        #[tokio::test(flavor = "multi_thread")]
        async fn a_confined_machine_has_them_too() {
            let mut s = Site::new(3).await;
            s.d.lab.0.disconnect().await;
            s.d.lab.0 = Lab::open_as(&s.d.lab.1, "tcg".into(), |t| t.confine = crate::confine::Mode::Required);
            let (d, m) = (&s.d, s.d.lab.0.clone());
            m.start(100).await.unwrap();
            let e = m.entry(100).unwrap();
            assert_eq!(e.runtime().unwrap().confinement.unwrap().level, crate::confine::Level::Full);
            d.lab.guest(0, "write -P 1 0 4M").await;
            m.move_disk(100, 0, safe("")).await.unwrap();
            d.lab.guest(0, "write -P 2 1M 1M").await;
            // As after starting Oxhive again: only its QEMU knows by which name it has it. First given later, then since it started.
            for turn in 0..2 {
                let path = m.disk_file(&e.vm(), 0).unwrap();
                let had = m.session_of(&path).unwrap();
                m.storage.sessions.lock().unwrap().clear();
                m.take_back(&e).await.unwrap();
                assert_eq!(m.session_of(&path), Some(had));
                d.lab.guest(0, &format!("write -P {} 2M 1M", 3 + turn)).await;
                m.stop(100).await.unwrap();
                d.holds(0, &[(0, 1), (1, 2), (2, 3 + turn), (3, 1), (4, 0)]).await;
                if turn == 0 {
                    m.start(100).await.unwrap();
                }
            }
            // What reads it while it is off is confined too.
            m.backup(100, false).await.unwrap();
            let id = m.restore_backup(d.lab.newest().await["id"].as_str().unwrap().into(), None, true, vec![None]).await.unwrap();
            m.snapshot_create(100, "off").await.unwrap();
            let file = |id: u32| m.disk_file(&m.entry(id).unwrap().vm(), 0).unwrap();
            assert!(is_replicated(&file(100)) && !is_replicated(&file(id)));
            qemu::img(&m.tools, ["compare".into(), file(100).into_os_string(), file(id).into_os_string()]).await.unwrap();
            // Those in doubt are looked at, and what is kept before repairing one is all that it had.
            use crate::manager::failed::Failed;
            m.keep_failed(&e, Some(Failed::of_doubt([0].into()))).unwrap();
            assert_eq!(m.repair_disks(100, None, false).await.unwrap().as_deref(), Some("Its disks have no faults"));
            let mut bad = Failed::of_doubt([0].into());
            bad.damaged.insert(0);
            m.keep_failed(&e, Some(bad)).unwrap();
            assert!(message(m.repair_disks(100, safe(""), false)).await.contains("no files"));
            let said = m.repair_disks(100, None, false).await.unwrap().unwrap();
            let kept = PathBuf::from(said.strip_prefix("What was there before is in ").unwrap());
            qemu::img(&m.tools, ["compare".into(), kept.into_os_string(), file(100).into_os_string()]).await.unwrap();
        }

        /// What opens them would have nowhere to be.
        #[tokio::test(flavor = "multi_thread")]
        async fn an_encrypted_disk_is_refused() {
            let s = Site::new(1).await;
            let m = &s.d.lab.0;
            let no = message(async { m.allot(&m.vm_dir(100), 9, "x", 1, Some("safe"), true).await.map(drop) }).await;
            assert!(no.contains("cannot be encrypted"), "{no}");
            assert!(message(async { m.new_key(Some("safe")).await.map(drop) }).await.contains("cannot be encrypted"));
            assert!(s.pool().await.unwrap().disks.is_empty(), "refused before creating it");
        }

        /// It was given back after the other node took all of its disks, one of them or none, and nothing is remembered of how
        /// they were opened, as after starting Oxhive again.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_machine_that_is_given_back_has_its_disks() {
            use crate::manager::migrate::tests::cannot_run_at;
            let s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            install_guest(&s.d).await;
            let other = ready_to_go(&s).await;
            m.start(100).await.unwrap();
            let trip = || serde_json::from_value(json!({ "node": other.nodes.fingerprint, "pause_ms": 1500 })).unwrap();
            for (i, from) in [None, Some(1), Some(0)].into_iter().enumerate() {
                match from {
                    None => cannot_run_at(&other.data, true),
                    Some(n) => REFUSED.lock().unwrap().push((other.data.clone(), n)),
                }
                let no = message(m.migrate(100, trip())).await;
                println!("{no}");
                assert!(no.contains("goes on at this node") && no.contains(if from.is_some() { "could not be taken there" } else { "could not open" }), "{no}");
                assert!(other.entry(100).is_err());
                cannot_run_at(&other.data, false);
                REFUSED.lock().unwrap().retain(|(d, _)| *d != other.data);
                m.storage.sessions.lock().unwrap().clear();
                until_written(&m, 200 * (i as u32 + 1)).await;
            }
            // One that is paused does not go without its disks, and goes on where it is.
            m.command(100, "stop").await.unwrap();
            let stay = serde_json::from_value(json!({ "node": other.nodes.fingerprint, "pause_ms": 1500, "disks": "stay" })).unwrap();
            let no = message(m.migrate(100, stay)).await;
            assert!(no.contains("A paused machine cannot leave its disks where they are"), "{no}");
            m.command(100, "cont").await.unwrap();
            until_written(&m, 800).await;
            m.stop(100).await.unwrap();
            check_guest(&s.d, 800).await;
            // Without an answer nobody knows whether it has them: it is not given back, and goes on there.
            m.start(100).await.unwrap();
            let silent = |m: &Manager, times: usize| {
                let mut all = SILENT.lock().unwrap();
                all.retain(|d| *d != m.data);
                all.extend(vec![m.data.clone(); times]);
            };
            let waiting = async |m: &Arc<Manager>| {
                let start = Instant::now();
                while !m.entry(100).is_ok_and(|e| e.require_disks().is_err()) {
                    assert!(start.elapsed() < Duration::from_secs(60), "it does not get to wait for its disks");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            silent(&other, 6);
            let (here, t) = (m.clone(), trip());
            let going = tokio::spawn(async move { here.migrate(100, t).await });
            waiting(&other).await;
            // As if Oxhive had started again there: its QEMU still knows by which names it has them.
            other.storage.sessions.lock().unwrap().clear();
            // Nor does it run without them because a person resumes it.
            let no = message(other.command(100, "cont")).await;
            assert!(no.contains("does not have its disks yet"), "{no}");
            println!("{}", going.await.unwrap().unwrap());
            assert!(!SILENT.lock().unwrap().contains(&other.data) && m.entry(100).is_err());
            until_written(&other, 200).await;
            // A no after that is still a no.
            silent(&m, 1);
            REFUSED.lock().unwrap().push((m.data.clone(), 1));
            let back = serde_json::from_value(json!({ "node": m.nodes.fingerprint, "pause_ms": 1500 })).unwrap();
            let no = message(other.migrate(100, back)).await;
            assert!(no.contains("goes on at this node") && no.contains("could not be taken there"), "{no}");
            REFUSED.lock().unwrap().retain(|(d, _)| *d != m.data);
            let had = writes(&other).await;
            until_written(&other, had as u32 + 100).await;
            // If it never answers, a person gives it back, and it goes on with its memory.
            silent(&m, 10_000);
            let (there, back) = (other.clone(), serde_json::from_value(json!({ "node": m.nodes.fingerprint, "pause_ms": 1500 })).unwrap());
            let had = writes(&other).await;
            let going = tokio::spawn(async move { there.migrate(100, back).await });
            waiting(&m).await;
            let id = m.move_of(100).unwrap();
            println!("{}", m.decide(&id, false).await.unwrap());
            println!("{}", message(async { going.await.unwrap() }).await);
            silent(&m, 0);
            assert!(m.entry(100).is_err());
            until_written(&other, had as u32 + 100).await;
            other.stop(100).await.unwrap();
        }

        /// QEMU stopped it by itself while its disks would have taken too long, and it was not for longer than what was allowed.
        async fn went_on(m: &Manager, other: &Manager, no: &str, most: u128) {
            assert!(no.contains("All of its memory was sent") && no.contains("stays on this node, as it was"), "{no}");
            let ms: u128 = no.split("It was stopped for ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
            assert!(ms <= most, "{no}");
            assert_eq!(m.entry(100).unwrap().qmp("query-status", None).await.unwrap()["status"], "running");
            let start = Instant::now();
            while other.entry(100).is_ok() {
                assert!(start.elapsed() < Duration::from_secs(30), "the other node still has it");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }

        /// Nothing runs in it, so its memory ends at once: the nodes that keep its disks begin to take too long just then.
        #[tokio::test(flavor = "multi_thread")]
        async fn an_idle_machine_is_not_stopped_while_its_disks_would_take_too_long() {
            use crate::manager::migrate::tests::{gate_at, hand_slowly};
            let s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            m.start(100).await.unwrap();
            let trip = |pause: Option<u64>, patience: u64| serde_json::from_value(json!({ "node": other.nodes.fingerprint, "pause_ms": pause, "patience_secs": patience })).unwrap();
            // Before anything is copied, and with the figure that would do.
            hand_slowly(&m.data, 1200.0, Duration::from_secs(600));
            let no = message(m.migrate(100, trip(Some(700), 10))).await;
            assert!(no.contains("700 ms are allowed") && no.contains("ms or more"), "{no}");
            // Nobody chose, and nobody was told.
            let no = message(m.migrate(100, trip(None, 10))).await;
            assert!(no.contains("1.0 s are allowed"), "{no}");
            hand_slowly(&m.data, 0.0, Duration::ZERO);
            // Just before its memory is let go too, when nobody else would see it until QEMU has stopped it.
            for (pause, point) in [(Some(700), "source armed"), (None, "source armed"), (Some(700), "source lets go")] {
                let gate = gate_at(&m.data, point);
                let (here, t) = (m.clone(), trip(pause, 60));
                let going = tokio::spawn(async move { here.migrate(100, t).await });
                gate.reached().await;
                // So long since the last time that both nodes spoke that it is time to do it again.
                tokio::time::sleep(Duration::from_millis(1500)).await;
                hand_slowly(&m.data, if point == "source armed" { 1500.0 } else { 3000.0 }, Duration::from_secs(8));
                let start = Instant::now();
                gate.open();
                let done = match going.await.unwrap() {
                    Ok(done) => done,
                    // No limit holds back its memory for ever (`STILL`): QEMU got to its end while it was held.
                    Err(e) => {
                        println!("{pause:?} {point}: {}, after {} ms", e.message, start.elapsed().as_millis());
                        went_on(&m, &other, &e.message, pause.unwrap_or(1000).into()).await;
                        hand_slowly(&m.data, 0.0, Duration::ZERO);
                        continue;
                    }
                };
                println!("{pause:?} {point}: {done}, after {} ms", start.elapsed().as_millis());
                // Once let go, QEMU may be sooner than any answer, with what the disks took before.
                assert!(start.elapsed() > Duration::from_secs(8) || point == "source lets go", "it had to wait: {done}");
                let ms: u64 = done.split("was stopped for ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
                assert!(ms <= pause.unwrap_or(1000), "{done}");
                println!("{}", other.migrate(100, serde_json::from_value(json!({ "node": m.nodes.fingerprint, "pause_ms": 1500 })).unwrap()).await.unwrap());
            }
            // They are slow until there is nothing more to send: whoever waits for them sees that QEMU has stopped it.
            let gate = gate_at(&m.data, "source armed");
            let (here, t) = (m.clone(), trip(None, 900));
            let going = tokio::spawn(async move { here.migrate(100, t).await });
            gate.reached().await;
            hand_slowly(&m.data, 3000.0, Duration::from_secs(900));
            let start = Instant::now();
            gate.open();
            let no = message(async { going.await.unwrap() }).await;
            println!("{no}, after {} ms", start.elapsed().as_millis());
            went_on(&m, &other, &no, 1000).await;
            // Unless somebody accepts that it is stopped for that long, also while the other node is being waited for.
            let mut moved = false;
            for _ in 0..5 {
                hand_slowly(&m.data, 0.0, Duration::ZERO);
                let gate = gate_at(&m.data, "source armed");
                let (here, t) = (m.clone(), trip(None, 900));
                let going = tokio::spawn(async move { here.migrate(100, t).await });
                gate.reached().await;
                hand_slowly(&m.data, 3000.0, Duration::from_secs(900));
                gate.open();
                tokio::time::sleep(Duration::from_millis(300)).await;
                let accepted = m.allow_pause(100, 9000);
                match going.await.unwrap() {
                    Ok(done) => {
                        println!("{accepted:?}: {done}");
                        accepted.unwrap();
                        moved = true;
                        break;
                    }
                    // QEMU got there before it was accepted.
                    Err(e) => {
                        println!("{accepted:?}: {}", e.message);
                        went_on(&m, &other, &e.message, 1000).await;
                    }
                }
            }
            assert!(moved, "it was accepted, and it did not go");
            hand_slowly(&m.data, 0.0, Duration::ZERO);
            println!("{}", other.migrate(100, serde_json::from_value(json!({ "node": m.nodes.fingerprint, "pause_ms": 1500 })).unwrap()).await.unwrap());
            // The plan says it, and then it may be that long.
            hand_slowly(&m.data, 1200.0, Duration::from_secs(600));
            let name = m.nodes.peer(&other.nodes.fingerprint).unwrap().name;
            let plan = m.rules_there(100, &name).await;
            assert!(plan.iter().any(|w| w.contains("may be stopped for up to")), "{plan:?}");
            println!("{plan:?}: {}", m.migrate(100, trip(None, 30)).await.unwrap());
            // And only that time.
            println!("{}", other.migrate(100, serde_json::from_value(json!({ "node": m.nodes.fingerprint, "pause_ms": 1500 })).unwrap()).await.unwrap());
            let no = message(m.migrate(100, trip(None, 10))).await;
            assert!(no.contains("1.0 s are allowed"), "{no}");
            hand_slowly(&m.data, 0.0, Duration::ZERO);
            println!("{}", m.migrate(100, trip(None, 30)).await.unwrap());
            other.stop(100).await.unwrap();
        }

        /// Copied to the data folder of the other node they would no longer be kept in several nodes, and nobody asked for that.
        #[tokio::test(flavor = "multi_thread")]
        async fn disks_that_cannot_be_had_there_just_now_are_not_copied_by_themselves() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            m.start(100).await.unwrap();
            let trip = || serde_json::from_value(json!({ "node": other.nodes.fingerprint, "pause_ms": 1500 })).unwrap();
            s.stores[1].kill();
            match m.migrate(100, trip()).await {
                Ok(done) => panic!("it must be refused: {done}"),
                Err(e) => assert!(e.message.contains("is not running on this node (its disks cannot be had there now)"), "{}", e.message),
            }
            assert!(other.entry(100).is_err() && m.entry(100).unwrap().runtime().is_some());
            s.stores[1].start().await;
            // Its service is there before the other nodes speak with it again.
            let start = Instant::now();
            let done = loop {
                match m.migrate(100, trip()).await {
                    Ok(done) => break done,
                    // On a computer with a lot to do they may also take longer than what is allowed.
                    Err(e) => {
                        let later = ["cannot be had there now", "s are allowed", "cannot be moved with a longest pause of"].iter().any(|s| e.message.contains(s));
                        assert!(later && start.elapsed() < Duration::from_secs(300), "{}", e.message);
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            };
            assert!(!done.contains("were copied"), "{done}");
            assert_eq!(s.pool().await.unwrap().disks.len(), other.entry(100).unwrap().vm().disks.len(), "nothing was copied");
            assert!(other.entry(100).unwrap().vm().disks.iter().all(|d| d.place.as_ref().is_some_and(|p| p.location == "safe")));
            other.stop(100).await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_protected_machine_starts_where_it_is_told() {
            starts_where_it_is_told(false, false).await;
        }

        /// Its variables go with it, and the firmware that follows them in its file stays: together they are more than what the location takes.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_protected_machine_with_uefi_starts_where_it_is_told() {
            starts_where_it_is_told(true, false).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_protected_machine_with_secure_boot_starts_where_it_is_told() {
            starts_where_it_is_told(true, true).await;
        }

        /// The state of its TPM goes with its disks, as one more of them.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_protected_machine_with_a_tpm_starts_where_it_is_told() {
            starts_with(true, false, true).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_protected_machine_with_a_tpm_and_secure_boot_starts_where_it_is_told() {
            starts_with(true, true, true).await;
        }

        /// While it runs its state is not moved: that is said, no other node tries, and at its next start it goes beside its disks.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_machine_that_runs_with_a_tpm_is_protected_once_it_starts_again() {
            let s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            m.change(100, crate::model::Settings { firmware: crate::model::Firmware::Uefi, memory_mib: 128, tpm: true, ..m.entry(100).unwrap().vm().settings }).await.unwrap();
            let id = m.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
            let soon = || crate::guard::now() + 60_000;
            m.start(100).await.unwrap();
            let alone = m.sharing().await["100"]["alone"].clone();
            assert!(alone.as_str().is_some_and(|t| t.contains("shut it down and start it")), "{alone}");
            let no = message(m.ha_extend(100, Some(&id), 1, soon())).await;
            assert!(no.contains("shut it down and start it"), "{no}");
            assert!(!m.entry(100).unwrap().ha.is_marked() && m.entry(100).unwrap().vm().tpm_place.is_none());
            assert_eq!(other.ha_can_start(100, &id).await["yes"], false);
            m.stop(100).await.unwrap();
            let had = m.tpm_state(&m.entry(100).unwrap().vm()).await.unwrap();
            assert!(had.is_some());
            m.start(100).await.unwrap();
            assert!(m.entry(100).unwrap().vm().tpm_place.is_some() && m.sharing().await["100"]["alone"].is_null(), "{}", m.sharing().await);
            assert!(!crate::tpm::state_path(&m.vm_dir(100)).exists() || crate::tpm::alive(&m.vm_dir(100)));
            m.ha_extend(100, Some(&id), 2, soon()).await.unwrap();
            assert_eq!(other.ha_can_start(100, &id).await["yes"], true, "{}", other.ha_can_start(100, &id).await);
            m.ha_stop(100, Some(&id), 2).await.unwrap();
            m.ha_free(100, Some(&id), 2).await.unwrap();
        }

        /// The limit, and that nobody is left without an answer.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_store_that_refuses_something_too_large_says_why() {
            use oxhive_store::notes::MAX_NOTE;
            use std::io::{Read, Write};
            let s = Site::new(3).await;
            let (m, data) = (&s.d.lab.0, s.d.lab.1.clone());
            let site = m.storage.site(Some("safe")).unwrap();
            let put = async |len: usize| m.write_note(&site, "large".into(), 1, "x".repeat(len)).await.map_err(|e| e.to_string());
            put(MAX_NOTE).await.unwrap();
            assert_eq!(m.read_note(&site, "large".into()).await.unwrap().unwrap().text.len(), MAX_NOTE);
            let no = put(MAX_NOTE + 1).await.unwrap_err();
            assert!(no.contains(&format!("may take up to {MAX_NOTE}")), "{no}");
            let no = put(api::MAX_LINE as usize).await.unwrap_err();
            assert!(no.contains(&format!("takes up to {}", api::MAX_LINE)), "{no}");
            assert_eq!(m.read_note(&site, "large".into()).await.unwrap().unwrap().text.len(), MAX_NOTE, "what was there stays");
            // Whoever does not look before asking is told too.
            let mut line = std::os::unix::net::UnixStream::connect(data.join(api::CONTROL)).unwrap();
            let _ = line.write_all(&vec![b' '; api::MAX_LINE as usize + (1 << 20)]);
            let mut said = String::new();
            let _ = line.read_to_string(&mut said);
            assert!(said.contains("it takes up to"), "{said}");
            // Its variables cannot be made smaller: it is said with the figures, and it is not protected.
            ready_to_go(&s).await;
            m.change(100, crate::model::Settings { firmware: crate::model::Firmware::Uefi, ..m.entry(100).unwrap().vm().settings }).await.unwrap();
            let mut noise = vec![0; 3 << 20];
            std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut noise).unwrap();
            std::fs::write(qemu::vars_path(&m.vm_dir(100)), &noise).unwrap();
            let no = message(m.ha_mark(100, None, 1)).await;
            assert!(no.contains("KiB, and a replicated location keeps up to 2048"), "{no}");
            assert!(!m.entry(100).unwrap().ha.is_marked());
        }

        /// The others have what it was before: that is said while it lasts, and to whoever starts it from there.
        #[tokio::test(flavor = "multi_thread")]
        async fn changes_that_could_not_be_shared_are_said() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            ready_to_go(&s).await;
            m.start(100).await.unwrap();
            let soon = || crate::guard::now() + 400_000;
            m.ha_extend(100, None, 1, soon()).await.unwrap();
            let e = m.entry(100).unwrap();
            let risk = async || m.sharing().await["100"]["risk"].clone();
            assert!(risk().await.is_null() && m.behind_of(100).is_none());
            s.stores[1].kill();
            s.stores[2].kill();
            m.change(100, crate::model::Settings { name: "renamed".into(), ..e.vm().settings }).await.unwrap();
            let start = Instant::now();
            while e.ha.behind.lock().unwrap().is_none() {
                // The store is waited for twice, to read and to write.
                assert!(start.elapsed() < Duration::from_secs(120), "nobody knows it");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let said = risk().await;
            assert!(said.as_str().unwrap().contains("as it was before its last changes"), "{said}");
            assert!(m.behind_of(100).is_none(), "not yet an alert");
            e.ha.behind.lock().unwrap().as_mut().unwrap().0 -= 60;
            assert!(m.behind_of(100).is_some());
            for i in [1, 2] {
                s.stores[i].start().await;
            }
            let start = Instant::now();
            while !risk().await.is_null() {
                assert!(start.elapsed() < Duration::from_secs(60), "{}", risk().await);
                m.ha_extend(100, None, 1, soon()).await.unwrap();
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            m.ha_stop(100, None, 1).await.unwrap();
        }

        async fn starts_where_it_is_told(uefi: bool, secure_boot: bool) {
            starts_with(uefi, secure_boot, false).await;
        }

        async fn starts_with(uefi: bool, secure_boot: bool, tpm: bool) {
            use std::os::unix::fs::FileExt;
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            // The last one of the variables, which the firmware does not use.
            const MARK: u64 = 0x83fff;
            if uefi {
                m.change(100, crate::model::Settings { firmware: crate::model::Firmware::Uefi, memory_mib: 128, secure_boot, tpm, ..m.entry(100).unwrap().vm().settings }).await.unwrap();
            }
            let soon = |s: u64| crate::guard::now() + s * 1000;
            assert!(m.sharing().await["100"]["alone"].is_null(), "{}", m.sharing().await);
            let id = m.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
            assert_eq!(other.ha_can_start(100, &id).await["yes"], false);
            // Its TPM goes beside its disks with the machine off, so it is protected before it starts.
            let at = |n: u64| n + u64::from(tpm);
            if tpm {
                m.ha_mark(100, Some(&id), 1).await.unwrap();
                assert!(m.entry(100).unwrap().vm().tpm_place.is_some());
                m.ha_start(100, &id, at(1), soon(60)).await.unwrap();
            } else {
                m.start(100).await.unwrap();
            }
            if uefi {
                let f = std::fs::File::options().read(true).write(true).open(qemu::vars_path(&m.vm_dir(100))).unwrap();
                assert_eq!(f.metadata().unwrap().len(), 4 << 20, "the firmware follows the variables");
                f.write_all_at(&[7], MARK).unwrap();
            }
            m.ha_extend(100, Some(&id), at(1), soon(60)).await.unwrap();
            s.d.lab.guest(0, "write -P 6 0 8M").await;
            s.d.lab.guest(0, "flush").await;
            assert_eq!(other.ha_can_start(100, &id).await["yes"], true, "{}", other.ha_can_start(100, &id).await);
            // Its node disappears at once: service and machine.
            s.stores[0].kill();
            m.kill_for_test(100).await;
            other.ha_start(100, &id, at(2), soon(60)).await.unwrap();
            let e = other.entry(100).unwrap();
            if uefi {
                let has = std::fs::read(qemu::vars_path(&other.vm_dir(100))).unwrap();
                assert_eq!((has.len(), has[MARK as usize]), (4 << 20, 7), "its variables arrived, and it has a firmware");
            }
            if tpm {
                assert!(e.vm().tpm_place.is_some() && other.tpm_state(&e.vm()).await.unwrap().is_some());
            }
            let (address, _) = other.tap(&e).await.unwrap();
            assert_eq!(tokio::task::spawn_blocking(move || crate::manager::backup::tests::read(&address, 0, 5 << 20)).await.unwrap(), 6);
            other.release(&e).await.unwrap();
            // It returns, and finds out that the machine is not its own.
            s.stores[0].start().await;
            s.until("it sees the others", |p| p.nodes.iter().all(|n| n.connected)).await;
            assert!(m.ha_start(100, &id, at(1), soon(60)).await.is_err());
            m.check_owner(&m.entry(100).unwrap()).await;
            assert!(m.entry(100).is_err());
            m.clean_leftovers().await;
            other.ha_stop(100, Some(&id), at(2)).await.unwrap();
            m.ha_start(100, &id, at(3), soon(60)).await.unwrap();
            // The number alone is not enough.
            assert!(!m.ha_stop(100, Some("another"), at(3)).await.unwrap() && m.entry(100).unwrap().runtime().is_some());
            m.ha_stop(100, Some(&id), at(3)).await.unwrap();
            m.ha_free(100, Some(&id), at(3)).await.unwrap();
            assert_eq!(s.pool().await.unwrap().disks.len(), if tpm { 3 } else { 2 });
        }

        /// Its node was only slow: all of it is still there when another one has the machine, with what it was about to write.
        #[tokio::test(flavor = "multi_thread")]
        async fn who_had_the_tpm_changes_nothing_once_another_node_has_it() {
            use crate::tpm::{BY, volume::Volume};
            let s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            m.change(100, crate::model::Settings { firmware: crate::model::Firmware::Uefi, memory_mib: 128, tpm: true, ..m.entry(100).unwrap().vm().settings }).await.unwrap();
            let id = m.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
            m.ha_mark(100, Some(&id), 1).await.unwrap();
            let vm = m.entry(100).unwrap().vm();
            // Of this node since it was put there, and it has never been switched on.
            let old = m.tpm_beside(&vm).unwrap().unwrap();
            let opened = move || {
                let (mut v, _) = Volume::open(old.place.open().unwrap(), &old.identity).unwrap();
                v.save(BY, b"").unwrap();
                // The second place is owed.
                (v, old)
            };
            let (mut v, old) = tokio::task::spawn_blocking(opened).await.unwrap();
            other.ha_start(100, &id, 2, crate::guard::now() + 120_000).await.unwrap();
            let theirs = other.entry(100).unwrap().vm();
            let start = Instant::now();
            while other.tpm_state(&theirs).await.unwrap().is_none() {
                assert!(start.elapsed() < Duration::from_secs(60), "its TPM was not switched on");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let late = move || (v.settle().is_err(), v.save(BY, b"late").is_err(), old.write(BY, b"later").is_err());
            assert_eq!(tokio::task::spawn_blocking(late).await.unwrap(), (true, true, true));
            other.ha_stop(100, Some(&id), 2).await.unwrap();
            let kept = other.tpm_state(&theirs).await.unwrap().unwrap();
            assert!(kept.len() > 100, "{}", String::from_utf8_lossy(&kept));
        }

        /// A cluster that went on alone, and the rest. No sign is written, and the store says who has its disks.
        #[tokio::test(flavor = "multi_thread")]
        async fn another_cluster_does_not_take_a_machine_that_runs() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            let soon = |s: u64| crate::guard::now() + s * 1000;
            let id = m.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
            m.ha.others.is_of("one", 40);
            other.ha.others.is_of("two", 40);
            m.start(100).await.unwrap();
            m.ha_extend(100, Some(&id), 1, soon(120)).await.unwrap();
            // For longer than what it takes to believe a sign that does not change.
            let start = Instant::now();
            let mut said = Value::Null;
            while start.elapsed() < Duration::from_secs(5) {
                said = other.ha_can_start(100, &id).await;
                assert!(said["yes"] == false && said["why"].as_str().unwrap().contains("in another cluster"), "{said}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            assert!(said["why"].as_str().unwrap().contains("runs it now"), "{said}");
            assert!(!m.data.join(api::DISKS).join("p1/oxhive-machines").exists(), "nobody would read it there");
            // Its node disappears at once: service and machine.
            s.stores[0].kill();
            m.kill_for_test(100).await;
            let start = Instant::now();
            while other.ha_can_start(100, &id).await["yes"] != true {
                assert!(start.elapsed() < Duration::from_secs(60), "{}", other.ha_can_start(100, &id).await);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            other.ha_start(100, &id, 2, soon(60)).await.unwrap();
            other.ha_stop(100, Some(&id), 2).await.unwrap();
        }

        impl Manager {
            /// As if its node had lost power.
            async fn kill_for_test(&self, id: u32) {
                let pid = sysinfo::Pid::from_u32(self.entry(id).unwrap().runtime().unwrap().pid);
                self.probe(pid.as_u32()).unwrap();
                assert!(crate::process::send(pid.as_u32(), sysinfo::Signal::Kill));
                while self.entry(id).unwrap().runtime().is_some() || self.probe(pid.as_u32()).is_some() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}
