//! The same machine and the same faults, with its disks in a folder that both nodes see: nobody
//! copies them, nobody deletes them, and the numbers of the guest are all there.

use super::*;

pub(super) struct Shared {
    pub(super) lab: Lab,
    folder: PathBuf,
}

impl Shared {
    pub(super) fn new() -> Self {
        let lab = Lab::new();
        let folder = lab.a.data.with_extension("shared");
        std::fs::create_dir(&folder).unwrap();
        // Each one calls it by its own name.
        lab.a.run(lab.a.m().add_location("nas", folder.to_str().unwrap())).unwrap();
        lab.b.run(lab.b.m().add_location("store", folder.to_str().unwrap())).unwrap();
        for i in 0..2 {
            lab.a.run(lab.a.m().move_disk(VM, i, Some("nas".into()))).unwrap();
        }
        Self { lab, folder }
    }

    pub(super) fn trip(&self) -> Trip {
        Trip { disks: Some(Disks::Stay), ..self.lab.trip() }
    }

    /// By name, with what tells one file from another.
    fn files(&self) -> Vec<(PathBuf, u64)> {
        let servers = std::fs::read_dir(self.folder.join("oxhive-disks")).unwrap().flatten();
        let mut all: Vec<_> = servers.flat_map(|s| std::fs::read_dir(s.path()).unwrap().flatten()).map(|f| f.path()).filter(|p| p.extension().is_some_and(|x| x == "qcow2")).map(|p| {
            #[cfg(unix)]
            let id = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&p).unwrap());
            #[cfg(not(unix))]
            let id = 0;
            (p, id)
        }).collect();
        all.sort();
        all
    }

    /// Both servers are restarted and clean what they think is left over.
    fn restart_and_clean(&mut self) {
        for s in [&mut self.lab.a, &mut self.lab.b] {
            s.kill();
            s.open();
        }
        for s in [&self.lab.a, &self.lab.b] {
            s.run(s.m().clean_leftovers());
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_running_machine_moves_and_its_disks_stay() {
    let mut s = Shared::new();
    s.lab.start();
    // They are lost if the disks are copied, but not like this.
    s.lab.a.run(s.lab.a.m().snapshot_create(VM, "before")).unwrap();
    let (files, before) = (s.files(), s.lab.a.number());
    assert_eq!(files.len(), 2);
    let (state, text) = s.lab.result(s.lab.launch(s.trip()));
    assert_eq!(state, State::Ok, "{text}");
    println!("{text}");
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.b));
    let vm = s.lab.b.m().view(VM).unwrap().vm;
    assert!(vm.disks.iter().all(|d| d.place.as_ref().is_some_and(|p| p.location == "store")), "{:?}", vm.disks);
    s.restart_and_clean();
    assert_eq!(s.files(), files, "the only copy of the disks is where it was");
    s.lab.check_clean(&s.lab.b);
    assert_eq!(s.lab.b.run(s.lab.b.m().snapshots(VM)).unwrap().len(), 1);
    s.lab.check_numbers(&s.lab.b, before);
    s.lab.b.run(s.lab.b.m().start(VM)).unwrap();
    s.lab.b.run(s.lab.b.m().stop(VM)).unwrap();
    // It is of that node in everything, also to delete it.
    s.lab.b.run(s.lab.b.m().delete(VM)).unwrap();
    until("its disks are gone", || { s.lab.b.run(s.lab.b.m().clean_leftovers()); s.files().is_empty() });
}

/// Of 4 GiB, 64 MiB of it full, at 100 MiB/s, with drives that take 1.5 s in both nodes. Nothing is checked, it is to be read.
#[test]
#[ignore = "a measurement"]
fn what_a_large_idle_machine_waits_for() {
    for (slow, when) in [(false, None), (true, Some(When::LastSecond)), (true, None)] {
        let lab = Lab::new();
        let copied = idle_move(&lab, Trip { limit_mib: Some(100), ..lab.trip() }, NOISE, 4096, (slow, slow), when).0;
        let s = Shared::new();
        let shared = idle_move(&s.lab, Trip { limit_mib: Some(100), ..s.trip() }, NOISE, 4096, (slow, slow), when).0;
        println!("4 GiB, slow drives {slow}, recorded {when:?}: copied {copied} ms, shared {shared} ms");
    }
}

/// How long a loss of power in both nodes would leave to a person, with 1 Gbit/s, copied disks and 1424 of 1536 MiB full.
#[test]
#[ignore = "a measurement"]
fn how_long_a_move_stays_promised() {
    let mut full = NOISE.to_vec();
    full[0x2b..0x2f].copy_from_slice(&[0, 0, 0, 0x16]);
    for _ in 0..3 {
        let lab = Lab::new();
        idle_move(&lab, Trip { limit_mib: Some(118), ..lab.trip() }, &full, 1536, (false, false), None);
    }
}

#[test]
fn the_worst_of_the_last_moves_there_is_what_counts() {
    use super::super::stay::Reopened;
    let (mut r, day) = (Reopened::default(), 86_400);
    r.add("n nas".into(), 0, 5000.0);
    r.add("n nas".into(), 20 * day, 1355.0);
    r.add("n nas".into(), 20 * day, 390.0);
    r.add("m nas".into(), 20 * day, 47.0);
    assert_eq!((r.worst("n nas", 20 * day), r.worst("n nas", 31 * day), r.worst("m nas", 31 * day), r.worst("x nas", day)), (5000.0, 1355.0, 47.0, 0.0));
    (0..10).for_each(|_| r.add("n nas".into(), 31 * day, 80.0));
    assert_eq!(r.worst("n nas", 31 * day), 80.0, "after ten good ones the bad one is forgotten");
}

