//! Alerts from start to end over a made-up clock, without network.

use oxhive_watch::config::{Config, Secret, Webhook};
use oxhive_watch::engine::{Engine, Event, Failure};
use oxhive_watch::metrics::render;
use oxhive_watch::source::*;
use std::collections::BTreeMap;

const GIB: u64 = 1 << 30;
const START: u64 = 1_800_000_000;

fn vm(status: &str) -> Vm {
    Vm { id: 100, name: "web".into(), status: status.into(), cores: 2, memory: GIB, disks: 1, ..Vm::default() }
}

fn feed(vms: Vec<Vm>) -> Feed {
    let node = Node { hostname: Some("hive1".into()), version: "1".into(), uptime: 5, cores: 4, cpu_percent: 50.0, memory_total: 8 * GIB, memory_used: GIB };
    let stores = vec![Store { name: "machines".into(), total: 1000 * GIB, free: 500 * GIB, files_left: None, problem: None, copies: None }];
    Feed { node, stores, vms, memory_ends: vec![], boxes: Some(vec![]), boxes_error: None, backups: Some(Backups::default()), backups_error: None, tasks: vec![], audit: None, drives: None, actions: None, qemu: None, locks: None, shelf_full: None, access: None, ups: None, mirror: None, certificate: None, clock: None }
}

struct Lab {
    engine: Engine,
    obs: Observation,
}

impl Lab {
    fn new(vms: Vec<Vm>) -> Self {
        Self::with(vms, true, "")
    }

    fn with(vms: Vec<Vm>, destination: bool, rules: &str) -> Self {
        let mut config = Config::parse(rules, std::path::Path::new(".")).unwrap();
        if destination {
            let hook = Webhook { name: "ops".into(), url: "https://example.com/T0KEN".into(), secret_file: "x".into(), allow_private: false, ca_file: None, secret: Secret("s".into()), page: false, chat: None };
            config.webhooks.push(hook);
        }
        let obs = Observation { at: START, vm: Reading::Ok(feed(vms)), supervisor: Reading::Absent, cluster: Reading::Absent };
        let mut lab = Self { engine: Engine::new(config, false), obs };
        lab.engine.tick(&lab.obs);
        lab
    }

    fn feed(&mut self) -> &mut Feed {
        let Reading::Ok(f) = &mut self.obs.vm else { panic!("no feed") };
        f
    }

    fn status(&mut self, s: &str) {
        self.feed().vms[0].status = s.into();
    }

    fn pass(&mut self, secs: u64) {
        for _ in 0..secs.div_ceil(15) {
            self.obs.at += 15;
            self.engine.tick(&self.obs);
        }
    }

    /// A process that died and another one that takes over from what was on disk.
    fn restart(&mut self, away: u64) {
        let mut e = Engine::new(self.engine.config.clone(), false);
        e.restore(&self.engine.save()).unwrap();
        self.engine = e;
        self.obs.at += away;
        self.engine.tick(&self.obs);
    }

    fn firing(&self) -> Vec<String> {
        self.engine.firing().map(|a| a.key.clone()).collect()
    }

    /// Delivers what is waiting; one entry per message.
    fn mail(&mut self) -> Vec<Vec<(String, String)>> {
        let mut out = vec![];
        while let Some(i) = self.engine.next("ops", self.obs.at) {
            self.engine.delivered("ops", &i.message.id, Ok(()), self.obs.at, 0.0);
            assert_eq!(i.message.node, "hive1");
            out.push(i.message.alerts.iter().map(|e: &Event| (e.key.clone(), e.status.clone())).collect());
        }
        out
    }
}

fn ev(key: &str, status: &str) -> (String, String) {
    (key.into(), status.into())
}

#[test]
fn says_what_ended_it() {
    for (ended, says) in [(None, "stopped by itself"), (Some("Something outside."), "from outside")] {
        let mut l = Lab::new(vec![vm("running")]);
        l.pass(60);
        l.status("stopped");
        l.feed().vms[0].ended = ended.map(Into::into);
        l.pass(60);
        let a = l.engine.firing().next().unwrap();
        assert!(a.key == "vm_stopped:100" && a.title.contains(says) && a.detail.contains(ended.unwrap_or("Nobody asked")), "{} {}", a.title, a.detail);
    }
}

fn starve(l: &mut Lab) {
    let at = l.obs.at;
    l.feed().memory_ends = vec![MemoryEnd { id: 100, name: "web".into(), at, own: false, why: "The node ran out of memory.".into() }];
}

#[test]
fn says_before_there_is_no_memory_which_machine_grew() {
    let on = |id, name: &str, memory_used| Vm { id, name: name.into(), memory_used, started: Some(5), ..vm("running") };
    let mut l = Lab::new(vec![on(100, "web", GIB), on(101, "db", 4 * GIB)]);
    l.pass(600);
    // The larger one is as it was.
    let take = |l: &mut Lab, web: u64, used: u64| { l.feed().vms[0].memory_used = web; l.feed().node.memory_used = used };
    take(&mut l, 3 * GIB, 8 * GIB - GIB / 2);
    l.pass(60);
    assert!(l.firing().is_empty(), "a sixteenth of it is free");
    take(&mut l, 3 * GIB + GIB / 4, 8 * GIB - GIB / 4);
    l.pass(60);
    assert_eq!(l.firing(), ["node_memory:memory"]);
    let a = l.engine.firing().next().unwrap();
    assert!(a.critical && a.detail.contains("256 MiB free of 8.0 GiB. Machine web grew the most in the last 30 minutes: 2.2 GiB more, and it takes 3.2 GiB."), "{}", a.detail);
    // A little more is not enough to end it, and what grew long ago did not grow.
    take(&mut l, 3 * GIB + GIB / 4, 8 * GIB - GIB / 2);
    l.pass(2400);
    let a = l.engine.firing().next().unwrap();
    assert!(a.detail.contains("No machine grew") && a.detail.contains("db, with 4.0 GiB"), "{}", a.detail);
    // Another start begins from nothing, and that is not growth.
    l.feed().vms[1].started = Some(9);
    l.pass(60);
    assert!(l.engine.firing().next().unwrap().detail.contains("No machine grew"));
    take(&mut l, GIB, 6 * GIB);
    l.pass(400);
    assert!(l.firing().is_empty());
}

#[test]
fn a_lack_of_memory_is_told_at_once_and_stays_when_the_machine_is_back() {
    let mut l = Lab::new(vec![vm("running")]);
    l.pass(60);
    // It was off and on again between two looks.
    starve(&mut l);
    l.pass(15);
    assert_eq!(l.firing(), ["vm_memory:100"]);
    let detail = |l: &Lab| l.engine.firing().next().unwrap().detail.clone();
    assert!(detail(&l).contains("running again") && detail(&l).contains("less memory") && !detail(&l).contains("times"), "{}", detail(&l));
    // Every hour, it is the same alert, also after a restart of this service.
    for n in 2..5 {
        l.pass(3600);
        starve(&mut l);
        l.pass(15);
        l.restart(15);
        assert!(detail(&l).contains(&format!("{n} times")), "{}", detail(&l));
    }
    assert_eq!(l.mail(), [[ev("vm_memory:100", "started")]]);
    // The machine manager was restarted and forgot it.
    l.feed().memory_ends.clear();
    l.pass(23 * 3600);
    assert_eq!(l.firing(), ["vm_memory:100"]);
    l.pass(3600);
    assert!(l.firing().is_empty());
    assert_eq!(l.mail(), [[ev("vm_memory:100", "ended")]]);
}

