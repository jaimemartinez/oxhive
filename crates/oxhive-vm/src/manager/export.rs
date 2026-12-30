//! Machines and disks for other platforms, sent to the browser as they are made: nothing is written
//! on this node, except what a running guest overwrites meanwhile.
//!
//! The size of each file in an archive goes before it, so everything is measured first. The disks do
//! not change until the file has been fetched: a stopped machine cannot start, and those of a running
//! one are frozen as for a backup. If the connection is lost, it can be fetched again.

use super::backup::{Busy, Helper, Job, Occupied, blocking};
use super::*;
use crate::tasks::now;
use anyhow::{bail, ensure};
use axum::body::Bytes;
use futures_util::StreamExt;
use oxhive_backup::nbd;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc;

mod ovf;
mod pack;
pub(super) use ovf::OWN;
use ovf::Part;
use pack::{Drive, Squeeze, Summing};

/// At once in the node: each one holds the disks of a machine.
const MOST: usize = 4;
/// For somebody to fetch what is ready, and for a browser that does not take any more.
const WAIT: Duration = Duration::from_secs(600);
const CHUNK: usize = 256 << 10;
/// What is waiting to fill a piece goes as it is after this: another node on the way takes a minute without anything for a failure.
const LINGER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileFormat {
    /// The machine, for VMware, VirtualBox and others.
    Ova,
    Qcow2,
    Raw,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewExport {
    pub format: FileFormat,
    /// In `qcow2` and `raw`, only this one. Without it, all of them: in a tar file if there are several.
    #[serde(default)]
    pub disk: Option<usize>,
    /// In an OVA, without compressing: it is ready at once and takes longer to arrive.
    #[serde(default)]
    pub uncompressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Preparing,
    Ready,
    Sending,
}

/// An export under way, from when it is asked until it has been fetched.
pub struct Export {
    name: String,
    format: FileFormat,
    busy: Arc<Busy>,
    now: Mutex<(Stage, Option<u64>)>,
    door: mpsc::Sender<Fetch>,
}

type Piece = std::io::Result<Bytes>;

/// Somebody who came for the file.
struct Fetch {
    to: mpsc::Sender<Piece>,
    taken: Arc<AtomicU64>,
}

impl Export {
    fn set(&self, stage: Stage) {
        self.now.lock().unwrap().0 = stage;
    }

    pub(super) fn view(&self) -> Value {
        let ((stage, size), mut v) = (*self.now.lock().unwrap(), self.busy.view());
        (v["stage"], v["name"], v["format"], v["size"]) = (json!(stage), json!(self.name), json!(self.format), json!(size));
        v
    }
}

/// While it exists, the machine is being exported.
struct Shown(Arc<Entry>);

impl Drop for Shown {
    fn drop(&mut self) {
        *self.0.export.lock().unwrap() = None;
    }
}

/// The file, on its way out.
pub struct Outgoing {
    pub name: String,
    pub size: u64,
    from: mpsc::Receiver<Piece>,
    taken: Arc<AtomicU64>,
}

impl Outgoing {
    /// It ends with an error if not everything could be handed over, so that nobody takes half a file
    /// for a whole one.
    pub fn stream(self) -> impl futures_util::Stream<Item = Piece> {
        let size = self.size;
        futures_util::stream::unfold((self.from, self.taken), move |(mut from, taken)| async move {
            if taken.load(Ordering::SeqCst) >= size {
                return None;
            }
            let piece = from.recv().await.unwrap_or_else(|| Err(std::io::Error::other("the export ended before its end")));
            taken.fetch_add(piece.as_ref().map_or(0, |b| b.len() as u64), Ordering::SeqCst);
            Some((piece, (from, taken)))
        })
        .fuse()
    }
}

/// Hands over what is written, at the pace of whoever receives it.
struct Outlet {
    to: mpsc::Sender<Piece>,
    pending: Vec<u8>,
    last: Instant,
    busy: Arc<Busy>,
    on: tokio::runtime::Handle,
}

/// Whoever was fetching it left.
#[derive(Debug)]
struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the connection was lost")
    }
}
impl std::error::Error for Gone {}

impl Outlet {
    fn send(&mut self) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let piece = Bytes::from(std::mem::replace(&mut self.pending, Vec::with_capacity(CHUNK)));
        let since = Instant::now();
        while since.elapsed() < WAIT {
            if self.busy.cancelled() {
                return Err(std::io::Error::other("Export cancelled"));
            }
            match self.on.block_on(async { tokio::time::timeout(Duration::from_millis(500), self.to.reserve()).await }) {
                Ok(Ok(place)) => {
                    place.send(Ok(piece));
                    self.last = Instant::now();
                    return Ok(());
                }
                Ok(Err(_)) => break,
                Err(_) => {}
            }
        }
        Err(std::io::Error::other(Gone))
    }
}

