//! The end of a machine that came from the catalogue.

use super::*;

const LAST: &str = "2020-01-02";

fn last(hour: &str) -> u64 {
    at(&format!("{LAST}T{hour}:00Z"))
}

fn end(date: &str) -> When {
    when(json!({ "kind": "end", "date": date, "at": "20:00", "project": "lab", "offer": "web", "space": "1.20 EUR" }))
}

impl Place {
    fn ends(&self, id: &str, vm: u32, date: &str, since: u64) {
        self.rule(id, self.target(&[vm]), end(date), since);
        self.edit(id, |r| r.owner = None);
    }

    fn told_of(&self, now: u64) -> Vec<Value> {
        self.m().end_notices(&self.m().action_rules().unwrap(), &self.m().actions_done().unwrap(), now)
    }
}

fn given(date: Day) -> Ending {
    Ending { date, at: "20:00".to_string().try_into().unwrap(), zone: "UTC".into(), project: "lab".into(), offer: "web".into(), space: None }
}

fn in_days(n: u32) -> Day {
    Zone::named("UTC").unwrap().day(now()).unwrap().plus(n).unwrap()
}

#[tokio::test]
async fn an_end_is_done_late_rather_than_never_and_nobody_else_has_a_say() {
    let p = Place::new().await;
    p.ends("end", 100, LAST, last("09:00"));
    // Another rule wants it on from the same minute, and somebody used its power a moment later.
    p.rule("on", p.target(&[100]), every("start", "20:00"), last("19:00"));
    assert_eq!(p.take(last("19:59")), []);
    p.m().note_hand_at(100, last("20:00") + 1);
    // Oxhive was not running for days.
    let done = p.take(last("20:00") + 3 * 86400);
    assert!(done.contains(&("end".into(), Stop, vec![100])), "{done:?}");
    assert!(done.contains(&("on".into(), Start, vec![])), "{done:?}");
    assert!(p.m().still_wanted(&p.uid(100), last("20:00")));
    assert_eq!(p.take(last("20:00") + 3 * 86400 + 1), [], "once");
}

#[tokio::test]
async fn one_that_has_ended_does_not_start_until_it_has_more_time() {
    let p = Place::new().await;
    p.ends("end", 100, LAST, last("09:00"));
    let m = p.m();
    assert!(m.require_time(&m.entry(101).unwrap().vm()).is_ok());
    for r in [m.start(100).await, m.start_anyway(100).await, m.snapshot_return(100, "before").await.map(drop)] {
        assert!(r.unwrap_err().message.contains("has ended"));
    }
    assert!(m.entry(100).unwrap().runtime().is_none());
    let view = m.end_of(100).unwrap();
    assert!(view.ended && view.project == "lab" && view.text.contains("2 January 2020 at 20:00"), "{view:?}");

    p.take(last("20:00"));
    assert!(m.set_end(100, &given(LAST.to_string().try_into().unwrap())).is_err(), "a day that passed is not more time");
    assert!(m.end_of(100).unwrap().ended);
    m.set_end(100, &given(in_days(5))).unwrap();
    assert_eq!(m.action_rules().unwrap().len(), 1, "it is the same one with another date");
    assert!(m.require_time(&m.entry(100).unwrap().vm()).is_ok());
    // What the old date said is not remembered, neither now nor when the node starts.
    assert!(!m.still_wanted(&p.uid(100), last("20:00")) && m.wanted_by_rules(now()).is_empty());
    assert_eq!(p.take(now()), []);
}

#[tokio::test]
async fn whoever_uses_the_machine_does_not_take_its_end_away() {
    let p = Place::new().await;
    p.ends("end", 100, "2199-01-02", now());
    let Standing::Has(rights) = p.auth.standing("ana") else { panic!() };
    let ana = Asker { name: "ana", rights: &rights, here: true };
    let all: Rights = Access { role: Role::Administrator, vms: None }.into();
    let admin = Asker { name: "admin", rights: &all, here: true };
    let m = p.m();
    assert!(m.pause_action("end", true, &ana).is_err() && m.remove_action("end", &ana).is_err() && m.skip_action("end", None, &ana).is_err());
    let new = |on: Value| serde_json::from_value::<NewAction>(json!({ "name": "x", "on": on, "when": end("2199-01-02"), "zone": "UTC" })).unwrap();
    assert!(m.add_action(&new(json!({ "machines": [100] })), &ana).is_err(), "nor makes one");
    let other: NewAction = serde_json::from_value(json!({ "name": "x", "on": { "machines": [100] }, "when": every("start", "08:00"), "zone": "UTC" })).unwrap();
    assert!(m.set_action("end", &other, &admin).is_err(), "it does not become another rule");
    // Told before: a rule for that same minute does nothing, and the end is done.
    let day = serde_json::to_value(in_days(3)).unwrap();
    p.ends("soon", 101, day.as_str().unwrap(), now());
    let new = serde_json::from_value(json!({ "name": "x", "on": { "machines": [101] }, "when": { "kind": "once", "act": "start", "date": day, "at": "20:00" }, "zone": "UTC" })).unwrap();
    assert_eq!(m.preview_action(&new, None, &admin, &p.tasks).unwrap()["against"][0]["end"], true);
    // Somebody who decides about everybody may stop it, and that is seen.
    m.pause_action("end", true, &admin).unwrap();
    assert!(m.end_of(100).unwrap().paused);
    assert_eq!(p.told_of(at("2199-02-01T00:00:00Z")).len(), 0);
}

#[tokio::test]
async fn it_is_told_a_week_and_a_day_before_and_each_month_after() {
    let p = Place::new().await;
    p.ends("end", 100, LAST, 0);
    let subjects = |now| p.told_of(now).iter().map(|n| n["subject"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let at = last("20:00");
    assert!(subjects(at - 8 * 86400).is_empty());
    let (week, day, over, month) = (subjects(at - 7 * 86400), subjects(at - 3600), subjects(at), subjects(at + 31 * 86400));
    let all: BTreeSet<&String> = [&week, &day, &over, &month].into_iter().flatten().collect();
    assert_eq!((all.len(), subjects(at - 2 * 86400), subjects(at + 86400)), (4, week.clone(), over.clone()), "each one is told once");
    let said = p.told_of(at + 5)[0]["detail"].as_str().unwrap().to_string();
    assert!(said.contains("is off") && said.contains("not deleted") && said.contains("1.20 EUR"), "{said}");
    // For three days: the day of before is told, and not that it is soon when it was just asked for.
    p.ends("short", 101, LAST, at - 3 * 86400);
    let short = |now| p.told_of(now).iter().filter(|n| n["subject"].as_str().unwrap().starts_with("short")).count();
    assert_eq!((short(at - 3 * 86400 + 1), short(at - 3600), short(at)), (0, 1, 1));
    // With more time than a week, its week is told as that of any other.
    p.m().set_end(101, &given(in_days(20))).unwrap();
    let new = p.m().end_of(101).unwrap().at.unwrap();
    assert_eq!((short(new - 8 * 86400), short(new - 6 * 86400), short(new - 3600)), (0, 1, 1));
    p.m().forget_actions(&p.uid(101));
    p.edit("end", |r| if let When::End { space, .. } = &mut r.when { *space = None });
    assert!(p.told_of(at)[0]["detail"].as_str().unwrap().contains("no price"));
    // Deleted by a person: nothing is left to say.
    p.m().forget_actions(&p.uid(100));
    assert!(p.m().action_rules().unwrap().is_empty() && p.told_of(at).is_empty());
}