#[test]
fn a_lack_of_memory_is_one_alert_and_not_two() {
    let mut l = Lab::new(vec![vm("running")]);
    l.pass(60);
    // First it is only known that it is off.
    l.status("stopped");
    l.pass(15);
    starve(&mut l);
    l.pass(2 * 24 * 3600);
    assert_eq!(l.firing(), ["vm_memory:100"], "it is still off");
    assert!(l.engine.firing().all(|a| a.detail.contains("Its page")));
    l.engine.accept("vm_memory:100", l.obs.at).unwrap();
    l.pass(3600);
    assert!(l.firing().is_empty());
    assert_eq!(l.mail(), [[ev("vm_memory:100", "started")], [ev("vm_memory:100", "ended")]]);
    l.status("running");
    l.pass(60);
    starve(&mut l);
    l.pass(15);
    assert_eq!(l.firing(), ["vm_memory:100"], "it happened again");
    // It went to another node.
    l.feed().vms.clear();
    l.pass(60);
    assert!(l.engine.firing().all(|a| a.key == "vm_memory:100" && a.detail.contains("no longer on this node")) && l.firing().len() == 1);

    let mut l = Lab::with(vec![vm("running")], true, "[rules]\ndisabled=['vm_memory']");
    l.status("stopped");
    starve(&mut l);
    l.pass(60);
    assert_eq!(l.firing(), ["vm_stopped:100"], "without that rule, at least that it is off");
}

#[test]
fn one_message_when_it_starts_and_one_when_it_ends() {
    let mut l = Lab::new(vec![vm("running")]);
    l.pass(60);
    l.status("stopped");
    l.pass(15);
    assert!(l.firing().is_empty(), "it has to last");
    l.pass(30);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    l.pass(3600);
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "started")]]);
    l.status("running");
    l.pass(120);
    assert!(l.firing().is_empty());
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "ended")]]);
    l.pass(3600);
    assert!(l.mail().is_empty());
}

#[test]
fn what_was_asked_for_is_not_an_alert() {
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.feed().vms[0].stop_asked = true;
    l.pass(600);
    assert!(l.firing().is_empty());
    // The request leaves the task log, but the machine did not stop again.
    l.feed().vms[0].stop_asked = false;
    l.pass(600);
    l.restart(3600);
    l.pass(600);
    assert!(l.firing().is_empty());
    // Neither is one that was always stopped, nor one waiting for its automatic start.
    let mut l = Lab::new(vec![vm("stopped")]);
    l.pass(600);
    assert!(l.firing().is_empty());
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.feed().vms[0].waiting = true;
    l.pass(600);
    assert!(l.firing().is_empty());
    l.feed().vms[0].waiting = false;
    l.pass(60);
    assert_eq!(l.firing(), ["vm_stopped:100"], "its automatic start failed");
}

#[test]
fn a_flapping_condition_makes_no_noise() {
    let mut l = Lab::new(vec![vm("running")]);
    let module = |healthy, failures| Module { name: "net".into(), state: "running".into(), healthy: Some(healthy), restarts: 1, failures, silent_since: None, waits_for_drive: false, last_exit: Some("code 1".into()) };
    for i in 0..200 {
        l.obs.supervisor = Reading::Ok(vec![module(i % 3 != 0, 1)]);
        l.pass(15);
    }
    assert!(l.firing().is_empty() && l.mail().is_empty(), "it never lasted");
    // One that really fails, and then comes and goes: a single start.
    l.obs.supervisor = Reading::Ok(vec![module(false, 5)]);
    l.pass(120);
    assert_eq!(l.mail(), [[ev("module:net", "started")]]);
    for i in 0..200 {
        l.obs.supervisor = Reading::Ok(vec![if i % 5 == 0 { module(false, 5) } else { module(true, 0) }]);
        l.pass(15);
    }
    assert!(l.mail().is_empty());
    assert_eq!(l.firing(), ["module:net"]);
    l.pass(400);
    assert_eq!(l.mail(), [[ev("module:net", "ended")]]);
}

#[test]
fn no_data_is_never_all_well() {
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.pass(90);
    l.mail();
    let before = l.obs.vm.clone();
    l.obs.vm = Reading::Error("no answer in time".into());
    l.pass(600);
    assert_eq!(l.firing(), ["no_data:vm", "vm_stopped:100"], "the old one does not end by itself");
    assert!(l.engine.firing().any(|a| a.key == "vm_stopped:100" && a.stale));
    assert_eq!(l.mail(), [[ev("no_data:vm", "started")]]);
    let page = render(&l.engine, Some(&l.obs), l.obs.at);
    assert!(page.contains("oxhive_source_up{source=\"vm\"} 0") && !page.contains("oxhive_vm_state"), "{page}");
    assert!(!page.contains("oxhive_storage_free_bytes"));
    let gone = Observation { vm: Reading::Absent, ..l.obs.clone() };
    assert!(render(&l.engine, Some(&gone), l.obs.at).contains("oxhive_source_up{source=\"vm\"} 0"));
    let page = render(&l.engine, None, l.obs.at);
    assert!(!page.contains("source_up") && page.contains("oxhive_alerts{rule=\"no_data\"} 1"));
    l.obs.vm = before;
    l.pass(120);
    assert_eq!(l.mail(), [[ev("no_data:vm", "ended")]]);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
}

#[test]
fn a_suspicion_does_not_grow_without_data_or_while_closed() {
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.pass(15);
    l.restart(7200);
    assert!(l.firing().is_empty(), "nobody saw those two hours");
    l.pass(45);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
}

#[test]
fn restarts_neither_repeat_nor_lose_messages() {
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.pass(45);
    // It died between noticing it and sending it.
    l.restart(5);
    l.pass(60);
    let item = l.engine.next("ops", l.obs.at).unwrap();
    l.restart(5);
    assert_eq!(l.engine.next("ops", l.obs.at).unwrap().message, item.message, "same id, so that the receiver can tell");
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "started")]]);
    l.restart(5);
    l.pass(600);
    assert!(l.mail().is_empty());
    l.status("running");
    l.pass(15);
    l.restart(5);
    l.pass(90);
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "ended")]]);
}

#[test]
fn what_happened_while_closed_is_noticed() {
    let mut l = Lab::new(vec![vm("running")]);
    l.pass(30);
    l.status("stopped");
    l.restart(86400);
    l.pass(90);
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "started")]]);
}

#[test]
fn several_at_once_travel_together() {
    let vms = (0..20).map(|i| Vm { id: 100 + i, ..vm("running") }).collect();
    let mut l = Lab::new(vms);
    l.feed().vms.iter_mut().for_each(|v| v.status = "stopped".into());
    l.pass(120);
    let mail = l.mail();
    assert_eq!((mail.len(), mail[0].len()), (1, 20));
}

