// Own
// Spec: docs/engine-specs/qmp.md
//! What this program announces and does not do yet: the kinds of object, disk, character device and address that its schema names, and the orders that only refuse. It comes from the tables themselves and
//! from whoever makes each kind, and nobody keeps it by hand: what nobody answers for is not there. `--absent` prints it, a line for each one, and it has to be empty before the engine is whole.
use crate::chars;
use crate::engine::Engine;
use crate::{exports, moments, nets, things};
use oxhive_blocks::jobs::job::Kind;
use oxhive_engine_talk::qmp::{self, Fields, Kind as Of, Order, orders};
use std::collections::BTreeSet;

/// All of an architecture. `announced` is in the schema and it is not done; `missing` is an order that the original has and is not announced here.
pub fn all(tables: &[&[Order<Engine>]], architecture: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut here = BTreeSet::new();
    for order in tables.iter().copied().flatten() {
        let Some(shape) = qmp::shape(order.shapes, architecture) else { continue };
        here.insert(shape.name.text());
        if let Some(why) = order.lacks {
            found.insert(format!("announced order {}: {why}", shape.name));
        }
        choices(shape.takes, &shape.name, &mut Vec::new(), &mut |at, word| {
            if !is_made(at, word) {
                found.insert(format!("announced {at}={word}"));
            }
        });
    }
    let own = qmp::OWN.map(|s| s[0].name);
    let other = orders::ALL.iter().filter_map(|o| qmp::shape(*o, architecture)).filter(|s| !here.contains(s.name.text()) && !own.contains(&s.name));
    found.extend(other.map(|s| format!("missing order {}", s.name)));
    found
}

/// Tells of each word that chooses what else an argument has. `seen` are those where it has been: some have themselves inside.
fn choices(kind: Of, at: &str, seen: &mut Vec<Fields>, tell: &mut impl FnMut(&str, &str)) {
    match kind {
        Of::List(of) => choices(of.kind(), at, seen, tell),
        Of::Either(_, all) => all.iter().for_each(|k| choices(*k, at, seen, tell)),
        Of::Object(fields) if !seen.contains(&fields) => {
            seen.push(fields);
            for m in fields.members.all() {
                let at = format!("{at}.{}", m.name);
                match m.kind {
                    Of::Word(all) if fields.by.is_some_and(|(by, _)| by == m.name) => all.iter().for_each(|w| tell(&at, &w.name)),
                    other => choices(other, &at, seen, tell),
                }
            }
            for (word, more) in fields.by.iter().flat_map(|(_, all)| all.all()) {
                choices(Of::Object(*more), &format!("{at}.{word}"), seen, tell);
            }
        }
        _ => {}
    }
}

/// Asked to whoever makes it.
fn is_made(at: &str, word: &str) -> bool {
    match at {
        "blockdev-add.driver" => oxhive_blocks::open::is_made(word),
        "object-add.qom-type" => things::makes(word),
        "netdev_add.type" => nets::KINDS.contains(&word),
        "chardev-add.backend.type" => chars::KINDS.contains(&word),
        "chardev-add.backend.socket.data.addr.type" => chars::ADDRESSES.contains(&word),
        "block-export-add.type" => exports::KINDS.contains(&word),
        "nbd-server-start.addr.type" => chars::ADDRESSES.contains(&word),
        "transaction.actions.type" => moments::is_there(word),
        // That is what it changes, and to the rest it says that they have nothing to change.
        "block-job-change.type" => Kind::parse(word).is_some(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_there_is_not_told_and_the_rest_is() {
        let all = all(crate::engine::ALL, "x86_64");
        for there in ["blockdev-add.driver=qcow2", "blockdev-add.driver=null-co", "blockdev-add.driver=file", "object-add.qom-type=memory-backend-ram", "chardev-add.backend.type=pty", "netdev_add.type=tap", "object-add.qom-type=filter-dump"] {
            assert!(!all.contains(&format!("announced {there}")), "{there}");
        }
        // When one of these is made, put here another that is not. With none left, this list is empty and the engine whole.
        for absent in ["announced blockdev-add.driver=vhdx", "announced object-add.qom-type=can-bus", "announced chardev-add.backend.type=spicevmc", "announced netdev_add.type=user", "missing order migrate-start-postcopy"] {
            assert!(all.contains(absent), "{absent}: {all:?}");
        }
        assert!(all.iter().any(|a| a.starts_with("announced order device_add: ")));
    }
}
