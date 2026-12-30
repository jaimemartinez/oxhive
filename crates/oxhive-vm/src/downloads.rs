//! Images that this node downloads by itself from their address. The design is in docs/IMAGES.md.
//!
//! What is being downloaded has another name, in the same folder, until it is whole and checked. What
//! is known of it is written down in `downloads.json`, so that it goes on after a cut or a restart.

use crate::manager::careful::{mark, still};
use crate::api::{Accepted, App};
use crate::audit::note;
use crate::error::{Error, Result};
use crate::manager::{Manager, check_image_name, disc_cut, free_space, looks_whole, sync_folder, write_atomic};
use crate::model::check_iso_name;
use crate::tasks::{self, Progress, Tasks, now};
use crate::users_api::me;
use axum::extract::{Path as At, State as Has};
use axum::http::{StatusCode, header};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use net::{Answer, Client, Limits, check_url};
pub(crate) use net::is_self;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
pub(crate) use sums::{Sum, of_file as sum_of};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use url::Url;

mod net;
mod sums;
mod unzip;
#[cfg(test)]
mod tests;

/// Never fills the disk completely: the running machines need it.
const KEEP_FREE: u64 = 1 << 30;
/// Between one time and the next that it is written out for sure.
const STEP: u64 = 64 << 20;
const MAX_ITEMS: usize = 50;
const MAX_INSIDE: usize = 100;
const AT_ONCE: usize = 2;
/// What is read of a file to say what it is: a disc says so at 32 KiB.
const HEAD: usize = 40 << 10;
/// Without a single new byte.
const GIVE_UP: Duration = Duration::from_secs(24 * 3600);
const WAITS: [u64; 6] = [2, 5, 15, 30, 60, 120];

type Tried<T> = std::result::Result<T, Fail>;

#[derive(Debug)]
pub enum Fail {
    /// It will not get better by itself.
    Final(String),
    /// Worth another try.
    Again(String),
    /// That place, `host:port`, is not public and nobody allowed it.
    Inside(String),
    /// This node, which nobody can allow.
    Itself(String),
    Cancelled,
}
use Fail::{Again, Cancelled, Final};

impl Fail {
    fn text(self) -> String {
        match self {
            Final(m) | Again(m) => m,
            Self::Itself(p) => format!("{p} is this node itself, which is never asked for an image"),
            Self::Inside(p) => format!("{p} is inside your network, or is this node itself. An administrator of everything can allow a place inside, never this node"),
            Cancelled => "Cancelled".into(),
        }
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Final(format!("It could not be written: {e}"))
    }
}

fn upper(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    Queued,
    Downloading,
    /// For another try.
    Waiting,
    Checking,
    Ready,
    Stopped,
}

#[derive(Clone, Serialize, Deserialize)]
struct Item {
    url: String,
    /// What it has to be. Without it nobody checked it.
    sum: Option<Sum>,
    /// The list that says so. Without it, whoever asked for it did.
    sums: Option<String>,
    size: Option<u64>,
    /// To know whether the file is still the same one on its server.
    #[serde(default)]
    version: Option<String>,
    /// It is a zip, and the image is the file of it with this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inside: Option<String>,
    /// What is on the drive for sure.
    #[serde(default)]
    safe: u64,
    /// It was not downloaded in one go.
    #[serde(default)]
    joined: bool,
    step: Step,
    problem: Option<String>,
    started: u64,
    #[serde(default)]
    ended: Option<u64>,
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    items: BTreeMap<String, Item>,
    /// The places inside that may be asked, `host:port`.
    #[serde(default)]
    inside: BTreeSet<String>,
}

/// One that this version knows, with its sum: nobody has to say anything of it.
pub(crate) struct Ours {
    pub name: &'static str,
    pub url: &'static str,
    /// Of the zip where it comes.
    pub sum: &'static str,
    /// Its name there, without the folders. Empty if it is no zip, and is kept as it comes.
    pub inside: &'static str,
}

/// One that is under way.
#[derive(Default)]
struct Going {
    done: AtomicU64,
    stop: AtomicBool,
    told: tokio::sync::Notify,
}

/// What a task says of a download, its own or one that it waits for.
struct Fetching {
    of: Weak<Manager>,
    name: String,
    /// It is not that of the task.
    whose: bool,
}

