//! Two managers with a data folder each and one location that both see, and real QEMUs with
//! nothing to boot.

use super::*;
use crate::manager::backup::tests::Lab;
use crate::devices::with_a_device;
use crate::manager::backup::{Job, Occupied};
use crate::model::{Bus, NewDisk};

struct Pair {
    root: PathBuf,
    a: Arc<Manager>,
    b: Arc<Manager>,
}

const VM: u32 = 100;

/// What a person does on a node once it is known that a machine can start there, and before it does.
type Person = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;
static PEOPLE: Mutex<BTreeMap<PathBuf, Person>> = Mutex::new(BTreeMap::new());

pub(super) async fn meanwhile(data: &Path) {
    let person = PEOPLE.lock().unwrap().remove(data);
    if let Some(p) = person {
        p.await;
    }
}

/// Data folders whose disks count as being on a network drive.
static FAR: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

pub(super) fn is_far(data: &Path) -> bool {
    FAR.lock().unwrap().iter().any(|d| d == data)
}

/// Data folders whose QEMUs do not answer. With `true` they advance. With `false` their drive hangs, and they do not
/// end either when they are told to.
static PRETENDED: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

pub(in crate::manager) fn pretended(data: &Path) -> Option<bool> {
    PRETENDED.lock().unwrap().get(data).copied()
}

fn pretend(m: &Manager, what: Option<bool>) {
    let mut all = PRETENDED.lock().unwrap();
    match what {
        Some(advances) => drop(all.insert(m.data.clone(), advances)),
        None => drop(all.remove(&m.data)),
    }
}