#[test]
fn what_the_disks_took_to_open_is_told_before_the_next_move() {
    let s = Shared::new();
    s.lab.start();
    let (m, to) = (s.lab.a.m().clone(), s.lab.b_print());
    let vm = m.entry(VM).unwrap().vm();
    let ask = || s.lab.a.run(m.check_migration(VM, &to, None, Some(Disks::Stay))).unwrap();
    assert!(ask()["reopen_ms"].as_u64().unwrap() < 1355, "{}", ask());
    s.lab.a.run(m.note_reopening(&to, &vm, Duration::from_millis(1355)));
    assert!(ask()["reopen_ms"].as_u64().unwrap() >= 1355, "{}", ask());
    let (state, text) = s.lab.result(s.lab.launch(Trip { pause_ms: Some(300), ..s.trip() }));
    assert!(state == State::Error && text.contains("by the last moves there"), "{text}");
    // Who asks for nothing goes all the same, and what it really took is noted too.
    let file = s.lab.a.data.join("reopened.json");
    let noted = || std::fs::read_to_string(&file).unwrap().matches('[').count();
    let had = noted();
    let (state, text) = s.lab.result(s.lab.launch(s.trip()));
    assert_eq!(state, State::Ok, "{text}");
    assert_eq!(noted(), had + 1);
}

/// A pipe that nobody reads holds whoever writes in it, as a server that says "later" does.
#[cfg(unix)]
#[test]
fn a_move_waits_for_a_drive_that_is_late() {
    let s = Shared::new();
    s.lab.start();
    let m = s.lab.a.m();
    let e = m.entry(VM).unwrap();
    let mark = m.storage.site(Some("nas")).unwrap().mark().to_string();
    let dir = crate::manager::shared_copy::folder(&m.storage.site(Some("nas")).unwrap(), VM, e.vm().identity.as_deref().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    m.ha.change(VM, e.vm().identity.as_deref(), |r| r.shared = Some(mark.clone())).unwrap();
    let pipe = dir.join(format!(".look-{}", m.storage.server()));
    let hold = || assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let phase = || e.migration(m).map(|v| v["phase"].as_str().unwrap().to_string()).unwrap_or_default();
    hold();
    let ran = s.lab.a.number();
    let going = s.lab.launch(s.trip());
    until("it says that it waits", || phase() == "waiting");
    let v = e.migration(m).unwrap();
    assert!(v["note"].as_str().unwrap().starts_with("Waiting for location nas") && v["stage"] == "copying" && v["decide"] == false, "{v}");
    // Nothing of the machine is held meanwhile, and another move of it is not begun.
    assert!(e.op.try_lock().is_ok());
    assert!(s.lab.a.run(m.migrate(VM, s.trip())).unwrap_err().message.contains("already being moved"));
    until("the guest goes on", || s.lab.a.number() > ran + 20);
    m.cancel_migration(VM).unwrap();
    let (state, text) = s.lab.result(going);
    assert!(state == State::Error && text == "Migration cancelled" && phase().is_empty(), "{text}");
    assert!(m.cancel_migration(VM).is_err());
    // It has an end, and it says for what it waited.
    let (state, text) = s.lab.result(s.lab.launch(s.trip()));
    assert!(state == State::Error && text.contains("Location nas does not answer, and it was waited for") && s.lab.running() == 1, "{text}");
    // Once the drive goes on, the move does too, with nobody asking again.
    let going = s.lab.launch(s.trip());
    until("it waits again", || phase() == "waiting");
    std::fs::read(&pipe).unwrap();
    let (state, text) = s.lab.result(going);
    assert_eq!(state, State::Ok, "{text}");
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.b));
}

#[test]
fn it_does_not_go_where_its_disks_cannot_be_seen() {
    let s = Shared::new();
    let ask = || s.lab.a.run(s.lab.a.m().check_migration(VM, &s.lab.b_print(), None, Some(Disks::Stay))).unwrap()["reasons"].to_string();
    assert_eq!(ask(), "[]");
    s.lab.start();
    assert_eq!(ask(), "[]");
    s.lab.a.run(s.lab.a.m().command(VM, "stop")).unwrap();
    assert!(ask().contains("paused"), "{}", ask());
    s.lab.a.run(s.lab.a.m().command(VM, "cont")).unwrap();
    s.lab.b.run(s.lab.b.m().remove_location("store")).unwrap();
    assert!(ask().contains("does not have the storage location"), "{}", ask());
    // Neither does it go without them.
    assert!(s.lab.a.run(s.lab.a.m().migrate(VM, s.trip())).is_err());
    assert_eq!(s.lab.running(), 1);
}

/// The same as when the disks are copied, and they are where they were.
fn fault(point: &'static str, fault: Fault, expect: Expect) {
    let Some(point) = chosen(point) else { return };
    let mut s = Shared::new();
    let files = s.files();
    fault_in(&mut s.lab, true, point, fault, expect);
    s.restart_and_clean();
    assert_eq!(s.files(), files, "{fault:?} at {point:?}");
}

#[test]
fn a_dead_server_does_not_cost_the_disks() {
    for p in ["source promised*", "source stopped*", "source copied*", "source ready"] {
        fault(p, KillSource, Source);
    }
    // It did not get to tell the target, but its seal says that it was about to.
    for p in ["source handed", "source told*", "source moved*", "source gone"] {
        fault(p, KillSource, Target);
    }
    for p in ["target arriving*", "target armed", "target complete*"] {
        fault(p, KillTarget, Source);
    }
    for p in ["target owned", "target resumed*", "target started*"] {
        fault(p, KillTarget, Target);
    }
}

#[test]
fn the_source_takes_the_disks_back() {
    for p in ["source stopped*", "source copied*", "source ready", "source handed"] {
        fault(p, KillTargetQemu, Source);
    }
    for p in ["source stopped*", "source copied"] {
        fault(p, Cut, Source);
    }
    fault("source ready", KillServers, Source);
    fault("source handed", KillServers, Target);
    fault("source handed", Cut, Target);
}