impl tasks::Count for Fetching {
    fn told(&self) -> Option<Progress> {
        let m = self.of.upgrade()?;
        let (step, total, problem) = m.downloads.book.lock().unwrap().items.get(&self.name).map(|i| (i.step, i.size, i.problem.clone()))?;
        let going = m.downloads.going.lock().unwrap().get(&self.name).cloned()?;
        let doing = match step {
            Step::Queued => Some("Waiting for other downloads to end".into()),
            Step::Waiting => Some(format!("It will be tried again. {}", problem.unwrap_or_default())),
            Step::Checking => Some("Checking it against its sum".into()),
            _ => self.whose.then(|| format!("Downloading {} first", self.name)),
        };
        Some(Progress { done: going.done.load(Ordering::Relaxed), total: total.unwrap_or(0), doing, waiting: matches!(step, Step::Queued | Step::Waiting), stopping: going.stop.load(Ordering::Relaxed) })
    }
}

pub struct Downloads {
    file: PathBuf,
    book: Mutex<Book>,
    going: Mutex<BTreeMap<String, Arc<Going>>>,
    room: tokio::sync::Semaphore,
    client: tokio::sync::OnceCell<Client>,
    #[cfg(test)]
    here: AtomicBool,
}

fn is_disc(name: &str) -> bool {
    check_iso_name(name).is_ok()
}

fn check_name(name: &str) -> Result<()> {
    if is_disc(name) || check_image_name(name).is_ok() {
        return Ok(());
    }
    Err(Error::bad("Give it a name with letters, digits, '.', '-' or '_' that ends in .iso for a disc, or in .qcow2, .img, .raw, .vmdk, .vdi, .vhd, .vhdx or .ova for a disk"))
}

/// What the beginning of a file says that it is, as the end of a name. An error if it is no image at all.
fn kind(head: &[u8]) -> Tried<Option<&'static str>> {
    let start = String::from_utf8_lossy(&head[..head.len().min(512)]).trim_start().to_ascii_lowercase();
    if ["<!doctype", "<html", "<?xml"].iter().any(|s| start.starts_with(s)) {
        return Err(Final("That address gives a web page and not an image. Copy the address of the file itself".into()));
    }
    for (magic, name) in [(&b"\x1f\x8b"[..], "gzip"), (b"\xfd7zXZ", "xz"), (b"\x28\xb5\x2f\xfd", "zstd"), (b"BZh", "bzip2"), (b"PK\x03\x04", "zip")] {
        if head.starts_with(magic) {
            return Err(Final(format!("It is compressed with {name}, which cannot be used yet: decompress it and upload it")));
        }
    }
    if head.get(0x8001..0x8006).is_some_and(|m| m == b"CD001" || m == b"BEA01") {
        return Ok(Some(".iso"));
    }
    Ok([(&b"QFI\xfb"[..], ".qcow2"), (b"KDMV", ".vmdk"), (b"vhdxfile", ".vhdx")].iter().find(|(m, _)| head.starts_with(m)).map(|(_, k)| *k))
}

/// The closest name that a file of ours can have.
fn tidy(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || "._-".contains(c) { out.push(c) } else if !out.ends_with('_') { out.push('_') }
    }
    let mut out = out.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    out.truncate(120);
    out
}

/// How the server says that it is called.
fn told_name(a: &Answer) -> Option<String> {
    let d = a.header(header::CONTENT_DISPOSITION)?;
    let rest = &d[d.to_ascii_lowercase().find("filename=")? + 9..];
    let name = rest.strip_prefix('"').map_or_else(|| rest.split(';').next(), |r| r.split('"').next())?;
    Some(tidy(name.rsplit(['/', '\\']).next()?)).filter(|n| !n.is_empty())
}

/// `bytes 5-9/10`: where it begins and the whole.
fn range(a: &Answer) -> Option<(u64, Option<u64>)> {
    let (at, all) = a.header(header::CONTENT_RANGE)?.strip_prefix("bytes ")?.split_once('/')?;
    Some((at.split_once('-')?.0.parse().ok()?, all.parse().ok()))
}

fn number(a: &Answer, name: header::HeaderName) -> Option<u64> {
    a.header(name)?.parse().ok()
}

