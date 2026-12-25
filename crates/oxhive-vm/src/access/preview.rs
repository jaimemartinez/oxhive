//! What a change gives to each person and takes from them, before it is made.

use super::*;

type State<'a> = (&'a Users, &'a Table);

fn rights(name: &str, (users, table): State) -> Rights {
    // Whoever is disabled has nothing, whatever is written.
    users.get(name).filter(|u| !u.disabled).map_or(Rights(vec![], false), |u| table.rights(name, &u.access))
}

fn there(r: &Rights, of: &[Of], what: What) -> BTreeSet<Permission> {
    CATALOGUE.iter().filter(|a| of.contains(&a.of) && r.may(a.permission, what)).map(|a| a.permission).collect()
}

/// For each person who gains or loses something: `gains` and `loses`, lists of permissions and over what.
pub fn preview(old: State, new: State, machines: &[u32]) -> Vec<Value> {
    let named = |pick: fn(&Over) -> Option<Option<String>>| -> BTreeSet<Option<String>> { old.1.grants().chain(new.1.grants()).filter_map(|(_, g)| pick(&g.on)).collect() };
    let networks = named(|o| if let Over::Network { network } = o { Some(Some(network.clone())) } else { None });
    let locations = named(|o| if let Over::Location { location } = o { Some(location.clone()) } else { None });
    let projects: BTreeSet<&String> = old.1.projects.keys().chain(new.1.projects.keys()).collect();
    let names: BTreeSet<&String> = old.0.keys().chain(new.0.keys()).collect();
    names.into_iter().filter_map(|name| {
        let (was, will) = (rights(name, old), rights(name, new));
        if was == will {
            return None;
        }
        let side = |a: &Rights, b: &Rights| -> Vec<Value> {
            // In `a` and not in `b`.
            let less = |of: &[Of], what: What| &there(a, of, what) - &there(b, of, what);
            let all = less(&[Of::Machine, Of::Node, Of::Network, Of::Location], What::Node);
            let mut out = vec![];
            if !all.is_empty() {
                // Of what is taken from them over everything, some machines may be left.
                let left: Vec<_> = machines.iter().filter(|id| !there(b, &[Of::Machine], What::Machine(**id)).is_disjoint(&all)).collect();
                out.push(json!({ "on": { "kind": "all" }, "permissions": all, "still": left }));
            }
            let mut alike: BTreeMap<BTreeSet<Permission>, Vec<u32>> = BTreeMap::new();
            for id in machines {
                alike.entry(&less(&[Of::Machine], What::Machine(*id)) - &all).or_default().push(*id);
            }
            out.extend(alike.into_iter().filter(|(p, _)| !p.is_empty()).map(|(p, l)| json!({ "on": { "kind": "machines", "machines": l }, "permissions": p })));
            let mut one = |p: BTreeSet<Permission>, on: Value| {
                let p = &p - &all;
                if !p.is_empty() {
                    out.push(json!({ "on": on, "permissions": p }));
                }
            };
            for n in networks.iter().flatten() {
                one(less(&[Of::Network], What::Network(n)), json!({ "kind": "network", "network": n }));
            }
            for t in &projects {
                one(less(&[Of::Node], What::Project(t)), json!({ "kind": "project", "tag": t }));
            }
            for l in &locations {
                one(less(&[Of::Location], What::Location(l.as_deref())), json!({ "kind": "location", "location": l }));
            }
            out
        };
        let (gains, loses) = (side(&will, &was), side(&was, &will));
        let rules = (was.rules() != will.rules()).then(|| will.rules());
        (!gains.is_empty() || !loses.is_empty() || rules.is_some()).then(|| json!({ "user": name, "gains": gains, "loses": loses, "rules": rules }))
    }).collect()
}