impl Write for Outlet {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.pending.extend_from_slice(b);
        if self.pending.len() >= CHUNK || self.last.elapsed() > LINGER {
            self.send()?;
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

fn left(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<Gone>() || c.downcast_ref::<std::io::Error>().and_then(|i| i.get_ref()).is_some_and(|i| i.is::<Gone>()))
}

/// The frozen disks: where they are, their sizes and what is empty in them.
#[derive(Clone)]
struct Frozen {
    address: nbd::Address,
    disks: Vec<(u64, Vec<(u64, u64)>)>,
}

impl Frozen {
    fn drive(&self, i: usize) -> anyhow::Result<Drive<'static>> {
        let mut c = nbd::Client::connect(&self.address, &format!("disk{i}"))?;
        let (size, zeros) = &self.disks[i];
        ensure!(c.size == *size, "disk {i} has an unexpected size");
        Ok(Drive { size: *size, zeros: zeros.clone(), read: Box::new(move |at, buf| c.read(at, buf)) })
    }
}

#[derive(Clone)]
enum What {
    Text(String),
    Disk(usize),
    /// The sums of the files before it.
    Sums,
}

/// What is going to be sent, with every size known.
#[derive(Clone)]
struct Pack {
    format: FileFormat,
    how: Squeeze,
    /// A single file goes as it is.
    archive: bool,
    files: Vec<(String, u64, What)>,
    /// The manifest, if the disks were already read once: the second time they have to say the same.
    known: Option<String>,
    made: u64,
}

impl Pack {
    fn size(&self) -> u64 {
        if !self.archive {
            return self.files[0].1;
        }
        self.files.iter().map(|f| 512 + f.1 + pack::tar_padding(f.1)).sum::<u64>() + 1024
    }

    /// Sends everything and returns the SHA-256 of the whole.
    fn write(&self, from: &Frozen, out: &mut dyn Write, busy: &Busy) -> anyhow::Result<String> {
        let mut whole = Summing::new(out, false);
        let mut sums = String::new();
        for (name, size, what) in &self.files {
            if self.archive {
                whole.write_all(&pack::tar_header(name, *size, self.made)?)?;
            }
            let start = whole.done;
            let mut file = Summing::new(&mut whole, self.format == FileFormat::Ova);
            match what {
                What::Text(t) => file.write_all(t.as_bytes())?,
                What::Sums => file.write_all(sums.as_bytes())?,
                What::Disk(i) => {
                    let mut d = from.drive(*i)?;
                    let mut out = Stepping { out: &mut file, busy, done: start };
                    match self.format {
                        FileFormat::Ova => pack::vmdk(&mut d, name, self.how, &mut out, &mut |_| Ok(()))?,
                        FileFormat::Qcow2 => pack::qcow2(&mut d, &mut out)?,
                        FileFormat::Raw => pack::raw(&mut d, &mut out)?,
                    }
                }
            }
            let done = file.done;
            // Its size has already been said.
            ensure!(done == *size, "{name} came out with another size than the first time: it was not sent whole");
            let (sha1, sha256) = file.sums();
            let line = if self.format == FileFormat::Ova { format!("SHA1({name})= {sha1}\n") } else { format!("{sha256}  {name}\n") };
            if let (What::Disk(_), Some(known)) = (what, &self.known) {
                ensure!(known.contains(&line), "{name} came out with other contents than the first time: it was not sent whole");
            }
            sums += &line;
            if self.archive {
                pack::tar_pad(&mut whole, *size)?;
            }
        }
        if self.archive {
            pack::tar_end(&mut whole)?;
        }
        whole.flush()?;
        ensure!(whole.done == self.size(), "the file came out with another size");
        Ok(whole.sums().1)
    }
}

/// Tells how much has gone, and stops if it is cancelled.
struct Stepping<'a, 'b> {
    out: &'a mut Summing<'b>,
    busy: &'a Busy,
    done: u64,
}

impl Write for Stepping<'_, '_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.out.write_all(b)?;
        self.done += b.len() as u64;
        self.busy.done.store(self.done, Ordering::Relaxed);
        if self.busy.cancelled() { Err(std::io::Error::other("Export cancelled")) } else { Ok(b.len()) }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Everything that has to be known before the first byte.