#[test]
fn silences_have_an_end() {
    let mut l = Lab::new(vec![vm("running")]);
    assert!(l.engine.silence("nope", 60, "", l.obs.at).is_err());
    assert!(l.engine.silence("vm_stopped", 0, "", l.obs.at).is_err());
    assert!(l.engine.silence("vm_stopped", 60 * 24 * 31, "", l.obs.at).is_err());
    // Only that machine, not the ones that start the same.
    l.engine.silence("vm_stopped:10", 600, "", l.obs.at).unwrap();
    let id = l.engine.silence("vm_stopped:100", 60, "moving\r\nit", l.obs.at).unwrap();
    l.status("stopped");
    l.pass(1800);
    assert_eq!(l.firing(), ["vm_stopped:100"], "it is still shown");
    assert!(l.mail().is_empty());
    l.restart(5);
    l.pass(1700);
    assert!(l.mail().is_empty());
    l.pass(200);
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "started")]], "still wrong when the silence ended");
    assert!(!l.engine.unsilence(id));
}

#[test]
fn a_stop_can_be_accepted() {
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.pass(90);
    l.mail();
    assert!(l.engine.accept("vm_stopped:7", l.obs.at).is_err() && l.engine.accept("module:vm", l.obs.at).is_err());
    l.engine.accept("vm_stopped:100", l.obs.at).unwrap();
    l.pass(600);
    assert!(l.firing().is_empty());
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "ended")]]);
    l.status("running");
    l.pass(60);
    l.status("io-error");
    l.pass(60);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    assert!(l.engine.accept("vm_stopped:100", l.obs.at).is_err(), "a halted machine is not a stopped one");
}

#[test]
fn a_machine_whose_disk_is_open_elsewhere_is_told() {
    let mut l = Lab::new(vec![vm("stopped")]);
    l.pass(60);
    assert!(l.firing().is_empty());
    l.status("disk-locked");
    l.pass(90);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    assert_eq!(l.mail(), [[ev("vm_stopped:100", "started")]]);
    assert!(l.engine.accept("vm_stopped:100", l.obs.at).is_err(), "nobody stopped it");
    l.status("disk-silent");
    l.pass(60);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    l.status("running");
    l.pass(60);
    assert!(l.firing().is_empty());
}

#[test]
fn a_machine_that_stops_again_and_again_is_told_although_it_runs() {
    let mut l = Lab::new(vec![vm("running")]);
    l.feed().vms[0].crashes = 2;
    l.pass(60);
    assert!(l.firing().is_empty());
    l.feed().vms[0].crashes = 3;
    l.pass(60);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    // It goes on another node, and here nobody has asked for anything.
    l.status("stopped");
    l.pass(60);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    l.feed().vms[0].crashes = 0;
    l.pass(60);
    assert!(l.firing().is_empty());
}

#[test]
fn a_deleted_machine_ends_its_alert() {
    let mut l = Lab::new(vec![vm("running")]);
    l.status("stopped");
    l.pass(90);
    l.feed().vms.clear();
    l.pass(90);
    assert!(l.firing().is_empty());
}

#[test]
fn without_destinations_it_stays_pending() {
    let mut l = Lab::with(vec![vm("running")], false, "");
    l.status("stopped");
    l.pass(600);
    assert_eq!(l.firing(), ["vm_stopped:100"]);
    let state = l.engine.save();
    let mut later = Lab::new(vec![vm("stopped")]);
    later.engine.restore(&state).unwrap();
    later.obs.at = l.obs.at;
    later.pass(60);
    assert_eq!(later.mail(), [[ev("vm_stopped:100", "started")]]);
}

#[test]
fn disk_space() {
    let mut l = Lab::new(vec![]);
    let free = |l: &mut Lab, gib: u64| l.feed().stores[0].free = gib * GIB;
    // A single large copy is not a trend.
    free(&mut l, 300);
    l.pass(4 * 3600);
    assert!(l.firing().is_empty());
    // 10 GiB per hour: it is full in less than a day from 240 GiB on.
    for i in 0..12 * 6 {
        free(&mut l, 300 - i * 10 / 6);
        l.pass(600);
        if 300 - i * 10 / 6 > 245 {
            assert!(l.firing().is_empty(), "{i}");
        }
    }
    assert_eq!(l.firing(), ["disk_space:machines"]);
    assert_eq!(l.mail().len(), 1);
    // It stops growing: the forecast goes away.
    l.pass(3 * 3600);
    assert!(l.firing().is_empty());
    l.mail();
    // Around the threshold there is a single alert.
    for i in 0..100 {
        free(&mut l, if i % 2 == 0 { 99 } else { 101 });
        l.pass(300);
    }
    assert_eq!(l.mail(), [[ev("disk_space:machines", "started")]]);
    free(&mut l, 130);
    l.pass(900);
    assert_eq!(l.mail(), [[ev("disk_space:machines", "ended")]]);
}

#[test]
fn a_drive_that_takes_no_more_files() {
    let mut l = Lab::new(vec![]);
    l.feed().stores.push(Store { name: "backups".into(), total: 100 * GIB, free: 80 * GIB, files_left: Some((20_000, 100_000)), problem: None, copies: None });
    let set = |l: &mut Lab, free: u64, left: u64| {
        let s = l.feed().stores.last_mut().unwrap();
        (s.free, s.files_left) = (free * GIB, Some((left, 100_000)));
    };
    l.pass(600);
    assert!(l.firing().is_empty());
    set(&mut l, 80, 9_000);
    l.pass(600);
    assert_eq!(l.firing(), ["disk_space:backups:files"]);
    assert_eq!(l.mail(), [[ev("disk_space:backups:files", "started")]]);
    // It takes more to end than to start.
    set(&mut l, 80, 11_000);
    l.pass(900);
    assert_eq!(l.firing(), ["disk_space:backups:files"]);
    // The drive does not answer: there is no news of it.
    let kept = l.feed().stores.pop().unwrap();
    let backups = l.feed().backups.take();
    l.pass(900);
    assert!(l.firing().contains(&"disk_space:backups:files".into()), "{:?}", l.firing());
    l.feed().stores.push(kept);
    l.feed().backups = backups;
    set(&mut l, 80, 13_000);
    l.pass(900);
    assert!(l.firing().is_empty());
    // Without space either, only that is said.
    set(&mut l, 5, 0);
    l.pass(600);
    assert_eq!(l.firing(), ["disk_space:backups"]);
}

#[test]
fn storage_locations() {
    let mut l = Lab::new(vec![]);
    l.feed().stores.push(Store { name: "location-nas".into(), total: 0, free: 0, files_left: None, problem: Some("Location nas does not answer".into()), copies: None });
    l.pass(600);
    assert_eq!(l.firing(), ["disk_space:location-nas"], "without its figures there is still an alert");
    let s = l.feed().stores.last_mut().unwrap();
    (s.problem, s.total, s.free) = (None, 100 * GIB, 50 * GIB);
    l.pass(900);
    assert!(l.firing().is_empty());
    l.feed().stores.last_mut().unwrap().free = 5 * GIB;
    l.pass(600);
    assert_eq!(l.firing(), ["disk_space:location-nas"]);
}

