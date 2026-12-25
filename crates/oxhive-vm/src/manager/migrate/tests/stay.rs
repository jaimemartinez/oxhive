//! The same machine and the same faults, with its disks in a folder that both nodes see: nobody
//! copies them, nobody deletes them, and the numbers of the guest are all there.

use super::*;

struct Shared {
    lab: Lab,
    folder: PathBuf,
}

impl Shared {
    fn new() -> Self {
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

    fn trip(&self) -> Trip {
        Trip { stay: true, ..self.lab.trip() }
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

#[test]
fn it_does_not_go_where_its_disks_cannot_be_seen() {
    let s = Shared::new();
    let ask = || s.lab.a.run(s.lab.a.m().check_migration(VM, &s.lab.b_print(), None, true)).unwrap()["reasons"].to_string();
    assert!(ask().contains("running"), "{}", ask());
    s.lab.start();
    assert_eq!(ask(), "[]");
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

/// Stops the move at a point of the target, and that node goes down.
fn target_goes_down(lab: &mut Lab, trip: Trip, point: &'static str) {
    lab.start();
    let gate = lab.b.gate(point);
    lab.launch(trip);
    until(point, || *gate.here.borrow());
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
        s.lab.launch(trip);
        until("it runs there", || *gate.here.borrow());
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
    s.lab.launch(s.trip());
    until("it is arriving", || *gate.here.borrow());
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
        let (state, text) = s.lab.result(s.lab.launch(Trip { stay, ..s.trip() }));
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