impl Pair {
    /// Machine 100 is on `a`, with its disk in the location that `b` calls by another name.
    async fn new(firmware: &str) -> Self {
        let root = std::env::temp_dir().join(format!("oxhive-pair-{}", crate::auth::random_hex(6).unwrap()));
        for d in ["a", "b", "shared"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let p = Self { a: Lab::open(&root.join("a")), b: Lab::open(&root.join("b")), root };
        let shared = p.root.join("shared");
        p.a.add_location("nas", shared.to_str().unwrap()).await.unwrap();
        p.b.add_location("store", shared.to_str().unwrap()).await.unwrap();
        p.create(json!({ "name": "web", "cores": 1, "memory_mib": 64, "networks": [], "firmware": firmware, "autostart": {} }), Some("nas")).await;
        p
    }

    async fn create(&self, settings: Value, location: Option<&str>) {
        let disk = NewDisk { size_gib: 1, bus: Bus::Virtio, location: location.map(Into::into) };
        self.a.create(None, serde_json::from_value(settings).unwrap(), vec![disk]).await.unwrap();
    }

    fn identity(&self) -> String {
        self.a.ha_list()["machines"][0]["identity"].as_str().unwrap().into()
    }

    /// Protected on `a`, and off: `b` can start it.
    async fn left(&self) -> String {
        let id = self.identity();
        self.a.start(VM).await.unwrap();
        self.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
        self.a.ha_stop(VM, None, 1).await.unwrap();
        id
    }

    async fn io(m: &Manager, line: &str) {
        let line = format!("qemu-io disk0 \"{line}\"");
        m.entry(VM).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.unwrap();
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        for m in [&self.a, &self.b] {
            for rt in m.entries().iter().filter_map(|e| e.runtime()) {
                // SAFETY: no pointers; a QEMU of this test.
                unsafe { libc::kill(rt.pid as i32, libc::SIGKILL) };
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn state(m: &Manager) -> Value {
    m.ha_list()["machines"][0].clone()
}

async fn until(what: &str, f: impl AsyncFn() -> bool) {
    for _ in 0..300 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

async fn is_off(m: &Manager) -> bool {
    m.refresh(&m.entry(VM).unwrap()).await;
    m.entry(VM).unwrap().runtime().is_none()
}

fn said<T: std::fmt::Debug>(r: Result<T>) -> String {
    r.unwrap_err().message
}

#[tokio::test(flavor = "multi_thread")]
async fn one_without_memory_is_a_crash_that_says_so() {
    let p = Pair::new("bios").await;
    let (m, id, e) = (&p.a, p.identity(), p.a.entry(VM).unwrap());
    let kill = async || {
        // SAFETY: no pointers; a QEMU of this test.
        unsafe { libc::kill(e.runtime().unwrap().pid as i32, libc::SIGKILL) };
        until("it is off", async || is_off(m).await).await;
    };
    m.ha_start(VM, &id, 1, guard::now() + 60_000).await.unwrap();
    kill().await;
    assert!(state(m)["why"] == "crashed" && state(m)["starved"].is_null(), "{}", state(m));
    // The proof comes afterwards.
    m.starved_late(&e, By::Node);
    let s = state(m);
    assert!(s["why"] == "crashed" && s["starved"] == true && s["note"].as_str().unwrap().contains("ran out of memory"), "{s}");
    let saved = std::fs::read_to_string(p.root.join(format!("a/protected/{VM}.json"))).unwrap();
    assert!(saved.contains(r#""starved":true"#) || saved.contains(r#""starved": true"#), "it outlives the server: {saved}");
    // The next one is another matter, and what it is told late does not reach it.
    m.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    m.starved_late(&e, By::Node);
    kill().await;
    assert!(state(m)["why"] == "crashed" && state(m)["starved"].is_null(), "{}", state(m));
}

#[tokio::test]
async fn only_an_order_with_a_new_epoch_starts_a_protected_machine() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    m.start(VM).await.unwrap();
    m.ha_extend(VM, None, 3, soon()).await.unwrap();
    assert!(state(m)["marked"] == true && state(m)["until"].is_u64() && state(m)["epoch"] == 3, "{}", state(m));
    assert!(said(m.ha_extend(VM, None, 2, soon()).await).contains("closed"));
    assert!(m.ha_stop(VM, None, 2).await.is_err());
    assert!(m.ha_stop(VM, None, 3).await.unwrap());
    assert_eq!((state(m)["state"].clone(), state(m)["why"].clone()), (json!("off"), json!("ended")));

    // A mark alone is only for what is off, and an older one is not accepted.
    m.ha_free(VM, None, 3).await.unwrap();
    let e = m.entry(VM).unwrap();
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;
    m.start(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 4).await).contains("running"));
    assert!(state(m)["until"].is_null() && state(m)["marked"] == false && m.entry(VM).unwrap().runtime().is_some());
    m.stop(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 3).await).contains("closed"));
    // Another node does not have its devices.
    let without = m.entry(VM).unwrap().vm();
    m.save(&m.entry(VM).unwrap(), with_a_device(&without)).unwrap();
    assert!(said(m.ha_mark(VM, None, 4).await).contains("DataTraveler (drive)"));
    m.save(&m.entry(VM).unwrap(), without).unwrap();
    m.ha_mark(VM, None, 4).await.unwrap();
    assert!(state(m)["marked"] == true && state(m)["epoch"] == 4 && state(m)["state"] == "off", "{}", state(m));

    // Off and marked, nobody may start it or touch its disks, however they ask.
    assert!(said(m.start(VM).await).contains("protected"));
    let settings = Settings { memory_mib: 128, ..m.entry(VM).unwrap().vm().settings };
    for wait in [false, true] {
        assert!(said(m.update(VM, settings.clone(), wait).await).contains("protected"));
    }
    assert!(said(m.delete(VM).await).contains("protected"));
    assert!(said(m.snapshot_create(VM, "x").await).contains("protected"));
    assert!(said(m.resize_disk(VM, 0, 2).await).contains("protected"));
    assert!(said(m.change_bus(VM, 0, Bus::Sata).await).contains("protected"));
    assert!(m.move_disk(VM, 0, None).await.is_err());
    assert!(m.add_disk(VM, NewDisk { size_gib: 1, ..Default::default() }).await.is_err());

    assert!(said(m.ha_start(VM, &id, 4, soon()).await).contains("closed"));
    assert!(said(m.ha_start(VM, "another", 5, soon()).await).contains("same number"));
    assert!(m.ha_start(VM, &id, 5, guard::now()).await.is_err());
    // Even if it did not start, that epoch was used.
    assert!(said(m.ha_start(VM, &id, 5, soon()).await).contains("closed"));
    m.ha_start(VM, &id, 6, soon()).await.unwrap();
    assert!(said(m.ha_migrate(&Arc::new(Tasks::load(p.root.join("tasks"))), VM, None, 2, "b").await).contains("deadline"));
    let e = m.entry(VM).unwrap();
    assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");

    // Free, it is like any other, and nothing of before comes back.
    m.ha_free(VM, None, 6).await.unwrap();
    assert!(state(m)["until"].is_null() && state(m)["marked"] == false);
    assert!(m.ha_extend(VM, None, 6, soon()).await.is_err());
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;
    m.stop(VM).await.unwrap();
    m.start(VM).await.unwrap();
    m.stop(VM).await.unwrap();
    m.delete(VM).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_never_starts_a_suspended_machine_without_its_memory() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    m.start(VM).await.unwrap();
    m.ha_extend(VM, None, 1, soon()).await.unwrap();
    assert!(said(m.suspend(VM).await).contains("protected by high availability"));
    m.ha_free(VM, None, 1).await.unwrap();
    m.suspend(VM).await.unwrap();
    assert!(said(m.ha_mark(VM, None, 2).await).contains("suspended"));
    // Even if it were ordered: with a memory that cannot be used it stays off, and nothing is lost.
    let (e, state) = (m.entry(VM).unwrap(), m.vm_dir(VM).join("memory/state.json"));
    let good = std::fs::read(&state).unwrap();
    std::fs::write(&state, "{").unwrap();
    e.know_memory(&m.vm_dir(VM));
    assert!(said(m.ha_start(VM, &id, 3, soon()).await).contains("cannot go on where it was"));
    assert!(e.runtime().is_none() && e.is_suspended() && state.exists());
    std::fs::write(&state, good).unwrap();
    e.know_memory(&m.vm_dir(VM));
    m.ha_start(VM, &id, 4, soon()).await.unwrap();
    assert!(e.went_on().is_some() && !e.is_suspended() && !state.exists());
}

/// What makes the alert is still known after beginning again.
#[tokio::test]
async fn how_many_times_it_stopped_by_itself_is_remembered() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    for n in 1..=3 {
        p.a.ha_start(VM, &id, n, guard::now() + 60_000).await.unwrap();
        let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
        // SAFETY: no pointers; a QEMU of this test.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        until("off", async || is_off(&p.a).await).await;
        assert_eq!(p.a.crashes(VM), n as usize);
    }
    let next = Lab::open(&p.root.join("a"));
    assert_eq!(next.crashes(VM), 3);
    let mut r = next.record_of(&next.entry(VM).unwrap());
    r.crashes.iter_mut().for_each(|t| *t -= 3600);
    next.ha.save(VM, r).unwrap();
    assert_eq!(next.crashes(VM), 0);
}

/// `oxhive-ha` closes the epoch of an order that is still on its way, and this one begins again before it arrives.
#[tokio::test]
async fn an_epoch_that_was_closed_is_closed_after_beginning_again() {
    let p = Pair::new("bios").await;
    let (id, soon) = (p.left().await, || guard::now() + 60_000);
    p.a.ha_mark(VM, Some(&id), 5).await.unwrap();
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    assert!(said(next.ha_start(VM, &id, 4, soon()).await).contains("closed"));
    assert!(!next.ha_stop(VM, Some(&id), 8).await.unwrap());
    let last = Lab::open(&p.root.join("a"));
    last.adopt().await;
    assert!(said(last.ha_start(VM, &id, 7, soon()).await).contains("closed"));
    assert!(is_off(&last).await);
    // One that is not here is closed too.
    assert!(!p.b.ha_stop(VM, Some(&id), 8).await.unwrap());
    let other = Lab::open(&p.root.join("b"));
    other.adopt().await;
    assert!(said(other.ha_start(VM, &id, 7, soon()).await).contains("closed"));
}

/// With the words of a real QEMU: if a new version changes them, this fails.
#[tokio::test]
async fn a_disk_that_another_has_open_is_told_apart() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    let e = m.entry(VM).unwrap();
    let file = m.disk_files(&e.vm()).unwrap().remove(0);
    let mut other = tokio::process::Command::new(&m.tools.of(e.vm().settings.arch()).system);
    other.args(["-machine", "pc", "-accel", "tcg", "-S", "-nodefaults", "-display", "none", "-qmp", "stdio", "-drive"]);
    other.arg(format!("file={},format=qcow2,if=virtio", file.display()));
    let mut other = other.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    // It greets once it has opened everything.
    let mut greeting = [0; 7];
    tokio::io::AsyncReadExt::read_exact(other.stdout.as_mut().unwrap(), &mut greeting).await.unwrap();
    let err = m.ha_start(VM, &id, 1, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::CONFLICT && err.message.contains("open in another program of this node"), "{err:?}");
    FAR.lock().unwrap().push(m.data.clone());
    let err = m.ha_start(VM, &id, 2, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::LOCKED && err.message.contains("locked in its network drive"), "{err:?}");
    assert!(e.ha.locked.lock().unwrap().is_some() && m.locked_out(VM).is_none() && is_off(m).await);
    // As if it had been so for a while.
    e.ha.locked.lock().unwrap().as_mut().unwrap().0 -= LOCK_LONG;
    m.ha_start(VM, &id, 3, soon()).await.unwrap_err();
    assert_eq!(m.locked_out(VM), Some("disk-locked"));
    other.kill().await.unwrap();
    m.ha_start(VM, &id, 4, soon()).await.unwrap();
    assert!(m.locked_out(VM).is_none() && e.runtime().is_some());
}

/// The one that hangs is not waited for, nor joined by another, and the machine can go to another node.
#[tokio::test]
async fn a_start_that_hangs_on_its_drive_holds_nobody() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    pretend(m, Some(false));
    let begun = Instant::now();
    let err = m.ha_start(VM, &id, 1, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::LOCKED && err.message.contains("does not answer"), "{err:?}");
    assert!(begun.elapsed() < Duration::from_secs(15), "oxhive-ha no longer waits for it");
    let e = m.entry(VM).unwrap();
    let pid = e.ha.stuck.load(Ordering::SeqCst);
    assert!(pid > 0 && e.runtime().is_none());
    // Said at once, without starting another.
    let begun = Instant::now();
    let err = m.ha_start(VM, &id, 2, soon()).await.unwrap_err();
    assert!(err.status == StatusCode::LOCKED && err.message.contains(&pid.to_string()), "{err:?}");
    // So that its lease can go to another node.
    m.ha_stop(VM, None, 2).await.unwrap();
    assert!(begun.elapsed() < Duration::from_secs(5) && e.ha.stuck.load(Ordering::SeqCst) == pid);
    pretend(m, None);
    until("gone", async || e.ha.stuck.load(Ordering::SeqCst) == 0).await;
    m.ha_start(VM, &id, 3, soon()).await.unwrap();
}

