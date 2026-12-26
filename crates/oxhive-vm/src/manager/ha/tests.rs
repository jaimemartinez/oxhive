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
    assert!(e.ha.locked.lock().unwrap().is_some() && !m.is_locked_out(VM) && is_off(m).await);
    // As if it had been so for a while.
    e.ha.locked.lock().unwrap().as_mut().unwrap().0 -= LOCK_LONG;
    m.ha_start(VM, &id, 3, soon()).await.unwrap_err();
    assert!(m.is_locked_out(VM));
    other.kill().await.unwrap();
    m.ha_start(VM, &id, 4, soon()).await.unwrap();
    assert!(!m.is_locked_out(VM) && e.runtime().is_some());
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
    // QEMU itself refused, because another one has the disk.
    let log = std::fs::read_to_string(p.b.vm_dir(VM).join("qemu.log")).unwrap();
    assert!(is_lock_refused(&log) && e.ha.locked.lock().unwrap().is_some(), "{early:?}: {log}");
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

/// Nothing proves who wrote the shared folder, so there nobody has it by a tag until a person of that node says so.
#[tokio::test]
async fn what_the_shared_copy_says_is_accepted_waits_for_a_person() {
    use crate::manager::tags::lab::{accept, counts, follow};
    let p = Pair::new("bios").await;
    let id = p.identity();
    let (a, b) = (follow(&p.a, Some(&["a", "b"])), follow(&p.b, Some(&["a", "b"])));
    let tagged = crate::model::Settings { tags: vec!["web".into()], ..p.a.entry(VM).unwrap().vm().settings };
    p.a.update(VM, tagged, false).await.unwrap();
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, guard::now() + 6_000).await.unwrap();
    accept(&p.a, &a, VM, "ana");
    until("told", async || p.a.entry(VM).unwrap().ha.copied.lock().await.as_ref().is_some_and(|s| s.contains("\"by\":\"ana\""))).await;
    until("ended", async || is_off(&p.a).await).await;
    let brought = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(!counts(&b, VM) && p.b.accepted_tags().is_empty());
    let said = p.b.tell_brought(VM, brought).await.unwrap();
    assert!(said.contains("Its tag web has to be accepted here"), "{said}");
    let told = p.b.left_notices();
    assert!(told.len() == 1 && told[0]["subject"] == VM.to_string() && told[0]["detail"].as_str().unwrap().contains("nobody has accepted on this node: web."), "{told:?}");
    accept(&p.b, &b, VM, "eva");
    assert!(counts(&b, VM) && p.b.left_notices().is_empty());

    // Back where it was accepted once, neither: it may have been taken off meanwhile.
    p.b.publish(&p.b.entry(VM).unwrap(), 2).await.unwrap();
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.a.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert!(p.a.entry(VM).unwrap().vm().settings.tags == ["web"] && !counts(&a, VM));
    // And what a person says after that is newer than anything that the folder said.
    accept(&p.a, &a, VM, "ana");
    let v = p.a.tags_to_send(&p.a.entry(VM).unwrap().vm()).unwrap();
    assert!(v["web"]["on"] == true && v["web"]["rev"].as_u64().unwrap() > 2, "{v}");
}

/// Whoever writes the highest number there is in the folder does not take the tag away for ever.
#[tokio::test]
async fn a_number_written_in_the_folder_does_not_close_a_tag() {
    use crate::manager::tags::{Word, lab::{accept, counts, follow}};
    let p = Pair::new("bios").await;
    let a = follow(&p.a, Some(&["a", "b"]));
    let tagged = crate::model::Settings { tags: vec!["web".into()], ..p.a.entry(VM).unwrap().vm().settings };
    p.a.update(VM, tagged, false).await.unwrap();
    let vm = p.a.entry(VM).unwrap().vm();
    let lie = json!({ "web": { "rev": u64::MAX, "on": true, "by": "ana", "node": "b", "at": 1 } });
    p.a.take_tags_of(&vm, "b", Some(&lie), Word::Folder).await;
    assert!(!counts(&a, VM));
    accept(&p.a, &a, VM, "ana");
    let v = p.a.tags_to_send(&vm).unwrap();
    assert!(v["web"]["on"] == true && v["web"]["rev"].as_u64().unwrap() < u64::MAX / 2, "{v}");
}

