//! Two people who change the settings of a machine, of a container or of a rule at once. With three sides (what one was shown, what there is and what that
//! one wants) both changes stay, and only what both changed in the same place has to be decided by a person.

use crate::model::{Card, CardMac, Network, Settings, SharedFolder};
use crate::resources::Resources;
use oxhive_box::proto::{BoxNetwork, Env, Settings as BoxSettings};
use serde::Serialize;
use serde_json::{Value, json};

/// Changed by somebody else in the meantime, and it stays.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Theirs {
    /// As it is called in the settings.
    pub field: &'static str,
    /// The slot of the card, or the name of the tag or of the folder.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub of: Value,
    /// Null for what was taken away.
    pub now: Value,
}

/// Changed by both, each in a way.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Clash {
    pub field: &'static str,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub of: Value,
    pub seen: Value,
    pub theirs: Value,
    pub mine: Value,
}

#[derive(Debug, Default)]
pub struct Joined {
    pub theirs: Vec<Theirs>,
    pub clashes: Vec<Clash>,
}

/// In words, for whoever reads only the message.
fn name(field: &str) -> &str {
    match field {
        "cores" => "processor",
        "memory_mib" => "memory",
        "iso" => "disc",
        "boot" => "what it starts from",
        "secure_boot" => "Secure Boot",
        "tpm" => "TPM",
        "networks" => "network card",
        "autostart" => "automatic start",
        "give_back" => "whether its free memory goes back",
        "os" => "system inside",
        "nested" => "whether it can run virtual machines inside",
        "processor" => "kind of processor",
        "cpu_share" => "share of the processor",
        "cpu_limit" => "limit of processor",
        "disk_limit" => "limit of its disks",
        "disk_operations" => "limit of operations of its disks",
        "network_limit" => "limit of its network",
        "connection_limit" => "limit of open connections",
        "cpu_guaranteed" => "guaranteed processor",
        "memory_guaranteed" => "guaranteed memory",
        "folders" => "folder",
        "cpu" => "processor",
        "disk_gib" => "disk",
        "tasks" => "limit of processes",
        "protocols" => "protocols that it may use",
        "env" => "variable",
        "mounts" => "volume",
        "restart" => "whether it starts again by itself",
        "on" => "which machines",
        "when" => "when it acts",
        "zone" => "time zone",
        "cut_minutes" => "whether the power is cut",
        "then" => "what is done",
        other => other,
    }
}

impl Joined {
    /// The message of what cannot be saved until somebody decides.
    pub fn why_not(&self) -> Option<String> {
        let all: Vec<_> = self.clashes.iter().map(|c| match &c.of {
            Value::Null => name(c.field).to_string(),
            Value::String(s) => format!("{} {s}", name(c.field)),
            of => format!("{} {of}", name(c.field)),
        }).collect();
        (!all.is_empty()).then(|| format!("Nothing was saved, because somebody else changed the same in the meantime: {}", all.join(", ")))
    }

    pub(crate) fn one<T: PartialEq + Clone + Serialize>(&mut self, field: &'static str, seen: &T, now: &T, want: &T) -> T {
        if now == seen || now == want {
            return want.clone();
        }
        if want == seen {
            self.theirs.push(Theirs { field, of: Value::Null, now: json!(now) });
        } else {
            self.clashes.push(Clash { field, of: Value::Null, seen: json!(seen), theirs: json!(now), mine: json!(want) });
        }
        now.clone()
    }

    /// Of a set, each one is there or not, so two people never want two things of the same one.
    pub(crate) fn set<T: PartialEq + Clone + Serialize>(&mut self, field: &'static str, seen: &[T], now: &[T], want: &[T]) -> Vec<T> {
        if now == seen {
            return want.to_vec();
        }
        let gone = |t: &T| seen.contains(t) && !want.contains(t);
        self.theirs.extend(now.iter().filter(|t| !seen.contains(t) && !want.contains(t)).map(|t| Theirs { field, of: json!(t), now: json!(t) }));
        self.theirs.extend(seen.iter().filter(|t| !now.contains(t) && want.contains(t)).map(|t| Theirs { field, of: json!(t), now: Value::Null }));
        let new = want.iter().filter(|t| !seen.contains(t) && !now.contains(t));
        now.iter().filter(|t| !gone(t)).chain(new).cloned().collect()
    }