fn measure(vm: &Vm, new: NewExport, from: &Frozen, busy: &Busy) -> anyhow::Result<Pack> {
    let name = &vm.settings.name;
    let how = if new.uncompressed { Squeeze::Stored } else { Squeeze::Small };
    let mut p = Pack { format: new.format, how, archive: true, files: vec![], known: None, made: now() };
    if new.format != FileFormat::Ova {
        let end = if new.format == FileFormat::Raw { "img" } else { "qcow2" };
        for i in (0..vm.disks.len()).filter(|i| new.disk.is_none_or(|d| d == *i)) {
            let (size, zeros) = &from.disks[i];
            let size = if new.format == FileFormat::Raw { *size } else { pack::qcow2_size(*size, zeros) };
            p.files.push((format!("{name}-disk{}.{end}", i + 1), size, What::Disk(i)));
        }
        p.archive = p.files.len() > 1;
        if p.archive {
            let size = p.files.iter().map(|f| 64 + 2 + f.0.len() as u64 + 1).sum();
            p.files.push(("SHA256SUMS".into(), size, What::Sums));
        }
        return Ok(p);
    }
    let used = |i: usize| { let (size, zeros) = &from.disks[i]; pack::grains(&pack::used(*size, zeros)) * pack::GRAIN };
    busy.total.store((0..vm.disks.len()).map(used).sum(), Ordering::Relaxed);
    let (mut parts, mut before, mut sums) = (vec![], 0, String::new());
    for i in 0..vm.disks.len() {
        let (mut d, file) = (from.drive(i)?, format!("{name}-disk{}.vmdk", i + 1));
        let mut step = |n: u64| -> anyhow::Result<()> {
            busy.done.store(before + n, Ordering::Relaxed);
            ensure!(!busy.cancelled(), "Export cancelled");
            Ok(())
        };
        let size = if how == Squeeze::Small {
            let mut nowhere = std::io::sink();
            let mut all = Summing::new(&mut nowhere, true);
            pack::vmdk(&mut d, &file, how, &mut all, &mut step)?;
            let size = all.done;
            sums += &format!("SHA1({file})= {}\n", all.sums().0);
            size
        } else {
            pack::vmdk_size(&mut d, &file, how, &mut step)?
        };
        ensure!(size < 2 << 40, "disk {i} has more than 2 TiB in it, the most that a VMDK of this kind can hold: export the disks as qcow2 instead");
        before += used(i);
        parts.push(Part { file, size, capacity: d.size });
    }
    let text = ovf::describe(vm, &parts);
    let title = format!("{name}.ovf");
    if how == Squeeze::Small {
        // Second, where whoever reads it in order can check each disk as it arrives.
        let mut whole = std::io::sink();
        let mut one = Summing::new(&mut whole, true);
        one.write_all(text.as_bytes())?;
        let list = format!("SHA1({title})= {}\n{sums}", one.sums().0);
        p.files.push((title, text.len() as u64, What::Text(text)));
        p.files.push((format!("{name}.mf"), list.len() as u64, What::Text(list.clone())));
        p.known = Some(list);
        p.files.extend(parts.into_iter().enumerate().map(|(i, x)| (x.file, x.size, What::Disk(i))));
        return Ok(p);
    }
    p.files.push((title, text.len() as u64, What::Text(text)));
    p.files.extend(parts.into_iter().enumerate().map(|(i, x)| (x.file, x.size, What::Disk(i))));
    let sums = p.files.iter().map(|f| format!("SHA1({})= \n", f.0).len() as u64 + 40).sum();
    p.files.push((format!("{name}.mf"), sums, What::Sums));
    Ok(p)
}

fn file_name(vm: &Vm, new: NewExport) -> String {
    let name = &vm.settings.name;
    let end = if new.format == FileFormat::Raw { "img" } else { "qcow2" };
    match (new.format, new.disk) {
        (FileFormat::Ova, _) => format!("{name}.ova"),
        (_, Some(d)) => format!("{name}-disk{}.{end}", d + 1),
        _ if vm.disks.len() == 1 => format!("{name}-disk1.{end}"),
        _ => format!("{name}-disks-{end}.tar"),
    }
}

fn size_text(n: u64) -> String {
    if n < 1 << 30 { format!("{:.1} MiB", n as f64 / 1048576.0) } else { format!("{:.1} GiB", n as f64 / 1073741824.0) }
}

impl Manager {
    /// What can be exported, what would stay behind, and the one under way.
    pub async fn export_view(&self, id: u32) -> Result<Value> {
        let e = self.entry(id)?;
        let (vm, now) = (e.vm(), e.export.lock().unwrap().as_ref().map(|x| x.view()));
        // Not waited for long: whoever is changing it has its turn.
        let snapshots = match tokio::time::timeout(Duration::from_secs(5), self.snapshots(id)).await {
            Ok(Ok(l)) => !l.is_empty(),
            _ => true,
        };
        let (ova, disks) = ovf::left_behind(&vm, e.runtime().is_some(), snapshots);
        Ok(json!({ "now": now, "left_behind": { "ova": ova, "disks": disks }, "disks": vm.disks.iter().map(|d| d.size_gib).collect::<Vec<_>>() }))
    }

