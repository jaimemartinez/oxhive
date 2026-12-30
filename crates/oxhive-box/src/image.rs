//! The images of this node. Each part is kept with its checksum as its name, and it is checked
//! again every time that it is used.

use crate::config::Config;
use crate::disk::{make_dir, map, room, write_atomic};
use crate::fetch::{Blob, Job, MAX_CONFIG, MAX_MANIFEST, Manifest, Said, clean};
use crate::platform::{self, Platform};
use crate::proto::*;
use crate::reference::{Reference, is_digest, parse};
use crate::run::{command, wait};
use crate::unpack::{self, Layer, Pack, Unpacked, hex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Kept {
    pub digest: String,
    pub name: String,
    pub kind: Kind,
    pub pulled: u64,
    pub run: Recipe,
    /// Only if it is not that of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Nothing for a system.
    config: Option<Blob>,
    layers: Vec<(Blob, Pack)>,
    /// Checksums of the layers once open, in the same order.
    plain: Vec<String>,
}

impl Kept {
    pub fn size(&self) -> u64 {
        self.layers.iter().map(|(b, _)| b.size).sum()
    }
}

#[derive(Default)]
struct Now {
    pulling: Option<Pulling>,
    child: Option<Child>,
    cancelled: bool,
}

pub struct Images {
    c: Arc<Config>,
    dir: PathBuf,
    list: Mutex<Vec<Kept>>,
    /// Held from the first part that is put with the others until the list says whose it is, and
    /// while one is deleted: what no image of the list has is taken for garbage.
    changing: Mutex<()>,
    now: Mutex<Now>,
    /// The systems that there are, and when they were asked for. Held while they are, so that they are asked for once.
    offered: Mutex<Option<(Instant, Vec<System>)>>,
}

/// Its turn ends however the download does.
struct Turn<'a>(&'a Images);
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut n = self.0.now.lock().unwrap();
        if let Some(mut c) = n.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        *n = Now::default();
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// `SIGTERM`, `TERM`, `15` or `SIGRTMIN+3`.
pub fn signal(text: &str) -> Option<i32> {
    let t = text.trim().trim_start_matches("SIG");
    if let Some(n) = t.strip_prefix("RTMIN+") {
        return n.parse().ok().filter(|n| (0..=30).contains(n)).map(|n: i32| libc::SIGRTMIN() + n);
    }
    let named = [("HUP", 1), ("INT", 2), ("QUIT", 3), ("KILL", 9), ("USR1", 10), ("USR2", 12), ("TERM", 15), ("WINCH", 28), ("PWR", 30)];
    named.iter().find(|(n, _)| *n == t).map(|(_, s)| *s).or_else(|| t.parse().ok().filter(|n| (1..=64).contains(n)))
}

fn recipe(v: &Value, wanted: Platform) -> Result<(Recipe, Vec<String>)> {
    let said = |k: &str| v[k].as_str();
    if said("os").or(said("architecture")).is_some() && !wanted.is(v) {
        let is = [said("os").unwrap_or("?"), said("architecture").unwrap_or("?")].into_iter().chain(said("variant")).collect::<Vec<_>>().join("/");
        return Err(refused(format!("That image is for {is:.80}, and not for {}", wanted.name)));
    }
    let c = &v["config"];
    let list = |v: &Value| v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let keys = |v: &Value| v.as_object().into_iter().flat_map(|o| o.keys().cloned()).take(64).collect::<Vec<_>>();
    let text = |k: &str| c[k].as_str().unwrap_or_default().to_string();
    let run = Recipe {
        entrypoint: list(&c["Entrypoint"]),
        command: list(&c["Cmd"]),
        env: list(&c["Env"]),
        folder: text("WorkingDir"),
        user: text("User"),
        stop: signal(&text("StopSignal")),
        ports: keys(&c["ExposedPorts"]),
        volumes: keys(&c["Volumes"]).into_iter().filter(|p| is_mount_path(p)).collect(),
    };
    let all = [&run.entrypoint, &run.command, &run.env];
    if all.iter().any(|l| l.len() > 1024 || l.iter().any(|t| t.contains('\0'))) || run.folder.contains('\0') || run.user.len() > 256 {
        return Err(refused("The image says how to run it in a way that is not valid"));
    }
    Ok((run, list(&v["rootfs"]["diff_ids"])))
}

