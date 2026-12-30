//! The files inside a backup, without restoring it.
//!
//! What is in the disks was written by a guest and may be hostile, so nothing here interprets it:
//! another process does (`oxhive-files`), which has nothing but what we hand it. This part finds
//! the blocks in the repository, checks them, and passes on what comes back.

use super::backup::{blocking, is_disk};
use super::*;
use anyhow::{bail, ensure};
use axum::body::Bytes;
use futures_util::StreamExt;
use oxhive_backup::Reader;
use oxhive_files::wire::{MOST, Request, What};
use std::io::{BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::AtomicU64;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

/// At once, for the whole node: each one is a process.
const MOST_READERS: usize = 6;
/// Without asking for anything nor answering, it is not working but going round in circles.
const STUCK: Duration = Duration::from_secs(60);

enum Part {
    Json(Value),
    Data(Bytes),
    End(anyhow::Result<()>),
}

/// The reader at work. Without this, it ends.
struct Reading {
    parts: mpsc::Receiver<Part>,
    child: Arc<Mutex<Child>>,
    steps: Arc<AtomicU64>,
    _turn: OwnedSemaphorePermit,
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut c = self.child.lock().unwrap();
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Reading {
    async fn next(&mut self) -> anyhow::Result<Part> {
        loop {
            let before = self.steps.load(Ordering::Relaxed);
            match tokio::time::timeout(STUCK, self.parts.recv()).await {
                Ok(Some(Part::End(Err(e)))) => return Err(e),
                Ok(Some(p)) => return Ok(p),
                Ok(None) => bail!("the reader of files stopped"),
                Err(_) => ensure!(self.steps.load(Ordering::Relaxed) != before, "the reader of files does not end: this file system is probably damaged"),
            }
        }
    }
}

static PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Said by the program itself when it starts, whatever its file is called.
pub fn this_is_the_program() {
    if let Ok(me) = std::env::current_exe() {
        let _ = PROGRAM.set(me);
    }
}

/// Our own program, that is also the one that reads the files. Never another one that has us inside.
#[cfg(not(test))]
pub(super) fn own_program() -> anyhow::Result<PathBuf> {
    if let Some(p) = PROGRAM.get() {
        return Ok(p.clone());
    }
    // A test of the whole server: Cargo leaves the program some folders above.
    let (me, name) = (std::env::current_exe()?, format!("oxhive-vm{}", std::env::consts::EXE_SUFFIX));
    let found = me.ancestors().skip(1).take(6).map(|d| d.join(&name)).find(|p| p.is_file());
    found.with_context(|| format!("the program {name} is missing: it is not near {}", me.display()))
}

/// The tests are not that program, so they build it: one from before could be there, or none.
#[cfg(test)]
pub(super) fn own_program() -> anyhow::Result<PathBuf> {
    static BUILT: std::sync::OnceLock<std::result::Result<PathBuf, String>> = std::sync::OnceLock::new();
    let build = || {
        let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
        let mut args = vec!["build", "--locked", "--bin", "oxhive-vm", "--message-format", "json-render-diagnostics"];
        if !cfg!(debug_assertions) {
            args.push("--release");
        }
        let out = std::process::Command::new(cargo).args(args).current_dir(env!("CARGO_MANIFEST_DIR")).output().map_err(|e| e.to_string())?;
        let made = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(|v| Some(PathBuf::from(v["executable"].as_str()?)));
        made.ok_or_else(|| format!("the program could not be built: {}", String::from_utf8_lossy(&out.stderr)))
    };
    BUILT.get_or_init(build).clone().map_err(anyhow::Error::msg)
}

/// To run ourselves as we are now: an update may have changed the file, and the one there is now may speak in another way.
pub(super) fn own_command() -> anyhow::Result<std::process::Command> {
    #[cfg(target_os = "linux")]
    if PROGRAM.get().is_some() {
        let mut c = std::process::Command::new("/proc/self/exe");
        std::os::unix::process::CommandExt::arg0(&mut c, "oxhive-vm");
        return Ok(c);
    }
    Ok(std::process::Command::new(own_program()?))
}

fn serve(disks: Vec<Reader>, child: &Mutex<Child>, steps: &AtomicU64, parts: &mpsc::Sender<Part>) -> anyhow::Result<()> {
    let (mut to, from) = {
        let mut c = child.lock().unwrap();
        (c.stdin.take().context("no input")?, c.stdout.take().context("no output")?)
    };
    let mut from = BufReader::with_capacity(1 << 20, from);
    let (mut buf, mut noted) = (vec![], false);
    loop {
        let mut head = [0; 5];
        from.read_exact(&mut head).context("the reader of files stopped before the end")?;
        steps.fetch_add(1, Ordering::Relaxed);
        let len = u32::from_le_bytes(head[1..].try_into()?) as usize;
        ensure!(len <= MOST, "the reader of files said something too long");
        let mut body = vec![0; len];
        from.read_exact(&mut body)?;
        let part = match head[0] {
            b'R' => {
                ensure!(len == 16, "the reader of files asked for something odd");
                let (disk, at) = (u32::from_le_bytes(body[..4].try_into()?), u64::from_le_bytes(body[4..12].try_into()?));
                let want = u32::from_le_bytes(body[12..].try_into()?) as usize;
                ensure!(want <= MOST, "the reader of files asked for too much");
                let d = disks.get(disk as usize).context("the reader of files asked for a disk that does not exist")?;
                buf.resize(want, 0);
                match d.read(at, &mut buf) {
                    Ok(()) => {
                        to.write_all(&[0])?;
                        to.write_all(&buf)?;
                    }
                    Err(e) => {
                        // Which disk and where. What is under it may name a folder of the node, and this goes to whoever looks at the files.
                        if !std::mem::replace(&mut noted, true) {
                            eprintln!("Warning: the files of a backup: {e:#}");
                        }
                        let why = e.to_string();
                        to.write_all(&[1])?;
                        to.write_all(&(why.len() as u32).to_le_bytes())?;
                        to.write_all(why.as_bytes())?;
                    }
                }
                continue;
            }
            b'J' => Part::Json(serde_json::from_slice(&body)?),
            b'D' => Part::Data(body.into()),
            b'E' => bail!("{}", String::from_utf8_lossy(&body).chars().take(400).collect::<String>()),
            b'Z' => return Ok(()),
            _ => bail!("the reader of files said something odd"),
        };
        // Whoever asked may have left.
        if parts.blocking_send(part).is_err() {
            return Ok(());
        }
    }
}

fn failed(e: anyhow::Error) -> Error {
    Error::conflict(storage::capital(&format!("{e:#}")))
}

/// A file or a folder on its way out.
pub struct Download {
    /// Not known for a folder.
    pub size: Option<u64>,
    reading: Reading,
}

impl Download {
    /// It ends with an error if it was not possible to hand over everything, so that whoever
    /// receives it does not take half a file for a whole one.
    pub fn stream(self) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
        futures_util::stream::unfold(Some(self.reading), async |r| {
            let mut r = r?;
            match r.next().await {
                Ok(Part::Data(b)) => Some((Ok(b), Some(r))),
                Ok(Part::End(_)) => None,
                Ok(Part::Json(_)) => Some((Err(std::io::Error::other("the reader of files said something odd")), None)),
                Err(e) => Some((Err(std::io::Error::other(format!("{e:#}"))), None)),
            }
        })
        .fuse()
    }
}

impl Manager {
    async fn read_files(self: &Arc<Self>, backup: String, what: What) -> Result<Reading> {
        let turn = self.readers.clone().try_acquire_owned().map_err(|_| Error::conflict("Too many files are being read from backups at the same time: wait for one to end"))?;
        let first = self.first.clone();
        let disks = blocking(move || {
            let repo = first.get()?;
            let b = repo.get(&backup)?;
            b.disks.iter().filter(|d| is_disk(&d.name)).map(|d| Reader::open(&repo, &b, &d.name)).collect::<anyhow::Result<Vec<_>>>()
        })
        .await?;
        let request = Request { disks: disks.iter().map(|d| d.size).collect(), what };
        let mut cmd = std::process::Command::new(own_program()?);
        // Nothing of ours is in its environment, not even where things are.
        cmd.arg("read-files").arg(serde_json::to_string(&request)?).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        let child = Arc::new(Mutex::new(cmd.spawn().context("could not run the reader of files")?));
        let (tx, parts) = mpsc::channel(4);
        let steps = Arc::new(AtomicU64::new(0));
        let (c, s) = (child.clone(), steps.clone());
        std::thread::spawn(move || {
            let done = serve(disks, &c, &s, &tx);
            let _ = tx.blocking_send(Part::End(done));
        });
        Ok(Reading { parts, child, steps, _turn: turn })
    }

    pub(super) async fn answer(self: &Arc<Self>, backup: String, what: What) -> Result<Value> {
        match self.read_files(backup, what).await?.next().await.map_err(failed)? {
            Part::Json(v) => Ok(v),
            _ => Err(failed(anyhow::anyhow!("the reader of files did not answer"))),
        }
    }

    /// The file systems in the disks of a backup.
    pub async fn backup_volumes(self: &Arc<Self>, backup: String) -> Result<Value> {
        self.answer(backup, What::Volumes).await
    }

    pub async fn backup_folder(self: &Arc<Self>, backup: String, volume: usize, node: Option<u64>, find: Option<String>) -> Result<Value> {
        self.answer(backup, What::List { volume, node, find }).await
    }

    /// A file as it is, or a folder as a zip file.
    pub async fn backup_download(self: &Arc<Self>, backup: String, what: What) -> Result<Download> {
        let mut reading = self.read_files(backup, what).await?;
        match reading.next().await.map_err(failed)? {
            Part::Json(v) => Ok(Download { size: v["size"].as_u64(), reading }),
            _ => Err(failed(anyhow::anyhow!("the reader of files did not answer"))),
        }
    }
}

pub(super) fn readers() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(MOST_READERS))
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    /// A disk of 1440 KiB with `HELLO.TXT` and `DOCS/A.BIN`, of 512 bytes a piece.
    fn floppy(hello: &[u8], a: &[u8]) -> Vec<u8> {
        let mut d = vec![0; 1440 << 10];
        d[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
        for (at, v) in [(11, 512u16), (14, 1), (17, 224), (19, 2880), (22, 9)] {
            d[at..at + 2].copy_from_slice(&v.to_le_bytes());
        }
        (d[13], d[16], d[21], d[510], d[511]) = (1, 2, 0xf0, 0x55, 0xaa);
        let (root, data) = (19 * 512, 33 * 512);
        let pieces = a.len().div_ceil(512);
        let mut table = vec![0xff0u16, 0xfff, 0xfff, 0xfff];
        table.extend((0..pieces).map(|i| if i + 1 == pieces { 0xfff } else { 5 + i as u16 }));
        for (n, v) in table.iter().enumerate() {
            for copy in [512, 10 * 512] {
                let at = copy + n * 3 / 2;
                let old = u16::from_le_bytes([d[at], d[at + 1]]);
                let new = if n % 2 == 0 { old & 0xf000 | v } else { old & 0xf | v << 4 };
                d[at..at + 2].copy_from_slice(&new.to_le_bytes());
            }
        }
        let mut entry = |at: usize, name: &[u8; 11], kind: u8, first: u16, size: usize| {
            d[at..at + 11].copy_from_slice(name);
            d[at + 11] = kind;
            d[at + 26..at + 28].copy_from_slice(&first.to_le_bytes());
            d[at + 28..at + 32].copy_from_slice(&(size as u32).to_le_bytes());
        };
        entry(root, b"HELLO   TXT", 0x20, 2, hello.len());
        entry(root + 32, b"DOCS       ", 0x10, 3, 0);
        entry(data + 512, b"A       BIN", 0x20, 4, a.len());
        d[data..data + hello.len()].copy_from_slice(hello);
        d[data + 1024..data + 1024 + a.len()].copy_from_slice(a);
        d
    }

    async fn whole(d: Download) -> std::io::Result<Vec<u8>> {
        let mut out = vec![];
        let mut s = std::pin::pin!(d.stream());
        while let Some(part) = s.next().await {
            out.extend_from_slice(&part?);
        }
        Ok(out)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_come_out_of_a_backup_without_restoring_it() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let a: Vec<u8> = (0..100_000u64).map(|i| (i * i % 251) as u8).collect();
        let raw = lab.1.join("floppy");
        std::fs::write(&raw, floppy(b"hello", &a)).unwrap();
        let disk = m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap();
        qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
        qemu::img(&m.tools, ["resize".as_ref(), "-f".as_ref(), "qcow2".as_ref(), disk.as_os_str(), "1G".as_ref()]).await.unwrap();
        m.backup(100, false).await.unwrap();
        let b = lab.newest().await["id"].as_str().unwrap().to_string();

        let v = m.backup_volumes(b.clone()).await.unwrap();
        println!("{v}");
        let volume = v.as_array().unwrap().iter().position(|v| v["kind"].as_str().is_some_and(|k| k.to_lowercase().contains("fat"))).expect("the file system is found");
        let list = async |node: Option<u64>| m.backup_folder(b.clone(), volume, node, None).await.unwrap()["items"].as_array().unwrap().clone();
        let node = |items: &[Value], name: &str| items.iter().find(|i| i["name"] == name).unwrap_or_else(|| panic!("no {name} in {items:?}"))["node"].as_str().unwrap().parse::<u64>().unwrap();
        let root = list(None).await;
        let docs = node(&root, "DOCS");
        let file = node(&list(Some(docs)).await, "A.BIN");
        let d = m.backup_download(b.clone(), What::File { volume, node: file }).await.unwrap();
        assert_eq!(d.size, Some(a.len() as u64));
        assert!(whole(d).await.unwrap() == a);
        let zip = whole(m.backup_download(b.clone(), What::Zip { volume, node: Some(docs), only: vec![] }).await.unwrap()).await.unwrap();
        assert!(zip.starts_with(b"PK") && zip.windows(5).any(|w| w == b"A.BIN"));
        assert!(m.backup_folder(b.clone(), volume, Some(u64::MAX), None).await.is_err() && m.backup_folder(b.clone(), 99, None, None).await.is_err());

        // Damaged in the repository: an error, never half a file taken for a whole one.
        for shard in std::fs::read_dir(lab.1.join("backups/chunks")).unwrap() {
            for f in std::fs::read_dir(shard.unwrap().path()).unwrap() {
                let f = f.unwrap().path();
                let mut data = std::fs::read(&f).unwrap();
                let at = data.len() / 2;
                data[at] ^= 1;
                std::fs::write(&f, data).unwrap();
            }
        }
        let got = match m.backup_download(b.clone(), What::File { volume, node: file }).await {
            Ok(d) => whole(d).await.map_err(|e| e.to_string()),
            Err(e) => Err(e.message),
        };
        println!("{}", got.expect_err("it is damaged"));
        // Nor an empty disk, and what is said does not name the folders of this node.
        std::fs::remove_dir_all(lab.1.join("backups/chunks")).unwrap();
        std::fs::create_dir(lab.1.join("backups/chunks")).unwrap();
        let said = m.backup_volumes(b).await.map_or_else(|e| e.message, |v| v.to_string());
        assert!((said.contains("cannot be read") || said.contains("is damaged")) && !said.contains(lab.1.file_name().unwrap().to_str().unwrap()) && !said.contains("chunks"), "{said}");
        assert_eq!(m.readers.available_permits(), MOST_READERS, "none is left behind");
    }
}