#[test]
fn nodes_without_power_need_nobody_to_decide() {
    for p in ["source armed*", "source promised*", "source ready*", "source handed"] {
        fault(p, PowerSource, SourceOff);
    }
    for p in ["target owned", "target resumed*"] {
        fault(p, PowerSource, Target);
    }
    for p in ["source promised*", "source copied"] {
        fault(p, PowerTarget, Source);
    }
    // It was told to start it, or it may have been: what it did is in the disks.
    for p in ["source ready", "source handed*", "target owned", "target resumed*"] {
        fault(p, PowerTarget, TargetOff);
    }
    fault("target owned", KillTargetQemu, TargetOff);
    fault("target resumed", AllDown, TargetOff);
    for p in ["source armed*", "source ready*", "source handed", "target resumed"] {
        fault(p, PowerBoth, SourceOff);
    }
}

#[test]
fn what_the_drive_takes_to_open_the_disks_is_part_of_the_pause() {
    let s = Shared::new();
    s.lab.start();
    let look = || s.lab.a.run(s.lab.a.m().check_migration(VM, &s.lab.b_print(), None, Some(Disks::Stay))).unwrap();
    let r = look();
    assert!(r["reasons"] == json!([]) && r["reopen_ms"].as_u64().is_some_and(|ms| ms < 200), "{r}");
    LAG.lock().unwrap().push((s.lab.b.data.clone(), 20.0));
    assert_eq!(look()["reopen_ms"], 640, "two disks");
    let err = s.lab.a.run(s.lab.a.m().migrate(VM, Trip { pause_ms: Some(700), ..s.trip() })).unwrap_err().message;
    assert!(err.contains("640 ms to open its disks") && err.contains("Allow at least 820"), "{err}");
    assert!(s.lab.a.m().entry(VM).unwrap().require_here().is_ok());
    // Nobody chose how long.
    let (state, text) = s.lab.result(s.lab.launch(Trip { pause_ms: None, ..s.trip() }));
    LAG.lock().unwrap().retain(|(d, _)| *d != s.lab.b.data);
    assert_eq!(state, State::Ok, "{text}");
    s.lab.settled();
    until("what it was measured with is gone", || {
        let servers = std::fs::read_dir(s.folder.join("oxhive-disks")).unwrap().flatten();
        servers.flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten()).all(|f| !f.file_name().to_string_lossy().starts_with("move-"))
    });
}

const GOOD: &[u8] = b"QFI\xfb";
const BAD: &[u8] = b"XXXX";

/// Its header, which is what QEMU looks at when it opens it.
fn head(file: &Path, what: &[u8]) {
    use std::io::Write;
    let mut f = std::fs::File::options().write(true).open(file).unwrap();
    f.write_all(what).unwrap();
    f.sync_all().unwrap();
}

/// Takes a move to where the machine is already of the target, and spoils some of its disks. Also what they all had.
fn spoiled(s: &Shared, which: &[usize], point: &'static str) -> (u64, Vec<PathBuf>, Vec<Vec<u8>>, Gate) {
    let gate = s.lab.b.gate("target owned");
    let id = s.lab.launch(s.trip());
    s.lab.reaches(&gate, id);
    let files: Vec<_> = s.files().into_iter().map(|f| f.0).collect();
    let had = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    which.iter().for_each(|i| head(&files[*i], BAD));
    let next = s.lab.b.gate(point);
    gate.open.send_replace(true);
    s.lab.reaches(&next, id);
    assert_eq!(s.lab.running(), 0, "it runs without a disk");
    which.iter().for_each(|i| head(&files[*i], GOOD));
    (id, files, had, next)
}

/// Also the disks that its QEMU had opened well before the bad one are as they were, byte by byte.
#[test]
fn a_machine_that_loses_a_disk_on_arrival_goes_on_at_the_source_with_its_memory() {
    for which in [&[1][..], &[0], &[0, 1]] {
        let s = Shared::new();
        s.lab.start();
        let before = s.lab.a.number();
        let old = s.lab.a.qemu().unwrap().pid;
        let (id, files, had, gate) = spoiled(&s, which, "target refused");
        assert!(s.lab.b.qemu().is_none(), "its QEMU is still there");
        assert!(files.iter().zip(&had).all(|(f, b)| std::fs::read(f).unwrap() == *b), "{which:?}: the target changed a disk");
        gate.open.send_replace(true);
        let (state, told) = s.lab.result(id);
        assert!(state == State::Error && told.contains("The other node could not start the machine: QEMU could not open disk ") && told.contains("goes on at this node"), "{told}");
        assert!(std::ptr::eq(s.lab.settled(), &s.lab.a));
        assert_eq!(s.lab.a.qemu().map(|q| q.pid), Some(old), "it is not the same one, with its memory");
        s.lab.check_clean(&s.lab.a);
        s.lab.check_numbers(&s.lab.a, before);
    }
}

/// The record is on the disk before anybody is told: without it, the target would believe that the machine is its own.
#[test]
fn a_target_that_gave_it_back_does_not_forget_it_without_power() {
    let mut s = Shared::new();
    s.lab.start();
    let before = s.lab.a.number();
    let (id, .., gate) = spoiled(&s, &[1], "target refused");
    s.lab.b.lose_power();
    gate.open.send_replace(true);
    s.lab.b.open();
    s.lab.result(id);
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.a));
    until("it goes on", || s.lab.running() == 1);
    s.lab.check_numbers(&s.lab.a, before);
}

/// Until it is written down nobody knows that it did not run, so it counts as if it had.
#[test]
fn a_target_that_forgets_that_it_did_not_run_keeps_it_off() {
    for power in [false, true] {
        let mut s = Shared::new();
        s.lab.start();
        let before = s.lab.a.number();
        let (id, .., gate) = spoiled(&s, &[1], "target failed");
        if power { s.lab.b.lose_power() } else { s.lab.b.kill() }
        gate.open.send_replace(true);
        s.lab.b.open();
        s.lab.result(id);
        assert!(std::ptr::eq(s.lab.settled(), &s.lab.b), "power {power}");
        assert_eq!(s.lab.running(), 0, "power {power}");
        s.lab.check_disk(&s.lab.b, before);
    }
}