/// Until oxhive-ha hears that it goes on.
async fn begin(m: &Arc<Manager>, id: &str, epoch: u64, until: u64) -> tokio::task::JoinHandle<Result<()>> {
    pretend(m, Some(true));
    let (said, heard) = tokio::sync::oneshot::channel();
    let (m, id) = (m.clone(), id.to_owned());
    let start = tokio::spawn(async move { m.ha_begin(VM, &id, epoch, until, Some(said)).await.map(drop) });
    tokio::time::timeout(Duration::from_secs(8), heard).await.expect("oxhive-ha hears nothing").unwrap();
    start
}

/// It takes longer than anybody waits for an answer, and than its first deadline.
#[tokio::test]
async fn a_start_that_advances_is_waited_for() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    let first = guard::now() + 9_000;
    let start = begin(m, &id, 1, first).await;
    let s = state(m);
    assert!(s["state"] == "running" && s["starting"] == true && s["until"] == first, "{s}");
    assert!(m.ha_free(VM, None, 1).await.is_err());
    // It ends by itself, so it is not a no. That there is no such node is.
    m.nodes.pair(crate::nodes::Peer { name: "b".into(), fingerprint: p.b.nodes.fingerprint.clone(), address: None }).unwrap();
    let (soon, never) = (m.ha_can_move(VM, "b").await, m.ha_can_move(VM, "nobody").await);
    assert!(soon["yes"] == false && soon["late"] == true && never["yes"] == false && never["late"] == false, "{soon} {never}");
    let later = guard::now() + 60_000;
    m.ha_extend(VM, None, 1, later).await.unwrap();
    while guard::now() < first + 1_000 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!start.is_finished() && state(m)["starting"] == true);
    pretend(m, None);
    start.await.unwrap().unwrap();
    let s = state(m);
    assert!(s["starting"] == false && s["until"] == later && m.entry(VM).unwrap().ha.has_deadline(), "{s}");
    m.ha_stop(VM, None, 1).await.unwrap();

    // It can be ended halfway, and then it is off for good.
    let start = begin(m, &id, 2, guard::now() + 60_000).await;
    m.ha_stop(VM, None, 2).await.unwrap();
    assert!(start.await.unwrap().is_err());
    let s = state(m);
    assert!(s["state"] == "off" && s["why"] == "ended" && s["note"] == "", "{s}");
    let start = begin(m, &id, 3, guard::now() + 60_000).await;
    m.ha_shutdown(VM, None).await.unwrap();
    assert!(start.await.unwrap().is_err() && state(m)["why"] == "ended");

    // Nobody moves its deadline.
    let until = guard::now() + 8_000;
    let start = begin(m, &id, 4, until).await;
    assert_eq!(said(start.await.unwrap()), LATE);
    assert!(guard::now() < until + 3_000 && state(m)["why"] == "ended", "{}", state(m));

    // Its drive hangs when it had begun to advance: it is not a failure of the machine.
    let start = begin(m, &id, 5, guard::now() + 60_000).await;
    pretend(m, Some(false));
    assert_eq!(start.await.unwrap().unwrap_err().status, StatusCode::LOCKED);
    let s = state(m);
    assert!(s["why"] == "ended" && s["note"].as_str().unwrap().contains("does not answer"), "{s}");
    pretend(m, None);
    until_unstuck(m).await;
}

/// Its protection cannot be taken away while it starts, but as soon as that ends, well or badly.
#[tokio::test]
async fn one_that_was_starting_can_be_freed() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    let start = begin(m, &id, 1, guard::now() + 60_000).await;
    assert!(said(m.ha_free(VM, None, 1).await.map(drop)).contains(STARTING));
    pretend(m, None);
    start.await.unwrap().unwrap();
    m.ha_free(VM, None, 1).await.unwrap();
    let (s, e) = (state(m), m.entry(VM).unwrap());
    assert!(s["state"] == "running" && s["marked"] == false && s["until"].is_null() && !e.ha.has_deadline(), "{s}");
    m.stop(VM).await.unwrap();

    let start = begin(m, &id, 2, guard::now() + 60_000).await;
    // SAFETY: no pointers; a QEMU of this test.
    unsafe { libc::kill(e.runtime().unwrap().pid as i32, libc::SIGKILL) };
    assert!(start.await.unwrap().is_err());
    m.ha_free(VM, None, 2).await.unwrap();
    let s = state(m);
    assert!(s["state"] == "off" && s["marked"] == false, "{s}");
    pretend(m, None);
}