    /// Each element by its `key`. One without it is new.
    fn list<T: Clone + Serialize>(&mut self, field: &'static str, (seen, now, want): (&[T], &[T], &[T]), key: impl Fn(&T) -> Value, same: impl Fn(&T, &T) -> bool) -> Vec<T> {
        if seen.len() == now.len() && seen.iter().zip(now).all(|(a, b)| key(a) == key(b) && same(a, b)) {
            return want.to_vec();
        }
        let find = |l: &[T], k: &Value| l.iter().find(|x| !k.is_null() && key(x) == *k).cloned();
        let mut out = vec![];
        for n in now {
            let of = key(n);
            let (s, w) = (find(seen, &of), find(want, &of));
            if s.as_ref().is_some_and(|s| same(s, n)) {
                // Only whoever asks may have changed it, or taken it away.
                out.extend(w);
                continue;
            }
            let mine = match (&s, &w) {
                (Some(s), Some(w)) => !same(s, w),
                (None, None) => false,
                _ => true,
            };
            if !mine {
                self.theirs.push(Theirs { field, of, now: json!(n) });
            } else if w.as_ref().is_none_or(|w| !same(n, w)) {
                self.clashes.push(Clash { field, of, seen: json!(s), theirs: json!(n), mine: json!(w) });
            }
            out.push(n.clone());
        }
        for s in seen.iter().filter(|s| find(now, &key(s)).is_none()) {
            match find(want, &key(s)) {
                Some(w) if !same(s, &w) => self.clashes.push(Clash { field, of: key(s), seen: json!(s), theirs: Value::Null, mine: json!(w) }),
                Some(_) => self.theirs.push(Theirs { field, of: key(s), now: Value::Null }),
                None => {}
            }
        }
        out.extend(want.iter().filter(|w| find(seen, &key(w)).is_none() && find(now, &key(w)).is_none()).cloned());
        out
    }
}

/// The address of a card is only written by the node: whoever sends it without one keeps the one there is.
fn same_card(a: &Card, b: &Card) -> bool {
    let bare = |n: &Network| {
        let mut n = n.clone();
        if let Network::Bridge { tap, .. } | Network::Named { tap, .. } = &mut n {
            *tap = None;
        }
        n
    };
    a.kind() == b.kind() && bare(&a.network) == bare(&b.network) && a.hardware_address == b.hardware_address && (a.mac == b.mac || a.mac.is_none() || b.mac.is_none())
}

/// One that comes from the number of the machine is not written, and says nothing when somebody else changed it. For whoever has to
/// know, each pair that is not the same says it.
fn tell_apart(a: &mut [Card], b: &mut [Card], of: impl Fn(&Card) -> bool) {
    let given = || Some(CardMac { of: 0, address: String::new() });
    for x in a.iter_mut().filter(|x| of(x)) {
        let Some(y) = b.iter_mut().find(|y| y.slot == x.slot) else { continue };
        match (x.mac.is_some(), y.mac.is_some()) {
            (true, false) => y.mac = given(),
            (false, true) => x.mac = given(),
            _ => {}
        }
    }
}

