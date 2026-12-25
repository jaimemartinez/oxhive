//! Two cards for the way to the node, in a folder with a made up systemd-networkd.
#![cfg(target_os = "linux")]

use oxhive_keeper::engine::Keeper;
use oxhive_keeper::host::Host;
use oxhive_keeper::proto::{Cards, Change, Fault, Pending, Result, Road, Step, Thing, Want};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const NET: &str = "/etc/systemd/network";
const INSTALLED: &str = "[Match]\nPermanentMACAddress=02:00:00:00:00:01\nType=ether\n\n[Network]\nAddress=192.0.2.10/24\nGateway=192.0.2.1\nDNS=192.0.2.1\n";
const NONE: Want = Want { ntp: vec![], dns: vec![], ksm: None };

struct Node {
    dir: PathBuf,
    k: Keeper,
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// With the files of the group there, the address is on it, unless `$D/deaf` says that the new card has no cable or
/// `$D/lost` that nobody gave the address.
const SYSTEMCTL: &str = r#"
case $1 in
show) echo LoadState=loaded; [ ! -e "$D/other-program" ] && echo ActiveState=active || echo ActiveState=inactive; echo UnitFileState=enabled ;;
reload) echo reload >>"$D/calls"; B="$D/root/proc/net/bonding/oxnode0"; C="$D/root/sys/class/net"
  if [ -e "$N/05-oxhive-node.netdev" ] && [ -e "$N/04-oxhive-node-1.network" ]; then
    cp "$D/two.json" "$D/links.json"; [ ! -e "$D/lost" ] || cp "$D/lost" "$D/links.json"
    mkdir -p "$D/root/proc/net/bonding" "$C/oxnode0"; mkdir -p "$C/eno1/upper_oxnode0" "$C/eno2/upper_oxnode0"
    up=up; act=eno2; [ ! -e "$D/deaf" ] || { up=down; act=eno1; }
    printf 'Bonding Mode: fault-tolerance (active-backup)\nPrimary Slave: eno2 (primary_reselect always)\nCurrently Active Slave: %s\nMII Status: up\n\nSlave Interface: eno2\nMII Status: %s\n\nSlave Interface: eno1\nMII Status: up\n' $act $up >"$B"
  else
    cp "$D/one.json" "$D/links.json"; rm -rf "$C/eno1/upper_oxnode0"
    # As the real one: it lets go of the card that has other settings, and forgets the other one inside.
    [ ! -e "$B" ] || printf 'Bonding Mode: fault-tolerance (active-backup)\nCurrently Active Slave: eno2\nMII Status: up\n\nSlave Interface: eno2\nMII Status: up\n' >"$B"
  fi ;;
esac
"#;
const IP: &str = r#"echo "ip $*" >>"$D/calls"; rm -rf "$D/root/sys/class/net/oxnode0" "$D/root/sys/class/net/eno2/upper_oxnode0" "$D/root/proc/net/bonding/oxnode0""#;

fn link(name: &str, last: u8, address: Option<u8>, file: Option<&str>) -> Value {
    let mut v = json!({ "Name": name, "Type": if name == "oxnode0" { "bond" } else { "ether" }, "HardwareAddress": [2, 0, 0, 0, 0, last], "Addresses": [{ "Family": 10, "Address": [254, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, last], "PrefixLength": 64, "ConfigSource": "foreign", "ScopeString": "link" }] });
    if name != "oxnode0" {
        v["PermanentHardwareAddress"] = json!([2, 0, 0, 0, 0, last]);
    }
    if let Some(a) = address {
        v["Addresses"].as_array_mut().unwrap().push(json!({ "Family": 2, "Address": [192, 0, 2, a], "PrefixLength": 24, "ConfigSource": "static", "ScopeString": "global" }));
        v["Routes"] = json!([{ "Family": 2, "Destination": [0, 0, 0, 0], "DestinationPrefixLength": 0, "Gateway": [192, 0, 2, 1], "ConfigSource": "static" }]);
    }
    if let Some(f) = file {
        v["NetworkFile"] = format!("{NET}/{f}").into();
    }
    v
}