/// Copies to somebody else and adds up at the same time.
fn feed(from: &mut File, size: u64, digest: &str, to: &mut dyn Write) -> Result<()> {
    let (mut sum, mut buf, mut got) = (Sha256::new(), vec![0; 256 << 10], 0);
    loop {
        let n = from.read(&mut buf)?;
        got += n as u64;
        if n == 0 || got > size {
            break;
        }
        sum.update(&buf[..n]);
        to.write_all(&buf[..n]).map_err(|e| Fault::new(Why::Absent, e.to_string()))?;
    }
    if got != size || format!("sha256:{}", hex(&sum.finalize())) != digest {
        return Err(refused("A part of the image is damaged on this node: its checksum is different. Delete the image and download it again"));
    }
    Ok(())
}

/// What a download says until it ends. The outer fault is of the way to it, and the inner one its own.
fn said(out: impl BufRead, mut progress: impl FnMut(Pulling)) -> Result<Result<Said>> {
    let mut last = None;
    for l in out.take(MAX_ANSWER * 4).lines() {
        match serde_json::from_str(&l?)? {
            Said::Progress(p) => progress(p),
            other => last = Some(other),
        }
    }
    Ok(match last {
        Some(Said::Failed(m)) => Err(failed(m)),
        Some(s) => Ok(s),
        None => Err(failed("The download ended without a reason")),
    })
}