/// Whoever switches it off, or asks its guest to, does not wait for it to start.
#[tokio::test]
async fn a_slow_start_is_switched_off_at_once() {
    let p = Pair::new("bios").await;
    let (m, id) = (&p.a, p.identity());
    let e = m.entry(VM).unwrap();
    let end = async |gently: bool| {
        until("a QEMU", async || e.runtime().is_some()).await;
        let (pid, begun) = (e.runtime().unwrap().pid, Instant::now());
        if gently { m.shutdown(VM).await } else { m.stop(VM).await }.unwrap();
        assert!(begun.elapsed() < Duration::from_secs(4), "{:?}", begun.elapsed());
        assert!(e.runtime().is_none() && m.probe(pid).is_none());
    };
    pretend(m, Some(true));
    for gently in [false, true] {
        let start = tokio::spawn({
            let m = m.clone();
            async move { m.start(VM).await }
        });
        end(gently).await;
        assert_eq!(said(start.await.unwrap()), crate::manager::patience::CALLED_OFF);
    }
    // Nothing is left of it.
    pretend(m, None);
    m.start(VM).await.unwrap();
    m.stop(VM).await.unwrap();

    pretend(m, Some(true));
    for (epoch, gently, told) in [(1, false, false), (2, true, false), (3, false, true), (4, true, true)] {
        let (said, heard) = tokio::sync::oneshot::channel();
        let start = tokio::spawn({
            let (m, id) = (m.clone(), id.clone());
            async move { m.ha_begin(VM, &id, epoch, guard::now() + 60_000, Some(said)).await }
        });
        if told {
            heard.await.unwrap();
        }
        end(gently).await;
        // `oxhive-ha` does not take it for a failure, and leaves it off.
        start.await.unwrap().unwrap();
        let s = state(m);
        assert!(s["state"] == "off" && s["why"] == "asked" && s["note"] == "" && s["epoch"] == epoch, "{s}");
    }
    pretend(m, None);
    m.ha_start(VM, &id, 5, guard::now() + 60_000).await.unwrap();
}

async fn until_unstuck(m: &Manager) {
    let e = m.entry(VM).unwrap();
    until("gone", async || e.ha.stuck.load(Ordering::SeqCst) == 0).await;
}

#[tokio::test]
async fn why_it_ended_is_told_apart() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    let start = async |epoch| m.ha_start(VM, &id, epoch, soon()).await.unwrap();
    start(1).await;
    let e = m.entry(VM).unwrap();
    // As when a guest switches itself off.
    e.qmp("quit", None).await.unwrap();
    until("off", async || is_off(m).await).await;
    until("why", async || state(m)["why"] == "asked").await;
    start(2).await;
    m.stop(VM).await.unwrap();
    assert_eq!(state(m)["why"], "asked");
    start(3).await;
    // SAFETY: no pointers; a QEMU of this test.
    unsafe { libc::kill(e.runtime().unwrap().pid as i32, libc::SIGSEGV) };
    until("off", async || is_off(m).await).await;
    assert_eq!(state(m)["why"], "crashed");
    m.ha_start(VM, &id, 4, guard::now() + 4_000).await.unwrap();
    until("off", async || is_off(m).await).await;
    assert_eq!(state(m)["why"], "ended", "its deadline passed");
}

#[tokio::test]
async fn the_next_server_finds_the_deadline_and_ends_what_has_none() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.ha_start(VM, &id, 1, guard::now() + 60_000).await.unwrap();
    let told = state(&p.a)["until"].clone();
    p.a.disconnect().await;
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    assert_eq!((state(&next)["until"].clone(), state(&next)["marked"].clone()), (told, json!(true)));
    let later = guard::now() + 90_000;
    next.ha_extend(VM, None, 1, later).await.unwrap();
    assert_eq!(state(&next)["until"], later);

    // As if the server had died just before giving it a guard.
    next.ha_free(VM, None, 1).await.unwrap();
    let r = Record { marked: true, epoch: 2, ..next.record_of(&next.entry(VM).unwrap()) };
    next.ha.save(VM, r).unwrap();
    next.disconnect().await;
    let last = Lab::open(&p.root.join("a"));
    last.adopt().await;
    assert_eq!(state(&last)["state"], "off");
    assert!(is_off(&last).await);
}

#[tokio::test]
async fn another_node_takes_it_and_the_first_one_lets_go() {
    let p = Pair::new("uefi").await;
    let id = p.identity();
    assert!(p.b.ha_can_start(VM, &id).await["why"].as_str().unwrap().contains("does not see its configuration"));
    p.a.start(VM).await.unwrap();
    Pair::io(&p.a, "write -P 7 0 1M").await;
    Pair::io(&p.a, "flush").await;
    let vars = qemu::vars_path(&p.a.vm_dir(VM));
    p.a.ha_extend(VM, None, 1, guard::now() + 6_000).await.unwrap();
    let told = p.b.ha_can_start(VM, &id).await;
    assert_eq!(told["yes"], true, "{told}");

    // Too early, and with a wrong clock: the lock of QEMU is what is left.
    FAR.lock().unwrap().push(p.b.data.clone());
    let early = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap_err();
    let e = p.b.entry(VM).unwrap();
    assert!(early.status == StatusCode::LOCKED && e.runtime().is_none(), "{early:?}");
    // QEMU itself refused, because another one has the disk, and not because its drive does not answer.
    let log = std::fs::read_to_string(p.b.vm_dir(VM).join("qemu.log")).unwrap();
    let another = e.ha.locked.lock().unwrap().is_some_and(|(.., another)| another);
    assert!(is_lock_refused(&log) && another && e.ha.stuck.load(Ordering::SeqCst) == 0, "{early:?}: {log}");
    assert!(p.a.entry(VM).unwrap().runtime().is_some(), "it was refused for something else");

    // Nobody renews: `a` loses it by itself.
    until("ended", async || is_off(&p.a).await).await;
    let before = std::fs::read(&vars).unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(std::fs::read(qemu::vars_path(&p.b.vm_dir(VM))).unwrap().len(), before.len());
    let mine = p.b.entry(VM).unwrap().vm();
    assert_eq!((mine.disks[0].place.as_ref().unwrap().location.as_str(), mine.settings.autostart.is_none()), ("store", true));
    let (address, _) = p.b.tap(&p.b.entry(VM).unwrap()).await.unwrap();
    assert_eq!(tokio::task::spawn_blocking(move || crate::manager::backup::tests::read(&address, 0, 0)).await.unwrap(), 7);

    // The first one cannot have it back with an old order, and finds out that it is not its own.
    assert!(p.a.ha_start(VM, &id, 1, guard::now() + 60_000).await.is_err());
    let e = p.a.entry(VM).unwrap();
    p.a.check_owner(&e).await;
    assert!(p.a.entry(VM).is_err());
    let disk = p.b.disk_file(&mine, 0).unwrap();
    p.a.clean_leftovers().await;
    assert!(disk.exists() && p.b.entry(VM).unwrap().runtime().is_some());

    // And back again.
    p.b.ha_stop(VM, None, 3).await.unwrap();
    p.a.ha_start(VM, &id, 4, guard::now() + 60_000).await.unwrap();
    p.b.check_owner(&p.b.entry(VM).unwrap()).await;
    assert!(p.b.entry(VM).is_err());
    // Without protection nobody else may start it.
    p.a.ha_free(VM, None, 4).await.unwrap();
    until("withdrawn", async || p.b.ha_can_start(VM, &id).await["yes"] == false).await;
}