impl Node {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-way-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        let n = Self { k: Keeper { host: Host { root: dir.join("root"), tools: Some(dir.join("tools")) }, dir: dir.join("data") }, dir };
        for (tool, text) in [("systemctl", SYSTEMCTL), ("networkctl", "cat \"$D/links.json\""), ("ip", IP)] {
            let p = n.dir.join("tools").join(tool);
            std::fs::write(&p, format!("#!/bin/sh\nD='{}'\nN=\"$D/root{NET}\"\n{text}\n", n.dir.display())).unwrap();
            std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
        }
        n.put(&format!("{NET}/10-oxhive.network"), INSTALLED);
        for (c, up) in [("eno1", "1"), ("eno2", "1"), ("eno3", "0")] {
            n.put(&format!("/sys/class/net/{c}/device/vendor"), "");
            n.put(&format!("/sys/class/net/{c}/carrier"), up);
            n.put(&format!("/sys/class/net/{c}/speed"), "1000\n");
        }
        n.said("one", json!([link("eno1", 1, Some(10), Some("10-oxhive.network")), link("eno2", 2, None, None), link("eno3", 3, None, None)]));
        n.said("links", json!([link("eno1", 1, Some(10), Some("10-oxhive.network")), link("eno2", 2, None, None), link("eno3", 3, None, None)]));
        n.said("two", json!([link("eno1", 1, None, Some("04-oxhive-node-1.network")), link("eno2", 2, None, Some("04-oxhive-node-2.network")), link("eno3", 3, None, None), link("oxnode0", 1, Some(10), Some("05-oxhive-node.network"))]));
        n
    }

    fn said(&self, name: &str, links: Value) {
        std::fs::write(self.dir.join(format!("{name}.json")), json!({ "Interfaces": links }).to_string()).unwrap();
    }

    fn put(&self, path: &str, text: &str) {
        let p = self.k.host.at(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn road(&self) -> Road {
        self.k.look(&NONE).unwrap().way.unwrap()
    }

    fn show(&self, with: &str) -> Result<Change> {
        self.k.show(Thing::Way, &["way.cards".into()], &NONE, &[], Some(&Cards { card: "eno1".into(), with: with.into() }))
    }

    fn make(&self, c: &Change) -> Result<Option<Pending>> {
        self.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&Cards { card: "eno1".into(), with: "eno2".into() }), &c.sum, 60, None, "ana", &|_| Ok(()))
    }

    fn files(&self) -> Vec<String> {
        self.k.host.list(NET, &[""]).iter().map(|p| p.rsplit('/').next().unwrap().to_string()).collect()
    }
}

fn refused<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(Fault::Refused(e)) => e,
        r => panic!("not refused: {r:?}"),
    }
}