/// What `want` changed of `seen`, over `now`. Where both changed the same in two ways, what is there stays, and it is said.
pub fn settings(seen: &Settings, now: &Settings, want: &Settings) -> (Settings, Joined) {
    let mut j = Joined::default();
    // A new field does not compile until somebody thinks of how it is joined.
    let Settings { name, cores, memory_mib, arch, iso, firmware, boot, secure_boot, tpm, networks, autostart, screen, system, os, tags, note, resources, give_back, nested, processor, folders } = want;
    let mut mine = networks.clone();
    // Those who do not know about slots send as many as they saw, in the same order.
    if mine.len() == seen.networks.len() && mine.iter().all(|c| c.slot.is_none()) {
        mine.iter_mut().zip(&seen.networks).for_each(|(c, s)| c.slot = s.slot);
    }
    // Those who say nothing of which card it is want the one that they saw.
    for c in mine.iter_mut().filter(|c| c.model.is_none()) {
        c.model = seen.networks.iter().find(|s| s.slot.is_some() && s.slot == c.slot).and_then(|s| s.model);
    }
    // A new card of each may have taken the same slot: they are two cards.
    for c in &mut mine {
        let had = |l: &[Card]| l.iter().any(|x| x.slot == c.slot);
        if c.slot.is_some() && !had(&seen.networks) && had(&now.networks) {
            c.slot = None;
        }
    }
    // Only for whoever asks for an address: the node itself may have given another one meanwhile.
    let (mut cards_seen, mut cards_now) = (seen.networks.clone(), now.networks.clone());
    tell_apart(&mut cards_seen, &mut cards_now, |c| mine.iter().any(|m| m.slot == c.slot && m.hardware_address.is_some()));
    let resources = resources.map(|want| {
        let (seen, now) = (seen.resources.unwrap_or_default(), now.resources.unwrap_or_default());
        let Resources { importance, cpu_share, cpu_limit, disk_limit, disk_operations, network_limit, cpu_guaranteed, memory_guaranteed, connection_limit } = want;
        Resources {
            importance: j.one("importance", &seen.importance, &now.importance, &importance),
            cpu_share: j.one("cpu_share", &seen.cpu_share, &now.cpu_share, &cpu_share),
            cpu_limit: j.one("cpu_limit", &seen.cpu_limit, &now.cpu_limit, &cpu_limit),
            disk_limit: j.one("disk_limit", &seen.disk_limit, &now.disk_limit, &disk_limit),
            disk_operations: j.one("disk_operations", &seen.disk_operations, &now.disk_operations, &disk_operations),
            network_limit: j.one("network_limit", &seen.network_limit, &now.network_limit, &network_limit),
            cpu_guaranteed: j.one("cpu_guaranteed", &seen.cpu_guaranteed, &now.cpu_guaranteed, &cpu_guaranteed),
            memory_guaranteed: j.one("memory_guaranteed", &seen.memory_guaranteed, &now.memory_guaranteed, &memory_guaranteed),
            connection_limit: j.one("connection_limit", &seen.connection_limit, &now.connection_limit, &connection_limit),
        }
    });
    let mut done = Settings {
        name: j.one("name", &seen.name, &now.name, name),
        cores: j.one("cores", &seen.cores, &now.cores, cores),
        memory_mib: j.one("memory_mib", &seen.memory_mib, &now.memory_mib, memory_mib),
        // It never changes: if it is another one, it is refused later, with its reason.
        arch: *arch,
        iso: j.one("iso", &seen.iso, &now.iso, iso),
        firmware: j.one("firmware", &seen.firmware, &now.firmware, firmware),
        boot: j.one("boot", &seen.boot, &now.boot, boot),
        secure_boot: j.one("secure_boot", &seen.secure_boot, &now.secure_boot, secure_boot),
        tpm: j.one("tpm", &seen.tpm, &now.tpm, tpm),
        networks: j.list("networks", (&cards_seen, &cards_now, &mine), |c| json!(c.slot), same_card),
        autostart: j.one("autostart", &seen.autostart, &now.autostart, autostart),
        screen: j.one("screen", &seen.screen, &now.screen, screen),
        system: j.one("system", &seen.system, &now.system, system),
        // Without it, it stays as it was.
        os: j.one("os", &seen.os, &now.os, &os.clone().or(seen.os.clone())),
        tags: j.set("tags", &seen.tags, &now.tags, tags),
        note: j.one("note", &seen.note, &now.note, note),
        resources,
        // Without it, it stays as it was.
        give_back: give_back.map(|want| j.one("give_back", &seen.give_back.unwrap_or(false), &now.give_back.unwrap_or(false), &want)),
        nested: nested.map(|want| j.one("nested", &seen.nested.unwrap_or(true), &now.nested.unwrap_or(true), &want)),
        processor: processor.as_ref().map(|want| j.one("processor", &seen.processor().to_string(), &now.processor().to_string(), want)),
        // They have a place of their own. Those that were only sent back stay as they are now.
        folders: folders.clone().filter(|f| Some(f) != seen.folders.as_ref()),
    };
    done.networks.iter_mut().filter(|c| c.mac.as_ref().is_some_and(|m| m.address.is_empty())).for_each(|c| c.mac = None);
    (done, j)
}