/// The source would lose the disk as the target did, and with it the only memory that is left.
#[test]
fn the_source_waits_with_its_memory_for_a_disk_that_cannot_be_read() {
    let s = Shared::new();
    s.lab.start();
    let before = s.lab.a.number();
    let (id, files, _, gate) = spoiled(&s, &[1], "target refused");
    head(&files[1], BAD);
    gate.open.send_replace(true);
    let (state, told) = s.lab.result(id);
    assert!(state == State::Error && told.contains("cannot be read") && told.contains("Go on here"), "{told}");
    let a = &s.lab.a;
    let view = || a.m().nodes_view()["moves"][0].clone();
    assert!(view()["decide"] == true && view()["stage"] == "kept", "{}", view());
    let (old, mid) = (a.qemu().unwrap().pid, view()["id"].as_str().unwrap().to_string());
    // It tries by itself meanwhile, and a person too.
    std::thread::sleep(RETRY * 3);
    assert!(a.run(a.m().decide(&mid, true)).is_err_and(|e| e.message.contains("cannot be read")));
    assert_eq!((a.qemu().map(|q| q.pid), s.lab.running()), (Some(old), 0));
    head(&files[1], GOOD);
    until("it goes on by itself", || s.lab.running() == 1);
    assert_eq!(a.qemu().map(|q| q.pid), Some(old));
    assert!(std::ptr::eq(s.lab.settled(), a));
    s.lab.check_numbers(a, before);
}

/// QEMU does not open again a disk that failed it once, but accepts the next `cont`. Here the server of the target
/// is another one since it asked, and does not know what the first answer was.
#[test]
fn a_machine_that_lost_a_disk_on_arrival_does_not_run_without_it() {
    let mut s = Shared::new();
    s.lab.start();
    let (gate, before) = (s.lab.b.gate("target owned"), s.lab.a.number());
    let id = s.lab.launch(s.trip());
    s.lab.reaches(&gate, id);
    let all: Vec<_> = s.files().into_iter().map(|f| f.0).collect();
    let write = |what: &[u8]| all.iter().for_each(|f| head(f, what));
    s.lab.b.kill();
    write(BAD);
    gate.open.send_replace(true);
    s.lab.b.open();
    let lost = || s.lab.b.m().view(VM).ok().and_then(|v| v.lost);
    until("it is known that it lost a disk", || { assert_ne!(s.lab.b.run(s.lab.b.status()).as_deref(), Some("running")); lost().is_some() });
    let (state, told) = s.lab.result(id);
    assert!(state == State::Error && told.contains("It moved, but it is off at b: QEMU could not open disk "), "{told}");
    // The drive is well again.
    write(GOOD);
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.b));
    assert_eq!(s.lab.running(), 0);
    let why = lost().unwrap();
    assert!(why.contains("could not open disk ") && s.lab.b.m().view(VM).unwrap().status == "stopped", "{why}");
    s.lab.b.run(s.lab.b.m().start(VM)).unwrap();
    assert_eq!(lost(), None);
    s.lab.b.run(s.lab.b.m().stop(VM)).unwrap();
    s.lab.check_disk(&s.lab.b, before);
}

/// Stops the move at a point of the target, and that node goes down.
fn target_goes_down(lab: &mut Lab, trip: Trip, point: &'static str) {
    lab.start();
    let gate = lab.b.gate(point);
    let id = lab.launch(trip);
    lab.reaches(&gate, id);
    lab.b.kill();
    gate.open.send_replace(true);
    if let Some(rt) = lab.b.qemu() {
        is_alive(&rt, true);
    }
}

#[test]
fn kept_by_a_person_it_does_not_go_on_with_an_old_memory() {
    let mut s = Shared::new();
    let files = s.files();
    let trip = s.trip();
    target_goes_down(&mut s.lab, trip, "target resumed");
    let (a, view) = (&s.lab.a, || s.lab.a.m().nodes_view()["moves"][0].clone());
    until("it can be decided", || view()["decide"] == true);
    assert_eq!(view()["stays"], true);
    let old = a.qemu().expect("it waits with its memory");
    let id = view()["id"].as_str().unwrap().to_string();
    let told = a.run(a.m().decide(&id, true)).unwrap();
    assert!(told.contains("switched off"), "{told}");
    assert!(a.qemu().is_none() && !is_alive(&old, false), "its memory is older than its disks");
    a.run(a.m().start(VM)).unwrap();
    until("the guest writes", || s.lab.a.number() > 50);
    // The other one returns believing that it is its own, and lets go of it without having started it.
    s.lab.b.open();
    let b = &s.lab.b;
    until("it lets go of it", || {
        let (start, delete) = (b.run(b.m().start(VM)), b.run(b.m().delete(VM)));
        assert!(start.is_err() && delete.is_err() && b.qemu().is_none(), "{start:?} {delete:?}");
        !b.has_machine()
    });
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.a));
    assert_eq!(s.lab.running(), 1);
    s.lab.a.run(s.lab.a.m().stop(VM)).unwrap();
    s.restart_and_clean();
    assert_eq!(s.files(), files);
}

