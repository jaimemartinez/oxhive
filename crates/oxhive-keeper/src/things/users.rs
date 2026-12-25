//! Who has an account in the system. It is only told: a user of the system is of whoever made it.

use super::{fixed, keys::People, listed, point, told, unknown};
use crate::host::Host;
use crate::proto::Point;

pub fn look(h: &Host) -> Vec<Point> {
    let twins = point("users.root", "Users that are root under another name", "None", "Whoever has the number 0 is root, whatever the name. It is a usual way to leave a door open.");
    let open = point("users.open", "Users without a password", "None", "Anybody who reaches the console enters as them.");
    let admins = point("users.admins", "Who can become root", "Only people that you know", "Whoever becomes root can do anything with the node and its machines, whatever their role in Oxhive.");
    let people = match People::read(h) {
        Ok(p) => p,
        Err(e) => return [twins, open, admins].into_iter().map(|p| unknown(p, e.clone())).collect(),
    };
    let by_hand = |what: &str| Some(format!("Oxhive does not touch the users of the system: {what}"));
    let names = |f: &dyn Fn(&crate::things::keys::Person) -> bool| people.all.iter().filter(|p| f(p)).map(|p| p.name.clone()).collect::<Vec<_>>();
    let zero = names(&|p| p.uid == 0 && p.name != "root");
    let empty = names(&|p| p.password.is_empty() && p.enters);
    let could = names(&|p| p.uid != 0 && people.commands(p));
    vec![
        fixed(told(twins, listed(&zero), zero.is_empty()), by_hand("find out who made it, and give it another number or delete it")),
        fixed(told(open, listed(&empty), empty.is_empty()), by_hand("give it a password, or lock it")),
        // Which ones are right is not known here, so they are only told.
        told(admins, listed(&could), true),
    ]
}