#[test]
fn the_new_card_comes_in_and_the_node_keeps_its_address() {
    let n = Node::new("whole");
    let r = n.road();
    assert_eq!((r.card.as_deref(), r.addresses.join(" ").as_str(), r.why_not, r.group.len()), (Some("eno1"), "192.0.2.10/24", None, 0));
    assert_eq!(r.others.iter().map(|c| (c.name.as_str(), c.speed, c.why_not.is_none())).collect::<Vec<_>>(), [("eno2", Some(1000), true), ("eno3", Some(1000), false)]);
    assert!(!n.k.look(&NONE).unwrap().points.iter().any(|p| p.id.starts_with("way.")), "one card is not wrong");

    let c = n.show("eno2").unwrap();
    // The card of today goes in the last.
    let paths: Vec<_> = c.steps.iter().map(|s| match s { Step::File { path, before: None, .. } => path.rsplit('/').next().unwrap(), s => panic!("{s:?}") }).collect();
    assert_eq!(paths, ["05-oxhive-node.netdev", "05-oxhive-node.network", "04-oxhive-node-2.network", "04-oxhive-node-1.network"]);
    let p = n.make(&c).unwrap().expect("it waits");
    assert_eq!(p.through, ["192.0.2.10".parse::<std::net::IpAddr>().unwrap()]);
    let text = |f: &str| n.k.host.text(&format!("{NET}/{f}"));
    assert!(text("05-oxhive-node.network").ends_with("[Match]\nName=oxnode0\n\n[Network]\nAddress=192.0.2.10/24\nGateway=192.0.2.1\nDNS=192.0.2.1\n"));
    assert!(text("05-oxhive-node.netdev").contains("MACAddress=02:00:00:00:00:01\n") && text("04-oxhive-node-2.network").contains("PermanentMACAddress=02:00:00:00:00:02\n"));
    assert_eq!(text("10-oxhive.network"), INSTALLED);
    n.k.confirm(&p.id, "ana").unwrap();

    let r = n.road();
    assert_eq!((r.active.as_deref(), r.group.len(), r.card.as_deref()), (Some("eno2"), 2, Some("oxnode0")));
    let point = || n.k.look(&NONE).unwrap().points.into_iter().find(|p| p.id == "way.cards").unwrap();
    assert_eq!((point().good, point().is.as_str()), (Some(true), "eno2 works, eno1 waits"));
    assert!(refused(n.show("eno2")).contains("already"));
    // One cable less is told, though the node answers.
    let bond = n.k.host.text("/proc/net/bonding/oxnode0");
    n.put("/proc/net/bonding/oxnode0", &bond.replace("eno1\nMII Status: up", "eno1\nMII Status: down"));
    assert_eq!((point().good, point().is.as_str(), point().fix), (Some(false), "Without a cable: eno1", false));
    assert!(refused(n.k.show_back(Thing::Way)).contains("eno1 has no cable"), "it would be the only way");
    n.put("/proc/net/bonding/oxnode0", &bond);

    // To undo it has to be confirmed too, and leaves nothing.
    let c = n.k.show_back(Thing::Way).unwrap();
    assert!(c.guarded && matches!(&c.steps[0], Step::File { path, after: None, .. } if path.ends_with("04-oxhive-node-1.network")));
    let p = n.k.back(Thing::Way, &c.sum, 60, None, "ana", &|_| Ok(())).unwrap().expect("it waits");
    assert_eq!(p.through.len(), 1);
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!((n.files(), n.road().card.as_deref()), (vec!["10-oxhive.network".to_string()], Some("eno1")));
    assert!(!n.k.host.exists("/sys/class/net/oxnode0"), "the group is taken away at once");
    n.make(&n.show("eno2").unwrap()).unwrap().expect("and it can be made again");
}

#[test]
fn what_does_not_arrive_is_put_back() {
    for (name, why) in [("deaf", "eno2 has no cable"), ("lost", "does not have the address 192.0.2.10/24")] {
        let n = Node::new(name);
        let without = json!([link("eno1", 1, None, None), link("eno2", 2, None, None), link("oxnode0", 1, None, None)]);
        std::fs::write(n.dir.join(name), json!({ "Interfaces": without }).to_string()).unwrap();
        let e = n.make(&n.show("eno2").unwrap()).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
        assert_eq!((n.files().len(), n.road().card.as_deref()), (1, Some("eno1")), "{name}");
    }
    // And what nobody confirmed.
    let n = Node::new("expired");
    let p = n.make(&n.show("eno2").unwrap()).unwrap().unwrap();
    n.k.drop_it(&p.id, "ana").unwrap();
    assert_eq!((n.files().len(), n.road().card.as_deref()), (1, Some("eno1")));
    assert!(!n.k.host.exists("/sys/class/net/oxnode0") && n.show("eno2").is_ok());
}