impl Downloads {
    pub fn load(data: &Path) -> anyhow::Result<Self> {
        let file = data.join("downloads.json");
        let mut book: Book = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Images can be downloaded again: the machines have to start.
                eprintln!("Warning: {} is damaged, and what was being downloaded is forgotten: {e}", file.display());
                let _ = std::fs::rename(&file, file.with_extension("damaged"));
                Book::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Book::default(),
            Err(e) => return Err(e.into()),
        };
        for i in book.items.values_mut().filter(|i| !matches!(i.step, Step::Ready | Step::Stopped)) {
            i.step = Step::Queued;
        }
        // What nobody will go on with.
        for dir in ["iso", "import"] {
            for f in std::fs::read_dir(data.join(dir))?.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                if name.strip_suffix(".fetch").is_some_and(|n| book.items.get(n).is_none_or(|i| i.step == Step::Ready)) {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
        Ok(Self { file, book: book.into(), going: Default::default(), room: tokio::sync::Semaphore::new(AT_ONCE), client: Default::default(), #[cfg(test)] here: Default::default() })
    }

    async fn client(&self) -> Result<&Client> {
        Ok(self.client.get_or_try_init(|| async { tokio::task::spawn_blocking(Client::new).await? }).await?)
    }

    fn limits(&self, plain: bool) -> Limits {
        Limits { inside: self.book.lock().unwrap().inside.clone(), plain, #[cfg(test)] here: self.here.load(Ordering::Relaxed), #[cfg(test)] only: None }
    }

    /// Nothing changes if it cannot be written down.
    fn change<T>(&self, change: impl FnOnce(&mut Book) -> Result<T>) -> Result<T> {
        let mut book = self.book.lock().unwrap();
        let mut new = Book { items: book.items.clone(), inside: book.inside.clone() };
        let out = change(&mut new)?;
        write_atomic(&self.file, &serde_json::to_vec_pretty(&new)?)?;
        *book = new;
        Ok(out)
    }

    fn update(&self, name: &str, change: impl FnOnce(&mut Item)) -> Tried<()> {
        let done = self.change(|b| {
            change(b.items.get_mut(name).ok_or_else(|| Error::not_found("That download does not exist"))?);
            Ok(())
        });
        done.map_err(|e: Error| Final(e.message))
    }

    /// Only for who looks: it is not worth a write to the drive.
    fn show(&self, name: &str, step: Step, problem: Option<String>) {
        if let Some(i) = self.book.lock().unwrap().items.get_mut(name) {
            (i.step, i.problem) = (step, problem);
        }
    }

    fn item(&self, name: &str) -> Tried<Item> {
        self.book.lock().unwrap().items.get(name).cloned().ok_or(Cancelled)
    }

    /// Before a file with that name comes by another way, or after it goes.
    pub fn release(&self, name: &str) -> Result<()> {
        let ready = match self.book.lock().unwrap().items.get(name) {
            None => return Ok(()),
            Some(i) => i.step == Step::Ready,
        };
        if !ready {
            return Err(Error::conflict("This node is downloading a file with that name: wait for it, or remove it from the downloads"));
        }
        self.change(|b| {
            b.items.remove(name);
            Ok(())
        })
    }
}

fn folder(m: &Manager, name: &str) -> PathBuf {
    if is_disc(name) { m.iso_dir() } else { m.import_dir() }
}

fn partial(m: &Manager, name: &str) -> PathBuf {
    folder(m, name).join(format!("{name}.fetch"))
}

fn enough(dir: &Path, more: u64) -> Tried<()> {
    let free = free_space(dir).map_err(|e| Final(format!("{e:#}")))?;
    if free < more.saturating_add(KEEP_FREE) {
        let gib = |n: u64| format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64);
        return Err(Final(format!("There is not enough space on this node: {} are missing, counting 1 GiB that is always left free", gib(more.saturating_add(KEEP_FREE) - free))));
    }
    Ok(())
}

/// Of a server that may be busy or being repaired, and of one that says no.
fn refused(status: StatusCode) -> Fail {
    let n = status.as_u16();
    match n {
        404 | 410 => Final("The server says that there is no such file".into()),
        401 | 403 => Final(format!("The server does not let it be downloaded without signing in (error {n})")),
        408 | 425 | 429 | 500..=599 => Again(format!("The server answers with error {n}")),
        _ => Final(format!("The server answers with error {n}")),
    }
}

impl Manager {
    /// Those that a server that was closed left halfway.
    pub fn follow_downloads(self: &Arc<Self>, tasks: &Arc<Tasks>) {
        let names: Vec<String> = self.downloads.book.lock().unwrap().items.iter().filter(|(_, i)| i.step == Step::Queued).map(|(n, _)| n.clone()).collect();
        for n in names {
            self.fetch_in(tasks, n, "oxhive");
        }
    }

    fn fetch_in(self: &Arc<Self>, tasks: &Arc<Tasks>, name: String, user: &str) -> u64 {
        let (m, going) = (self.clone(), Arc::new(Going::default()));
        self.downloads.going.lock().unwrap().insert(name.clone(), going.clone());
        tasks.spawn(&format!("download {name}"), None, user, async move {
            let host = m.downloads.item(&name).ok().and_then(|i| Some(Url::parse(&i.url).ok()?.host_str()?.to_string()));
            if let Some(host) = host {
                tasks::place(&format!("From {host}"));
            }
            let _told = m.follow_download(&name, Some(format!("DELETE /downloads/{name}")));
            m.fetch(&name, going).await
        })
    }

    /// While what it gives exists, the task that runs this says how far that download is.
    fn follow_download(self: &Arc<Self>, name: &str, cancel: Option<String>) -> Arc<Fetching> {
        let one = Arc::new(Fetching { of: Arc::downgrade(self), name: name.into(), whose: cancel.is_none() });
        tasks::follow(&one, cancel);
        one
    }

    /// An image that Oxhive itself asks for, checked against the list that its authors publish. The one of another time serves too.
    pub(crate) async fn official_image(self: &Arc<Self>, tasks: &Arc<Tasks>, name: &str, url: &str, list: &str, user: &str) -> Result<()> {
        let (d, file) = (&self.downloads, folder(self, name).join(name));
        if file.exists() {
            return Ok(());
        }
        let known = d.book.lock().unwrap().items.get(name).map(|i| i.step);
        // One that stopped begins again: the image of today may have another sum.
        if known.is_none_or(|s| matches!(s, Step::Stopped | Step::Ready)) {
            let (url, list) = (check_url(url).map_err(Error::bad)?, check_url(list).map_err(Error::bad)?);
            let sum = sums::read(d.client().await?, &d.limits(true), &list, &sums::last_part(&url)).await.map_err(|e| Error::conflict(format!("The image of the system cannot be downloaded. {}", e.text())))?;
            let _ = std::fs::remove_file(partial(self, name));
            let item = Item { url: url.into(), sum: Some(sum), sums: Some(list.into()), size: None, version: None, inside: None, safe: 0, joined: false, step: Step::Queued, problem: None, started: now(), ended: None };
            let mine = d.change(|b| {
                // Somebody else may have asked for it meanwhile.
                let free = b.items.get(name).is_none_or(|i| matches!(i.step, Step::Stopped | Step::Ready));
                if free {
                    b.items.insert(name.into(), item);
                }
                Ok(free)
            })?;
            if mine {
                self.fetch_in(tasks, name.into(), user);
            }
        }
        let _told = self.follow_download(name, None);
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let now = d.book.lock().unwrap().items.get(name).map(|i| (i.step, i.problem.clone()));
            match now {
                Some((Step::Ready, _)) if file.exists() => return Ok(()),
                None | Some((Step::Ready, _)) => return Err(Error::conflict("The download of the image of the system was cancelled")),
                Some((Step::Stopped, why)) => return Err(Error::conflict(format!("The image of the system could not be downloaded. {}", why.unwrap_or_default()))),
                Some(_) => {}
            }
        }
    }

    /// Waits for one of ours, that somebody may be downloading already. If it stopped, it goes on.
    pub(crate) async fn fetch_ours(self: &Arc<Self>, tasks: &Arc<Tasks>, o: &Ours, user: &str) -> Result<()> {
        let (d, dest) = (&self.downloads, self.import_dir().join(o.name));
        let mut begun = false;
        let _told = self.follow_download(o.name, None);
        loop {
            if dest.exists() {
                return Ok(());
            }
            let now_at = d.book.lock().unwrap().items.get(o.name).map(|i| (i.step, i.problem.clone()));
            match now_at {
                Some((Step::Stopped, why)) if begun => return Err(Error::conflict(format!("{} could not be downloaded. {}", o.name, why.unwrap_or_default()))),
                None if begun => return Err(Error::conflict("Download cancelled")),
                None | Some((Step::Ready | Step::Stopped, _)) => {
                    let fresh = Item {
                        url: o.url.into(), sum: Some(Sum::parse(o.sum).map_err(Error::bad)?), sums: None, size: None, version: None, inside: Some(o.inside.into()),
                        safe: 0, joined: false, step: Step::Queued, problem: None, started: now(), ended: None,
                    };
                    let ours = d.change(|b| {
                        let i = b.items.entry(o.name.into()).or_insert_with(|| fresh.clone());
                        // Somebody else may have begun meanwhile.
                        let ours = i.step == Step::Queued && i.started == fresh.started || matches!(i.step, Step::Ready | Step::Stopped);
                        if i.step == Step::Ready || i.url != fresh.url {
                            *i = fresh.clone();
                        }
                        (i.step, i.problem, i.ended) = (if ours { Step::Queued } else { i.step }, None, None);
                        Ok(ours)
                    })?;
                    if ours && !d.going.lock().unwrap().contains_key(o.name) {
                        self.fetch_in(tasks, o.name.into(), user);
                    }
                }
                Some(_) => {}
            }
            begun = true;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn fetch(self: Arc<Self>, name: &str, going: Arc<Going>) -> Result<String> {
        /// Also if this panics.
        struct Gone<'a>(&'a Downloads, &'a str);
        impl Drop for Gone<'_> {
            fn drop(&mut self) {
                self.0.going.lock().unwrap().remove(self.1);
            }
        }
        let d = &self.downloads;
        let gone = Gone(d, name);
        let told = going.told.notified();
        let end = tokio::select! {
            r = self.keep_trying(name, &going) => r,
            _ = told => Err(Cancelled),
        };
        // Whatever was being written has been closed by now. Before the state changes: from then on it may begin again.
        drop(gone);
        match end {
            Ok(text) => Ok(text),
            Err(Cancelled) => {
                let _ = tokio::fs::remove_file(partial(&self, name)).await;
                let _ = d.change(|b| { b.items.remove(name); Ok(()) });
                Err(Error::conflict("Download cancelled"))
            }
            Err(e) => {
                let why = e.text();
                // Said even if the drive is so full that it cannot be written down.
                if d.update(name, |i| (i.step, i.problem, i.ended) = (Step::Stopped, Some(why.clone()), Some(now()))).is_err() {
                    d.show(name, Step::Stopped, Some(why.clone()));
                }
                Err(Error::conflict(why))
            }
        }
    }

    async fn keep_trying(&self, name: &str, going: &Arc<Going>) -> Tried<String> {
        let d = &self.downloads;
        let (mut tries, mut last, mut since) = (0, 0, std::time::Instant::now());
        loop {
            let end = {
                let _place = d.room.acquire().await.map_err(|_| Cancelled)?;
                match self.receive_image(name, going).await {
                    Ok(()) => self.finish_image(name, going).await,
                    Err(e) => Err(e),
                }
            };
            let why = match end {
                Err(Again(why)) => why,
                other => return other,
            };
            let safe = d.item(name)?.safe;
            if safe > last {
                (tries, since) = (0, std::time::Instant::now());
            }
            last = safe;
            if since.elapsed() > GIVE_UP {
                return Err(Final(format!("It was given up after a day of trying. {why}")));
            }
            d.show(name, Step::Waiting, Some(why));
            let wait = Duration::from_secs(WAITS[tries.min(WAITS.len() - 1)]);
            tokio::time::sleep(if cfg!(test) { wait / 100 } else { wait }).await;
            tries += 1;
        }
    }

    /// Goes on where it was, until the last byte.
    async fn receive_image(&self, name: &str, going: &Going) -> Tried<()> {
        let (d, path) = (&self.downloads, partial(self, name));
        let item = d.item(name)?;
        d.show(name, Step::Downloading, None);
        let mut file = tokio::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path).await?;
        // What was not written out before a cut of the power may be there, and be zeros.
        let mut at = item.safe.min(file.metadata().await?.len());
        if item.sum.is_none() && item.version.is_none() {
            // Nobody would notice that the file is another one by now.
            at = 0;
        }
        if at > 0 && item.size == Some(at) {
            going.done.store(at, Ordering::Relaxed);
            return Ok(());
        }
        let url = check_url(&item.url).map_err(Final)?;
        let client = d.client().await.map_err(|e| Final(e.message))?;
        let limits = d.limits(item.sum.is_some());
        let mut ask = vec![];
        if at > 0 {
            ask.push((header::RANGE, format!("bytes={at}-")));
            // Each mirror has its own version of the same file, and the sum says more.
            if let (None, Some(v)) = (&item.sum, &item.version) {
                ask.push((header::IF_RANGE, v.clone()));
            }
        }
        let mut a = client.get(&url, &limits, &ask).await?;
        if a.header(header::CONTENT_ENCODING).is_some_and(|e| e != "identity") {
            return Err(Final("The server sends it compressed in its own way, so its sum would not be the published one".into()));
        }
        let size = match a.status {
            StatusCode::PARTIAL_CONTENT if at > 0 => {
                let (from, all) = range(&a).unwrap_or((u64::MAX, None));
                if from != at || item.size.is_some() && all != item.size {
                    d.update(name, |i| (i.safe, i.size, i.version) = (0, None, None))?;
                    return Err(Again("The file is another one on its server, so it begins again".into()));
                }
                all
            }
            StatusCode::RANGE_NOT_SATISFIABLE if at > 0 => {
                d.update(name, |i| (i.safe, i.size, i.version) = (0, None, None))?;
                return Err(Again("The file is another one on its server, so it begins again".into()));
            }
            StatusCode::OK => {
                at = 0;
                if !a.framed && item.sum.is_none() {
                    return Err(Final("The server does not say how large it is, so a cut would look like its end: give its SHA-256".into()));
                }
                number(&a, header::CONTENT_LENGTH)
            }
            s => return Err(refused(s)),
        };
        file.set_len(at).await?;
        file.seek(std::io::SeekFrom::Start(at)).await?;
        going.done.store(at, Ordering::Relaxed);
        let dir = folder(self, name);
        enough(&dir, size.map_or(0, |s| s.saturating_sub(at)))?;
        let version = a.header(header::ETAG).filter(|e| !e.starts_with("W/")).or(a.header(header::LAST_MODIFIED)).map(str::to_string);
        d.update(name, |i| (i.size, i.version, i.safe, i.joined) = (size, version, at, at > 0))?;

        let mut out = tokio::io::BufWriter::with_capacity(1 << 20, file);
        let mut next = at + STEP;
        let end = loop {
            match a.next().await {
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
                Ok(Some(b)) => {
                    if at == 0 && item.inside.is_none() {
                        // A page that says no, before all of it.
                        kind(&b)?;
                    }
                    out.write_all(&b).await?;
                    at += b.len() as u64;
                    going.done.store(at, Ordering::Relaxed);
                    if at >= next {
                        next = at + STEP;
                        out.flush().await?;
                        out.get_ref().sync_data().await?;
                        d.update(name, |i| i.safe = at)?;
                        enough(&dir, 0)?;
                    }
                }
            }
        };
        out.flush().await?;
        out.get_ref().sync_all().await?;
        d.update(name, |i| i.safe = at)?;
        end?;
        if size.is_some_and(|s| s != at) {
            return Err(Again("The server sent less than it said".into()));
        }
        d.update(name, |i| i.size = Some(at))
    }

    /// Only here does it get its name.
    async fn finish_image(&self, name: &str, going: &Arc<Going>) -> Tried<String> {
        let (d, path, dest) = (&self.downloads, partial(self, name), folder(self, name).join(name));
        let item = d.item(name)?;
        d.show(name, Step::Checking, None);
        let (file, want, go, called) = (path.clone(), item.sum.clone(), going.clone(), name.to_string());
        // One that is used as it comes, and only by us, is known by its sum.
        let ours = item.inside.as_deref() == Some("");
        let out = item.inside.as_ref().filter(|i| !i.is_empty()).map(|i| (i.clone(), folder(self, name).join(format!("{name}.part"))));
        let work = tokio::task::spawn_blocking(move || {
            let same = sums::of_file(&file, &want, &go.done, &go.stop)?;
            if let (Some(true), Some((inside, out))) = (same, &out) {
                let _ = std::fs::remove_file(out);
                let step = |_| if go.stop.load(Ordering::Relaxed) { Err(anyhow::anyhow!("it was cancelled")) } else { Ok(()) };
                let done = unzip::list(&file).and_then(|l| {
                    let one = l.iter().find(|i| i.name.rsplit('/').next() == Some(inside)).ok_or_else(|| anyhow::anyhow!("it does not have {inside}"))?;
                    enough(out.parent().unwrap_or(out), one.size).map_err(|e| anyhow::anyhow!(e.text()))?;
                    unzip::unpack(&file, one, out, &step)
                });
                if let Err(e) = done {
                    let _ = std::fs::remove_file(out);
                    return Ok((same, true, Some(e)));
                }
                // From here on it is as any other.
                std::fs::rename(out, &file)?;
            }
            let disc = is_disc(&called);
            let wrong = match same {
                Some(true) if !disc && !ours => looks_whole(&file, &called, want.is_none()).err(),
                Some(true) if want.is_none() => disc_cut(&file)?.map(|(_, why)| anyhow::anyhow!(why)),
                _ => None,
            };
            Ok::<_, Fail>((same, same != Some(true) || !disc || is_image(&file)?, wrong))
        });
        let (same, disc, wrong) = work.await.map_err(|e| Final(format!("It could not be checked: {e}")))??;
        let why = match same {
            None => return Err(Cancelled),
            Some(false) if item.joined => {
                // A piece may be of another version, or of a mirror that is not up to date.
                d.update(name, |i| (i.safe, i.size, i.version, i.joined) = (0, None, None, false))?;
                return Err(Again("Its sum was not the published one after going on from a cut, so it begins again".into()));
            }
            Some(false) => "It was not kept: its sum is not the published one, so the file is damaged or is another one".into(),
            Some(true) if !disc => "It was not kept: it is not the image of a disc".into(),
            Some(true) => match wrong {
                Some(e) => format!("It was not kept: {e:#}"),
                None => {
                    if dest.exists() {
                        return Err(Final("There is a file with that name by now: delete it and go on".into()));
                    }
                    std::fs::rename(&path, &dest)?;
                    sync_folder(&dest)?;
                    let kept = d.update(name, |i| (i.step, i.problem, i.ended) = (Step::Ready, None, Some(now())));
                    if kept.is_err() {
                        d.show(name, Step::Ready, None);
                    }
                    return Ok(if item.sum.is_some() { "Its sum is the published one".into() } else { "Nobody gave a sum to check it against".into() });
                }
            },
        };
        let _ = std::fs::remove_file(&path);
        d.update(name, |i| (i.safe, i.size, i.version, i.joined) = (0, None, None, false))?;
        Err(Final(why))
    }
}

fn is_image(path: &Path) -> Tried<bool> {
    use std::io::Read;
    let mut head = vec![];
    std::fs::File::open(path)?.take(HEAD as u64).read_to_end(&mut head)?;
    Ok(kind(&head)? == Some(".iso"))
}

// ---- Routes ----

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/downloads", get(list).post(begin))
        .route("/downloads/look", post(look))
        .route("/downloads/inside", put(allow))
        .route("/downloads/{name}", delete(remove))
        .route("/downloads/{name}/resume", post(resume))
}

async fn list(Has(app): Has<App>) -> Json<Value> {
    let (m, d) = (&app.manager, &app.manager.downloads);
    let book = d.book.lock().unwrap();
    let going = d.going.lock().unwrap();
    let items: Vec<Value> = book.items.iter().filter(|(n, i)| i.step != Step::Ready || folder(m, n).join(n).exists()).map(|(n, i)| {
        let done = going.get(n).map_or(i.safe, |g| g.done.load(Ordering::Relaxed));
        json!({ "name": n, "url": i.url, "sum": i.sum, "sums": i.sums, "size": i.size, "done": done, "state": i.step, "problem": i.problem, "started": i.started, "ended": i.ended })
    }).collect();
    Json(json!({ "items": items, "inside": book.inside, "revision": mark(&book.inside) }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LookAt {
    url: String,
}

/// What there is at an address, without keeping anything.
async fn look(Has(app): Has<App>, Json(b): Json<LookAt>) -> Result<Json<Value>> {
    let d = &app.manager.downloads;
    let url = check_url(&b.url).map_err(Error::bad)?;
    let client = d.client().await?;
    // It is only looked at. What is downloaded without encryption needs its sum.
    let limits = d.limits(true);
    let mut a = match client.get(&url, &limits, &[(header::RANGE, format!("bytes=0-{}", HEAD - 1))]).await {
        Err(Fail::Inside(place)) => return Ok(Json(json!({ "inside": place }))),
        Err(Fail::Itself(place)) => return Ok(Json(json!({ "inside": place, "never": true }))),
        r => r.map_err(|e| Error::bad(e.text()))?,
    };
    let size = match a.status {
        StatusCode::PARTIAL_CONTENT => range(&a).and_then(|r| r.1),
        StatusCode::OK => number(&a, header::CONTENT_LENGTH),
        s => return Err(Error::bad(refused(s).text())),
    };
    let head = a.start(HEAD).await.map_err(|e| Error::bad(e.text()))?;
    let kind = kind(&head).map_err(|e| Error::bad(e.text()))?;
    let mut name = told_name(&a).filter(|n| check_name(n).is_ok()).unwrap_or_else(|| tidy(&sums::last_part(&url)));
    if check_name(&name).is_err() {
        name += kind.unwrap_or_default();
    }
    let encrypted = url.scheme() == "https" && a.url.scheme() == "https";
    let host = a.url.host_str().unwrap_or_default().to_string();
    let resumes = a.status == StatusCode::PARTIAL_CONTENT || a.header(header::ACCEPT_RANGES).is_some_and(|r| r.eq_ignore_ascii_case("bytes"));
    drop(a);
    let found = sums::beside(client, &limits, &url).await;
    let free = free_space(&app.manager.iso_dir())?.saturating_sub(KEEP_FREE);
    Ok(Json(json!({ "name": name, "size": size, "host": host, "encrypted": encrypted, "resumes": resumes, "sums": found.as_ref().map(|(u, _)| u.as_str()), "sum": found.map(|(_, s)| s), "free": free })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewDownload {
    url: String,
    name: String,
    /// The SHA-256 or SHA-512 that its author published.
    #[serde(default)]
    sum: Option<String>,
    /// Or the address of the list that has it.
    #[serde(default)]
    sums: Option<String>,
    /// Without any of them, it has to be said.
    #[serde(default)]
    unchecked: bool,
}

async fn begin(Has(app): Has<App>, Json(b): Json<NewDownload>) -> Result<Accepted> {
    let (m, d) = (&app.manager, &app.manager.downloads);
    check_name(&b.name)?;
    let url = check_url(&b.url).map_err(Error::bad)?;
    let full = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let (sum, sums) = match (full(b.sum), full(b.sums)) {
        (Some(_), Some(_)) => return Err(Error::bad("Give its sum or the address of the list, not both")),
        (Some(s), None) => (Some(Sum::parse(&s).map_err(Error::bad)?), None),
        (None, Some(list)) => {
            let list = check_url(&list).map_err(Error::bad)?;
            let sum = sums::read(d.client().await?, &d.limits(true), &list, &sums::last_part(&url)).await.map_err(|e| Error::bad(e.text()))?;
            (Some(sum), Some(list.to_string()))
        }
        (None, None) if !b.unchecked => return Err(Error::bad("Give the sum that its author published or the address of the list, or say that it is not to be checked")),
        (None, None) => (None, None),
    };
    if url.scheme() == "http" && sum.is_none() {
        return Err(Error::bad("Without encryption anybody on the way could change the file: give its SHA-256, taken from another place"));
    }
    if let Some(h) = url.host_str() {
        note("from", h);
    }
    note("checked", sum.is_some());
    let item = Item { url: url.into(), sum, sums, size: None, version: None, inside: None, safe: 0, joined: false, step: Step::Queued, problem: None, started: now(), ended: None };
    let dir = folder(m, &b.name);
    d.change(|book| {
        // A file that somebody deleted leaves its line behind.
        book.items.retain(|n, i| i.step != Step::Ready || folder(m, n).join(n).exists());
        if dir.join(&b.name).exists() || dir.join(format!("{}.part", b.name)).exists() || book.items.contains_key(&b.name) {
            return Err(Error::conflict("There is already a file with that name, or it is on its way"));
        }
        if book.items.values().filter(|i| i.step != Step::Ready).count() >= MAX_ITEMS {
            return Err(Error::conflict("There are too many downloads: remove those that stopped"));
        }
        book.items.insert(b.name.clone(), item);
        Ok(())
    })?;
    let task = m.fetch_in(&app.tasks, b.name, &me().user);
    Ok((StatusCode::ACCEPTED, Json(json!({ "task": task }))))
}

async fn resume(Has(app): Has<App>, At(name): At<String>) -> Result<Accepted> {
    let d = &app.manager.downloads;
    d.change(|b| {
        let i = b.items.get_mut(&name).ok_or_else(|| Error::not_found("That download does not exist"))?;
        if i.step != Step::Stopped {
            return Err(Error::conflict("That download has not stopped"));
        }
        (i.step, i.problem, i.ended) = (Step::Queued, None, None);
        Ok(())
    })?;
    let task = app.manager.fetch_in(&app.tasks, name, &me().user);
    Ok((StatusCode::ACCEPTED, Json(json!({ "task": task }))))
}

/// Cancels it or forgets it. A file that is whole stays.
async fn remove(Has(app): Has<App>, At(name): At<String>) -> Result<StatusCode> {
    let d = &app.manager.downloads;
    let going = d.going.lock().unwrap().get(&name).cloned();
    if let Some(g) = going {
        g.stop.store(true, Ordering::Relaxed);
        g.told.notify_one();
        return Ok(StatusCode::NO_CONTENT);
    }
    let step = d.book.lock().unwrap().items.get(&name).map(|i| i.step).ok_or_else(|| Error::not_found("That download does not exist"))?;
    if step != Step::Ready {
        match std::fs::remove_file(partial(&app.manager, &name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    d.change(|b| {
        b.items.remove(&name);
        Ok(())
    })?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inside {
    /// `host:port` each one, as in the address.
    places: BTreeSet<String>,
}

/// The places of the inner network that may be asked. It is for administrators of everything: whoever
/// may only bring images could look at the inside of the network with it.
async fn allow(Has(app): Has<App>, Json(b): Json<Inside>) -> Result<StatusCode> {
    if b.places.len() > MAX_INSIDE {
        return Err(Error::bad("There are too many places"));
    }
    for p in &b.places {
        let url = Url::parse(&format!("http://{p}/")).ok().filter(|u| u.path() == "/" && u.username().is_empty() && u.query().is_none());
        let said = url.is_some_and(|u| p.rsplit_once(':').is_some_and(|(h, n)| u.host_str() == Some(h) && n.parse::<u16>().is_ok_and(|n| n > 0)));
        if !said {
            return Err(Error::bad(format!("{p:?} is not a place: write the name or the address and the port, as in nas.example.com:443")));
        }
    }
    app.manager.downloads.change(|book| {
        still(&book.inside)?;
        book.inside = b.places;
        Ok(())
    })?;
    Ok(StatusCode::NO_CONTENT)
}