#[test]
fn disks_kept_in_several_nodes() {
    let mut l = Lab::new(vec![]);
    let store = |copies: &str| Store { name: "location-safe".into(), total: 100 * GIB, free: 50 * GIB, files_left: None, problem: None, copies: Some(copies.into()) };
    l.feed().stores.push(store("complete"));
    l.pass(600);
    let set = |l: &mut Lab, copies: &str| *l.feed().stores.last_mut().unwrap() = store(copies);
    for quiet in ["rebuilding", "unknown"] {
        set(&mut l, quiet);
        l.pass(600);
        assert!(l.firing().is_empty(), "{quiet}");
    }
    // Before the repair begins, which may be two minutes later.
    set(&mut l, "at_risk");
    l.pass(90);
    assert_eq!(l.firing(), ["copies_at_risk:location-safe"]);
    set(&mut l, "rebuilding");
    l.pass(600);
    assert_eq!(l.firing(), ["copies_at_risk:location-safe"], "it does not have all of them yet");
    set(&mut l, "stopped");
    l.pass(60);
    assert!(l.firing().contains(&"copies_stopped:location-safe".into()), "worse is told again");
    set(&mut l, "complete");
    l.pass(120);
    assert!(l.firing().is_empty());
}

#[test]
fn backups_missing_damaged_and_unreachable() {
    let mut l = Lab::new(vec![vm("running"), Vm { id: 101, disks: 0, ..vm("running") }]);
    l.pass(3 * 86400);
    assert!(l.firing().is_empty(), "nobody asked for automatic backups");
    let set = |l: &mut Lab, b: Option<VmBackups>| {
        l.feed().backups = Some(Backups { every_hours: Some(24), unreadable: 0, vms: b.into_iter().map(|b| (100, b)).collect::<BTreeMap<_, _>>(), ..Default::default() });
    };
    set(&mut l, None);
    l.pass(35 * 3600);
    assert!(l.firing().is_empty(), "the schedule has just been set");
    l.pass(2 * 3600);
    assert_eq!(l.firing(), ["backup:100"], "the one without disks does not count");
    let at = l.obs.at;
    set(&mut l, Some(VmBackups { good: 1, damaged: 0, last_good: Some(at), last_ok: true }));
    l.pass(120);
    assert!(l.firing().is_empty());
    set(&mut l, Some(VmBackups { good: 1, damaged: 1, last_good: Some(at), last_ok: false }));
    l.pass(120);
    assert_eq!(l.firing(), ["backup:100"]);
    // It looks like an attack: told at once.
    l.feed().backups.as_mut().unwrap().suspicious.insert(100, "Most of it looks random".into());
    l.pass(1);
    assert_eq!(l.firing(), ["attack:100", "backup:100"]);
    l.feed().backups.as_mut().unwrap().suspicious.clear();
    l.pass(120);
    assert_eq!(l.firing(), ["backup:100"]);
    // What cannot wait is critical, although the rest of its rule is not.
    let notice = |critical| oxhive_watch::source::Notice { subject: "waits".into(), title: "No automatic backup is being made".into(), detail: "Why".into(), critical };
    for critical in [true, false] {
        l.feed().backups.as_mut().unwrap().notices = vec![notice(critical)];
        l.pass(120);
        assert_eq!(l.engine.firing().find(|a| a.key == "backup_store:waits").unwrap().critical, critical);
    }
    l.feed().backups.as_mut().unwrap().notices.clear();
    l.pass(120);
    // The drive is unplugged: another alert, and the previous one is neither ended nor renewed.
    l.feed().backups = None;
    l.feed().backups_error = Some("is that drive connected?".into());
    l.pass(3600);
    assert_eq!(l.firing(), ["backup:100", "backup_store:location"]);
    let page = render(&l.engine, Some(&l.obs), l.obs.at);
    assert!(page.contains("oxhive_backups_available 0") && !page.contains("oxhive_vm_backup"));
}

fn boxed(state: &str, code: Option<i32>) -> Container {
    let ended = code.map(|c| Ended { code: Some(c), ..Ended::default() });
    Container { id: 1_000_001, name: "db".into(), state: state.into(), ended, ..Container::default() }
}

#[test]
fn a_card_that_cannot_open_more_connections() {
    let mut l = Lab::new(vec![vm("running")]);
    let at = |ago| Some(Connections { limit: 5000, ago });
    l.feed().boxes = Some(vec![Container { connections: at(None), ..boxed("running", None) }]);
    l.feed().vms[0].connections = at(Some(700));
    l.pass(120);
    assert_eq!(l.firing(), [""; 0], "none refused, or long ago");
    l.feed().boxes = Some(vec![Container { connections: at(Some(3)), ..boxed("running", None) }]);
    l.feed().vms[0].connections = at(Some(3));
    l.pass(30);
    assert_eq!(l.firing(), ["connections:100", "connections:1000001"]);
    l.feed().boxes = Some(vec![boxed("running", None)]);
    l.feed().vms[0].connections = None;
    l.pass(120);
    assert_eq!(l.firing(), [""; 0]);
}

#[test]
fn a_container_that_ends_or_does_not_stay_up() {
    let says = |b: Container| {
        let mut l = Lab::new(vec![]);
        l.feed().boxes = Some(vec![b]);
        l.pass(120);
        let said = l.engine.firing().map(|a| (a.key.clone(), a.title.clone(), a.acceptable)).next();
        said.map(|(key, title, acceptable)| {
            assert_eq!(key, "container_stopped:1000001");
            (title, acceptable)
        })
    };
    assert_eq!(says(boxed("running", None)), None);
    assert_eq!(says(boxed("stopped", None)), None, "it never ran");
    assert_eq!(says(boxed("stopped", Some(0))), None, "it finished its work");
    assert_eq!(says(boxed("stopped", Some(1))), Some(("Container db ended by itself".into(), true)));
    assert_eq!(says(Container { restart: true, tries: 2, ..boxed("stopped", Some(1)) }), None, "it comes back by itself");
    // Also with code 0: whoever asks for it to come back wants it running.
    assert_eq!(says(Container { restart: true, tries: 3, ..boxed("running", Some(0)) }), Some(("Container db does not stay up".into(), false)));
    assert_eq!(says(boxed("paused", None)), Some(("Container db waits for space".into(), false)));
    assert_eq!(says(Container { start_failed: Some("no network".into()), ..boxed("stopped", None) }), Some(("Container db did not start with the node".into(), true)));
    assert_eq!(says(Container { busy: true, ..boxed("stopped", Some(1)) }), None);
    let ended = |e: Ended| says(Container { ended: Some(e), ..boxed("stopped", None) }).is_some();
    assert!(!ended(Ended { asked: true, signal: Some(9), ..Ended::default() }));
    assert!(ended(Ended { out_of_memory: true, code: Some(0), ..Ended::default() }) && ended(Ended::default()));
    assert!(!ended(Ended { problem: Some("no file".into()), ..Ended::default() }), "whoever started it was told");
}