/// Another node started it while it ran here without a deadline. It writes nothing more, it is not ended, and nothing lets it go on
/// but a person, unless the other one has had its disk.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_copy_is_paused_and_a_person_decides() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert!(said(p.a.ha_hold(VM, None).await).contains("deadline") && !p.a.is_held(VM), "its deadline sees to it");
    p.a.ha_free(VM, None, 1).await.unwrap();
    let e = p.a.entry(VM).unwrap();
    until("withdrawn", async || p.a.record_of(&e).shared.is_none()).await;
    let pid = e.runtime().unwrap().pid;
    let runs = async || Entry::qmp(&e, "query-status", None).await.is_ok_and(|s| s["status"] == "running");
    assert!(runs().await && !is_frozen(pid));

    p.a.ha_hold(VM, Some(&id)).await.unwrap();
    let paused = |m: &Manager| {
        let (s, v) = (state(m), json!(m.view(VM).unwrap()));
        assert_eq!((&s["state"], &s["until"], &s["held"], &s["marked"]), (&json!("running"), &Value::Null, &json!(true), &json!(false)));
        assert_eq!((&v["status"], &v["problem"]), (&json!("paused"), &json!(HELD)));
        assert!(is_frozen(pid));
    };
    paused(&p.a);
    let now = Instant::now();
    assert_eq!(p.a.ha_can_start(VM, &id).await["yes"], false);
    let refused = [
        said(p.a.command(VM, "cont").await),
        said(p.a.command(VM, "system_reset").await),
        said(p.a.shutdown(VM).await),
        said(p.a.suspend(VM).await),
        said(p.a.screen(VM).await),
        said(p.a.ha_extend(VM, None, 2, guard::now() + 60_000).await),
    ];
    assert!(refused.iter().all(|r| r == HELD) && now.elapsed() < Duration::from_secs(5), "{refused:?} {:?}", now.elapsed());
    paused(&p.a);

    // The next server finds it so, also if somebody let its process go on.
    p.a.disconnect().await;
    p.a.signal(pid, sysinfo::Signal::Continue).unwrap();
    let next = Lab::open(&p.root.join("a"));
    next.adopt().await;
    next.refresh(&next.entry(VM).unwrap()).await;
    paused(&next);
    drop(next);

    // Nobody else has had it.
    p.a.let_held_go_on(VM).await.unwrap();
    assert!(runs().await && !p.a.is_held(VM) && state(&p.a)["held"].is_null());
    assert_eq!(p.a.view(VM).unwrap().status, "running");
    assert!(p.a.let_held_go_on(VM).await.is_err());

    // Another one takes it. Here only the lock of its disk keeps it from running.
    p.a.publish(&e, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap_err();
    p.a.ha_hold(VM, None).await.unwrap();
    let why = said(p.a.let_held_go_on(VM).await);
    assert!(why.contains("has written on its disk since"), "{why}");
    paused(&p.a);
    let now = Instant::now();
    p.a.stop(VM).await.unwrap();
    assert!(e.runtime().is_none() && now.elapsed() < Duration::from_secs(4), "{:?}", now.elapsed());
    p.a.check_owner(&e).await;
    assert!(p.a.entry(VM).is_err(), "it is of the other one");
}

/// Nobody can ask a node that died, so its rules are where the others look for the machine.
#[tokio::test]
async fn the_rules_of_a_machine_are_known_when_its_node_has_died() {
    use oxhive_backup::retention::Keep;
    let p = Pair::new("bios").await;
    let id = p.identity();
    let (backups, snapshots) = (OwnRule { keep: Keep::last(9), protect_days: Some(20) }, |h| SnapshotRule { every_hours: Some(h), keep: Keep::last(5) });
    let own = |m: &Manager| json!([m.own_rules().get(&VM), m.snapshot_rules_view().unwrap()["own"][VM.to_string()]]);
    p.a.set_own_rule(VM, Some(backups.clone())).unwrap();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 6_000).await.unwrap();
    // Also what is decided later, while it runs.
    p.a.set_own_snapshot_rule(VM, Some(snapshots(2))).unwrap();
    until("ended", async || is_off(&p.a).await).await;
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(own(&p.b), json!([backups, snapshots(2)]));

    // The first one comes back, and keeps nothing of what is not its own.
    p.a.check_owner(&p.a.entry(VM).unwrap()).await;
    assert!(p.a.entry(VM).is_err());
    for f in ["backup-rules.json", "snapshot-rules.json"] {
        let v: Value = serde_json::from_slice(&std::fs::read(p.a.data.join(f)).unwrap()).unwrap();
        assert_eq!(v["machines"], json!({}), "{f}");
    }
    // What was changed on the other one is what comes back.
    p.b.set_own_rule(VM, None).unwrap();
    p.b.set_own_snapshot_rule(VM, Some(snapshots(3))).unwrap();
    until("told", async || p.b.entry(VM).unwrap().ha.copied.lock().await.as_ref().is_some_and(|s| s.contains("\"every_hours\":3"))).await;
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.a.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(own(&p.a), json!([null, snapshots(3)]));
}