impl Images {
    pub fn open(c: Arc<Config>) -> Result<Self> {
        let dir = c.data.join("images");
        make_dir(&dir.join("blobs"), 0o700)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o711))?;
        let incoming = dir.join("incoming");
        make_dir(&incoming, 0o700)?;
        std::os::unix::fs::chown(&incoming, Some(c.fetcher()), Some(c.fetcher()))?;
        let list = match std::fs::read(dir.join("images.json")) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e.into()),
        };
        Ok(Self { c, dir, list: Mutex::new(list), changing: Mutex::default(), now: Mutex::default(), offered: Mutex::default() })
    }

    pub fn pulling(&self) -> Option<Pulling> {
        self.now.lock().unwrap().pulling.clone()
    }

    pub fn list(&self) -> Vec<Kept> {
        self.list.lock().unwrap().clone()
    }

    /// By its checksum, or by its name: then, that of the node before those of other platforms.
    pub fn get(&self, image: &str) -> Result<Kept> {
        let name = parse(image).map(|r| r.to_string()).unwrap_or_default();
        let all = self.list();
        let found = all.iter().find(|i| i.digest == image).or_else(|| all.iter().filter(|i| i.name == name || i.name == image).max_by_key(|i| (i.platform.is_none(), i.pulled)));
        found.cloned().ok_or_else(|| missing(format!("The image {image} is not on this node. Download it first")))
    }

    fn blob(&self, digest: &str) -> PathBuf {
        self.dir.join("blobs").join(digest.trim_start_matches("sha256:"))
    }

    fn save(&self, list: Vec<Kept>) -> Result<()> {
        let mut l = self.list.lock().unwrap();
        write_atomic(&self.dir.join("images.json"), &serde_json::to_vec(&list)?)?;
        *l = list;
        Ok(())
    }

    // ---- Downloading ----

    fn ask(&self, job: Job) -> Result<Said> {
        let turn = {
            let mut n = self.now.lock().unwrap();
            if n.pulling.is_some() {
                return Err(busy("Another image is being downloaded: wait for it or cancel it"));
            }
            n.pulling = Some(Pulling { reference: job.reference.clone().unwrap_or_default(), ..Default::default() });
            Turn(self)
        };
        let mut child = self.begin(&job)?;
        let out = BufReader::new(child.stdout.take().expect("piped"));
        self.now.lock().unwrap().child = Some(child);
        let last = said(out, |p| self.now.lock().unwrap().pulling = Some(p))?;
        let cancelled = self.now.lock().unwrap().cancelled;
        drop(turn);
        if cancelled { Err(busy("The download was cancelled")) } else { last }
    }

    fn begin(&self, job: &Job) -> Result<Child> {
        let who = self.c.fetcher();
        let mut child = Command::new(&self.c.exe).arg("fetch").env_clear().current_dir("/").uid(who).gid(who).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
            .map_err(|e| failed(format!("Downloads run as a user without privileges ({who}), who cannot run {}: {e}. That file and the folders above it must be open to everybody", self.c.exe.display())))?;
        // The password goes this way: arguments can be seen by any user of the node.
        let given = serde_json::to_vec(job)?;
        if let Err(e) = child.stdin.take().expect("piped").write_all(&given) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.into());
        }
        Ok(child)
    }

    pub fn cancel(&self) -> Result<()> {
        let mut n = self.now.lock().unwrap();
        n.cancelled = true;
        match &mut n.child {
            Some(c) => Ok(c.kill()?),
            None => Err(missing("Nothing is being downloaded")),
        }
    }

    /// It is not a download, and takes nobody's turn: the page asks for them while somebody writes the name of an image.
    pub fn systems(&self) -> Result<Vec<System>> {
        let mut offered = self.offered.lock().unwrap();
        if let Some((_, s)) = offered.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(300)) {
            return Ok(s.clone());
        }
        let mut child = self.begin(&self.job(None, None, String::new(), String::new())?)?;
        let last = said(BufReader::new(child.stdout.take().expect("piped")), |_| ());
        let _ = child.kill();
        let _ = child.wait();
        match last?? {
            Said::Systems(s) => {
                *offered = Some((Instant::now(), s.clone()));
                Ok(s)
            }
            _ => Err(failed("The download gave something else")),
        }
    }

    fn job(&self, reference: Option<String>, platform: Option<String>, user: String, password: String) -> Result<Job> {
        let have = std::fs::read_dir(self.dir.join("blobs"))?.flatten().map(|f| format!("sha256:{}", f.file_name().to_string_lossy())).filter(|d| is_digest(d)).collect();
        let free = room(&self.dir)?.0;
        Ok(Job { reference, platform, user, password, plain: self.c.plain.clone(), systems: self.c.systems.clone(), dir: self.dir.join("incoming"), have, room: free.saturating_sub(self.c.reserve) })
    }

    pub fn pull(&self, reference: &str, platform: Option<&str>, user: String, password: String) -> Result<Image> {
        let (reference, wanted) = (parse(reference)?, platform::wanted(platform)?);
        if wanted.is_some() && matches!(reference, Reference::System { .. }) {
            return Err(refused(format!("Systems are only downloaded for {}", platform::own().name)));
        }
        let (reference, platform) = (reference.to_string(), wanted.map(|p| p.name.to_string()));
        let Said::Got { digest, name, system } = self.ask(self.job(Some(reference.clone()), platform.clone(), user, password)?)? else { return Err(failed("The download gave something else")) };
        if !is_digest(&digest) || name.len() > 600 {
            return Err(failed("The download gave something else"));
        }
        let _one = self.changing.lock().unwrap();
        let kept = if system {
            let size = self.adopt(&digest, None)?;
            Kept { digest: digest.clone(), name: reference, kind: Kind::System, pulled: now(), run: Recipe { env: vec!["container=oxhive".into()], command: vec!["/sbin/init".into()], ..Recipe::default() }, platform: None, config: None, layers: vec![(Blob { digest, size }, Pack::Plain)], plain: vec![] }
        } else {
            self.adopt(&digest, Some(MAX_MANIFEST))?;
            let read = |d: &str, most: u64| -> Result<Vec<u8>> {
                let mut data = vec![];
                File::open(self.blob(d))?.take(most).read_to_end(&mut data)?;
                if format!("sha256:{}", hex(&Sha256::digest(&data))) == d { Ok(data) } else { Err(refused("A part of the image is damaged on this node")) }
            };
            let m = Manifest::read(&read(&digest, MAX_MANIFEST)?)?;
            for b in m.layers.iter().map(|(b, _)| b).chain([&m.config]) {
                if self.adopt(&b.digest, None)? != b.size {
                    return Err(refused("A part of the image does not have the size that it declares"));
                }
            }
            let (run, plain) = recipe(&serde_json::from_slice(&read(&m.config.digest, MAX_CONFIG)?)?, wanted.unwrap_or_else(platform::own))?;
            if plain.len() != m.layers.len() {
                return Err(refused("The image does not declare the contents of all its layers"));
            }
            Kept { digest, name: reference, kind: Kind::App, pulled: now(), run, platform, config: Some(m.config), layers: m.layers, plain }
        };
        let mut list = self.list();
        list.retain(|i| i.digest != kept.digest);
        list.push(kept.clone());
        self.save(list)?;
        clean(&self.dir.join("incoming"));
        self.sweep()?;
        Ok(show(kept))
    }

    /// Takes a part from the folder of whoever downloaded it, once checked. Returns its size.
    fn adopt(&self, digest: &str, most: Option<u64>) -> Result<u64> {
        let at = self.blob(digest);
        if let Ok(m) = std::fs::metadata(&at) {
            return Ok(m.len());
        }
        let from = self.dir.join("incoming").join(&digest[7..]);
        let mut f = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&from).map_err(|_| failed("A part of the image was not downloaded"))?;
        let m = f.metadata()?;
        if !m.is_file() || m.nlink() != 1 || most.is_some_and(|x| m.len() > x) {
            return Err(refused("A part of the image is not what was expected"));
        }
        feed(&mut f, m.len(), digest, &mut std::io::sink())?;
        fchown(&f, Some(0), Some(0))?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        keep(&f, &from)?;
        std::fs::rename(from, at)?;
        Ok(m.len())
    }

    pub fn delete(&self, image: &str) -> Result<()> {
        let _one = self.changing.lock().unwrap();
        let gone = self.get(image)?;
        let mut list = self.list();
        list.retain(|i| i.digest != gone.digest);
        self.save(list)?;
        self.sweep()
    }

    /// Deletes the parts that no image has.
    fn sweep(&self) -> Result<()> {
        let list = self.list.lock().unwrap();
        let used: HashSet<&str> = list.iter().flat_map(|i| i.layers.iter().map(|(b, _)| b).chain(&i.config).map(|b| b.digest.as_str()).chain([i.digest.as_str()])).collect();
        for f in std::fs::read_dir(self.dir.join("blobs"))?.flatten() {
            if !used.contains(format!("sha256:{}", f.file_name().to_string_lossy()).as_str()) {
                std::fs::remove_file(f.path())?;
            }
        }
        Ok(())
    }

    // ---- Unpacking ----

    /// Fills the disk mounted at `at`, whose root outside is `owner`.
    pub fn unpack(&self, i: &Kept, at: &Path, owner: u32, disk: u64) -> Result<Unpacked> {
        let mut child = Command::new(&self.c.exe).arg("unpack").env_clear().current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let (mut to, mut out) = (child.stdin.take().expect("piped"), BufReader::new(child.stdout.take().expect("piped")));
        let mut work = || -> Result<()> {
            out.read_exact(&mut [0; 1]).map_err(|_| failed("this node does not allow users of their own to containers"))?;
            map(child.id(), owner)?;
            let system = i.kind == Kind::System;
            let layers = i.layers.iter().enumerate().map(|(n, (b, pack))| Layer { pack: *pack, size: (!system).then_some(b.size), plain: i.plain.get(n).cloned() }).collect();
            let mut line = serde_json::to_vec(&unpack::Job { at: at.into(), kind: i.kind, layers, disk })?;
            line.push(b'\n');
            to.write_all(&line)?;
            for (b, _) in &i.layers {
                let mut f = File::open(self.blob(&b.digest)).map_err(|_| refused("A part of the image is missing on this node. Delete it and download it again"))?;
                if system {
                    self.xz(&mut f, b, &mut to)?;
                } else {
                    feed(&mut f, b.size, &b.digest, &mut to)?;
                }
            }
            Ok(())
        };
        let fed = work();
        drop(to);
        let mut said = String::new();
        let _ = out.take(64 << 10).read_to_string(&mut said);
        wait(&mut child, Duration::from_secs(60))?;
        // If it stopped listening, what it says is the reason.
        let said: std::result::Result<Result<Unpacked>, _> = serde_json::from_str(&said);
        match (fed, said) {
            (Err(e), Ok(Ok(_))) => Err(e),
            (Err(e), _) if e.why != Why::Absent => Err(e),
            (_, Ok(done)) => done,
            (_, Err(_)) => Err(failed("The image could not be unpacked: it asks for more memory than any image needs, or something ended the process")),
        }
    }

    fn xz(&self, f: &mut File, b: &Blob, to: &mut impl Write) -> Result<()> {
        let who = self.c.fetcher();
        let mut xz = command(&self.c, "xz")?.args(["-dc", "--memlimit-decompress=512MiB"]).uid(who).gid(who).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let (mut input, mut out) = (xz.stdin.take().expect("piped"), xz.stdout.take().expect("piped"));
        let (mut f, b) = (f.try_clone()?, b.clone());
        let feeder = std::thread::spawn(move || feed(&mut f, b.size, &b.digest, &mut input));
        let copied = std::io::copy(&mut out, to).map_err(|e| Fault::new(Why::Absent, e.to_string()));
        drop(out);
        let fed = feeder.join().map_err(|_| failed("internal failure"))?;
        let status = wait(&mut xz, Duration::from_secs(10))?;
        copied?;
        fed.map_err(|e| if e.why == Why::Absent { refused("The image is damaged: it cannot be opened") } else { e })?;
        if status.is_some_and(|s| s.success()) { Ok(()) } else { Err(refused("The image is damaged: it cannot be opened")) }
    }
}