    /// Prepares the file, waits for somebody to fetch it and sends it.
    pub async fn export(self: &Arc<Self>, id: u32, new: NewExport) -> Result<String> {
        let done = self.export_all(id, new).await;
        crate::memory::give_back_now().await;
        done
    }

    async fn export_all(self: &Arc<Self>, id: u32, new: NewExport) -> Result<String> {
        let e = self.entry(id)?;
        let op = self.turn_of(&e).await?;
        e.require_idle()?;
        // Its disks are those of a system that has not finished with them, and the rest of it is in its memory.
        e.require_awake().map_err(|x| if e.is_suspended() { Error::conflict("This machine is suspended, and its memory does not travel: its disks alone would be as after a power cut. Resume it first, and shut it down too if its disks have to be at rest") } else { x })?;
        e.require_joined_or_new()?;
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Err(Error::bad("The machine has no disks to export"));
        }
        vm.require_open("they cannot be exported yet: the file would have them without encryption")?;
        match new.disk {
            Some(_) if new.format == FileFormat::Ova => return Err(Error::bad("An OVA has the whole machine: for a single disk, choose qcow2 or raw")),
            Some(d) if d >= vm.disks.len() => return Err(Error::not_found("That disk does not exist")),
            _ => {}
        }
        if self.entries().iter().filter(|e| e.export.lock().unwrap().is_some()).count() >= MOST {
            return Err(Error::conflict(format!("{MOST} machines are being exported already: wait for one to end or cancel it")));
        }
        let (_occupied, busy) = Occupied::new(&e, Job::Export);
        let (door, visits) = mpsc::channel(1);
        let x = Arc::new(Export { name: file_name(&vm, new), format: new.format, busy: busy.clone(), now: Mutex::new((Stage::Preparing, None)), door });
        *e.export.lock().unwrap() = Some(x.clone());
        let _shown = Shown(e.clone());