/// Two clusters with the same shared location: the higher number is no proof that the other one is gone.
#[tokio::test]
async fn another_cluster_waits_until_it_is_seen_that_nobody_runs_it() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.ha_is_of("old", 10);
    p.b.ha_is_of("new", 1_000_000);
    p.a.start(VM).await.unwrap();
    let running = {
        let a = p.a.clone();
        tokio::spawn(async move {
            loop {
                a.ha_extend(VM, None, 5, guard::now() + 60_000).await.unwrap();
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
        })
    };
    until("shared", async || !p.b.ha_can_start(VM, &id).await["why"].as_str().unwrap().contains("does not see its configuration")).await;

    // While its sign changes, however long it waits. Without this, only the lock of the disk would be left.
    for _ in 0..20 {
        let told = p.b.ha_can_start(VM, &id).await;
        assert!(told["yes"] == false && told["why"].as_str().unwrap().contains("in another cluster"), "{told}");
        let early = p.b.ha_start(VM, &id, 1_000_001, guard::now() + 60_000).await.unwrap_err();
        assert!(early.status == StatusCode::LOCKED && early.message.contains("in another cluster"), "{early:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(p.b.entry(VM).is_err(), "it left something of it here");

    // It is gone: the sign stays as it was, and it starts.
    running.abort();
    p.a.ha_stop(VM, None, 5).await.unwrap();
    until("seen that it is gone", async || p.b.ha_can_start(VM, &id).await["yes"] == true).await;
    p.b.ha_start(VM, &id, 1_000_001, guard::now() + 60_000).await.unwrap();

    // The old one sees the number and the sign of the new one, and does not take it back.
    let back = said(p.a.ha_start(VM, &id, 6, guard::now() + 60_000).await);
    assert!(back.contains("another cluster"), "{back}");
}

/// Of its own cluster it waits for nothing.
#[tokio::test]
async fn the_same_cluster_does_not_wait_for_its_own_signs() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    for m in [&p.a, &p.b] {
        m.ha_is_of("one", 100);
    }
    p.a.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    until("signed", async || std::fs::read_dir(p.root.join("shared/oxhive-machines").join(format!("{VM}-{id}"))).unwrap().flatten().any(|f| f.file_name() == "one.sign")).await;
    p.a.ha_stop(VM, None, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
}

/// A cluster that begins again with lower numbers says it, and what it has to go above.
#[tokio::test]
async fn a_cluster_below_the_numbers_of_another_says_it() {
    let p = Pair::new("bios").await;
    p.a.ha_is_of("old", 600);
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 500, guard::now() + 60_000).await.unwrap();
    let id = p.identity();
    p.a.ha_stop(VM, None, 500).await.unwrap();
    p.b.ha_is_of("new", 40);
    until("said", async || p.b.ha_can_start(VM, &id).await["why"].as_str().unwrap().contains("number 500 by another cluster, and this one goes by 40")).await;
    assert_eq!(p.b.ha_list()["highest"], 500);
    assert_eq!(p.a.ha_list()["highest"], 0);
    p.b.ha_is_of("new", 501);
    until("above", async || p.b.ha_can_start(VM, &id).await["yes"] == true).await;
}

/// What QEMU says that the processor has, for each thing that Windows looks for.
async fn helps(m: &Manager) -> Vec<Value> {
    let e = m.entry(VM).unwrap();
    let cpu = e.qmp("query-cpus-fast", None).await.unwrap()[0]["qom-path"].take();
    let mut all = vec![];
    for help in qemu::WINDOWS_HELPS {
        let name = help.split('=').next().unwrap();
        all.push(e.qmp("qom-get", Some(json!({ "path": cpu, "property": name }))).await.unwrap());
    }
    all
}

#[tokio::test]
async fn a_machine_for_windows_starts_the_same_on_another_node() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    let settings = p.a.entry(VM).unwrap().vm().settings;
    p.a.start(VM).await.unwrap();
    let without = helps(&p.a).await;
    p.a.stop(VM).await.unwrap();
    p.a.update(VM, crate::model::Settings { system: crate::model::System::Windows, ..settings }, false).await.unwrap();
    p.a.start(VM).await.unwrap();
    let with = helps(&p.a).await;
    if p.a.entry(VM).unwrap().qmp("query-kvm", None).await.unwrap()["enabled"] == true {
        assert!(with.iter().zip(&without).all(|(a, b)| a != b), "{with:?} {without:?}");
    }
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    p.a.ha_stop(VM, None, 1).await.unwrap();
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(helps(&p.b).await, with);
    assert_eq!(p.b.entry(VM).unwrap().vm().settings.system, crate::model::System::Windows);
}

#[tokio::test]
async fn what_only_exists_on_a_node_is_said() {
    let p = Pair::new("bios").await;
    p.create(json!({ "name": "local", "cores": 1, "memory_mib": 64, "networks": [] }), None).await;
    p.a.ha_list();
    let all = p.a.sharing().await;
    assert!(all["100"]["alone"].is_null(), "{all}");
    assert!(all["101"]["alone"].as_str().unwrap().contains("data folder of this node"), "{all}");
    let id = all["101"]["identity"].as_str().unwrap().to_string();
    // It can be protected, but it only comes back here.
    p.a.ha_start(101, &id, 1, guard::now() + 60_000).await.unwrap();
    assert_eq!(p.b.ha_can_start(101, &id).await["yes"], false);
    p.a.ha_stop(101, None, 1).await.unwrap();
}

#[tokio::test]
async fn a_node_without_its_networks_cannot_start_it() {
    let p = Pair::new("bios").await;
    let e = p.a.entry(VM).unwrap();
    let mut vm = e.vm();
    let id = p.identity();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 60_000).await.unwrap();
    assert_eq!(p.b.ha_can_start(VM, &id).await["yes"], true);
    // On a network between nodes that the other one has not accepted.
    vm.settings.networks = serde_json::from_value(json!([{ "mode": "named", "network": "blue" }])).unwrap();
    let theirs = BTreeMap::from([("blue".to_string(), "1".repeat(32))]);
    assert!(said(p.b.check_networks_again(&vm, Some(&theirs)).await).contains("does not reach this node"));
    // A network that is only of a node has to exist on the other one.
    assert!(p.b.check_networks_again(&vm, Some(&BTreeMap::new())).await.is_err());
}

