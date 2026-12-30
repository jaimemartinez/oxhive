//! Reactions: what is heard, what is decided with a clock that is given, and what is done.

use super::*;
use super::super::events::{HOUR, Heard, MOST_OF_ALL, MOST_OF_ONE, OLD, Past, Plan as Todo, Seat, TOGETHER, decide};
use super::super::react::SEEN;
use crate::audit::actions::LOGIN;
use crate::tasks::now;
use std::path::Path;

fn then(what: Deed) -> Then {
    Then { what, on: None, destination: (what == Deed::Tell).then(|| "team".into()), reason: false }
}

fn seat(n: u32) -> Seat {
    Seat { uid: format!("u{n}"), id: n, name: format!("m{n}") }
}

fn heard(rule: &str, vm: u32, at: u64) -> Heard {
    Heard { rule: rule.into(), what: Happening::Backup, how: How::Failed, at, began: at, noted: at, vm: Some(seat(vm)), why: None, seen_by: None }
}

const T: u64 = 1_800_000_000;

#[test]
fn it_acts_a_few_times_and_then_pauses_itself() {
    let (start, tell) = (then(Deed::Start), then(Deed::Tell));
    let mut past = BTreeMap::new();
    let go = |past: &mut BTreeMap<String, Past>, all: Vec<Heard>, now: u64| decide(all, |h| Some(if h.rule == "start" { &start } else { &tell }), past, now);
    let halts = |p: &[Todo]| p.iter().filter(|p| matches!(p, Todo::Halt(..))).count();
    for n in 0..MOST_OF_ONE as u64 {
        assert!(matches!(go(&mut past, vec![heard("start", 1, T + n)], T + n).0[..], [Todo::Act(_)]));
    }
    // Another machine is another count, up to the one of all together.
    let (plans, left) = go(&mut past, vec![heard("start", 2, T + 5), heard("start", 1, T + 5), heard("start", 3, T + 5)], T + 5);
    assert!(matches!(plans[..], [Todo::Act(_), Todo::Halt(..)]) && left.is_empty(), "{plans:?}");
    // An hour later it could again.
    assert!(matches!(go(&mut past, vec![heard("start", 1, T + 2 + HOUR)], T + 2 + HOUR).0[..], [Todo::Act(_)]));
    let many: Vec<Heard> = (0..MOST_OF_ALL as u32 + 5).map(|n| heard("start", 100 + n, T)).collect();
    let (plans, _) = go(&mut BTreeMap::new(), many, T);
    assert_eq!((plans.len(), halts(&plans)), (MOST_OF_ALL + 1, 1));

    // One thing at a time with each machine.
    let (plans, left) = go(&mut BTreeMap::new(), vec![heard("start", 1, T), heard("start", 1, T + 1)], T + 1);
    assert_eq!((plans.len(), left.len()), (1, 1));

    // Late, nothing is done to a machine, and a message still goes.
    let mut past = BTreeMap::new();
    assert!(matches!(go(&mut past, vec![heard("start", 1, T)], T + OLD + 1).0[..], [Todo::TooOld(_)]));
    assert!(matches!(go(&mut past, vec![heard("tell", 1, T)], T + OLD * 100).0[..], [Todo::Tell(..)]));

    // What comes at once is one message, which counts as one.
    let all: Vec<Heard> = (0..40).map(|n| heard("tell", n, T + n as u64 % 10)).collect();
    let mut past = BTreeMap::from([("tell".to_string(), Past { lost: 7, ..Default::default() })]);
    let (plans, left) = go(&mut past, all, T + 10);
    assert_eq!((plans.len(), left.len()), (0, 40));
    let (plans, left) = go(&mut past, left, T + TOGETHER);
    assert!(matches!(&plans[..], [Todo::Tell(all, 7)] if all.len() == 40) && left.is_empty(), "{plans:?}");
    assert_eq!((past["tell"].acts.len(), past["tell"].lost), (1, 0));
    // A clock that goes back does not leave it waiting for ever.
    assert_eq!(go(&mut past, vec![heard("tell", 1, T)], T - 9000).0.len(), 1);
    // What nobody wants any more is not kept.
    assert_eq!(decide(vec![heard("gone", 1, T)], |_| None, &mut past, T), (vec![], vec![]));
}