#[test]
fn a_container_meant_to_be_stopped() {
    let mut l = Lab::new(vec![]);
    let key = "container_stopped:1000001";
    l.feed().boxes = Some(vec![boxed("stopped", Some(1))]);
    l.pass(120);
    l.engine.accept(key, l.obs.at).unwrap();
    l.restart(600);
    l.pass(600);
    assert!(l.firing().is_empty());
    l.feed().boxes = Some(vec![boxed("running", Some(1))]);
    l.pass(60);
    l.feed().boxes = Some(vec![boxed("stopped", Some(1))]);
    l.pass(120);
    assert_eq!(l.firing(), [key], "it ran again meanwhile");
    // Without news nothing ends, and that is told apart.
    l.feed().boxes = None;
    l.feed().boxes_error = Some("no answer".into());
    l.pass(600);
    assert_eq!(l.firing(), [key, "no_data:containers"]);
    // A server that does not know of containers.
    l.feed().boxes_error = None;
    l.pass(600);
    assert_eq!(l.firing(), [key]);
    l.feed().boxes = Some(vec![]);
    l.pass(120);
    assert!(l.firing().is_empty(), "it was deleted");
}

#[test]
fn a_container_without_room_or_without_backups() {
    let mut l = Lab::new(vec![]);
    let disk = |l: &mut Lab, used: Option<u64>| {
        l.feed().boxes = Some(vec![Container { disk: used.map(|u| (u * GIB, 100 * GIB)), ..boxed("running", None) }]);
        l.pass(900);
        l.firing()
    };
    assert!(disk(&mut l, Some(89)).is_empty());
    assert_eq!(disk(&mut l, Some(90)), ["container_space:1000001"]);
    assert_eq!(disk(&mut l, Some(86)), ["container_space:1000001"], "it does not go back and forth");
    assert_eq!(disk(&mut l, None), ["container_space:1000001"], "it is not known");
    assert!(disk(&mut l, Some(80)).is_empty());
    // The automatic backups are also for them.
    l.feed().backups = Some(Backups { every_hours: Some(24), ..Backups::default() });
    l.pass(37 * 3600);
    assert_eq!(l.firing(), ["backup:1000001"]);
    assert!(l.engine.firing().all(|a| a.title == "Container db has no recent backup"));
    let at = l.obs.at;
    let set = |l: &mut Lab, damaged: u32| {
        l.feed().backups.as_mut().unwrap().vms.insert(1_000_001, VmBackups { good: 1, damaged, last_good: Some(at), last_ok: damaged == 0 });
        l.pass(120);
    };
    set(&mut l, 1);
    assert!(l.engine.firing().all(|a| a.title == "Container db has a damaged backup"));
    l.feed().boxes = None;
    set(&mut l, 0);
    assert_eq!(l.firing(), ["backup:1000001"], "without news of it, nothing ends");
    l.feed().boxes = Some(vec![boxed("running", None)]);
    l.pass(120);
    assert!(l.firing().is_empty());
}

#[test]
fn a_disk_that_fills_up_inside_a_machine() {
    let mut l = Lab::new(vec![vm("running")]);
    let say = |l: &mut Lab, all: Option<&[(&str, u64, u64)]>, secs| {
        l.feed().vms[0].file_systems = all.map(|a| a.iter().map(|(p, used, total)| FileSystem { path: p.to_string(), used: used * GIB / 10, total: total * GIB / 10 }).collect());
        l.pass(secs);
        l.firing()
    };
    let key = "vm_space:100";
    assert!(say(&mut l, None, 900).is_empty(), "an older server, or a guest without agent");
    assert!(say(&mut l, Some(&[("/", 89, 100)]), 900).is_empty());
    assert!(say(&mut l, Some(&[("/", 89, 100), ("/data", 36000, 40000)]), 900).is_empty(), "a tenth of 4 TiB is a lot of room");
    assert_eq!(say(&mut l, Some(&[("/", 91, 100), ("/data", 36000, 40000)]), 900), [key]);
    let a = l.engine.firing().next().unwrap();
    assert!(!a.critical && a.title == "/ in machine web is almost full" && a.detail.starts_with("/ has 922 MiB free of 10.0 GiB. It is"), "{} {}", a.title, a.detail);
    assert_eq!(say(&mut l, Some(&[("/", 86, 100)]), 900), [key], "it does not go back and forth");
    l.status("stopped");
    l.feed().vms[0].stop_asked = true;
    assert_eq!(say(&mut l, None, 900), [key], "it is not known");
    l.status("running");
    assert!(say(&mut l, Some(&[("/", 80, 100)]), 900).is_empty());
    // Two at once are one alert.
    say(&mut l, Some(&[("/", 95, 100), ("/srv", 99, 100)]), 900);
    assert!(l.engine.firing().all(|a| a.key == key && a.title == "2 disks in machine web are almost full"));
    l.feed().vms.clear();
    l.pass(900);
    assert!(l.firing().is_empty(), "it was deleted");
}

#[test]
fn a_disk_that_will_fill_up_inside_a_machine() {
    let mut l = Lab::new(vec![vm("running")]);
    let mut used = 600 * GIB;
    // 10 GiB each hour, in one of 1000: it lasts more than a day until there are 240 left.
    let mut tenths = 0;
    while l.firing().is_empty() {
        l.feed().vms[0].file_systems = Some(vec![FileSystem { path: "/srv".into(), used, total: 1000 * GIB }]);
        l.pass(360);
        used += GIB;
        tenths += 1;
        assert!(tenths < 400, "it is never told");
    }
    let a = l.engine.firing().next().unwrap();
    assert!((740..780).contains(&(used / GIB)), "{}", used / GIB);
    assert!(a.key == "vm_space:100" && a.detail.contains("it will be full in about 2"), "{}", a.detail);
}

#[test]
fn a_volume_without_room() {
    let mut l = Lab::new(vec![]);
    let volume = |l: &mut Lab, volumes: &[(&str, Option<u64>)]| {
        let volumes = volumes.iter().map(|(n, used)| (n.to_string(), used.map(|u| (u * GIB, 100 * GIB)))).collect();
        l.feed().boxes = Some(vec![Container { disk: Some((GIB, 100 * GIB)), volumes, ..boxed("running", None) }]);
        l.pass(900);
        l.firing()
    };
    let key = "container_space:1000001:data";
    assert!(volume(&mut l, &[("data", None), ("logs", Some(5))]).is_empty(), "an older module does not tell it");
    assert_eq!(volume(&mut l, &[("data", Some(95)), ("logs", Some(5))]), [key]);
    assert_eq!(l.engine.firing().next().unwrap().title, "Volume data of container db is almost full");
    assert_eq!(volume(&mut l, &[("data", None)]), [key], "stopped, it is not measured");
    l.feed().boxes = None;
    l.pass(900);
    assert_eq!(l.firing(), [key]);
    assert!(volume(&mut l, &[]).is_empty(), "it does not have it any more");
}