pub fn show(k: Kept) -> Image {
    Image { size: k.size(), digest: k.digest, name: k.name, kind: k.kind, pulled: k.pulled, run: k.run, platform: k.platform, boxes: vec![] }
}

/// Waits until the drive has it. If it cannot, nothing is left: the next time the system would say yes without having it.
pub(crate) fn keep(f: &std::fs::File, at: &std::path::Path) -> std::io::Result<()> {
    f.sync_all().inspect_err(|_| drop(std::fs::remove_file(at)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_the_drive_did_not_keep_is_not_used_again() {
        let d = std::env::temp_dir().join(format!("oxhive-box-keep-{}", std::process::id()));
        std::fs::write(&d, "part").unwrap();
        super::keep(&std::fs::File::open(&d).unwrap(), &d).unwrap();
        assert!(d.exists());
        // The system refuses to do this with a pipe, as a drive that fails does with a file.
        let (r, _w) = std::io::pipe().unwrap();
        assert!(super::keep(&std::os::fd::OwnedFd::from(r).into(), &d).is_err() && !d.exists());
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn signals_by_name() {
        assert_eq!(["SIGTERM", "TERM", "15", "SIGQUIT", ""].map(signal), [Some(15), Some(15), Some(15), Some(3), None]);
        assert_eq!(signal("SIGRTMIN+3"), Some(libc::SIGRTMIN() + 3));
        assert_eq!(["0", "99", "RTMIN+99", "FOO"].map(signal), [None; 4]);
    }

    #[test]
    fn what_the_image_says_is_only_a_recipe() {
        let v = json!({ "os": "linux", "architecture": platform::own().architecture, "config": { "Entrypoint": ["/x"], "Cmd": null, "Env": ["A=1"], "User": "www", "Volumes": { "/data": {}, "/proc/x": {}, "../y": {} }, "Privileged": true }, "rootfs": { "diff_ids": ["sha256:1"] } });
        let (r, d) = recipe(&v, platform::own()).unwrap();
        assert_eq!((r.entrypoint, r.volumes, r.user.as_str(), d.len()), (vec!["/x".to_string()], vec!["/data".to_string()], "www", 1));
        assert!(recipe(&json!({ "os": "windows" }), platform::own()).is_err() && recipe(&v, platform::parse("linux/386").unwrap()).unwrap_err().message.contains("not for linux/386"));
        assert!(recipe(&json!({ "config": { "Cmd": ["a\0"] } }), platform::own()).is_err());
    }

    #[test]
    fn images_deleted_at_once_do_not_come_back_nor_take_the_others() {
        let dir = std::env::temp_dir().join(format!("oxhive-images-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("blobs")).unwrap();
        let digest = |n: usize| format!("sha256:{n:064x}");
        let one = |n| Kept { digest: digest(n), name: String::new(), kind: Kind::System, pulled: 0, run: Recipe::default(), platform: None, config: None, layers: vec![], plain: vec![] };
        (0..16).for_each(|n| std::fs::write(dir.join("blobs").join(&digest(n)[7..]), b"x").unwrap());
        let c = Arc::new(Config::new(dir.clone(), dir.clone(), 0, "/".into()));
        let i = Images { c, dir: dir.clone(), list: Mutex::new((0..16).map(one).collect()), changing: Mutex::default(), now: Mutex::default(), offered: Mutex::default() };
        std::thread::scope(|s| (0..8).for_each(|n| _ = s.spawn({ let (i, d) = (&i, digest(n)); move || i.delete(&d).unwrap() })));
        assert_eq!(i.list().into_iter().map(|k| k.digest).collect::<Vec<_>>(), (8..16).map(digest).collect::<Vec<_>>());
        assert_eq!(std::fs::read_dir(dir.join("blobs")).unwrap().count(), 8);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