#[test]
fn a_target_that_returns_waits_until_the_source_knows() {
    for here in [true, false] {
        let mut s = Shared::new();
        let files = s.files();
        let trip = s.trip();
        s.lab.start();
        let gate = s.lab.b.gate("target started");
        let id = s.lab.launch(trip);
        s.lab.reaches(&gate, id);
        s.lab.a.kill();
        // Just there: the gate is not opened.
        s.lab.b.lose_power();
        s.lab.b.open();
        let b = &s.lab.b;
        let view = || b.m().nodes_view()["moves"][0].clone();
        until("it is known to be off", || {
            // As the server does every second.
            b.run(b.m().refresh(&b.m().entry(VM).unwrap()));
            view()["decide"] == true
        });
        for r in [b.run(b.m().start(VM)), b.run(b.m().delete(VM))] {
            assert!(r.unwrap_err().message.contains("has not confirmed"));
        }
        let m = view();
        assert_eq!((&m["decide"], &m["stage"]), (&json!(true), &json!("started")));
        let id = m["id"].as_str().unwrap();
        b.run(b.m().decide(id, here)).unwrap();
        if here {
            b.run(b.m().start(VM)).unwrap();
        }
        let old = s.lab.a.qemu().expect("its old memory");
        s.lab.a.open();
        assert_eq!(std::ptr::eq(s.lab.settled(), &s.lab.b), here);
        assert!(!is_alive(&old, false), "nobody goes on with it");
        assert_eq!(s.lab.running(), here as usize);
        let has = if here { &s.lab.b } else { &s.lab.a };
        if !here {
            has.run(has.m().start(VM)).unwrap();
        }
        until("the guest writes", || has.number() > 50);
        s.restart_and_clean();
        assert_eq!(s.files(), files);
    }
}

#[test]
fn a_node_does_not_say_that_what_is_arriving_is_off() {
    let s = Shared::new();
    s.lab.start();
    let gate = s.lab.b.gate("target armed");
    let id = s.lab.launch(s.trip());
    s.lab.reaches(&gate, id);
    let e = s.lab.b.run(s.lab.b.m().ha_stop(VM, None, 9)).unwrap_err();
    assert!(e.message.contains("being moved"), "{}", e.message);
    gate.open.send_replace(true);
    s.lab.settled();
    // Once it is there, that order ends it as always.
    s.lab.b.run(s.lab.b.m().ha_stop(VM, None, 9)).unwrap();
    assert_eq!(s.lab.running(), 0);
}

#[test]
fn a_change_that_waits_goes_with_the_machine() {
    for stay in [true, false] {
        let s = Shared::new();
        s.lab.start();
        let now = s.lab.a.m().view(VM).unwrap().vm.settings;
        let later = Settings { cores: now.cores + 1, ..now.clone() };
        s.lab.a.run(s.lab.a.m().update(VM, later.clone(), true)).unwrap();
        let (state, text) = s.lab.result(s.lab.launch(Trip { disks: Some(if stay { Disks::Stay } else { Disks::Copy }), ..s.trip() }));
        assert_eq!(state, State::Ok, "{text}");
        assert!(std::ptr::eq(s.lab.settled(), &s.lab.b));
        let b = &s.lab.b;
        let vm = || b.m().view(VM).unwrap().vm;
        assert!(vm().settings == now && vm().next.as_ref() == Some(&later), "it waits there too");
        b.run(async {
            b.m().stop(VM).await.unwrap();
            b.m().start(VM).await.unwrap();
        });
        assert!(vm().settings == later && vm().next.is_none());
    }
}

#[test]
fn two_nodes_that_an_nfs_server_takes_for_one_do_not_share_disks() {
    let s = Shared::new();
    let files = s.files();
    let name = |host: &str| Some(crate::nfs::Identity { host: host.into(), own: None });
    let ask = |a: &Option<crate::nfs::Identity>, b: &Option<crate::nfs::Identity>, disks| {
        let mut all = NFS.lock().unwrap();
        all.retain(|(d, _)| *d != s.lab.a.data && *d != s.lab.b.data);
        all.extend([(s.lab.a.data.clone(), a.clone()), (s.lab.b.data.clone(), b.clone())]);
        drop(all);
        s.lab.a.run(s.lab.a.m().check_migration(VM, &s.lab.b_print(), None, disks)).unwrap()
    };
    let v = ask(&name("one"), &name("two"), None);
    assert_eq!((&v["stay"], &v["reasons"], &v["note"]), (&json!(["nas"]), &json!([]), &Value::Null), "{v}");
    for (a, b) in [(None, name("one")), (name("one"), None), (None, None)] {
        let v = ask(&a, &b, None);
        assert!(v["stay"] == json!(["nas"]) && v["reasons"] == json!([]) && v["note"].as_str().is_some_and(|n| n.contains("not known")), "{v}");
    }
    let v = ask(&name("one"), &name("one"), None);
    assert!(v["stay"].is_null() && v["reasons"] == json!([]) && v["why_copied"].as_str().is_some_and(|w| w.contains("both are called one")), "{v}");
    let v = ask(&name("one"), &name("one"), Some(Disks::Stay));
    assert!(v["reasons"].to_string().contains("both are called one"), "{v}");
    // Maintenance asks this.
    let m = s.lab.a.m();
    let peer = m.nodes.peer(&s.lab.b_print()).unwrap().name;
    let v = s.lab.a.run(m.ha_can_move(VM, &peer));
    assert!(v["yes"] == false && v["why"].as_str().unwrap().contains("both are called one"), "{v}");
    // Nor if nobody looked before.
    s.lab.start();
    let e = s.lab.a.run(s.lab.a.m().migrate(VM, s.trip())).unwrap_err();
    assert!(e.message.contains("both are called one"), "{}", e.message);
    assert!(s.lab.a.qemu().is_some() && s.files() == files && !s.lab.b.has_machine());
    NFS.lock().unwrap().retain(|(d, _)| *d != s.lab.a.data && *d != s.lab.b.data);
}

/// Maintenance does not begin until it is known where each machine can go.
#[test]
fn a_node_that_takes_long_to_answer_is_given_more_time() {
    let s = Shared::new();
    s.lab.start();
    let (m, data) = (s.lab.a.m(), s.lab.b.data.clone());
    let to = m.nodes.peer(&s.lab.b_print()).unwrap().name;
    let ask = || {
        let began = Instant::now();
        (s.lab.a.run(m.ha_can_move(VM, &to)), began.elapsed())
    };
    THINKS.lock().unwrap().insert(data.clone(), Duration::from_secs(6));
    let (v, took) = ask();
    assert!(v["yes"] == false && v["late"] == true && took < Duration::from_secs(6), "it is told soon: {v} {took:?}");
    let (v, took) = ask();
    assert!(v["yes"] == true && took >= Duration::from_secs(6), "{v} {took:?}");
    THINKS.lock().unwrap().insert(data.clone(), Duration::from_secs(60));
    assert!([ask(), ask()].iter().all(|(v, took)| v["late"] == true && *took < Duration::from_secs(15)), "it is not waited for without end");
    THINKS.lock().unwrap().remove(&data);
    assert_eq!(ask().0["yes"], true);
}

