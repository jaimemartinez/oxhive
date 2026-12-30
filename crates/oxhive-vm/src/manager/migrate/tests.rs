//! Two nodes on this machine, each with its own runtime so that it can die like a process, real
//! QEMU, and a guest that never stops writing consecutive numbers to its disk. If it ever ran
//! twice, went back in time or lost a write, the numbers would tell.

use super::*;
use crate::tasks::State;
use std::collections::HashMap;
use std::sync::LazyLock;
use tokio::runtime::Runtime as Tokio;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

/// Counts at 0x8000 and writes each number to its own sector, from 2048 on, through the BIOS.
pub(in crate::manager) const GUEST: [u8; 96] = [
    0xfa, 0x31, 0xc0, 0x8e, 0xd8, 0x8e, 0xc0, 0x8e, 0xd0, 0xbc, 0x00, 0x7c, 0xfc, 0xfb, // no data segments, stack
    0x88, 0x16, 0x00, 0x7f, 0x66, 0xa3, 0x00, 0x80, // mov [0x7f00], dl; mov [0x8000], eax
    0x66, 0xc7, 0x06, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, // mov dword [0x8000], 0
    0x66, 0xff, 0x06, 0x00, 0x80, 0x66, 0xa1, 0x00, 0x80, // again: inc dword [0x8000]; mov eax, [0x8000]
    0xbf, 0x00, 0x90, 0xb9, 0x80, 0x00, 0x66, 0xf3, 0xab, // fill 512 bytes at 0x9000 with it
    0x66, 0x25, 0xff, 0xff, 0x0f, 0x00, 0x66, 0x05, 0x00, 0x08, 0x00, 0x00, // and eax, 0xfffff; add eax, 2048
    0x66, 0xa3, 0x58, 0x7c, 0xbe, 0x50, 0x7c, 0xb8, 0x00, 0x43, 0x8a, 0x16, 0x00, 0x7f, 0xcd, 0x13, // int 0x13, extended write
    0xeb, 0xd0, 0x90, // jmp again
    0x10, 0x00, 0x01, 0x00, 0x00, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // address packet
];
const VM: u32 = 100;
mod actions;
mod changed;
pub(in crate::manager) mod groups;
mod rules;
mod stay;
#[cfg(target_os = "linux")]
mod tpm;

/// A place where a node waits until the test lets it go on.
#[derive(Clone)]
pub(in crate::manager) struct Gate {
    point: &'static str,
    here: Arc<watch::Sender<bool>>,
    open: Arc<watch::Sender<bool>>,
}

static GATES: LazyLock<Mutex<HashMap<PathBuf, Gate>>> = LazyLock::new(Default::default);

pub(in crate::manager) async fn reached(data: &Path, point: &str) {
    let gate = GATES.lock().unwrap().get(data).filter(|g| g.point == point).cloned();
    if let Some(g) = gate {
        g.here.send_replace(true);
        let _ = g.open.subscribe().wait_for(|o| *o).await;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Wire {
    Up,
    /// Everything arrives, a moment later.
    Slow,
    /// Everything arrives these ms later, and meanwhile more can be sent, as between two places that are far from each other.
    Far(u64),
    /// Cut, and both ends notice.
    Cut,
    /// Nothing arrives and nobody is told.
    Silent,
}

struct Side {
    /// The ids that could be used again, on disk: whoever does this may die too.
    released: PathBuf,
    data: PathBuf,
    rt: Option<Tokio>,
    m: Option<Arc<Manager>>,
    tasks: Arc<Tasks>,
    port: u16,
    /// Instead of the qemu-img of this computer, from the next time that it opens.
    img: Option<PathBuf>,
}

impl Side {
    fn new(name: &str) -> Self {
        let data = std::env::temp_dir().join(format!("oxhive-move-{name}-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let mut s = Self { released: data.join("released"), tasks: Arc::new(Tasks::load(data.join("tasks.jsonl"))), data, rt: None, m: None, port: 0, img: None };
        s.open();
        s
    }

    fn open(&mut self) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build().unwrap();
        let (data, port, tasks, img) = (self.data.clone(), self.port, self.tasks.clone(), self.img.clone());
        let (m, port) = rt.block_on(async move {
            let accel = std::env::var("OXHIVE_TEST_ACCEL").unwrap_or("tcg".into());
            let mut tools = Tools::find(None).unwrap();
            if let Some(img) = img {
                (tools.img, tools.confine) = (img, crate::confine::Mode::Off);
            }
            let m = Manager::new(data.clone(), data.join("backups"), tools, vec![accel]).unwrap();
            if let Ok(socket) = std::env::var("OXHIVE_TEST_VOLUMES") {
                m.use_volumes(socket.into());
            }
            let me = Arc::downgrade(&m);
            m.on_release(Arc::new(move |id| {
                let kept = || data.join("vms").join(id.to_string()).exists() || me.upgrade().is_some_and(|m| m.create.try_lock().is_err());
                assert!(kept(), "the id was already free");
                use std::io::Write;
                Ok(writeln!(std::fs::File::options().create(true).append(true).open(data.join("released"))?, "{id}")?)
            }));
            let l = loop {
                match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                    Ok(l) => break l,
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            };
            let port = l.local_addr().unwrap().port();
            tokio::spawn(m.clone().serve_nodes(l, tasks.clone()));
            tokio::spawn(m.clone().follow_moves(tasks));
            (m, port)
        });
        (self.rt, self.m, self.port) = (Some(rt), Some(m), port);
    }

    /// Like killing the process: every task stops where it was, and QEMU does not notice.
    fn kill(&mut self) {
        GATES.lock().unwrap().remove(&self.data);
        self.m = None;
        self.rt.take().unwrap().shutdown_timeout(Duration::from_secs(5));
    }

    fn m(&self) -> &Arc<Manager> {
        self.m.as_ref().unwrap()
    }

    fn run<T>(&self, f: impl Future<Output = T>) -> T {
        self.rt.as_ref().unwrap().block_on(f)
    }

    fn gate(&self, point: &'static str) -> Gate {
        gate_at(&self.data, point)
    }

    fn dir(&self) -> PathBuf {
        self.data.join("vms").join(VM.to_string())
    }

    /// The QEMU of the machine, whether it is already part of the list or not.
    fn qemu(&self) -> Option<Runtime> {
        let read = |p: PathBuf| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let mut found = vec![read(self.dir().join("runtime.json"))];
        for f in std::fs::read_dir(self.data.join("moves")).into_iter().flatten().flatten() {
            found.push(read(f.path()).map(|v| v["runtime"].clone()));
        }
        found.into_iter().flatten().filter_map(|v| serde_json::from_value(v).ok()).find(|rt| is_alive(rt, false))
    }

    fn lose_power(&mut self) {
        self.kill();
        if let Some(rt) = self.qemu() {
            is_alive(&rt, true);
            // Windows lists it for a moment more, and after a power cut there is nothing to list.
            let pid = Pid::from_u32(rt.pid);
            until("its QEMU is gone", || System::new().refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing()) == 0);
        }
        for f in std::fs::read_dir(self.data.join("moves")).unwrap() {
            let path = f.unwrap().path();
            if path.extension().is_some_and(|x| x == "seal") {
                pact::new_seal(&path).unwrap();
            } else if path.extension().is_some_and(|x| x == "json") {
                let mut r: Record = serde_json::from_slice(&power::left(&path)).unwrap();
                r.boot = r.boot.map(|_| "before".into());
                std::fs::write(&path, serde_json::to_vec(&r).unwrap()).unwrap();
            }
        }
    }

    fn kill_qemu(&self) {
        is_alive(&self.qemu().expect("there is no QEMU to kill"), true);
    }

    /// What the machine is doing, asked through the server, or directly if the server is dead.
    async fn status(&self) -> Option<String> {
        let rt = self.qemu()?;
        let entry = self.m.as_ref().and_then(|m| m.entry(VM).ok().or_else(|| m.all_moves().iter().find_map(|x| x.arrival()).map(|a| a.entry.clone())));
        let v = match entry {
            Some(e) => e.qmp("query-status", None).await.ok()?,
            None if self.m.is_some() => return None,
            None => qmp::Connection::default().execute(&rt.qmp, "query-status", None).await.ok()?,
        };
        v["status"].as_str().map(Into::into)
    }

    /// What it is doing with the machine, for a test that fails: nothing here waits for long.
    fn account(&self) -> String {
        let Some(m) = &self.m else { return "its server is dead".into() };
        let mut all = vec![];
        let held = |what: &str, taken: bool| format!("{what} {}", if taken { "taken" } else { "free" });
        all.push(held("turn to create", m.create.try_lock().is_err()));
        let mut entries: Vec<_> = m.entry(VM).ok().into_iter().collect();
        for x in m.all_moves() {
            let step = serde_json::to_string(&*x.progress.lock().unwrap()).unwrap();
            all.push(format!("move {}: {step}, {}", serde_json::to_string(&x.stage()).unwrap(), held("its turn", x.turn.try_lock().is_err())));
            if let Some(a) = x.arrival() {
                entries.push(a.entry.clone());
                let asked = async {
                    match &mut *a.helper.lock().await {
                        Some(h) => format!("{:?}", h.exec("query-block-jobs", None).await),
                        None => "none".into(),
                    }
                };
                all.push(format!("auxiliary QEMU: {}", self.run(async { tokio::time::timeout(Duration::from_secs(6), asked).await }).unwrap_or("does not answer".into())));
            }
        }
        for e in entries {
            all.push(held("turn of the machine", e.op.try_lock().is_err()));
            for q in ["query-status", "query-migrate", "query-jobs", "query-block-jobs"].into_iter().filter(|_| e.runtime().is_some()) {
                let r = self.run(async { tokio::time::timeout(Duration::from_secs(6), e.qmp(q, None)).await });
                all.push(format!("{q}: {}", r.map_or("no answer".into(), |r| r.map_or_else(|e| e.message, |v| v.to_string()))));
            }
        }
        // The auxiliary one of the source only listens to the move, but it can be seen here, as a qemu-img that hangs.
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always));
        let ours = self.data.to_string_lossy();
        for p in sys.processes().values().filter(|p| p.thread_kind().is_none() && p.cmd().iter().any(|a| a.to_string_lossy().contains(&*ours))) {
            let args: Vec<_> = p.cmd().iter().take(8).map(|a| a.to_string_lossy()).collect();
            all.push(format!("process {} for {} s, {}: {}", p.pid(), p.run_time(), p.status(), args.join(" ")));
        }
        for dir in [self.dir(), self.data.join("moves")] {
            let names: Vec<_> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
            all.push(format!("{}: {}", dir.display(), names.join(" ")));
        }
        all.push(std::fs::read_to_string(self.dir().join("helper.log")).unwrap_or_default());
        all.join("\n  ")
    }

    fn has_machine(&self) -> bool {
        self.m().entry(VM).is_ok()
    }

    fn unsettled(&self) -> usize {
        self.m().all_moves().iter().filter(|m| !matches!(m.stage(), Started | Refused)).count()
    }

    fn number(&self) -> u32 {
        self.run(async {
            let v = self.m().entry(VM).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "xp /1wx 0x8000" }))).await.unwrap();
            let text = v.as_str().unwrap().to_string();
            u32::from_str_radix(text.split("0x").last().unwrap().trim(), 16).unwrap()
        })
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        // If QEMU ended by itself, it says why there.
        if std::thread::panicking() && let Ok(log) = std::fs::read_to_string(self.dir().join("qemu.log")) {
            eprintln!("{}: {log}", self.data.display());
        }
        if self.rt.is_some() {
            self.kill();
        }
        if let Some(rt) = self.qemu() {
            is_alive(&rt, true);
        }
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

/// The guests never rest: too many at once would slow down the tests of everything else.
static ROOM: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(3), std::sync::Condvar::new());
struct Room;

impl Room {
    fn take() -> Self {
        *ROOM.1.wait_while(ROOM.0.lock().unwrap(), |free| *free == 0).unwrap() -= 1;
        Self
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        *ROOM.0.lock().unwrap() += 1;
        ROOM.1.notify_one();
    }
}

struct Lab {
    a: Side,
    b: Side,
    wire: watch::Sender<Wire>,
    net: Tokio,
    /// Its guest looks at its TPM instead of writing to its disk.
    #[cfg(target_os = "linux")]
    keys: bool,
    /// Last, so that it is given back when the rest is closed.
    _room: Room,
}

impl Lab {
    /// Machine 100 on A, with two disks. All that goes to B crosses a wire that can be cut.
    fn new() -> Self {
        let _room = Room::take();
        let net = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (a, b) = (Side::new("a"), Side::new("b"));
        let (wire, state) = watch::channel(Wire::Up);
        let to = b.port;
        let port = net.block_on(async {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            tokio::spawn(async move {
                loop {
                    let Ok((s, _)) = l.accept().await else { continue };
                    tokio::spawn(carry_wire(s, to, state.clone()));
                }
            });
            port
        });
        let peer = |name: &str, s: &Side, address: Option<String>| Peer { name: name.into(), fingerprint: s.m().nodes.fingerprint.clone(), address };
        a.m().nodes.pair(peer("b", &b, Some(format!("127.0.0.1:{port}")))).unwrap();
        b.m().nodes.pair(peer("a", &a, None)).unwrap();
        let disk = |bus| NewDisk { size_gib: 1, bus, location: None, encrypted: None };
        let settings = json!({ "name": "lab", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "user" }], "autostart": { "order": 7 } });
        a.run(a.m().create(None, serde_json::from_value(settings).unwrap(), vec![disk(crate::model::Bus::Virtio), disk(crate::model::Bus::Sata)])).unwrap();
        let mut sector = [0; 512];
        sector[..GUEST.len()].copy_from_slice(&GUEST);
        sector[510..].copy_from_slice(&[0x55, 0xaa]);
        let raw = a.data.join("boot.raw");
        std::fs::write(&raw, sector).unwrap();
        std::fs::File::options().write(true).open(&raw).unwrap().set_len(1 << 30).unwrap();
        a.run(convert(a.m(), &raw, "raw", &disk_path(&a.dir(), 0), "qcow2"));
        std::fs::remove_file(raw).unwrap();
        // Its history of use, which stays behind.
        std::fs::write(a.dir().join("metrics.bin"), b"").unwrap();
        // It began without anybody, like any new one.
        std::fs::remove_file(&a.released).unwrap();
        Self {
            a, b, wire, net, _room,
            #[cfg(target_os = "linux")]
            keys: false,
        }
    }

    fn start(&self) {
        self.a.run(self.a.m().start(VM)).unwrap();
        until("the guest writes", || self.a.number() > 50);
    }

    /// So fast that what the guest changes is nothing, and QEMU stops it by itself. Without a
    /// limit of its own the memory goes slowly in the tests, and we choose the moment.
    fn fast_trip(&self) -> Trip {
        Trip { limit_mib: Some(1000), ..self.trip() }
    }

    fn trip(&self) -> Trip {
        Trip { node: self.b_print(), limit_mib: None, patience_secs: None, pause_ms: None, never_slow: false, location: None, disks: Some(Disks::Copy), anyway: false, lose: false, risk: false }
    }

    fn b_print(&self) -> String {
        serde_json::from_slice::<Value>(&std::fs::read(self.a.data.join("nodes.json")).unwrap()).unwrap()[0]["fingerprint"].as_str().unwrap().into()
    }

    /// How many times the access to its machine was forgotten at the source.
    fn released(&self) -> usize {
        std::fs::read_to_string(&self.a.released).map_or(0, |t| t.lines().count())
    }

    /// As the API does it.
    fn launch(&self, trip: Trip) -> u64 {
        let (m, tasks) = (self.a.m().clone(), self.a.tasks.clone());
        self.a.run(async move { tasks.spawn("migrate", Some(VM), "test", async move { m.migrate(VM, trip).await }) })
    }

    /// Waits until a move gets to a gate. If it ends before, or never gets there, it says all that is known of it.
    #[track_caller]
    fn reaches(&self, gate: &Gate, id: u64) {
        let since = Instant::now();
        loop {
            let t = self.a.tasks.get(id).unwrap();
            if *gate.here.borrow() {
                return;
            }
            if t.ended.is_some() || since.elapsed() > LONGEST {
                let how = if t.ended.is_some() { "ended" } else { "goes on" };
                let (state, text, secs) = (t.state, t.message.unwrap_or_default(), since.elapsed().as_secs_f32());
                panic!("the move {how} without getting to {:?}, after {secs:.1} s: {state:?} {text:?}\nsource: {}\ntarget: {}", gate.point, self.a.account(), self.b.account());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn result(&self, id: u64) -> (State, String) {
        until("the task ends", || self.a.tasks.get(id).unwrap().ended.is_some());
        let t = self.a.tasks.get(id).unwrap();
        (t.state, t.message.unwrap_or_default())
    }

    fn running(&self) -> usize {
        self.net.block_on(async { [self.a.status().await, self.b.status().await].iter().flatten().filter(|s| *s == "running").count() })
    }

    /// Everything the guest wrote is on the disk of the side that has the machine now, up to the
    /// number it has in memory.
    fn check_numbers(&self, side: &Side, at_least: u32) {
        #[cfg(target_os = "linux")]
        if self.keys {
            return tpm::check_keys(side, at_least);
        }
        let n = side.number();
        assert!(n >= at_least, "the machine went back from {at_least} to {n}");
        until("the guest goes on", || side.number() > n + 20);
        side.run(side.m().command(VM, "stop")).unwrap();
        let last = side.number();
        side.run(side.m().stop(VM)).unwrap();
        self.check_disk(side, last);
    }

    fn check_disk(&self, side: &Side, last: u32) {
        let raw = side.data.join("check.raw");
        let file = side.m().disk_file(&side.m().entry(VM).unwrap().vm(), 0).unwrap();
        side.run(convert(side.m(), &file, "qcow2", &raw, "raw"));
        let mut f = std::fs::File::open(&raw).unwrap();
        use std::io::{Read, Seek};
        f.seek(std::io::SeekFrom::Start(2048 * 512)).unwrap();
        let mut b = vec![0; last as usize * 512 + 512];
        f.read_exact(&mut b).unwrap();
        // The last one may not have reached the disk yet.
        for n in 1..last {
            let s = &b[n as usize * 512..][..512];
            assert!(s.chunks(4).all(|w| w == n.to_le_bytes()), "sector {n} of {last} contains {:?}", &s[..4]);
        }
        drop(f);
        std::fs::remove_file(raw).unwrap();
    }

    /// Exactly one side has the machine, nothing is pending and nothing is left behind.
    fn settled(&self) -> &Side {
        until("both sides agree", || {
            self.a.unsettled() == 0 && self.b.unsettled() == 0 && self.a.has_machine() != self.b.has_machine()
        });
        let (has, other) = if self.a.has_machine() { (&self.a, &self.b) } else { (&self.b, &self.a) };
        until("the other side is clean", || std::fs::read_dir(other.data.join("vms")).unwrap().count() == 0);
        until("the records are gone", || [&self.a, &self.b].iter().all(|s| std::fs::read_dir(s.data.join("moves")).unwrap().count() == 0));
        assert!(other.qemu().is_none(), "a QEMU was left behind");
        assert!(self.running() <= 1);
        let left: Vec<_> = std::fs::read_dir(has.dir()).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).filter(|n| !is_known(n)).collect();
        assert!(left.is_empty(), "{left:?}");
        has
    }

    /// The machine of a side has no trace of the move, so that it can go on with its life.
    fn check_clean(&self, side: &Side) {
        side.run(async {
            let e = side.m().entry(VM).unwrap();
            assert!(e.require_here().is_ok());
            assert_eq!(e.qmp("query-jobs", None).await.unwrap(), json!([]));
            let nodes = e.qmp("query-named-block-nodes", None).await.unwrap().to_string();
            assert!(!nodes.contains("moved") && !nodes.contains("mirror"), "{nodes}");
            // Nor what the move had told QEMU.
            let p = e.qmp("query-migrate-parameters", None).await.unwrap();
            for (name, usual) in [("max-bandwidth", 128 << 20), ("downtime-limit", 300), ("avail-switchover-bandwidth", 0), ("cpu-throttle-initial", 20), ("cpu-throttle-increment", 10)] {
                assert!(p.get(name).is_none_or(|v| v == usual), "{name}: {p}");
            }
        });
    }
}

async fn convert(m: &Manager, from: &Path, a: &str, to: &Path, b: &str) {
    qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), a.as_ref(), "-O".as_ref(), b.as_ref(), from.as_os_str(), to.as_os_str()]).await.unwrap();
}

