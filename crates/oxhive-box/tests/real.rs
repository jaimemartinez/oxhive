//! With real containers. They need root, so they only run when asked for:
//! `sudo cargo test -p oxhive-box --test real -- --ignored --test-threads 1`
//! `real.sh` prepares a computer for them, only if it is one that is thrown away afterwards.
//! `OXHIVE_BOX_RUNTIME` says which runtime, and `OXHIVE_BOX_DIR` where there is room.
#![cfg(target_os = "linux")]

use base64::{Engine, prelude::BASE64_STANDARD};
use oxhive_box::client;
use oxhive_box::proto::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PREFIX: &str = "obt";
const NET: &str = "10.219.0.0";
const FIRST_USER: u32 = 3_000_000_000;

fn sum(b: &[u8]) -> String {
    format!("sha256:{}", Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect::<String>())
}

// ---- A registry ----

#[derive(Default)]
struct Shop {
    things: Mutex<HashMap<String, Vec<u8>>>,
    /// Bytes that are sent before it hangs up.
    cut: AtomicU64,
    sent: AtomicU64,
    asked: Mutex<Vec<String>>,
    /// User and password in base64, if it wants them.
    login: Mutex<Option<String>>,
}

struct Registry(Arc<Shop>, String);

impl Registry {
    fn new() -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        let shop = Arc::new(Shop { cut: AtomicU64::new(u64::MAX), ..Shop::default() });
        let s = shop.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let s = s.clone();
                std::thread::spawn(move || s.serve(c));
            }
        });
        Self(shop, at)
    }

    /// Returns the name to ask for.
    fn image(&self, name: &str, layers: &[Vec<u8>], config: serde_json::Value) -> String {
        let pack = |l: &Vec<u8>| {
            let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            z.write_all(l).unwrap();
            (sum(l), z.finish().unwrap())
        };
        self.packed(name, layers.iter().map(pack).collect(), config)
    }

    /// One name with an image for each architecture.
    #[cfg(target_arch = "x86_64")]
    fn index(&self, name: &str, each: Vec<(&str, Vec<u8>)>, config: serde_json::Value) -> String {
        let list: Vec<_> = each.into_iter().map(|(arch, layer)| {
            let m = self.made(name, arch, vec![(sum(&layer), { let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast()); z.write_all(&layer).unwrap(); z.finish().unwrap() })], config.clone());
            json!({ "mediaType": "application/vnd.oci.image.manifest.v1+json", "digest": sum(&m), "size": m.len(), "platform": { "os": "linux", "architecture": arch } })
        }).collect();
        let index = json!({ "schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json", "manifests": list });
        self.0.things.lock().unwrap().insert(format!("/v2/{name}/manifests/latest"), index.to_string().into_bytes());
        format!("{}/{name}:latest", self.1)
    }

    /// With the checksum that each part says that it has.
    fn packed(&self, name: &str, layers: Vec<(String, Vec<u8>)>, config: serde_json::Value) -> String {
        self.made(name, if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" }, layers, config);
        format!("{}/{name}:latest", self.1)
    }

    /// Returns its manifest.
    fn made(&self, name: &str, arch: &str, layers: Vec<(String, Vec<u8>)>, config: serde_json::Value) -> Vec<u8> {
        let mut c = json!({ "architecture": arch, "os": "linux", "config": config });
        c["rootfs"] = json!({ "type": "layers", "diff_ids": layers.iter().map(|l| &l.0).collect::<Vec<_>>() });
        let c = serde_json::to_vec(&c).unwrap();
        let mut all = self.0.things.lock().unwrap();
        let mut list = vec![];
        for (_, z) in layers {
            list.push(json!({ "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip", "digest": sum(&z), "size": z.len() }));
            all.insert(format!("/v2/{name}/blobs/{}", sum(&z)), z);
        }
        let m = json!({ "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json", "config": { "mediaType": "application/vnd.oci.image.config.v1+json", "digest": sum(&c), "size": c.len() }, "layers": list });
        let m = serde_json::to_vec(&m).unwrap();
        all.insert(format!("/v2/{name}/blobs/{}", sum(&c)), c);
        all.insert(format!("/v2/{name}/manifests/{}", sum(&m)), m.clone());
        all.insert(format!("/v2/{name}/manifests/latest"), m.clone());
        m
    }
}