/// Each start of QEMU may take seconds on a node with much to do.
#[test]
fn a_qemu_is_only_asked_once_what_it_always_says() {
    let s = Shared::new();
    let m = s.lab.b.m();
    let first = s.lab.b.run(m.versions(Default::default())).unwrap();
    // Now what it would say is known by what is kept.
    for (_, text) in m.queues.told.lock().unwrap().values_mut() {
        *text = text.replace("pc-q35", "pc-other").replace("version ", "version 9");
    }
    let again = s.lab.b.run(m.versions(Default::default())).unwrap();
    assert!(again.0 != first.0 && again.1.iter().any(|t| t.starts_with("pc-other")), "{again:?}");
    for ((_, _, size), _) in m.queues.told.lock().unwrap().values_mut() {
        *size += 1;
    }
    assert_eq!(s.lab.b.run(m.versions(Default::default())).unwrap(), first, "another program is asked again");
}

#[test]
fn without_choosing_the_disks_only_travel_if_they_have_to() {
    let s = Shared::new();
    let files = s.files();
    let ask = |disks| s.lab.a.run(s.lab.a.m().check_migration(VM, &s.lab.b_print(), None, disks)).unwrap();
    let v = ask(None);
    assert_eq!((&v["stay"], &v["used"], &v["reasons"], &v["why_copied"]), (&json!(["nas"]), &json!(0), &json!([]), &Value::Null), "{v}");
    let v = ask(Some(Disks::Copy));
    assert!(v["stay"].is_null() && v["used"].as_u64() > Some(0) && v["reasons"] == json!([]), "{v}");
    // The same folder with the same mark, but it is a copy: what is written in one is not in the other.
    let copy = s.folder.with_extension("copy");
    fn duplicate(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for f in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(f.file_name());
            if f.path().is_dir() { duplicate(&f.path(), &to) } else if f.file_name() != "lock" { std::fs::copy(f.path(), to).map(drop).unwrap() }
        }
    }
    duplicate(&s.folder, &copy);
    s.lab.b.run(s.lab.b.m().remove_location("store")).unwrap();
    s.lab.b.run(s.lab.b.m().add_location("store", copy.to_str().unwrap())).unwrap();
    let v = ask(Some(Disks::Stay));
    assert!(v["reasons"].to_string().contains("it is a copy"), "{v}");
    let v = ask(None);
    assert!(v["stay"].is_null() && v["reasons"] == json!([]) && v["why_copied"].as_str().is_some_and(|w| w.contains("it is a copy")), "{v}");
    s.lab.b.run(s.lab.b.m().remove_location("store")).unwrap();
    std::fs::remove_dir_all(&copy).unwrap();
    s.lab.b.run(s.lab.b.m().add_location("store", s.folder.to_str().unwrap())).unwrap();

    let trip = || Trip { disks: None, ..s.lab.trip() };
    s.lab.start();
    let before = s.lab.a.number();
    let (state, text) = s.lab.result(s.lab.launch(trip()));
    assert_eq!(state, State::Ok, "{text}");
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.b));
    s.lab.check_numbers(&s.lab.b, before);
    assert_eq!(s.files(), files);
    until("nothing is left of the proof", || {
        let servers = std::fs::read_dir(s.folder.join("oxhive-disks")).unwrap().flatten();
        servers.flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten()).all(|f| !f.file_name().to_string_lossy().starts_with("move-"))
    });
}

/// Nothing of it runs, so whoever has it at the end has to be able to start it with what its disks had.
fn fault_while_off(point: &'static str, fault: Fault, target: bool) {
    let Some(point) = chosen(point) else { return };
    let name = format!("{fault:?} at {point:?}, off");
    println!("{name}");
    let mut s = Shared::new();
    s.lab.start();
    s.lab.a.run(s.lab.a.m().stop(VM)).unwrap();
    let files = s.files();
    let gate = if point.starts_with("source") { s.lab.a.gate(point) } else { s.lab.b.gate(point) };
    let id = s.lab.launch(s.trip());
    s.lab.reaches(&gate, id);
    // Whoever is moving it has its turn, and would make this wait for as long as the gate is closed.
    let starts = |x: &Side| x.m().entry(VM).is_ok() && x.run(async { tokio::time::timeout(Duration::from_secs(2), x.m().start(VM)).await }).is_ok_and(|r| r.is_ok());
    let owners = [&s.lab.a, &s.lab.b].into_iter().filter(|x| starts(x)).count();
    assert_eq!(owners, 0, "{name}: nobody starts it halfway");
    match fault {
        KillSource => s.lab.a.kill(),
        KillTarget => s.lab.b.kill(),
        PowerSource => s.lab.a.lose_power(),
        PowerTarget => s.lab.b.lose_power(),
        PowerBoth => { s.lab.a.lose_power(); s.lab.b.lose_power(); }
        Cut => { s.lab.wire.send_replace(Wire::Cut); }
        _ => unreachable!(),
    }
    gate.open.send_replace(true);
    for x in [&s.lab.a, &s.lab.b] {
        GATES.lock().unwrap().remove(&x.data);
    }
    std::thread::sleep(Duration::from_secs(1));
    match fault {
        KillSource | PowerSource => s.lab.a.open(),
        KillTarget | PowerTarget => s.lab.b.open(),
        PowerBoth => { s.lab.a.open(); s.lab.b.open(); }
        _ => { s.lab.wire.send_replace(Wire::Up); }
    }
    assert_eq!(std::ptr::eq(s.lab.settled(), &s.lab.b), target, "{name}");
    assert_eq!(s.lab.running(), 0, "{name}");
    s.restart_and_clean();
    assert_eq!(s.files(), files, "{name}");
    let has = if target { &s.lab.b } else { &s.lab.a };
    has.run(has.m().start(VM)).unwrap();
    until("the guest writes", || has.number() > 50);
}

