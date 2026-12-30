//! What happens in the cluster if this node is not reached for a while. A node that has no answer from its
//! cluster for 17 s ends its protected machines, and from 22 s on another one starts them (docs/HA.md). So
//! whoever changes the way to the node has to know it before, and not find it out.

use crate::api::App;
use crate::error::{Error, Result};
use crate::ha_api;
use oxhive_keeper::proto::Dark;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Serialize)]
pub struct Alone {
    /// Why it cannot be done now.
    refused: Option<String>,
    notes: Vec<String>,
    /// Its protected machines.
    machines: Vec<String>,
    /// What has to come back as `accept`. Null: there is nothing to accept.
    accept: Option<String>,
    /// If it does not reach its cluster again in these seconds, the change is undone. Null: it did not reach it before either.
    pub within: Option<u64>,
}

/// With protected machines here: it has to be undone, and the cluster has to answer again, before 17 s without
/// it have passed. The last answer may already be 3 s old.
const SOON: u64 = 5;
/// The same when both cards are going to work at once. The kernel and the switch take some 3 s to agree, and what the others had sent
/// arrives when they try again, at 6 s. Undoing it costs nothing if the switch speaks LACP, because the card of before goes on in its group.
const SOON_BOTH: u64 = 8;
/// Without them there is time for a switch that lets a card speak after half a minute, and for who gives the address.
const LATER: u64 = 75;

