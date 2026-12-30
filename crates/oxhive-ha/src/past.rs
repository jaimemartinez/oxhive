//! When each protected machine stopped without anybody asking for it, and when it started again. It is
//! memory for people: nothing is decided with it, and it may be lost.

use crate::model::{Machine, Wanted};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// In seconds, like the times that people see.
const KEPT: u64 = 24 * 3600;
/// Of one that stops again and again, the last ones.
const MOST: usize = 50;
/// A node that is back takes this long, at most, to write what happened meanwhile.
const LATE: u64 = 30;

/// What a node knows of a machine at some moment.
pub struct Glance {
    pub record: Machine,
    /// Name of the node that has it.
    pub node: String,
    /// The record does not say so yet: its node is silent, or it is off here.
    pub doubt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    /// Unix time.
    pub at: u64,
    pub why: String,
    /// Where it ran.
    pub node: String,
    pub again: Option<Again>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Again {
    pub at: u64,
    pub node: String,
}

/// The last stop of a machine, once it runs again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LastStop {
    #[serde(flatten)]
    pub stop: Stop,
    /// In the last day.
    pub times: usize,
}

#[derive(Clone)]
struct Seen {
    record: Machine,
    node: String,
    /// Since when it was in doubt, and the last time.
    doubt: Option<(u64, u64)>,
    /// The epoch that it had when it stopped.
    ran: Option<u64>,
}

#[derive(Clone, Default)]
pub struct Past {
    seen: BTreeMap<String, Seen>,
    stops: BTreeMap<String, Vec<Stop>>,
}

impl Past {
    pub fn read(text: &str) -> Self {
        let mut stops: BTreeMap<String, Vec<Stop>> = serde_json::from_str(text).unwrap_or_default();
        // It is not known how those ended.
        stops.values_mut().for_each(|l| l.retain(|s| s.again.is_some()));
        Self { stops, ..Self::default() }
    }

    /// Notes what has changed. Returns what is to be saved, if there is something new.
    pub fn look(&mut self, all: Vec<Glance>, unix: u64) -> Option<String> {
        let mut new = false;
        self.seen.retain(|identity, _| all.iter().any(|g| g.record.identity == *identity));
        for Glance { record, node, doubt, .. } in all {
            let identity = record.identity.clone();
            let stops = self.stops.entry(identity.clone()).or_default();
            let Some(s) = self.seen.get_mut(&identity) else {
                self.seen.insert(identity, Seen { record, node, doubt: doubt.then_some((unix, unix)), ran: None });
                continue;
            };
            let (before, on) = (std::mem::replace(&mut s.record, record), std::mem::replace(&mut s.node, node.clone()));
            let m = &s.record;
            if before.running.is_some() && before.running != m.running && s.ran.is_none() && !asked(&before, m) {
                let at = s.doubt.map_or(unix, |(since, _)| since);
                stops.push(Stop { at, why: reason(&m.note), node: on, again: None });
                s.ran = before.running;
            }
            if let Some(ran) = s.ran {
                if m.running == Some(ran) || m.wanted == Wanted::Stopped || m.leaving {
                    // It went on where it was, or it is off because somebody wants it so.
                    stops.pop();
                    s.ran = None;
                } else if m.running.is_some() {
                    if let Some(last) = stops.last_mut() {
                        last.again = Some(Again { at: unix.max(last.at), node });
                    }
                    (s.ran, new) = (None, true);
                    s.doubt = None;
                    continue;
                }
            }
            s.doubt = match s.doubt.filter(|(_, last)| unix <= last + LATE) {
                Some((since, last)) => Some((since, if doubt { unix } else { last })),
                None => doubt.then_some((unix, unix)),
            };
        }
        for l in self.stops.values_mut() {
            l.retain(|s| s.again.is_none() || s.at + KEPT > unix);
            l.drain(..l.len().saturating_sub(MOST));
        }
        self.stops.retain(|_, l| !l.is_empty());
        new.then(|| serde_json::to_string(&self.stops).expect("plain data"))
    }

    pub fn last(&self, identity: &str, unix: u64) -> Option<LastStop> {
        let l: Vec<&Stop> = self.stops.get(identity)?.iter().filter(|s| s.again.is_some() && s.at + KEPT > unix).collect();
        Some(LastStop { stop: (*l.last()?).clone(), times: l.len() })
    }
}