/// Of a person, with the number of the protected one and its disk in the data folder.
async fn make_mine(m: &Arc<Manager>) -> Result<u32> {
    let settings = serde_json::from_value(json!({ "name": "mine", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
    m.create(Some(VM), settings, vec![NewDisk { size_gib: 1, ..Default::default() }]).await
}

/// The name of machine 100, on the list and on disk.
fn whose(m: &Manager) -> String {
    let vm: Vm = serde_json::from_slice(&std::fs::read(m.vm_dir(VM).join("config.json")).unwrap()).unwrap();
    assert_eq!(vm.settings.name, m.entry(VM).unwrap().vm().settings.name);
    assert!(m.disk_files(&vm).unwrap()[0].exists(), "without its disk");
    vm.settings.name
}

#[tokio::test]
async fn a_machine_created_just_before_the_start_is_not_replaced() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let b = p.b.clone();
    PEOPLE.lock().unwrap().insert(p.b.data.clone(), Box::pin(async move { _ = make_mine(&b).await.unwrap() }));
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("same number"));
    assert_eq!(whose(&p.b), "mine");
    // Nothing asked about the protected one is done to it, although its epochs are closed.
    p.b.start(VM).await.unwrap();
    let mine = p.b.entry(VM).unwrap();
    assert!(!p.b.ha_stop(VM, Some(&id), 2).await.unwrap());
    p.b.ha_free(VM, Some(&id), 2).await.unwrap();
    assert!(said(p.b.ha_extend(VM, Some(&id), 3, guard::now() + 60_000).await).contains("same number"));
    assert!(said(p.b.ha_mark(VM, Some(&id), 3).await).contains("same number"));
    assert!(said(p.b.ha_shutdown(VM, Some(&id)).await).contains("same number"));
    assert!(said(p.b.ha_migrate(&Arc::new(Tasks::load(p.root.join("tasks"))), VM, Some(&id), 1, "a").await).contains("same number"));
    assert!(mine.runtime().is_some() && !mine.ha.is_marked() && !mine.ha.has_deadline());
    p.b.stop(VM).await.unwrap();
    // It was not marked either, and once it is gone the other one can start.
    p.b.delete(VM).await.unwrap();
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("closed"));
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(whose(&p.b), "web");
}

#[tokio::test]
async fn a_machine_that_is_being_created_keeps_its_folder() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let b = p.b.clone();
    let (told, begun) = tokio::sync::oneshot::channel();
    // As `create` does: first the folder, and the disks once others may go on.
    let person = tokio::spawn(async move {
        let _one = b.create.lock().await;
        told.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::create_dir(b.vm_dir(VM))
    });
    PEOPLE.lock().unwrap().insert(p.b.data.clone(), Box::pin(async move { begun.await.unwrap() }));
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("already in use"));
    person.await.unwrap().unwrap();
    assert!(p.b.entry(VM).is_err() && std::fs::read_dir(p.b.vm_dir(VM)).unwrap().count() == 0);
}

/// Whoever comes first, at any moment, one of the two has the number and is whole.
#[tokio::test]
async fn a_person_and_a_start_never_share_a_number() {
    for wait in (0..80).step_by(10) {
        let p = Pair::new("bios").await;
        let id = p.left().await;
        let person = async {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            make_mine(&p.b).await
        };
        let (started, made) = tokio::join!(p.b.ha_start(VM, &id, 2, guard::now() + 60_000), person);
        assert!(started.is_ok() != made.is_ok(), "{wait} ms: {started:?} {made:?}");
        assert_eq!(whose(&p.b), if made.is_ok() { "mine" } else { "web" }, "{wait} ms");
        assert_eq!(p.b.entry(VM).unwrap().runtime().is_some(), started.is_ok(), "{wait} ms");
    }
}

