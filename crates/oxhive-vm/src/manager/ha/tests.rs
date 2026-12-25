//! Two managers with a data folder each and one location that both see, and real QEMUs with
//! nothing to boot.

use super::*;
use crate::manager::backup::tests::Lab;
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
    let early = p.b.ha_start(VM, &id, 2, guard::now() + 60_000).await;
    assert!(p.b.entry(VM).is_ok_and(|e| e.runtime().is_none()), "{early:?}");
    assert!(said(early).to_lowercase().contains("lock"));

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

/// Writes in its UEFI variables as a firmware does: in the same file, without telling anybody.
fn write_vars(m: &Manager, text: &[u8]) {
    std::os::unix::fs::FileExt::write_all_at(&std::fs::File::options().write(true).open(qemu::vars_path(&m.vm_dir(VM))).unwrap(), text, 100).unwrap();
}

/// What another node would find in them: the epoch, and that text.
fn shared_vars(p: &Pair, id: &str, len: usize) -> (u64, Vec<u8>) {
    let dir = p.root.join(format!("shared/oxhive-machines/{VM}-{id}"));
    let epoch = std::fs::read_dir(&dir).unwrap().flatten().filter_map(|f| f.file_name().to_str()?.strip_suffix(".json")?.parse::<u64>().ok()).max().unwrap();
    let copy: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{epoch}.json"))).unwrap()).unwrap();
    let vars = std::fs::read(dir.join(copy["vars"].as_str().unwrap())).unwrap();
    (epoch, vars[100..100 + len].to_vec())
}

#[tokio::test]
async fn uefi_variables_are_copied_as_soon_as_they_change() {
    use std::os::unix::fs::PermissionsExt;
    let p = Pair::new("uefi").await;
    let id = p.identity();
    let follow = |m: &Arc<Manager>| tokio::spawn(m.clone().follow_shared());
    let far = || guard::now() + 120_000;
    let task = follow(&p.a);
    p.a.start(VM).await.unwrap();
    p.a.ha_extend(VM, None, 1, far()).await.unwrap();
    // Its firmware also writes, until it finds nothing to boot.
    let steady = async || until("the firmware is quiet", async || p.a.vars_age(VM).is_some_and(|a| a > Duration::from_secs(3))).await;
    steady().await;
    let since = Instant::now();
    write_vars(&p.a, b"first");
    until("copied", async || shared_vars(&p, &id, 5) == (1, b"first".into())).await;
    assert!(since.elapsed() < Duration::from_secs(2), "{:?}", since.elapsed());

    // The drive does not take it: the last good one stays, and the page says it.
    let dir = p.root.join(format!("shared/oxhive-machines/{VM}-{id}"));
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    let behind = || p.a.view(VM).unwrap().behind;
    assert!(behind().is_none());
    mode(0o500);
    write_vars(&p.a, b"later");
    until("somebody is told", async || behind().is_some_and(|b| b["why"].as_str().unwrap().contains("nothing can be written"))).await;
    assert_eq!(shared_vars(&p, &id, 5), (1, b"first".into()));
    mode(0o700);
    until("copied late", async || shared_vars(&p, &id, 5) == (1, b"later".into())).await;
    until("nobody is told", async || behind().is_none()).await;

    // A server that ends leaves it copied, and the next one copies what changed without it.
    task.abort();
    write_vars(&p.a, b"close");
    p.a.disconnect().await;
    assert_eq!(shared_vars(&p, &id, 5), (1, b"close".into()));
    write_vars(&p.a, b"alone");
    let next = Lab::open(&p.root.join("a"));
    let task = follow(&next);
    until("copied by the next one", async || shared_vars(&p, &id, 5) == (1, b"alone".into())).await;

    // Another node is about to start it: what it wrote last is there when it is known to be off,
    // and in the epoch that was its own.
    task.abort();
    write_vars(&next, b"final");
    next.ha_stop(VM, None, 2).await.unwrap();
    assert_eq!(shared_vars(&p, &id, 5), (1, b"final".into()));
    p.b.ha_start(VM, &id, 2, far()).await.unwrap();
    assert_eq!(shared_vars(&p, &id, 5).0, 2);
    // The first one says nothing more, even if it is asked.
    next.share_last(&next.entry(VM).unwrap()).await;
    assert_eq!(shared_vars(&p, &id, 5).0, 2);
    p.b.ha_stop(VM, None, 2).await.unwrap();
}

/// What looking after 50 idle machines costs, in milliseconds of processor per minute.
#[tokio::test]
#[ignore = "only measures"]
async fn what_watching_uefi_variables_costs() {
    let dir = std::env::temp_dir().join(format!("oxhive-watch-{}", crate::auth::random_hex(6).unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let files: Vec<_> = (0..50).map(|i| dir.join(format!("{i}.fd"))).collect();
    let w = crate::manager::shared_copy::watch::Watch::new().unwrap();
    for (i, f) in files.iter().enumerate() {
        std::fs::write(f, vec![0; 540_672]).unwrap();
        w.add(f, i as u32).unwrap();
    }
    let used = || {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: it only writes there.
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) }, 0);
        t.tv_sec as f64 * 1000.0 + t.tv_nsec as f64 / 1e6
    };
    let minute = Duration::from_secs(60);
    let a = used();
    tokio::time::sleep(minute).await;
    let b = used();
    assert!(tokio::time::timeout(minute, w.next()).await.is_err());
    let c = used();
    let since = Instant::now();
    while since.elapsed() < minute {
        files.iter().for_each(|f| drop(std::fs::metadata(f).unwrap().modified()));
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    println!("nothing {:.2} ms, told by the kernel {:.2} ms, looking 4 times a second {:.2} ms", b - a, c - b, used() - c);
    std::fs::remove_dir_all(&dir).unwrap();
}