/// In a cluster, whoever knows it says that the node is reached. If nobody does, not even a person is waited for.
#[test]
fn it_is_undone_in_seconds_if_its_cluster_does_not_reach_it() {
    let n = Node::new("within");
    let make = |within| {
        let c = n.show("eno2").unwrap();
        n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&Cards { card: "eno1".into(), with: "eno2".into() }), &c.sum, 60, within, "ana", &|_| Ok(()))
    };
    assert!(matches!(make(Some(1)), Err(Fault::Refused(_))) && matches!(make(Some(600)), Err(Fault::Refused(_))));
    let began = std::time::Instant::now();
    let p = make(Some(4)).unwrap().unwrap();
    assert!(p.seconds <= 4 && matches!(n.k.confirm(&p.id, "ana"), Err(Fault::Refused(_))), "{p:?}");
    n.k.watch(&p.id).unwrap();
    assert!((3..8).contains(&began.elapsed().as_secs()), "{:?}", began.elapsed());
    assert_eq!((n.files().len(), n.road().card.as_deref()), (1, Some("eno1")));
    assert!(n.k.reached(&p.id).is_err(), "it is too late");
    // It is reached: then a person has the time that was asked for.
    let p = make(Some(10)).unwrap().unwrap();
    let after = n.k.reached(&p.id).unwrap();
    assert!((55..=60).contains(&after.seconds) && n.k.reached(&p.id).is_ok(), "{after:?}");
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!(n.files().len(), 5);
}

/// Whoever gives the address may take a minute, and with a fixed one there is nobody to wait for.
#[test]
fn it_is_waited_for_when_somebody_gives_the_address() {
    let n = Node::new("given");
    let fixed = n.show("eno2").unwrap();
    n.put(&format!("{NET}/10-oxhive.network"), "[Match]\nPermanentMACAddress=02:00:00:00:00:01\nType=ether\n\n[Network]\nDHCP=yes\n\n[DHCPv4]\nClientIdentifier=mac\n");
    let given = n.show("eno2").unwrap();
    assert!(given.patience().as_secs() >= 65 && fixed.patience().as_secs() == 20);
    assert!(given.warnings.iter().any(|w| w.contains("given its address")) && !fixed.warnings.iter().any(|w| w.contains("given its address")));
    let group = given.steps.iter().find_map(|s| match s { Step::File { path, after: Some(t), .. } if path.ends_with("05-oxhive-node.network") => Some(t), _ => None }).unwrap();
    assert!(group.contains("DHCP=yes") && group.contains("[DHCPv4]\nClientIdentifier=mac"), "{group}");
}

#[test]
fn only_what_the_installer_wrote_is_touched() {
    let n = Node::new("others");
    assert!(refused(n.show("eno3")).contains("no cable") && refused(n.show("eno9")).contains("not a card"));
    let is = |why: &str| { let r = n.road(); assert!(r.why_not.as_ref().is_some_and(|w| w.contains(why)), "{why}: {r:?}"); refused(n.show("eno2")) };
    n.put("/sys/class/net/eno1/upper_oxv-lan/x", "");
    is("oxv-lan");
    std::fs::remove_dir_all(n.k.host.at("/sys/class/net/eno1/upper_oxv-lan")).unwrap();
    for (text, why) in [
        (INSTALLED.replace("DNS=", "VLAN="), "VLAN"),
        (format!("{INSTALLED}\n[Bridge]\nCost=1\n"), "[Bridge]"),
        (INSTALLED.replace("Type=ether", "Name=en*"), "does not say one card"),
        (INSTALLED.replace("00:01", "00:09"), "not in this node"),
    ] {
        n.put(&format!("{NET}/10-oxhive.network"), &text);
        is(why);
    }
    n.put(&format!("{NET}/10-oxhive.network"), INSTALLED);
    n.put(&format!("{NET}/10-oxhive.network.d/more.conf"), "");
    is("added settings");
    std::fs::remove_dir_all(n.k.host.at(&format!("{NET}/10-oxhive.network.d"))).unwrap();
    std::fs::write(n.dir.join("other-program"), "").unwrap();
    is("another program");
    std::fs::remove_file(n.dir.join("other-program")).unwrap();
    // It is as it was, but the second card has something already.
    n.put("/sys/class/net/eno2/upper_br0/x", "");
    assert!(n.road().why_not.is_none() && refused(n.show("eno2")).contains("br0"));
}