#[test]
fn a_machine_that_is_off_moves_without_its_disks() {
    let s = Shared::new();
    let files = s.files();
    let (state, text) = s.lab.result(s.lab.launch(s.trip()));
    assert_eq!(state, State::Ok, "{text}");
    assert!(std::ptr::eq(s.lab.settled(), &s.lab.b));
    assert_eq!((s.files(), s.lab.running()), (files, 0));
    s.lab.b.run(s.lab.b.m().start(VM)).unwrap();
    until("the guest writes", || s.lab.b.number() > 50);
}

#[test]
fn a_fault_while_it_is_off_leaves_one_owner() {
    for (p, f) in [("source prepared", KillSource), ("source copied*", PowerSource), ("source ready", PowerSource), ("target arriving*", KillTarget), ("target complete", PowerTarget), ("target received", PowerTarget), ("target received*", KillTarget), ("source copied", Cut), ("source ready*", PowerBoth)] {
        fault_while_off(p, f, false);
    }
    for (p, f) in [("source handed", PowerSource), ("source handed*", KillSource), ("source handed*", Cut), ("target owned", PowerTarget), ("target owned*", KillTarget), ("target started", PowerBoth), ("source moved", PowerSource), ("source gone*", KillSource)] {
        fault_while_off(p, f, true);
    }
}

/// On adding it, with a server that keeps no locks and with one that does.
#[cfg(unix)]
#[test]
fn a_folder_where_the_lock_of_the_other_node_is_not_seen_is_refused() {
    let s = Shared::new();
    let (a, b) = (&s.lab.a, &s.lab.b);
    let place = s.folder.to_str().unwrap();
    // The one that adds it has to be able to ask the other one.
    b.m().nodes.pair(Peer { name: "a".into(), fingerprint: a.m().nodes.fingerprint.clone(), address: Some(format!("127.0.0.1:{}", a.port)) }).unwrap();
    let warnings = |side: &Side| side.run(side.m().storage()).iter().map(|l| l["warnings"].to_string()).collect::<String>();
    // The first one holds its lock, and the second one saw it.
    b.run(b.m().prove_all_locks());
    assert!(!warnings(b).contains("lock"), "{}", warnings(b));
    b.run(b.m().remove_location("store")).unwrap();

    // What the first one holds is no longer what has its name, so here it is as if it were not held.
    let lock = s.folder.join("oxhive-disks").join(a.m().storage.server_id()).join("lock");
    let own = s.folder.join("oxhive-disks").join(b.m().storage.server_id());
    let away = lock.with_file_name("lock-away");
    std::fs::rename(&lock, &away).unwrap();
    std::fs::write(&lock, "").unwrap();
    let e = b.run(b.m().add_location("store", place)).unwrap_err().message;
    assert!(e.contains("does not see the lock that") && e.contains("nolock"), "{e}");
    assert_eq!(b.run(b.m().storage()).len(), 1, "it was not added");
    std::fs::rename(&away, &lock).unwrap();
    b.run(b.m().add_location("store", place)).unwrap();
    assert!(own.is_dir());

    // It stops being seen later: it is said, and its machines do not move there until it is.
    std::fs::rename(&lock, &away).unwrap();
    std::fs::write(&lock, "").unwrap();
    b.m().forget_proofs();
    b.run(b.m().prove_all_locks());
    // However many times each one looks: that lock was not lost, so nobody takes it again.
    for _ in 0..3 {
        a.run(a.m().prove_all_locks());
        b.run(b.m().prove_all_locks());
        assert!(warnings(b).contains("does not see the lock that"), "{}", warnings(b));
    }
    std::fs::rename(&away, &lock).unwrap();
    b.run(b.m().prove_all_locks());
    assert!(!warnings(b).contains("lock"), "{}", warnings(b));

    // The first one was alone when it added it, so it is proved again when there is somebody else.
    let theirs = own.join("lock");
    std::fs::rename(&theirs, own.join("lock-away")).unwrap();
    std::fs::write(&theirs, "").unwrap();
    // Nor does a machine start there before it is looked at, if nobody has yet.
    a.m().forget_proofs();
    s.lab.start();
    assert!(warnings(a).contains("does not see the lock that b holds"), "{}", warnings(a));
}