impl Shop {
    fn serve(&self, c: TcpStream) {
        let mut r = BufReader::new(c.try_clone().unwrap());
        let (mut first, mut range, mut login) = (String::new(), 0, None);
        let _ = r.read_line(&mut first);
        loop {
            let mut l = String::new();
            if r.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" {
                break;
            }
            let low = l.to_ascii_lowercase();
            if let Some(v) = low.strip_prefix("range: bytes=") {
                range = v.trim().trim_end_matches('-').parse().unwrap();
            }
            if low.starts_with("authorization: basic ") {
                login = Some(l[21..].trim().to_string());
            }
        }
        let path = first.split(' ').nth(1).unwrap_or_default().to_string();
        self.asked.lock().unwrap().push(path.clone());
        let mut c = c;
        let want = self.login.lock().unwrap().clone();
        if want.is_some() && want != login {
            let _ = write!(c, "HTTP/1.1 401 No\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let Some(body) = self.things.lock().unwrap().get(&path).cloned() else {
            let _ = write!(c, "HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        };
        let kind = if path.contains("/manifests/") { "application/vnd.oci.image.manifest.v1+json" } else { "application/octet-stream" };
        let extra = if range > 0 { format!("Content-Range: bytes {range}-{}/{}\r\n", body.len() - 1, body.len()) } else { String::new() };
        let _ = write!(c, "HTTP/1.1 {} OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n", if range > 0 { 206 } else { 200 }, body.len() - range);
        for piece in body[range..].chunks(16 << 10) {
            let left = self.cut.load(Ordering::SeqCst);
            if left < piece.len() as u64 {
                return;
            }
            if left != u64::MAX {
                self.cut.fetch_sub(piece.len() as u64, Ordering::SeqCst);
            }
            if c.write_all(piece).is_err() {
                return;
            }
            self.sent.fetch_add(piece.len() as u64, Ordering::SeqCst);
        }
    }
}

// ---- Layers ----

struct Layer(tar::Builder<Vec<u8>>);

impl Layer {
    fn new() -> Self {
        Self(tar::Builder::new(vec![]))
    }

    fn add(&mut self, kind: tar::EntryType, path: &str, link: &str, mode: u32, data: &[u8]) -> &mut Self {
        let mut h = tar::Header::new_ustar();
        // As it is: the ones of the attacks are not what the library lets through.
        h.as_ustar_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
        h.as_ustar_mut().unwrap().linkname[..link.len()].copy_from_slice(link.as_bytes());
        h.set_entry_type(kind);
        h.set_mode(mode);
        h.set_uid(0);
        h.set_gid(0);
        h.set_size(data.len() as u64);
        if kind.is_block_special() || kind.is_character_special() {
            h.set_device_major(8).unwrap();
            h.set_device_minor(0).unwrap();
        }
        h.set_cksum();
        self.0.append(&h, data).unwrap();
        self
    }

    fn dir(&mut self, p: &str) -> &mut Self {
        self.add(tar::EntryType::Directory, p, "", 0o755, b"")
    }

    fn file(&mut self, p: &str, mode: u32, data: &[u8]) -> &mut Self {
        self.add(tar::EntryType::Regular, p, "", mode, data)
    }

    fn done(&mut self) -> Vec<u8> {
        std::mem::replace(&mut self.0, tar::Builder::new(vec![])).into_inner().unwrap()
    }
}

/// A shell and the usual programs.
fn base() -> Vec<u8> {
    let mut l = Layer::new();
    for d in ["bin", "etc", "tmp", "root", "proc", "sys", "dev", "data"] {
        l.dir(d);
    }
    let bb = std::fs::read("/usr/bin/busybox").expect("these tests need busybox-static");
    l.file("bin/busybox", 0o4755, &bb);
    for t in "sh cat ls id mount umount mknod dd sleep echo touch ip ping wget nc chmod kill ps head tail grep stat ln mkdir rm true sync hostname unshare nslookup chroot httpd test".split(' ') {
        l.add(tar::EntryType::Symlink, &format!("bin/{t}"), "busybox", 0o777, b"");
    }
    l.file("etc/passwd", 0o644, b"root:x:0:0::/root:/bin/sh\nweb:x:1000:1000::/data:/bin/sh\n").file("etc/group", 0o644, b"root:x:0:\nweb:x:1000:\n");
    l.done()
}

// ---- The module ----

struct Lab {
    dir: PathBuf,
    run: PathBuf,
    shop: Registry,
    serve: Child,
    image: String,
}

impl Lab {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base_dir = std::env::var_os("OXHIVE_BOX_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base_dir.join(format!("obt-{}-{n}", std::process::id()));
        let run = PathBuf::from(format!("/run/obt-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shop = Registry::new();
        let serve = Self::launch(&dir, &run, &shop.1, 200);
        let mut lab = Self { dir, run, shop, serve, image: String::new() };
        lab.wait_ready();
        let name = lab.shop.image("base", &[base()], json!({ "Cmd": ["/bin/sleep", "100000"], "Env": ["FROM_IMAGE=yes"] }));
        lab.image = lab.pull(&name).unwrap().digest;
        lab
    }

    fn command(dir: &std::path::Path, run: &std::path::Path, shop: &str, reserve: u64) -> Command {
        let runtime = std::env::var("OXHIVE_BOX_RUNTIME").unwrap_or("runc".into());
        // Where a user without privileges reaches it, because one downloads the images with it.
        let mut c = Command::new(std::env::var("OXHIVE_BOX_PROGRAM").unwrap_or(env!("CARGO_BIN_EXE_oxhive-box").into()));
        c.arg("--data").arg(dir.join("data")).arg("--run-dir").arg(run).args(["--vm-user", "0", "--prefix", PREFIX, "--network", NET, "--runtime", &runtime, "--plain-registry", shop]);
        c.args(["--first-user", &FIRST_USER.to_string(), "--reserve-mib", &reserve.to_string()]);
        // Only the images of the world need the true one: that of a test, if it has one, is in its folder.
        if let Ok(at) = std::fs::read_to_string(dir.join("systems")) {
            c.args(["--systems", &format!("http://{at}/"), "--plain-registry", &at]);
        }
        c
    }

    fn launch(dir: &std::path::Path, run: &std::path::Path, shop: &str, reserve: u64) -> Child {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("serve.log")).unwrap();
        Self::command(dir, run, shop, reserve).arg("serve").stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap()
    }

    fn wait_ready(&self) {
        until("the module answers", || self.ask::<Status>(&Ask::Status {}).is_ok());
    }

    fn die(&mut self) {
        self.serve.kill().unwrap();
        self.serve.wait().unwrap();
    }

    fn again(&mut self, reserve: u64) {
        let _ = self.serve.kill();
        let _ = self.serve.wait();
        self.serve = Self::launch(&self.dir, &self.run, &self.shop.1, reserve);
        self.wait_ready();
    }

    fn ask<T: serde::de::DeserializeOwned>(&self, a: &Ask) -> Result<T> {
        client::ask(&self.run.join("vm.sock"), a, Duration::from_secs(300))
    }

    fn pull(&self, name: &str) -> Result<Image> {
        self.ask(&Ask::Pull { reference: name.into(), user: String::new(), password: String::new(), platform: None })
    }

    fn settings(&self, name: &str) -> Settings {
        serde_json::from_value(json!({ "name": name, "cpu": 100, "memory_mib": 128, "disk_gib": 1, "tasks": 100 })).unwrap()
    }

    fn create(&self, s: Settings) -> u32 {
        self.ask(&Ask::Create { settings: s, image: self.image.clone() }).unwrap()
    }

    fn start(&self, id: u32) -> Result<()> {
        self.ask(&Ask::Start { id, wires: vec![], apart: false })
    }

    fn stop(&self, id: u32) -> Result<()> {
        self.ask(&Ask::Stop { id, seconds: 0 })
    }

    fn look(&self, id: u32) -> View {
        self.ask(&Ask::Look { id }).unwrap()
    }

    fn started(&self, name: &str) -> u32 {
        let id = self.create(self.settings(name));
        self.start(id).unwrap();
        id
    }

    fn log(&self, id: u32) -> String {
        let p: Piece = self.ask(&Ask::Logs { id, after: None }).unwrap();
        String::from_utf8_lossy(&BASE64_STANDARD.decode(p.data).unwrap()).into_owned()
    }

    /// The numbers that `count` wrote, from the last part of its log.
    fn counted(&self, id: u32) -> Vec<u64> {
        let log = self.log(id);
        let mut lines: Vec<&str> = log.split('\n').collect();
        // The first and the last may be cut.
        lines.pop();
        lines.iter().skip(1).filter_map(|l| l.strip_prefix("n ")?.trim().parse().ok()).collect()
    }

    fn kill_keeper(&self, id: u32) -> u32 {
        let pid = pid_of(&self.run, id, "keeper.json");
        assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
        pid
    }

    /// Another process stays with it, and it is alive.
    fn kept_by_another(&self, id: u32, than: u32) -> bool {
        let file = self.run.join("b").join(id.to_string()).join("keeper.json");
        let now = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["pid"].as_u64());
        now.is_some_and(|p| p != u64::from(than) && std::path::Path::new(&format!("/proc/{p}")).exists())
    }

    /// What a command says inside, through a terminal of the page.
    fn sh(&self, id: u32, line: &str) -> String {
        let term: String = self.ask(&Ask::TermOpen { id, rows: 40, cols: 900 }).unwrap();
        let line = format!("stty -echo 2>/dev/null; echo BEG''IN; {line}; echo EN''D=$?\n");
        self.ask::<()>(&Ask::TermWrite { id, term: term.clone(), data: BASE64_STANDARD.encode(line) }).unwrap();
        let (mut out, mut at, since) = (String::new(), 0, Instant::now());
        while !out.contains("END=") {
            assert!(since.elapsed() < Duration::from_secs(90), "no end: {out}");
            let p: Piece = self.ask(&Ask::TermRead { id, term: term.clone(), at }).unwrap();
            at = p.next;
            out += &String::from_utf8_lossy(&BASE64_STANDARD.decode(p.data).unwrap());
            assert!(!p.ended || out.contains("END="), "the terminal ended: {out}");
        }
        let _ = self.ask::<()>(&Ask::TermClose { id, term });
        let out = out.split("BEGIN").last().unwrap().replace('\r', "");
        out.trim().to_string()
    }

    fn fails(&self, id: u32, line: &str) {
        let out = self.sh(id, line);
        assert!(!out.contains("END=0"), "this should not work: {line}\n{out}");
    }

    /// Writes in that folder until nothing more fits, and makes sure that this is why it ended.
    fn fill(&self, id: u32, folder: &str) {
        let out = self.sh(id, &format!("dd if=/dev/zero of={folder}/big bs=1M"));
        assert!(out.contains("No space left") && !out.contains("END=0"), "it did not end because it was full: {out}");
        // What was kept for a moment while it was written, to the last piece.
        self.works(id, &format!("until sync; [ $(stat -f -c %a {folder}) = 0 ]; do dd if=/dev/zero bs=4k >> {folder}/rest 2>/dev/null; done; true"));
        self.fails(id, &format!("echo more > {folder}/more && sync && test -s {folder}/more"));
        assert_eq!(self.usage(id).short, Some(0), "none of its programs is ended for writing");
        self.works(id, &format!("rm -f {folder}/more"));
    }

    fn works(&self, id: u32, line: &str) -> String {
        let out = self.sh(id, line);
        assert!(out.contains("END=0"), "this should work: {line}\n{out}");
        out.split("END=").next().unwrap().trim().to_string()
    }

    fn usage(&self, id: u32) -> Usage {
        self.ask::<Uses>(&Ask::Use {}).unwrap().remove(&id).unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Everything that is needed to understand it somewhere else: afterwards there is nothing left.
            eprintln!("--- log of the module\n{}", std::fs::read_to_string(self.dir.join("serve.log")).unwrap_or_default());
            for v in client::ask::<Vec<View>>(&self.run.join("vm.sock"), &Ask::List {}, Duration::from_secs(10)).unwrap_or_default() {
                eprintln!("--- container {} {:?} {:?} {:?}", v.id, v.settings.name, v.state, v.ended);
                let log = std::fs::read(self.dir.join(format!("data/boxes/{}/log", v.id))).unwrap_or_default();
                eprintln!("{}", String::from_utf8_lossy(&log[log.len().saturating_sub(4000)..]));
            }
            for (cmd, args) in [
                ("systemd-cgls", &["--no-pager", "--full", "/obtbox.slice"][..]), ("ps", &["-eo", "pid,ppid,uid,stat,etimes,wchan:20,args", "--forest"]), ("nft", &["list", "ruleset"]), ("ip", &["-br", "addr"]), ("ss", &["-ltnp"]),
                ("dmsetup", &["table"]), ("losetup", &["-l"]), ("df", &["-h"]), ("dmesg", &["--ctime"]), ("journalctl", &["-n", "60", "--no-pager"]),
            ] {
                let text = Command::new(cmd).args(args).output().map(|o| String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()).unwrap_or_else(|e| e.to_string());
                let last: Vec<&str> = text.lines().collect();
                eprintln!("--- {cmd} {}\n{}", args.join(" "), last[last.len().saturating_sub(120)..].join("\n"));
            }
        }
        let _ = self.serve.kill();
        let _ = self.serve.wait();
        let done = Self::command(&self.dir, &self.run, &self.shop.1, 1).arg("stop-all").status();
        let left = leftovers();
        // Only what this test made.
        let _ = std::fs::remove_dir_all(&self.run);
        let _ = std::fs::remove_dir_all(&self.dir);
        if !std::thread::panicking() {
            assert!(done.unwrap().success());
            assert_eq!(left, "", "something was left in the kernel");
        }
    }
}

fn out(cmd: &str, args: &[&str]) -> String {
    let o = Command::new(cmd).args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn leftovers() -> String {
    let has = |what: &str, text: String, find: &str| text.lines().filter(|l| l.contains(find)).map(|l| format!("{what}: {l}\n")).collect::<String>();
    has("dm", out("dmsetup", &["ls"]), "obt") + &has("mount", std::fs::read_to_string("/proc/mounts").unwrap(), "/obt-") + &has("loop", out("losetup", &["-l", "-n", "-O", "BACK-FILE"]), "/obt-") + &has("nft", out("nft", &["list", "tables"]), "obt") + &has("link", out("ip", &["-o", "link"]), "obt-")
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let since = Instant::now();
    while !f() {
        assert!(since.elapsed() < Duration::from_secs(60), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn pid_of(run: &std::path::Path, id: u32, file: &str) -> u32 {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(run.join("b").join(id.to_string()).join(file)).unwrap()).unwrap();
    v["pid"].as_u64().unwrap() as u32
}

// ---- Tests ----

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn a_container_lives_and_tells_what_it_does() {
    let lab = Lab::new();
    let mut s = lab.settings("one");
    s.command = vec!["/bin/sh".into(), "-c".into(), "echo hello $FROM_IMAGE $MINE; echo reopened >/dev/stderr; echo oops >&2; sleep 1000".into()];
    s.env = serde_json::from_value(json!([{ "name": "MINE", "value": "very-secret", "secret": true }])).unwrap();
    let id = lab.create(s);
    assert_eq!(lab.look(id).state, State::Stopped);
    let since = Instant::now();
    lab.start(id).unwrap();
    println!("start: {:?}", since.elapsed());
    until("its output", || lab.log(id).contains("oops"));
    assert!(lab.log(id).contains("hello yes very-secret"));
    assert!(lab.log(id).contains("reopened"), "images link their log to /dev/stderr: {}", lab.log(id));
    // The secret is not in what is told, nor in the list of processes, nor in our log.
    let v = lab.look(id);
    assert_eq!((v.state, v.settings.env[0].value.clone()), (State::Running, None));
    assert!(!serde_json::to_string(&lab.ask::<Vec<View>>(&Ask::List {}).unwrap()).unwrap().contains("very-secret"));
    let mut lines = String::new();
    for p in std::fs::read_dir("/proc").unwrap().flatten() {
        lines += &String::from_utf8_lossy(&std::fs::read(p.path().join("cmdline")).unwrap_or_default());
    }
    assert!(!lines.contains("very-secret"));
    assert!(!std::fs::read_to_string(lab.dir.join("serve.log")).unwrap().contains("very-secret"));
    assert_eq!(lab.works(id, "hostname"), "one");
    let u = lab.usage(id);
    assert!(u.memory > 0 && u.tasks >= 1 && u.disk.1 > 500 << 20, "{u:?}");
    assert!(u.volumes.is_some_and(|v| v.is_empty()), "it has none");
    let since = Instant::now();
    lab.ask::<()>(&Ask::Stop { id, seconds: 2 }).unwrap();
    println!("stop: {:?}", since.elapsed());
    let e = lab.look(id).ended.unwrap();
    assert!(e.asked, "{e:?}");
    lab.start(id).unwrap();
    lab.stop(id).unwrap();
    lab.ask::<()>(&Ask::Delete { id }).unwrap();
    assert!(lab.ask::<View>(&Ask::Look { id }).is_err());

    // One that ends by itself says how.
    let mut s = lab.settings("two");
    s.command = vec!["/bin/sh".into(), "-c".into(), "echo bye; exit 7".into()];
    let id = lab.create(s);
    lab.start(id).unwrap();
    until("it ends", || lab.look(id).state == State::Stopped);
    let e = lab.look(id).ended.unwrap();
    assert_eq!((e.code, e.asked), (Some(7), false));
    assert!(lab.log(id).contains("bye"));
    // And one that cannot start says why.
    let mut s = lab.settings("three");
    s.command = vec!["/bin/nothing".into()];
    let id = lab.create(s);
    let e = lab.start(id).unwrap_err();
    assert!(e.message.contains("/bin/nothing"), "{e}");
    assert_eq!(lab.look(id).state, State::Stopped);
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn nothing_gets_out() {
    let lab = Lab::new();
    let id = lab.started("prison");
    let other = lab.started("other");
    // Root inside is nobody outside.
    let pid = pid_of(&lab.run, id, "made.json");
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let uid: u32 = status.lines().find_map(|l| l.strip_prefix("Uid:")).unwrap().split_whitespace().next().unwrap().parse().unwrap();
    assert!(uid >= FIRST_USER, "{uid}");
    let two = std::fs::read_to_string(format!("/proc/{}/uid_map", pid_of(&lab.run, other, "made.json"))).unwrap();
    assert_ne!(std::fs::read_to_string(format!("/proc/{pid}/uid_map")).unwrap(), two, "each one has its own users");
    // It has the setuid bit in the image, and that gives nothing.
    assert!(status.lines().any(|l| l == "NoNewPrivs:\t1") && status.lines().any(|l| l == "Seccomp:\t2"), "{status}");

    // Of what belongs to the node, it is only opened for writing: if this failed, nothing would be changed.
    for attack in [
        "mount -t tmpfs none /tmp",
        "mount -t proc none /tmp",
        "mount -o remount,rw /proc/sys",
        "mount -o bind /proc /tmp",
        "umount /proc/kcore",
        "umount /sys",
        "mknod /tmp/sda b 8 0",
        "mknod /tmp/mem c 1 1",
        "true >> /proc/sys/kernel/panic",
        "true >> /proc/sys/vm/drop_caches",
        "true >> /proc/sys/net/ipv4/ip_forward",
        "true >> /sys/fs/cgroup/memory.max",
        "true >> /sys/kernel/uevent_helper",
        "test -s /proc/kcore",
        "test -s /proc/keys",
        "test -s /proc/timer_list",
        "ls /sys/firmware | grep .",
        "unshare -U /bin/true",
        "unshare -m /bin/true",
        "unshare -n /bin/true",
        "ip link add x type dummy",
        "ip addr add 10.0.0.1/8 dev lo",
        "ls /dev | grep -E 'sd|loop|dm-|kmsg|mem|kvm'",
        "ls /proc/1/root/run/oxhive-box",
        "hostname hacked",
        "chroot /proc/1/root/../../.. /bin/ls /run/systemd",
    ] {
        lab.fails(id, attack);
    }
    // What is covered swallows everything.
    for covered in ["/proc/sysrq-trigger", "/proc/sys/kernel/core_pattern", "/proc/kcore"] {
        assert_eq!(lab.works(id, &format!("stat -c %t:%T {covered}")), "1:3", "{covered}");
    }
    // It sees only its own processes.
    let ps = lab.works(id, "ls /proc | grep -c '^[0-9]'");
    assert!(ps.parse::<u32>().unwrap() < 8, "{ps}");
    // Not even who runs it is reachable by its files.
    for p in ["data/boxes", "data/volumes", "data/images"] {
        let o = Command::new("setpriv").args(["--reuid", &uid.to_string(), "--regid", &uid.to_string(), "--clear-groups", "ls"]).arg(lab.dir.join(p)).output().unwrap();
        assert!(!o.status.success(), "{p}");
    }
    let socket = lab.run.join("vm.sock");
    let o = Command::new("setpriv").args(["--reuid", &uid.to_string(), "--regid", &uid.to_string(), "--clear-groups", "/usr/bin/busybox", "nc", "-w", "2"]).arg(format!("local:{}", socket.display())).stdin(Stdio::null()).output().unwrap();
    assert!(o.stdout.is_empty());
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn limits_hold() {
    let lab = Lab::new();
    let id = lab.started("greedy");
    let calm = lab.started("calm");
    // Processes.
    let since = Instant::now();
    // In another shell: one that cannot make a process leaves what it was doing.
    lab.sh(id, "sh -c 'i=0; while [ $i -lt 400 ]; do sleep 20 & i=$((i+1)); done' 2>/dev/null; sh -c 'f() { f | f & }; f' 2>/dev/null; echo");
    std::thread::sleep(Duration::from_secs(2));
    let u = lab.usage(id);
    assert!(u.tasks <= 100, "{u:?}");
    println!("fork bomb: {} tasks, {:?}", u.tasks, since.elapsed());
    assert_eq!(lab.works(calm, "echo fine"), "fine");
    lab.stop(id).unwrap();

    // Memory: what goes over ends, and the rest of the node does not notice.
    let mut s = lab.look(id).settings;
    s.command = vec!["/bin/sh".into(), "-c".into(), "echo go; exec tail /dev/zero".into()];
    lab.ask::<()>(&Ask::Update { id, settings: s.clone() }).unwrap();
    lab.start(id).unwrap();
    until("the kernel ends it", || lab.look(id).state == State::Stopped);
    let e = lab.look(id).ended.unwrap();
    assert!(e.signal == Some(9) && e.out_of_memory, "{e:?}");

    // Also through a file in memory.
    s.command = vec![];
    lab.ask::<()>(&Ask::Update { id, settings: s.clone() }).unwrap();
    lab.start(id).unwrap();
    lab.sh(id, "dd if=/dev/zero of=/dev/shm/x bs=1M count=1000");
    assert!(lab.usage(id).memory <= 128 << 20);

    // Disk.
    lab.fill(id, "/data");
    assert_eq!(lab.works(calm, "echo x > /data/y && cat /data/y"), "x");
    lab.works(id, "rm -f /data/big /data/rest");

    // One of its programs is ended, and it goes on: that is told too.
    lab.sh(id, "tail /dev/zero");
    let (u, v) = (lab.usage(id), lab.look(id));
    assert!(u.short >= Some(1) && v.state == State::Running, "{u:?} {v:?}");

    // Processor: 50 % for two that want it all.
    s.cpu = 50;
    lab.ask::<()>(&Ask::Update { id, settings: s }).unwrap();
    assert!(!lab.look(id).pending);
    lab.sh(id, "(while :; do :; done) & (while :; do :; done) & sleep 1");
    let (a, t) = (lab.usage(id).cpu, Instant::now());
    std::thread::sleep(Duration::from_secs(5));
    let share = (lab.usage(id).cpu - a) as f64 / t.elapsed().as_micros() as f64;
    println!("processor: {:.1} % with a limit of 50 %", share * 100.0);
    assert!(share < 0.56, "{share}");

    // Open files.
    assert_eq!(lab.works(calm, "ulimit -n"), "65536");
}

/// With little memory, one that writes fast waits for the drive. Before, the kernel ended it: see tests/writing.sh.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn writing_fast_ends_nobody() {
    let lab = Lab::new();
    let mut s = lab.settings("writer");
    s.disk_gib = 2;
    for n in ["one", "two", "three"] {
        lab.ask::<()>(&Ask::VolumeCreate { name: n.into(), size_gib: 1 }).unwrap();
        s.mounts.push(Mount { volume: n.into(), path: format!("/{n}"), read_only: false });
    }
    let id = lab.create(s.clone());
    lab.start(id).unwrap();
    // What waits is a part of the memory of the container: that of the node by the share of the device, a quarter at most.
    let held = || {
        let d = std::fs::metadata(format!("/dev/mapper/{PREFIX}-{id}")).unwrap();
        let d = std::os::unix::fs::MetadataExt::rdev(&d);
        let at = format!("/sys/class/bdi/{}:{}", rustix::fs::major(d), rustix::fs::minor(d));
        let read = |f: String| std::fs::read_to_string(f).unwrap().trim().parse::<u64>().unwrap();
        assert_eq!(read(format!("{at}/strict_limit")), 1);
        let (share, node) = (read(format!("{at}/max_ratio")), read("/proc/sys/vm/dirty_ratio".into()));
        assert!(share > 0 && share * node <= 2500, "{share} % of {node} % of its memory may wait");
    };
    let write = |what: &str, line: &str| {
        let since = Instant::now();
        lab.works(id, line);
        println!("{what}: {:.1?}", since.elapsed());
        assert_eq!((lab.usage(id).short, lab.look(id).state), (Some(0), State::Running), "{what}: none of its programs is ended");
    };
    // What makes it possible: none of its disks goes through the memory once more.
    let status: Status = lab.ask(&Ask::Status {}).unwrap();
    assert_eq!(status.warnings.iter().filter(|w| w.contains("directly")).count(), 0, "{:?}", status.warnings);
    let loops = Command::new("losetup").args(["-l", "-n", "-O", "DIO,BACK-FILE"]).output().unwrap();
    let mine: Vec<_> = String::from_utf8(loops.stdout).unwrap().lines().filter(|l| l.contains(lab.dir.to_str().unwrap())).map(|l| l.trim().to_string()).collect();
    assert!(mine.len() == 4 && mine.iter().all(|l| l.starts_with('1')), "{mine:?}");
    let one = "dd if=/dev/zero of=/big bs=1M count=1024 conv=fsync && [ $(stat -c %s /big) = 1073741824 ]";
    held();
    write("128 MiB, 1 GiB in its disk", one);
    let all = "for d in one two three; do dd if=/dev/zero of=/$d/big bs=1M count=600 conv=fsync & done; dd if=/dev/zero of=/big bs=1M count=600 conv=fsync; wait; \
        for f in /big /one/big /two/big /three/big; do [ $(stat -c %s $f) = 629145600 ] || exit 1; done";
    write("128 MiB, 600 MiB in each of its four disks at once", &format!("sh -c '{all}'"));
    // The memory is changed while it runs, and so is this.
    s.memory_mib = 64;
    lab.ask::<()>(&Ask::Update { id, settings: s.clone() }).unwrap();
    held();
    write("64 MiB, 1 GiB in its disk", one);
    // The least that one can have.
    s.memory_mib = 16;
    lab.ask::<()>(&Ask::Update { id, settings: s.clone() }).unwrap();
    write("16 MiB, 256 MiB in its disk", "dd if=/dev/zero of=/big bs=1M count=256 conv=fsync && [ $(stat -c %s /big) = 268435456 ]");
    s.memory_mib = 512;
    lab.ask::<()>(&Ask::Update { id, settings: s }).unwrap();
    held();
    write("512 MiB, 1 GiB in its disk", one);
}

fn count(pause: &str) -> Vec<String> {
    ["/bin/sh".into(), "-c".into(), format!("trap 'echo bye; exit 7' TERM; i=0; while :; do echo n $i; i=$((i+1)); {pause} done")].into()
}

/// How much processor it has used, in microseconds: one that waits to write uses none.
fn worked(id: u32) -> u64 {
    let f = format!("/sys/fs/cgroup/{PREFIX}box.slice/{PREFIX}-{id}.scope/cpu.stat");
    std::fs::read_to_string(&f).unwrap_or_else(|e| panic!("{f}: {e}")).lines().find_map(|l| l.strip_prefix("usage_usec ")?.parse().ok()).unwrap()
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn another_one_stays_with_a_container_whose_own_ended_alone() {
    let mut lab = Lab::new();
    for (name, pause) in [("little", "sleep 0.1;"), ("much", "")] {
        let mut s = lab.settings(name);
        s.command = count(pause);
        let id = lab.create(s);
        lab.start(id).unwrap();
        until("it writes", || lab.counted(id).len() > 10);
        let (pid, before) = (pid_of(&lab.run, id, "made.json"), lab.look(id));
        assert_eq!(before.replaced, None);

        // With the service there.
        let since = Instant::now();
        let first = lab.counted(id).last().copied().unwrap();
        let old = lab.kill_keeper(id);
        until("another one stays with it", || lab.kept_by_another(id, old));
        println!("{name}: another one after {:.1?}", since.elapsed());
        assert!(since.elapsed() < Duration::from_secs(10));
        until("it goes on writing", || lab.counted(id).last().is_some_and(|n| *n > first + 20));
        if name == "little" {
            // Nothing is missing around that moment but what the process had in its hands.
            let all = lab.counted(id);
            let gone: u64 = all.windows(2).map(|w| w[1] - w[0] - 1).sum();
            assert!(gone <= 1, "{gone} are missing: {all:?}");
        }
        until("the page is told", || lab.look(id).replaced.is_some_and(|r| r.missing.is_none() && !r.console_lost && r.at > 0));
        let v = lab.look(id);
        assert_eq!((v.state, v.started, pid_of(&lab.run, id, "made.json")), (State::Running, before.started, pid), "the container is the same");

        // With the service closed: one that writes much waits, and goes on when it is back.
        lab.die();
        let old = lab.kill_keeper(id);
        std::thread::sleep(Duration::from_secs(2));
        let used = worked(id);
        std::thread::sleep(Duration::from_secs(2));
        let used = worked(id) - used;
        println!("{name}: {used} us of processor in 2 s without anybody");
        if name == "much" {
            assert!(used < 50_000, "it should wait with its pipe full: {used}");
        }
        assert!(std::path::Path::new(&format!("/proc/{pid}")).exists());
        lab.again(200);
        until("another one stays with it after that", || lab.kept_by_another(id, old));
        let first = lab.counted(id).last().copied().unwrap();
        until("it goes on writing after that", || lab.counted(id).last().is_some_and(|n| *n > first + 20));
        assert!(lab.look(id).replaced.is_some_and(|r| r.missing.is_none()));

        // Its pipe cannot be taken: that is told, and it is put right when it can.
        let pipe = lab.run.join("b").join(id.to_string()).join("out");
        std::fs::rename(&pipe, pipe.with_extension("aside")).unwrap();
        lab.kill_keeper(id);
        until("it is told that there is nobody", || lab.look(id).replaced.is_some_and(|r| r.missing.is_some()));
        println!("{name}: {:?}", lab.look(id).replaced);
        assert_eq!(lab.look(id).state, State::Running);
        std::fs::rename(pipe.with_extension("aside"), &pipe).unwrap();
        until("there is somebody again", || lab.look(id).replaced.is_some_and(|r| r.missing.is_none()));
        let first = lab.counted(id).last().copied().unwrap();
        until("it writes again", || lab.counted(id).last().is_some_and(|n| *n > first + 20));

        // What it says last is kept, and how it ended is not made up.
        lab.ask::<()>(&Ask::Stop { id, seconds: 20 }).unwrap();
        let v = lab.look(id);
        let e = v.ended.unwrap();
        assert_eq!((v.state, v.replaced, e.code, e.signal, e.asked), (State::Stopped, None, None, None, true));
        assert!(lab.log(id).trim_end().ends_with("bye"), "{:?}", lab.log(id).lines().last());
        // The next time it is as any other.
        lab.start(id).unwrap();
        assert_eq!(lab.look(id).replaced, None);
        lab.stop(id).unwrap();
    }
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn it_outlives_our_death_at_any_moment() {
    let mut lab = Lab::new();
    let mut s = lab.settings("steady");
    s.command = vec!["/bin/sh".into(), "-c".into(), "i=0; while :; do echo tick $i; i=$((i+1)); sleep 0.2; done".into()];
    let id = lab.create(s);
    lab.start(id).unwrap();
    let pid = pid_of(&lab.run, id, "made.json");
    lab.die();
    std::thread::sleep(Duration::from_secs(1));
    assert!(std::path::Path::new(&format!("/proc/{pid}")).exists());
    lab.again(200);
    let v = lab.look(id);
    assert_eq!((v.state, pid_of(&lab.run, id, "made.json")), (State::Running, pid));
    assert_eq!(lab.works(id, "echo still"), "still");
    // The process that stays with it dies: another one takes its place and its output goes on.
    let keeper = pid_of(&lab.run, id, "keeper.json");
    assert!(Command::new("kill").args(["-9", &keeper.to_string()]).status().unwrap().success());
    lab.again(200);
    let before = lab.log(id).len();
    until("its output goes on", || lab.log(id).len() > before);
    // It ends while nobody looks, and it is known afterwards.
    lab.die();
    assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    lab.again(200);
    assert_eq!(lab.look(id).state, State::Stopped);
    assert!(!lab.look(id).ended.unwrap().asked);

    // Killed at many points of a start, of a stop and of a creation: it is always one thing or the other.
    let (mut on, mut off) = (0, 0);
    let whole = Instant::now();
    lab.start(id).unwrap();
    let whole = whole.elapsed().as_millis() as u64;
    lab.stop(id).unwrap();
    for ms in (0..=12).map(|n| 5 + whole * n / 10) {
        let socket = lab.run.join("vm.sock");
        let t = std::thread::spawn(move || client::ask::<()>(&socket, &Ask::Start { id, wires: vec![], apart: false }, Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(ms));
        lab.die();
        let _ = t.join();
        lab.again(200);
        match lab.look(id).state {
            State::Running => {
                on += 1;
                assert_eq!(lab.works(id, "echo ok"), "ok");
                let socket = lab.run.join("vm.sock");
                let t = std::thread::spawn(move || client::ask::<()>(&socket, &Ask::Stop { id, seconds: 0 }, Duration::from_secs(60)));
                std::thread::sleep(Duration::from_millis(ms / 3));
                lab.die();
                let _ = t.join();
                lab.again(200);
                if lab.look(id).state == State::Running {
                    lab.stop(id).unwrap();
                }
            }
            _ => off += 1,
        }
    }
    println!("killed during 13 starts of {whole} ms: {on} were running, {off} were not");
    let number = lab.ask::<Vec<View>>(&Ask::List {}).unwrap().len();
    let mut kept = 0;
    for ms in [10, 60, 150, 300, 500, 900] {
        let (socket, s, image) = (lab.run.join("vm.sock"), lab.settings(&format!("half{ms}")), lab.image.clone());
        let t = std::thread::spawn(move || client::ask::<u32>(&socket, &Ask::Create { settings: s, image }, Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(ms));
        lab.die();
        let done = t.join().unwrap().is_ok();
        lab.again(200);
        kept += usize::from(done);
        let now = lab.ask::<Vec<View>>(&Ask::List {}).unwrap().len();
        assert!(now >= number + kept, "one that was created is lost");
        kept = now - number;
        let half: Vec<_> = std::fs::read_dir(lab.dir.join("data/boxes")).unwrap().flatten().map(|f| f.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
        assert!(half.is_empty(), "left halfway after {ms} ms: {half:?}");
    }
    if lab.look(id).state == State::Stopped {
        lab.start(id).unwrap();
    }

    // Something halfway with the number of one that lives is nothing to it, and the one whose record
    // cannot be read keeps its number and its disk.
    let lost = lab.create(lab.settings("lost"));
    let boxes = lab.dir.join("data/boxes");
    lab.die();
    for name in [format!(".gone-{id}"), format!(".new-{id}")] {
        std::fs::create_dir(boxes.join(&name)).unwrap();
        std::fs::write(boxes.join(name).join("disk.img"), "x").unwrap();
    }
    std::fs::write(boxes.join(lost.to_string()).join("box.json"), "nothing").unwrap();
    std::fs::remove_file(lab.dir.join("data/last")).unwrap();
    lab.again(200);
    assert_eq!((lab.look(id).state, lab.works(id, "echo same")), (State::Running, "same".into()));
    assert!(lab.create(lab.settings("next")) > lost);
    assert!(std::fs::metadata(boxes.join(lost.to_string()).join("disk.img")).unwrap().len() > 1 << 20);
    assert!(!boxes.join(format!(".gone-{id}")).exists());

    // Something is mounted where its disk was, held by somebody else: it fails, and all is still there.
    lab.stop(id).unwrap();
    let (kept, door) = (lab.dir.join("kept"), lab.run.join("c").join(id.to_string()).join("rootfs"));
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::create_dir_all(&door).unwrap();
    std::fs::write(kept.join("precious"), "x").unwrap();
    assert_eq!(out("mount", &["--bind", kept.to_str().unwrap(), door.to_str().unwrap()]), "");
    let mut holder = Command::new("sleep").arg("1000").current_dir(&door).spawn().unwrap();
    let e = lab.start(id).unwrap_err();
    println!("something is mounted there: {e}");
    assert!(kept.join("precious").exists());
    holder.kill().unwrap();
    holder.wait().unwrap();
    lab.start(id).unwrap();
    assert!(kept.join("precious").exists());
}

/// Whatever is being done with it, and as many times as it is asked for.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn stopping_is_never_refused() {
    let lab = Lab::new();
    let id = lab.create(lab.settings("target"));
    let socket = lab.run.join("vm.sock");
    let ask = |a: Ask| { let socket = socket.clone(); std::thread::spawn(move || client::ask::<()>(&socket, &a, Duration::from_secs(120))) };
    let since = Instant::now();
    lab.start(id).unwrap();
    let whole = since.elapsed().as_millis() as u64;
    lab.stop(id).unwrap();
    for n in 1..=8 {
        let start = ask(Ask::Start { id, wires: vec![], apart: false });
        until("it is starting", || lab.look(id).busy.is_some() || lab.look(id).state == State::Running);
        std::thread::sleep(Duration::from_millis(whole * n / 8));
        lab.stop(id).unwrap();
        start.join().unwrap().unwrap();
        let v = lab.look(id);
        assert_eq!(v.state, State::Stopped);
        assert!(v.ended.unwrap().asked);
    }
    // One that does not listen is given time, until somebody is in a hurry.
    let mut s = lab.settings("deaf");
    s.command = vec!["/bin/sh".into(), "-c".into(), "trap '' TERM; while :; do sleep 1; done".into()];
    let deaf = lab.create(s);
    lab.start(deaf).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let calm = ask(Ask::Stop { id: deaf, seconds: 60 });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(lab.look(deaf).state, State::Running);
    let since = Instant::now();
    lab.stop(deaf).unwrap();
    calm.join().unwrap().unwrap();
    assert!(since.elapsed() < Duration::from_secs(15), "{:?}", since.elapsed());
    // One that ended by itself and was going to start again.
    let mut s = lab.settings("brief");
    (s.command, s.restart) = (vec!["/bin/sh".into(), "-c".into(), "exit 3".into()], true);
    let brief = lab.create(s);
    lab.start(brief).unwrap();
    until("it ended", || lab.look(brief).state == State::Stopped);
    lab.stop(brief).unwrap();
    let e = lab.look(brief).ended.unwrap();
    assert!(e.asked && e.code == Some(3), "{e:?}");
    // With nothing to stop, it says so.
    assert!(lab.stop(brief).unwrap_err().message.contains("not running"));
}

/// With what people really use. `OXHIVE_BOX_IMAGES="system:debian/trixie nginx"` says which: it
/// downloads them from the internet.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn images_of_the_world() {
    let names = std::env::var("OXHIVE_BOX_IMAGES").expect("OXHIVE_BOX_IMAGES says which ones");
    assert!(!names.trim().is_empty(), "OXHIVE_BOX_IMAGES says which ones");
    let mut lab = Lab::new();
    for (n, name) in names.split_whitespace().enumerate() {
        let since = Instant::now();
        // `linux/386=nginx` is that one for that platform.
        let (platform, only) = name.split_once('=').map_or((None, name), |(p, n)| (Some(p.to_string()), n));
        let image: Image = lab.ask(&Ask::Pull { reference: only.into(), user: String::new(), password: String::new(), platform: platform.clone() }).unwrap();
        let pulled = since.elapsed();
        let mut s = lab.settings(&format!("world{n}"));
        s.protocols = platform.filter(|p| p == "linux/386").map(|_| Protocols::Any);
        (s.cpu, s.memory_mib, s.disk_gib, s.tasks) = (200, 1024, 4, 2048);
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let guest = if name.contains("nginx") { 80 } else { 9 };
        s.networks = serde_json::from_value(json!([{ "mode": "nat", "ports": [{ "host": port, "guest": guest }] }])).unwrap();
        if name.contains("postgres") {
            s.env = serde_json::from_value(json!([{ "name": "POSTGRES_PASSWORD", "value": "for this test", "secret": true }])).unwrap();
        }
        let since = Instant::now();
        let id: u32 = lab.ask(&Ask::Create { settings: s, image: image.digest }).unwrap();
        let made = since.elapsed();
        let since = Instant::now();
        lab.start(id).unwrap();
        println!("{name}: downloaded in {pulled:?}, made in {made:?}, started in {:?}", since.elapsed());
        let systemd = image.kind == Kind::System && lab.sh(id, "test -d /run/systemd/system -o -e /lib/systemd/systemd").contains("END=0");
        if image.kind == Kind::System {
            if systemd {
                until("the system is up", || ["running", "degraded"].iter().any(|w| lab.sh(id, "systemctl is-system-running 2>&1").starts_with(w)));
                println!("{name}: up in {:?}; failed: {:?}", since.elapsed(), lab.sh(id, "systemctl --failed --no-legend --plain | cut -d ' ' -f 1"));
            }
            assert_eq!(lab.works(id, "id -u"), "0");
            // Its console goes on when the process that reads it ends alone, and is lost only if the service ends too.
            let says = |what: &str| { lab.sh(id, &format!("echo {what} > /dev/console")); until(what, || lab.log(id).contains(what)); };
            says("before-it-ended");
            let old = lab.kill_keeper(id);
            until("another one reads its console", || lab.kept_by_another(id, old));
            says("after-it-ended");
            assert!(lab.look(id).replaced.is_some_and(|r| !r.console_lost && r.missing.is_none()));
            lab.die();
            let old = lab.kill_keeper(id);
            lab.again(200);
            until("another one stays with the system", || lab.kept_by_another(id, old));
            assert!(lab.look(id).replaced.is_some_and(|r| r.console_lost), "it is told that its console is lost");
            assert_eq!(lab.works(id, "id -u"), "0");
            lab.works(id, "if command -v apt-get >/dev/null; then apt-get update; else apk update; fi >/tmp/said 2>&1 || { cat /tmp/said; false; }");
            if name.contains("debian") {
                lab.works(id, "apt-get install -y iputils-ping >/tmp/said 2>&1 || { cat /tmp/said; false; }");
                println!("{name}: {}", lab.works(id, "ping -c 1 -W 2 127.0.0.1"));
            }
        } else if name.contains("nginx") {
            let page = || -> std::io::Result<String> {
                let mut c = TcpStream::connect(("127.0.0.1", port))?;
                c.set_read_timeout(Some(Duration::from_secs(5)))?;
                c.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
                let mut t = String::new();
                c.read_to_string(&mut t)?;
                Ok(t)
            };
            until("the page answers", || page().is_ok_and(|t| t.contains("nginx")));
            println!("{name}: answers in {:?}", since.elapsed());
        } else if name.contains("postgres") {
            until("the database answers", || lab.sh(id, "pg_isready -h 127.0.0.1").contains("END=0"));
        } else if name.contains("redis") {
            until("it answers", || lab.sh(id, "redis-cli ping").contains("PONG"));
        }
        assert_eq!(lab.look(id).state, State::Running, "{name}: {}", lab.log(id));
        let own = systemd.then(|| lab.works(id, "cat /etc/machine-id"));
        let since = Instant::now();
        lab.ask::<()>(&Ask::Stop { id, seconds: 60 }).unwrap();
        let e = lab.look(id).ended.unwrap();
        println!("{name}: ended in {:?}: {e:?}", since.elapsed());
        assert!(e.asked && e.signal != Some(9), "{name} did not end in its own way: {}", lab.log(id));
        // When the process that stays with it was replaced nobody knows how it ended, only how long it took. The server gives it 30 s, and then ends it by force.
        assert!(since.elapsed() < Duration::from_secs(25), "{name} took {:?} to end", since.elapsed());
        if let Some(own) = own {
            assert_eq!(own.len(), 32, "{own}");
            let copy: u32 = lab.ask(&Ask::Copy { id, name: format!("again{n}") }).unwrap();
            lab.start(copy).unwrap();
            until("the copy has its own identity", || {
                let other = lab.sh(copy, "cat /etc/machine-id");
                other.split("END=").next().unwrap().trim().len() == 32 && !other.contains(&own)
            });
            let since = Instant::now();
            lab.ask::<()>(&Ask::Stop { id: copy, seconds: 60 }).unwrap();
            let e = lab.look(copy).ended.unwrap();
            println!("{name}: the copy, which kept its console, ended in {:?}: {e:?}", since.elapsed());
            assert!(e.asked && e.signal != Some(9) && since.elapsed() < Duration::from_secs(25), "{name}, the copy: {e:?} after {:?}", since.elapsed());
        }
    }
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn images_cannot_write_outside_nor_lie() {
    let lab = Lab::new();
    use tar::EntryType as T;
    let create = |name: &str, image: &str| lab.ask::<u32>(&Ask::Create { settings: lab.settings(name), image: image.into() });
    let target = format!("/tmp/obt-escape-{}", std::process::id());
    let up = "../".repeat(12);
    for (n, bad) in [
        Layer::new().add(T::Symlink, "out", &format!("{up}tmp"), 0o777, b"").file(&format!("out/{}", &target[5..]), 0o644, b"x").done(),
        Layer::new().add(T::Symlink, "abs", "/tmp", 0o777, b"").file(&format!("abs/{}", &target[5..]), 0o644, b"x").done(),
        Layer::new().file(&format!("{up}{}", &target[1..]), 0o644, b"x").done(),
        Layer::new().file(&target, 0o644, b"x").done(),
        Layer::new().add(T::Link, "shadow", &format!("{up}etc/shadow"), 0o644, b"").done(),
        Layer::new().add(T::Link, "shadow", "/etc/shadow", 0o644, b"").done(),
        Layer::new().add(T::Symlink, "tmp", "/proc/1/root/tmp", 0o777, b"").file(&format!("tmp/{}", &target[5..]), 0o644, b"x").done(),
        Layer::new().add(T::Block, "dev/sda", "", 0o666, b"").add(T::Char, "null", "", 0o666, b"").done(),
        Layer::new().add(T::Symlink, "etc/.wh..wh..opq", "/", 0o777, b"").add(T::Regular, &format!("{up}.wh.tmp"), "", 0o644, b"").done(),
    ].into_iter().enumerate() {
        let name = lab.shop.image(&format!("bad{n}"), &[base(), bad], json!({ "Cmd": ["/bin/sleep", "1000"] }));
        let image = lab.pull(&name).unwrap();
        let made = create(&format!("bad{n}"), &image.digest);
        println!("image {n}: {}", made.as_ref().map_or_else(|e| e.message.clone(), |_| "unpacked, inside".into()));
        assert!(!std::path::Path::new(&target).exists(), "image {n} wrote outside");
        if let Ok(id) = made {
            lab.start(id).unwrap();
            assert!(!lab.sh(id, "cat /shadow").contains("root:"), "image {n}");
            lab.fails(id, "ls -l /dev/sda /null | grep '^[bc]'");
            lab.stop(id).unwrap();
        }
    }

    // Too much: 3 GiB of zeros in a disk of 1.
    let mut huge = tar::Header::new_ustar();
    huge.set_path("huge").unwrap();
    huge.set_size(3 << 30);
    huge.set_mode(0o644);
    huge.set_cksum();
    let mut gzip = Command::new("gzip").arg("-1").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut to = gzip.stdin.take().unwrap();
    let zeros = std::thread::spawn(move || to.write_all(huge.as_bytes()).and_then(|()| std::io::copy(&mut std::io::repeat(0).take(3 << 30), &mut to)).unwrap());
    let mut z = vec![];
    gzip.stdout.take().unwrap().read_to_end(&mut z).unwrap();
    zeros.join().unwrap();
    gzip.wait().unwrap();
    let since = Instant::now();
    let name = lab.shop.packed("huge", vec![(sum(b"zeros"), z)], json!({ "Cmd": ["/x"] }));
    let image = lab.pull(&name).unwrap();
    let e = create("huge", &image.digest).unwrap_err();
    println!("bomb: {e} ({:?} with making it)", since.elapsed());

    // A blob that is not what its checksum says.
    let name = lab.shop.image("liar", &[base()], json!({ "Cmd": ["/x"], "Labels": { "a": "b" } }));
    {
        let mut all = lab.shop.0.things.lock().unwrap();
        let big = all.iter_mut().filter(|(k, _)| k.starts_with("/v2/liar/blobs/")).max_by_key(|(_, v)| v.len()).unwrap().1;
        let half = big.len() / 2;
        big[half] ^= 1;
    }
    // The same layer is here already, from the good one: it is not even asked for.
    for i in lab.ask::<Vec<Image>>(&Ask::Images {}).unwrap() {
        lab.ask::<()>(&Ask::ImageDelete { image: i.digest }).unwrap();
    }
    let e = lab.pull(&name).unwrap_err();
    println!("changed blob: {e}");
    assert!(lab.ask::<Vec<Image>>(&Ask::Images {}).unwrap().is_empty());
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn a_download_that_is_cut_goes_on() {
    let mut lab = Lab::new();
    // It cannot be made smaller.
    let mut noise = vec![0; 6 << 20];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut noise).unwrap();
    let name = lab.shop.image("big", &[Layer::new().file("noise", 0o644, &noise).done()], json!({ "Cmd": ["/x"] }));
    lab.shop.0.sent.store(0, Ordering::SeqCst);
    lab.shop.0.cut.store(4 << 20, Ordering::SeqCst);
    let e = lab.pull(&name).unwrap_err();
    println!("cut: {e}");
    assert!(lab.ask::<Vec<Image>>(&Ask::Images {}).unwrap().len() == 1);
    // Another process goes on where it was.
    lab.again(200);
    lab.shop.0.cut.store(u64::MAX, Ordering::SeqCst);
    let image = lab.pull(&name).unwrap();
    let sent = lab.shop.0.sent.load(Ordering::SeqCst);
    println!("6 MiB in two attempts took {} KiB", sent >> 10);
    assert!(sent < 7 << 20 && image.size > 6 << 20, "{sent}");
    // Nobody there.
    let e = lab.pull("127.0.0.1:1/x").unwrap_err();
    println!("nobody: {e}");
    let e = lab.pull("registry.invalid/x").unwrap_err();
    println!("no such name: {e}");
    // With a password, which is not on any command line.
    *lab.shop.0.login.lock().unwrap() = Some(BASE64_STANDARD.encode("ana:open sesame"));
    let name = lab.shop.image("closed", &[Layer::new().file("a", 0o644, b"a").done()], json!({ "Cmd": ["/x"] }));
    let e = lab.pull(&name).unwrap_err();
    println!("without a password: {e}");
    let with = |p: &str| lab.ask::<Image>(&Ask::Pull { reference: name.clone(), user: "ana".into(), password: p.into(), platform: None });
    assert!(with("wrong").is_err());
    with("open sesame").unwrap();
    assert!(!std::fs::read_to_string(lab.dir.join("serve.log")).unwrap().contains("sesame"));
}

/// The same name for two platforms is two images, and none takes the place of the other.
#[cfg(target_arch = "x86_64")]
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn an_image_of_32_bits_beside_that_of_64() {
    let mut lab = Lab::new();
    let status: Status = lab.ask(&Ask::Status {}).unwrap();
    assert_eq!(serde_json::to_value(&status.platforms[..2]).unwrap(), json!([{ "name": "linux/amd64", "how": "native", "missing": null }, { "name": "linux/386", "how": "native", "missing": null }]));
    let layer = |b: &[u8]| Layer::new().file("own", 0o755, b).done();
    let name = lab.shop.index("both", vec![("amd64", layer(b"not used")), ("386", layer(&oxhive_box::platform::small(42)))], json!({ "Cmd": ["/own"] }));
    let pull = |lab: &Lab, p: Option<&str>| lab.ask::<Image>(&Ask::Pull { reference: name.clone(), user: String::new(), password: String::new(), platform: p.map(Into::into) });
    let small = pull(&lab, Some("linux/386")).unwrap();
    let large = pull(&lab, None).unwrap();
    assert_eq!((small.platform.as_deref(), large.platform.as_deref(), &small.name), (Some("linux/386"), None, &large.name));
    // Asked for again, each is still its own.
    assert_eq!(pull(&lab, Some("linux/386")).unwrap().digest, small.digest);
    let same = pull(&lab, Some("linux/amd64")).unwrap();
    assert_eq!((same.digest, same.platform), (large.digest, None));
    assert_eq!(lab.ask::<Vec<Image>>(&Ask::Images {}).unwrap().iter().filter(|i| i.name == small.name).count(), 2);
    let kept = std::fs::read_to_string(lab.dir.join("data/images/images.json")).unwrap();
    assert_eq!(kept.matches("platform").count(), 1, "that of the node is written as always: {kept}");
    assert!(pull(&lab, Some("linux/s390x")).unwrap_err().message.contains("There is no platform called"));
    assert!(pull(&lab, Some("linux/arm64")).is_err(), "it has none for it, and this node may have nothing to translate it");

    // It does not start with what it cannot use, and says why.
    let make = |lab: &Lab, protocols| lab.ask::<u32>(&Ask::Create { settings: Settings { protocols, ..lab.settings("small") }, image: small.digest.clone() });
    assert!(make(&lab, None).unwrap_err().message.contains("programs of 32 bits"));
    let id = make(&lab, Some(Protocols::Any)).unwrap();
    lab.start(id).unwrap();
    until("it ends", || lab.look(id).ended.is_some());
    assert_eq!(lab.look(id).ended.unwrap().code, Some(42));
    let usual = Settings { protocols: Some(Protocols::Usual), ..lab.look(id).settings };
    assert!(lab.ask::<()>(&Ask::Update { id, settings: usual }).is_err());
    assert_eq!(lab.look(id).image.platform.as_deref(), Some("linux/386"));
    // By its name, that of the node.
    let other: u32 = lab.ask(&Ask::Create { settings: lab.settings("large"), image: name.clone() }).unwrap();
    assert_eq!(lab.look(other).image.platform, None);
    // It is found again, and one that says a platform that this node cannot run is refused and not started.
    let file = lab.dir.join("data/boxes").join(id.to_string()).join("box.json");
    lab.die();
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    v["image"]["platform"] = json!("linux/s390x");
    std::fs::write(&file, v.to_string()).unwrap();
    lab.again(200);
    assert!(lab.start(id).unwrap_err().message.contains("linux/s390x"));
}

/// Images for ARM on a node that is not: who translates is only known inside the container, nobody inside reaches it, and it opens
/// nothing else. It also says how fast it is beside the same image for the node.
#[cfg(target_arch = "x86_64")]
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn programs_for_arm_are_translated_only_inside() {
    let lab = Lab::new();
    let status: Status = lab.ask(&Ask::Status {}).unwrap();
    println!("{:?}", status.platforms);
    let of_node = || out("sh", &["-c", "ls /proc/sys/fs/binfmt_misc; cat /proc/sys/fs/binfmt_misc/*oxhive* 2>&1"]);
    let before = of_node();
    // The time of each work, one after the other: beginning programs, one long sum, a drive, bringing packages and compiling.
    let works = "now() { read a b </proc/uptime; echo ${a%.*}${a#*.}; }; t() { n=$1; shift; s=$(now); \"$@\" >/tmp/said 2>&1 || { echo WRONG $n; tail -5 /tmp/said; }; echo SPENT $n $((($(now) - s) * 10)) ms; }
        many() { i=0; while [ $i -lt 300 ]; do /bin/true; i=$((i + 1)); done; }; sum() { head -c 300000000 /dev/zero | sha256sum; }; drive() { dd if=/dev/zero of=/big bs=1M count=600 conv=fsync; rm /big; }
        t programs many; t sum sum; t drive drive; t packages apk add gcc g++ musl-dev; echo 'I2luY2x1ZGUgPHJlZ2V4PgojaW5jbHVkZSA8bWFwPgojaW5jbHVkZSA8aW9zdHJlYW0+CmludCBtYWluKCkgeyBzdGQ6Om1hcDxzdGQ6OnN0cmluZywgaW50PiBtOyBzdGQ6OnJlZ2V4IHIoImFiK2MiKTsgbVsieCJdID0gc3RkOjpyZWdleF9zZWFyY2goImFiYmMiLCByKTsgc3RkOjpjb3V0IDw8IG1bIngiXSA8PCAiXG4iOyB9Cg==' | base64 -d >/a.cc
        t compile g++ -O2 /a.cc -o /a; t made /a; echo FINISHED";
    let mut ids = vec![];
    for (n, (platform, machine)) in [(None, "x86_64"), (Some("linux/arm64"), "aarch64"), (Some("linux/arm/v7"), "armv7l"), (Some("linux/arm/v6"), "armv7l")].into_iter().enumerate() {
        let image: Image = lab.ask(&Ask::Pull { reference: "alpine:3".into(), user: String::new(), password: String::new(), platform: platform.map(Into::into) }).unwrap();
        assert_eq!(image.platform.as_deref(), platform);
        let s = Settings { cpu: 200, memory_mib: 1024, disk_gib: 4, tasks: 500, command: vec!["sleep".into(), "100000".into()], protocols: Some(Protocols::Usual), ..lab.settings(&format!("arm{n}")) };
        let s = Settings { networks: serde_json::from_value(json!([{ "mode": "nat" }])).unwrap(), ..s };
        let id = lab.ask::<u32>(&Ask::Create { settings: s, image: image.digest }).unwrap();
        let since = Instant::now();
        lab.start(id).unwrap();
        println!("{platform:?} started in {:?}", since.elapsed());
        assert_eq!(lab.works(id, "uname -m"), machine);
        ids.push(id);
        if platform.is_some() {
            // It is as locked up as any other, and the list of who translates is out of its reach.
            let state = lab.works(id, "grep -E 'NoNewPrivs|Seccomp:' /proc/self/status | tr -d ' \\t\\n'");
            assert_eq!(state, "NoNewPrivs:1Seccomp:2");
            assert_eq!(lab.works(id, "ls /proc/sys/fs/binfmt_misc | wc -l"), "0");
            lab.fails(id, "echo -1 > /proc/sys/fs/binfmt_misc/oxhive");
            lab.fails(id, "echo ':x:M::xx::/bin/sh:' > /proc/sys/fs/binfmt_misc/register");
            lab.fails(id, "umount /proc/sys/fs/binfmt_misc");
            lab.fails(id, "mount -t binfmt_misc x /mnt");
            lab.fails(id, "unshare -U true");
            // The translator is not in its folders, and none of its files is a way out.
            lab.fails(id, "ls /usr/lib/oxhive-qemu /usr/bin/qemu-aarch64 /usr/bin/qemu-arm /usr/bin/qemu-aarch64-static /usr/bin/qemu-arm-static 2>/dev/null | grep .");
            println!("its memory: {}", lab.works(id, "cat /sys/fs/cgroup/memory.current"));
        }
        assert_eq!(of_node(), before, "nothing of the node changes");
        lab.works(id, &format!("cat > /works <<'EOF'\n{works}\nEOF\n(sh /works >/done 2>&1 &)"));
        let since = Instant::now();
        while !lab.sh(id, "tail -1 /done").contains("FINISHED") {
            assert!(since.elapsed() < Duration::from_secs(900), "{}", lab.sh(id, "cat /done; ps"));
            std::thread::sleep(Duration::from_secs(1));
        }
        let said = lab.works(id, "cat /done");
        println!("{platform:?}\n{said}");
        assert!(!said.contains("WRONG"));
        lab.ask::<()>(&Ask::Stop { id, seconds: 5 }).unwrap();
    }
    lab.start(ids[1]).unwrap();
    assert_eq!(lab.works(ids[1], "uname -m"), "aarch64", "started again");
}

/// The page asks which systems there are as soon as somebody wants a container, and that server may be slow.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn asking_for_the_systems_takes_no_turn_from_a_download() {
    let mut lab = Lab::new();
    let slow = TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(lab.dir.join("systems"), slow.local_addr().unwrap().to_string()).unwrap();
    lab.again(200);
    let name = lab.shop.image("other", &[Layer::new().file("a", 0o644, b"a").done()], json!({ "Cmd": ["/x"] }));
    std::thread::scope(|s| {
        let asked = s.spawn(|| lab.ask::<Vec<System>>(&Ask::Systems {}));
        // It has asked, and nobody answers it yet.
        let (open, _) = slow.accept().unwrap();
        lab.pull(&name).unwrap();
        assert!(!asked.is_finished(), "it went on waiting meanwhile");
        drop(open);
        drop(slow);
        println!("the systems, from a server that hangs up: {:?}", asked.join().unwrap().unwrap_err());
    });
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn nat_reaches_out_and_only_what_is_published_gets_in() {
    let lab = Lab::new();
    let free = || TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (near, far) = (free(), free());
    let mut s = lab.settings("web");
    s.command = vec!["/bin/sh".into(), "-c".into(), "echo from inside > /data/index.html; exec httpd -f -p 80 -h /data".into()];
    s.networks = serde_json::from_value(json!([{ "mode": "nat", "ports": [{ "host": near, "guest": 80 }, { "host": far, "guest": 80, "open": true }] }])).unwrap();
    let id = lab.create(s.clone());
    lab.start(id).unwrap();
    let mut o = lab.settings("neighbour");
    o.networks = serde_json::from_value(json!([{ "mode": "nat", "ports": [] }])).unwrap();
    let other = lab.create(o);
    lab.start(other).unwrap();
    let get = |at: &str| {
        let mut c = TcpStream::connect_timeout(&at.parse().unwrap(), Duration::from_secs(3)).ok()?;
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        write!(c, "GET / HTTP/1.0\r\n\r\n").ok()?;
        let mut t = String::new();
        c.read_to_string(&mut t).ok()?;
        Some(t.contains("from inside"))
    };
    until("the page of the container", || get(&format!("127.0.0.1:{near}")) == Some(true));
    let own: std::net::IpAddr = { let u = std::net::UdpSocket::bind("0.0.0.0:0").unwrap(); u.connect("192.0.2.1:9").unwrap(); u.local_addr().unwrap().ip() };
    assert_eq!(get(&format!("{own}:{far}")), Some(true));
    assert_eq!(get(&format!("{own}:{near}")), None, "it was only for the node itself");
    let at = lab.look(id).address.unwrap();
    // Neither the node, nor what listens on it, nor the neighbour.
    let shop = lab.shop.1.rsplit(':').next().unwrap().to_string();
    let listener = TcpListener::bind("0.0.0.0:0").unwrap();
    let open = listener.local_addr().unwrap().port();
    let up = lab.works(other, "ip route | grep default | head -1").split_whitespace().nth(2).unwrap().to_string();
    for (host, port) in [(at.to_string(), "80".into()), (up.clone(), open.to_string()), (own.to_string(), open.to_string()), ("127.0.0.1".into(), shop), (own.to_string(), far.to_string())] {
        let out = lab.sh(other, &format!("nc -w 2 {host} {port} </dev/null"));
        assert!(!out.contains("END=0"), "{host}:{port} can be reached: {out}");
    }
    // The port is taken, and it is said before anything is done.
    let mut twice = lab.settings("twice");
    twice.networks = s.networks;
    let e = lab.ask::<u32>(&Ask::Create { settings: twice, image: lab.image.clone() }).unwrap_err();
    println!("taken port: {e}");
    lab.stop(id).unwrap();
    assert_eq!(get(&format!("127.0.0.1:{near}")), None);
    println!("out to the internet: {}", lab.sh(other, "wget -q -T 5 -O /dev/null http://deb.debian.org/ && echo yes").replace('\n', " "));
}

/// An image with `sockets.c` in it.
fn with_sockets(lab: &Lab) -> String {
    let made = lab.dir.join("sockets");
    let done = Command::new("cc").args(["-static", "-no-pie", "-O1", "-o"]).arg(&made).arg("-xc").arg("-").stdin(Stdio::piped()).spawn().and_then(|mut c| {
        c.stdin.take().unwrap().write_all(include_bytes!("sockets.c"))?;
        c.wait()
    });
    assert!(done.unwrap().success());
    let mut l = Layer::new();
    l.file("bin/sockets", 0o755, &std::fs::read(made).unwrap());
    let name = lab.shop.image("sockets", &[base(), l.done()], json!({ "Cmd": ["/bin/sleep", "100000"] }));
    lab.pull(&name).unwrap().digest
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn programs_have_the_protocols_that_they_use_and_no_others() {
    use libc::{AF_INET, AF_INET6, EPERM, EPROTONOSUPPORT, SOCK_CLOEXEC, SOCK_DGRAM, SOCK_NONBLOCK, SOCK_RAW, SOCK_SEQPACKET, SOCK_STREAM};
    let mut lab = Lab::new();
    lab.image = with_sockets(&lab);
    let id = lab.started("usual");
    let all = |lab: &Lab, id: u32| {
        let ask = [(1, 0), (1, 6), (2, 0), (2, 17), (2, 1), (2, 58), (1, 262), (1, 132), (5, 132), (2, 136), (6, 33), (3, 255), (3, 1)];
        let line = [AF_INET, AF_INET6].iter().flat_map(|f| ask.iter().map(move |(k, p)| format!("{f} {k} {p}"))).collect::<Vec<_>>().join(" ");
        lab.works(id, &format!("sockets {line}")).lines().filter_map(|l| {
            let n: Vec<i32> = l.replace('=', "").split_whitespace().filter_map(|n| n.parse().ok()).collect();
            Some(((*n.first()?, *n.get(1)?, *n.get(2)?), *n.get(3)?))
        }).collect::<HashMap<(i32, i32, i32), i32>>()
    };
    assert_eq!(lab.look(id).settings.protocols, Some(Protocols::Usual), "it is what a new one gets");
    let got = all(&lab, id);
    println!("usual: {got:?}");
    for (family, ping) in [(AF_INET, 1), (AF_INET6, 58)] {
        for (kind, protocol) in [(SOCK_STREAM, 0), (SOCK_STREAM, 6), (SOCK_DGRAM, 0), (SOCK_DGRAM, 17), (SOCK_DGRAM, ping)] {
            assert_eq!(got[&(family, kind, protocol)], 0, "{family} {kind} {protocol}");
        }
        for (kind, protocol, error) in [(SOCK_STREAM, 262, EPROTONOSUPPORT), (SOCK_STREAM, 132, EPROTONOSUPPORT), (SOCK_SEQPACKET, 132, EPROTONOSUPPORT), (SOCK_DGRAM, 136, EPERM), (6, 33, EPERM), (SOCK_RAW, 255, EPERM), (SOCK_RAW, 1, EPERM)] {
            assert_eq!(got[&(family, kind, protocol)], error, "{family} {kind} {protocol}");
        }
    }
    let how = SOCK_DGRAM | SOCK_CLOEXEC | SOCK_NONBLOCK;
    assert!(lab.works(id, &format!("sockets 2 {how} 17 10 {how} 0")).matches("= 0").count() == 2);
    lab.works(id, "sockets ping 2 127.0.0.1");
    // It has IPv6 only on a network with it.
    let pid = pid_of(&lab.run, id, "made.json").to_string();
    out("nsenter", &["-t", &pid, "-n", "sh", "-c", "echo 0 > /proc/sys/net/ipv6/conf/lo/disable_ipv6; ip addr replace ::1/128 dev lo"]);
    lab.works(id, "sockets ping 10 ::1");
    if cfg!(target_arch = "x86_64") {
        lab.fails(id, "sockets old | grep old");
    }

    // Somebody needs more, and it counts from the next start.
    let more = Settings { protocols: Some(Protocols::Any), ..lab.look(id).settings };
    lab.ask::<()>(&Ask::Update { id, settings: more }).unwrap();
    assert!(lab.look(id).pending);
    assert_eq!(all(&lab, id)[&(AF_INET, SOCK_DGRAM, 136)], EPERM);
    let open = |lab: &Lab| {
        let got = all(lab, id);
        println!("any: {got:?}");
        assert_eq!((got[&(AF_INET, SOCK_STREAM, 262)], got[&(AF_INET, SOCK_DGRAM, 136)], got[&(AF_INET, SOCK_RAW, 1)]), (0, 0, EPERM));
        if cfg!(target_arch = "x86_64") {
            println!("programs of 32 bits: {}", lab.sh(id, "sockets old"));
        }
    };
    lab.stop(id).unwrap();
    lab.start(id).unwrap();
    open(&lab);

    // One from before goes on as it was, and an earlier version reads the record of this one.
    lab.stop(id).unwrap();
    let file = lab.dir.join("data/boxes").join(id.to_string()).join("box.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(v["settings"].get("protocols").is_none() && v["settings"].get("connection_limit").is_none(), "{v}");
    assert_eq!(v.as_object_mut().unwrap().remove("later").unwrap()["protocols"], "any");
    lab.die();
    std::fs::write(&file, v.to_string()).unwrap();
    lab.again(200);
    assert_eq!(lab.look(id).settings.protocols, None);
    lab.start(id).unwrap();
    open(&lab);
    // Whoever does not know of it changes something else.
    let same = Settings { restart: true, ..lab.look(id).settings };
    lab.ask::<()>(&Ask::Update { id, settings: same }).unwrap();
    assert_eq!(lab.look(id).settings.protocols, None);
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn one_behind_nat_does_not_take_the_connections_of_the_others() {
    let mut lab = Lab::new();
    lab.image = with_sockets(&lab);
    let behind = |lab: &Lab, name: &str, limit: Option<u32>| {
        let s = Settings { connection_limit: limit, networks: serde_json::from_value(json!([{ "mode": "nat", "ports": [] }])).unwrap(), ..lab.settings(name) };
        let id = lab.create(s);
        lab.start(id).unwrap();
        id
    };
    let (id, other) = (behind(&lab, "many", Some(100)), behind(&lab, "few", None));
    let how = |lab: &Lab, id: u32| lab.usage(id).connections.unwrap();
    assert_eq!((how(&lab, id).limit, how(&lab, id).refused, how(&lab, id).ago), (100, 0, None));
    assert!(how(&lab, other).limit > 1000);
    lab.works(id, "sockets many 192.0.2.1 300");
    let c = how(&lab, id);
    // Its own names may be among them.
    assert!((200..=210).contains(&c.refused) && c.ago.is_some_and(|s| s < 5), "{c:?}");
    lab.works(other, "sockets many 192.0.2.1 300");
    assert_eq!(how(&lab, other).refused, 0);
    // More, while it runs.
    lab.ask::<()>(&Ask::Update { id, settings: Settings { connection_limit: Some(2000), ..lab.look(id).settings } }).unwrap();
    assert!(!lab.look(id).pending);
    lab.works(id, "sockets many 192.0.2.1 300");
    assert_eq!((how(&lab, id).limit, how(&lab, id).refused), (2000, c.refused));
    // Another program empties the firewall.
    lab.ask::<()>(&Ask::Update { id, settings: Settings { connection_limit: Some(100), ..lab.look(id).settings } }).unwrap();
    let count = format!("oxhive_box_{PREFIX}_count");
    assert!(Command::new("nft").args(["flush", "ruleset"]).status().unwrap().success());
    until("the limit is there again", || Command::new("nft").args(["list", "table", "inet", &count]).output().unwrap().status.success());
    lab.works(id, "sockets many 192.0.2.1 300");
    assert!(how(&lab, id).refused >= 100);
    // It outlives the module, and goes with the last of them.
    lab.again(200);
    assert_eq!(how(&lab, id).limit, 100);
    lab.stop(id).unwrap();
    lab.stop(other).unwrap();
    until("nothing is left of it", || !Command::new("nft").args(["list", "table", "inet", &count]).output().unwrap().status.success());
}

/// One that was restored while its original may still be on another node.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn one_that_is_apart_starts_without_its_networks() {
    let lab = Lab::new();
    let mut s = lab.settings("apart");
    s.command = vec!["/bin/sh".into(), "-c".into(), "while IFS=: read c rest; do [ -z \"$rest\" ] || echo card $c; done </proc/net/dev; echo ready; sleep 1000".into()];
    s.networks = serde_json::from_value(json!([{ "mode": "named", "network": "red", "address": "192.0.2.9" }, { "mode": "nat", "ports": [] }])).unwrap();
    let id = lab.create(s);
    // Without saying so, a card that is missing is a fault.
    assert!(lab.start(id).unwrap_err().message.contains("no card for the network red"));
    lab.ask::<()>(&Ask::Start { id, wires: vec![], apart: true }).unwrap();
    until("its cards", || lab.log(id).contains("ready"));
    let log = lab.log(id);
    assert!(log.contains("card eth1") && !log.contains("card eth0"), "only the one of NAT, with its own name: {log}");
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn volumes_snapshots_copies_and_backups() {
    let mut lab = Lab::new();
    lab.ask::<()>(&Ask::VolumeCreate { name: "facts".into(), size_gib: 1 }).unwrap();
    let mut s = lab.settings("db");
    s.mounts = vec![Mount { volume: "facts".into(), path: "/data".into(), read_only: false }];
    s.env = serde_json::from_value(json!([{ "name": "KEY", "value": "hush", "secret": true }])).unwrap();
    let id = lab.create(s.clone());
    lab.start(id).unwrap();
    // A database does not begin in a folder that has something.
    assert_eq!(lab.works(id, "ls -A /data"), "");
    lab.works(id, "echo keep > /data/a; echo one > /root/x; sync");
    // What it takes inside is told of each one.
    let room = |lab: &Lab| lab.usage(id).volumes.unwrap()["facts"];
    let before = room(&lab);
    lab.works(id, "head -c 50000000 /dev/zero > /data/big; sync");
    let after = room(&lab);
    assert!(before.1 > 500 << 20 && after.1 == before.1 && (40 << 20..60 << 20).contains(&(after.0 - before.0)), "{before:?} {after:?}");
    lab.works(id, "rm /data/big; sync");
    // One has it, and only one.
    let mut o = lab.settings("thief");
    o.mounts = s.mounts.clone();
    assert!(lab.ask::<u32>(&Ask::Create { settings: o, image: lab.image.clone() }).is_err());
    assert!(lab.ask::<()>(&Ask::VolumeDelete { name: "facts".into() }).is_err());

    // Running.
    lab.ask::<()>(&Ask::Snapshot { id, name: "before".into() }).unwrap();
    lab.works(id, "echo two > /root/x");
    assert!(lab.ask::<()>(&Ask::Rollback { id, name: "before".into() }).is_err());
    let copy: u32 = lab.ask(&Ask::Copy { id, name: "twin".into() }).unwrap();
    lab.stop(id).unwrap();
    lab.ask::<()>(&Ask::Rollback { id, name: "before".into() }).unwrap();
    lab.start(id).unwrap();
    assert_eq!(lab.works(id, "cat /root/x"), "one");
    assert_eq!(lab.works(id, "cat /data/a"), "keep");
    // Whose the backups are: the same one after going back, and another in a copy.
    let own = lab.look(id).identity;
    assert!(own.len() == 32 && lab.look(copy).identity != own);
    lab.start(copy).unwrap();
    assert_eq!(lab.works(copy, "cat /root/x"), "two");
    lab.stop(copy).unwrap();

    // A backup of the two disks at the same instant, while it writes.
    lab.sh(id, "(i=0; while :; do i=$((i+1)); echo $i >> /root/n; echo $i >> /data/n; done) & sleep 1");
    let since = Instant::now();
    let a: Aside = lab.ask(&Ask::BackupBegin { id }).unwrap();
    println!("set aside in {:?}", since.elapsed());
    print!("{}", std::fs::read_to_string(lab.dir.join("serve.log")).unwrap().lines().filter(|l| l.contains("could not write for")).map(|l| format!("{l}\n")).collect::<String>());
    assert_eq!(a.sizes.len(), 2);
    assert!(!serde_json::to_string(&a).unwrap().contains("hush"));
    let socket = lab.run.join("vm.sock");
    let disk = |a: &Ask| client::ask_with_file::<()>(&socket, a, Duration::from_secs(30)).unwrap().1.unwrap();
    let mut data = vec![];
    for (index, size) in a.sizes.iter().enumerate() {
        let mut all = vec![];
        disk(&Ask::BackupDisk { id, index }).take(*size).read_to_end(&mut all).unwrap();
        assert_eq!(all.len() as u64, *size);
        data.push(all);
    }
    assert!(lab.ask::<bool>(&Ask::BackupEnd { id }).unwrap());
    // Our death in the middle leaves the container as it was.
    lab.ask::<Aside>(&Ask::BackupBegin { id }).unwrap();
    lab.die();
    lab.again(200);
    assert_eq!(lab.works(id, "echo fine > /root/f && cat /root/f"), "fine");
    assert!(!out("dmsetup", &["ls"]).contains("-then"));
    lab.stop(id).unwrap();
    lab.start(id).unwrap();

    let new: u32 = lab.ask(&Ask::RestoreBegin { saved: a.saved.clone(), sizes: a.sizes.clone() }).unwrap();
    for (index, all) in data.iter().enumerate() {
        let f = disk(&Ask::RestoreDisk { id: new, index });
        for (n, piece) in all.chunks(1 << 20).enumerate().filter(|(_, p)| p.iter().any(|b| *b != 0)) {
            f.write_all_at(piece, (n as u64) << 20).unwrap();
        }
    }
    assert_eq!(lab.ask::<u32>(&Ask::RestoreEnd { id: new, good: true }).unwrap(), new);
    let v = lab.look(new);
    assert_eq!(v.missing, ["KEY"]);
    assert!(v.identity.len() == 32 && v.identity != own && lab.look(id).identity == own);
    println!("restored as {} with {}", v.settings.name, v.settings.mounts[0].volume);
    assert!(lab.start(new).unwrap_err().message.contains("KEY"));
    let mut s = v.settings;
    s.env[0].value = Some("again".into());
    lab.ask::<()>(&Ask::Update { id: new, settings: s }).unwrap();
    lab.start(new).unwrap();
    assert_eq!(lab.works(new, "cat /data/a; echo $KEY"), "keep\nagain");
    let both = lab.works(new, "tail -n 1 /root/n; tail -n 1 /data/n");
    let n: Vec<i64> = both.lines().map(|l| l.parse().unwrap()).collect();
    println!("the two disks were {} writes apart", (n[0] - n[1]).abs());
    assert!((n[0] - n[1]).abs() <= 1, "{n:?}");

    // One that is not the disk of anything.
    let bad: u32 = lab.ask(&Ask::RestoreBegin { saved: Saved { settings: Settings { mounts: vec![], ..a.saved.settings }, ..a.saved }, sizes: vec![1 << 30] }).unwrap();
    disk(&Ask::RestoreDisk { id: bad, index: 0 }).write_all_at(&[7; 9000], 0).unwrap();
    // Numbers given before the folder was lost are not given again.
    lab.ask::<()>(&Ask::Given { last: 1_000_500 }).unwrap();
    lab.ask::<()>(&Ask::Given { last: 1_000_400 }).unwrap();
    assert!(lab.ask::<()>(&Ask::Given { last: 100 }).is_err());
    assert_eq!(lab.create(lab.settings("later")), 1_000_501);
    println!("not a disk: {}", lab.ask::<u32>(&Ask::RestoreEnd { id: bad, good: true }).unwrap_err());
}

/// Without copying anything and without its container noticing, and wherever it is cut.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn a_volume_grows_while_it_is_written() {
    let mut lab = Lab::new();
    lab.ask::<()>(&Ask::VolumeCreate { name: "facts".into(), size_gib: 1 }).unwrap();
    let mut s = lab.settings("db");
    s.mounts = vec![Mount { volume: "facts".into(), path: "/data".into(), read_only: false }];
    let id = lab.create(s);
    lab.start(id).unwrap();
    let pid = pid_of(&lab.run, id, "made.json");
    let to = |size_gib| Ask::VolumeGrow { name: "facts".into(), size_gib };
    let file = lab.dir.join("data/volumes/facts/disk.img");
    let said = |lab: &Lab| lab.ask::<Vec<Volume>>(&Ask::Volumes {}).unwrap().iter().find(|v| v.name == "facts").unwrap().size_gib;
    // The size that it says, the one of its file and the one that the container sees are the same.
    let agreed = |lab: &Lab| {
        let gib = said(lab);
        let sees = lab.usage(id).volumes.unwrap()["facts"].1;
        assert_eq!(std::fs::metadata(&file).unwrap().len(), gib << 30);
        assert!((gib << 30) / 20 * 19 < sees && sees <= gib << 30, "it says {gib} GiB and the container sees {} MiB", sees >> 20);
        gib
    };

    // Until it is full, and something goes on trying to write.
    lab.works(id, "echo keep > /data/a; sync");
    lab.fill(id, "/data");
    lab.sh(id, "(while :; do echo x >> /data/n; sleep 0.05; done) 2>/dev/null & sleep 1");
    let since = Instant::now();
    lab.ask::<()>(&to(2)).unwrap();
    println!("grown while it was full in {:?}", since.elapsed());
    assert_eq!(agreed(&lab), 2);
    lab.works(id, "dd if=/dev/zero of=/data/more bs=1M count=300 && sync && echo more > /data/b && test -s /data/b");
    until("what could not write goes on", || lab.sh(id, "test -s /data/n").contains("END=0"));
    assert_eq!((lab.works(id, "cat /data/a"), pid_of(&lab.run, id, "made.json")), ("keep".into(), pid));
    lab.works(id, "rm -f /data/big /data/rest /data/more; sync");

    // Never smaller, nor in the middle of a backup, which has the new size.
    for size in [1, 2] {
        println!("not smaller: {}", lab.ask::<()>(&to(size)).unwrap_err());
    }
    assert!(lab.ask::<()>(&to(16385)).is_err());
    let a: Aside = lab.ask(&Ask::BackupBegin { id }).unwrap();
    assert_eq!(a.sizes[1], 2 << 30);
    println!("not now: {}", lab.ask::<()>(&to(3)).unwrap_err());
    assert!(lab.ask::<bool>(&Ask::BackupEnd { id }).unwrap());

    // Killed at many points, with the container running and then stopped.
    let since = Instant::now();
    lab.ask::<()>(&to(3)).unwrap();
    let whole = since.elapsed().as_millis() as u64;
    let (mut grown, mut same) = (0, 0);
    let mut cut = |lab: &mut Lab, ms: u64| {
        let (had, socket) = (said(lab), lab.run.join("vm.sock"));
        let ask = to(had + 1);
        let t = std::thread::spawn(move || client::ask::<()>(&socket, &ask, Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(ms));
        lab.die();
        let done = t.join().unwrap().is_ok();
        lab.again(200);
        let now = said(lab);
        assert!(now == had + 1 || now == had && !done, "from {had} to {now} GiB, and it said {done}");
        assert_eq!(std::fs::metadata(lab.dir.join("data/volumes/facts/disk.img")).unwrap().len(), now << 30);
        if now == had { same += 1 } else { grown += 1 }
    };
    for n in 0..=10 {
        cut(&mut lab, 1 + whole * n / 10);
        agreed(&lab);
        assert_eq!(lab.works(id, "echo ok > /data/ok && sync && cat /data/ok /data/a"), "ok\nkeep");
        assert_eq!((lab.look(id).state, pid_of(&lab.run, id, "made.json")), (State::Running, pid));
    }
    lab.stop(id).unwrap();
    for n in 0..=4 {
        cut(&mut lab, 1 + whole * n / 2);
    }
    println!("killed 16 times while it grew, which takes {whole} ms: {grown} had grown, {same} had not");
    // As a power cut leaves it: only the file is longer, and then only what is said of it is old.
    let had = said(&lab);
    lab.die();
    std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len((had + 1) << 30).unwrap();
    lab.again(200);
    assert_eq!((said(&lab), std::fs::metadata(&file).unwrap().len()), (had, had << 30));
    lab.ask::<()>(&to(had + 1)).unwrap();
    lab.die();
    let about = lab.dir.join("data/volumes/facts/volume.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&about).unwrap()).unwrap();
    v["size_gib"] = json!(had);
    std::fs::write(&about, v.to_string()).unwrap();
    lab.again(200);
    assert_eq!(said(&lab), had + 1);
    // Nothing of it is damaged, and it is not open.
    assert!(!out("dmsetup", &["ls"]).contains("facts"));
    let check = Command::new("e2fsck").arg("-fn").arg(&file).output().unwrap();
    assert!(check.status.success(), "{}", String::from_utf8_lossy(&check.stdout));
    lab.start(id).unwrap();
    assert_eq!((agreed(&lab), lab.works(id, "cat /data/a")), (had + 1, "keep".into()));

    // One that nobody has.
    lab.ask::<()>(&Ask::VolumeCreate { name: "idle".into(), size_gib: 1 }).unwrap();
    lab.ask::<()>(&Ask::VolumeGrow { name: "idle".into(), size_gib: 2 }).unwrap();
    lab.ask::<()>(&Ask::VolumeDelete { name: "idle".into() }).unwrap();
    assert!(lab.ask::<()>(&Ask::VolumeGrow { name: "idle".into(), size_gib: 3 }).is_err());
}

/// A tool of the module goes on when the module dies, and may leave a device waiting after the next one looked at it.
#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn a_tool_that_outlives_the_module_holds_nobody_back() {
    let mut lab = Lab::new();
    lab.ask::<()>(&Ask::VolumeCreate { name: "facts".into(), size_gib: 1 }).unwrap();
    let mut s = lab.settings("db");
    s.mounts = vec![Mount { volume: "facts".into(), path: "/data".into(), read_only: false }];
    let id = lab.create(s);
    lab.start(id).unwrap();
    let file = lab.dir.join("data/volumes/facts/disk.img");
    // For less and for more than the module waits for it, and with a volume or with the disk of a container.
    for (secs, lock, name) in [(1, lab.run.join("devices.lock"), format!("obt-{id}")), (1, file.clone(), "obt-v-facts".into()), (9, file.clone(), "obt-v-facts".into())] {
        lab.die();
        let f = std::fs::File::open(&lock).unwrap();
        rustix::fs::flock(&f, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
        let device = name.clone();
        let tool = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            assert!(Command::new("dmsetup").args(["suspend", &device]).status().unwrap().success());
            drop(f);
        });
        let since = Instant::now();
        lab.again(200);
        println!("the module answers after {:?}, with {name} held for {secs} s", since.elapsed());
        assert!(since.elapsed() < Duration::from_secs(15));
        tool.join().unwrap();
        until("nobody is held back", || out("dmsetup", &["info", "-c", "--noheadings", "-o", "suspended", &name]).trim() == "Active");
        assert_eq!(lab.works(id, "echo ok > /data/z && echo ok > /z && sync && cat /data/z"), "ok");
    }
    // The module and the container die at once, and the volume was left waiting.
    let pid = pid_of(&lab.run, id, "made.json");
    lab.die();
    assert!(Command::new("dmsetup").args(["suspend", "obt-v-facts"]).status().unwrap().success());
    assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    let since = Instant::now();
    lab.again(200);
    println!("the module answers after {:?}, with a volume that was left waiting", since.elapsed());
    assert!(since.elapsed() < Duration::from_secs(15));
    until("it is closed", || !out("dmsetup", &["ls"]).contains("facts"));
    lab.ask::<()>(&Ask::VolumeGrow { name: "facts".into(), size_gib: 2 }).unwrap();
    lab.start(id).unwrap();
    assert_eq!(lab.works(id, "cat /data/z"), "ok");
}

#[test]
#[ignore = "needs root and real containers: tests/real.sh"]
fn a_full_drive_makes_them_wait_and_breaks_nothing() {
    let mut lab = Lab::new();
    let id = lab.started("writer");
    let free = |lab: &Lab| lab.ask::<Status>(&Ask::Status {}).unwrap().free >> 20;
    // As if the drive filled up: what has to stay free is more than there is.
    let much = free(&lab) + 2000;
    lab.again(much);
    until("it waits", || lab.look(id).state == State::Paused);
    let other = lab.settings("late");
    println!("no room: {}", lab.ask::<u32>(&Ask::Create { settings: other, image: lab.image.clone() }).unwrap_err());
    lab.again(200);
    until("it goes on", || lab.look(id).state == State::Running);
    assert_eq!(lab.works(id, "echo ok > /data/z && cat /data/z"), "ok");
    // One that waits can be stopped.
    lab.again(much);
    until("it waits", || lab.look(id).state == State::Paused);
    lab.stop(id).unwrap();
}