async fn carry_wire(mut a: tokio::net::TcpStream, to: u16, mut state: watch::Receiver<Wire>) {
    if *state.borrow() == Wire::Cut {
        return;
    }
    let _ = state.wait_for(|s| *s != Wire::Silent).await;
    let Ok(mut b) = tokio::net::TcpStream::connect(("127.0.0.1", to)).await else { return };
    let mut watched = state.clone();
    let copy = async {
        let (mut ra, mut wa) = a.split();
        let (mut rb, mut wb) = b.split();
        let one = async |r: &mut tokio::net::tcp::ReadHalf<'_>, w: &mut tokio::net::tcp::WriteHalf<'_>, mut s: watch::Receiver<Wire>| {
            let (sent, mut arrives) = tokio::sync::mpsc::channel::<(tokio::time::Instant, Vec<u8>)>(256);
            let mut now = s.clone();
            let arrive = async {
                while let Some((at, bytes)) = arrives.recv().await {
                    tokio::time::sleep_until(at).await;
                    // What was on its way is lost as well.
                    if matches!(*now.borrow_and_update(), Wire::Silent | Wire::Cut) {
                        std::future::pending::<()>().await;
                    }
                    if w.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                let _ = w.shutdown().await;
            };
            let send = async move {
                let mut buf = vec![0; 1 << 16];
                while let Ok(n @ 1..) = r.read(&mut buf).await {
                    // What was on its way when the wire went silent is lost, not late.
                    let now = *s.borrow_and_update();
                    match now {
                        Wire::Silent => std::future::pending::<()>().await,
                        // Nothing sent after the cut arrives, even if this task hears of both at once.
                        Wire::Cut => return,
                        Wire::Slow => tokio::time::sleep(Duration::from_millis(40)).await,
                        Wire::Up | Wire::Far(_) => {}
                    }
                    let late = if let Wire::Far(ms) = now { Duration::from_millis(ms) } else { Duration::ZERO };
                    if sent.send((tokio::time::Instant::now() + late, buf[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
            };
            tokio::join!(send, arrive);
        };
        tokio::join!(one(&mut ra, &mut wb, state.clone()), one(&mut rb, &mut wa, state.clone()));
    };
    tokio::select! {
        _ = copy => {}
        _ = watched.wait_for(|s| *s == Wire::Cut) => {}
    }
}

/// Longer than any limit of a move, so that one that gets stuck fails with its own message.
const LONGEST: Duration = Duration::from_secs(240);

#[track_caller]
fn until(what: &str, mut f: impl FnMut() -> bool) {
    let since = Instant::now();
    // Its start is not what these tests look at. With UEFI, inside of two machines and with an AMD, it takes some minutes.
    let longest = if what == "the guest writes" { LONGEST * 4 } else { LONGEST };
    while !f() {
        assert!(since.elapsed() < longest, "waited too long until {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn moves_a_running_machine_that_never_stops_writing() {
    let lab = Lab::new();
    lab.start();
    let check = lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap();
    assert_eq!((&check["reasons"], &check["live"]), (&json!([]), &json!(true)), "{check}");
    let macs = lab.a.m().view(VM).unwrap().macs;
    let before = lab.a.number();
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!(state, State::Ok, "{text}");
    assert!(text.contains("stopped for"), "{text}");
    println!("{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    let v = lab.b.m().view(VM).unwrap();
    assert_eq!((v.macs, v.status.as_str(), v.vm.settings.autostart.map(|a| a.order)), (macs, "running", Some(7)));
    lab.check_clean(&lab.b);
    let told = lab.b.tasks.list().into_iter().filter(|t| t.action == "receive machine");
    assert_eq!(told.map(|t| (t.vm, t.message)).collect::<Vec<_>>(), [(Some(VM), Some("From a".into()))]);
    lab.check_numbers(&lab.b, before);
    // It is a machine like any other: it starts again there.
    lab.b.run(lab.b.m().start(VM)).unwrap();
}

/// One that comes from its number, as those of before, and one of its own. There is no bridge here to start on, so it goes back behind NAT with it.
#[test]
fn the_addresses_of_its_cards_go_with_it() {
    let lab = Lab::new();
    let with = |second: Value| crate::model::Settings { networks: serde_json::from_value(json!([{ "slot": 0, "mode": "user" }, second])).unwrap(), ..lab.a.m().view(VM).unwrap().vm.settings };
    for second in [json!({ "slot": 1, "mode": "bridge", "bridge": "br0" }), json!({ "slot": 1, "mode": "user" })] {
        lab.a.run(lab.a.m().update(VM, with(second), false)).unwrap();
    }
    let macs = lab.a.m().view(VM).unwrap().macs;
    assert!(macs[0].starts_with("52:54:00:") && macs[1].starts_with("56:6f:"), "{macs:?}");
    lab.start();
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!(state, State::Ok, "{text}");
    assert_eq!(lab.b.m().view(VM).unwrap().macs, macs);
}

#[test]
fn what_was_guaranteed_goes_with_it_only_where_it_can_be_kept() {
    let lab = Lab::new();
    lab.start();
    let (a, b) = (lab.a.m(), lab.b.m());
    let settings = |r: Value| crate::model::Settings { resources: serde_json::from_value(r).unwrap(), ..a.view(VM).unwrap().vm.settings };
    lab.a.run(a.update(VM, settings(json!({ "cpu_guaranteed": 50 })), false)).unwrap();
    let room = b.room().cpu;
    // Something else that is arriving there at the same time.
    b.pretend_starting(900, room - 49);
    let check = |anyway| lab.a.run(a.check_trip(VM, &lab.b_print(), None, Some(Disks::Copy), anyway)).unwrap()["reasons"].to_string();
    assert!(check(false).contains("could not keep") && check(false).contains("0.5 cores"), "{}", check(false));
    assert_eq!(check(true), "[]", "whoever empties a node takes it anywhere");
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Error && text.contains("could not keep"), "{text}");
    b.pretend_starting(900, room - 50);
    let task = lab.launch(lab.trip());
    until("it arrives", || b.arriving_running().len() == 1);
    // It counts from the beginning, and once.
    assert_eq!(b.loads().iter().filter(|(id, l)| *id == VM && l.promise.cpu == 50).count(), 1);
    let (state, text) = lab.result(task);
    assert_eq!(state, State::Ok, "{text}");
    assert_eq!(b.loads().iter().filter(|(id, _)| *id == VM).count(), 1);
    assert_eq!(b.view(VM).unwrap().vm.settings.resources.unwrap().cpu_guaranteed, Some(50));
    lab.b.run(b.stop(VM)).unwrap();
}

/// Another "drive" of a side, outside its data folder.
struct Drive(PathBuf);

impl Drive {
    fn new(s: &Side) -> Self {
        let path = s.data.with_extension("drive");
        std::fs::create_dir(&path).unwrap();
        s.run(s.m().add_location("fast", path.to_str().unwrap())).unwrap();
        Self(path)
    }

    fn disks(&self) -> usize {
        let servers = std::fs::read_dir(self.0.join("oxhive-disks")).unwrap().flatten();
        servers.flat_map(|s| std::fs::read_dir(s.path()).unwrap().flatten()).filter(|f| f.path().extension().is_some_and(|x| x == "qcow2")).count()
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Everything arrives in the data folder, whole, and nothing stays in the locations of the source,
/// also when its server dies just before cleaning them.
fn from_another_location(live: bool, dies: Option<&'static str>) {
    let mut lab = Lab::new();
    let drive = Drive::new(&lab.a);
    // Also at the target, so that the name would mean something there.
    let other = Drive::new(&lab.b);
    let (m, fast) = (lab.a.m().clone(), || Some("fast".to_string()));
    // 100 becomes a linked copy of 200, with its first disk far from that of its template.
    let new = |v: Value| serde_json::from_value(v).unwrap();
    lab.a.run(async {
        m.clone_vm(VM, new(json!({ "id": 200, "name": "template" }))).await.unwrap();
        m.set_template(200, true).await.unwrap();
        m.delete(VM).await.unwrap();
        m.clone_vm(200, new(json!({ "id": VM, "name": "lab", "linked": true, "locations": ["fast", null] }))).await.unwrap();
    });
    assert_eq!(drive.disks(), 1);
    let mut last = 0;
    if live {
        lab.start();
        // And it has changed place while it ran.
        lab.a.run(m.move_disk(VM, 0, None)).unwrap();
        lab.a.run(m.move_disk(VM, 0, fast())).unwrap();
        last = lab.a.number();
    }
    drop(m);
    let gate = dies.map(|point| lab.a.gate(point));
    let task = lab.launch(lab.trip());
    if let Some(g) = gate {
        lab.reaches(&g, task);
        lab.a.kill();
        assert_eq!(drive.disks(), 1, "it is not deleted before the machine is gone from the list");
        lab.a.open();
    } else {
        let (state, text) = lab.result(task);
        assert_eq!(state, State::Ok, "{text}");
    }
    until("both sides agree", || lab.a.unsettled() == 0 && lab.b.unsettled() == 0 && lab.b.has_machine() && !lab.a.has_machine());
    until("the location is clean", || { lab.a.run(lab.a.m().clean_leftovers()); drive.disks() == 0 });
    assert_eq!(other.disks(), 0);
    let vm = lab.b.m().view(VM).unwrap().vm;
    assert!(vm.disks.iter().all(|d| d.place.is_none()) && vm.disks.len() == 2);
    for i in 0..2 {
        assert_eq!(lab.b.run(storage::made_from(&disk_path(&lab.b.dir(), i))).unwrap(), None, "it does not depend on what stayed behind");
    }
    // The template is free, and as it was.
    let template = lab.a.m().clone();
    assert_eq!(lab.a.run(template.links(200)).unwrap()["machines"], json!([]));
    assert!(disk_path(&lab.a.data.join("vms/200"), 0).exists() && disk_path(&lab.a.data.join("vms/200"), 1).exists());
    if !live {
        lab.b.run(lab.b.m().start(VM)).unwrap();
        until("the guest writes", || lab.b.number() > 50);
    }
    lab.check_numbers(&lab.b, last);
    lab.b.run(lab.b.m().move_disk(VM, 0, fast())).unwrap();
    assert_eq!(other.disks(), 1, "and it can go to a location of its new node");
}

#[test]
fn a_running_machine_leaves_its_location() {
    from_another_location(true, None);
}

#[test]
fn a_stopped_machine_leaves_its_location() {
    from_another_location(false, None);
}

#[test]
fn a_dead_source_still_cleans_its_locations() {
    from_another_location(true, Some("source told"));
    from_another_location(true, Some("source moved"));
    from_another_location(false, Some("source gone"));
}

/// Armed or promised, but not told to start: the source still has it all, also elsewhere.
#[test]
fn a_promised_machine_keeps_its_disks_and_its_people() {
    for (point, dies) in [("source promised", KillSource), ("source ready", KillSource), ("source stopped", KillTarget)] {
        println!("{dies:?} at {point}");
        let mut lab = Lab::new();
        let drive = Drive::new(&lab.a);
        lab.a.run(lab.a.m().move_disk(VM, 1, Some("fast".into()))).unwrap();
        lab.start();
        let gate = lab.a.gate(point);
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        // Nobody takes its disks there for something left over, although it is not on the list yet.
        assert!(!lab.b.has_machine() && lab.b.m().arriving().iter().any(|v| v.id == VM && v.disks.iter().all(|d| d.place.is_none())));
        lab.b.run(lab.b.m().clean_leftovers());
        assert!((0..2).all(|i| disk_path(&lab.b.dir(), i).exists()));
        assert_eq!((lab.released(), drive.disks()), (0, 1));
        let before = lab.a.number();
        let side = if dies == KillSource { &mut lab.a } else { &mut lab.b };
        side.kill();
        gate.open.send_replace(true);
        std::thread::sleep(Duration::from_secs(1));
        side.open();
        assert!(std::ptr::eq(lab.settled(), &lab.a));
        lab.a.run(lab.a.m().clean_leftovers());
        assert_eq!((lab.released(), drive.disks()), (0, 1));
        assert!(lab.a.m().view(VM).unwrap().vm.disks[1].place.is_some());
        until("it runs", || lab.running() == 1);
        lab.check_numbers(&lab.a, before);
    }
}

/// QEMU stops by itself a machine that changes nothing, as soon as its memory is there.
#[test]
fn an_idle_machine_does_not_wait_stopped_for_a_slow_drive() {
    // On this same computer: with quick drives, and recording it when the machine is already stopped.
    let (held, late) = (idle_moves(None), idle_moves(Some(When::Late)));
    println!("ahead: {held:?}\nlate: {late:?}");
    assert!(late[3].0 > late[0].0 + DRIVE, "it is not seen here that it waits stopped");
    for (stopped, text) in &held[1..] {
        assert!(*stopped < held[0].0 + DRIVE / 2, "it waited stopped for a drive, and with quick ones it is {} ms: {text}", held[0].0);
    }
}

/// With more than what is always recorded ahead, and the end of its memory empty: nothing holds that back.
#[test]
fn a_large_idle_machine_does_not_wait_stopped_for_a_slow_drive() {
    let go = |slow, when| { let lab = Lab::new(); idle_move(&lab, Trip { limit_mib: Some(100), ..lab.trip() }, NOISE, 1536, (slow, slow), when) };
    let (quick, slow, before) = (go(false, None), go(true, None), go(true, Some(When::LastSecond)));
    println!("quick: {quick:?}\nslow: {slow:?}\nrecorded in the last second: {before:?}");
    assert!(before.0 > quick.0 + DRIVE / 2, "it is not seen here that it waits stopped");
    assert!(slow.0 < quick.0 + DRIVE / 2, "it waited stopped for a drive, and with quick ones it is {} ms: {}", quick.0, slow.1);
    // Its empty end does not go by between two looks, before anything is ready. On a busy computer one look may come too late: not two times.
    let known = |r: &(u64, String)| r.1.contains("were expected");
    for (first, drives) in [(quick, false), (slow, true)] {
        if !known(&first) {
            let again = go(drives, None);
            assert!(known(&again), "{first:?}\n{again:?}");
        }
    }
}

/// What the slow drives of the idle moves take, in ms.
const DRIVE: u64 = 1500;
/// cli; again: hlt; jmp again
const IDLE: &[u8] = &[0xfa, 0xf4, 0xeb, 0xfd];
/// The same after filling 64 MiB from 16 MiB on with what cannot be made smaller, so that the speed is known. In 32 bits.
const NOISE: &[u8] = &[
    0xfa, 0x31, 0xc0, 0x8e, 0xd8, 0xe4, 0x92, 0x0c, 0x02, 0xe6, 0x92, 0x0f, 0x01, 0x16, 0x67, 0x7c, 0x0f, 0x20, 0xc0, 0x0c, 0x01, 0x0f, 0x22, 0xc0, 0xea, 0x1d, 0x7c, 0x08, 0x00,
    0x66, 0xb8, 0x10, 0x00, 0x8e, 0xd8, 0x8e, 0xc0, 0xbf, 0x00, 0x00, 0x00, 0x01, 0xb9, 0x00, 0x00, 0x00, 0x01, 0xb8, 0x01, 0x00, 0x00, 0x00, // edi = 16 MiB, ecx = 16 Mi, eax = 1
    0x89, 0xc2, 0xc1, 0xe2, 0x0d, 0x31, 0xd0, 0x89, 0xc2, 0xc1, 0xea, 0x11, 0x31, 0xd0, 0x89, 0xc2, 0xc1, 0xe2, 0x05, 0x31, 0xd0, 0xab, 0xe2, 0xe8, // xorshift; stosd; loop
    0xf4, 0xeb, 0xfd, // hlt; jmp
    0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0x9a, 0xcf, 0, 0xff, 0xff, 0, 0, 0, 0x92, 0xcf, 0, 0x17, 0, 0x4f, 0x7c, 0, 0, // descriptors
];

/// The same as `NOISE`, but at the end it changes a page every some ms, as a system with nothing to do.
fn ticks() -> Vec<u8> {
    let mut code = NOISE.to_vec();
    // jmp to the end; again: ecx = 32 Mi; loop; inc [0x9000]; jmp again
    code[0x4c..0x4f].copy_from_slice(&[0xeb, 0x1f, 0x90]);
    code.extend([0xb9, 0, 0, 0, 2, 0xe2, 0xfe, 0xff, 5, 0, 0x90, 0, 0, 0xeb, 0xf1]);
    code
}

/// QEMU stops a machine as soon as nothing is left, and it may be asked too late. Then nobody has flushed its disks nor
/// measured anything, and it is stopped for as long as that takes, whatever was asked for.
#[test]
fn a_machine_that_changes_little_is_not_stopped_without_measuring() {
    let go = |when| { let lab = Lab::new(); idle_move(&lab, Trip { limit_mib: Some(100), ..lab.trip() }, &ticks(), 256, (false, false), Some(when)).1 };
    let before = go(When::Abrupt);
    assert!(before.contains("it was not known before"), "it is not seen here that QEMU stops it by itself: {before}");
    for _ in 0..3 {
        let text = go(When::SlowLooks);
        assert!(text.contains("were expected"), "{text}");
    }
}

/// QEMU could stop it before anybody measures again, so meanwhile the end of its memory is not let go.
#[test]
fn a_machine_waits_running_for_disks_that_take_longer_than_what_is_allowed() {
    let lab = Lab::new();
    let until = Instant::now() + Duration::from_secs(20);
    FLUSH.lock().unwrap().push((lab.a.data.clone(), until, 3000.0));
    let (_, text) = idle_move(&lab, Trip { pause_ms: Some(1000), ..lab.trip() }, &ticks(), 256, (false, false), Some(When::SlowLooks));
    assert!(Instant::now() > until && text.contains("were expected"), "{text}");
}

/// Sixty-four MiB filled as in `NOISE`, and then a page after another of the first 48 changes without rest.
fn restless() -> Vec<u8> {
    let mut code = NOISE.to_vec();
    // jmp to the end; edi = 16 MiB; again: inc [edi]; edi += 4096; until 64 MiB, again; jmp to the beginning
    code[0x4c..0x4f].copy_from_slice(&[0xeb, 0x1f, 0x90]);
    code.extend([0xbf, 0, 0, 0, 1, 0xff, 7, 0x81, 0xc7, 0, 0x10, 0, 0, 0x81, 0xff, 0, 0, 0, 4, 0x72, 0xf0, 0xeb, 0xe9]);
    code
}

/// What the page has: for how long it may be stopped, and for how long it would be.
fn waits(lab: &Lab) -> (Option<u64>, Option<u64>) {
    let v = lab.a.m().entry(VM).unwrap().migration(lab.a.m()).unwrap_or_default();
    (v["pause_ms"].as_u64(), v["would_ms"].as_u64())
}

/// Whoever moves it does not have to cancel it and begin again.
#[test]
fn a_longer_pause_is_accepted_while_it_waits_for_its_disks() {
    let lab = Lab::new();
    lab.start();
    let allow = |ms| lab.a.m().allow_pause(VM, ms);
    assert!(allow(5000).unwrap_err().message.contains("not being moved"));
    let before = lab.a.number();
    let end = Instant::now() + Duration::from_secs(150);
    FLUSH.lock().unwrap().push((lab.a.data.clone(), end, 3000.0));
    let id = lab.launch(Trip { pause_ms: Some(1000), ..lab.trip() });
    until("it says how long it would be stopped", || waits(&lab).1.is_some());
    let (longest, would) = waits(&lab);
    assert!(longest == Some(1000) && would.is_some_and(|ms| (3000..10_000).contains(&ms)), "{longest:?} {would:?}");
    for ms in [199, 10_001] {
        assert!(allow(ms).unwrap_err().message.contains("longest pause"));
    }
    assert!(allow(1000).unwrap_err().message.contains("already"));
    // Longer, and not enough: it goes on waiting, and says it again.
    allow(1500).unwrap();
    assert_eq!(waits(&lab).1, None);
    until("it says it again", || waits(&lab).1.is_some());
    assert_eq!(waits(&lab).0, Some(1500));
    allow(9000).unwrap();
    let (state, text) = lab.result(id);
    assert!(state == State::Ok && Instant::now() < end, "it did not go when it was accepted: {text}");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    lab.check_numbers(&lab.b, before);
}

/// One that changes its memory faster than it is copied never gets to 300 ms, and it gets to what the page proposes.
#[test]
fn a_longer_pause_is_accepted_for_a_memory_that_never_rests() {
    let lab = Lab::new();
    boot(&lab, &restless(), 256);
    let id = lab.launch(Trip { limit_mib: Some(50), never_slow: true, ..lab.trip() });
    until("it says how long it would be stopped", || waits(&lab).1.is_some());
    let (longest, would) = waits(&lab);
    println!("{longest:?} ms allowed, and it would be stopped for {would:?}");
    // Its own 256 MiB and little more, not the place for what may be added.
    let all = lab.a.m().entry(VM).unwrap().migration(lab.a.m()).unwrap()["total"].as_u64().unwrap() >> 20;
    assert!((200..400).contains(&all), "it says that it copies {all} MiB");
    // 48 MiB at 50 MiB each second.
    assert!(would.is_some_and(|ms| (600..5000).contains(&ms)), "{would:?}");
    lab.a.m().allow_pause(VM, (would.unwrap() * 13).div_ceil(1000) * 100).unwrap();
    let since = Instant::now();
    let (state, text) = lab.result(id);
    println!("{} s after it was accepted: {text}", since.elapsed().as_secs());
    assert!(state == State::Ok && since.elapsed() < Duration::from_secs(60), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
}

#[test]
fn what_a_pause_would_be_is_the_least_of_each_while() {
    let (mut need, t) = (Need::default(), Instant::now());
    let mut see = |ms, at| { need.see(ms, t + Duration::from_millis(at)); need.told };
    assert_eq!([see(900.0, 0), see(400.0, 1000), see(700.0, 1999)], [None; 3]);
    assert_eq!([see(800.0, 2000), see(950.0, 2100), see(600.0, 4000)], [Some(400.0); 3]);
    assert_eq!(see(990.0, 4200), Some(600.0));
}

/// Before the move, because then it can still be chosen.
#[test]
fn an_old_qemu_is_told_before() {
    let lab = Lab::new();
    lab.start();
    let ask = || lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap();
    assert!(ask()["note"].is_null(), "{}", ask());
    WHEN.lock().unwrap().push((lab.a.data.clone(), When::Old));
    let r = ask();
    assert!(r["note"].as_str().is_some_and(|n| n.contains("older than 8.2")) && r["reasons"] == json!([]), "{r}");
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && text.contains("The machine was stopped for"), "{text}");
}

/// It would lose a write of the guest without a word.
#[test]
fn a_qemu_that_loses_writes_copies_nothing_while_the_machine_runs() {
    let lab = Lab::new();
    let drive = Drive::new(&lab.a);
    let pretend = |v: [u32; 3], package: &str| {
        let v = json!({ "qemu": { "major": v[0], "minor": v[1], "micro": v[2] }, "package": package });
        flaws::PRETEND.lock().unwrap().push((lab.a.data.clone(), v));
    };
    pretend([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.18");
    let m = lab.a.m().clone();
    let fast = || Some("fast".to_string());
    // Off nobody writes, whatever the version.
    lab.a.run(m.move_disk(VM, 0, fast())).unwrap();
    lab.a.run(m.move_disk(VM, 0, None)).unwrap();
    lab.start();
    let ask = || lab.a.run(m.check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap();
    let known = |text: &str| text.contains("can lose") && text.contains("1:8.2.2+ds-0ubuntu1.19 or later") && text.contains("stop the machine and start it again");
    let v = ask();
    assert!(known(&v["reasons"].to_string()) && v["risk"].is_null(), "{v}");
    // What is known is not accepted by anybody.
    for risk in [false, true] {
        let (state, text) = lab.result(lab.launch(Trip { risk, ..lab.trip() }));
        assert!(state == State::Error && known(&text), "{text}");
        let text = lab.a.run(m.move_disk_knowing(VM, 0, fast(), risk)).unwrap_err().message;
        assert!(known(&text), "{text}");
    }
    assert_eq!((drive.disks(), lab.running()), (0, 1), "nothing was begun");
    pretend([10, 1, 0], "qemu-kvm-10.1.0-9.el10");
    let v = ask();
    assert!(v["reasons"] == json!([]) && v["risk"].as_str().is_some_and(|r| r.contains("not known")), "{v}");
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Error && text.contains("if that is accepted"), "{text}");
    let text = lab.a.run(m.move_disk(VM, 0, fast())).unwrap_err().message;
    assert!(text.contains("if that is accepted"), "{text}");
    lab.a.run(m.move_disk_knowing(VM, 0, fast(), true)).unwrap();
    let before = lab.a.number();
    let (state, text) = lab.result(lab.launch(Trip { risk: true, ..lab.trip() }));
    assert_eq!(state, State::Ok, "{text}");
    drop(m);
    lab.check_numbers(lab.settled(), before);
}

/// Of an idle machine, with such a drive in no node, in one, in the other and in both.
fn idle_moves(when: Option<When>) -> Vec<(u64, String)> {
    let go = |slow| { let lab = Lab::new(); idle_move(&lab, lab.fast_trip(), IDLE, 64, slow, when) };
    [(false, false), (true, false), (false, true), (true, true)].map(go).into()
}

/// Starts the machine with this code in the first sector of its disk.
fn boot(lab: &Lab, code: &[u8], memory_mib: u64) {
    let m = lab.a.m();
    let mut sector = vec![0; 512];
    sector[..code.len()].copy_from_slice(code);
    sector[510..].copy_from_slice(&[0x55, 0xaa]);
    let raw = lab.a.data.join("idle.raw");
    std::fs::write(&raw, &sector).unwrap();
    std::fs::File::options().write(true).open(&raw).unwrap().set_len(1 << 30).unwrap();
    let e = m.entry(VM).unwrap();
    lab.a.run(convert(m, &raw, "raw", &m.disk_file(&e.vm(), 0).unwrap(), "qcow2"));
    let mut vm = e.vm();
    vm.settings.memory_mib = memory_mib;
    m.save(&e, vm).unwrap();
    lab.a.run(m.start(VM)).unwrap();
    // The BIOS still changes the memory until it gives way.
    std::thread::sleep(Duration::from_secs(5));
}

/// How long it was stopped, in ms, and what its task said.
fn idle_move(lab: &Lab, trip: Trip, code: &[u8], memory_mib: u64, (here, there): (bool, bool), when: Option<When>) -> (u64, String) {
    WHEN.lock().unwrap().extend(when.map(|w| (lab.a.data.clone(), w)));
    boot(lab, code, memory_mib);
    let all = [(here, &lab.a), (there, &lab.b)];
    SLOW.lock().unwrap().extend(all.iter().filter(|(s, _)| *s).map(|(_, s)| (s.data.clone(), Duration::from_millis(DRIVE))));
    let (state, text) = lab.result(lab.launch(trip));
    SLOW.lock().unwrap().retain(|(d, _)| all.iter().all(|(_, s)| s.data != *d));
    println!("{memory_mib} MiB, slow promise {here}, slow target {there}, {when:?}: {text}");
    assert_eq!(state, State::Ok, "{text}");
    let ms = text.split("stopped for ").nth(1).and_then(|t| t.split(' ').next()).unwrap().parse().unwrap();
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    let slowed: Vec<_> = SLOWED.lock().unwrap().iter().filter(|(d, _)| *d == lab.a.data).map(|(_, l)| *l).collect();
    assert!(slowed.is_empty(), "a machine that changes nothing was slowed down: {slowed:?} %");
    (ms, text)
}

/// A promise made before any memory was sent is not left behind.
#[test]
fn a_move_cancelled_once_promised_leaves_nothing_recorded() {
    let lab = Lab::new();
    lab.start();
    let (gate, before) = (lab.a.gate("source promised"), lab.a.number());
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let records = |s: &Side| std::fs::read_dir(s.data.join("moves")).unwrap().count();
    assert!(records(&lab.a) > 0 && records(&lab.b) > 0);
    lab.a.m().cancel_migration(VM).unwrap();
    let since = Instant::now();
    gate.open.send_replace(true);
    assert_eq!(lab.result(id).0, State::Error);
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    println!("nothing recorded in either after {} ms", since.elapsed().as_millis());
    lab.check_clean(&lab.a);
    // And it can be moved.
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!(state, State::Ok, "{text}");
    lab.check_numbers(lab.settled(), before);
}

#[test]
fn the_clock_is_put_right_after_arriving() {
    use crate::agent::{Line, fake::{Agent, Mood}};
    let lab = Lab::new();
    lab.start();
    let gate = lab.a.gate("source promised");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let agent = lab.b.run(Agent::new(Mood::Good));
    let there = lab.b.m().all_moves()[0].arrival().unwrap().entry.clone();
    *there.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
    assert!(!agent.saw("guest-set-time"));
    gate.open.send_replace(true);
    assert_eq!(lab.result(id).0, State::Ok);
    until("its clock is right", || agent.saw("guest-set-time"));
}

/// It begins without anybody where it arrives, only once: whoever is given it there keeps it.
#[test]
fn an_arrival_begins_without_anybody_and_only_once() {
    let mut lab = Lab::new();
    lab.start();
    let began = |s: &Side| std::fs::read_to_string(&s.released).map_or(0, |t| t.lines().count());
    assert_eq!((began(&lab.a), began(&lab.b)), (0, 0));
    let id = lab.launch(lab.fast_trip());
    assert_eq!(lab.result(id).0, State::Ok);
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    assert_eq!((began(&lab.a), began(&lab.b)), (1, 1), "it left one and began at the other");
    lab.b.kill();
    lab.b.open();
    assert!(lab.b.has_machine());
    assert_eq!(began(&lab.b), 1, "not again after a restart");
}

#[test]
fn an_arrival_is_told_once_whoever_finishes_it() {
    let lab = Lab::new();
    lab.start();
    let gate = lab.a.gate("source told");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let told = || lab.b.tasks.list().iter().filter(|t| t.action == "receive machine").count();
    until("the target finishes by itself", || told() == 1);
    gate.open.send_replace(true);
    assert_eq!(lab.result(id).0, State::Ok);
    lab.settled();
    assert_eq!(told(), 1);
}

/// The drive stops answering when qemu-img reads the disk: it waits for ever, and nobody can cancel the move yet.
#[cfg(unix)]
#[test]
fn a_drive_that_does_not_answer_does_not_keep_the_machine() {
    use std::os::unix::fs::PermissionsExt;
    let mut lab = Lab::new();
    let img = lab.a.data.join("silent-img");
    std::fs::write(&img, "#!/bin/sh\nexec tail -f \"$0\"\n").unwrap();
    std::fs::set_permissions(&img, std::fs::Permissions::from_mode(0o755)).unwrap();
    lab.a.kill();
    lab.a.img = Some(img.clone());
    lab.a.open();
    let waits = || {
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always));
        sys.processes().values().any(|p| p.cmd().iter().any(|a| *a == *img.as_os_str()))
    };
    let since = Instant::now();
    let id = lab.launch(lab.trip());
    until("it reads the disk", waits);
    assert!(lab.a.m().entry(VM).unwrap().op.try_lock().is_err());
    let (state, text) = lab.result(id);
    assert!(state == State::Error && text.contains("disk-0.qcow2 does not answer"), "{text}");
    assert!((LOOK..LOOK * 3).contains(&since.elapsed()), "{:?}", since.elapsed());
    until("nothing of it is left", || !waits());
    assert_eq!((lab.a.unsettled(), lab.b.unsettled(), lab.b.has_machine()), (0, 0, false));
    // It is as free as before.
    lab.start();
}

/// A busy node may need long to open its auxiliary QEMU and the disks of the other side.
#[test]
fn a_source_that_takes_long_to_prepare_is_waited_for() {
    for live in [false, true] {
        let lab = Lab::new();
        if live {
            lab.start();
        }
        let gate = lab.a.gate("source prepared");
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        std::thread::sleep(SILENCE + Duration::from_secs(3));
        gate.open.send_replace(true);
        let (state, text) = lab.result(id);
        assert_eq!(state, State::Ok, "running: {live}. {text}");
        assert!(std::ptr::eq(lab.settled(), &lab.b));
    }
}

/// One that says nothing more is still given up in the same time, and the machine stays.
#[test]
fn a_source_that_goes_silent_while_it_prepares_is_not_waited_for() {
    let lab = Lab::new();
    let gate = lab.a.gate("source prepared");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    assert_eq!(lab.b.m().all_moves().len(), 1);
    let since = Instant::now();
    lab.wire.send_replace(Wire::Silent);
    until("the target gives it up", || lab.b.m().all_moves().is_empty());
    assert!(since.elapsed() < SILENCE + BEAT + Duration::from_secs(4), "{:?}", since.elapsed());
    gate.open.send_replace(true);
    lab.wire.send_replace(Wire::Up);
    assert_eq!(lab.result(id).0, State::Error);
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.start();
}

/// QEMU 8.2.2 hung when a mirror began or ended while another one copied what the guest wrote.
#[test]
fn a_machine_that_writes_to_several_disks_stays_whole_when_its_move_is_undone() {
    let lab = Lab::new();
    lab.start();
    let e = lab.a.m().entry(VM).unwrap();
    lab.a.run(async { e.qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk1 \"write -P 7 0 50M\"" }))).await.unwrap() });
    let (qemu, mut halted) = (lab.a.qemu().unwrap().pid, 0);
    for turn in 0..12u64 {
        lab.wire.send_replace(Wire::Slow);
        let id = lab.launch(lab.trip());
        until("the disks are copied", || {
            let ended = lab.a.tasks.get(id).unwrap();
            assert!(ended.ended.is_none(), "{:?}", ended.message);
            let m = lab.a.m().entry(VM).unwrap().moving.lock().unwrap().clone();
            m.is_some_and(|m| m.progress.lock().unwrap().phase == "disks")
        });
        std::thread::sleep(Duration::from_millis(turn * 70));
        match turn % 3 {
            0 => drop(lab.wire.send_replace(Wire::Cut)),
            1 => drop(lab.wire.send_replace(Wire::Silent)),
            _ => lab.a.m().cancel_migration(VM).unwrap(),
        }
        let (state, text) = lab.result(id);
        println!("{turn}: {text}");
        assert!(state == State::Error && text.contains("as it was"), "{text}");
        halted += text.contains("It was stopped for") as u32;
        lab.wire.send_replace(Wire::Up);
        assert!(std::ptr::eq(lab.settled(), &lab.a));
        lab.check_clean(&lab.a);
        assert_eq!(lab.a.qemu().map(|q| q.pid), Some(qemu), "the same process goes on");
        let n = lab.a.number();
        until("the guest goes on", || lab.a.number() > n + 5);
    }
    let version = lab.a.run(async { e.qmp("query-version", None).await.unwrap() });
    assert_eq!(halted > 0, is_fragile(&version), "{halted} times with {version}");
    let n = lab.a.number();
    lab.check_numbers(&lab.a, n);
}

/// A disk that is written without rest may never have a moment with nothing left to copy, and a slow node finds fewer (docs/LIMITS.md).
/// Then the move is given up. It has these two endings and no other, and nothing is lost in either.
#[test]
fn a_machine_that_writes_to_several_disks_moves_or_stays_whole_and_says_why() {
    let lab = Lab::new();
    lab.start();
    // QEMU says in its log what came of it.
    let ask = |s: &Side, line: &str| {
        let (e, log) = (s.m().entry(VM).unwrap(), s.m().vm_dir(VM).join("qemu.log"));
        let before = std::fs::read(&log).unwrap_or_default().len();
        s.run(async { e.qmp("human-monitor-command", Some(json!({ "command-line": format!("qemu-io disk1 \"{line}\"") }))).await.unwrap() });
        String::from_utf8_lossy(&std::fs::read(&log).unwrap()[before..]).into_owned()
    };
    let wrote = ask(&lab.a, "write -P 7 0 50M");
    assert!(wrote.contains("wrote 52428800/52428800"), "{wrote}");
    let (n, qemu) = (lab.a.number(), lab.a.qemu().unwrap().pid);
    // Less than the usual one, or its end would not be seen here in a slow node.
    let (state, text) = lab.result(lab.launch(Trip { patience_secs: Some(60), ..lab.trip() }));
    println!("{state:?}: {text}");
    let side = if state == State::Ok { &lab.b } else {
        assert!(text.contains("The machine writes to its disks without rest") && text.contains("The machine stays on this node, as it was"), "{text}");
        assert_eq!(lab.a.qemu().map(|q| q.pid), Some(qemu), "the same process goes on");
        &lab.a
    };
    assert!(std::ptr::eq(lab.settled(), side));
    lab.check_clean(side);
    let read = ask(side, "read -P 7 0 50M");
    assert!(read.contains("read 52428800/52428800") && !read.contains("verification failed"), "{read}");
    lab.check_numbers(side, n);
}

/// How a machine that writes to its disks without rest moves with some delay each way, to compare one version with another. It says it, and
/// what it asks for is only that nothing be lost and that it runs in one place.
#[test]
#[ignore = "a measure, of some minutes"]
fn how_a_machine_that_never_stops_writing_moves_with_a_delay() {
    let times = std::env::var("OXHIVE_TEST_TIMES").map_or(3, |n| n.parse().unwrap());
    for ms in [0, 1, 5, 10, 20, 40] {
        for pause in [None, Some(1500)] {
            for turn in 0..times {
                let lab = Lab::new();
                lab.start();
                let n = lab.a.number();
                lab.wire.send_replace(if ms == 0 { Wire::Up } else { Wire::Far(ms) });
                let since = Instant::now();
                let (state, text) = lab.result(lab.launch(Trip { patience_secs: Some(40), pause_ms: pause, ..lab.fast_trip() }));
                println!("DELAY {ms} ms, pause {pause:?}, {turn}: {state:?} in {:.1} s. {text}", since.elapsed().as_secs_f64());
                lab.wire.send_replace(Wire::Up);
                let side = lab.settled();
                assert_eq!(std::ptr::eq(side, &lab.b), state == State::Ok);
                lab.check_numbers(side, n);
            }
        }
    }
}

/// Nothing can be undone in a QEMU that hangs for ever, and nobody can know that it is for ever. A person can still stop it.
#[cfg(unix)]
#[test]
fn a_qemu_that_hangs_can_be_stopped_by_force() {
    let lab = Lab::new();
    lab.start();
    let gate = lab.a.gate("source copying");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let n = lab.a.number();
    let pid = lab.a.qemu().unwrap().pid;
    assert!(std::process::Command::new("kill").args(["-STOP", &pid.to_string()]).status().unwrap().success());
    gate.open.send_replace(true);
    let (state, text) = lab.result(id);
    assert!(state == State::Error && text.contains("QEMU has not answered for") && !text.contains("force"), "{text}");
    lab.a.run(lab.a.m().stop(VM)).unwrap();
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.check_disk(&lab.a, n);
    lab.start();
}

/// One that says nothing for a while and then goes on: it is said for how long, it is not given up, and the notice goes.
#[cfg(unix)]
#[test]
fn a_qemu_that_answers_again_goes_on_and_nothing_is_left_said() {
    let lab = Lab::new();
    lab.start();
    let gate = lab.a.gate("source copying");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let pid = lab.a.qemu().unwrap().pid;
    let signal = |s: &str| assert!(std::process::Command::new("kill").args([s, &pid.to_string()]).status().unwrap().success());
    signal("-STOP");
    gate.open.send_replace(true);
    let (state, text) = lab.result(id);
    assert!(state == State::Error && text.contains("QEMU has not answered for") && !text.contains("force"), "{text}");
    let e = lab.a.m().entry(VM).unwrap();
    let note = || e.migration(lab.a.m()).and_then(|v| v["note"].as_str().map(String::from)).unwrap_or_default();
    let secs = || note().split_once("QEMU has not answered for ").and_then(|(_, t)| t.split(' ').next()?.parse::<u64>().ok());
    until("the page of the machine says it", || secs().is_some());
    let first = secs().unwrap();
    until("it is asked again, and it says how long it has been", || secs().is_some_and(|s| s > first));
    signal("-CONT");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.check_clean(&lab.a);
    assert!(e.migration(lab.a.m()).is_none(), "{}", note());
    assert_eq!(lab.a.qemu().map(|q| q.pid), Some(pid), "the same process goes on");
    let n = lab.a.number();
    until("the guest goes on", || lab.a.number() > n + 5);
}

/// While a move is undone, QEMU may not end the copy of the memory, or that of the disks. The machine was stopped to be handed over, and
/// nobody else will run it: it goes on at once.
#[test]
fn a_machine_does_not_wait_stopped_for_a_move_that_is_not_undone() {
    for what in ["memory", "disks"] {
        for point in ["source stopped", "source copied"] {
            println!("{what} at {point}");
            let lab = Lab::new();
            lab.start();
            let gate = lab.a.gate(point);
            let id = lab.launch(lab.fast_trip());
            lab.reaches(&gate, id);
            let (n, qemu) = (lab.a.number(), lab.a.qemu().unwrap().pid);
            HANGS.lock().unwrap().push((lab.a.data.clone(), what));
            let since = Instant::now();
            lab.wire.send_replace(Wire::Cut);
            gate.open.send_replace(true);
            until("the guest goes on", || lab.a.number() > n + 5);
            println!("it goes on after {} ms", since.elapsed().as_millis());
            assert!(since.elapsed() < Duration::from_secs(15), "{:?}", since.elapsed());
            assert!(lab.running() == 1 && !lab.b.has_machine());
            HANGS.lock().unwrap().retain(|(d, _)| *d != lab.a.data);
            lab.wire.send_replace(Wire::Up);
            let (state, text) = lab.result(id);
            assert!(state == State::Error, "{text}");
            assert!(std::ptr::eq(lab.settled(), &lab.a));
            lab.check_clean(&lab.a);
            assert_eq!(lab.a.qemu().map(|q| q.pid), Some(qemu), "the same process goes on");
            lab.check_numbers(&lab.a, n);
        }
    }
}

#[test]
fn a_move_at_a_time() {
    let lab = Lab::new();
    let _drive = Drive::new(&lab.a);
    let (m, e) = (lab.a.m().clone(), lab.a.m().entry(VM).unwrap());
    let there = || Some("fast".to_string());
    {
        let _busy = super::super::backup::Occupied::new(&e, super::super::backup::Job::Move);
        assert!(lab.a.run(m.migrate(VM, lab.trip())).unwrap_err().message.contains("A disk of this machine is being moved"));
        let check = lab.a.run(m.check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap();
        assert!(check["reasons"][0].as_str().unwrap().contains("being moved"), "{check}");
    }
    let gate = lab.a.gate("source copying");
    let task = lab.launch(lab.trip());
    lab.reaches(&gate, task);
    assert!(lab.a.run(m.move_disk(VM, 0, there())).unwrap_err().message.contains("to another node"));
    gate.open.send_replace(true);
    assert_eq!(lab.result(task).0, State::Ok);
}

#[test]
fn moves_stopped_and_paused_machines() {
    let lab = Lab::new();
    lab.start();
    lab.a.run(lab.a.m().command(VM, "stop")).unwrap();
    let last = lab.a.number();
    // Whoever restores a backup of it asks where it is.
    lab.a.m().give_identity(&lab.a.m().entry(VM).unwrap()).unwrap();
    let (own, b) = (lab.a.m().entry(VM).unwrap().vm().identity.unwrap(), lab.a.m().nodes.peers().remove(0));
    let there = |identity: &str| lab.a.run(lab.a.m().is_at(&b, identity));
    assert_eq!(there(&own), Some(false));
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!((state, text.as_str()), (State::Ok, "Now on b"));
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    assert_eq!((there(&own), there("other")), (Some(true), Some(false)));
    lab.net.block_on(async { assert_eq!(lab.b.status().await.as_deref(), Some("paused"), "it does not start by itself") });
    assert_eq!(lab.b.number(), last);
    lab.b.run(lab.b.m().command(VM, "cont")).unwrap();
    lab.check_numbers(&lab.b, last);

    // And back, stopped.
    let address = Some(format!("127.0.0.1:{}", lab.a.port));
    lab.b.m().nodes.pair(Peer { name: "a".into(), fingerprint: lab.a.m().nodes.fingerprint.clone(), address }).unwrap();
    let node = lab.a.m().nodes.fingerprint.clone();
    let text = lab.b.run(lab.b.m().migrate(VM, Trip { node, anyway: false, lose: false, risk: false, limit_mib: Some(500), patience_secs: None, pause_ms: None, never_slow: false, location: None, disks: Some(Disks::Copy) })).unwrap();
    assert_eq!(text, "Now on a");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    assert!(lab.a.qemu().is_none(), "a stopped machine stays stopped");
    lab.check_disk(&lab.a, last);
    lab.a.run(lab.a.m().start(VM)).unwrap();
}

#[test]
fn uefi_variables_travel() {
    let lab = Lab::new();
    assert!(lab.a.m().tools.uefi.is_some(), "install ovmf");
    let mut s = lab.a.m().entry(VM).unwrap().vm().settings;
    s.firmware = Firmware::Uefi;
    let empty = qemu::template(&lab.a.m().tools.uefi.as_ref().unwrap().1).unwrap();
    let read = |s: &Side| {
        let mut v = std::fs::read(qemu::vars_path(&s.dir())).unwrap();
        v.truncate(empty.len());
        v
    };
    // What the machine itself sees: they are just below its firmware, and both end at 4 GiB. Its QEMU may not make a file for it.
    let sees = |s: &Side, e: &Entry| {
        let whole = std::fs::metadata(qemu::vars_path(&s.dir())).unwrap().len();
        let mut v = Vec::with_capacity(empty.len());
        while v.len() < empty.len() {
            let (at, words) = ((4u64 << 30) - whole + v.len() as u64, (empty.len() - v.len()).min(32 << 10) / 8);
            let said = s.run(e.qmp("human-monitor-command", Some(json!({ "command-line": format!("xp /{words}xg {at:#x}") })))).unwrap();
            let lines = said.as_str().unwrap().lines().filter_map(|l| l.split_once(": "));
            let had = v.len();
            v.extend(lines.flat_map(|(_, l)| l.split_whitespace()).flat_map(|w| u64::from_str_radix(w.trim_start_matches("0x"), 16).unwrap().to_le_bytes()));
            assert_eq!(v.len() - had, words * 8, "{said}");
        }
        v
    };
    let count = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    lab.a.run(async {
        lab.a.m().update(VM, s, false).await.unwrap();
        lab.a.m().start(VM).await.unwrap();
    });
    // It leaves while its firmware writes them, and not after: a slow one goes on doing it for long.
    until("its firmware begins to write", || read(&lab.a) != empty);
    let copying = lab.a.gate("source copying");
    let id = lab.launch(lab.fast_trip());
    lab.reaches(&copying, id);
    // Those that the other node was given are older than these.
    let sent = read(&lab.b);
    until("it writes after they were sent", || read(&lab.a) != sent);
    let (stopped, owned) = (lab.a.gate("source stopped"), lab.b.gate("target owned"));
    copying.open();
    lab.reaches(&stopped, id);
    let (left, last) = (sees(&lab.a, &lab.a.m().entry(VM).unwrap()), read(&lab.a));
    stopped.open();
    lab.reaches(&owned, id);
    // It has not run there yet.
    let there = lab.b.m().moves.lock().unwrap().values().next().unwrap().arrival().unwrap().entry.clone();
    let arrived = sees(&lab.b, &there);
    // In the middle of a write that memory answers how it goes, and not what it has. A reset ends the write and leaves what it has, which
    // is what the file had on the other side.
    let status = || lab.b.run(there.qmp("query-status", None)).unwrap()["status"].to_string();
    let before = status();
    lab.b.run(there.qmp("system_reset", None)).unwrap();
    let since = Instant::now();
    let mut after = sees(&lab.b, &there);
    while after != last && since.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(200));
        after = sees(&lab.b, &there);
    }
    let first = after.iter().zip(&last).position(|(a, b)| a != b);
    let some = |v: &[u8]| first.map(|n| v[n..].iter().take(16).map(|b| format!("{b:02x}")).collect::<String>());
    println!("status {before} and {}. Different from the file of the source: when it stopped {}, on arrival {}, after a reset {}; the first at {first:x?}: {:?} and in the file {:?}, of {} different values",
        status(), count(&left, &last), count(&arrived, &last), count(&after, &last), some(&after), some(&last), after.iter().zip(&last).filter(|(a, b)| a != b).map(|(a, _)| a).collect::<std::collections::BTreeSet<_>>().len());
    owned.open();
    let (state, text) = lab.result(id);
    println!("{text}. Bytes written after they were sent: {}; in the middle of a write: {}; that arrived as they were not: {}", count(&sent, &left), last != left, count(&left, &arrived));
    assert!(state == State::Ok && left == arrived && after == last, "what arrived is not what there was when it stopped");
    // Its file is given them when it runs, and not in the middle of a write it has the same.
    let e = lab.b.m().entry(VM).unwrap();
    until("its file has what the machine sees", || {
        lab.b.run(e.qmp("stop", None)).unwrap();
        let same = sees(&lab.b, &e) == read(&lab.b);
        lab.b.run(e.qmp("cont", None)).unwrap();
        same
    });
    let whole = std::fs::metadata(qemu::vars_path(&lab.b.dir())).unwrap().len();
    assert_eq!(whole > empty.len() as u64, cfg!(target_os = "linux"), "with its firmware");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    lab.b.run(lab.b.m().stop(VM)).unwrap();
    lab.b.run(lab.b.m().start(VM)).unwrap();
}

/// KVM can end a machine at an instruction that it does not know, but not when a test wants. A
/// machine that switches itself off, and stays, cannot go on either.
#[test]
fn a_machine_that_fails_while_it_is_copied_stays_and_can_be_started() {
    for point in ["source copying", "source promised"] {
        let lab = Lab::new();
        lab.start();
        let e = lab.a.m().entry(VM).unwrap();
        let gate = lab.a.gate(point);
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        let status = lab.a.run(e.qmp("query-status", None)).unwrap()["status"].take();
        println!("{point}: {status}");
        if status != "running" && point == "source promised" {
            // QEMU had stopped it already, so there is no time left to fail.
            gate.open.send_replace(true);
            assert!(lab.result(id).0 == State::Ok);
            continue;
        }
        lab.a.run(async {
            e.qmp("set-action", Some(json!({ "shutdown": "pause" }))).await.unwrap();
            // The register that switches a PC off.
            e.qmp("human-monitor-command", Some(json!({ "command-line": "o /h 0x604 0x2000" }))).await.unwrap();
        });
        until("it fails", || lab.a.run(broken(&e)).unwrap());
        gate.open.send_replace(true);
        let (state, text) = lab.result(id);
        assert!(state == State::Error && text.contains("failed by itself") && text.contains("stays on this node"), "{point}: {text}");
        assert!(std::ptr::eq(lab.settled(), &lab.a));
        lab.check_clean(&lab.a);
        lab.a.run(lab.a.m().stop(VM)).unwrap();
        lab.a.run(lab.a.m().start(VM)).unwrap();
        assert_eq!(lab.running(), 1);
    }
}

/// Its first disk gives an error when that machine gets to a number that it writes some seconds later.
async fn fails_soon(e: &Entry) {
    let number = async || {
        let v = e.qmp("human-monitor-command", Some(json!({ "command-line": "xp /1wx 0x8000" }))).await.unwrap();
        u32::from_str_radix(v.as_str().unwrap().trim().rsplit("0x").next().unwrap(), 16).unwrap()
    };
    let before = number().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let now = number().await;
    let sector = 2048 + now + (now - before) * 8;
    e.qmp("stop", None).await.unwrap();
    let device = e.block_devices(1).await.unwrap().remove(0);
    e.qmp("blockdev-add", Some(json!({ "driver": "blkdebug", "node-name": "fails", "image": device.node,
        "inject-error": [{ "event": "none", "iotype": "write", "errno": 5, "sector": sector, "once": true, "immediately": false }] }))).await.unwrap();
    e.qmp("qom-set", Some(json!({ "path": device.qdev, "property": "drive", "value": "fails" }))).await.unwrap();
    e.qmp("cont", None).await.unwrap();
}

#[test]
fn an_error_of_its_drive_during_the_move_leaves_it_paused_where_it_was() {
    let lab = Lab::new();
    lab.start();
    let e = lab.a.m().entry(VM).unwrap();
    lab.a.run(fails_soon(&e));
    let gate = lab.a.gate("source copying");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    until("its drive fails", || lab.a.run(e.failed_drive()).unwrap().is_some());
    let last = lab.a.number();
    gate.open.send_replace(true);
    let (state, text) = lab.result(id);
    assert!(state == State::Error && text.contains("A drive of the machine returned an error while it was being moved"), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.a.run(lab.a.m().refresh(&e));
    let v = lab.a.m().view(VM).unwrap();
    assert!(v.status == "paused" && v.problem_stays && v.problem.as_ref().unwrap().contains("It is not resumed"), "{:?}", v.problem);
    assert!(lab.a.run(lab.a.m().command(VM, "cont")).is_err());
    let why = lab.result(lab.launch(lab.trip()));
    assert!(why.0 == State::Error, "it cannot leave like that: {}", why.1);
    lab.a.run(lab.a.m().stop(VM)).unwrap();
    let check = lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap();
    assert!(check["reasons"].to_string().contains("its disks are looked at when it starts again"), "nor off, before its disks are looked at: {check}");
    // The one that failed was never confirmed, and all before it was.
    lab.check_disk(&lab.a, last - 1);
    lab.a.run(lab.a.m().start(VM)).unwrap();
    assert_eq!(lab.running(), 1);
}

#[test]
fn a_backup_with_an_error_of_the_drive_is_never_a_good_one() {
    // Whoever looks at the machine finds it first, or only the backup itself, at its end.
    for seen in [true, false] {
        let lab = Lab::new();
        lab.start();
        let (m, e) = (lab.a.m().clone(), lab.a.m().entry(VM).unwrap());
        lab.a.run(fails_soon(&e));
        let gate = lab.a.gate("backup tapped");
        let (m2, tasks) = (m.clone(), lab.a.tasks.clone());
        let id = lab.a.run(async move { tasks.spawn("back up", Some(VM), "test", async move { m2.backup(VM, false).await }) });
        lab.reaches(&gate, id);
        until("its drive fails", || lab.a.run(e.failed_drive()).unwrap().is_some());
        if seen {
            lab.a.run(m.refresh(&e));
        }
        gate.open.send_replace(true);
        let (state, text) = lab.result(id);
        assert!(state == State::Error && text.contains("A drive of the machine returned an error during the backup"), "{seen}: {text}");
        assert_eq!(m.first.get().unwrap().list().unwrap().0.len(), 0, "{seen}: it was kept");
        assert_eq!(lab.a.run(e.qmp("query-status", None)).unwrap()["status"], "io-error", "nor was it resumed");
        let why = lab.a.run(m.backup(VM, false)).unwrap_err().message;
        assert!(why.contains("It is not resumed") || why.contains("A drive of the machine returned an error"), "nor another one until it starts again: {why}");
        assert_eq!(m.first.get().unwrap().list().unwrap().0.len(), 0, "{seen}: the second one was kept");
        lab.a.run(m.stop(VM)).unwrap();
        let why = lab.a.run(m.backup(VM, false)).unwrap_err().message;
        assert!(why.contains("not been found sound"), "{seen}: {why}");
        lab.a.run(m.start(VM)).unwrap();
        lab.a.run(m.backup(VM, false)).unwrap();
    }
}

#[test]
fn secure_boot_arrives_as_strict_as_it_was() {
    let lab = Lab::new();
    assert!(lab.a.m().tools.secure.is_some(), "install ovmf");
    let mut s = lab.a.m().entry(VM).unwrap().vm().settings;
    (s.firmware, s.secure_boot, s.memory_mib) = (Firmware::Uefi, true, 256);
    let smm = |side: &Side| side.run(side.m().entry(VM).unwrap().qmp("qom-get", Some(json!({ "path": "/machine", "property": "smm" })))).unwrap();
    lab.a.run(lab.a.m().update(VM, s, false)).unwrap();
    lab.a.run(lab.a.m().start(VM)).unwrap();
    assert_eq!(smm(&lab.a), "on");
    lab.a.run(lab.a.m().migrate(VM, lab.fast_trip())).unwrap();
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    // With `auto`, QEMU starts too where it cannot protect the variables.
    assert_eq!(smm(&lab.b), "on");
}

fn reasons(side: &Side, node: &str) -> String {
    side.run(side.m().check_migration(VM, node, None, Some(Disks::Copy))).unwrap()["reasons"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string() + "\n").collect()
}

#[test]
fn the_prior_check_gives_every_reason() {
    let lab = Lab::new();
    let node = lab.b_print();
    // Written after a while in any machine that runs.
    std::fs::write(lab.a.dir().join("metrics.bin"), b"x").unwrap();
    assert_eq!(reasons(&lab.a, &node), "");
    let e = lab.a.m().entry(VM).unwrap();
    let without = e.vm();
    lab.a.m().save(&e, crate::devices::with_a_device(&without)).unwrap();
    assert_eq!(reasons(&lab.a, &node), "They stay in this node, and this machine has devices of this node: DataTraveler (drive). Take them away from it first\n\
        On b: They stay in the other node, and this machine has devices of this node: DataTraveler (drive). Take them away from it first\n");
    assert!(lab.a.run(lab.a.m().migrate(VM, lab.trip())).unwrap_err().message.contains("DataTraveler"));
    lab.a.m().save(&e, without).unwrap();
    std::fs::write(lab.a.data.join("iso/x.iso"), b"x").unwrap();
    std::fs::write(lab.a.dir().join("strange.img"), b"x").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut s = lab.a.m().entry(VM).unwrap().vm().settings;
    s.iso = Some("x.iso".into());
    s.networks = serde_json::from_value(json!([{ "slot": 0, "mode": "user", "forwards": [{ "host": port.local_addr().unwrap().port(), "guest": 22 }] }])).unwrap();
    lab.a.run(async {
        lab.a.m().update(VM, s, false).await.unwrap();
        lab.a.m().snapshot_create(VM, "before").await.unwrap();
    });
    let other = serde_json::from_value(json!({ "name": "other", "cores": 1, "memory_mib": 64 })).unwrap();
    lab.b.run(lab.b.m().create(Some(VM), other, vec![])).unwrap();
    let all = reasons(&lab.a, &node);
    for part in ["strange.img", "snapshots", "before", "ISO x.iso is missing", "is in use", "already in use"] {
        assert!(all.contains(part), "{part}: {all}");
    }
    let err = lab.a.run(lab.a.m().migrate(VM, lab.trip())).unwrap_err().message;
    assert!(err.contains("snapshots"), "{err}");
    assert_eq!(lab.a.unsettled() + lab.b.unsettled(), 0, "nothing was changed");

    // What the target thinks of machines that this one cannot have.
    lab.b.run(async {
        let e = lab.a.m().entry(VM).unwrap();
        let (mut o, _) = lab.a.m().offer(&lab.a.m().nodes.peers()[0], &e, false).await.unwrap();
        o.used = 1 << 60;
        o.vm.settings.memory_mib = 1 << 20;
        let (version, _) = lab.a.m().versions(Default::default()).await.unwrap();
        o.live = Some(Live { version: (version.0 + 1, 0), machine: "pc-q35-99.0".into(), accel: "hvf".into(), cpu: "max".into(), level: None, helps: vec!["hv-of-tomorrow".into()], nests: None, long_queues: None, processor: Processor { model: "Other".into(), features: String::new() }, running: true });
        let all = lab.b.m().objections(&o).await.join("\n");
        for part in ["space", "memory", "the same version", "pc-q35-99.0", "hvf", "processors are different", "for Windows"] {
            assert!(all.contains(part), "{part}: {all}");
        }
    });
    // The page asks again with each node that is chosen: one question is not an operation in the way of another.
    let (m, to) = (lab.a.m(), lab.b_print());
    let ask = || m.check_migration(VM, &to, None, Some(Disks::Copy));
    let (x, y, z) = lab.a.run(async { tokio::join!(ask(), ask(), ask()) });
    for v in [x, y, z] {
        assert!(!v.unwrap()["reasons"].to_string().contains("Another operation"));
    }
    lab.wire.send_replace(Wire::Cut);
    assert!(reasons(&lab.a, &node).contains("Cannot connect to b"));
    let e = lab.a.m().entry(VM).unwrap();
    let _op = e.op.try_lock().unwrap();
    assert!(reasons(&lab.a, &node).contains("Another operation"));
}

/// Data folders of nodes from before machines could be for Windows or have limits.
static OLD: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

/// What a power cut leaves of the records: a file only has what was flushed before its folder was.
pub(in crate::manager) mod power {
    use super::*;

    /// What was flushed of each file, whatever it is called later, and then what is there for certain.
    static FLUSHED: LazyLock<Mutex<HashMap<PathBuf, Vec<u8>>>> = LazyLock::new(Default::default);
    static SAFE: LazyLock<Mutex<HashMap<PathBuf, Vec<u8>>>> = LazyLock::new(Default::default);

    fn is_record(path: &Path) -> bool {
        path.parent().is_some_and(|d| d.ends_with("moves"))
    }

    pub fn file(path: &Path) {
        if is_record(path) && let Ok(b) = std::fs::read(path) {
            FLUSHED.lock().unwrap().insert(path.with_extension("json"), b);
        }
    }

    pub fn folder(dir: &Path) {
        for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| is_record(p)) {
            if let Ok(b) = std::fs::read(&path) && FLUSHED.lock().unwrap().get(&path) == Some(&b) {
                SAFE.lock().unwrap().insert(path, b);
            }
        }
    }

    pub fn left(path: &Path) -> Vec<u8> {
        SAFE.lock().unwrap().get(path).cloned().unwrap_or_else(|| panic!("{} was never safe", path.display()))
    }
}

/// Data folders whose drives are of NFS, and who their nodes say they are.
static NFS: Mutex<Vec<(PathBuf, Option<crate::nfs::Identity>)>> = Mutex::new(vec![]);

pub(super) fn nfs_name(data: &Path) -> Option<Option<crate::nfs::Identity>> {
    NFS.lock().unwrap().iter().find(|(d, _)| d == data).map(|(_, name)| name.clone())
}

/// Data folders of nodes with a slow drive, and what it takes them to record something before the pause.
static SLOW: Mutex<Vec<(PathBuf, Duration)>> = Mutex::new(vec![]);

/// Data folders of nodes whose drives take these ms to answer.
static LAG: Mutex<Vec<(PathBuf, f64)>> = Mutex::new(vec![]);

pub(super) fn lag(data: &Path) -> Option<f64> {
    LAG.lock().unwrap().iter().find(|(d, _)| d == data).map(|(_, ms)| *ms)
}

/// When the nodes of a data folder record what they may do, to compare with how it is done.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum When {
    /// Once the machine is stopped.
    Late,
    /// With 1 s of memory left, at the speed at which it goes.
    LastSecond,
    /// As always, but it takes long to look at how the memory goes, as in a node with a lot to do.
    SlowLooks,
    /// The same, sending all at full speed to the end, and without knowing before what the disks take.
    Abrupt,
    /// As with a QEMU older than 8.2, which cannot be told how fast the last part will go.
    Old,
}

/// Data folders of nodes whose machine was slowed down while it was moved, and how much, in %.
static SLOWED: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(vec![]);

pub(super) fn was_slowed(data: &Path, less: u64) {
    SLOWED.lock().unwrap().push((data.into(), less));
}

/// Data folders of nodes whose disks take these ms more to have everything written, until then.
static FLUSH: Mutex<Vec<(PathBuf, Instant, f64)>> = Mutex::new(vec![]);

pub(super) fn flush_lag(data: &Path) -> f64 {
    FLUSH.lock().unwrap().iter().find(|(d, until, _)| d == data && Instant::now() < *until).map_or(0.0, |(_, _, ms)| *ms)
}

/// Data folders of nodes where the copy of the disks never has a moment with nothing left while the machine runs.
static UNRESTED: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

pub(super) fn never_rests(data: &Path) -> bool {
    UNRESTED.lock().unwrap().iter().any(|d| d == data)
}

pub(in crate::manager) fn let_it_never_rest(data: &Path) {
    UNRESTED.lock().unwrap().push(data.into());
}

/// Data folders of nodes where the copy of the disks does not come to its end once the machine is stopped.
static ENDLESS: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

pub(super) fn never_ends(data: &Path) -> bool {
    ENDLESS.lock().unwrap().iter().any(|d| d == data)
}

/// Data folders of nodes whose QEMU does not end what it is asked to leave, and what that is.
static HANGS: Mutex<Vec<(PathBuf, &str)>> = Mutex::new(vec![]);

pub(super) fn is_stuck(data: &Path, what: &str) -> bool {
    HANGS.lock().unwrap().iter().any(|(d, w)| d == data && *w == what)
}

/// Data folders of nodes from which the replicated disks take these ms more to be taken, until then.
static HAND: Mutex<Vec<(PathBuf, Instant, f64)>> = Mutex::new(vec![]);

pub(super) fn hand_lag(data: &Path) -> f64 {
    HAND.lock().unwrap().iter().find(|(d, until, _)| d == data && Instant::now() < *until).map_or(0.0, |(_, _, ms)| *ms)
}

pub(in crate::manager) fn hand_slowly(data: &Path, ms: f64, time: Duration) {
    let mut all = HAND.lock().unwrap();
    all.retain(|(d, ..)| d != data);
    all.push((data.into(), Instant::now() + time, ms));
}

/// Data folders of nodes where no machine that arrives gets to run.
static CANNOT: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

pub(super) fn cannot_run(data: &Path) -> bool {
    CANNOT.lock().unwrap().iter().any(|d| d == data)
}

pub(in crate::manager) fn cannot_run_at(data: &Path, yes: bool) {
    let mut all = CANNOT.lock().unwrap();
    all.retain(|d| d != data);
    all.extend(yes.then(|| data.into()));
}

/// Makes a node wait at a point of its next move.
pub(in crate::manager) fn gate_at(data: &Path, point: &'static str) -> Gate {
    let g = Gate { point, here: Arc::new(watch::channel(false).0), open: Arc::new(watch::channel(false).0) };
    GATES.lock().unwrap().insert(data.into(), g.clone());
    g
}

impl Gate {
    pub(in crate::manager) async fn reached(&self) {
        let here = async { self.here.subscribe().wait_for(|h| *h).await.map(drop) };
        tokio::time::timeout(LONGEST, here).await.expect("it does not get there").unwrap();
    }

    pub(in crate::manager) fn open(&self) {
        self.open.send_replace(true);
    }
}

pub(super) async fn look_slowly(data: &Path) {
    if matches!(when(data), Some(When::SlowLooks | When::Abrupt)) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

static WHEN: Mutex<Vec<(PathBuf, When)>> = Mutex::new(vec![]);

pub(super) fn when(data: &Path) -> Option<When> {
    WHEN.lock().unwrap().iter().find(|(d, _)| d == data).map(|(_, w)| *w)
}

pub(super) async fn be_slow(data: &Path) {
    let time = SLOW.lock().unwrap().iter().find(|(d, _)| d == data).map(|(_, t)| *t);
    if let Some(t) = time {
        tokio::time::sleep(t).await;
    }
}

/// What such a node cannot read: it closes the connection.
pub(super) fn too_new(data: &Path, q: &Ask) -> bool {
    if let Ask::Rules { .. } | Ask::Tags | Ask::Groups { .. } | Ask::People { .. } = q {
        return OLD.lock().unwrap().iter().any(|d| d == data);
    }
    let (Ask::Check { offer } | Ask::Prepare { offer, .. }) = q else { return false };
    let new = std::iter::once(&offer.vm.settings).chain(&offer.vm.next).any(|s| !s.system.is_other() || s.networks.iter().any(crate::model::Card::is_emulated) || s.resources.is_some_and(|mut r| { r.take_later(); !r.is_plain() }));
    new && is_old(data)
}

pub(super) fn is_old(data: &Path) -> bool {
    OLD.lock().unwrap().iter().any(|d| d == data)
}

fn helps(side: &Side) -> Vec<String> {
    side.run(async {
        let e = side.m().entry(VM).unwrap();
        side.m().describe(&e, &mut vec![]).await.unwrap().helps
    })
}

#[test]
fn a_machine_for_windows_is_the_same_on_the_other_side() {
    let lab = Lab::new();
    let settings = |s: &Side| s.m().entry(VM).unwrap().vm().settings;
    // One that runs since before stays as it was until it is switched off, wherever it is.
    lab.start();
    let windows = crate::model::Settings { system: crate::model::System::Windows, ..settings(&lab.a) };
    lab.a.run(lab.a.m().update(VM, windows.clone(), true)).unwrap();
    assert_eq!(helps(&lab.a), [""; 0]);
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(helps(&lab.b), [""; 0]);
    assert!(settings(&lab.b).system.is_other());
    // What waited, waits there, and comes with its next start.
    assert_eq!(lab.b.m().entry(VM).unwrap().vm().next.unwrap().system, crate::model::System::Windows);
    lab.b.run(lab.b.m().stop(VM)).unwrap();
    lab.b.run(lab.b.m().start(VM)).unwrap();
    assert!(!settings(&lab.b).system.is_other());
    let kvm = lab.b.run(async { lab.b.m().entry(VM).unwrap().qmp("query-kvm", None).await.unwrap()["enabled"] == true });
    let all: Vec<String> = if kvm { crate::qemu::WINDOWS_HELPS.map(String::from).to_vec() } else { vec![] };
    assert_eq!(helps(&lab.b), all);
    drop(lab);

    // The version before this one says nothing of them, nor of what it carries.
    let old = json!({ "version": [8, 2], "machine": "pc-q35-8.2", "accel": "kvm", "cpu": "max", "processor": { "model": "", "features": "" }, "running": true });
    assert_eq!(serde_json::from_value::<Live>(old).unwrap().helps, [""; 0]);

    let lab = Lab::new();
    lab.a.run(lab.a.m().update(VM, windows, false)).unwrap();
    lab.start();
    assert_eq!(helps(&lab.a), all);

    OLD.lock().unwrap().push(lab.b.data.clone());
    let why = reasons(&lab.a, &lab.b_print());
    assert!(why.contains("older and does not know machines for Windows"), "{why}");
    let err = lab.a.run(lab.a.m().migrate(VM, lab.trip())).unwrap_err().message;
    assert!(err.contains("older"), "{err}");
    assert_eq!(lab.a.unsettled() + lab.b.unsettled(), 0);
    let critical = crate::resources::Resources { importance: crate::resources::Importance::Critical, cpu_limit: Some(150), ..Default::default() };
    lab.a.run(lab.a.m().update(VM, crate::model::Settings { resources: Some(critical), ..settings(&lab.a) }, false)).unwrap();
    let why = reasons(&lab.a, &lab.b_print());
    assert!(why.contains("machines for Windows, nor priorities nor limits"), "{why}");
    let before = lab.a.number();
    until("its guest goes on here", || lab.a.number() > before);
    OLD.lock().unwrap().retain(|d| *d != lab.b.data);

    let n = lab.a.number();
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(helps(&lab.b), all);
    assert_eq!(settings(&lab.b).resources, Some(critical), "what it is for goes with it");
    until("it goes on", || lab.b.number() > n);
}

#[test]
fn a_card_that_is_not_virtio_goes_with_its_machine_and_only_to_who_knows_it() {
    let lab = Lab::new();
    let settings = |s: &Side| s.m().entry(VM).unwrap().vm().settings;
    let mut new = settings(&lab.a);
    new.networks = serde_json::from_value(json!([{ "mode": "user", "model": "e1000" }])).unwrap();
    lab.a.run(lab.a.m().update(VM, new, false)).unwrap();
    lab.start();
    let had = settings(&lab.a).networks;
    assert!(had[0].is_emulated());
    OLD.lock().unwrap().push(lab.b.data.clone());
    let why = reasons(&lab.a, &lab.b_print());
    assert!(why.contains("older and does not know network cards that are not VirtIO"), "{why}");
    assert!(lab.a.run(lab.a.m().migrate(VM, lab.trip())).unwrap_err().message.contains("older"));
    assert_eq!(lab.a.unsettled() + lab.b.unsettled(), 0);
    OLD.lock().unwrap().retain(|d| *d != lab.b.data);
    // While it runs, with the state of its card.
    let n = lab.a.number();
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    until("it goes on", || lab.b.number() > n);
    assert_eq!(settings(&lab.b).networks, had);
    let tree = lab.b.run(async { lab.b.m().entry(VM).unwrap().qmp("query-pci", None).await.unwrap() }).to_string();
    assert!(tree.contains("\"device\":4110"), "82540EM: {tree}");
}

fn with_level(with: &[&str], nests: bool) -> Live {
    let level = Level { id: "icelake".into(), model: "Icelake-Server-v6".into(), with: with.iter().map(|w| w.to_string()).collect() };
    let v = json!({ "version": [10, 0], "machine": "pc-q35-10.0", "accel": "kvm", "cpu": levelled(&level.model), "level": level, "nests": nests, "processor": { "model": "", "features": "" }, "running": true });
    serde_json::from_value(v).unwrap()
}

#[test]
fn a_machine_with_a_level_waits_for_its_memory_with_that_same_one() {
    let vm: Vm = serde_json::from_value(json!({ "id": 100, "disks": [], "settings": { "name": "a", "cores": 1, "memory_mib": 64 } })).unwrap();
    let args = |l: &Live| l.args(&vm, |_, _| ["-machine", "q35,accel=kvm", "-cpu", "max,vmx=off,svm=off"].map(String::from).to_vec());
    let live = with_level(&["ssbd=on", "hle=off", "phys-bits=46"], false);
    let all = args(&live).unwrap();
    assert_eq!(all[..4], ["-machine", "pc-q35-10.0,accel=kvm", "-cpu", "Icelake-Server-v6,ssbd=on,hle=off,phys-bits=46,enforce,vmx=off,svm=off"]);
    for bad in [&["ssbd=on,kvm=off"] as &[&str], &["vmx=on"], &["enforce=off"]] {
        assert!(args(&with_level(bad, false)).is_err(), "{bad:?}");
    }
    assert!(args(&with_level(&["vmx=on"], true)).unwrap()[3].ends_with("vmx=on,enforce"));
    // A version from before the levels reads the name of the processor and nothing else, and does not take this one for a name.
    assert!(!crate::model::is_safe_name(&live.cpu, 64));
    let half = Live { level: None, ..live.clone() };
    assert!(args(&half).is_err());
    let other = Live { cpu: "EPYC-v4".into(), ..live };
    assert!(args(&other).is_err());
}

/// The rules for a later QEMU and for an earlier one, and what is told before going.
#[test]
fn a_machine_with_a_level_goes_to_a_later_qemu_and_not_to_an_earlier_one() {
    let lab = Lab::new();
    let live = with_level(&[], false);
    let machines = ["pc-q35-10.0".to_string()];
    let no = |live: &Live, version| lab.a.run(lab.a.m().incompatible(live, &["kvm".into()], version, &machines, false)).join("\n");
    assert!(!no(&live, (11, 1)).contains("It has QEMU") && !no(&live, (10, 0)).contains("It has QEMU"));
    let why = no(&live, (9, 2));
    assert!(why.contains("the same version or a later one"), "{why}");
    // One whose devices only its own version understands goes back to it, and not on.
    let long = Live { long_queues: Some("10.0.13".into()), ..live.clone() };
    assert_eq!((long.needs_back((11, 1)), long.needs_back((11, 0)), long.needs_back((10, 0))), (Some((10, 0)), None, None));
    let max = Live { cpu: "max".into(), level: None, ..live.clone() };
    let why = no(&max, (11, 1));
    assert!(why.contains("the same version. Switched off and on with the processor that all the nodes share"), "{why}");
    // One whose content nobody knows does not go anywhere.
    let vague = Live { cpu: "Icelake-Server-v6".into(), level: None, ..live.clone() };
    assert!(no(&vague, (10, 0)).contains("not known all that its processor has"));
    assert_eq!((live.needs_back((11, 0)), live.needs_back((9, 0))), (None, Some((10, 0))));
}

/// A new machine on a node with KVM, from its first start until it is on the other side.
#[test]
fn a_running_machine_takes_its_level_with_it() {
    let lab = Lab::new();
    let settings = crate::model::Settings { processor: Some("shared".into()), ..lab.a.m().entry(VM).unwrap().vm().settings };
    lab.a.run(lab.a.m().update(VM, settings, false)).unwrap();
    lab.start();
    let level = |s: &Side| s.m().entry(VM).unwrap().runtime().and_then(|r| r.level);
    let had = level(&lab.a);
    let given = lab.a.run(async { lab.a.m().asked_processor().await.map(|a| a.offered.clone()) });
    match &given {
        Ok(o) => {
            println!("{}: {:?}", o.name, had);
            assert_eq!(had.as_ref().map(|l| l.id.as_str()), o.generation().map(|g| g.id));
            // What QEMU made is what was written: it refuses to start with anything less.
            let live = lab.a.run(async { lab.a.m().describe(&lab.a.m().entry(VM).unwrap(), &mut vec![]).await.unwrap() });
            assert_eq!(live.level, had);
        }
        Err(e) => assert!(had.is_none() && format!("{e:#}").contains("does not have KVM"), "{e:#}"),
    }
    let n = lab.a.number();
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(level(&lab.b), had);
    until("it goes on", || lab.b.number() > n);
    // One from before the levels would make it with something else.
    let address = Some(format!("127.0.0.1:{}", lab.a.port));
    lab.b.m().nodes.pair(Peer { name: "a".into(), fingerprint: lab.a.m().nodes.fingerprint.clone(), address }).unwrap();
    OLD.lock().unwrap().push(lab.a.data.clone());
    let why = reasons(&lab.b, &lab.a.m().nodes.fingerprint);
    assert_eq!(why.contains("does not know which processor this running machine has"), had.is_some(), "{why}");
    OLD.lock().unwrap().retain(|d| *d != lab.a.data);
}

/// Every cluster is updated node by node, so machines have to be able to go to the ones that wait.
#[test]
fn what_an_older_node_does_not_know_is_lost_only_there_and_only_if_it_is_accepted() {
    let lab = Lab::new();
    OLD.lock().unwrap().push(lab.b.data.clone());
    let settings = |s: &Side| s.m().entry(VM).unwrap().vm().settings;
    let later = crate::resources::Resources { cpu_limit: Some(150), network_limit: Some(100), memory_guaranteed: Some(16), ..Default::default() };
    let known = crate::resources::Resources { cpu_limit: Some(150), ..Default::default() };
    let new = crate::model::Settings { resources: Some(crate::resources::Resources { cpu_limit: None, ..later }), system: Default::default(), give_back: Some(cfg!(target_os = "linux")), ..settings(&lab.a) };
    lab.a.run(lab.a.m().update(VM, new.clone(), false)).unwrap();
    let check = |side: &Side, to: &str| side.run(side.m().check_migration(VM, to, None, Some(Disks::Copy))).unwrap();
    let v = check(&lab.a, &lab.b_print());
    let loses = v["loses"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert!(v["reasons"] == json!([]) && loses.contains("limits of disks and of network, nor guarantees") && loses.contains("when it comes back"), "{v}");
    assert_eq!(loses.contains("free memory back"), cfg!(target_os = "linux"), "{v}");
    let err = lab.a.run(lab.a.m().migrate(VM, lab.fast_trip())).unwrap_err().message;
    assert!(err.contains("only moves if that is accepted"), "{err}");
    if cfg!(target_os = "linux") {
        lab.start();
        let v = check(&lab.a, &lab.b_print());
        assert!(v["reasons"][0].as_str().unwrap().contains("switch the machine off"), "{v}");
        lab.a.run(lab.a.m().stop(VM)).unwrap();
    }
    let (state, text) = lab.result(lab.launch(Trip { lose: true, ..lab.fast_trip() }));
    assert!(state == State::Ok && text.contains("runs without") && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert!(settings(&lab.b).resources.is_none() && !settings(&lab.b).gives_back());
    // Somebody gives it there what that version knows.
    lab.b.run(lab.b.m().update(VM, crate::model::Settings { resources: Some(known), ..settings(&lab.b) }, false)).unwrap();
    let (address, node) = (Some(format!("127.0.0.1:{}", lab.a.port)), lab.a.m().nodes.fingerprint.clone());
    lab.b.m().nodes.pair(Peer { name: "a".into(), fingerprint: node.clone(), address }).unwrap();
    let v = check(&lab.b, &node);
    assert!(v["reasons"] == json!([]) && v["loses"].is_null(), "{v}");
    lab.b.run(lab.b.m().migrate(VM, Trip { node, ..lab.fast_trip() })).unwrap();
    assert_eq!(settings(&lab.a).resources, Some(later), "it has everything again, and what was changed there");
    assert_eq!(settings(&lab.a).gives_back(), new.gives_back());
    OLD.lock().unwrap().retain(|d| *d != lab.b.data);
}

#[test]
fn can_be_cancelled_and_gives_up_if_it_does_not_converge() {
    let lab = Lab::new();
    lab.start();
    for point in ["source prepared", "source copying", "source promised", "source stopped"] {
        let gate = lab.a.gate(point);
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        // Once stopped nothing else has its turn, and waiting for it would end the move.
        if point != "source stopped" {
            let busy = lab.a.run(lab.a.m().snapshot_create(VM, "x")).unwrap_err().message;
            assert!(busy.contains("moved"), "{busy}");
        }
        if point == "source prepared" {
            let m = lab.a.m().entry(VM).unwrap().moving.lock().unwrap().clone().unwrap();
            m.record.lock().unwrap().stage = Kept;
            lab.a.m().cancel_migration(VM).unwrap();
            m.record.lock().unwrap().stage = Copying;
        }
        lab.a.m().cancel_migration(VM).unwrap();
        gate.open.send_replace(true);
        let (state, text) = lab.result(id);
        assert!(state == State::Error && text.contains("cancelled") && text.contains("stays"), "{text}");
        GATES.lock().unwrap().remove(&lab.a.data);
        assert!(std::ptr::eq(lab.settled(), &lab.a));
        lab.check_clean(&lab.a);
        let n = lab.a.number();
        until("it goes on", || lab.a.number() > n + 5);
    }
    assert!(lab.a.run(async { lab.a.m().cancel_migration(VM) }).is_err());
    for pause in [0, 199, 10_001] {
        let trip = Trip { pause_ms: Some(pause), ..lab.trip() };
        assert!(lab.a.run(lab.a.m().migrate(VM, trip)).unwrap_err().message.contains("longest pause"));
    }
    // Much faster than 1 MiB per second.
    let e = lab.a.m().entry(VM).unwrap();
    lab.a.run(async { e.qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk1 \"write -P 7 0 50M\"" }))).await.unwrap() });
    let trip = Trip { limit_mib: Some(1), patience_secs: Some(0), never_slow: true, ..lab.trip() };
    let (state, text) = lab.result(lab.launch(trip));
    assert!(state == State::Error && text.contains("writes to its disks without rest"), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.check_clean(&lab.a);
    lab.check_numbers(&lab.a, 0);
    // After all those, one that is let go ends.
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
}

/// What the disks of the machine accept per second, all together. Without a limit, nothing.
fn limits(side: &Side) -> u64 {
    side.run(async {
        let all = side.m().entry(VM).unwrap().qmp("query-block", None).await.unwrap();
        all.as_array().unwrap().iter().map(|b| b["inserted"]["bps_wr"].as_u64().unwrap_or(0) + b["inserted"]["iops_wr"].as_u64().unwrap_or(0)).sum()
    })
}

fn press(side: &Side) -> super::super::brake::Brake {
    let e = side.m().entry(VM).unwrap();
    let mut b = super::super::brake::Brake::new(0..2);
    until("the disks are limited", || {
        side.run(async { b.press(&e, e.written(0..2).await.unwrap()).await }).unwrap();
        limits(side) > 0
    });
    b
}

#[test]
fn a_limit_on_the_disks_never_stays() {
    let mut lab = Lab::new();
    lab.start();
    let e = lab.a.m().entry(VM).unwrap();
    let b = press(&lab.a);
    assert!(b.why().unwrap().contains("until it is"));
    let n = lab.a.number();
    until("it goes on, slower", || lab.a.number() > n + 5);
    lab.a.run(b.release(&e));
    assert_eq!(limits(&lab.a), 0);
    drop(e);
    // The server dies, and the next one takes it off.
    drop(press(&lab.a));
    assert!(limits(&lab.a) > 0);
    lab.a.kill();
    lab.a.open();
    lab.a.run(lab.a.m().adopt());
    assert_eq!(limits(&lab.a), 0);
    // A migration that is given up, too.
    let gate = lab.a.gate("source promised");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    drop(press(&lab.a));
    lab.a.m().cancel_migration(VM).unwrap();
    gate.open.send_replace(true);
    assert_eq!(lab.result(id).0, State::Error);
    GATES.lock().unwrap().remove(&lab.a.data);
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    assert_eq!(limits(&lab.a), 0);
    lab.check_numbers(&lab.a, n);
}

#[test]
fn a_disk_that_never_rests_can_be_moved_and_the_move_cancelled() {
    let lab = Lab::new();
    let drive = Drive::new(&lab.a);
    lab.start();
    let qemu = lab.a.qemu().unwrap().pid;
    let start = |to: Option<&str>| {
        let (m, to) = (lab.a.m().clone(), to.map(String::from));
        lab.a.rt.as_ref().unwrap().spawn(async move { m.move_disk(VM, 0, to).await })
    };
    let (mut cancelled, mut home) = (0, true);
    for ms in (0..30).map(|i| i * 8) {
        let work = start(if home { Some("fast") } else { None });
        std::thread::sleep(Duration::from_millis(ms));
        let _ = lab.a.m().cancel_disk_move(VM);
        match lab.a.run(work).unwrap() {
            Ok(()) => home = !home,
            Err(e) => {
                assert!(e.message.contains("cancelled"), "{}", e.message);
                cancelled += 1;
            }
        }
        assert_eq!(lab.a.qemu().map(|q| q.pid), Some(qemu), "the same process goes on");
        assert_eq!(limits(&lab.a), 0);
        let n = lab.a.number();
        until("the guest goes on", || lab.a.number() > n + 5);
        until("only one copy is left", || { lab.a.run(lab.a.m().clean_leftovers()); drive.disks() == !home as usize });
    }
    assert!(cancelled > 0);
    for _ in 0..2 {
        lab.a.run(start(if home { Some("fast") } else { None })).unwrap().unwrap();
        home = !home;
    }
    println!("{cancelled} moves cancelled; limited {} times", super::super::brake::PRESSED.load(Ordering::SeqCst));
    assert_eq!(limits(&lab.a), 0);
    let n = lab.a.number();
    lab.check_numbers(&lab.a, n);
}

/// Its QEMU waits for somebody to control it, so nobody else would end it.
#[test]
fn a_target_that_dies_just_after_starting_its_qemu_leaves_none() {
    for point in ["target spawned", "target noted"] {
        let mut lab = Lab::new();
        lab.start();
        let gate = lab.b.gate(point);
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        let pid = Pid::from_u32(std::fs::read_to_string(starting(&lab.b.dir())).unwrap().parse().unwrap());
        let runs = || {
            let mut sys = System::new();
            sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
            sys.process(pid).is_some_and(crate::process::runs)
        };
        lab.b.kill();
        assert!(runs(), "{point}: there was nothing to end");
        lab.b.open();
        assert!(!runs(), "{point}: it was left waiting");
        assert!(std::ptr::eq(lab.settled(), &lab.a), "{point}");
        let n = lab.a.number();
        lab.check_numbers(&lab.a, n);
    }
}

/// The same machine moves twice. The first time it fails, and what is left of that arrives later than
/// the second one, which worked: the only copy is at the target.
#[test]
fn a_connection_that_ends_late_does_not_delete_what_came_after() {
    let lab = Lab::new();
    lab.start();
    let (late, stopped) = (lab.b.gate("target hung up"), lab.a.gate("source stopped"));
    let id = lab.launch(lab.trip());
    lab.reaches(&stopped, id);
    lab.a.m().cancel_migration(VM).unwrap();
    stopped.open.send_replace(true);
    assert_eq!(lab.result(id).0, State::Error);
    GATES.lock().unwrap().remove(&lab.a.data);
    until("only that connection is left", || *late.here.borrow() && lab.a.unsettled() == 0 && lab.b.m().all_moves().is_empty());
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!(state, State::Ok, "{text}");
    until("the source has deleted its own", || lab.a.unsettled() == 0 && !lab.a.has_machine());
    let n = lab.b.number();
    late.open.send_replace(true);
    std::thread::sleep(Duration::from_secs(2));
    assert!(lab.b.dir().join("config.json").exists() && std::ptr::eq(lab.settled(), &lab.b));
    let left = lab.b.m().all_moves().len();
    assert_eq!(std::fs::read_dir(lab.b.data.join("moves")).unwrap().count(), left, "a record that nobody would delete");
    lab.check_numbers(&lab.b, n);
}

#[test]
fn a_restart_does_not_delete_what_came_after() {
    let mut lab = Lab::new();
    lab.start();
    let gate = lab.b.gate("target received");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let folder = lab.b.data.join("moves");
    let file = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "json")).unwrap();
    let record: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    lab.wire.send_replace(Wire::Cut);
    gate.open.send_replace(true);
    assert_eq!(lab.result(id).0, State::Error);
    GATES.lock().unwrap().remove(&lab.b.data);
    lab.wire.send_replace(Wire::Up);
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!(state, State::Ok, "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    let n = lab.b.number();
    // The records of the first one, as if the source had never said that it knows.
    lab.b.kill();
    for (stage, id) in [("refused", "a".repeat(32)), ("arriving", "b".repeat(32))] {
        let mut r = record.clone();
        (r["stage"], r["id"]) = (json!(stage), json!(id));
        std::fs::write(folder.join(format!("{id}.json")), r.to_string()).unwrap();
    }
    lab.b.open();
    assert!(lab.b.has_machine() && lab.b.dir().join("config.json").exists());
    // The refused one stays until its source says that it knows, and here nobody will.
    until("only the refused one is left", || std::fs::read_dir(&folder).unwrap().count() == 1);
    assert!(folder.join(format!("{}.json", "a".repeat(32))).exists());
    assert!(lab.b.unsettled() == 0 && !lab.a.has_machine() && lab.a.qemu().is_none() && lab.running() == 1);
    lab.check_numbers(&lab.b, n);
}

/// It is a device of its own, and the memory of the machine says it.
#[test]
fn the_console_of_an_android_is_there_when_it_goes_on() {
    let live = Live { version: (10, 0), machine: "pc-q35-10.0".into(), accel: "kvm".into(), cpu: "host".into(), helps: vec![], nests: None, processor: Processor { model: "One".into(), features: String::new() }, running: true, level: None, long_queues: None };
    for (system, stays) in [("android", "Android"), ("windows", "Other")] {
        let vm: Vm = serde_json::from_value(json!({ "id": 100, "settings": { "name": "a", "cores": 1, "memory_mib": 512, "system": system }, "disks": [] })).unwrap();
        assert_eq!(live.args(&vm, |vm, _| vec![format!("{:?}", vm.settings.system)]).unwrap()[0], stays);
    }
}

/// An earlier version refused a machine and the server ended before it deleted its copy.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_had_to_be_deleted_does_not_start_by_itself() {
    for (later, here) in [(true, true), (false, true), (false, false)] {
        let mut lab = backup::tests::Lab::new().await;
        let (id, folder) = ("a".repeat(32), lab.1.join("vms/100"));
        let r = Record { id: id.clone(), node: "n".into(), stage: Refused, vm: lab.0.entry(VM).unwrap().vm(), live: false, resume: false, hooked: false, runtime: None, stays: false, stale: false, boot: None, marked: false, doubtful: None, recalled: false, rules: None, told: vec![] };
        std::fs::write(lab.1.join("moves").join(format!("{id}.json")), serde_json::to_vec(&r).unwrap()).unwrap();
        if later {
            // It came again after that, so it is another copy.
            std::thread::sleep(Duration::from_millis(50));
            std::fs::write(folder.join("config.json"), serde_json::to_vec(&r.vm).unwrap()).unwrap();
        }
        lab.0 = backup::tests::Lab::open(&lab.1);
        let e = lab.0.entry(VM).unwrap();
        assert_eq!(e.require_here().is_ok(), later);
        if later {
            assert!(lab.0.nodes_view()["moves"].as_array().unwrap().is_empty());
            continue;
        }
        let v = &lab.0.nodes_view()["moves"][0];
        assert_eq!((&v["stage"], &v["decide"]), (&json!("refused"), &json!(true)));
        assert!(lab.0.start(VM).await.unwrap_err().message.contains("decide"));
        assert!(lab.0.delete(VM).await.is_err());
        // The other node says that it knows: that does not tell what is here.
        let m = lab.0.find_move(&id).unwrap();
        lab.0.discard(&m, false).await.unwrap();
        assert!(folder.join("disk-0.qcow2").exists() && lab.0.find_move(&id).is_some());
        lab.0.decide(&id, here).await.unwrap();
        assert_eq!((lab.0.entry(VM).is_ok(), folder.exists()), (here, here));
        lab.0 = backup::tests::Lab::open(&lab.1);
        assert_eq!(lab.0.entry(VM).is_ok_and(|e| e.require_here().is_ok()), here, "it is not asked twice");
    }
}

/// Every state in which a power cut can leave the folder, for each record that deletes it.
#[test]
fn a_restart_only_deletes_what_arrived_with_that_move() {
    let data = std::env::temp_dir().join(format!("oxhive-arrivals-{}", crate::auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(data.join("moves")).unwrap();
    let (id, dir) = ("a".repeat(32), data.join("vms/100"));
    let vm: Vm = serde_json::from_value(json!({
        "id": 100, "settings": { "name": "x", "cores": 1, "memory_mib": 64 },
        "disks": [{ "size_gib": 1, "bus": "virtio", "place": { "location": "fast", "file": "s/x-0-1.qcow2" } }],
    })).unwrap();
    // (who the folder belongs to, whether it is a whole machine, whether it stays)
    let cases = [(None, true, true), (None, false, true), (Some("b".repeat(32)), true, true), (Some(id.clone()), false, false), (Some(id.clone()), true, false)];
    for stage in [Arriving, Refused] {
        for (mark, whole, stays) in &cases {
            for halfway in [false, true] {
                let _ = std::fs::remove_dir_all(data.join("vms"));
                let _ = std::fs::remove_file(data.join("leftovers.json"));
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("disk-0.qcow2"), "data").unwrap();
                if *whole {
                    std::fs::write(dir.join("config.json"), "{}").unwrap();
                }
                if let Some(m) = mark {
                    std::fs::write(dir.join(MARK), m).unwrap();
                }
                let old = aside(&dir, &id);
                if halfway {
                    std::fs::create_dir(&old).unwrap();
                }
                if halfway && !stays {
                    // It was taken out already, and nothing has come since.
                    std::fs::remove_dir(&old).unwrap();
                    std::fs::rename(&dir, &old).unwrap();
                }
                let r = Record { id: id.clone(), node: "n".into(), stage, vm: vm.clone(), live: false, resume: false, hooked: false, runtime: None, stays: false, stale: false, boot: None, marked: false, doubtful: None, recalled: false, rules: None, told: vec![] };
                let file = data.join("moves").join(format!("{id}.json"));
                std::fs::write(&file, serde_json::to_vec(&r).unwrap()).unwrap();
                // Twice: the second one finds what the first one left.
                for _ in 0..2 {
                    load(&data, &storage::Storage::load(&data).unwrap()).unwrap();
                    assert_eq!((dir.join("disk-0.qcow2").exists(), old.exists()), (*stays, false), "{stage:?} {mark:?} {whole} {halfway}");
                }
                assert_eq!(file.exists(), stage == Refused);
                let volumes = std::fs::read_to_string(data.join("leftovers.json")).unwrap_or_default().contains("x-0-1");
                assert_eq!(volumes, !stays && !halfway, "its disks in other places: {stage:?} {mark:?} {whole} {halfway}");
            }
        }
    }
    std::fs::remove_dir_all(data).unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    KillSource,
    KillTarget,
    KillSourceQemu,
    KillTargetQemu,
    /// The whole node goes down: the server and its QEMU.
    TargetDown,
    /// Both nodes go down.
    AllDown,
    /// Only both servers.
    KillServers,
    /// A node goes down, and what its system had not put on disk yet is lost.
    PowerSource,
    PowerTarget,
    PowerBoth,
    Cut,
    Silence,
}
use Fault::*;

/// Who must have the machine after a fault at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    /// At the source, without having noticed.
    Source,
    /// At the source, but it was switched off.
    SourceOff,
    Target,
    /// At the target, but it was switched off.
    TargetOff,
    /// It arrived, but its QEMU died: a person decides.
    Undecided,
}
use Expect::*;

/// Each point takes about ten seconds. Those with a `*` are close to another one, and `pact` tries
/// all of them on paper: they are only done with OXHIVE_TEST_EVERY=1, after changing how machines move.
fn chosen(point: &'static str) -> Option<&'static str> {
    match point.strip_suffix('*') {
        Some(p) => std::env::var_os("OXHIVE_TEST_EVERY").map(|_| p),
        None => Some(point),
    }
}

/// Interrupts a migration at one point, checks the key rule there, and lets everything recover.
fn fault(point: &'static str, fault: Fault, expect: Expect) {
    let Some(point) = chosen(point) else { return };
    fault_in(&mut Lab::new(), false, point, fault, expect);
}

/// `stay`: without copying the disks.
fn fault_in(lab: &mut Lab, stay: bool, point: &'static str, fault: Fault, expect: Expect) {
    let name = format!("{fault:?} at {point:?}");
    println!("{name}");
    lab.start();
    let before = lab.a.number();
    let at_source = point.starts_with("source");
    let gate = if at_source { lab.a.gate(point) } else { lab.b.gate(point) };
    // With a delay the end of its disks is part of the pause.
    let pause_ms = matches!(*lab.wire.borrow(), Wire::Far(_)).then_some(5000);
    let id = lab.launch(Trip { disks: Some(if stay { Disks::Stay } else { Disks::Copy }), pause_ms, ..if at_source { lab.trip() } else { lab.fast_trip() } });
    lab.reaches(&gate, id);
    assert!(lab.running() <= 1, "{name}: both run");
    match fault {
        KillSource => lab.a.kill(),
        KillTarget => lab.b.kill(),
        KillSourceQemu => lab.a.kill_qemu(),
        KillTargetQemu => lab.b.kill_qemu(),
        TargetDown | AllDown | KillServers => {
            lab.b.kill();
            if fault != TargetDown {
                lab.a.kill();
            }
            // Without its server, a QEMU that was still receiving may have ended already.
            if fault != KillServers && let Some(rt) = lab.b.qemu() {
                is_alive(&rt, true);
            }
            if fault == AllDown {
                lab.a.kill_qemu();
            }
        }
        PowerSource => lab.a.lose_power(),
        PowerTarget => lab.b.lose_power(),
        PowerBoth => {
            lab.a.lose_power();
            lab.b.lose_power();
        }
        Cut => { lab.wire.send_replace(Wire::Cut); }
        Silence => { lab.wire.send_replace(Wire::Silent); }
    }
    gate.open.send_replace(true);
    for s in [&lab.a, &lab.b] {
        GATES.lock().unwrap().remove(&s.data);
    }
    // Long enough for whoever is left to do something wrong.
    for _ in 0..15 {
        assert!(lab.running() <= 1, "{name}: both run");
        std::thread::sleep(Duration::from_millis(100));
    }
    match fault {
        KillSource | PowerSource => lab.a.open(),
        KillTarget | TargetDown | PowerTarget => lab.b.open(),
        AllDown | KillServers | PowerBoth => {
            lab.a.open();
            lab.b.open();
        }
        Silence => {
            std::thread::sleep(ANSWER + SILENCE);
            assert!(lab.running() <= 1, "{name}: both run");
            // The old connections do not come back to life.
            lab.wire.send_replace(Wire::Cut);
            std::thread::sleep(Duration::from_millis(200));
            lab.wire.send_replace(Wire::Up);
        }
        Cut => { lab.wire.send_replace(Wire::Up); }
        _ => {}
    }
    if expect == Undecided {
        until(&name, || lab.a.m().nodes_view()["moves"][0]["decide"] == true);
        let disks = |s: &Side| (0..2).all(|i| disk_path(&s.dir(), i).exists());
        assert!(lab.a.has_machine() && disks(&lab.a) && disks(&lab.b), "{name}: no copy may be deleted");
        let e = lab.a.run(lab.a.m().start(VM)).unwrap_err().message;
        assert!(!e.contains("already running") && lab.a.run(lab.a.m().stop(VM)).is_err(), "{name}: {e}");
        assert_eq!(lab.running(), 0, "{name}");
        // It is given back, and the source goes on where it was.
        let m = lab.b.m().all_moves()[0].record().id;
        until("it can be decided", || lab.b.run(lab.b.m().decide(&m, false)).is_ok());
    }
    let has = lab.settled();
    let gone = matches!(expect, Target | TargetOff);
    assert_eq!(std::ptr::eq(has, &lab.b), gone, "{name}");
    assert_eq!(lab.released(), gone as usize, "{name}: who had access to the machine");
    if !matches!(fault, KillSource | AllDown | KillServers | PowerSource | PowerBoth) {
        let (state, text) = lab.result(id);
        assert!(gone || state == State::Error, "{name}: {text}");
    }
    if expect == TargetOff {
        assert_eq!(lab.running(), 0, "{name}");
        lab.b.run(lab.b.m().start(VM)).unwrap();
        return;
    }
    if expect == SourceOff || matches!(fault, AllDown | PowerBoth) {
        until(&name, || lab.a.qemu().is_none());
        lab.a.run(lab.a.m().start(VM)).unwrap();
        return;
    }
    let since = Instant::now();
    while lab.running() != 1 {
        assert!(since.elapsed() < Duration::from_secs(60), "{name}: it does not run, but it is {:?}", lab.net.block_on(has.status()));
        std::thread::sleep(Duration::from_millis(50));
    }
    lab.check_clean(has);
    lab.check_numbers(has, before);
}

const BEFORE: [&str; 6] = ["source copying", "source armed*", "source promised", "source stopped*", "source copied*", "source ready"];

#[test]
fn a_dead_server_at_the_source() {
    for p in BEFORE {
        fault(p, KillSource, Source);
    }
    // It did not get to tell the target, but it was about to: it tells it when it returns.
    for p in ["source handed", "source told", "source moved", "source gone"] {
        fault(p, KillSource, Target);
    }
}

#[test]
fn a_dead_server_at_the_target() {
    for p in ["target arriving", "target armed", "target complete", "target received"] {
        fault(p, KillTarget, Source);
    }
    for p in ["target owned", "target resumed*", "target started"] {
        fault(p, KillTarget, Target);
    }
    for p in ["source copying*", "source promised", "source stopped*"] {
        fault(p, KillTarget, Source);
    }
    fault("source handed", KillTarget, Target);
}

#[test]
fn a_dead_source_while_the_target_acts() {
    fault("target armed*", KillSource, Source);
    fault("target received", KillSource, Source);
    // It had been told already, so the source learns it when it returns.
    fault("target owned", KillSource, Target);
    fault("target resumed*", KillSource, Target);
}

#[test]
fn a_dead_qemu_at_the_source() {
    for p in BEFORE.iter().take(4) {
        fault(p, KillSourceQemu, SourceOff);
    }
    // All its memory has left already, so the machine can go on at the target.
    fault("source copied", KillSourceQemu, Target);
    fault("source handed*", KillSourceQemu, Target);
}

#[test]
fn a_dead_qemu_at_the_target() {
    for p in BEFORE {
        // At the last one everything had arrived, and the target says that it never started.
        fault(p, KillTargetQemu, Source);
    }
    fault("source handed", KillTargetQemu, Source);
    fault("target owned", KillTargetQemu, Undecided);
}

#[test]
fn nodes_that_go_down() {
    for p in ["source promised*", "source stopped*", "source ready*", "source handed"] {
        // Its seal says that it was not told to start.
        fault(p, TargetDown, Source);
        fault(p, AllDown, SourceOff);
    }
    for p in ["target owned*", "target resumed"] {
        fault(p, TargetDown, Undecided);
        fault(p, AllDown, Undecided);
    }
    for p in ["source promised*", "source ready"] {
        fault(p, KillServers, Source);
    }
    fault("source handed", KillServers, Target);
    fault("target owned", KillServers, Target);
    fault("source told*", KillServers, Target);
}

#[test]
fn nodes_that_lose_what_was_not_on_disk_yet() {
    for p in ["source armed*", "source promised*", "source ready", "source handed"] {
        // The target never ran it, and says so.
        fault(p, PowerSource, SourceOff);
    }
    for p in ["target owned", "target resumed*", "source told*"] {
        fault(p, PowerSource, Target);
    }
    for p in ["target armed", "source promised*", "source copied"] {
        fault(p, PowerTarget, Source);
    }
    // The source knows that it told it, or tried to, so it does not go on by itself.
    for p in ["source ready", "source handed*", "target owned", "target resumed*"] {
        fault(p, PowerTarget, Undecided);
    }
    fault("source armed", PowerBoth, SourceOff);
    for p in ["source ready", "source handed*", "target resumed*"] {
        fault(p, PowerBoth, Undecided);
    }
}

#[test]
fn a_broken_connection() {
    for p in BEFORE.iter().take(5) {
        fault(p, Cut, Source);
    }
    fault("target armed*", Cut, Source);
    for p in ["source ready", "source handed", "target owned*", "target resumed", "source told*", "target started*"] {
        fault(p, Cut, Target);
    }
}

/// With some delay the copy of its disks comes to its end once the machine is stopped, so there is more that can fail then: before QEMU says
/// that nothing is left, before they are closed, and before the machine is handed over.
#[test]
fn faults_while_its_disks_come_to_their_end() {
    let far = |point, what, expect| {
        let Some(point) = chosen(point) else { return };
        let mut lab = Lab::new();
        lab.wire.send_replace(Wire::Far(20));
        fault_in(&mut lab, false, point, what, expect);
    };
    for p in ["source stopped*", "source disks ended*", "source disks closed*"] {
        for what in [Cut, Silence, KillTarget, KillTargetQemu, TargetDown] {
            far(p, what, Source);
        }
        far(p, KillSource, Source);
        far(p, KillSourceQemu, SourceOff);
        far(p, PowerSource, SourceOff);
    }
    far("source stopped", PowerTarget, Source);
    far("source disks closed", PowerTarget, Source);
    far("source disks closed", AllDown, SourceOff);
}

/// It never has a moment with nothing left to copy. Without room in its pause it stays, and says for how long it would be stopped; with it,
/// it moves, and is not stopped for longer.
#[test]
fn restless_disks_come_to_their_end_within_the_pause() {
    let lab = Lab::new();
    lab.start();
    let (n, qemu) = (lab.a.number(), lab.a.qemu().unwrap().pid);
    lab.wire.send_replace(Wire::Far(60));
    // It is said before anybody moves it.
    let v = lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap();
    println!("said before: {}", v["restless_ms"]);
    assert!(v["restless_ms"].as_u64().is_some_and(|ms| (1300..6000).contains(&ms)), "{v}");
    let (state, text) = lab.result(lab.launch(Trip { patience_secs: Some(15), pause_ms: Some(300), ..lab.fast_trip() }));
    assert!(state == State::Error && text.contains("It would have to be stopped for") && text.contains("as it was"), "{text}");
    assert!(!text.contains("It was stopped for") || is_fragile(&lab.a.run(async { lab.a.m().entry(VM).unwrap().qmp("query-version", None).await.unwrap() })), "{text}");
    assert_eq!(lab.a.qemu().map(|q| q.pid), Some(qemu), "the same process goes on");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.check_clean(&lab.a);
    // Somebody accepts a longer one while it waits.
    let id = lab.launch(Trip { pause_ms: Some(300), ..lab.fast_trip() });
    until("it says what it needs", || lab.a.m().entry(VM).unwrap().moving.lock().unwrap().as_ref().is_some_and(|m| m.need.lock().unwrap().told.is_some()));
    let phase = lab.a.m().entry(VM).unwrap().moving.lock().unwrap().as_ref().unwrap().progress.lock().unwrap().phase;
    assert_eq!(phase, "disks");
    lab.a.m().allow_pause(VM, 8000).unwrap();
    let (state, text) = lab.result(id);
    println!("{text}");
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    let stopped: u64 = text.split("was stopped for ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(stopped < 8000, "{text}");
    lab.wire.send_replace(Wire::Up);
    lab.check_numbers(&lab.b, n);
}

/// The end of the copy does not come when the machine is already stopped: it does not wait for the disks for longer than its pause.
#[test]
fn a_machine_does_not_wait_stopped_for_its_disks() {
    let lab = Lab::new();
    lab.start();
    ENDLESS.lock().unwrap().push(lab.a.data.clone());
    let gate = lab.a.gate("source stopped");
    let id = lab.launch(Trip { pause_ms: Some(1500), ..lab.fast_trip() });
    lab.reaches(&gate, id);
    let since = Instant::now();
    gate.open();
    let n = lab.a.number();
    until("it goes on here", || lab.a.number() > n);
    println!("it goes on after {} ms", since.elapsed().as_millis());
    assert!(since.elapsed() < Duration::from_secs(5), "{:?}", since.elapsed());
    let (state, text) = lab.result(id);
    assert!(state == State::Error && text.contains("did not come to its end in"), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.check_clean(&lab.a);
    lab.check_numbers(&lab.a, n);
}

/// What is left goes up and down: it counts the most of a while, and nothing is known until the other node says how long it takes.
#[test]
fn reckons_the_end_of_the_disks() {
    let (at, job) = (Instant::now(), |left: u64, status: &str| json!({ "status": status, "current-progress": (100u64 << 20) - left, "total-progress": 100u64 << 20 }));
    let after = |ms| at + Duration::from_millis(ms);
    let mut e = Ends::new(false);
    e.since = at;
    e.see(&[job(50 << 20, "running")], at);
    assert!(e.little(after(5000)).is_none(), "it is still the copy of what there was");
    e.see(&[job(3 << 16, "running"), job(1 << 16, "ready")], after(5000));
    e.see(&[job(1 << 16, "running"), job(0, "ready")], after(5200));
    assert_eq!(e.little(after(5200)), Some(4 << 16));
    assert!(e.expect() > 1e6, "nobody has answered yet");
    e.heard(Duration::from_millis(12), Duration::from_millis(50));
    e.heard(Duration::from_millis(10), Duration::from_millis(30));
    // The drive of the other node may be slow again, and its delay is the least seen: a slow drive is not a node that is far.
    assert_eq!((e.expect(), e.delay(), e.whole()), (85.0, 60.0, 190.0));
    e.see(&[job(0, "ready"), job(0, "ready")], after(5400));
    assert!(e.ready && e.expect() == 0.0);
}

#[test]
fn a_connection_that_goes_silent() {
    fault("source copying*", Silence, Source);
    fault("source promised*", Silence, Source);
    fault("source stopped", Silence, Source);
    fault("source handed", Silence, Target);
    fault("target resumed*", Silence, Target);
}

#[test]
fn waits_for_a_short_pause_and_then_for_a_reasonable_one() {
    let ms = Duration::from_millis;
    let mut p = Pace::new();
    p.see(0, ms(30));
    p.see(20 << 20, ms(700));
    assert!((30.0..40.0).contains(&p.expect(0)));
    assert!(p.expect(20 << 20) > 400.0, "{}", p.expect(20 << 20));
    assert!(aim(ms(0), 300.0, 0.0) < 200.0 && aim(ms(0), 300.0, 0.0) < aim(ms(2000), 300.0, 0.0));
    assert_eq!([aim(ms(5000), 300.0, 0.0), aim(PATIENCE, 300.0, 0.0), aim(ms(0), 170.0, 0.0)], [300.0, 300.0, 170.0]);
    // A disk that QEMU has not counted yet is not a disk that was copied.
    let job = |now: u64, all: u64| json!({ "current-progress": now, "total-progress": all });
    let mut watch = Watch::new(Duration::from_secs(60));
    for (jobs, least) in [(vec![job(0, 0)], u64::MAX), (vec![job(5, 9), job(0, 0)], u64::MAX), (vec![job(5, 9), job(0, 7)], 11), (vec![job(9, 9), job(7, 7)], 0)] {
        watch.see(left(&jobs), "disks").unwrap();
        assert_eq!(watch.least, least);
    }
}

#[test]
fn counts_with_the_speed_of_now() {
    let (t, ms, mib) = (Instant::now(), Duration::from_millis, 1048576.0);
    let mut s = Speed::new();
    let (mut sent, mut left) = (0.0, 900.0 * mib);
    let mut go = |s: &mut Speed, at: u64, each: f64| {
        (sent, left) = (sent + each * mib, left - each * mib);
        s.see(t + ms(at), [sent, left, 2.0], true);
        (sent, left)
    };
    (0..10).for_each(|i| { go(&mut s, i * 100, 40.0); });
    assert!((s.now() * 100.0 / mib - 40.0).abs() < 0.1);
    let (sent, left) = (10..16).map(|i| go(&mut s, i * 100, 9.0)).last().unwrap();
    assert!((s.now() * 100.0 / mib - 9.0).abs() < 0.1, "the best is forgotten");
    // Held back, with nothing left, during another look or with empty memory it says nothing.
    let was = s.now();
    s.see(t + ms(1600), [sent + 1.0, left, 2.0], false);
    s.see(t + ms(1700), [sent + 2.0, left, 2.0], true);
    s.see(t + ms(1800), [sent + 3.0, 0.0, 2.0], true);
    s.see(t + ms(1900), [sent + 4.0, left, 3.0], true);
    s.see(t + ms(2000), [sent + mib, left - 300.0 * mib, 3.0], true);
    assert_eq!(s.now(), was);
}

#[test]
fn a_stopped_machine_survives_dead_servers() {
    for (point, dies, target) in [
        ("source copying", KillSource, false), ("source ready", KillSource, false), ("source handed", KillSource, true), ("source moved", KillSource, true),
        ("target arriving", KillTarget, false), ("target received", KillTarget, true), ("target owned", KillTarget, true),
    ] {
        println!("stopped, {dies:?} at {point}");
        let mut lab = Lab::new();
        lab.start();
        lab.a.run(lab.a.m().command(VM, "stop")).unwrap();
        let last = lab.a.number();
        lab.a.run(lab.a.m().stop(VM)).unwrap();
        let gate = if point.starts_with("source") { lab.a.gate(point) } else { lab.b.gate(point) };
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        let side = if dies == KillSource { &mut lab.a } else { &mut lab.b };
        side.kill();
        std::thread::sleep(Duration::from_secs(1));
        side.open();
        let has = lab.settled();
        // Once the target has everything, the answer that was lost decides whether it goes on.
        if point != "target received" {
            assert_eq!(std::ptr::eq(has, &lab.b), target, "{point}");
        }
        lab.check_disk(has, last);
        has.run(has.m().start(VM)).unwrap();
    }
}

#[test]
fn a_person_decides_if_the_other_node_never_answers() {
    let mut lab = Lab::new();
    lab.start();
    let gate = lab.a.gate("source handed");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    let before = lab.net.block_on(async { lab.a.status().await });
    assert_eq!(before.as_deref(), Some("postmigrate"));
    lab.wire.send_replace(Wire::Cut);
    gate.open.send_replace(true);
    let (state, text) = lab.result(id);
    assert!(state == State::Error && text.contains("not known"), "{text}");
    assert_eq!(lab.running(), 0, "nobody starts it");
    assert!(lab.a.run(lab.a.m().command(VM, "cont")).is_err());
    // Nor does a new server on either side.
    lab.a.kill();
    lab.b.kill();
    lab.a.open();
    lab.b.open();
    std::thread::sleep(RETRY * 3);
    assert_eq!(lab.running(), 0, "nobody starts it");
    assert!(lab.a.run(lab.a.m().command(VM, "cont")).is_err());
    let m = lab.a.m().all_moves()[0].record().id;
    until("it can be decided", || lab.a.run(lab.a.m().decide(&m, true)).is_ok());
    assert_eq!(lab.running(), 1);
    lab.check_clean(&lab.a);
    // When the other node is back, it forgets its copy.
    lab.wire.send_replace(Wire::Up);
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    lab.check_numbers(&lab.a, 1);
}

/// With the pools of `storage/volumes/tests.rs`.
#[cfg(unix)]
#[test]
#[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
fn arrives_on_volumes_and_goes_back() {
    let pools = |s: &Side| s.run(s.m().pools()).unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).filter(|n| n.starts_with("oxt") && !n.contains("small")).collect::<Vec<_>>();
    let volumes = |s: &Side| {
        s.run(s.m().clean_leftovers());
        let l = s.run(s.m().storage()).into_iter().find(|l| l["name"] == "p").unwrap();
        assert!(l["problem"].is_null() && l["unused"].as_array().unwrap().iter().all(|v| v["ours"] == false), "{l}");
        l["disks"].as_u64().unwrap()
    };
    std::env::var("OXHIVE_TEST_VOLUMES").expect("OXHIVE_TEST_VOLUMES is the socket of oxhive-volumes");
    let all = pools(&Side::new("ask"));
    assert!(!all.is_empty());
    for pool in all {
        let mut lab = Lab::new();
        lab.b.run(lab.b.m().add_pool("p", &pool)).unwrap();
        lab.start();
        let node = lab.b_print();
        let reasons = |l: &str| lab.a.run(lab.a.m().check_migration(VM, &node, Some(l.into()), Some(Disks::Copy))).unwrap()["reasons"].to_string();
        assert!(reasons("none").contains("none"), "{}", reasons("none"));
        assert_eq!(reasons("p"), "[]");
        let trip = || Trip { location: Some("p".into()), ..lab.trip() };

        // Cancelled while it copies: nothing is left there.
        let slow = Trip { limit_mib: Some(1), ..trip() };
        let gate = lab.a.gate("source copying");
        let id = lab.launch(slow);
        lab.reaches(&gate, id);
        lab.a.m().cancel_migration(VM).unwrap();
        gate.open.send_replace(true);
        assert_eq!(lab.result(id).0, State::Error);
        until("the other side is clean", || volumes(&lab.b) == 0 && lab.b.unsettled() == 0);
        GATES.lock().unwrap().remove(&lab.a.data);

        let before = lab.a.number();
        let (state, text) = lab.result(lab.launch(trip()));
        assert_eq!(state, State::Ok, "{text}");
        assert!(std::ptr::eq(lab.settled(), &lab.b));
        assert_eq!(volumes(&lab.b), 2);
        lab.check_clean(&lab.b);
        // Its server restarts, and everything is where it was.
        lab.b.kill();
        lab.b.open();
        assert_eq!(volumes(&lab.b), 2);
        lab.check_numbers(&lab.b, before);
        lab.b.run(lab.b.m().start(VM)).unwrap();
        lab.b.run(lab.b.m().stop(VM)).unwrap();
        lab.b.run(lab.b.m().delete(VM)).unwrap();
        assert_eq!(volumes(&lab.b), 0);
    }
}

/// The other nodes do not know about the other site, and both could run the machine.
#[test]
fn one_that_the_other_site_may_have_does_not_move() {
    let lab = Lab::new();
    let ask = || lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, None)).unwrap()["reasons"].to_string();
    assert_eq!(ask(), "[]");
    std::fs::write(lab.a.data.join(super::super::replicas::FILE), b"{").unwrap();
    assert!(ask().contains("It is not known whether the other site"), "{}", ask());
    let e = lab.a.run(lab.a.m().migrate(VM, lab.trip())).unwrap_err();
    assert!(e.message.contains("other site") && lab.a.has_machine() && !lab.b.has_machine(), "{}", e.message);
}