/// As an NFS server that did not hear a node for longer than its lease.
#[cfg(unix)]
#[test]
fn locks_that_the_server_forgot_are_taken_again_and_its_machines_wait_until_theirs_are_seen() {
    let s = Shared::new();
    let (a, b) = (&s.lab.a, &s.lab.b);
    b.m().nodes.pair(Peer { name: "a".into(), fingerprint: a.m().nodes.fingerprint.clone(), address: Some(format!("127.0.0.1:{}", a.port)) }).unwrap();
    let hook = |name: &str| s.folder.join(name);
    let mark = a.m().storage.site(Some("nas")).unwrap().mark().to_string();
    let held = || a.run(a.m().held_here(&mark, None)).held;
    let warnings = |side: &Side| side.run(side.m().storage()).iter().map(|l| l["warnings"].to_string()).collect::<String>();
    let doubt = || a.m().view(VM).unwrap().unlocked_in;
    s.lab.start();
    b.run(b.m().prove_all_locks());
    assert_eq!((held(), doubt()), (Some(true), None));

    // The other node asks before this one has noticed. It is not told that all is well until the machines are looked at.
    std::fs::write(hook("no-disk-locks"), "").unwrap();
    std::fs::write(hook("forgets-locks"), "").unwrap();
    assert_eq!(held(), None);
    assert!(!hook("forgets-locks").exists(), "it was taken again");
    assert_eq!(doubt().as_deref(), Some("nas"));
    a.run(a.m().settle_lapses());
    assert_eq!(held(), Some(true));
    // The folder is fine for both, and only that machine is held back.
    b.m().forget_proofs();
    b.run(b.m().prove_all_locks());
    assert!(!warnings(b).contains("lock"), "{}", warnings(b));
    assert!(warnings(a).contains("may have none now: ") && warnings(a).contains(&format!("({VM}). Until each one is stopped by force")), "{}", warnings(a));
    let vm = a.m().entry(VM).unwrap().vm();
    let no = a.run(a.m().common_places(&vm)).unwrap_err();
    assert!(no.contains("forgot the locks of this node"), "{no}");
    let (state, text) = s.lab.result(s.lab.launch(s.trip()));
    assert!(state != State::Ok && text.contains("forgot the locks of this node"), "{text}");
    assert_eq!(doubt().as_deref(), Some("nas"), "it is asked again, and the answer is the same");

    // Another node sees the locks that its QEMU has, which are real here.
    std::fs::remove_file(hook("no-disk-locks")).unwrap();
    a.run(a.m().settle_lapses());
    assert_eq!(doubt(), None);
    assert!(!warnings(a).contains("lock"), "{}", warnings(a));

    // Whoever starts again has its disks open again, although nobody can be asked.
    std::fs::write(hook("no-disk-locks"), "").unwrap();
    std::fs::write(hook("forgets-locks"), "").unwrap();
    a.run(a.m().look_at_storage());
    a.run(a.m().settle_lapses());
    assert_eq!(doubt().as_deref(), Some("nas"));
    a.kill_qemu();
    until("it is off", || a.run(async { let e = a.m().entry(VM).unwrap(); a.m().refresh(&e).await; e.runtime().is_none() }));
    a.run(a.m().start(VM)).unwrap();
    assert_eq!(doubt(), None);
    a.run(a.m().settle_lapses());
    a.run(a.m().common_places(&vm)).unwrap();
    let (state, text) = s.lab.result(s.lab.launch(s.trip()));
    assert_eq!(state, State::Ok, "{text}");
}

/// As who restores a server of storage from its copy.
#[cfg(unix)]
#[test]
fn a_copy_of_a_folder_takes_its_place_once_the_original_is_gone() {
    let s = Shared::new();
    let (a, b) = (&s.lab.a, &s.lab.b);
    b.m().nodes.pair(Peer { name: "a".into(), fingerprint: a.m().nodes.fingerprint.clone(), address: Some(format!("127.0.0.1:{}", a.port)) }).unwrap();
    let (copy, away) = (s.folder.with_extension("copy"), s.folder.with_extension("away"));
    assert!(std::process::Command::new("cp").arg("-r").args([&s.folder, &copy]).status().unwrap().success());
    let files = || walk(&copy);
    fn walk(d: &Path) -> Vec<PathBuf> {
        let mut all: Vec<_> = std::fs::read_dir(d).unwrap().flatten().flat_map(|f| if f.path().is_dir() { walk(&f.path()) } else { vec![f.path()] }).collect();
        all.sort();
        all
    }
    b.run(b.m().remove_location("store")).unwrap();
    let before = files();
    let add = || b.run(b.m().add_location("store", copy.to_str().unwrap()));
    let warnings = || b.run(b.m().storage()).iter().map(|l| l["warnings"].to_string()).collect::<String>();
    let e = add().unwrap_err().message;
    assert!(e.contains("is a copy of the one that a is using") && e.contains("Do not delete anything"), "{e}");
    assert_eq!(files(), before);

    std::fs::rename(&s.folder, &away).unwrap();
    add().unwrap();
    assert!(!warnings().contains("copy"), "{}", warnings());
    // It comes back, and there are two.
    std::fs::rename(&away, &s.folder).unwrap();
    b.run(b.m().prove_all_locks());
    assert!(warnings().contains("one is a copy of the other"), "{}", warnings());
    std::fs::rename(&s.folder, &away).unwrap();
    b.run(b.m().prove_all_locks());
    assert!(!warnings().contains("copy"), "{}", warnings());
    std::fs::rename(&away, &s.folder).unwrap();

    // Both stay, each one with its mark.
    b.run(b.m().remove_location("store")).unwrap();
    std::fs::rename(copy.join("oxhive-location.json"), copy.join("old-mark.json")).unwrap();
    add().unwrap();
    b.run(b.m().prove_all_locks());
    assert!(!warnings().contains("copy"), "{}", warnings());
    b.run(b.m().remove_location("store")).unwrap();
    std::fs::remove_dir_all(&copy).unwrap();
}

/// High availability lets it go before moving it, so by then it is not protected: how its QEMU ends is noted all the same.
#[test]
fn how_it_ends_while_high_availability_moves_it_is_noted() {
    let s = Shared::new();
    let lab = &s.lab;
    lab.start();
    let gate = lab.a.gate("source promised");
    lab.a.run(lab.a.m().ha_migrate(&lab.a.tasks, VM, None, 2, "b")).unwrap();
    until("it is on its way", || *gate.here.borrow());
    let pid = lab.a.m().entry(VM).unwrap().runtime().unwrap().pid;
    // SAFETY: no pointers; a QEMU of this test.
    unsafe { libc::kill(pid as i32, libc::SIGABRT) };
    until("it is known to be off", || lab.a.m().entry(VM).unwrap().runtime().is_none());
    gate.open();
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    let told = || lab.a.m().ha_list()["machines"][0].clone();
    until("it is off here", || told()["state"] == "off");
    let v = told();
    assert!(v["why"] == "crashed" && v["note"].as_str().unwrap().contains("QEMU ended (signal: 6"), "{v}");
    assert_eq!(lab.a.m().crashes(VM), 1);
}