/// The names that the code gives to its tasks.
fn names(dir: &Path, out: &mut Vec<(String, String)>) {
    for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
        if f.is_dir() {
            if f.file_name().unwrap() != "tests" { names(&f, out); }
            continue;
        }
        if f.extension().is_none_or(|x| x != "rs") || ["tests.rs", "api_docs.rs"].iter().any(|n| f.file_name().unwrap() == *n) { continue }
        let text = std::fs::read_to_string(&f).unwrap();
        let text = text.split("#[cfg(test)]\nmod tests").next().unwrap().replace("crate::tasks::SNAPSHOT", &format!("{:?}", crate::tasks::SNAPSHOT));
        let mut at = 0;
        while let Some((i, call)) = ["app.run(", "a.run(", "tasks.spawn(", "tasks.spawn_by("].iter().filter_map(|c| text[at..].find(c).map(|i| (at + i, *c))).min() {
            at = i + call.len();
            let given = |t: &str| -> Vec<String> { t.split('"').skip(1).step_by(2).map(str::to_string).collect() };
            let end = [", None", ", Some(", ", vm", ", b.id", ", \"oxhive\""].iter().filter_map(|e| text[at..].find(e)).min().unwrap_or(0);
            let mut found = given(&text[at..at + end]);
            if found.is_empty() {
                // It was written a little before.
                let before = &text[..i];
                let from = ["let action = ", "let (action, "].iter().filter_map(|l| before.rfind(l)).max().unwrap_or(0);
                found = given(before[from..].split(';').next().unwrap());
            }
            let place = format!("{}:{}", f.file_name().unwrap().to_string_lossy(), text[..i].matches('\n').count() + 1);
            if found.is_empty() { out.push((place, String::new())) } else { out.extend(found.into_iter().map(|n| (place.clone(), n))) }
        }
    }
}

/// Tasks that no rule can wait for, and the files where the name is given from outside. A new one has to be put here or in the table.
const LEFT_OUT: &str = include_str!("left_out.txt");