        let Some(rt) = e.runtime() else {
            drop(op);
            let images = self.drives(&vm).await?;
            let (helper, address): (Helper, _) = self.helper(&self.vm_dir(id), &images, false).await?;
            let done = self.give_out(&vm, new, address, &x, visits, &|| true).await;
            let closed = helper.close().await;
            let done = done.map_err(|err| self.why(&busy, err))?;
            closed?;
            return Ok(done);
        };
        let tapped = self.tap_noting(&e, &mut None, false).await;
        // From here on the machine can be shut down or stopped as usual.
        drop(op);
        let done = match tapped {
            Ok((address, _)) => match self.give_out(&vm, new, address.clone(), &x, visits, &|| e.runtime().is_some_and(|r| r.pid == rt.pid)).await {
                Err(_) if !busy.cancelled() && self.lost_its_place(&address, vm.disks.len()).await => Err(Error::conflict(
                    "The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the export: the data folder is full or too busy. Try again, or shut the machine down first",
                )),
                r => r.map_err(|err| self.why(&busy, err)),
            },
            Err(err) => Err(err),
        };
        let _op = e.op.lock().await;
        let gone = self.probe(rt.pid).is_none();
        let released = self.release(&e).await;
        let done = done.map_err(|err| if gone && !busy.cancelled() { Error::conflict("The machine was switched off during the export: start it again") } else { err });
        released?;
        done
    }

    fn why(&self, busy: &Busy, err: anyhow::Error) -> Error {
        if busy.cancelled() { Error::conflict("Export cancelled") } else { Error::conflict(storage::capital(&format!("{err:#}"))) }
    }

    async fn give_out(&self, vm: &Vm, new: NewExport, address: nbd::Address, x: &Arc<Export>, mut visits: mpsc::Receiver<Fetch>, there: &(dyn Fn() -> bool + Send + Sync)) -> anyhow::Result<String> {
        let mut disks = vec![];
        for (i, d) in vm.disks.iter().enumerate() {
            disks.push((d.size_gib << 30, self.zeros(&address, i).await?));
        }
        let from = Frozen { address, disks };
        let pack = {
            let (vm, from, busy) = (vm.clone(), from.clone(), x.busy.clone());
            blocking(move || measure(&vm, new, &from, &busy)).await?
        };
        let size = pack.size();
        loop {
            x.busy.done.store(0, Ordering::Relaxed);
            x.busy.total.store(size, Ordering::Relaxed);
            *x.now.lock().unwrap() = (Stage::Ready, Some(size));
            let since = Instant::now();
            let visit = loop {
                match tokio::time::timeout(Duration::from_millis(500), visits.recv()).await {
                    Ok(Some(v)) => break v,
                    Ok(None) => bail!("nobody can fetch it any more"),
                    Err(_) => {}
                }
                ensure!(!x.busy.cancelled(), "Export cancelled");
                ensure!(there(), "the machine was switched off");
                ensure!(since.elapsed() < WAIT, "nobody fetched it in {} minutes, and the disks of the machine cannot wait for ever", WAIT.as_secs() / 60);
            };
            x.set(Stage::Sending);
            let mut out = Outlet { to: visit.to.clone(), pending: Vec::with_capacity(CHUNK), last: Instant::now(), busy: x.busy.clone(), on: tokio::runtime::Handle::current() };
            let (pack, from, busy) = (pack.clone(), from.clone(), x.busy.clone());
            match blocking(move || pack.write(&from, &mut out, &busy)).await {
                Ok(sum) => {
                    // The last pieces may still be here. It closes when they have been taken, or without them.
                    let since = Instant::now();
                    while since.elapsed() < WAIT && !x.busy.cancelled() && tokio::time::timeout(Duration::from_millis(500), visit.to.closed()).await.is_err() {}
                    if visit.taken.load(Ordering::SeqCst) == size {
                        return Ok(format!("{}, {}, SHA-256 {sum}", x.name, size_text(size)));
                    }
                }
                Err(e) if left(&e) && !x.busy.cancelled() => {}
                Err(e) => {
                    let _ = visit.to.try_send(Err(std::io::Error::other(format!("{e:#}"))));
                    return Err(e);
                }
            }
        }
    }

    /// For one at a time. If it is cut, it can be asked for again.
    pub fn fetch_export(&self, id: u32) -> Result<Outgoing> {
        let e = self.entry(id)?;
        let Some(x) = e.export.lock().unwrap().clone() else {
            return Err(Error::conflict("There is nothing to fetch: export the machine again"));
        };
        let size = match *x.now.lock().unwrap() {
            (Stage::Ready, Some(size)) => size,
            (Stage::Sending, _) => return Err(Error::conflict("Somebody is already fetching it")),
            _ => return Err(Error::conflict("It is not ready yet")),
        };
        let ((to, from), taken) = (mpsc::channel(4), Arc::new(AtomicU64::new(0)));
        x.door.try_send(Fetch { to, taken: taken.clone() }).map_err(|_| Error::conflict("Somebody is already fetching it"))?;
        Ok(Outgoing { name: x.name.clone(), size, from, taken })
    }

    pub fn cancel_export(&self, id: u32) -> Result<()> {
        match &*self.entry(id)?.export.lock().unwrap() {
            Some(x) => x.busy.cancel(),
            None => return Err(Error::conflict("This machine is not being exported")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    const MIB: usize = 1 << 20;
    type Task = tokio::task::JoinHandle<Result<String>>;

    fn begin(lab: &Lab, v: Value) -> Task {
        let (m, new) = (lab.0.clone(), serde_json::from_value(v).unwrap());
        tokio::spawn(async move { m.export(100, new).await })
    }

    fn stage(lab: &Lab) -> Value {
        lab.0.entry(100).unwrap().export.lock().unwrap().as_ref().map_or(Value::Null, |x| x.view()["stage"].clone())
    }

    async fn until(lab: &Lab, what: &str) {
        for _ in 0..1200 {
            if stage(lab) == what {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it is {}, not {what}", stage(lab));
    }

    /// What arrived, in a file that does not take the room of its zeros: a whole disk is never in memory.
    struct Got {
        path: PathBuf,
        size: u64,
        sum: String,
    }

    impl Drop for Got {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    impl Got {
        /// Only for what is known to be small.
        fn bytes(&self) -> Vec<u8> {
            assert!(self.size < 64 * MIB as u64, "{} bytes are too many to hold", self.size);
            std::fs::read(&self.path).unwrap()
        }

        /// `with` from its beginning to `to`, and nothing else but zeros until the end of the file.
        fn has_only(&self, to: usize, with: u8) -> bool {
            let (mut f, mut buf, mut at) = (std::fs::File::open(&self.path).unwrap(), vec![0; MIB], 0);
            loop {
                let n = f.read(&mut buf).unwrap();
                if n == 0 {
                    return at >= to;
                }
                let edge = to.saturating_sub(at).min(n);
                if buf[..edge].iter().any(|x| *x != with) || buf[edge..n].iter().any(|x| *x != 0) {
                    return false;
                }
                at += n;
            }
        }
    }

    /// As a browser does it: all of it, or an error.
    async fn fetch(lab: &Lab, out: Outgoing) -> std::io::Result<Got> {
        let path = lab.1.join(format!("got-{}", crate::auth::random_hex(6).unwrap()));
        let (mut file, mut sum) = (std::fs::File::create(&path)?, sha2::Sha256::new());
        let (mut got, mut from) = (Got { path, size: 0, sum: String::new() }, Box::pin(out.stream()));
        while let Some(piece) = from.next().await {
            let piece = piece?;
            sum.update(&piece);
            if piece.iter().any(|b| *b != 0) {
                file.seek(SeekFrom::Start(got.size))?;
                file.write_all(&piece)?;
            }
            got.size += piece.len() as u64;
        }
        file.set_len(got.size)?;
        got.sum = pack::hex(&sum.finalize());
        Ok(got)
    }

    async fn whole(lab: &Lab, v: Value) -> (Got, String) {
        let task = begin(lab, v);
        until(lab, "ready").await;
        let (out, size) = { let o = lab.0.fetch_export(100).unwrap(); let s = o.size; (o, s) };
        let all = fetch(lab, out).await.unwrap();
        assert_eq!(all.size, size);
        let said = task.await.unwrap().unwrap();
        assert!(said.contains(&all.sum), "{said}");
        assert_eq!(stage(lab), Value::Null);
        (all, said)
    }
    use sha2::Digest;
    use std::io::{Read, Seek, SeekFrom};

    /// The files of a tar archive.
    fn files(tar: &[u8]) -> Vec<(String, &[u8])> {
        let (mut out, mut at) = (vec![], 0);
        while tar[at] != 0 {
            let name = String::from_utf8(tar[at..at + 100].split(|b| *b == 0).next().unwrap().to_vec()).unwrap();
            let size = super::super::import::number(&tar[at + 124..at + 136]).unwrap() as usize;
            out.push((name, &tar[at + 512..at + 512 + size]));
            at += 512 + size.next_multiple_of(512);
        }
        assert!(tar.len() - at == 1024 && tar[at..].iter().all(|b| *b == 0));
        out
    }

    async fn raw_of(lab: &Lab, id: u32, disk: usize) -> Got {
        let (from, to) = (disk_path(&lab.0.vm_dir(id), disk), lab.1.join(format!("check-{id}-{disk}.raw")));
        qemu::img(&lab.0.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), from.as_os_str(), to.as_os_str()]).await.unwrap();
        Got { size: std::fs::metadata(&to).unwrap().len(), path: to, sum: String::new() }
    }

    /// What was in the disks when it was asked is what arrives, whatever the guest does meanwhile.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_machine_comes_back_as_it_was() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 7, 16).await;
        lab.fill(1, 8, 8).await;
        for uncompressed in [false, true] {
            let task = begin(&lab, json!({ "format": "ova", "uncompressed": uncompressed }));
            until(&lab, "ready").await;
            lab.fill(0, 9, 24).await;
            assert!(m.backup(100, false).await.unwrap_err().message.contains("being exported"));
            let all = fetch(&lab, m.fetch_export(100).unwrap()).await.unwrap().bytes();
            task.await.unwrap().unwrap();
            let names: Vec<_> = files(&all).into_iter().map(|f| f.0).collect();
            let last = ["lab.ovf", "lab-disk1.vmdk", "lab-disk2.vmdk", "lab.mf"];
            assert_eq!(names, if uncompressed { last } else { ["lab.ovf", "lab.mf", "lab-disk1.vmdk", "lab-disk2.vmdk"] });
            assert!(uncompressed || all.len() < 2 * MIB, "{}", all.len());
            std::fs::write(m.import_dir().join("x.ova"), &all).unwrap();
            let id = m.import_image("x.ova".into(), serde_json::from_value(json!({})).unwrap()).await.unwrap();
            let (a, b) = (raw_of(&lab, id, 0).await, raw_of(&lab, id, 1).await);
            assert!(a.has_only(16 * MIB, 7), "what was written later is not there");
            assert!(b.has_only(8 * MIB, 8));
            let vm = m.entry(id).unwrap().vm();
            assert_eq!((vm.settings.name.as_str(), vm.settings.cores, vm.settings.memory_mib, vm.disks.len()), ("lab", 1, 64, 2));
            m.delete(id).await.unwrap();
            // The guest kept what it wrote, and for the second time it starts from the same.
            lab.fill(0, 7, 16).await;
            lab.guest(0, "write -z 16M 8M").await;
        }
        assert!(!m.vm_dir(100).join("tapped.json").exists());
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_one_gives_its_disks_in_every_format() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 5, 8).await;
        lab.fill(1, 6, 8).await;
        m.stop(100).await.unwrap();
        let first = raw_of(&lab, 100, 0).await;
        let (all, said) = whole(&lab, json!({ "format": "raw", "disk": 0 })).await;
        assert!(first.has_only(8 * MIB, 5) && all.has_only(8 * MIB, 5) && all.size == first.size && said.starts_with("lab-disk1.img, "), "{said}");
        let (all, _) = whole(&lab, json!({ "format": "qcow2", "disk": 1 })).await;
        assert!(all.bytes().starts_with(b"QFI\xfb") && all.size < 10 * MIB as u64);
        // Several go together, with their sums as `sha256sum -c` reads them.
        let (all, said) = whole(&lab, json!({ "format": "qcow2" })).await;
        assert!(said.starts_with("lab-disks-qcow2.tar"));
        let all = all.bytes();
        let list = files(&all);
        assert_eq!(list.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["lab-disk1.qcow2", "lab-disk2.qcow2", "SHA256SUMS"]);
        let want: String = list[..2].iter().map(|(n, b)| format!("{}  {n}\n", pack::hex(&sha2::Sha256::digest(b)))).collect();
        assert_eq!(std::str::from_utf8(list[2].1).unwrap(), want);
        for (i, name) in [(0, "a.qcow2"), (1, "b.qcow2")] {
            std::fs::write(lab.1.join(name), list[i].1).unwrap();
            qemu::img(&m.tools, ["compare".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), lab.1.join(name).as_os_str(), disk_path(&m.vm_dir(100), i).as_os_str()]).await.unwrap();
        }
        for (v, why) in [(json!({ "format": "ova", "disk": 0 }), "whole machine"), (json!({ "format": "raw", "disk": 2 }), "does not exist")] {
            assert!(begin(&lab, v).await.unwrap().unwrap_err().message.contains(why));
        }
        m.start(100).await.unwrap();
        lab.end().await;
    }

    /// The machine waits for its file, and neither a lost connection nor a second visitor spoils it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_that_is_cut_can_be_asked_for_again() {
        let lab = Lab::new().await;
        let m = &lab.0;
        assert!(m.fetch_export(100).is_err() && m.cancel_export(100).is_err());
        let task = begin(&lab, json!({ "format": "raw", "disk": 0 }));
        until(&lab, "ready").await;
        assert!(m.start(100).await.unwrap_err().message.contains("being exported"));
        let mut some = Box::pin(m.fetch_export(100).unwrap().stream());
        some.next().await.unwrap().unwrap();
        until(&lab, "sending").await;
        assert!(m.fetch_export(100).err().unwrap().message.contains("already fetching"));
        drop(some);
        until(&lab, "ready").await;
        assert_eq!(fetch(&lab, m.fetch_export(100).unwrap()).await.unwrap().size, 1 << 30);
        task.await.unwrap().unwrap();

        // Cancelled while it waits and while it is sent: whoever is receiving it gets an error.
        let task = begin(&lab, json!({ "format": "ova" }));
        until(&lab, "ready").await;
        m.cancel_export(100).unwrap();
        assert!(task.await.unwrap().unwrap_err().message.contains("cancelled"));
        let task = begin(&lab, json!({ "format": "raw", "disk": 0 }));
        until(&lab, "ready").await;
        let mut some = Box::pin(m.fetch_export(100).unwrap().stream());
        some.next().await.unwrap().unwrap();
        m.cancel_export(100).unwrap();
        let mut last = Ok(Bytes::new());
        while let Some(p) = some.next().await {
            last = p;
            if last.is_err() {
                break;
            }
        }
        assert!(last.is_err(), "half a file must not end well");
        assert!(task.await.unwrap().unwrap_err().message.contains("cancelled"));
        m.start(100).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn switching_the_machine_off_ends_it_with_its_reason() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 3, 8).await;
        let task = begin(&lab, json!({ "format": "raw", "disk": 0 }));
        until(&lab, "ready").await;
        m.stop(100).await.unwrap();
        let e = task.await.unwrap().unwrap_err().message;
        assert!(e.contains("switched off"), "{e}");
        m.start(100).await.unwrap();
        assert!(whole(&lab, json!({ "format": "raw", "disk": 0 })).await.0.has_only(8 * MIB, 3));
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_suspended_one_is_not_exported() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 3, 8).await;
        m.suspend(100).await.unwrap();
        for v in [json!({ "format": "ova" }), json!({ "format": "raw", "disk": 0 })] {
            let e = begin(&lab, v).await.unwrap().unwrap_err().message;
            assert!(e.contains("is suspended") && e.contains("Resume it"), "{e}");
        }
        assert!(stage(&lab) == Value::Null && m.entry(100).unwrap().is_suspended());
        // It goes on where it was, and then it can.
        m.start(100).await.unwrap();
        assert!(m.entry(100).unwrap().went_on().is_some());
        assert!(whole(&lab, json!({ "format": "raw", "disk": 0 })).await.0.has_only(8 * MIB, 3));
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn its_memory_waits_until_it_has_been_exported() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 3, 8).await;
        m.snapshot_with_memory(100, "before").await.unwrap();
        let e = m.entry(100).unwrap();
        let pid = e.runtime().unwrap().pid;
        let task = begin(&lab, json!({ "format": "raw", "disk": 0 }));
        until(&lab, "ready").await;
        for r in [m.suspend(100).await, m.snapshot_with_memory(100, "now").await, m.snapshot_return(100, "before").await] {
            let why = r.unwrap_err().message;
            assert!(why.contains("being exported"), "{why}");
        }
        assert!(m.memory_check(100).await.unwrap()["reasons"].to_string().contains("being exported"));
        // None of them touched anything.
        assert!(e.runtime().unwrap().pid == pid && !e.is_suspended() && !m.vm_dir(100).join("memory").exists() && !m.vm_dir(100).join("moments/now").exists());
        assert!(fetch(&lab, m.fetch_export(100).unwrap()).await.unwrap().has_only(8 * MIB, 3));
        task.await.unwrap().unwrap();
        m.snapshot_return(100, "before").await.unwrap();
        m.suspend(100).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn devices_and_folders_of_the_node_do_not_travel() {
        let lab = Lab::new().await;
        let m = &lab.0;
        {
            let e = m.entry(100).unwrap();
            let mut vm = e.vm.write().unwrap();
            *vm = crate::devices::with_a_device(&vm);
            vm.settings.folders = Some(vec![crate::model::SharedFolder { name: "media".into(), write: true }]);
        }
        let left = m.export_view(100).await.unwrap()["left_behind"]["ova"].to_string();
        assert!(left.contains("folders of this node") && left.contains("DataTraveler"), "{left}");
        std::fs::write(m.import_dir().join("x.ova"), whole(&lab, json!({ "format": "ova" })).await.0.bytes()).unwrap();
        let id = m.import_image("x.ova".into(), serde_json::from_value(json!({})).unwrap()).await.unwrap();
        let vm = m.entry(id).unwrap().vm();
        assert!(vm.devices.is_empty() && vm.settings.folders.is_none() && vm.next.is_none());
        // Nor can they be asked for with it.
        for more in ["devices", "folders"] {
            assert!(serde_json::from_value::<super::super::import::NewImport>(json!({ more: [] })).is_err());
        }
        m.start(id).await.unwrap();
        m.stop(id).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_little_does_not_wait_for_more() {
        let (to, mut from) = mpsc::channel(4);
        let mut out = Outlet { to, pending: vec![], last: Instant::now(), busy: Arc::default(), on: tokio::runtime::Handle::current() };
        tokio::task::spawn_blocking(move || {
            out.write_all(b"one").unwrap();
            assert!(from.try_recv().is_err(), "it waits for a whole piece");
            out.last = Instant::now().checked_sub(LINGER * 2).unwrap();
            out.write_all(b"two").unwrap();
            assert_eq!(&from.try_recv().unwrap().unwrap()[..], b"onetwo");
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_damaged_archive_is_not_imported() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        lab.fill(0, 3, 8).await;
        m.stop(100).await.unwrap();
        let (good, _) = whole(&lab, json!({ "format": "ova", "uncompressed": true })).await;
        // One byte of a disk, in the middle of its contents.
        for name in ["good.ova", "bad.ova"] {
            std::fs::copy(&good.path, m.import_dir().join(name)).unwrap();
        }
        let mut bad = std::fs::OpenOptions::new().read(true).write(true).open(m.import_dir().join("bad.ova")).unwrap();
        let (at, mut byte) = (SeekFrom::Start(4 * MIB as u64), [0]);
        bad.seek(at).unwrap();
        bad.read_exact(&mut byte).unwrap();
        bad.seek(at).unwrap();
        bad.write_all(&[byte[0] ^ 1]).unwrap();
        drop(bad);
        let import = |n: &str| m.import_image(n.to_string(), serde_json::from_value(json!({})).unwrap());
        let e = import("bad.ova").await.unwrap_err().message;
        assert!(e.contains("manifest"), "{e}");
        assert!(m.import_dir().join("bad.ova").exists());
        let id = import("good.ova").await.unwrap();
        lab.same_disks(100, id).await;
        lab.end().await;
    }
}
