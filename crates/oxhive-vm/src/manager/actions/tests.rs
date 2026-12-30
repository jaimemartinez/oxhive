//! The clock is given, so nothing here waits for an hour. The guests have nothing to boot: they never
//! obey, and one that obeys is told to end from outside.

use super::super::backup::{Busy, Job as Work};
use super::super::backup::tests::Lab;
use super::*;
use crate::tasks::{State as TaskState, Task};
use crate::users::{Access, Role};
use jiff::Timestamp;

mod end;
mod react;

fn at(s: &str) -> u64 {
    s.parse::<Timestamp>().unwrap().as_second() as u64
}

fn when(v: Value) -> When {
    serde_json::from_value(v).unwrap()
}

fn office() -> When {
    when(json!({ "kind": "between", "days": [1, 2, 3, 4, 5], "from": "08:00", "to": "20:00" }))
}

fn every(act: &str, hour: &str) -> When {
    when(json!({ "kind": "every", "act": act, "days": [1, 2, 3, 4, 5, 6, 7], "at": hour }))
}

fn once(act: &str, date: &str, hour: &str) -> When {
    when(json!({ "kind": "once", "act": act, "date": date, "at": hour }))
}

/// A Friday.
const FRIDAY: &str = "2027-01-08";

fn on(hour: &str) -> u64 {
    at(&format!("{FRIDAY}T{hour}:00Z"))
}

struct Place {
    lab: Lab,
    auth: Arc<Auth>,
    tasks: Arc<Tasks>,
    /// The tasks whose end the reactions have already taken in.
    heard: Arc<Mutex<BTreeSet<u64>>>,
}

impl Place {
    /// Machine 100, of ana, who may use its power, and 101, which is not hers.
    async fn new() -> Self {
        Self::with(false).await
    }

    /// Ana also has a company account.
    async fn of_the_company() -> Self {
        Self::with(true).await
    }

    async fn with(company: bool) -> Self {
        let lab = Lab::new().await;
        let mut auth = Arc::new(Auth::load(&lab.1).unwrap().0);
        auth.create_user("ana", "only for these tests", operator(&[100])).unwrap();
        if company {
            let file = crate::users::file(&lab.1);
            let mut users: crate::users::Users = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            users.get_mut("ana").unwrap().company = Some(crate::users::Company { issuer: "https://id.example.com".into(), subject: "7".into(), label: "Ana".into() });
            crate::users::save(&file, &users).unwrap();
            auth = Arc::new(Auth::load(&lab.1).unwrap().0);
        }
        lab.0.use_people(&auth);
        let _ = lab.0.actions.pace.set(Pace { wait: Duration::from_secs(10), patience: Duration::from_millis(600), look: Duration::from_millis(100) });
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        let p = Self { lab, auth, tasks, heard: Default::default() };
        p.machine("other").await;
        p
    }