#[test]
fn nodes() {
    let mut l = Lab::new(vec![]);
    let peer = |id, up, maintenance| Peer { id, name: format!("n{id}"), address: "a:1".into(), maintenance, up };
    l.obs.cluster = Reading::Ok(Cluster { id: 1, quorum: true, consensus: Default::default(), nodes: vec![peer(1, true, false), peer(2, false, false), peer(3, false, true)], ..Default::default() });
    l.pass(300);
    assert_eq!(l.firing(), ["node:2"], "one in maintenance is expected to go away");
}

#[test]
fn a_majority_that_does_not_save() {
    let mut l = Lab::new(vec![]);
    let say = |l: &mut Lab, quorum, saves: Option<bool>, secs| {
        l.obs.cluster = Reading::Ok(Cluster { id: 1, quorum, consensus: Consensus { disk_ms: saves.map(|_| 100), saves }, ..Default::default() });
        l.pass(secs);
        (l.firing().len(), render(&l.engine, Some(&l.obs), l.obs.at))
    };
    assert_eq!(say(&mut l, true, Some(false), 30).0, 0, "one change that is late is no news");
    let (firing, page) = say(&mut l, true, Some(false), 60);
    assert!(firing == 1 && page.contains("oxhive_cluster_saves 0") && page.contains("oxhive_cluster_disk_seconds 0.1"), "{page}");
    assert_eq!(l.firing(), ["cluster:saves"]);
    assert_eq!(say(&mut l, false, Some(true), 300).0, 1, "without a majority it is not known");
    assert_eq!(say(&mut l, true, Some(true), 90).0, 0);
    let (firing, page) = say(&mut l, true, None, 300);
    assert!(firing == 0 && !page.contains("cluster_saves"), "an older module does not tell it");
}

#[test]
fn a_cluster_that_stands_no_more_failures() {
    let mut l = Lab::new(vec![]);
    // (id, in maintenance, answers)
    let pass = |l: &mut Lab, now, all, nodes: &[(u64, bool, bool)], secs| {
        let peers: Vec<_> = nodes.iter().map(|(id, maintenance, _)| Peer { id: *id, name: format!("n{id}"), address: "a:1".into(), maintenance: *maintenance, up: true }).collect();
        let missing = nodes.iter().filter(|n| !n.2).map(|n| format!("n{}", n.0)).collect();
        l.obs.cluster = Reading::Ok(Cluster { id: 1, quorum: true, failures_tolerated: now, failures_tolerated_with_all: all, missing, nodes: peers, ..Default::default() });
        l.pass(secs);
        l.firing()
    };
    let (well, off, planned) = ([(2, false, true), (3, false, true)], [(2, false, true), (3, false, false)], [(2, false, true), (3, true, false)]);
    let margin = ["cluster_margin:nodes"];
    assert!(pass(&mut l, 1, Some(1), &well, 300).is_empty());
    assert!(pass(&mut l, 0, Some(1), &off, 30).is_empty(), "a node that restarts is no news");
    assert_eq!(pass(&mut l, 0, Some(1), &off, 60), margin);
    assert!(pass(&mut l, 1, Some(1), &well, 90).is_empty());
    // An update, one by one.
    for _ in 0..4 {
        assert!(pass(&mut l, 0, Some(1), &planned, 1200).is_empty());
        assert!(pass(&mut l, 0, Some(1), &[(2, true, false), (3, false, true)], 1200).is_empty());
    }
    assert_eq!(pass(&mut l, 0, Some(1), &planned, 2000), margin, "one that stays off is told");
    assert!(pass(&mut l, 1, Some(1), &[(2, false, true), (3, true, true)], 90).is_empty(), "in maintenance, and it answers");
    assert!(pass(&mut l, 1, Some(2), &off, 300).is_empty(), "of five, one more may fail");
    assert!(pass(&mut l, 0, Some(0), &off, 300).is_empty(), "two nodes never stand any");
    assert!(pass(&mut l, 0, None, &well, 300).is_empty(), "an older module does not tell it");
}

/// It is told while the machines are still safe, also when every change is saved in time.
#[test]
fn a_disk_that_is_too_slow_for_the_cluster() {
    let mut l = Lab::new(vec![]);
    let pass = |l: &mut Lab, disk_ms: Option<u64>, secs| {
        l.obs.cluster = Reading::Ok(Cluster { id: 1, quorum: true, consensus: Consensus { disk_ms, saves: Some(true) }, ..Default::default() });
        l.pass(secs);
        l.firing()
    };
    assert!(pass(&mut l, Some(249), 300).is_empty());
    assert!(pass(&mut l, Some(400), 30).is_empty(), "a slow moment is no news");
    assert_eq!(pass(&mut l, Some(400), 60), ["cluster_disk:disk"]);
    assert_eq!(pass(&mut l, Some(5), 60), ["cluster_disk:disk"], "it may come back");
    assert!(pass(&mut l, Some(5), 330).is_empty());
}

#[test]
fn disabled_rules() {
    let mut l = Lab::with(vec![vm("running"), Vm { id: 101, ..vm("running") }], true, "[rules]\ndisabled=['vm_stopped:100','backup']");
    l.feed().vms.iter_mut().for_each(|v| v.status = "stopped".into());
    l.pass(90);
    assert_eq!(l.firing(), ["vm_stopped:101"]);
}

#[test]
fn a_receiver_that_is_down_gets_everything_in_order_or_it_is_admitted() {
    let mut l = Lab::new(vec![vm("running")]);
    let mut now = l.obs.at;
    let down = || Err(Failure { text: "down".into(), refused: false });
    for i in 0..300 {
        l.status(if i % 2 == 0 { "stopped" } else { "running" });
        l.pass(90);
        now = l.obs.at;
        if let Some(item) = l.engine.next("ops", now) {
            l.engine.delivered("ops", &item.message.id, down(), now, 0.5);
        }
    }
    let (stats, queued) = l.engine.delivery("ops");
    assert!(queued <= 200 && stats.dropped > 0 && stats.error.as_deref() == Some("down"), "{queued} {}", stats.dropped);
    l.obs.at += 7200;
    let states: Vec<_> = l.mail().concat().into_iter().map(|e| e.1).collect();
    assert!(states.windows(2).all(|w| w[0] != w[1]), "start and end alternate");
    // One that refuses is not insisted on for days, and does not block the rest.
    l.engine.test("ops", now).unwrap();
    let mut tries = 0;
    while let Some(i) = l.engine.next("ops", now) {
        l.engine.delivered("ops", &i.message.id, Err(Failure { text: "code 400".into(), refused: true }), now, 0.0);
        now += 7000;
        tries += 1;
    }
    assert!(tries <= 8, "{tries}");
}