#[tokio::test]
async fn a_disk_is_not_moved_while_its_machine_gets_protected() {
    let p = Pair::new("bios").await;
    let m = &p.a;
    p.identity();
    let other = p.root.join("other");
    std::fs::create_dir(&other).unwrap();
    m.add_location("other", other.to_str().unwrap()).await.unwrap();
    m.start(VM).await.unwrap();
    let e = m.entry(VM).unwrap();
    let (moving, _) = Occupied::new(&e, Job::Move);
    assert!(said(m.ha_extend(VM, None, 1, guard::now() + 60_000).await).contains("A disk of this machine is being moved"));
    assert!(!e.ha.is_marked());
    drop(moving);

    // If it were protected all the same, its disk stays where the other nodes were told.
    let old = e.vm().disks[0].place.clone();
    let this = m.clone();
    let moved = tokio::spawn(async move { this.move_disk(VM, 0, Some("other".into())).await });
    for _ in 0..10_000 {
        if m.has_disk_move(VM) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Whoever moves it has it until the copy has begun, and needs it again to end.
    let op = e.op.lock().await;
    assert!(m.has_disk_move(VM) && e.vm().disks[0].place == old);
    m.change_record(&e, |r| (r.marked, r.epoch, r.shared) = (true, 1, Some("nas".into()))).unwrap();
    drop(op);
    assert!(said(moved.await.unwrap()).contains("remove its protection"));
    assert!(e.vm().disks[0].place == old && e.runtime().is_some());
    m.clean_leftovers().await;
    assert!(m.disk_file(&e.vm(), 0).unwrap().exists());
}

#[tokio::test]
async fn what_the_other_site_may_have_is_not_protected_nor_moved() {
    let p = Pair::new("bios").await;
    let (m, id, soon) = (&p.a, p.identity(), || guard::now() + 60_000);
    let (e, file) = (m.entry(VM).unwrap(), m.data.join("replicas.json"));
    let copied = || std::fs::write(&file, json!({ &id: { "number": VM, "max_lag_minutes": 10, "since": 1 } }).to_string()).unwrap();
    copied();
    assert!(said(m.ha_start(VM, &id, 1, soon()).await).contains("copied to the other site"));
    assert!(said(m.may_leave(&e).await).contains("copied to the other site"));
    assert!(e.runtime().is_none() && state(m)["marked"] == false);
    // A node that does not have the machine asks its own files too.
    std::fs::write(p.b.data.join("replicas.json"), std::fs::read(&file).unwrap()).unwrap();
    assert!(p.b.objection_of(&id).is_some());
    m.start(VM).await.unwrap();
    assert!(said(m.ha_extend(VM, None, 2, soon()).await).contains("copied to the other site"));
    std::fs::write(&file, "{").unwrap();
    assert!(said(m.ha_extend(VM, None, 3, soon()).await).contains("not known"));
    std::fs::remove_file(&file).unwrap();
    m.ha_extend(VM, None, 4, soon()).await.unwrap();
    // Once it is protected, a doubt about those files does not keep it off.
    assert!(m.ha_stop(VM, None, 4).await.unwrap());
    std::fs::write(&file, "{").unwrap();
    m.ha_start(VM, &id, 5, soon()).await.unwrap();
    std::fs::remove_file(&file).unwrap();
    // Without protection for a moment, because maintenance is moving it: no copy can be set.
    m.ha_free(VM, None, 5).await.unwrap();
    until("released", async || e.require_ours().is_ok() && !e.ha.is_unsure()).await;
    e.ha.departing.store(true, Ordering::SeqCst);
    let rule = || Some(serde_json::from_value(json!({ "max_lag_minutes": 10 })).unwrap());
    assert!(said(m.set_replica(VM, rule()).await).contains("being moved"));
    e.ha.departing.store(false, Ordering::SeqCst);
    assert!(!said(m.set_replica(VM, rule()).await).contains("being moved"));
    m.stop(VM).await.unwrap();
}

/// Its record or its configuration cannot be read after the server restarts: the guard, which would end it at
/// its deadline, goes on being told, and it does not start anywhere else.
#[tokio::test]
async fn one_that_cannot_be_read_goes_on_running() {
    let p = Pair::new("bios").await;
    let id = p.identity();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, Some(&id), 1, guard::now() + 60_000).await.unwrap();
    let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
    let data = p.root.join("a");
    for file in [data.join("protected/100.json"), data.join("vms/100/config.json")] {
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{").unwrap();
        let m = Lab::open(&data);
        let e = m.entry(VM).unwrap();
        m.adopt_one(&e).await;
        m.refresh(&e).await;
        let s = state(&m);
        assert_eq!((&s["state"], &s["identity"]), (&json!("running"), &json!(id)), "{}: {s}", file.display());
        let until = guard::now() + 50_000;
        m.ha_extend(VM, Some(&id), 1, until).await.unwrap();
        let told = guard::ask(&m.vm_dir(VM), guard::Ask::Extend { until }).await.unwrap().unwrap();
        assert!(told.pid == pid && told.until >= until && state(&m)["until"].is_u64(), "{}", file.display());
        assert!(m.ha_extend(VM, Some("another"), 1, until).await.is_err());
        assert!(!is_off(&m).await);
        assert_eq!(std::fs::read(&file).unwrap(), b"{", "nothing is written over it");
        std::fs::write(&file, &good).unwrap();
        m.read_again().await;
        assert!(e.require_read().is_ok());
        m.ha_extend(VM, Some(&id), 1, guard::now() + 60_000).await.unwrap();
        m.disconnect().await;
    }
}

/// Nobody renews it: its guard ends it, and it is told as something for a person, never as off.
#[tokio::test]
async fn one_whose_record_cannot_be_read_ends_with_its_reason() {
    for ordered in [false, true] {
        let p = Pair::new("bios").await;
        let id = p.identity();
        p.a.start(VM).await.unwrap();
        p.a.ha_extend(VM, Some(&id), 1, guard::now() + if ordered { 60_000 } else { 5_000 }).await.unwrap();
        let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
        let (data, file) = (p.root.join("a"), p.root.join("a/protected/100.json"));
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{").unwrap();
        let m = Lab::open(&data);
        m.adopt_one(&m.entry(VM).unwrap()).await;
        if ordered {
            assert!(said(m.ha_stop(VM, Some("another"), 2).await).contains("cannot be read") && m.probe(pid).is_some());
            // It is not done until its epoch is written, but it does not go on running.
            assert!(said(m.ha_stop(VM, Some(&id), 2).await).contains("cannot be read") && m.probe(pid).is_none());
        }
        until("ended", async || is_off(&m).await).await;
        assert!(m.probe(pid).is_none());
        let s = state(&m);
        assert!(s["state"] == "moving" && s["note"].as_str().unwrap().contains("100.json"), "{s}");
        assert!(m.ha_start(VM, &id, 3, guard::now() + 60_000).await.is_err());
        std::fs::write(&file, &good).unwrap();
        m.read_again().await;
        assert_eq!(state(&m)["state"], "off");
        m.ha_stop(VM, Some(&id), 2).await.unwrap();
        m.disconnect().await;
    }
}

/// It is not known which process it is, but its guard knows.
#[tokio::test]
async fn the_guard_tells_which_process_it_is() {
    for ordered in [false, true] {
        let p = Pair::new("bios").await;
        let id = p.identity();
        p.a.start(VM).await.unwrap();
        p.a.ha_extend(VM, Some(&id), 1, guard::now() + 12_000).await.unwrap();
        let pid = p.a.entry(VM).unwrap().runtime().unwrap().pid;
        let (data, file) = (p.root.join("a"), p.root.join("a/vms/100/runtime.json"));
        std::fs::write(&file, b"{").unwrap();
        // As if the clock of the node had been set since.
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000)).unwrap();
        let m = Lab::open(&data);
        let e = m.entry(VM).unwrap();
        // Nobody has asked its guard yet: it is not known, and that is not off.
        let s = state(&m);
        assert!(s["state"] == "moving" && s["note"].as_str().unwrap().contains("runtime.json"), "{s}");
        m.adopt_one(&e).await;
        assert!(e.runtime().is_none() && state(&m)["state"] == "running" && state(&m)["until"].is_u64(), "{}", state(&m));
        let until_when = guard::now() + 25_000;
        m.ha_extend(VM, Some(&id), 1, until_when).await.unwrap();
        assert!(state(&m)["until"].as_u64().unwrap() >= until_when);
        assert!(m.ha_free(VM, Some(&id), 2).await.is_err() && m.ha_extend(VM, Some(&id), 0, until_when).await.is_err());
        tokio::time::sleep(Duration::from_millis(13_000)).await;
        assert!(m.probe(pid).is_some() && state(&m)["state"] == "running", "the first deadline has passed");
        // Its file is gone, and its process is not.
        std::fs::remove_file(&file).unwrap();
        m.read_again().await;
        assert!(e.require_read().is_err() && state(&m)["state"] == "running" && m.start(VM).await.is_err(), "{}", state(&m));
        if ordered {
            assert!(m.ha_stop(VM, Some(&id), 2).await.unwrap() && m.probe(pid).is_none());
        }
        // Once that process is gone, nothing is missing.
        until("read", async || { m.read_again().await; e.require_read().is_ok() }).await;
        let s = state(&m);
        assert!(m.probe(pid).is_none() && s["state"] == "off" && s["why"] == "ended", "{s}");
        m.disconnect().await;
    }
}