fn and(l: &[&str]) -> String {
    match l {
        [] => String::new(),
        [one] => one.to_string(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// What a change does to the way, as far as the time without an answer depends on it.
#[derive(Clone, Copy, Default)]
pub struct Way {
    /// Two cards are going to work at once.
    pub both: bool,
    /// The light of the only card goes and comes.
    pub dark: Option<Dark>,
}

/// `None` if there is no cluster, or nobody else in it.
pub async fn look(app: &App, way: Way) -> Option<Alone> {
    if !app.modules.in_cluster() {
        return None;
    }
    let (cluster, ha) = tokio::join!(app.modules.shared(), ha_api::state(app));
    let a = judge(&cluster, &ha, &app.manager.ha_list(), if way.both { SOON_BOTH } else { SOON })?;
    Some(match way.dark { Some(d) => a.in_the_dark(d), None => a })
}

impl Alone {
    /// A switch that takes long to let a card speak takes it again when the change is undone, so undoing it does not save the
    /// protected machines. How long it takes was seen when the group was made: if it was not, it is not made with them here.
    fn in_the_dark(mut self, d: Dark) -> Self {
        if self.refused.is_none() && !self.machines.is_empty() && d.quiet.is_none_or(|q| q > SOON_BOTH) {
            let why = d.quiet.map_or("It was not measured how long this switch takes to let a card speak".into(), |q| format!("This switch took {q} seconds to let the node answer when the group was made"));
            let refused = format!("{why}, and at 17 seconds the protected machines of this node would be ended: {}. Empty this node first, or leave the group as it is", and(&self.machines.iter().map(String::as_str).collect::<Vec<_>>()));
            self = Self { refused: Some(refused), notes: vec![], machines: vec![], accept: None, within: None };
        }
        self
    }
}

/// Only with what was shown a moment ago: if another machine is protected since then, it is shown again.
/// Returns the seconds in which its cluster has to be reached again.
pub async fn check(app: &App, accepted: Option<&str>, way: Way) -> Result<Option<u64>> {
    let Some(a) = look(app, way).await else { return Ok(None) };
    if let Some(e) = a.refused {
        return Err(Error::conflict(e));
    }
    match a.accept {
        Some(x) if accepted != Some(x.as_str()) => Err(Error::conflict(format!("{}. Look at the change again, and accept it to go on", a.notes.join(". ")))),
        _ => Ok(a.within),
    }
}

/// `own` is what this node says of its machines: it is what counts if high availability does not answer.
/// `soon` is the time that there is with protected machines here.
fn judge(cluster: &Value, ha: &Value, own: &Value, soon: u64) -> Option<Alone> {
    let (c, h) = (&cluster["data"], &ha["data"]);
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let name = |v: &Value| v["name"].as_str().unwrap_or("?").to_string();
    let (me, nodes) = (&c["id"], list(&c["nodes"]));
    let (answers, watched) = (cluster["state"] == "ok" && me.is_u64() && !nodes.is_empty(), ha["state"] == "ok");
    if answers && nodes.len() == 1 && nodes[0]["id"] == *me {
        return None;
    }

    // Each one with whether another node could start it, if it is known.
    let mut machines: BTreeMap<u64, (String, Option<bool>)> = BTreeMap::new();
    for m in list(&own["machines"]).iter().filter(|m| m["state"] == "running" && m["marked"] == true) {
        machines.insert(m["id"].as_u64().unwrap_or_default(), (name(m), None));
    }
    for m in list(&h["machines"]).iter().filter(|m| watched && m["target"] == h["node"] && m["wanted"] == "running" && m["leaving"] != true) {
        machines.insert(m["id"].as_u64().unwrap_or_default(), (name(m), Some(!list(&m["could_start_on"]).is_empty())));
    }
    let (mut notes, mut doubt, mut refused) = (vec![], false, None);
    let names = |other: bool| machines.values().filter(|(_, o)| o.unwrap_or(true) == other).map(|(n, _)| n.as_str()).collect::<Vec<_>>();
    let (go, end) = (names(true), names(false));
    if !go.is_empty() {
        notes.push(format!("If this node is not reached for 17 seconds, {} would be started on another node. What was not written to disk is lost, as in a power cut", and(&go)));
    }
    if !end.is_empty() {
        notes.push(format!("If this node is not reached for 17 seconds, {} would be ended, and no other node can start {} now", and(&end), if end.len() == 1 { "it" } else { "them" }));
    }
    if ha["state"] == "error" {
        doubt = true;
        notes.push("High availability does not answer well on this node, so it is not known which of its machines another one would start".into());
    }

    if cluster["state"] == "absent" {
        doubt = true;
        notes.push("The cluster is not running on this node, so it is not known what the others would do".into());
    } else if !answers {
        refused = Some("The cluster does not answer well on this node, so it is not known whether the others would be left without a majority. Look at Cluster first".into());
    } else if c["quorum"] != true {
        // Its vote does not reach the others now either, and this may be what cures it.
        doubt = true;
        notes.push("This node does not reach a majority of its cluster now, so it is not known what the others would do".into());
    } else {
        let votes: Vec<&Value> = nodes.iter().filter(|n| n["voter"] == true).collect();
        if votes.iter().any(|n| n["id"] == *me) {
            let there = list(&h["nodes"]);
            let gone = |n: &Value| watched && !there.iter().any(|a| a["id"] == n["id"] && a["alive"] == true);
            let (quiet, left): (Vec<&Value>, Vec<&Value>) = votes.iter().copied().filter(|n| n["id"] != *me).partition(|n| gone(n));
            // The third vote of two nodes, in a drive or in a witness, which this node sees.
            let third = &c["third"];
            let (counts, helps) = (third["votes"] == true, third["votes"] == true && third["answers"] == true && third["spoilt"] != true);
            let (total, left) = (votes.len() + counts as usize, left.len() + helps as usize);
            // The records of the cluster tell those of every node, also if this one does not run high availability.
            let covered = c["records"].as_object().map(|r| r.keys().filter(|k| k.starts_with("ha-vm-")).count());
            if total == 2 && left == 1 && covered == Some(0) && machines.is_empty() {
                doubt = true;
                notes.push("This node votes in the cluster, and the other one alone is not a majority. Nothing of the cluster can be changed until this node is back. No machine is protected, so none is ended".into());
            } else if left * 2 <= total {
                let quiet: Vec<String> = quiet.into_iter().map(name).collect();
                let first = if !quiet.is_empty() {
                    format!("Bring {} back first", and(&quiet.iter().map(String::as_str).collect::<Vec<_>>()))
                } else if nodes.len() > 2 {
                    "Wait until three nodes vote".into()
                } else if counts {
                    format!("{} has the third vote and does not answer: that comes first", name(third))
                } else {
                    "Give the third vote to a shared drive or to a witness, or add a third node, first".into()
                };
                refused = Some(format!("This node votes in the cluster. Without it, {left} of the {total} that vote would be left, which is not a majority: the protected machines of every node would be ended until it is back. {first}"));
            } else if watched && counts {
                notes.push(format!("This node votes in the cluster. Without it, the other one and {}, which has the third vote, are still a majority", name(third)));
            } else if watched {
                notes.push(format!("This node votes in the cluster. Without it, the other {left} are still a majority"));
            } else {
                doubt = true;
                notes.push("This node votes in the cluster, and it is not known whether enough of the others answer now to be a majority without it".into());
            }
        }
    }
    // Where its machines would go says nothing if nobody could decide it, or it is not known.
    if refused.is_some() {
        return Some(Alone { refused, notes: vec![], machines: vec![], accept: None, within: None });
    }
    let ids: Vec<String> = machines.keys().map(u64::to_string).collect();
    let accept = (doubt || !ids.is_empty()).then(|| format!("{}{}", ids.join(","), if doubt { "?" } else { "" }));
    let within = (answers && c["quorum"] == true).then_some(if machines.is_empty() { LATER } else { soon });
    if within == Some(soon) {
        notes.push(format!("This node has {} protected machine{}. If the network takes more than {soon} seconds to answer again, the change undoes itself. Some switches take half a minute to let a card speak: with one of those, empty the node first", machines.len(), if machines.len() == 1 { "" } else { "s" }));
    }
    Some(Alone { refused, notes, within, machines: machines.into_values().map(|(n, _)| n).collect(), accept })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn judge(cluster: &Value, ha: &Value, own: &Value) -> Option<Alone> {
        super::judge(cluster, ha, own, SOON)
    }

    /// Node 1 looks. `votes` and `alive` are the others.
    fn cluster(votes: &[(u64, bool)]) -> Value {
        let nodes: Vec<Value> = votes.iter().map(|(id, v)| json!({ "id": id, "name": format!("n{id}"), "voter": v })).collect();
        json!({ "state": "ok", "data": { "id": 1, "quorum": true, "nodes": nodes, "records": { "ha-vm-100": {} } } })
    }

    fn ha(alive: &[(u64, bool)], machines: Value) -> Value {
        let nodes: Vec<Value> = alive.iter().map(|(id, a)| json!({ "id": id, "name": format!("n{id}"), "alive": a })).collect();
        json!({ "state": "ok", "data": { "node": 1, "nodes": nodes, "machines": machines } })
    }

    const THREE: [(u64, bool); 3] = [(1, true), (2, true), (3, true)];

    fn machine(id: u32, name: &str, on: u64, could: &[&str]) -> Value {
        json!({ "id": id, "name": name, "target": on, "wanted": "running", "leaving": false, "could_start_on": could })
    }

    #[test]
    fn the_machines_that_would_leave_are_named_and_accepted() {
        let none = json!({ "machines": [] });
        let l = json!([machine(100, "web", 1, &["n2"]), machine(101, "db", 1, &["n2", "n3"]), machine(102, "other", 2, &["n1"]), machine(103, "tied", 1, &[])]);
        let a = judge(&cluster(&THREE), &ha(&THREE, l), &none).unwrap();
        assert!(a.refused.is_none() && a.notes[0].contains("web and db would be started on another node"), "{a:?}");
        assert!(a.notes[1].contains("tied would be ended, and no other node can start it"), "{a:?}");
        assert_eq!((a.accept.as_deref(), a.machines.len()), (Some("100,101,103"), 3));
        assert_eq!(a.within, Some(SOON));
        let dark = |quiet| judge(&cluster(&THREE), &ha(&THREE, json!([machine(100, "web", 1, &["n2"])])), &none).unwrap().in_the_dark(Dark { quiet });
        assert!(dark(Some(SOON_BOTH)).refused.is_none() && dark(Some(SOON_BOTH)).accept.as_deref() == Some("100"));
        for (quiet, why) in [(Some(SOON_BOTH + 1), "took 9 seconds"), (None, "was not measured")] {
            let a = dark(quiet);
            assert!(a.refused.as_ref().is_some_and(|e| e.contains(why) && e.contains(": web.")) && a.accept.is_none() && a.within.is_none(), "{a:?}");
        }
        // Off because somebody asked for it, or no longer protected: nothing happens to it.
        let mut off = [machine(100, "web", 1, &["n2"]), machine(101, "db", 1, &["n2"])];
        (off[0]["wanted"], off[1]["leaving"]) = (json!("stopped"), json!(true));
        let a = judge(&cluster(&THREE), &ha(&THREE, json!(off)), &none).unwrap();
        let a = a.in_the_dark(Dark { quiet: None });
        assert_eq!((a.refused, a.accept, a.machines.len(), a.notes.len(), a.within), (None, None, 0, 1, Some(LATER)), "an empty node only votes");
        // High availability has just died: the machines still have their deadline.
        let own = json!({ "machines": [{ "id": 100, "name": "web", "state": "running", "marked": true }, { "id": 101, "name": "db", "state": "running", "marked": false }] });
        let a = judge(&cluster(&THREE), &json!({ "state": "absent" }), &own).unwrap();
        assert!(a.notes[0].contains(", web would be started"), "{a:?}");
        assert_eq!((a.accept.as_deref(), a.within), (Some("100?"), Some(SOON)));
    }

    #[test]
    fn the_others_are_not_left_without_a_majority() {
        let none = json!({ "machines": [] });
        let on = |votes: &[(u64, bool)], alive: &[(u64, bool)]| judge(&cluster(votes), &ha(alive, json!([])), &none);
        assert!(on(&[(1, true)], &[(1, true)]).is_none(), "nobody else");
        let no = |votes: &[(u64, bool)], alive: &[(u64, bool)], first: &str| {
            let a = on(votes, alive).unwrap();
            assert!(a.refused.as_ref().is_some_and(|e| e.ends_with(first)), "{a:?}");
        };
        no(&THREE[..2], &THREE[..2], "or add a third node, first");
        no(&THREE, &[(1, true), (2, true), (3, false)], "Bring n3 back first");
        no(&[(1, true), (2, true), (3, false)], &THREE, "Wait until three nodes vote");
        no(&[(1, true), (2, false)], &THREE[..2], "or add a third node, first");
        // Two, with a third vote.
        let with = |votes: bool, answers: bool, alive: &[(u64, bool)]| {
            let mut c = cluster(&THREE[..2]);
            c["data"]["third"] = json!({ "id": 9, "name": "nas", "votes": votes, "answers": answers, "spoilt": false });
            judge(&c, &ha(alive, json!([])), &none).unwrap()
        };
        let a = with(true, true, &THREE[..2]);
        assert!(a.refused.is_none() && a.notes[0].contains("nas, which has the third vote"), "{a:?}");
        assert!(with(true, false, &THREE[..2]).refused.unwrap().ends_with("nas has the third vote and does not answer: that comes first"));
        assert!(with(false, true, &THREE[..2]).refused.unwrap().ends_with("add a third node, first"));
        assert!(with(true, true, &[(1, true), (2, false)]).refused.unwrap().ends_with("Bring n2 back first"));
        // Two, and nobody protected on either: nothing stops.
        let mut two = cluster(&THREE[..2]);
        two["data"]["records"] = json!({ "ha-node-1": {} });
        let a = judge(&two, &json!({ "state": "absent" }), &none).unwrap();
        assert!(a.refused.is_none() && a.accept.as_deref() == Some("?") && a.within == Some(LATER), "{a:?}");
        two["data"]["records"] = Value::Null;
        assert!(judge(&two, &json!({ "state": "absent" }), &none).unwrap().refused.is_some(), "it is not known");
        // It does not vote: the others are the same without it.
        assert!(on(&[(1, false), (2, true), (3, true)], &THREE).unwrap().refused.is_none());
        let five: Vec<_> = (1..=5).map(|i| (i, true)).collect();
        let down = |n: u64| five.iter().map(|(i, _)| (*i, *i <= n)).collect::<Vec<_>>();
        assert!(on(&five, &down(4)).unwrap().refused.is_none() && on(&five, &down(3)).unwrap().refused.is_some());
    }

    #[test]
    fn what_is_not_known_is_not_told_as_safe() {
        let none = json!({ "machines": [] });
        let (absent, error) = (json!({ "state": "absent" }), json!({ "state": "error", "message": "x" }));
        assert!(judge(&error, &ha(&THREE, json!([])), &none).unwrap().refused.is_some());
        assert!(judge(&json!({ "state": "ok", "data": {} }), &absent, &none).unwrap().refused.is_some());
        let mut cut = cluster(&THREE);
        cut["data"]["quorum"] = json!(false);
        for (c, h) in [(&absent, &absent), (&cluster(&THREE), &absent), (&cluster(&THREE), &error), (&cut, &ha(&THREE, json!([])))] {
            let a = judge(c, h, &none).unwrap();
            assert!(a.refused.is_none() && a.accept.as_deref() == Some("?"), "{a:?}");
        }
        assert_eq!(judge(&cut, &absent, &none).unwrap().within, None, "it has nothing to come back to");
    }
}