#[test]
fn failed_tasks_are_counted_once() {
    let mut l = Lab::new(vec![]);
    let task = |id, ok| Task { id, started: START + id, ok };
    l.feed().tasks = vec![task(1, Some(false)), task(2, None)];
    let mut l2 = Lab { engine: Engine::new(Config::default(), false), obs: l.obs.clone() };
    l2.pass(15);
    assert_eq!(l2.engine.tasks(), (0, 0), "what was there before does not count");
    l2.feed().tasks = vec![task(3, Some(true)), task(2, Some(false)), task(1, Some(false))];
    l2.pass(60);
    assert_eq!(l2.engine.tasks(), (1, 1));
    l2.restart(100);
    assert_eq!(l2.engine.tasks(), (1, 1));
}

#[test]
fn the_page_follows_the_format() {
    let mut l = Lab::new(vec![Vm { name: "a\"b\\c\nd".into(), started: Some(7), cpu_percent: 25.0, ..vm("running") }, Vm { id: 101, ..vm("unknown") }]);
    let at = l.obs.at;
    l.feed().backups.as_mut().unwrap().vms.insert(100, VmBackups { good: 2, damaged: 0, last_good: Some(at - 50), last_ok: true });
    l.obs.supervisor = Reading::Ok(vec![Module { name: "vm".into(), state: "running".into(), healthy: Some(true), restarts: 3, failures: 0, silent_since: None, waits_for_drive: false, last_exit: None }]);
    let page = render(&l.engine, Some(&l.obs), at);
    for line in [
        r#"oxhive_vm_info{vm="100",name="a\"b\\c\nd"} 1"#,
        r#"oxhive_vm_state{vm="100",state="running"} 1"#,
        r#"oxhive_vm_state{vm="101",state="other"} 1"#,
        r#"oxhive_vm_cpu_usage_ratio{vm="100"} 0.25"#,
        r#"oxhive_vm_backup_last_good_age_seconds{vm="100"} 50"#,
        r#"oxhive_vm_backup_last_ok{vm="100"} 1"#,
        r#"oxhive_vm_backups{vm="101"} 0"#,
        r#"oxhive_module_restarts_total{module="vm"} 3"#,
        "oxhive_node_memory_total_bytes 8589934592",
        "# TYPE oxhive_module_restarts_total counter",
    ] {
        assert!(page.lines().any(|l| l == line), "{line} is missing in\n{page}");
    }
    // Every family is declared once, before its samples, and none is split.
    let mut seen = std::collections::HashSet::new();
    let mut current = String::new();
    for line in page.lines() {
        if let Some(rest) = line.strip_prefix("# TYPE ") {
            current = rest.split(' ').next().unwrap().into();
            assert!(seen.insert(current.clone()), "{current} twice");
        } else if !line.starts_with('#') {
            assert_eq!(line.split(['{', ' ']).next().unwrap(), current);
            assert!(line.rsplit(' ').next().unwrap().parse::<f64>().unwrap().is_finite());
        }
    }
    assert!(!page.contains("T0KEN") && page.ends_with('\n'));
}

#[test]
fn the_view_hides_the_address_of_the_webhook() {
    let l = Lab::new(vec![vm("running")]);
    let v = l.engine.view(Some(START), &l.obs.sources(), Some(false), START).to_string();
    assert!(v.contains("example.com") && !v.contains("T0KEN"));
}

#[test]
fn an_audit_log_that_cannot_be_written_is_an_alert() {
    let mut l = Lab::new(vec![vm("running")]);
    assert!(!render(&l.engine, Some(&l.obs), l.obs.at).contains("oxhive_audit"), "an older oxhive-vm does not say");
    l.feed().audit = Some(Audit { records: 12, check: (1 << 48) - 1, failing: false, away: None });
    l.pass(120);
    assert!(l.firing().is_empty());
    let page = render(&l.engine, Some(&l.obs), l.obs.at);
    assert!(page.contains("oxhive_audit_records 12\n") && page.contains("oxhive_audit_check 281474976710655\n"), "every digit counts");
    l.feed().audit.as_mut().unwrap().failing = true;
    l.pass(90);
    assert_eq!(l.firing(), ["audit:log"]);
    *l.feed().audit.as_mut().unwrap() = Audit { away: Some(START), ..Audit::default() };
    l.pass(180);
    assert_eq!(l.firing(), ["audit:away"]);
    l.feed().audit.as_mut().unwrap().away = None;
    l.pass(120);
    assert!(l.firing().is_empty());
}

#[test]
fn a_rule_that_did_nothing_is_told_once_until_it_does() {
    let mut l = Lab::new(vec![]);
    let said = |detail: &str| Some(vec![Notice { subject: "0a1b".into(), title: "The rule Office did not do everything".into(), detail: detail.into(), critical: false }]);
    l.feed().actions = said("mail (100): the guest did not shut down");
    l.pass(60);
    assert_eq!(l.mail(), [[ev("scheduled:0a1b", "started")]]);
    // Without news it is still so, and another reason is not another alert.
    for same in [None, said("mail (100): it is paused")] {
        l.feed().actions = same;
        l.pass(3600);
        assert_eq!((l.firing(), l.mail().len()), (vec!["scheduled:0a1b".into()], 0));
    }
    l.feed().actions = Some(vec![]);
    l.pass(120);
    assert_eq!((l.firing(), l.mail()), (vec![], vec![vec![ev("scheduled:0a1b", "ended")]]));
}

#[test]
fn the_battery_of_the_node_is_told_at_once() {
    let mut l = Lab::new(vec![]);
    let n = |subject: &str, critical| Notice { subject: subject.into(), title: "The node is on battery".into(), detail: "It goes off in 5 minutes.".into(), critical };
    l.feed().ups = Some(vec![n("battery", true), n("replace", false)]);
    l.pass(15);
    assert_eq!(l.firing(), ["ups:battery", "ups:replace"]);
    assert_eq!(l.engine.firing().map(|a| a.critical).collect::<Vec<_>>(), [true, false]);
    l.feed().ups = Some(vec![]);
    l.pass(120);
    assert!(l.firing().is_empty());
}

#[test]
fn the_certificate_of_the_page_is_told() {
    let mut l = Lab::new(vec![]);
    l.feed().certificate = Some(vec![Notice { subject: "web".into(), title: "The certificate of the page".into(), detail: "Renew it.".into(), critical: false }]);
    l.pass(120);
    assert_eq!((l.firing(), l.mail()), (vec!["page_certificate:web".into()], vec![vec![ev("page_certificate:web", "started")]]));
    // A node that does not serve HTTPS says nothing.
    l.feed().certificate = None;
    l.pass(3600);
    assert_eq!(l.firing(), ["page_certificate:web"]);
    l.feed().certificate = Some(vec![]);
    l.pass(600);
    assert!(l.firing().is_empty());
}

#[test]
fn a_clock_that_nobody_keeps_is_told_once_it_lasts() {
    let mut l = Lab::new(vec![]);
    let wrong = || Some(vec![Notice { subject: "time".into(), title: "Nothing keeps the clock in time".into(), detail: "Not in time yet.".into(), critical: false }]);
    // As a node that has just started, until its server answers.
    l.feed().clock = wrong();
    l.pass(1200);
    l.feed().clock = Some(vec![]);
    l.pass(600);
    assert!(l.firing().is_empty() && l.mail().is_empty());
    l.feed().clock = wrong();
    l.pass(2400);
    assert_eq!((l.firing(), l.mail()), (vec!["clock:time".into()], vec![vec![ev("clock:time", "started")]]));
}