/// It is moved all the same, because one that is off serves nobody, and who is without it is told by name.
#[tokio::test]
async fn an_alert_names_who_is_without_the_machine_that_came() {
    use crate::manager::tags::lab::{follow, people};
    let p = Pair::new("bios").await;
    let root = ("root", None, "administrator", None);
    people(&p.a, &[root, ("ana", None, "operator", Some(VM)), ("eva", Some("e1"), "operator", Some(VM)), ("leo", Some("l1"), "operator", Some(VM)), ("off", None, "viewer", Some(VM + 1))]);
    // Leo is somebody else's name here, and he has all the machines. Another ana is not that one.
    people(&p.b, &[root, ("ana", None, "administrator", None), ("eva.b", Some("e1"), "viewer", None), ("l", Some("l1"), "operator", None)]);
    let a = follow(&p.a, None);
    let id = p.left().await;
    follow(&p.b, None);
    let brought = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert!(p.b.entry(VM).unwrap().runtime().is_some());
    let told = p.b.left_notices();
    let text = told[0]["detail"].as_str().unwrap();
    // The folder has no names. Eva is known here, by another one, and this node was not told who the other is.
    let copy = p.b.entry(VM).unwrap().ha.copied.lock().await.clone();
    assert!(!copy.unwrap_or_default().contains("ana") && !json!(p.b.all_that_came()).to_string().contains("ana"));
    assert!(text.contains("it was of eva.b and 1 person or token whose name is not known here, who do not"), "{text}");
    // It was told when its node lived.
    let names = [(id.clone(), a.holders(VM).people.into_iter().map(|h| h.name).collect::<Vec<_>>())];
    std::fs::write(p.b.data.join("names-of-others.json"), json!({ "ab": BTreeMap::from(names) }).to_string()).unwrap();
    let told = p.b.left_notices();
    let text = told[0]["detail"].as_str().unwrap();
    assert!(text.contains("it was of ana and eva, who do not have all of that here") && !["leo", "root", "off"].iter().any(|n| text.contains(n)), "{text}");
    let said = p.b.tell_brought(VM, brought).await.unwrap();
    assert!(said.contains("also of 2 people") && !said.contains("eva"), "{said}");
    // It is told after starting again too, and not once the machine is gone from here.
    assert!(p.b.data.join("left-behind.json").exists());
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.b.vms.write().unwrap().remove(&VM);
    assert!(p.b.left_notices().is_empty());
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
    let e = p.a.entry(VM).unwrap();
    p.a.save(&e, Vm { clock: Some(-28_800), ..e.vm() }).unwrap();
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
    // With the clock as its system keeps it.
    assert_eq!(p.b.entry(VM).unwrap().vm().clock, Some(-28_800));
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

/// Where it is started for the first time it begins without anybody. Where it already was, it keeps them.
#[tokio::test]
async fn only_a_machine_that_is_new_here_begins_without_anybody() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    let began: Arc<Mutex<Vec<&str>>> = Default::default();
    for (m, name) in [(&p.a, "a"), (&p.b, "b")] {
        let began = began.clone();
        m.on_release(Arc::new(move |_| Ok(began.lock().unwrap().push(name))));
    }
    p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await.unwrap();
    assert_eq!(*began.lock().unwrap(), ["b"]);
    p.b.ha_stop(VM, None, 2).await.unwrap();
    p.b.ha_start(VM, &id, 3, guard::now() + 60_000).await.unwrap();
    assert_eq!(*began.lock().unwrap(), ["b"]);
}

/// If what was written about its number cannot be taken away, it does not start there and leaves nothing.
#[tokio::test]
async fn without_an_empty_start_it_does_not_come() {
    let p = Pair::new("bios").await;
    let id = p.left().await;
    p.b.on_release(Arc::new(|_| Err(Error::conflict("cannot be written"))));
    assert!(said(p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await).contains("cannot be written"));
    assert!(p.b.entry(VM).is_err() && !p.b.vm_dir(VM).exists());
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