pub fn tags(seen: &[String], now: &[String], want: &[String]) -> (Vec<String>, Joined) {
    let mut j = Joined::default();
    (j.set("tags", seen, now, want), j)
}

/// The same for a container. The value of a secret is never shown, so neither is it seen that somebody else changed it.
pub fn container(seen: &BoxSettings, now: &BoxSettings, want: &BoxSettings) -> (BoxSettings, Joined) {
    let mut j = Joined::default();
    let BoxSettings { name, cpu, memory_mib, disk_gib, tasks, command, env, mounts, networks, autostart, restart, protocols, connection_limit } = want;
    // Only one card with NAT, and one in each network.
    let card = |n: &BoxNetwork| match n {
        BoxNetwork::Nat { .. } => json!("NAT"),
        BoxNetwork::Named { network, .. } => json!(network),
    };
    // Its address inside is only written by the node.
    let same = |a: &BoxNetwork, b: &BoxNetwork| match (a, b) {
        (BoxNetwork::Named { network: a, address: x, .. }, BoxNetwork::Named { network: b, address: y, .. }) => (a, x) == (b, y),
        _ => a == b,
    };
    let done = BoxSettings {
        name: j.one("name", &seen.name, &now.name, name),
        cpu: j.one("cpu", &seen.cpu, &now.cpu, cpu),
        memory_mib: j.one("memory_mib", &seen.memory_mib, &now.memory_mib, memory_mib),
        disk_gib: j.one("disk_gib", &seen.disk_gib, &now.disk_gib, disk_gib),
        tasks: j.one("tasks", &seen.tasks, &now.tasks, tasks),
        command: j.one("command", &seen.command, &now.command, command),
        env: j.list("env", (&seen.env, &now.env, env), |e: &Env| json!(e.name), |a, b| a == b),
        mounts: j.list("mounts", (&seen.mounts, &now.mounts, mounts), |m| json!(m.volume), |a, b| a == b),
        networks: j.list("networks", (&seen.networks, &now.networks, networks), card, same),
        autostart: j.one("autostart", &seen.autostart, &now.autostart, autostart),
        restart: j.one("restart", &seen.restart, &now.restart, restart),
        protocols: j.one("protocols", &seen.protocols, &now.protocols, protocols),
        connection_limit: j.one("connection_limit", &seen.connection_limit, &now.connection_limit, connection_limit),
    };
    (done, j)
}

pub fn folders(seen: &[SharedFolder], now: &[SharedFolder], want: &[SharedFolder]) -> (Vec<SharedFolder>, Joined) {
    let mut j = Joined::default();
    let done = j.list("folders", (seen, now, want), |f| json!(f.name), |a, b| a == b);
    (done, j)
}

/// How the audit log calls it: `memory_mib`, `networks 1`, `tags web`.
pub fn mark(field: &str, of: &Value) -> String {
    match of {
        Value::Null => field.into(),
        Value::String(s) => format!("{field} {s}"),
        of => format!("{field} {of}"),
    }
}

/// What is not the same in two of them. For the audit log, that says who changed what.
pub fn changed(before: &Settings, after: &Settings) -> Vec<String> {
    let (mut before, mut after) = (before.clone(), after.clone());
    for s in [&mut before, &mut after] {
        s.resources = Some(s.resources.unwrap_or_default());
        s.give_back = Some(s.give_back.unwrap_or(false));
        s.nested = Some(s.nested.unwrap_or(true));
        s.processor = Some(s.processor().to_string());
    }
    tell_apart(&mut before.networks, &mut after.networks, |_| true);
    // As if whoever looks had touched nothing: all that is different is of somebody else.
    let (_, j) = settings(&before, &after, &before);
    let had = before.folders.as_deref().unwrap_or_default();
    let (_, f) = folders(had, after.folders.as_deref().unwrap_or_default(), had);
    marks(j.theirs.iter().chain(&f.theirs))
}