#[test]
fn protected_machines_without_locks_are_told_until_there_are() {
    let mut l = Lab::new(vec![]);
    l.feed().locks = Some(vec![Notice { subject: "nas".into(), title: "Protected machines without locks".into(), detail: "Of web.".into(), critical: false }]);
    l.pass(120);
    assert_eq!((l.firing(), l.mail()), (vec!["locks:nas".into()], vec![vec![ev("locks:nas", "started")]]));
    // An older server does not say it.
    l.feed().locks = None;
    l.pass(3600);
    assert_eq!((l.firing(), l.mail().len()), (vec!["locks:nas".into()], 0));
    l.feed().locks = Some(vec![]);
    l.pass(600);
    assert_eq!((l.firing(), l.mail()), (vec![], vec![vec![ev("locks:nas", "ended")]]));
}

#[test]
fn a_qemu_that_loses_data_is_told_once_until_its_machines_start_again() {
    let mut l = Lab::new(vec![]);
    let of = |names: &str| Some(vec![Notice { subject: "writes".into(), title: "Machines can lose data".into(), detail: format!("Of {names}."), critical: false }]);
    l.feed().qemu = of("web and db");
    l.pass(120);
    assert_eq!((l.firing(), l.mail()), (vec!["qemu:writes".into()], vec![vec![ev("qemu:writes", "started")]]));
    // An older server does not say it, and one less is still the same alert.
    for same in [None, of("db")] {
        l.feed().qemu = same;
        l.pass(3600);
        assert_eq!((l.firing(), l.mail().len()), (vec!["qemu:writes".into()], 0));
    }
    // The server has started again and has not asked them yet.
    l.feed().qemu = Some(vec![]);
    l.pass(60);
    l.feed().qemu = of("db");
    l.pass(60);
    assert_eq!((l.firing(), l.mail().len()), (vec!["qemu:writes".into()], 0));
    l.feed().qemu = Some(vec![]);
    l.pass(600);
    assert_eq!((l.firing(), l.mail()), (vec![], vec![vec![ev("qemu:writes", "ended")]]));
}

#[test]
fn whoever_is_without_a_machine_that_came_is_told_at_once() {
    let mut l = Lab::new(vec![]);
    l.feed().access = Some(vec![Notice { subject: "100".into(), title: "Somebody may be without machine web".into(), detail: "It was of ana.".into(), critical: false }]);
    // With what else happens in the first half a minute.
    l.pass(45);
    assert_eq!((l.firing(), l.mail()), (vec!["access_lost:100".into()], vec![vec![ev("access_lost:100", "started")]]));
    // A server of the version before says nothing of it.
    l.feed().access = None;
    l.pass(3600);
    assert_eq!((l.firing(), l.mail().len()), (vec!["access_lost:100".into()], 0));
    l.feed().access = Some(vec![]);
    l.pass(120);
    assert_eq!((l.firing(), l.mail()), (vec![], vec![vec![ev("access_lost:100", "ended")]]));
}

#[test]
fn a_drive_is_told_about_only_when_it_is_known() {
    let mut l = Lab::new(vec![]);
    let drive = |health: &str| Some(vec![Drive { id: "A1".into(), name: "sda".into(), model: Some("ACME".into()), health: health.into(), why: vec!["1 sector cannot be read".into()], locations: vec![None], ..Drive::default() }]);
    for quiet in ["good", "unknown", "something new"] {
        l.feed().drives = drive(quiet);
        l.pass(7200);
        assert!(l.firing().is_empty(), "{quiet}");
    }
    l.feed().drives = drive("worn");
    l.pass(120);
    assert_eq!(l.firing(), ["drive_worn:A1"]);
    assert_eq!(l.mail(), [[ev("drive_worn:A1", "started")]]);
    // Silent, or without anybody to read it, it has not got better.
    for lost in [drive("unknown"), None] {
        l.feed().drives = lost;
        l.pass(7200);
        assert_eq!(l.firing(), ["drive_worn:A1"]);
        assert!(l.mail().is_empty());
    }
    l.feed().drives = drive("failing");
    l.pass(60);
    assert!(l.firing().contains(&"drive_failing:A1".into()), "worse is told again");
    let a = l.engine.firing().find(|a| a.key == "drive_failing:A1").unwrap();
    assert!(a.critical && a.detail.contains("the machines") && a.detail.contains("replace"), "{}", a.detail);
    // Replaced by another one.
    l.feed().drives = Some(vec![]);
    l.pass(7200);
    assert!(l.firing().is_empty());
}

#[test]
fn what_the_cluster_knows_of_a_machine() {
    let mut l = Lab::new(vec![vm("running")]);
    l.feed().vms[0].copy_changed = true;
    l.feed().vms[0].no_access = Some("the cluster has nothing written about it".into());
    l.feed().shelf_full = Some(0.79);
    l.pass(120);
    assert_eq!(l.firing(), ["copy_changed:100", "machine_access:100"]);
    l.feed().shelf_full = Some(0.8);
    l.feed().vms[0].access_unread = true;
    l.pass(60);
    assert!(l.engine.firing().any(|f| f.title.contains("waits for the cluster")));
    l.feed().vms[0].access_unread = false;
    l.feed().vms[0].no_access = None;
    l.pass(180);
    assert_eq!(l.firing(), ["cluster_room:access", "copy_changed:100"]);
    l.feed().vms[0].copy_changed = false;
    l.feed().vms[0].copy_behind = Some("the store does not answer".into());
    l.pass(60);
    let told = l.engine.firing().find(|a| a.key == "copy_changed:100").unwrap();
    assert!(told.critical && told.title.contains("as it was before") && told.detail.contains("the store does not answer"), "{}: {}", told.title, told.detail);
    l.feed().vms[0].copy_behind = None;
    l.pass(180);
    assert_eq!(l.firing(), ["cluster_room:access"]);
}

#[test]
fn a_machine_out_of_its_groups_is_told_until_somebody_decides() {
    let mut l = Lab::new(vec![vm("running")]);
    l.pass(120);
    assert!(l.firing().is_empty());
    l.feed().vms[0].left_groups = Some(LeftGroups { from: "hive2".into(), groups: vec!["db".into(), "web".into()], why: None });
    l.pass(120);
    assert_eq!(l.firing(), ["groups:100"]);
    let detail = l.engine.firing().next().unwrap().detail.clone();
    assert!(detail.contains("came from hive2") && detail.contains("groups db, web"), "{detail}");
    l.feed().vms[0].left_groups = None;
    l.pass(60);
    assert!(l.firing().is_empty());
    // One that was restored came from no node.
    l.feed().vms[0].left_groups = Some(LeftGroups { from: String::new(), groups: vec!["db".into()], why: Some("only its backup says so".into()) });
    l.pass(120);
    let detail = l.engine.firing().next().unwrap().detail.clone();
    assert!(detail.starts_with("It was restored (only its backup says so) and is no longer in the group db,"), "{detail}");
}
