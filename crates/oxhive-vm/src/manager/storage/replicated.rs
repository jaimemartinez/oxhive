//! Locations whose disks are kept in several nodes, through `oxhive-store`.
//!
//! As with volumes, what is inside is the same qcow2 image as in a file, so snapshots, backups
//! and copies do not change. The disk is the socket that the store has for it, and only one node
//! at a time can have it: see docs/REPLICATED.md.

use super::*;
use super::Site as SiteOf;
use oxhive_store::BLOCK;
use oxhive_store::api::{self, Ask, Disk as Replicated, Fault, Member, Pool, PoolState, PutAside, Safety, Share};
use oxhive_store::notes::Note;

const CHANGE: Duration = Duration::from_secs(40);
/// How long QEMU waits for the store to come back before pausing the machine.
const RECONNECT: u32 = 300;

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
    json!({ "driver": "nbd", "server": { "type": "unix", "path": path.to_string_lossy() }, "export": session.unwrap_or_default(), "reconnect-delay": RECONNECT })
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

    async fn ask<T: serde::de::DeserializeOwned + Send + 'static>(&self, question: Ask) -> std::result::Result<T, Fault> {
        ask(self.store(), question).await
    }

    pub(super) async fn remove_replicated(&self, id: u64) -> Option<std::io::Result<()>> {
        match self.ask::<bool>(Ask::Delete { disk: id, mine: true }).await {
            Err(e) if e.absent => None,
            Ok(false) => {
                eprintln!("Warning: the replicated disk {id:012x} was not deleted: a machine of another node had it last");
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
        self.keep_location(Spec { name, path, id: id.clone(), pool: None, safe_writes: Default::default(), replicated: Some(id) }).await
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
        site.ask::<bool>(Ask::GoOn { disk }).await.map(drop).map_err(refused)
    }

    async fn asides(&self, location: &str, file: &str) -> Result<(Arc<SiteOf>, u64, Vec<PutAside>)> {
        let site = self.storage.site(Some(location)).map_err(|e| Error::not_found(e.message))?;
        let disk = Replicated::parse(file).filter(|_| site.spec.replicated.is_some()).ok_or_else(|| Error::not_found("There is no such replicated disk"))?;
        let all = site.ask(Ask::Asides { disk }).await.map_err(refused)?;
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
            if let Ok(d) = site.ask::<Vec<u8>>(Ask::TakeAside { disk, pieces: some.to_vec() }).await {
                data.extend(some.iter().copied().zip(d.as_chunks::<BLOCK>().0.iter().map(|b| b.to_vec())));
                continue;
            }
            // One that cannot be read does not take the others with it.
            for p in some {
                match site.ask::<Vec<u8>>(Ask::TakeAside { disk, pieces: vec![*p] }).await {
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
        site.ask::<bool>(Ask::DiscardAside { disk, pieces: all.iter().map(|a| (a.part, a.place)).collect() }).await.map(drop).map_err(refused)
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
        site.ask::<bool>(Ask::Delete { disk: id, mine: false }).await.map(drop).map_err(refused)
    }

    pub(super) async fn allot_replicated(self: &Arc<Self>, site: &Arc<Site>, index: usize, name: &str, size_gib: u64, wanted: Option<&str>) -> Result<NewFile> {
        let pool = site.spec.replicated.clone().unwrap_or_default();
        let (here, data) = (site.clone(), self.data.clone());
        let p = aside(PATIENCE, move || here.state(&data)).await.context("the store (oxhive-store) does not answer")??;
        let (copies, failures) = policy(wanted, &p.share.pool)?;
        let d: Replicated = site.ask(Ask::Create { pool, label: format!("{name}-{index}"), size_gib, copies, failures }).await.map_err(refused)?;
        let file = Replicated::file(d.id);
        let (path, place) = (site.file(&file), Place { location: site.spec.name.clone(), file, ..Default::default() });
        // The store finishes on its own what it begins, so if we die here somebody has to delete a disk
        // without machine: the page shows it.
        let held = self.hold(vec![Self::spot(0, index, &Some(place.clone()))])?;
        Ok(NewFile { path, place: Some(place), _held: held })
    }

    /// The replicated disks of a machine, by the number that the store gives them.
    fn replicated_disks(&self, vm: &Vm) -> Result<Vec<(PathBuf, u64)>> {
        let files = self.disk_files(vm)?;
        Ok(files.into_iter().filter_map(|f| Some((f.clone(), Replicated::parse(f.file_name()?.to_str()?)?))).collect())
    }

    /// Whether this node could start the machine with the latest data of its replicated disks, once
    /// it is decided that nobody else has it. Changes nothing.
    pub(in crate::manager) async fn can_open_replicated(&self, vm: &Vm) -> Result<()> {
        for (_, disk) in self.replicated_disks(vm)? {
            ask::<bool>(&self.data, Ask::CanOpen { disk, guard: Some(u64::MAX) }).await.map_err(refused)?;
        }
        Ok(())
    }

    /// For a machine that is on its way here: its QEMU reads the disks through the node that has
    /// them, and what it writes waits until `take_followed`. `session` tells one move from another.
    pub(in crate::manager) async fn follow_replicated(&self, vm: &Vm, session: &str) -> Result<()> {
        for (path, disk) in self.replicated_disks(vm)? {
            ask::<bool>(&self.data, Ask::Follow { disk, session: session.into() }).await.map_err(refused)?;
            self.storage.sessions.lock().unwrap().insert(path, session.into());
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

    /// The node that had them has given the machine up for good. All at once: the guest is stopped.
    pub(in crate::manager) async fn take_followed(&self, vm: &Vm, session: &str) -> Result<()> {
        let mut all = tokio::task::JoinSet::new();
        for (_, disk) in self.replicated_disks(vm)? {
            let (data, session) = (self.data.clone(), session.to_string());
            all.spawn(async move { ask::<bool>(&data, Ask::Open { disk, session, guard: None, force: true }).await });
        }
        while let Some(done) = all.join_next().await {
            done.context("internal failure")?.map_err(refused)?;
        }
        Ok(())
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
        site.ask(Ask::Get { pool: site.mark().into(), name }).await.map_err(|e| anyhow::anyhow!(e.message))
    }

    /// Kept once more than half of the nodes have it. Refused if there is one with a higher epoch.
    pub(in crate::manager) async fn write_note(&self, site: &SiteOf, name: String, epoch: u64, text: String) -> anyhow::Result<()> {
        let turn = self.read_note(site, name.clone()).await?.filter(|n| n.epoch == epoch).map_or(0, |n| n.turn) + 1;
        let note = Note { name, epoch, turn, text };
        site.ask::<bool>(Ask::Put { pool: site.mark().into(), note }).await.map(drop).map_err(|e| anyhow::anyhow!(e.message))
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
        match path.file_name().and_then(|n| n.to_str()).and_then(Replicated::parse) {
            Some(disk) => self.take_replicated(path.into(), disk, None).await,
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

    pub(in crate::manager) fn session_of(&self, path: &Path) -> Option<String> {
        self.storage.sessions.lock().unwrap().get(path).cloned()
    }
}

#[cfg(test)]
pub(in crate::manager) mod tests {
    use super::*;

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

    // ---- With the service, as another process ----

    #[cfg(unix)]
    pub(in crate::manager) mod served {
        use super::super::super::tests::{Drives, message};
        use super::*;
        use crate::manager::backup::tests::Lab;
        use crate::manager::move_disk::tests::{check_guest, install_guest, until_written};
        use oxhive_store::daemon::{Daemon, Options};
        use std::process::{Child, Command, Stdio};

        /// The service itself, for the tests below: this program again, with only this in it.
        #[test]
        fn serves() {
            let (Ok(data), Ok(at)) = (std::env::var("OXHIVE_TEST_STORE"), std::env::var("OXHIVE_TEST_STORE_AT")) else { return };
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

        struct Store(PathBuf, String, Option<Child>);

        impl Store {
            async fn start(&mut self) {
                let me = std::env::current_exe().unwrap();
                let mut c = Command::new(me);
                c.args(["--exact", "manager::storage::replicated::tests::served::serves", "--nocapture"]).env("OXHIVE_TEST_STORE", &self.0).env("OXHIVE_TEST_STORE_AT", &self.1);
                self.2 = Some(c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
                let start = Instant::now();
                while ask::<Vec<PoolState>>(&self.0, Ask::Status {}).await.is_err() {
                    assert!(start.elapsed() < Duration::from_secs(60), "the service does not start");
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
                let ports: Vec<String> = labs.iter().map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string()).collect();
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
            m.stop(100).await.unwrap();
            check_guest(&s.d, 1200).await;
            s.until("it is complete", |p| p.disks.iter().all(|d| d.1.safety == Safety::Complete)).await;
            assert_eq!(m.copies_now().await["safe"], "complete");
            // What the alerts read, long before anybody completes it.
            s.stores[1].kill();
            s.until("it is told", |p| p.disks.iter().all(|d| d.1.safety == Safety::AtRisk)).await;
            assert_eq!(m.copies_now().await["safe"], "at_risk");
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
        async fn a_protected_machine_starts_where_it_is_told() {
            let mut s = Site::new(3).await;
            let m = s.d.lab.0.clone();
            let other = ready_to_go(&s).await;
            let soon = |s: u64| crate::guard::now() + s * 1000;
            assert!(m.sharing().await["100"]["alone"].is_null(), "{}", m.sharing().await);
            let id = m.ha_list()["machines"][0]["identity"].as_str().unwrap().to_string();
            assert_eq!(other.ha_can_start(100, &id).await["yes"], false);
            m.start(100).await.unwrap();
            m.ha_extend(100, Some(&id), 1, soon(60)).await.unwrap();
            s.d.lab.guest(0, "write -P 6 0 8M").await;
            s.d.lab.guest(0, "flush").await;
            assert_eq!(other.ha_can_start(100, &id).await["yes"], true, "{}", other.ha_can_start(100, &id).await);
            // Its node disappears at once: service and machine.
            s.stores[0].kill();
            m.kill_for_test(100).await;
            other.ha_start(100, &id, 2, soon(60)).await.unwrap();
            let e = other.entry(100).unwrap();
            let (address, _) = other.tap(&e).await.unwrap();
            assert_eq!(tokio::task::spawn_blocking(move || crate::manager::backup::tests::read(&address, 0, 5 << 20)).await.unwrap(), 6);
            other.release(&e).await.unwrap();
            // It returns, and finds out that the machine is not its own.
            s.stores[0].start().await;
            s.until("it sees the others", |p| p.nodes.iter().all(|n| n.connected)).await;
            assert!(m.ha_start(100, &id, 1, soon(60)).await.is_err());
            m.check_owner(&m.entry(100).unwrap()).await;
            assert!(m.entry(100).is_err());
            m.clean_leftovers().await;
            other.ha_stop(100, Some(&id), 2).await.unwrap();
            m.ha_start(100, &id, 3, soon(60)).await.unwrap();
            // The number alone is not enough.
            assert!(!m.ha_stop(100, Some("another"), 3).await.unwrap() && m.entry(100).unwrap().runtime().is_some());
            m.ha_stop(100, Some(&id), 3).await.unwrap();
            m.ha_free(100, Some(&id), 3).await.unwrap();
            assert_eq!(s.pool().await.unwrap().disks.len(), 2);
        }

        impl Manager {
            /// As if its node had lost power.
            async fn kill_for_test(&self, id: u32) {
                let pid = sysinfo::Pid::from_u32(self.entry(id).unwrap().runtime().unwrap().pid);
                self.probe(pid.as_u32()).unwrap();
                self.sys.lock().unwrap().process(pid).unwrap().kill();
                while self.entry(id).unwrap().runtime().is_some() || self.probe(pid.as_u32()).is_some() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}