pub(crate) fn marks<'a>(all: impl IntoIterator<Item = &'a Theirs>) -> Vec<String> {
    all.into_iter().map(|t| mark(t.field, &t.of)).collect()
}

pub fn changed_container(before: &BoxSettings, after: &BoxSettings) -> Vec<String> {
    marks(&container(before, after, before).1.theirs)
}

pub fn changed_tags(before: &[String], after: &[String]) -> Vec<String> {
    marks(&tags(before, after, before).1.theirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Settings {
        serde_json::from_value(json!({ "name": "web", "cores": 1, "memory_mib": 1024, "tags": ["a", "b"], "networks": [
            { "slot": 0, "mode": "user", "forwards": [{ "host": 2222, "guest": 22 }] }, { "slot": 1, "mode": "named", "network": "lan" }] })).unwrap()
    }

    fn with(change: impl FnOnce(&mut Settings)) -> Settings {
        let mut s = base();
        change(&mut s);
        s
    }

    fn fields(j: &Joined) -> (Vec<&str>, Vec<&str>) {
        (j.theirs.iter().map(|t| t.field).collect(), j.clashes.iter().map(|c| c.field).collect())
    }

    #[test]
    fn both_changes_stay_when_they_are_of_different_things() {
        let (seen, now) = (base(), with(|s| (s.memory_mib, s.tags) = (2048, vec!["a".into(), "c".into()])));
        let want = with(|s| (s.note, s.tags) = ("ask Ana".into(), vec!["b".into(), "a".into(), "d".into()]));
        let (s, j) = settings(&seen, &now, &want);
        assert_eq!((s.memory_mib, s.note.as_str(), s.tags), (2048, "ask Ana", vec!["a".to_string(), "c".into(), "d".into()]));
        assert_eq!(fields(&j), (vec!["memory_mib", "tags", "tags"], vec![]));
        assert_eq!((&j.theirs[1].of, &j.theirs[1].now, &j.theirs[2].of, &j.theirs[2].now), (&json!("c"), &json!("c"), &json!("b"), &Value::Null));
        // Nobody else touched it: exactly what was asked for, also the order.
        let (s, j) = settings(&seen, &seen, &want);
        assert_eq!((s, fields(&j)), (want, (vec![], vec![])));
    }

    #[test]
    fn what_both_changed_is_said_and_stays_as_it_is() {
        let (now, want) = (with(|s| (s.cores, s.memory_mib) = (4, 2048)), with(|s| (s.cores, s.memory_mib) = (2, 2048)));
        let (s, j) = settings(&base(), &now, &want);
        assert_eq!((s.cores, s.memory_mib), (4, 2048), "the same change of both is no clash");
        assert_eq!(j.clashes, [Clash { field: "cores", of: Value::Null, seen: json!(1), theirs: json!(4), mine: json!(2) }]);
        assert_eq!(j.why_not().unwrap(), "Nothing was saved, because somebody else changed the same in the meantime: processor");
        // Once it was shown, it is saved as it is wanted.
        assert_eq!(settings(&now, &now, &want).0.cores, 2);
    }

    #[test]
    fn the_cards_are_joined_one_by_one() {
        let lan = |s: &mut Settings, network: &str| s.networks[1].network = Network::Named { network: network.into(), addresses: vec![], any_address: false, dhcp_server: false, tap: None };
        let new = || Card { slot: None, mac: None, hardware_address: None, seat: None, model: None, network: Network::default() };
        let slots = |s: &Settings| s.networks.iter().map(|c| c.slot).collect::<Vec<_>>();
        // Each changes another card, and adds one.
        let now = with(|s| { lan(s, "dmz"); s.networks.push(Card { slot: Some(2), ..new() }); });
        let want = with(|s| { s.networks[0].network = Network::User { forwards: vec![] }; s.networks.push(new()); });
        let (s, j) = settings(&base(), &now, &want);
        assert_eq!((slots(&s), fields(&j)), (vec![Some(0), Some(1), Some(2), None], (vec!["networks", "networks"], vec![])));
        assert_eq!((&s.networks[0], &s.networks[1]), (&want.networks[0], &now.networks[1]));
        // The new one, sent with the slot that the other took, is still another card.
        let numbered = with(|s| s.networks.push(Card { slot: Some(2), network: Network::Bridge { bridge: "br0".into(), tap: None }, ..new() }));
        assert_eq!(slots(&settings(&base(), &now, &numbered).0), [Some(0), Some(1), Some(2), None]);
        // The same card: another network of each, and one that takes it away while the other changes it.
        for want in [with(|s| lan(s, "office")), with(|s| drop(s.networks.pop()))] {
            let (s, j) = settings(&base(), &now, &want);
            assert_eq!((fields(&j).1, &j.clashes[0].of, &s.networks[1]), (vec!["networks"], &json!(1), &now.networks[1]));
        }
        let gone = with(|s| drop(s.networks.pop()));
        let (s, j) = settings(&base(), &gone, &with(|s| lan(s, "office")));
        assert_eq!((slots(&s), &j.clashes[0].theirs), (vec![Some(0)], &Value::Null));
        let (s, j) = settings(&base(), &gone, &with(|s| s.cores = 2));
        assert_eq!((slots(&s), fields(&j)), (vec![Some(0)], (vec!["networks"], vec![])));
        // Which card it is counts too, and saying nothing of it is not a change.
        use crate::model::CardModel::{E1000, Virtio};
        let model = |m| with(|s| s.networks[0].model = m);
        assert_eq!(settings(&base(), &base(), &model(Some(E1000))).0.networks[0].model, Some(E1000));
        let (s, j) = settings(&base(), &model(Some(E1000)), &base());
        assert_eq!((s.networks[0].model, fields(&j)), (Some(E1000), (vec!["networks"], vec![])));
        let (s, j) = settings(&model(Some(E1000)), &base(), &base());
        assert_eq!((s.networks[0].model, fields(&j)), (None, (vec!["networks"], vec![])), "somebody made it the fast one meanwhile");
        assert_eq!(settings(&model(Some(E1000)), &model(Some(E1000)), &model(Some(Virtio))).0.networks[0].model, Some(Virtio));
        // With another address it is another card for its system, although its network is the same.
        let address = |a: &str| with(|s| s.networks[0].mac = Some(crate::model::CardMac { of: 1, address: a.into() }));
        let mut ports = address("a");
        ports.networks[0].network = Network::User { forwards: vec![] };
        assert_eq!(fields(&settings(&address("a"), &address("b"), &ports).1).1, ["networks"]);
        // The page never sends the address back, and that changes nothing.
        assert_eq!(fields(&settings(&address("a"), &address("b"), &base()).1), (vec!["networks"], vec![]));
        // One is asked for: it is a change, and a clash if somebody else changed it meanwhile, also from or to the one that comes from its number.
        let asks = with(|s| s.networks[0].hardware_address = Some("c".into()));
        let (s, j) = settings(&base(), &base(), &asks);
        assert_eq!((s.networks[0].hardware_address.as_deref(), fields(&j)), (Some("c"), (vec![], vec![])));
        for (seen, now) in [(base(), address("a")), (address("a"), base()), (address("a"), address("b"))] {
            let (s, j) = settings(&seen, &now, &asks);
            assert_eq!((fields(&j), &s.networks[0].mac), ((vec![], vec!["networks"]), &now.networks[0].mac));
        }
        assert_eq!(fields(&settings(&base(), &address("a"), &base()).1), (vec![], vec![]), "the node itself may have given it");
        assert_eq!((changed(&base(), &address("a")).len(), changed(&address("a"), &base()).len(), changed(&address("a"), &address("a")).len()), (1, 1, 0));
        // Somebody who knows nothing of slots.
        let old = with(|s| { lan(s, "office"); s.networks.iter_mut().for_each(|c| c.slot = None); });
        let ports = with(|s| s.networks[0].network = Network::User { forwards: vec![] });
        let (s, j) = settings(&base(), &ports, &old);
        assert_eq!((slots(&s), fields(&j).1), (vec![Some(0), Some(1)], vec![]));
        assert!(matches!(&s.networks[1].network, Network::Named { network, .. } if network == "office"));
    }

    #[test]
    fn what_does_not_come_stays_as_it_is_now() {
        let (now, want) = (with(|s| (s.give_back, s.folders) = (Some(true), Some(vec![]))), with(|s| s.cores = 2));
        let (s, j) = settings(&base(), &now, &want);
        assert_eq!((s.give_back, s.resources, s.folders, fields(&j)), (None, None, None, (vec![], vec![])));
        // Of the resources, each one by itself.
        let limits = |cpu, disk| with(|s| s.resources = Some(Resources { cpu_limit: cpu, disk_limit: disk, ..Default::default() }));
        let (s, j) = settings(&base(), &limits(Some(100), None), &limits(None, Some(5)));
        assert_eq!((s.resources, fields(&j)), (limits(Some(100), Some(5)).resources, (vec!["cpu_limit"], vec![])));
        assert_eq!(changed(&base(), &limits(Some(100), Some(5))), ["cpu_limit", "disk_limit"]);
        assert!(changed(&base(), &base()).is_empty());
    }

    #[test]
    fn containers_too() {
        let base = |more: Value| -> BoxSettings {
            let mut v = json!({ "name": "web", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "env": [{ "name": "A", "value": "1" }, { "name": "KEY", "secret": true }],
                "networks": [{ "mode": "nat" }, { "mode": "named", "network": "lan", "mac": "x" }] });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            serde_json::from_value(v).unwrap()
        };
        let seen = base(json!({}));
        let now = base(json!({ "memory_mib": 128, "env": [{ "name": "A", "value": "2" }, { "name": "KEY", "secret": true }, { "name": "B", "value": "" }] }));
        // The address of its card does not come back, and its secret is another one.
        let want = base(json!({ "cpu": 200, "env": [{ "name": "A", "value": "1" }, { "name": "KEY", "value": "new", "secret": true }], "networks": [{ "mode": "named", "network": "lan" }] }));
        let (s, j) = container(&seen, &now, &want);
        assert_eq!((s.cpu, s.memory_mib, s.networks.len(), fields(&j)), (200, 128, 1, (vec!["memory_mib", "env", "env"], vec![])));
        assert_eq!(s.env.iter().map(|e| (e.name.as_str(), e.value.as_deref())).collect::<Vec<_>>(), [("A", Some("2")), ("KEY", Some("new")), ("B", Some(""))]);
        assert_eq!(changed_container(&seen, &want), ["cpu", "env KEY", "networks NAT"]);
        let other = base(json!({ "env": [{ "name": "A", "value": "3" }, { "name": "KEY", "secret": true }] }));
        let (_, j) = container(&seen, &now, &other);
        assert_eq!((fields(&j).1, j.why_not().unwrap()), (vec!["env"], "Nothing was saved, because somebody else changed the same in the meantime: variable A".into()));
    }

    #[test]
    fn folders_go_by_their_name() {
        let f = |name: &str, write| SharedFolder { name: name.into(), write };
        let (done, j) = folders(&[f("a", false)], &[f("a", false), f("b", false)], &[f("a", true), f("c", false)]);
        assert_eq!((done, fields(&j)), (vec![f("a", true), f("b", false), f("c", false)], (vec!["folders"], vec![])));
        let (done, j) = folders(&[f("a", false)], &[f("a", true)], &[]);
        assert_eq!((done, fields(&j).1), (vec![f("a", true)], vec!["folders"]));
        // Added by both, and only by one to write in it.
        assert_eq!(fields(&folders(&[], &[f("a", false)], &[f("a", true)]).1).1, ["folders"]);
    }
}