#[test]
fn every_task_is_an_event_or_is_left_out_on_purpose() {
    let mut all = vec![];
    names(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
    assert!(all.len() > 80, "they were not found");
    let left: BTreeSet<&str> = LEFT_OUT.lines().collect();
    let odd: BTreeSet<String> = all.iter().filter(|(place, n)| {
        let known = Happening::of_task(&n.replace("{}", "x").replace("{name}", "x")).is_some();
        known == (left.contains(n.as_str()) || left.contains(place.split(':').next().unwrap()) && n.is_empty())
    }).map(|(p, n)| format!("{n}   ({p})")).collect();
    assert!(odd.is_empty(), "neither in the table of events nor in left_out.txt, or in both:\n{}", odd.into_iter().collect::<Vec<_>>().join("\n"));
    assert_eq!(Happening::of_task("copy to the other site all the time"), None);
}

impl Place {
    /// Of ana, who may use the power of both machines.
    async fn to_react() -> Self {
        let p = Self::new().await;
        p.auth.update_user("ana", operator(&[100, 101]), false, None).unwrap();
        // As `listen` does, and saying when it is noted.
        let (m, heard) = (p.m().clone(), p.heard.clone());
        p.tasks.tell(move |t, made| {
            m.hear_task(t, made);
            if t.ended.is_some() { heard.lock().unwrap().insert(t.id); }
        });
        p
    }

    fn reaction(&self, id: &str, on: Target, event: &str, how: &str, then: Then) {
        self.rule(id, on, when(json!({ "kind": "event", "event": event, "how": how })), 0);
        self.edit(id, |r| r.then = Some(then));
    }

    fn one(&self, id: u32) -> Option<One> {
        Some(One { uid: self.uid(id), id, name: "as it was".into() })
    }

    /// Somebody does it, and it ends.
    async fn does(&self, name: &str, vm: u32, good: bool) {
        let id = self.tasks.spawn(name, Some(vm), "eve", async move { if good { Ok(()) } else { Err(Error::conflict("secret/path does not answer")) } });
        self.hears(&[id]).await;
    }

    async fn hears(&self, ids: &[u64]) {
        while !ids.iter().all(|id| self.heard.lock().unwrap().contains(id)) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    async fn reacts(&self, later: u64) -> usize {
        let all = self.m().react(&self.tasks, &no(), now() + later).await.unwrap();
        let n = all.len();
        for t in all { t.await.unwrap(); }
        self.told().await;
        n
    }

    fn past(&self, id: &str) -> Past {
        self.m().actions_seen().unwrap().past.get(id).cloned().unwrap_or_default()
    }

    fn end(&self, id: &str) -> (bool, String) {
        self.past(id).times.last().and_then(|t| t.end.clone()).map(|e| (e.ok, e.words)).expect("it did something")
    }

    fn waits(&self) -> usize {
        self.m().actions_seen().unwrap().waiting.len()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_happens_to_a_machine_starts_another_and_goes_no_further() {
    let p = Place::to_react().await;
    p.reaction("up", p.target(&[100]), "shut_down", "ok", Then { on: p.one(101), ..then(Deed::Start) });
    // What the other does by the rule starts nothing.
    p.reaction("next", Target::All, "started", "ok", then(Deed::Snapshot));
    p.does("shut down", 101, true).await;
    p.does("shut down", 100, false).await;
    p.does("change initial configuration", 100, true).await;
    assert_eq!(p.waits(), 0, "none of those");
    p.does("force stop", 100, true).await;
    assert_eq!((p.waits(), p.reacts(0).await), (1, 1));
    assert!(p.runs(101) && !p.runs(100), "{:?}", p.end("up"));
    assert_eq!(p.end("up"), (true, "other (101) was started".into()));
    assert_eq!((p.task().by, p.waits()), (Some(By::Reaction), 0));
    assert!(p.log().contains("rule.start") && p.log().contains("the up"));
    assert_eq!(p.reacts(0).await, 0, "done once");

    // Already on: there is nothing to do, and that is fine.
    p.does("shut down", 100, true).await;
    p.reacts(0).await;
    assert!(p.end("up").0 && p.end("up").1.starts_with("Nothing to do"));
    // A person used it later than what happened: that wins.
    p.m().stop(101).await.unwrap();
    p.does("shut down", 100, true).await;
    p.m().note_hand_at(101, now() + 5);
    p.reacts(0).await;
    assert!(p.end("up").0 && !p.runs(101));

    // One that a schedule caused may cause one, and that is all.
    let caused = [By::Schedule, By::Reaction].map(|by| p.tasks.spawn_by(Some(by), "start", Some(100), "oxhive", async { Ok(()) }));
    p.hears(&caused).await;
    assert_eq!(p.waits(), 1);
}

/// Of a stopped one or of one that runs, and one or several at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_is_a_copy_also_while_its_machine_runs() {
    let p = Place::to_react().await;
    p.auth.update_user("ana", operator(&[100, 101, 102, 103]), false, None).unwrap();
    for name in ["x-1", "x-2"] { p.machine(name).await; }
    p.reaction("copied", p.target(&[100]), "copied", "ok", then(Deed::Tell));
    p.reaction("failed", p.target(&[100]), "copied", "failed", then(Deed::Tell));
    p.reaction("made", Target::All, "created", "ok", then(Deed::Snapshot));
    let after = async |name: &str, new: Value| {
        let good = !new.is_null();
        let id = p.tasks.spawn(name, Some(100), "eve", async move {
            if !good { return Err(Error::conflict("it did not go well")) }
            crate::audit::note("new", new);
            Ok(())
        });
        p.hears(&[id]).await;
        let all = p.m().change_seen(|s| std::mem::take(&mut s.waiting)).unwrap();
        let mut of: Vec<(String, u32)> = all.into_iter().map(|h| (h.rule, h.vm.unwrap().id)).collect();
        of.sort();
        of
    };
    let is = |all: &[(&str, u32)]| all.iter().map(|(r, id)| (r.to_string(), *id)).collect::<Vec<_>>();
    assert_eq!(after("copy to x", json!(102)).await, is(&[("copied", 100), ("made", 102)]));
    assert_eq!(after("copy as it is now to x", json!(102)).await, is(&[("copied", 100), ("made", 102)]));
    // Once for each new machine.
    assert_eq!(after("copy as it is now to x", json!([102, 103])).await, is(&[("copied", 100), ("copied", 100), ("made", 102), ("made", 103)]));
    assert_eq!(after("copy as it is now to x", Value::Null).await, is(&[("failed", 100)]));
    assert_eq!(after("separate its copies", json!(102)).await, is(&[]));
}

/// Nobody wants it done four times, nor the rule paused for it.
#[tokio::test(flavor = "multi_thread")]
async fn four_copies_at_once_are_one_time_for_what_is_done_to_a_machine() {
    let p = Place::to_react().await;
    p.reaction("keep", p.target(&[100]), "copied", "ok", then(Deed::Snapshot));
    p.reaction("tell", p.target(&[100]), "copied", "ok", then(Deed::Tell));
    let id = p.tasks.spawn("copy as it is now to x", Some(100), "eve", async {
        crate::audit::note("new", json!([102, 103, 104, 105]));
        Ok(())
    });
    p.hears(&[id]).await;
    let waiting = p.m().actions_seen().unwrap().waiting;
    let of = |rule: &str| waiting.iter().filter(|h| h.rule == rule).count();
    assert_eq!((of("keep"), of("tell")), (1, 4));
    for _ in 0..4 { p.reacts(0).await; }
    assert_eq!((p.m().snapshots(100).await.unwrap().len(), p.end("keep").0), (1, true), "{:?}", p.end("keep"));
    assert!(!p.m().action_rules().unwrap()["keep"].paused && p.past("keep").halted.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn going_round_in_circles_ends_with_the_rule_paused() {
    let p = Place::to_react().await;
    p.reaction("again", p.target(&[100]), "shut_down", "ok", then(Deed::Restart));
    for _ in 0..=MOST_OF_ONE {
        p.does("shut down", 100, true).await;
        p.reacts(0).await;
    }
    assert!(p.m().action_rules().unwrap()["again"].paused);
    assert!(p.m().action_notices()[0]["detail"].as_str().unwrap().contains("paused itself"));
    assert!(p.log().contains("rule.halt"));
    p.does("shut down", 100, true).await;
    assert_eq!((p.waits(), p.reacts(0).await), (0, 0));
    // Not with a token, and then it begins to count again.
    assert!(p.asker("ana", false, |a| p.m().pause_action("again", false, a)).is_err());
    p.asker("ana", true, |a| p.m().pause_action("again", false, a)).unwrap();
    assert!(p.m().action_notices().is_empty());
    p.does("shut down", 100, true).await;
    assert_eq!(p.reacts(0).await, 1);
    // Paused while it waits: it is not done afterwards either.
    p.does("shut down", 100, true).await;
    p.asker("ana", true, |a| p.m().pause_action("again", true, a)).unwrap();
    p.asker("ana", true, |a| p.m().pause_action("again", false, a)).unwrap();
    assert_eq!((p.waits(), p.reacts(0).await), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_works_with_what_its_owner_may_do_and_see_when_it_happens() {
    let p = Place::to_react().await;
    let give = |ids: &[u32], off: bool| p.auth.update_user("ana", operator(ids), off, None).unwrap();
    p.reaction("up", p.target(&[100]), "shut_down", "ok", Then { on: p.one(101), ..then(Deed::Start) });
    let after = async |ids: &[u32], off: bool| {
        give(&[100, 101], false);
        p.does("shut down", 100, true).await;
        give(ids, off);
        p.reacts(0).await
    };
    assert_eq!(after(&[101], false).await, 0, "she may not know any more what happens to 100");
    assert_eq!(after(&[100, 101], true).await, 0, "disabled");
    assert_eq!(after(&[100], false).await, 1);
    assert!(!p.end("up").0 && p.end("up").1.contains("may not start or stop it any more") && !p.runs(101));
    assert!(p.log().contains("rule.left"));

    // It is deleted: whoever could see it when it began is told, and nobody else.
    give(&[100, 101], false);
    p.reaction("gone", Target::All, "deleted", "ok", then(Deed::Tell));
    p.auth.create_user("bob", "only for these tests", operator(&[100])).unwrap();
    p.reaction("blind", Target::All, "deleted", "ok", then(Deed::Tell));
    p.edit("blind", |r| r.owner = Some("bob".into()));
    let m = p.m().clone();
    let id = p.tasks.spawn("delete", Some(101), "eve", async move { m.delete(101).await });
    p.hears(&[id]).await;
    p.reacts(TOGETHER).await;
    assert_eq!((p.past("gone").times.len(), p.past("blind").times.len()), (1, 0));
    // The rule that touched it says that it is not here.
    p.does("shut down", 100, true).await;
    p.reacts(0).await;
    assert!(p.end("up").1.contains(AWAY), "{:?}", p.end("up"));

    // Somebody new with her name does not get them.
    p.does("shut down", 100, true).await;
    p.auth.delete_user("ana").unwrap();
    p.auth.create_user("ana", "only for these tests", operator(&[100])).unwrap();
    assert_eq!(p.reacts(0).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_taken_is_not_repeated_and_what_waited_is_done_after_a_failure() {
    let p = Place::to_react().await;
    p.reaction("up", p.target(&[100]), "shut_down", "ok", Then { on: p.one(101), ..then(Deed::Start) });
    p.does("shut down", 100, true).await;
    // The node fails before taking it.
    let other = Lab::open(&p.lab.1);
    other.use_people(&p.auth);
    assert_eq!(other.actions_seen().unwrap().waiting.len(), 1);
    // And after taking it, before acting.
    let mut seen: Value = serde_json::from_slice(&std::fs::read(p.lab.1.join(SEEN)).unwrap()).unwrap();
    seen["past"]["up"] = json!({ "times": [{ "no": 1, "at": 5, "words": "x", "vm": null, "touches": p.uid(101) }] });
    seen["waiting"] = json!([]);
    std::fs::write(p.lab.1.join(SEEN), seen.to_string()).unwrap();
    other.tell_lost_reactions(&p.tasks).await.unwrap();
    assert!(!p.end("up").0 && p.end("up").1.contains("in the middle") && p.log().contains("rule.missed"));
    assert_eq!(p.reacts(0).await, 0);

    // A file that cannot be read stops the reactions, not the hours, and stays as it is.
    std::fs::write(p.lab.1.join(SEEN), "{").unwrap();
    p.does("shut down", 100, true).await;
    p.m().look_and_react(&p.tasks, &no()).await;
    assert!(p.m().action_notices().iter().any(|n| n["subject"] == "events"));
    assert_eq!(std::fs::read_to_string(p.lab.1.join(SEEN)).unwrap(), "{");
    p.rule("hour", p.target(&[101]), every("start", "10:00"), on("09:00"));
    p.act(on("10:00")).await;
    assert!(p.runs(101));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_takes_five_snapshots_and_deletes_none() {
    let p = Place::to_react().await;
    p.reaction("before", p.target(&[100]), "shut_down", "failed", then(Deed::Snapshot));
    let noted = now();
    let one = async || {
        p.does("shut down", 100, false).await;
        // Its limit in an hour is another thing.
        p.m().change_actions(|_, _| Ok(())).unwrap();
        let mut seen: Value = serde_json::from_slice(&std::fs::read(p.lab.1.join(SEEN)).unwrap()).unwrap();
        if seen["past"]["before"].is_object() { seen["past"]["before"]["acts"] = json!([]); }
        // All of them in the same second, which is in the name.
        seen["waiting"][0]["noted"] = json!(noted);
        std::fs::write(p.lab.1.join(SEEN), seen.to_string()).unwrap();
        p.reacts(0).await;
    };
    for _ in 0..5 { one().await; }
    let names: BTreeSet<String> = p.m().snapshots(100).await.unwrap().into_iter().map(|s| s.name).collect();
    assert_eq!((names.len(), p.end("before").0), (5, true), "{names:?} {:?}", p.end("before"));
    assert!(names.iter().any(|n| n.ends_with("-befo")) && names.iter().any(|n| n.ends_with("-befo-5")), "{names:?}");
    one().await;
    assert_eq!(p.m().snapshots(100).await.unwrap().len(), 5);
    assert!(p.past("before").halted.unwrap().contains("5 snapshots") && p.m().action_rules().unwrap()["before"].paused);
}

/// A module of alerts that only writes down what it is told.
async fn listener(p: &Place, reply: u16) -> Arc<Mutex<Vec<(String, Value)>>> {
    use axum::{Json, Router, extract::Path, http::{HeaderMap, StatusCode}, routing::post};
    let got = Arc::new(Mutex::new(vec![]));
    let keep = got.clone();
    let app = Router::new().route("/v1/notices/{to}", post(async move |Path(to): Path<String>, h: HeaderMap, Json(v): Json<Value>| {
        assert_eq!(h["authorization"], "Bearer only-notices");
        keep.lock().unwrap().push((to, v));
        StatusCode::from_u16(reply).unwrap()
    }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = p.lab.1.join("watch");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("api.addr"), l.local_addr().unwrap().to_string()).unwrap();
    std::fs::write(dir.join("notice.token"), "only-notices").unwrap();
    tokio::spawn(async move { axum::serve(l, app).await });
    got
}

#[tokio::test(flavor = "multi_thread")]
async fn an_automatic_backup_is_one_when_it_was_read() {
    let p = Place::to_react().await;
    p.reaction("tell", Target::All, "backup", "ok", then(Deed::Tell));
    p.does("automatic backup", 101, true).await;
    assert_eq!(p.reacts(TOGETHER).await, 0);
    p.does("check backup", 101, true).await;
    assert_eq!(p.reacts(TOGETHER).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_says_what_happened_to_the_one_that_was_chosen() {
    let p = Place::to_react().await;
    p.reaction("tell", Target::All, "backup", "failed", then(Deed::Tell));
    p.reaction("why", p.target(&[101]), "backup", "failed", Then { reason: true, ..then(Deed::Tell) });
    p.does("back up", 101, false).await;
    // Nobody let everybody use it.
    p.reacts(TOGETHER).await;
    assert!(!p.end("tell").0 && p.end("tell").1.contains("may not use that destination"), "{:?}", p.end("tell"));
    p.m().share_destination("team", true).unwrap();
    // The module is not there.
    p.does("back up", 101, false).await;
    assert_eq!(p.reacts(0).await, 0, "the others of these seconds go with it");
    p.reacts(TOGETHER).await;
    assert!(!p.end("tell").0 && p.end("tell").1.contains("not running"));
    assert!(p.m().action_notices().iter().any(|n| n["subject"] == "tell"));

    let got = listener(&p, 204).await;
    p.edit("why", |r| r.paused = false);
    p.does("back up", 100, false).await;
    p.does("automatic backup", 101, false).await;
    p.reacts(TOGETHER).await;
    assert_eq!((p.end("tell"), p.m().action_notices().len()), ((true, "team was told".into()), 0));
    let all = got.lock().unwrap().clone();
    let of = |title: &str| all.iter().find(|(to, v)| to == "team" && v["title"].as_str().unwrap().starts_with(title)).unwrap_or_else(|| panic!("{title}: {all:?}")).1.clone();
    let (tell, why) = (of("the tell: a backup of"), of("the why: a backup of other (101) fails"));
    assert_eq!(tell["text"].as_str().unwrap().lines().count(), 2, "{tell}");
    assert!(tell["title"].as_str().unwrap().ends_with("and 1 more") && !tell["text"].as_str().unwrap().contains("secret/path"), "{tell}");
    assert!(why["text"].as_str().unwrap().contains("secret/path"), "it asks for it");
    assert!(!std::fs::read_to_string(p.lab.1.join(SEEN)).unwrap().contains("secret/path"), "nothing waits any more");
    assert!(p.log().contains("rule.tell"));

    // A module of an earlier version tells nobody instead of everybody.
    listener(&p, 404).await;
    p.does("back up", 100, false).await;
    p.reacts(TOGETHER).await;
    assert!(!p.end("tell").0 && p.end("tell").1.contains("earlier version"));

    // A thousand at once: those that fit are told, and how many more there were.
    let got = listener(&p, 204).await;
    p.asker("ana", true, |a| p.m().remove_action("why", a)).unwrap();
    p.asker("ana", true, |a| p.m().pause_action("tell", false, a)).unwrap();
    let all: Vec<_> = (0..1000).map(|_| p.tasks.spawn("back up", Some(100), "eve", async { Err::<(), _>(Error::conflict("no")) })).collect();
    p.hears(&all).await;
    p.reacts(TOGETHER).await;
    let said = got.lock().unwrap().clone();
    assert!(said.len() == 1 && said[0].1["title"].as_str().unwrap().ends_with("and 999 more") && said[0].1["text"].as_str().unwrap().contains("And 980 more"), "{said:?}");
}

#[tokio::test]
async fn an_alert_counts_when_it_begins_and_when_it_ends() {
    let p = Place::to_react().await;
    p.reaction("down", Target::All, "vm_stopped", "begins", Then { on: p.one(101), ..then(Deed::Start) });
    p.reaction("full", Target::All, "disk_space", "begins", then(Deed::Tell));
    p.reaction("space", Target::All, "disk_space", "ends", then(Deed::Tell));
    p.auth.create_user("root2", "only for these tests", Access { role: Role::Administrator, vms: None }).unwrap();
    ["full", "space"].iter().for_each(|r| p.edit(r, |r| r.owner = Some("root2".into())));
    let rules = p.m().action_rules().unwrap();
    let alert = |key: &str, since: u64, quiet: bool| json!({ "key": key, "since": since, "detail": "x", "silenced_until": if quiet { json!(9) } else { json!(null) } });
    let say = |alerts: Vec<Value>, now: u64| {
        p.m().hear_alerts(&rules, &json!({ "alerts": alerts, "ended": [] }), now).unwrap();
        p.m().actions_seen().unwrap().waiting.iter().map(|h| (h.rule.clone(), h.at)).collect::<Vec<_>>()
    };
    let old = || alert("vm_stopped:100", T - 50, false);
    assert_eq!(say(vec![old()], T), [], "it was already there");
    assert_eq!(say(vec![old(), alert("disk_space:data", T - 300, false), alert("cluster:x", T, false)], T + 10), [("full".into(), T)]);
    assert_eq!(say(vec![old(), alert("disk_space:data", T - 300, false)], T + 20).len(), 1);
    assert_eq!(say(vec![old()], T + 30).len(), 2, "it ends");
    // The same one again, a machine of nobody, and one that somebody silenced.
    let now = say(vec![alert("vm_stopped:100", T + 35, false), alert("vm_stopped:777", T, false), alert("disk_space:b", T, true)], T + 40);
    assert_eq!(now[2..], [("down".to_string(), T + 35)]);
    assert_eq!(say(vec![], T + 50).len(), 3, "the end of a silenced one is silent too");

    // Ended for its memory: there is no alert that it stopped, but it did. While it is the same alert it is not said again.
    p.reaction("short", Target::All, "vm_memory", "begins", then(Deed::Tell));
    let rules = p.m().action_rules().unwrap();
    let say = |alerts: Vec<Value>, now: u64| {
        p.m().hear_alerts(&rules, &json!({ "alerts": alerts, "ended": [] }), now).unwrap();
        p.m().actions_seen().unwrap().waiting.iter().skip(3).map(|h| (h.rule.clone(), h.at)).collect::<Vec<_>>()
    };
    let both = [("down".to_string(), T + 55), ("short".to_string(), T + 55)];
    let mut heard = say(vec![alert("vm_memory:100", T + 55, false)], T + 60);
    heard.sort();
    assert_eq!(heard, both);
    assert_eq!(say(vec![alert("vm_memory:100", T + 55, false)], T + 70).len(), 2);
    assert_eq!(say(vec![], T + 80).len(), 2, "that somebody has seen it is not an event");
}

/// The alert that a machine stopped by itself comes from what the tasks say, and after a power cut that is what the drive kept.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_power_cut_no_rule_starts_what_a_person_had_stopped() {
    let p = Place::to_react().await;
    p.reaction("up", p.target(&[100]), "vm_stopped", "begins", then(Deed::Start));
    let file = p.lab.1.join("tasks.jsonl");
    // Another boot. As `oxhive-watch` does, which had seen it run: it is off, and either somebody asked for it or there is an alert.
    let boots = async || {
        crate::tasks::drive::loses_power(&file);
        let (tasks, m) = (Arc::new(Tasks::load(file.clone())), Lab::open(&p.lab.1));
        m.use_people(&p.auth);
        let (rules, soon) = (m.action_rules().unwrap(), now() + 5);
        let hears = |alerts: Value, now: u64| m.hear_alerts(&rules, &json!({ "alerts": alerts, "ended": [] }), now).unwrap();
        hears(json!([]), now());
        if !crate::watch::stop_asked(100, &tasks.list(), now()) {
            hears(json!([{ "key": "vm_stopped:100", "since": soon, "detail": "x", "silenced_until": null }]), soon);
        }
        for t in m.react(&tasks, &no(), soon).await.unwrap() { t.await.unwrap(); }
        while tasks.list().iter().any(|t| t.ended.is_none()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let on = m.entry(100).unwrap().runtime().is_some();
        if on { m.stop(100).await.unwrap(); }
        on
    };
    p.does("start", 100, true).await;
    assert!(boots().await, "nobody had stopped it, and that is what the rule is for");
    // It was accepted, and the power went before it ended.
    p.m().note_hand(100);
    p.tasks.spawn("force stop", Some(100), "eve", std::future::pending::<Result<()>>());
    assert!(!boots().await);
    p.does("start", 100, true).await;
    // It ended, and something else was written later.
    p.m().note_hand(100);
    p.does("force stop", 100, true).await;
    p.does("back up", 100, true).await;
    assert!(!boots().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_audit_log_only_sends_messages() {
    let p = Place::to_react().await;
    p.auth.create_user("root2", "only for these tests", Access { role: Role::Administrator, vms: None }).unwrap();
    for (id, event) in [("door", "sign_in_failed"), ("keys", "access_changed"), ("hers", "sign_in_failed")] {
        p.reaction(id, Target::All, event, "happens", then(Deed::Tell));
        if id != "hers" { p.edit(id, |r| r.owner = Some("root2".into())); }
    }
    let audit = &p.tasks.audit;
    let fails = async || audit.event(Draft::new(LOGIN, Actor::Nobody { claims: None }), Outcome::Failed).await;
    let rules = async || p.m().actions_seen().unwrap().waiting.into_iter().map(|h| h.rule).collect::<Vec<_>>();
    fails().await;
    p.m().look_around(audit, now()).await.unwrap();
    assert!(rules().await.is_empty(), "from before");
    fails().await;
    audit.event(Draft::new(LOGIN, Actor::User { user: "ana".into() }), Outcome::Ok).await;
    // It is not known yet how it ends, and what comes after it waits.
    let open = audit.begin(Draft::new("user.create", Actor::System), false).await;
    fails().await;
    p.m().look_around(audit, now()).await.unwrap();
    assert_eq!(rules().await, ["door", "hers"]);
    open.finish(Outcome::Ok, None, None, Default::default()).await;
    p.m().look_around(audit, now()).await.unwrap();
    p.m().look_around(audit, now()).await.unwrap();
    assert_eq!(rules().await, ["door", "hers", "keys", "door", "hers"]);
    // She may not read the audit log, so nothing is said to her either.
    p.reacts(TOGETHER).await;
    assert_eq!((p.past("door").times.len(), p.past("hers").times.len()), (1, 0));
}

#[tokio::test]
async fn a_rule_that_should_not_be_is_refused() {
    let p = Place::to_react().await;
    p.auth.create_user("root2", "only for these tests", Access { role: Role::Administrator, vms: None }).unwrap();
    let new = |on: Value, event: &str, how: &str, then: Value| serde_json::from_value::<NewAction>(json!({ "name": "r", "on": on, "when": { "kind": "event", "event": event, "how": how }, "zone": "UTC", "then": then })).unwrap();
    let ask = |who: &str, n: NewAction| p.asker(who, true, |a| p.m().add_action(&n, a)).map_err(|e| (e.status.as_u16(), e.message));
    let (all, one) = (|| json!({ "all": true }), || json!({ "machines": [100] }));
    let start = |id: Value| json!({ "what": "start", "machine": id });
    assert!(ask("ana", new(one(), "shut_down", "ok", start(json!(101)))).is_ok());
    assert!(ask("root2", new(all(), "sign_in_failed", "happens", json!({ "what": "tell", "destination": "team" }))).is_ok());
    assert!(ask("ana", new(all(), "started", "failed", json!({ "what": "snapshot" }))).is_ok());
    for (who, n, status, why) in [
        ("ana", new(one(), "vm_memory", "ends", start(json!(101))), 400, ""),
        // Whoever fails to sign in must not be able to touch a machine.
        ("root2", new(all(), "sign_in_failed", "happens", start(json!(100))), 400, "only send a message"),
        ("root2", new(all(), "access_changed", "happens", json!({ "what": "restart", "machine": 100 })), 400, "only send a message"),
        ("ana", new(all(), "sign_in_failed", "happens", json!({ "what": "tell", "destination": "team" })), 403, "may not see"),
        ("ana", new(all(), "disk_space", "begins", start(json!(100))), 403, "may not see"),
        ("ana", new(one(), "started", "ok", json!({ "what": "tell", "destination": "team" })), 403, "administrator"),
        ("ana", new(one(), "started", "begins", start(json!(null))), 400, "in that way"),
        ("ana", new(one(), "deleted", "ok", start(json!(null))), 400, "not here any more"),
        ("root2", new(all(), "disk_space", "begins", start(json!(null))), 400, "choose the one"),
        ("root2", new(one(), "disk_space", "begins", start(json!(100))), 400, "none to choose"),
        ("ana", new(json!({ "machines": [777] }), "started", "ok", start(json!(100))), 404, "does not exist"),
        ("root2", new(json!({ "machines": [1_000_001] }), "vm_stopped", "begins", start(json!(100))), 400, "is a container"),
        ("root2", new(one(), "shut_down", "ok", start(json!(1_000_001))), 400, "is a container"),
        ("ana", new(one(), "started", "ok", json!({ "what": "tell" })), 400, "destination"),
        ("ana", new(json!({ "machines": [100], "all": true }), "started", "ok", start(json!(100))), 400, "Choose"),
    ] {
        let r = ask(who, n).unwrap_err();
        assert!(r.0 == status && r.1.contains(why), "{who} {r:?} instead of {why}");
    }
    p.auth.update_user("ana", operator(&[100]), false, None).unwrap();
    assert_eq!(ask("ana", new(one(), "shut_down", "ok", start(json!(101)))).unwrap_err().0, 404);
    // An hour with what is only of an event, and the other way round.
    let odd = |v: Value| { let mut n = json!({ "name": "r", "on": { "machines": [100] }, "zone": "UTC" }); n.as_object_mut().unwrap().extend(v.as_object().unwrap().clone()); serde_json::from_value(n).unwrap() };
    assert_eq!(ask("ana", odd(json!({ "when": { "kind": "event", "event": "started", "how": "ok" } }))).unwrap_err().0, 400);
    assert_eq!(ask("ana", odd(json!({ "when": { "kind": "every", "act": "start", "days": [1], "at": "10:00" }, "then": { "what": "start" } }))).unwrap_err().0, 400);

    // Before saving it says how many times it would have acted.
    p.does("shut down", 100, true).await;
    p.does("shut down", 100, true).await;
    p.does("shut down", 101, true).await;
    let seen = p.asker("ana", true, |a| p.m().preview_action(&new(all(), "shut_down", "ok", json!({ "what": "restart" })), None, a, &p.tasks)).unwrap();
    assert_eq!((&seen["would"], &seen["words"], seen["machines"].as_array().unwrap().len()), (&json!(2), &json!("When a machine is shut down, restart it"), 1), "{seen}");
}

/// Its reason comes from the task, which is written whole for the administrator.
#[tokio::test(flavor = "multi_thread")]
async fn the_reason_names_a_folder_of_the_node_only_to_whoever_sees_all_of_it() {
    let p = Place::to_react().await;
    p.auth.create_user("root", "only for these tests", Access { role: Role::Administrator, vms: None }).unwrap();
    p.m().share_destination("team", true).unwrap();
    let got = listener(&p, 204).await;
    for id in ["few", "all"] {
        p.reaction(id, p.target(&[101]), "backup", "failed", Then { reason: true, ..then(Deed::Tell) });
    }
    p.edit("all", |r| r.owner = Some("root".into()));
    let place = p.lab.1.join("backups").display().to_string();
    let why = format!("cannot use {place}/chunks/ab: Permission denied");
    let id = p.tasks.spawn("back up", Some(101), "eve", async move { Err::<(), _>(Error::conflict(why)) });
    p.hears(&[id]).await;
    p.reacts(TOGETHER).await;
    let all = got.lock().unwrap().clone();
    let text = |rule: &str| all.iter().find(|(_, v)| v["title"].as_str().unwrap().starts_with(rule)).unwrap_or_else(|| panic!("{rule}: {all:?}")).1["text"].as_str().unwrap().to_string();
    assert!(text("the all:").contains(&place), "{all:?}");
    let few = text("the few:");
    assert!(few.contains("cannot use a folder of the node: Permission denied") && !few.contains(p.lab.1.to_str().unwrap()), "{few}");
}