    async fn machine(&self, name: &str) {
        let s = json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [] });
        self.m().create(None, serde_json::from_value(s).unwrap(), vec![]).await.unwrap();
    }

    fn m(&self) -> &Arc<Manager> {
        &self.lab.0
    }

    fn uid(&self, id: u32) -> String {
        self.m().entry(id).unwrap().vm().identity.unwrap()
    }

    fn target(&self, ids: &[u32]) -> Target {
        Target::Machines(ids.iter().map(|id| (self.uid(*id), Known { id: *id, name: "as it was".into() })).collect())
    }

    /// As if it had been made at `since`.
    fn rule(&self, id: &str, on: Target, when: When, since: u64) {
        let r = Rule { name: format!("the {id}"), owner: Some("ana".into()), on, when, zone: "UTC".into(), cut_minutes: None, paused: false, skip: None, then: None };
        self.m().change_actions(|rules, done| {
            rules.insert(id.into(), r);
            done.rules.insert(id.into(), Track { taken: since, ..Default::default() });
            Ok(())
        }).unwrap();
    }

    fn edit(&self, id: &str, f: impl FnOnce(&mut Rule)) {
        self.m().change_actions(|r, _| {
            f(r.get_mut(id).unwrap());
            Ok(())
        }).unwrap();
    }

    /// The machines that are touched at that moment and what is done to them, without doing it.
    fn take(&self, now: u64) -> Vec<(String, Act, Vec<u32>)> {
        let people = self.m().people_of(&self.m().action_rules().unwrap());
        let due = self.m().take_due(now, &people).unwrap();
        due.into_iter().map(|d| (d.id, d.act, d.jobs.iter().map(|j| j.e.vm().id).collect())).collect()
    }

    async fn act(&self, now: u64) {
        for t in self.m().act(&self.tasks, &no(), now).await.unwrap() {
            t.await.unwrap();
        }
        self.told().await;
    }

    /// The rule knows how it went a moment before the task has it written.
    async fn told(&self) {
        while self.tasks.list().iter().any(|t| t.ended.is_none()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn last(&self, id: &str) -> Last {
        self.m().actions_done().unwrap().rules[id].last.clone().unwrap()
    }

    fn runs(&self, id: u32) -> bool {
        self.m().entry(id).unwrap().runtime().is_some()
    }

    fn task(&self) -> Task {
        self.tasks.list()[0].clone()
    }

    fn asker<T>(&self, name: &str, here: bool, f: impl FnOnce(&Asker) -> T) -> T {
        let Standing::Has(rights) = self.auth.standing(name) else { panic!("{name} may do nothing") };
        f(&Asker { name, rights: &rights, here })
    }

    fn log(&self) -> String {
        let folder = std::fs::read_dir(self.lab.1.join("audit")).unwrap();
        folder.filter_map(|f| std::fs::read(f.unwrap().path()).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).collect()
    }
}

fn operator(ids: &[u32]) -> Access {
    Access { role: Role::Operator, vms: Some(ids.iter().copied().collect()) }
}

fn no() -> Emptying {
    Arc::new(|| Box::pin(async { false }))
}

#[test]
fn a_rule_gives_its_hours_and_its_words() {
    let z = Zone::named("Europe/Madrid").unwrap();
    let night = when(json!({ "kind": "between", "days": [5], "from": "22:00", "to": "06:00" }));
    assert_eq!(night.words(), "On every Friday at 22:00, off at 06:00 the next day");
    let first = night.next(&z, on("12:00")).unwrap();
    assert_eq!((first.act, first.at), (Start, on("21:00")));
    let then = night.next(&z, first.at).unwrap();
    assert_eq!((then.act, then.at), (Stop, at("2027-01-09T05:00:00Z")));
    assert_eq!(night.last(&z, then.at), Some(then));
    assert_eq!(office().words(), "On from Monday to Friday at 08:00, off at 20:00");
    assert_eq!(every("restart", "23:30").words(), "Restarts every day at 23:30");
    assert_eq!(once("start", "2026-12-26", "06:00").words(), "Starts once, on Saturday 26 December 2026 at 06:00");
    // The clock jumps over the whole of it: it is off, in both directions of looking.
    let gone = when(json!({ "kind": "between", "days": [7], "from": "02:05", "to": "02:55" }));
    let jump = at("2027-03-28T01:00:00Z");
    assert_eq!([gone.next(&z, jump - 1), gone.last(&z, jump)].map(|e| e.map(|e| (e.act, e.at))), [Some((Stop, jump)); 2]);
    for (from, to, good) in [("08:00", "08:00", false), ("08:00", "08:10", false), ("08:00", "07:50", false), ("08:00", "08:15", true), ("23:55", "00:10", true)] {
        assert_eq!(when(json!({ "kind": "between", "days": [1], "from": from, "to": to })).check().is_ok(), good, "{from} {to}");
    }
}

#[tokio::test]
async fn each_time_is_taken_once_and_what_was_missed_is_said() {
    let p = Place::new().await;
    p.rule("restart", p.target(&[100]), every("restart", "10:00"), on("09:00"));
    assert_eq!(p.take(on("09:59")), []);
    assert_eq!(p.take(on("10:09")), [("restart".into(), Restart, vec![100])], "a restart of the service in between");
    // The node failed after taking it: another server does not do it again, and says so.
    let other = Lab::open(&p.lab.1);
    other.use_people(&p.auth);
    assert!(other.take_due(on("10:10"), &other.people_of(&other.action_rules().unwrap())).unwrap().is_empty());
    other.tell_lost_actions(&p.tasks).await.unwrap();
    assert!(p.last("restart").why.unwrap().contains("in the middle of it"));
    assert!(p.m().action_notices()[0]["detail"].as_str().unwrap().contains("Friday 8 January 2027 at 10:00"));
    assert!(p.log().contains("rule.missed"));
    // The clock goes back an hour, and passes again by the same time.
    assert_eq!([p.take(on("09:10")), p.take(on("10:00")), p.take(on("10:05"))], [vec![], vec![], vec![]]);
    // The node is off for days: only said, once, for the last one.
    let later = on("10:11") + 3 * 86400;
    assert_eq!(p.take(later), [("restart".into(), Restart, vec![])]);
    let l = p.last("restart");
    assert!(l.at == later - 660 && l.why.unwrap().starts_with("missed"));
    assert_eq!(p.take(later + 60), []);
    // A clock that was years ahead does not leave it asleep until then.
    p.take(on("10:00") + 900 * 86400);
    assert_eq!(p.take(on("09:30")), []);
    assert_eq!(p.take(on("10:00")).len(), 1);
    // Once is once, and it stays there as something that is over.
    p.rule("one", p.target(&[100]), once("start", FRIDAY, "18:00"), on("12:00"));
    assert!(p.take(on("18:00")).contains(&("one".into(), Start, vec![100])));
    assert_eq!(p.take(on("18:01")), []);
}

#[tokio::test]
async fn between_two_hours_only_what_counts_now_is_done() {
    let p = Place::new().await;
    p.rule("office", p.target(&[100]), office(), at("2027-01-04T12:00:00Z"));
    // From Monday to Friday without the node: it starts, and nothing of the days in between.
    assert_eq!(p.take(on("11:00")), [("office".into(), Start, vec![100])]);
    assert_eq!(p.take(on("20:00")), [("office".into(), Stop, vec![100])]);
    // Its next one is left out, and only that one.
    p.edit("office", |r| r.skip = Some(at("2027-01-11T08:00:00Z")));
    assert_eq!(p.take(at("2027-01-11T08:00:10Z")), []);
    assert_eq!(p.take(at("2027-01-11T20:00:00Z")).len(), 1);
    assert_eq!(p.take(at("2027-01-12T08:00:00Z")).len(), 1);
    // Paused, it lets its times pass.
    p.edit("office", |r| r.paused = true);
    assert_eq!(p.take(at("2027-01-12T20:00:00Z")), []);
}

#[tokio::test]
async fn a_person_comes_first_and_two_rules_that_disagree_do_nothing() {
    let p = Place::new().await;
    p.rule("office", p.target(&[100]), office(), on("07:00"));
    // The node came back at 9 and somebody was faster than the rule.
    p.m().note_hand_at(100, on("08:59"));
    assert_eq!(p.take(on("09:00")), [("office".into(), Start, vec![])]);
    assert_eq!(p.take(on("20:00")), [("office".into(), Stop, vec![100])], "until the next time");
    // Noted while the clock was years ahead.
    p.m().note_hand_at(100, on("09:00") + 900 * 86400);
    assert_eq!(p.take(at("2027-01-11T08:00:00Z")), [("office".into(), Start, vec![])]);
    assert_eq!(p.take(at("2027-01-11T20:00:00Z")), [("office".into(), Stop, vec![100])]);

    let p = Place::new().await;
    p.rule("a", p.target(&[100]), every("start", "10:00"), on("09:00"));
    p.rule("b", p.target(&[100]), every("stop", "10:00"), on("09:00"));
    p.rule("c", p.target(&[100]), every("restart", "11:00"), on("09:00"));
    p.rule("d", p.target(&[100]), every("restart", "11:00"), on("09:00"));
    p.act(on("10:00")).await;
    assert!(["a", "b"].iter().all(|r| p.last(r).trouble[0].why.contains("another rule")));
    assert!(p.tasks.list().is_empty() && p.m().actions_done().unwrap().words.is_empty());
    let twice: Vec<u32> = p.take(on("11:00")).into_iter().flat_map(|d| d.2).collect();
    assert_eq!(twice, [100], "two that agree are one");
}

#[tokio::test]
async fn it_works_with_what_its_owner_may_do_when_the_time_comes() {
    let p = Place::new().await;
    let far = |n: u64| on("10:00") + n * 86400;
    p.rule("r", p.target(&[100, 101]), every("start", "10:00"), on("09:00"));
    assert_eq!(p.take(far(0))[0].2, [100], "the other one is not hers");
    p.auth.update_user("ana", operator(&[101]), false, None).unwrap();
    assert_eq!(p.take(far(1))[0].2, [101]);
    p.auth.update_user("ana", operator(&[100, 101]), true, None).unwrap();
    assert_eq!(p.take(far(2))[0].2, [0; 0]);
    assert!(p.last("r").why.unwrap().contains("disabled"));
    p.auth.update_user("ana", operator(&[100, 101]), false, None).unwrap();
    assert_eq!(p.take(far(3))[0].2, [100, 101]);
    // A viewer sees them, and that is not enough.
    p.auth.update_user("ana", Access { role: Role::Viewer, vms: Some([100].into()) }, false, None).unwrap();
    assert_eq!(p.take(far(4))[0].2, [0; 0]);

    // Somebody new with the same name does not get it.
    p.auth.delete_user("ana").unwrap();
    assert_eq!(p.m().action_rules().unwrap()["r"].owner, None);
    p.auth.create_user("ana", "only for these tests", operator(&[100, 101])).unwrap();
    assert_eq!(p.take(far(5))[0].2, [0; 0]);
    assert!(p.m().action_notices()[0]["detail"].as_str().unwrap().contains("not a user here any more"));
    assert!(p.asker("ana", true, |a| p.m().remove_action("r", a)).is_ok(), "but she may switch both off by hand");
    assert!(p.m().action_notices().is_empty());
}

#[tokio::test]
async fn a_tag_is_looked_at_when_the_time_comes() {
    let p = Place::new().await;
    p.rule("t", Target::Tag("office".into()), every("start", "10:00"), on("09:00"));
    assert_eq!(p.take(on("10:00"))[0].2, [0; 0]);
    for id in [100, 101] {
        let mut s = p.m().entry(id).unwrap().vm().settings;
        s.tags = vec!["office".into()];
        p.m().update(id, s, false).await.unwrap();
    }
    assert_eq!(p.take(on("10:00") + 86400)[0].2, [100]);
    // Whoever made it may only look now. It is not as if nobody had the tag.
    p.auth.update_user("ana", Access { role: Role::Viewer, vms: Some([100].into()) }, false, None).unwrap();
    assert_eq!(p.take(on("10:00") + 2 * 86400)[0].2, [0; 0]);
    assert!(p.last("t").why.unwrap().contains("may not start or stop any machine now"));
    assert!(p.m().action_notices()[0]["detail"].as_str().unwrap().contains("The user ana"));
    p.auth.update_user("ana", operator(&[100]), false, None).unwrap();
    assert_eq!(p.take(on("10:00") + 3 * 86400)[0].2, [100]);

    // She keeps another machine, and none of those with the tag.
    let mut s = p.m().entry(101).unwrap().vm().settings;
    s.tags = vec![];
    p.m().update(101, s, false).await.unwrap();
    p.auth.update_user("ana", operator(&[101]), false, None).unwrap();
    assert_eq!(p.take(on("10:00") + 4 * 86400)[0].2, [0; 0]);
    assert!(p.last("t").why.unwrap().contains("the machines with that tag any more"));
    assert!(p.m().action_notices()[0]["detail"].as_str().unwrap().contains("the machines with that tag any more"));
    // One that never reached any does not tell her that somebody else has it.
    p.rule("guess", Target::Tag("office".into()), every("start", "11:00"), on("09:00") + 4 * 86400);
    assert!(p.take(on("11:00") + 4 * 86400).iter().all(|d| d.2.is_empty()));
    assert!(p.m().action_notices().iter().all(|n| n["subject"] != "guess"));
}

#[tokio::test]
async fn after_a_power_cut_the_node_starts_what_the_rules_have_on() {
    let p = Place::new().await;
    p.auth.update_user("ana", operator(&[100, 101]), false, None).unwrap();
    p.rule("office", p.target(&[100, 101]), office(), at("2027-01-07T12:00:00Z"));
    let wanted = |t: &str| p.m().wanted_by_rules(at(t)).get(&p.uid(100)).copied();
    assert_eq!(wanted("2027-01-07T13:00:00Z"), None, "it has said nothing yet");
    // The node was already off when it had to switch it off.
    assert_eq!(wanted("2027-01-09T10:00:00Z"), Some((Stop, true)));
    p.take(on("20:00"));
    assert_eq!(wanted("2027-01-09T10:00:00Z"), Some((Stop, true)));
    p.m().note_hand_at(100, at("2027-01-09T09:00:00Z"));
    assert_eq!(wanted("2027-01-09T10:00:00Z"), None, "somebody started it on Saturday");
    assert_eq!(wanted("2027-01-11T10:00:00Z"), Some((Start, true)));
    p.edit("office", |r| r.paused = true);
    assert_eq!(wanted("2027-01-11T10:00:00Z"), None);
    p.m().change_actions(|r, done| {
        r.clear();
        done.hands.clear();
        Ok(())
    }).unwrap();

    // With the hour of now: 100 starts with the node and a rule had it off, and 101 is the opposite.
    let hour = |t: u64| Timestamp::from_second(t as i64).unwrap().strftime("%H:%M").to_string();
    let (from, to) = (hour(now() - 7200), hour(now() + 7200));
    let days: Vec<i8> = (1..=7).collect();
    p.rule("on", p.target(&[101]), when(json!({ "kind": "between", "days": days, "from": from, "to": to })), now() - 80000);
    p.rule("off", p.target(&[100]), every("stop", &hour(now() - 3600)), now() - 80000);
    p.take(now() - 3300);
    let m = Lab::open(&p.lab.1);
    m.use_people(&p.auth);
    assert_eq!(m.planned(), [100, 101]);
    m.start_waiting(&p.tasks, &[]).await;
    p.tasks.finished(p.task().id).await;
    let runs = |id| m.entry(id).unwrap().runtime().is_some();
    assert_eq!((runs(100), runs(101)), (false, true), "{:?}", p.tasks.list());
    m.stop(101).await.unwrap();
}

#[tokio::test]
async fn files_that_cannot_be_read_stop_everything_and_stay_as_they_are() {
    let p = Place::new().await;
    p.rule("r", p.target(&[100]), every("start", "10:00"), on("09:00"));
    p.rule("other", p.target(&[101]), every("start", "10:00"), on("09:00"));
    let good = [RULES, DONE].map(|f| std::fs::read_to_string(p.lab.1.join(f)).unwrap());
    for (file, bad) in [(RULES, "{"), (RULES, "[]"), (DONE, "[]"), (DONE, "")] {
        std::fs::write(p.lab.1.join(file), bad).unwrap();
        assert!(p.m().act(&p.tasks, &no(), on("10:00")).await.is_err(), "{file} {bad}");
        assert!(p.asker("ana", true, |a| p.m().pause_action("r", true, a)).is_err());
        assert!(p.asker("ana", true, |a| p.m().actions_view(a))["wrong"].as_str().unwrap().contains(file));
        assert_eq!(p.m().action_notices()[0]["subject"], "rules");
        p.m().note_hand(100);
        assert!(p.m().wanted_by_rules(on("10:00")).is_empty());
        assert_eq!(std::fs::read_to_string(p.lab.1.join(file)).unwrap(), bad);
        for (f, text) in [RULES, DONE].iter().zip(&good) {
            std::fs::write(p.lab.1.join(f), text).unwrap();
        }
    }
    // Neither do they get in the way of deleting a machine, nor of a user that they do not name.
    std::fs::write(p.lab.1.join(RULES), &good[0][..good[0].len() - 2]).unwrap();
    p.auth.create_user("bob", "only for these tests", operator(&[])).unwrap();
    p.auth.delete_user("bob").unwrap();
    assert!(p.auth.delete_user("ana").unwrap_err().message.contains("damaged"));
    p.m().delete(101).await.unwrap();
    // Without the file of what was done, only what comes from now on.
    std::fs::write(p.lab.1.join(RULES), &good[0]).unwrap();
    std::fs::remove_file(p.lab.1.join(DONE)).unwrap();
    assert_eq!(p.take(on("10:05")), []);
    assert_eq!(p.take(on("10:00") + 86400).len(), 2);
    // A machine that is deleted leaves its rules.
    p.m().delete(100).await.unwrap();
    assert_eq!(p.m().action_rules().unwrap()["r"].on, Target::Machines(BTreeMap::new()));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_starts_waits_and_leaves_running_what_does_not_obey() {
    let p = Place::new().await;
    let day = |n: u64, h: &str| on(h) + n * 86400;
    p.rule("office", p.target(&[100]), office(), on("07:00"));
    p.act(on("08:00")).await;
    assert!(p.runs(100) && p.last("office").done == 1 && p.last("office").trouble.is_empty(), "{:?}", p.last("office"));
    assert_eq!((p.task().action.as_str(), p.task().state), ("start", TaskState::Ok));
    assert!(p.log().contains("rule.start") && p.log().contains("the office"));

    // It has no system, so nobody shuts it down.
    p.act(on("20:00")).await;
    assert!(p.runs(100));
    assert!(p.last("office").trouble[0].why.contains("left running"), "{:?}", p.last("office"));
    assert_eq!((p.task().action.as_str(), p.task().state), ("shut down", TaskState::Error));
    assert_eq!(p.m().action_notices().len(), 1);
    p.asker("ana", true, |a| p.m().dismiss_action("office", a)).unwrap();
    assert!(p.m().action_notices().is_empty());

    // Already on, so there is nothing to do, and the notice of another time is another one.
    p.act(day(3, "08:00")).await;
    assert_eq!((p.last("office").done, p.last("office").left), (0, 1));

    // Somebody uses its power while it is being asked: the rule lets go, and does not cut anything.
    p.edit("office", |r| r.cut_minutes = Some(1));
    let (m, tasks) = (p.m().clone(), p.tasks.clone());
    let off = tokio::spawn(async move { for t in m.act(&tasks, &no(), day(3, "20:00")).await.unwrap() { t.await.unwrap(); } });
    while p.task().action != "shut down" || p.task().ended.is_some() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    p.m().note_hand_at(100, day(3, "20:01"));
    off.await.unwrap();
    p.told().await;
    assert!(p.runs(100) && p.task().message.unwrap().contains("Somebody decided"), "{:?}", p.task());

    // With the choice of cutting, and nobody against it.
    p.act(day(4, "20:00")).await;
    assert!(!p.runs(100) && p.task().message.unwrap().contains("power was cut"));
    assert!(p.last("office").trouble.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_busy_is_waited_for_and_what_cannot_be_done_is_said() {
    let p = Place::new().await;
    let day = |n: u64| on("10:00") + n * 86400;
    p.rule("up", p.target(&[100]), every("start", "10:00"), on("09:00"));
    let e = p.m().entry(100).unwrap();
    *e.busy.lock().unwrap() = Some(Busy::new(Work::Move));
    p.act(day(0)).await;
    assert!(!p.runs(100) && p.last("up").trouble[0].why.contains("busy for too long"), "{:?}", p.last("up"));
    let free = { let e = e.clone(); tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(250)).await; e.busy.lock().unwrap().take(); }) };
    p.act(day(1)).await;
    free.await.unwrap();
    assert!(p.runs(100) && p.m().action_notices().is_empty(), "{:?}", p.last("up"));

    // Paused by somebody: it is not touched.
    p.m().command(100, "stop").await.unwrap();
    for _ in 0..100 {
        p.m().refresh(&e).await;
        if e.runtime().is_some_and(|r| r.status == "paused") { break; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    p.rule("down", p.target(&[100]), every("stop", "10:00"), on("10:01") + 86400);
    p.edit("up", |r| r.paused = true);
    p.act(day(2)).await;
    assert!(p.last("down").trouble[0].why.contains("paused"), "{:?}", p.last("down"));
    p.m().stop(100).await.unwrap();

    // A node that is being emptied starts nothing.
    p.edit("down", |r| r.paused = true);
    p.edit("up", |r| r.paused = false);
    let empty: Emptying = Arc::new(|| Box::pin(async { true }));
    for t in p.m().act(&p.tasks, &empty, day(3)).await.unwrap() {
        t.await.unwrap();
    }
    assert!(!p.runs(100) && p.last("up").trouble[0].why.contains("maintenance"));
}

#[tokio::test]
async fn who_may_do_what_with_a_rule() {
    let p = Place::new().await;
    p.auth.create_user("bob", "only for these tests", operator(&[101])).unwrap();
    p.auth.create_user("eve", "only for these tests", operator(&[100, 101])).unwrap();
    let new = |machines: Value, more: Value| {
        let mut v = json!({ "name": " Office ", "on": { "machines": machines }, "when": { "kind": "every", "act": "stop", "days": [1], "at": "20:00" }, "zone": "UTC" });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value::<NewAction>(v).unwrap()
    };
    let m = p.m();
    let status = |r: Result<()>| r.map_or_else(|e| e.status.as_u16(), |_| 200);
    let id = p.asker("ana", true, |a| m.add_action(&new(json!([100]), json!({})), a)).unwrap();
    assert_eq!(m.action_rules().unwrap()[&id].name, "Office");
    // Neither with a token nor from another node, not even their own.
    assert_eq!(status(p.asker("ana", false, |a| m.add_action(&new(json!([100]), json!({})), a)).map(drop)), 403);
    assert_eq!(status(p.asker("ana", false, |a| m.set_action(&id, &new(json!([100]), json!({})), None, a).map(drop))), 403);
    // One that is not theirs does not exist for them.
    assert_eq!(status(p.asker("ana", true, |a| m.add_action(&new(json!([101]), json!({})), a)).map(drop)), 404);
    assert_eq!(status(p.asker("bob", true, |a| m.pause_action(&id, true, a))), 404);
    assert_eq!(p.asker("bob", true, |a| m.actions_view(a))["rules"], json!([]));
    assert_eq!(p.asker("bob", true, |a| m.actions_of(101, a)).unwrap()["next"], json!([]));
    for bad in [json!({ "name": "" }), json!({ "zone": "Mars/Olympus" }), json!({ "cut_minutes": 0 }), json!({ "cut_minutes": 121 }), json!({ "when": { "kind": "once", "act": "start", "date": "2020-01-01", "at": "10:00" } }), json!({ "cut_minutes": 5, "when": { "kind": "every", "act": "restart", "days": [1], "at": "10:00" } })] {
        assert_eq!(status(p.asker("ana", true, |a| m.add_action(&new(json!([100]), bad.clone()), a)).map(drop)), 400, "{bad}");
    }
    // Who may use the power of all its machines may stop it, also with a token; going on is as making it.
    assert_eq!(status(p.asker("eve", false, |a| m.pause_action(&id, true, a))), 200);
    assert_eq!(status(p.asker("eve", false, |a| m.pause_action(&id, false, a))), 403);
    assert_eq!(status(p.asker("eve", true, |a| m.pause_action(&id, false, a))), 200);
    assert_eq!(m.action_rules().unwrap()[&id].owner.as_deref(), Some("ana"), "stopping it is not making it theirs");
    // Changing it is.
    assert_eq!(status(p.asker("eve", true, |a| m.set_action(&id, &new(json!([100, 101]), json!({})), None, a).map(drop))), 200);
    assert_eq!(m.action_rules().unwrap()[&id].owner.as_deref(), Some("eve"));
    assert_eq!(status(p.asker("ana", true, |a| m.pause_action(&id, true, a))), 404, "it is over a machine that is not hers");
    let hers = p.asker("ana", true, |a| m.actions_of(100, a)).unwrap()["next"][0].clone();
    assert_eq!((&hers["act"], &hers["rule"]), (&json!("stop"), &json!(null)), "she sees the hour, and not whose rule it is");

    // What says something else at that minute is told before.
    let other = new(json!([100]), json!({ "when": { "kind": "between", "days": [1], "from": "20:00", "to": "22:00" } }));
    let seen = p.asker("ana", true, |a| m.preview_action(&other, None, a, &p.tasks)).unwrap();
    assert!(seen["against"][0]["text"].as_str().unwrap().starts_with("Monday") && seen["against"][0]["name"].is_null(), "{seen}");
    assert_eq!((seen["next"].as_array().unwrap().len(), &seen["machines"][0]["id"]), (10, &json!(100)));
    // Only the time that they saw is left out.
    let next = p.asker("eve", true, |a| m.actions_view(a))["rules"][0]["next"][0]["at"].as_u64().unwrap();
    assert_eq!(status(p.asker("eve", true, |a| m.skip_action(&id, Some(next + 1), a))), 409);
    assert_eq!(status(p.asker("eve", true, |a| m.skip_action(&id, Some(next), a))), 200);
    assert_eq!(p.asker("eve", true, |a| m.actions_view(a))["rules"][0]["next"][0]["skipped"], true);
    assert_eq!(status(p.asker("eve", false, |a| m.remove_action(&id, a))), 200);
    assert!(m.actions_done().unwrap().rules.is_empty());
}

/// A rule of ana over machine 100 as another node would send it, where she is `subject`.
fn parcel(p: &Place, subject: &str, id: &str, act: &str, since: u64) -> Parcel {
    let rule = json!({ "id": id, "name": "from far", "who": { "issuer": "https://id.example.com", "subject": subject }, "when": every(act, "10:00"), "zone": "UTC", "cut_minutes": null, "paused": false, "skip": null, "since": since, "word": null });
    serde_json::from_value(json!({ "vm": 100, "uid": p.uid(100), "rules": [rule], "hand": null, "take": true })).unwrap()
}

#[tokio::test]
async fn two_people_change_the_same_rule() {
    let p = Place::new().await;
    let m = p.m();
    let new = |more: Value| {
        let mut v = json!({ "name": "Office", "on": { "machines": [100] }, "when": { "kind": "every", "act": "stop", "days": [1], "at": "20:00" }, "zone": "UTC", "cut_minutes": null });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value::<NewAction>(v).unwrap()
    };
    p.auth.create_user("eve", "only for these tests", operator(&[100, 101])).unwrap();
    let shown = new(json!({}));
    let id = p.asker("eve", true, |a| m.add_action(&shown, a)).unwrap();
    let set = |n: NewAction, seen: &NewAction| p.asker("eve", true, |a| m.set_action(&id, &n, Some(seen), a)).unwrap();
    let Changed::Saved(j) = set(new(json!({ "on": { "machines": [100, 101] }, "cut_minutes": 5 })), &shown) else { panic!() };
    assert!(j.theirs.is_empty());
    // The other was shown it as it was, and wants another name and other days.
    let when = json!({ "kind": "every", "act": "stop", "days": [1, 2], "at": "20:00" });
    let Changed::Saved(j) = set(new(json!({ "name": "All", "when": when })), &shown) else { panic!() };
    assert_eq!(j.theirs.iter().map(|t| (t.field, t.of.clone())).collect::<Vec<_>>(), [("on", json!(101)), ("cut_minutes", Value::Null)]);
    let want = new(json!({ "name": "All", "when": when, "on": { "machines": [100, 101] }, "cut_minutes": 5 }));
    let now = p.asker("eve", true, |a| m.as_asked(&m.action_rules().unwrap()[&id], a));
    assert_eq!(now, want);
    // The days of both: nothing is saved, and what is needed to decide comes back.
    let Changed::Clash(j, both) = set(new(json!({ "name": "Mine", "when": { "kind": "every", "act": "stop", "days": [5], "at": "20:00" } })), &shown) else { panic!() };
    assert_eq!((j.clashes.iter().map(|c| c.field).collect::<Vec<_>>(), &both.0), (vec!["name", "when"], &now));
    assert_eq!(p.asker("eve", true, |a| m.as_asked(&m.action_rules().unwrap()[&id], a)), now);
    // What the page is shown is what is asked for, in the same words.
    let seen = p.asker("eve", true, |a| m.actions_view(a))["rules"][0].clone();
    assert_eq!((&seen["when"], seen["on"]["machines"].as_array().unwrap().len(), seen["revision"].is_string()), (&when, 2, true));
}

#[tokio::test]
async fn what_a_rule_said_on_the_way_is_done_once_at_the_other_node() {
    let p = Place::of_the_company().await;
    // It had not come yet at the source.
    assert_eq!(p.m().receive_actions(&parcel(&p, "7", "r", "start", on("09:00")), true).unwrap(), [None]);
    assert_eq!(p.m().receive_actions(&parcel(&p, "7", "r", "start", on("09:00")), true).unwrap(), [None], "asked again after a cut");
    assert_eq!(p.m().action_rules().unwrap().len(), 1);
    assert_eq!(p.m().action_rules().unwrap()["r"].owner.as_deref(), Some("ana"));
    // The same rule was here already for another machine, and it is past that hour.
    let day = |n: u64, h: &str| on(h) + n * 86400;
    let there = p.m().action_rules().unwrap()["r"].clone();
    p.m().change_actions(|r, d| {
        r.insert("r".into(), Rule { on: p.target(&[101]), ..there });
        d.rules.insert("r".into(), Track { taken: day(0, "10:00"), ..Default::default() });
        d.owed.push(follow::Owed { rule: "r".into(), uid: p.uid(100), at: day(0, "10:00"), act: Start });
        Ok(())
    }).unwrap();
    assert_eq!(p.take(day(0, "10:03")), [("r".into(), Start, vec![100])]);
    assert_eq!(p.take(day(0, "10:04")), []);
}

#[tokio::test]
async fn a_node_keeps_only_the_rules_that_it_can_answer_for() {
    let p = Place::of_the_company().await;
    let ask = |subject: &str, id: &str| p.m().receive_actions(&parcel(&p, subject, id, "stop", on("09:00")), true);
    assert!(ask("8", "r").unwrap()[0].as_ref().unwrap().contains("nobody"));
    assert_eq!(p.m().receive_actions(&parcel(&p, "7", "r", "stop", on("09:00")), false).unwrap_err().status.as_u16(), 409);
    let mut later = parcel(&p, "7", "r", "stop", on("09:00"));
    later = { let mut v = json!(later); v["rules"][0]["except"] = json!([]); serde_json::from_value(v).unwrap() };
    assert!(p.m().receive_actions(&later, true).unwrap()[0].as_ref().unwrap().contains("understand"));
    p.auth.update_user("ana", operator(&[101]), false, None).unwrap();
    assert!(ask("7", "r").unwrap()[0].as_ref().unwrap().contains("may not"));
    assert!(p.m().action_rules().unwrap().is_empty());
    // One with its number that says something else stays apart, and none is changed.
    p.auth.update_user("ana", operator(&[100]), false, None).unwrap();
    p.rule("r", p.target(&[101]), office(), on("09:00"));
    assert_eq!(ask("7", "r").unwrap(), [None]);
    let all = p.m().action_rules().unwrap();
    assert!(all.len() == 2 && all["r"].when == office(), "{all:?}");
    // Disabling them unties the company account from the one that has a password here.
    p.auth.update_user("ana", operator(&[100]), true, None).unwrap();
    assert!(ask("7", "x").unwrap()[0].is_some());
}

#[tokio::test]
async fn rules_of_a_later_version_are_kept_untouched_and_the_others_go_on() {
    let p = Place::new().await;
    p.rule("r", p.target(&[100]), every("start", "10:00"), on("09:00"));
    let file = p.lab.1.join(RULES);
    let raw = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
    let mut all = raw();
    let odd = ["when", "act", "field"];
    // The same rule against the one that is followed, so that it would be noticed if they counted.
    for id in odd {
        all[id] = all["r"].clone();
        all[id]["name"] = json!(format!("odd {id}"));
        all[id]["when"]["act"] = json!("stop");
    }
    all["when"]["when"] = json!({ "kind": "event", "event": "backup.failed", "of": ["x", 1.5, null] });
    all["act"]["when"]["act"] = json!("snapshot");
    all["field"]["except"] = json!(["2027-01-08"]);
    std::fs::write(&file, all.to_string()).unwrap();
    let first = all.clone();
    let kept = || { let now = raw(); odd.iter().all(|id| now[id] == first[id]) };

    assert_eq!(p.take(on("10:00")), [("r".into(), Start, vec![100])]);
    assert!(kept());
    let said = p.m().action_notices();
    assert!(odd.iter().all(|id| said.iter().any(|n| n["subject"] == *id && n["detail"].as_str().unwrap().contains("made by a later version"))), "{said:?}");
    assert_eq!(p.asker("ana", true, |a| p.m().actions_view(a))["strange"], json!([]), "only for who decides");
    assert_eq!(p.asker("admin", true, |a| p.m().actions_view(a))["strange"].as_array().unwrap().len(), 3);

    // As the page does it: another one is made, changed, paused and deleted.
    let new = |name: &str| serde_json::from_value::<NewAction>(json!({ "name": name, "on": { "machines": [100] }, "when": every("stop", "20:00"), "zone": "UTC" })).unwrap();
    let id = p.asker("ana", true, |a| p.m().add_action(&new("one"), a)).unwrap();
    assert!(kept());
    p.asker("ana", true, |a| p.m().set_action(&id, &new("two"), None, a)).unwrap();
    p.asker("ana", true, |a| p.m().pause_action("r", true, a)).unwrap();
    assert!(kept() && raw()[&id]["name"] == "two");
    p.asker("ana", true, |a| p.m().remove_action(&id, a)).unwrap();
    assert!(kept());

    // Only two things touch them: their owner is not a user any more, and somebody who decides deletes one.
    p.auth.delete_user("ana").unwrap();
    odd.iter().for_each(|id| all[id]["owner"] = Value::Null);
    let now = raw();
    assert!(odd.iter().all(|id| now[id] == all[id]), "{now}");
    p.asker("admin", true, |a| p.m().remove_action("act", a)).unwrap();
    assert!(raw()["act"].is_null() && raw()["when"] == all["when"]);
}