/// It did not stop, or a person asked for it.
fn asked(before: &Machine, m: &Machine) -> bool {
    // Freed to be moved and protected again where it was, under another epoch.
    let stayed = m.note.starts_with("it could not be moved to ");
    before.moving.is_some() || stayed || m.note.contains("without stopping it") || m.wanted == Wanted::Stopped || m.leaving || m.left.is_some_and(|l| l.to.is_some())
}

/// The part of the note that comes after "because".
fn reason(note: &str) -> String {
    let why = note.strip_prefix("assigned to ").and_then(|n| n.split_once(": ")).map_or(note, |(_, why)| why);
    let why = why.split_once(". Also, ").map_or(why, |(w, _)| w);
    match why.split_once(" stopped it because it ") {
        Some((node, rest)) => format!("{node} {rest}"),
        None => why.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Left;

    fn seen(record: &Machine, node: &str, doubt: bool) -> Vec<Glance> {
        vec![Glance { record: record.clone(), node: node.into(), doubt }]
    }

    fn machine() -> Machine {
        Machine { identity: "uuid-1".into(), running: Some(7), ..serde_json::from_value(serde_json::json!({
            "identity": "", "name": "m1", "cpu": 1, "memory_mib": 100, "order": 0, "wanted": "running", "target": 1, "armed": true, "floor": 0,
            "moving": null, "claim": null, "running": null, "attempts": 0, "proven": false, "gave_up": false, "avoid": [], "leaving": false, "note": ""
        })).unwrap() }
    }

    #[test]
    fn one_that_stopped_is_told_for_a_day() {
        let (mut p, m) = (Past::default(), machine());
        assert_eq!(p.look(seen(&m, "n1", false), 1_000), None);
        // It was off before the record said so.
        assert_eq!(p.look(seen(&m, "n1", true), 1_010), None);
        assert_eq!(p.look(seen(&m, "n1", true), 1_020), None);
        let off = Machine { running: None, note: "n1 stopped it because it could not renew its lease".into(), ..m.clone() };
        assert_eq!(p.look(seen(&off, "n1", true), 1_030), None);
        assert_eq!(p.last("uuid-1", 1_030), None, "not until it runs again");
        let text = p.look(seen(&Machine { running: Some(9), ..off.clone() }, "n1", false), 1_060).unwrap();
        let stop = Stop { at: 1_010, why: "n1 could not renew its lease".into(), node: "n1".into(), again: Some(Again { at: 1_060, node: "n1".into() }) };
        // Also after this module starts again.
        for p in [&p, &Past::read(&text)] {
            assert_eq!(p.last("uuid-1", 1_100), Some(LastStop { stop: stop.clone(), times: 1 }));
            assert_eq!(p.last("uuid-1", 1_010 + KEPT), None);
            assert_eq!(p.last("uuid-2", 1_100), None);
        }
        // On another node, and between two looks.
        let there = Machine { running: Some(12), target: Some(2), note: "assigned to n2: n1 stopped answering. Also, it goes against a rule".into(), ..m };
        p.look(seen(&there, "n2", false), 2_000).unwrap();
        let last = p.last("uuid-1", 2_000).unwrap();
        assert_eq!((last.times, &last.stop.why[..], &last.stop.node[..], &last.stop.again.unwrap().node[..]), (2, "n1 stopped answering", "n1", "n2"));
        assert!(Past::read("{damaged").stops.is_empty());
    }

    #[test]
    fn what_did_not_stop_or_was_asked_for_is_not_told() {
        let m = machine();
        let off = Machine { running: None, ..m.clone() };
        let moved = Machine { target: Some(2), note: "it was moved from n1 to n2 without stopping it".into(), ..off.clone() };
        let sent = Machine { target: Some(2), left: Some(Left { node: 1, to: Some(2) }), ..off.clone() };
        let lost = Machine { target: Some(2), left: Some(Left { node: 1, to: None }), ..off.clone() };
        let stayed = Machine { note: "it could not be moved to n2: it is too slow. The machine stays on this node, as it was".into(), ..off.clone() };
        let stopped = Machine { wanted: Wanted::Stopped, ..off };
        for (between, after) in [(moved, Some(9)), (sent, Some(9)), (lost, Some(7)), (Machine { running: Some(9), ..stayed.clone() }, Some(9)), (stayed, Some(9)), (stopped, Some(9))] {
            let mut p = Past::default();
            p.look(seen(&m, "n1", false), 1_000);
            p.look(seen(&between, "n2", false), 1_001);
            assert_eq!(p.look(seen(&Machine { running: after, ..between }, "n2", false), 1_002), None);
            assert_eq!(p.last("uuid-1", 1_003), None);
        }
    }
}
