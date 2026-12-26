//! What happens in the cluster if this node is not reached for a while. A node that has no answer from its
//! cluster for 17 s ends its protected machines, and from 22 s on another one starts them (docs/HA.md). So
//! whoever changes the way to the node has to know it before, and not find it out.

use crate::api::App;
use crate::error::{Error, Result};
use crate::ha_api;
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
/// Without them there is time for a switch that lets a card speak after half a minute, and for who gives the address.
const LATER: u64 = 75;

fn and(l: &[&str]) -> String {
    match l {
        [] => String::new(),
        [one] => one.to_string(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// `None` if there is no cluster, or nobody else in it.
pub async fn look(app: &App) -> Option<Alone> {
    if !app.modules.in_cluster() {
        return None;
    }
    let (cluster, ha) = tokio::join!(app.modules.shared(), ha_api::state(app));
    judge(&cluster, &ha, &app.manager.ha_list())
}

/// Only with what was shown a moment ago: if another machine is protected since then, it is shown again.
/// Returns the seconds in which its cluster has to be reached again.
pub async fn check(app: &App, accepted: Option<&str>) -> Result<Option<u64>> {
    let Some(a) = look(app).await else { return Ok(None) };
    if let Some(e) = a.refused {
        return Err(Error::conflict(e));
    }
    match a.accept {
        Some(x) if accepted != Some(x.as_str()) => Err(Error::conflict(format!("{}. Look at the change again, and accept it to go on", a.notes.join(". ")))),
        _ => Ok(a.within),
    }
}

/// `own` is what this node says of its machines: it is what counts if high availability does not answer.
fn judge(cluster: &Value, ha: &Value, own: &Value) -> Option<Alone> {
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
            let (total, left) = (votes.len(), left.len());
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
                } else {
                    "Add a third node that votes first".into()
                };
                refused = Some(format!("This node votes in the cluster. Without it, {left} of the {total} that vote would be left, which is not a majority: the protected machines of every node would be ended until it is back. {first}"));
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
    let within = (answers && c["quorum"] == true).then_some(if machines.is_empty() { LATER } else { SOON });
    if within == Some(SOON) {
        notes.push(format!("This node has {} protected machine{}. If the network takes more than {SOON} seconds to answer again, the change undoes itself. Some switches take half a minute to let a card speak: with one of those, empty the node first", machines.len(), if machines.len() == 1 { "" } else { "s" }));
    }
    Some(Alone { refused, notes, within, machines: machines.into_values().map(|(n, _)| n).collect(), accept })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        // Off because somebody asked for it, or no longer protected: nothing happens to it.
        let mut off = [machine(100, "web", 1, &["n2"]), machine(101, "db", 1, &["n2"])];
        (off[0]["wanted"], off[1]["leaving"]) = (json!("stopped"), json!(true));
        let a = judge(&cluster(&THREE), &ha(&THREE, json!(off)), &none).unwrap();
        assert_eq!((a.accept, a.machines.len(), a.notes.len(), a.within), (None, 0, 1, Some(LATER)), "an empty node only votes");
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
        no(&THREE[..2], &THREE[..2], "Add a third node that votes first");
        no(&THREE, &[(1, true), (2, true), (3, false)], "Bring n3 back first");
        no(&[(1, true), (2, true), (3, false)], &THREE, "Wait until three nodes vote");
        no(&[(1, true), (2, false)], &THREE[..2], "Add a third node that votes first");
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
