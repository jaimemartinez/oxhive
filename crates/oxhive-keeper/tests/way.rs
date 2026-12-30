//! Two cards for the way to the node, in a folder with a made up systemd-networkd.
#![cfg(target_os = "linux")]

use oxhive_keeper::engine::Keeper;
use oxhive_keeper::host::Host;
use oxhive_keeper::proto::{Cards, Change, Fault, Mode, Pending, Result, Road, Step, Thing, Want};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const NET: &str = "/etc/systemd/network";
const INSTALLED: &str = "[Match]\nPermanentMACAddress=02:00:00:00:00:01\nType=ether\n\n[Network]\nAddress=192.0.2.10/24\nGateway=192.0.2.1\nDNS=192.0.2.1\n";
const NONE: Want = Want { ntp: vec![], dns: vec![], ksm: None, zone: None };

struct Node {
    dir: PathBuf,
    k: Keeper,
    mode: Mode,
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
  if [ -e "$N/05-oxhive-node.netdev" ] && [ -e "$N/04-oxhive-node-1.network" ] && [ -e "$N/04-oxhive-node-2.network" ]; then
    cp "$D/two.json" "$D/links.json"; [ ! -e "$D/lost" ] || cp "$D/lost" "$D/links.json"
    mkdir -p "$D/root/proc/net/bonding" "$C/oxnode0"; mkdir -p "$C/eno1/upper_oxnode0" "$C/eno2/upper_oxnode0"
    up=up; act=eno2; [ ! -e "$D/deaf" ] || { up=down; act=eno1; }
    if grep -q 802.3ad "$N/05-oxhive-node.netdev"; then cp "$D/$(cat "$D/switch")" "$B"
      # As the real one: a card that somebody else took out of this group is inside for it, so it does not put it in.
      [ ! -e "$D/forgot" ] || { rm -rf "$C/eno2/upper_oxnode0"; awk -v RS= -v ORS='\n\n' 'index($0, "Slave Interface: eno2") != 1' "$B" >"$B.new"; mv "$B.new" "$B"; }
    else
    printf 'Bonding Mode: fault-tolerance (active-backup)\nPrimary Slave: eno2 (primary_reselect always)\nCurrently Active Slave: %s\nMII Status: up\n\nSlave Interface: eno2\nMII Status: %s\n\nSlave Interface: eno1\nMII Status: up\n' $act $up >"$B"; fi
  elif [ -e "$N/05-oxhive-node.netdev" ] && [ -e "$N/04-oxhive-node-1.network" ]; then
    mkdir -p "$D/root/proc/net/bonding" "$C/oxnode0" "$C/eno1/upper_oxnode0"; [ -e "$B" ] || sed '/^Slave Interface: eno2/,/^Slave Interface/{/^Slave Interface: eno1/!d}' "$D/said" >"$B"
    # Of the card without a file it says nothing, so whoever did not take it out before finds it inside.
    cp "$D/alone.json" "$D/links.json"
  else
    cp "$D/one.json" "$D/links.json"; rm -rf "$C/eno1/upper_oxnode0"
    # As the real one: it lets go of the card that has other settings, and forgets the other one inside.
    [ ! -e "$B" ] || printf 'Bonding Mode: fault-tolerance (active-backup)\nCurrently Active Slave: eno2\nMII Status: up\n\nSlave Interface: eno2\nMII Status: up\n' >"$B"
  fi ;;
esac
"#;
const IP: &str = r#"echo "ip $*" >>"$D/calls"; B="$D/root/proc/net/bonding/oxnode0"
C="$D/root/sys/class/net"
case "$*" in *down) exit ;; *"master oxnode0") mkdir -p "$C/$4/upper_oxnode0"; cp "$D/$(cat "$D/switch")" "$B"; exit ;;
*nomaster) touch "$D/forgot"; rm -rf "$D/root/sys/class/net/$4/upper_oxnode0"; awk -v RS= -v ORS='\n\n' -v c="Slave Interface: $4" 'index($0, c) != 1' "$B" >"$B.new"; mv "$B.new" "$B"; exit ;; esac; rm -rf "$D/forgot" "$D/root/sys/class/net/oxnode0" "$D/root/sys/class/net/eno2/upper_oxnode0" "$D/root/proc/net/bonding/oxnode0""#;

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
        let n = Self { k: Keeper { host: Host { root: dir.join("root"), tools: Some(dir.join("tools")) }, dir: dir.join("data") }, dir, mode: Mode::Backup };
        for (tool, text) in [("systemctl", SYSTEMCTL), ("networkctl", "[ \"$1\" != reconfigure ] || { echo \"again $2\" >>\"$D/calls\"; [ ! -e \"$D/late\" ] || cp \"$D/two.json\" \"$D/links.json\"; exit; }; cat \"$D/links.json\""), ("ip", IP)] {
            let p = n.dir.join("tools").join(tool);
            std::fs::write(&p, format!("#!/bin/sh\nD='{}'\nN=\"$D/root{NET}\"\n{text}\n", n.dir.display())).unwrap();
            std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
        }
        n.put(&format!("{NET}/10-oxhive.network"), INSTALLED);
        for (c, up) in [("eno1", "1"), ("eno2", "1"), ("eno3", "0")] {
            n.put(&format!("/sys/class/net/{c}/device/vendor"), "");
            n.put(&format!("/sys/class/net/{c}/carrier"), up);
            n.put(&format!("/sys/class/net/{c}/speed"), "1000\n");
            n.put(&format!("/sys/class/net/{c}/duplex"), "full\n");
        }
        n.said("one", json!([link("eno1", 1, Some(10), Some("10-oxhive.network")), link("eno2", 2, None, None), link("eno3", 3, None, None)]));
        n.said("links", json!([link("eno1", 1, Some(10), Some("10-oxhive.network")), link("eno2", 2, None, None), link("eno3", 3, None, None)]));
        n.said("two", json!([link("eno1", 1, None, Some("04-oxhive-node-1.network")), link("eno2", 2, None, Some("04-oxhive-node-2.network")), link("eno3", 3, None, None), link("oxnode0", 1, Some(10), Some("05-oxhive-node.network"))]));
        n.said("alone", json!([link("eno1", 1, None, Some("04-oxhive-node-1.network")), link("eno2", 2, None, None), link("eno3", 3, None, None), link("oxnode0", 1, Some(10), Some("05-oxhive-node.network"))]));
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
        self.k.show(Thing::Way, &["way.cards".into()], &NONE, &[], Some(&Cards { card: "eno1".into(), with: with.into(), mode: self.mode }))
    }

    fn make(&self, c: &Change) -> Result<Option<Pending>> {
        self.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&Cards { card: "eno1".into(), with: "eno2".into(), mode: self.mode }), &c.sum, 60, None, "ana", &|_| Ok(()))
    }

    /// Whoever manages the switch takes the port of the card out of the group, and then the group goes.
    fn leave_the_group(&self) {
        let zero = "00:00:00:00:00:00";
        let said = lacp(zero, [("eno1", "1", zero, 71, 1), ("none", "2", zero, 71, 1)]);
        self.put("/proc/net/bonding/oxnode0", said.split("\nSlave Interface: none").next().unwrap());
        let c = self.k.show_back(Thing::Way).unwrap();
        let p = self.k.back(Thing::Way, &c.sum, 60, None, "ana", &|_| Ok(())).unwrap().expect("it waits");
        self.k.confirm(&p.id, "ana").unwrap();
        assert_eq!((self.files().len(), self.road().card.as_deref()), (1, Some("eno1")));
        assert!(!self.k.host.exists("/sys/class/net/oxnode0") && self.k.show_back(Thing::Way).is_err());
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
    // The new card comes out before the one of today, so the two never speak with the same MAC.
    let calls = std::fs::read_to_string(n.dir.join("calls")).unwrap();
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["reload", "ip link set dev eno2 nomaster", "reload", "ip link delete dev oxnode0 type bond"]);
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
    // What it asked for the address with was lost.
    let n = Node::new("asked-anew");
    let without = json!([link("eno1", 1, None, None), link("eno2", 2, None, None), link("oxnode0", 1, None, None)]);
    for f in ["lost", "late"] {
        std::fs::write(n.dir.join(f), json!({ "Interfaces": without }).to_string()).unwrap();
    }
    n.put(&format!("{NET}/10-oxhive.network"), &INSTALLED.replace("Address=192.0.2.10/24\nGateway=192.0.2.1\n", "DHCP=yes\n"));
    let given = |file| { let mut l = link("eno1", 1, Some(10), Some(file)); l["Addresses"][1]["ConfigSource"] = "DHCPv4".into(); l };
    n.said("links", json!([given("10-oxhive.network"), link("eno2", 2, None, None), link("eno3", 3, None, None)]));
    let began = std::time::Instant::now();
    n.make(&n.show("eno2").unwrap()).unwrap().expect("it asked again");
    assert!(began.elapsed() < std::time::Duration::from_secs(5), "{:?}", began.elapsed());
    assert_eq!(std::fs::read_to_string(n.dir.join("calls")).unwrap().matches("again oxnode0").count(), 1);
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
        n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&Cards { card: "eno1".into(), with: "eno2".into(), mode: n.mode }), &c.sum, 60, within, "ana", &|_| Ok(()))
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

/// What the kernel says of a group of LACP, with what the switch says at each card: its group, who it is and how both are.
fn lacp(partner: &str, cards: [(&str, &str, &str, u16, u16); 2]) -> String {
    let one = |(name, id, who, mine, theirs): (&str, &str, &str, u16, u16)| format!("\nSlave Interface: {name}\nMII Status: up\nSpeed: 1000 Mbps\nDuplex: full\nPermanent HW addr: 02:00:00:00:00:02\nAggregator ID: {id}\nActor Churn State: none\ndetails actor lacp pdu:\n    system priority: 65535\n    system mac address: 02:00:00:00:00:01\n    port key: 9\n    port state: {mine}\ndetails partner lacp pdu:\n    system priority: 65535\n    system mac address: {who}\n    oper key: 9\n    port state: {theirs}\n");
    format!("Bonding Mode: IEEE 802.3ad Dynamic link aggregation\nTransmit Hash Policy: layer3+4 (1)\nMII Status: up\n\n802.3ad info\nLACP active: on\nSystem MAC address: 02:00:00:00:00:01\nActive Aggregator Info:\n\tAggregator ID: 1\n\tNumber of ports: 2\n\tPartner Mac Address: {partner}\n{}{}", one(cards[0]), one(cards[1]))
}

/// With nobody that speaks LACP the group answers all the same, through one card. So what the switch says is what counts.
#[test]
fn both_work_only_if_the_switch_says_so() {
    let (a, b, zero) = ("02:00:00:00:aa:01", "02:00:00:00:bb:01", "00:00:00:00:00:00");
    let mut n = Node::new("lacp");
    n.mode = Mode::Lacp;
    let switch = |text: String| std::fs::write(n.dir.join("switch"), "said").and_then(|()| std::fs::write(n.dir.join("said"), text)).unwrap();
    let good = lacp(a, [("eno2", "1", a, 63, 63), ("eno1", "1", a, 63, 61)]);
    let alone = ["04-oxhive-node-1.network", "05-oxhive-node.netdev", "05-oxhive-node.network", "10-oxhive.network"];
    // If the switch answered at any card, or it is not known, the one of today stays in its group: see `stays`.
    for (what, text, who) in [
        ("nobody answers", lacp(zero, [("eno2", "1", zero, 71, 1), ("eno1", "2", zero, 71, 1)]), "eno2 and eno1"),
        ("only on one", lacp(a, [("eno2", "2", zero, 71, 1), ("eno1", "1", a, 63, 63)]), "with eno2 as"),
        ("two switches", lacp(a, [("eno2", "2", b, 63, 63), ("eno1", "1", a, 63, 63)]), "with eno2 as"),
        ("one cable from a card to the other", lacp("02:00:00:00:00:01", [("eno2", "1", "02:00:00:00:00:01", 63, 63), ("eno1", "1", "02:00:00:00:00:01", 63, 63)]), "eno2 and eno1"),
        ("it is not heard any more", good.replacen("port state: 63", "port state: 191", 1), "with eno2 as"),
        ("the switch does not take from it", good.replace("port state: 61", "port state: 5"), "with eno1 as"),
        ("without a cable", good.replace("eno1\nMII Status: up", "eno1\nMII Status: down"), "eno1: no cable"),
        ("without permission to see it", good.lines().filter(|l| !l.contains("mac address") && !l.contains("Partner Mac")).collect::<Vec<_>>().join("\n"), "eno2 and eno1"),
    ] {
        switch(text);
        let c = n.show("eno2").unwrap();
        let within = Some(3);
        let e = n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&Cards { card: "eno1".into(), with: "eno2".into(), mode: Mode::Lacp }), &c.sum, 60, within, "ana", &|_| Ok(())).unwrap_err().to_string();
        assert!(e.contains(who), "{what}: {e}");
        if ["nobody answers", "one cable from a card to the other"].contains(&what) {
            assert!(e.contains("all is as it was"), "{what}: {e}");
            assert_eq!((n.files().len(), n.road().card.as_deref(), n.road().one), (1, Some("eno1"), None), "{what}");
            continue;
        }
        // With no cable in the one of today, the other one does not come out until it has.
        if what == "without a cable" {
            assert_eq!(n.road().group.len(), 2);
            n.put("/proc/net/bonding/oxnode0", &good);
            n.k.tend().unwrap();
        }
        let r = n.road();
        assert!(e.contains("The node goes through eno1 alone") && !e.contains("all is as it was"), "{what}: {e}");
        assert_eq!((n.files(), r.group.len(), r.group[0].name.as_str(), r.addresses.len()), (alone.map(String::from).to_vec(), 1, "eno1", 1), "{what}");
        n.leave_the_group();
    }
    // Without anybody else that is in a hurry it takes 15 seconds, also if the address is given and would be waited for longer.
    n.put(&format!("{NET}/10-oxhive.network"), &INSTALLED.replace("Address=192.0.2.10/24\nGateway=192.0.2.1\n", "DHCP=yes\n"));
    switch(lacp(zero, [("eno2", "1", zero, 71, 1), ("eno1", "2", zero, 71, 1)]));
    let (c, began) = (n.show("eno2").unwrap(), std::time::Instant::now());
    assert!(c.patience().as_secs() == 70 && n.make(&c).unwrap_err().to_string().contains("the switch does not work"));
    assert!((14..25).contains(&began.elapsed().as_secs()), "{:?}", began.elapsed());

    switch(good.clone());
    let c = n.show("eno2").unwrap();
    assert!(c.warnings.iter().any(|w| w.contains("one group of LACP before this")) && c.warnings.iter().any(|w| w.contains("does not speak LACP")));
    let p = n.make(&c).unwrap().expect("it waits");
    n.k.confirm(&p.id, "ana").unwrap();
    assert!(n.k.host.text(&format!("{NET}/05-oxhive-node.netdev")).contains("Mode=802.3ad\nLACPTransmitRate=fast\n") && !n.k.host.text(&format!("{NET}/04-oxhive-node-2.network")).contains("Primary"));
    let point = || n.k.look(&NONE).unwrap().points.into_iter().find(|p| p.id == "way.cards").unwrap();
    assert_eq!((point().good, point().is.as_str(), n.road().mode, n.road().active), (Some(true), "Both work", Some(Mode::Lacp), None));
    n.put("/proc/net/bonding/oxnode0", &lacp(a, [("eno2", "2", zero, 71, 1), ("eno1", "1", a, 63, 63)]));
    assert_eq!((point().good, point().is.as_str()), (Some(false), "The switch does not work with eno2"));
    assert_eq!(n.road().group.iter().map(|c| c.joined).collect::<Vec<_>>(), [Some(false), Some(true)]);
}

/// Going back to one card never stops speaking LACP with a switch that waits for it, and the group only goes when it does not.
#[test]
fn going_back_from_lacp_takes_two_steps() {
    let (a, zero) = ("02:00:00:00:aa:01", "00:00:00:00:00:00");
    let mut n = Node::new("steps");
    n.mode = Mode::Lacp;
    let speaks = lacp(a, [("eno2", "1", a, 63, 61), ("eno1", "1", a, 63, 61)]);
    let bonding = "/proc/net/bonding/oxnode0";
    std::fs::write(n.dir.join("switch"), "said").and_then(|()| std::fs::write(n.dir.join("said"), &speaks)).unwrap();
    let cards = Cards { card: "eno1".into(), with: "eno2".into(), mode: Mode::Lacp };
    let c = n.show("eno2").unwrap();
    let p = n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&cards), &c.sum, 60, Some(20), "ana", &|_| Ok(())).unwrap().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    n.k.reached(&p.id).unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    let step = || {
        let c = n.k.show_back(Thing::Way).unwrap();
        let p = n.k.back(Thing::Way, &c.sum, 60, None, "ana", &|_| Ok(())).unwrap().expect("it waits");
        (c, p)
    };
    let group = ["04-oxhive-node-1.network", "05-oxhive-node.netdev", "05-oxhive-node.network", "10-oxhive.network"];

    // The first one: only the other card, and the address stays where it is.
    std::fs::write(n.dir.join("calls"), "").unwrap();
    let (c, p) = step();
    assert!(matches!(&c.steps[..], [Step::File { path, after: None, .. }] if path.ends_with("04-oxhive-node-2.network")) && c.dark.is_none(), "{c:?}");
    assert!(c.arrival.as_ref().is_some_and(|a| a.link == "oxnode0") && !c.warnings.iter().any(|w| w.contains("With one card the node does not")), "{c:?}");
    assert_eq!(n.files(), group);
    assert_eq!(std::fs::read_to_string(n.dir.join("calls")).unwrap(), "ip link set dev eno2 nomaster\nreload\n");
    // Nobody confirms it: both again.
    n.k.drop_it(&p.id, "ana").unwrap();
    assert_eq!((n.files().len(), n.road().group.len(), n.road().one), (5, 2, None));
    let (_, p) = step();
    n.k.confirm(&p.id, "ana").unwrap();
    let r = n.road();
    let one = r.one.unwrap();
    assert!(one.heard && one.quiet.is_some_and(|q| (2..5).contains(&q)) && r.group.len() == 1 && r.why_not.is_none(), "{one:?}");
    assert!(refused(n.k.show_back(Thing::Way)).contains("still speaks LACP with eno1"));

    // The same card can come in again, but not to wait. If it does not work, the one that is there does not notice.
    assert_eq!(r.others.iter().filter(|c| c.why_not.is_none()).map(|c| c.name.as_str()).collect::<Vec<_>>(), ["eno2"]);
    n.mode = Mode::Backup;
    assert!(refused(n.show("eno2")).contains("only work at once"));
    n.mode = Mode::Lacp;
    std::fs::write(n.dir.join("said"), lacp(a, [("eno2", "2", zero, 71, 1), ("eno1", "1", a, 63, 61)])).unwrap();
    let c = n.show("eno2").unwrap();
    assert_eq!(c.steps.len(), 1);
    let e = n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&cards), &c.sum, 60, Some(3), "ana", &|_| Ok(())).unwrap_err().to_string();
    assert!(e.contains("with eno2 as") && e.contains("all is as it was") && n.files() == group, "{e}");
    std::fs::write(n.dir.join("said"), &speaks).unwrap();
    let c = n.show("eno2").unwrap();
    let p = n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&cards), &c.sum, 60, Some(20), "ana", &|_| Ok(())).unwrap().unwrap();
    n.k.reached(&p.id).unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!((n.files().len(), n.road().group.len()), (5, 2));
    let (_, p) = step();
    n.k.confirm(&p.id, "ana").unwrap();
    let says = |who: &str, mine: u16| { let t = lacp(who, [("eno1", "1", who, mine, 1), ("none", "2", zero, 71, 1)]); n.put(bonding, t.split("\nSlave Interface: none").next().unwrap()); };
    // A version of before forgets it when it is confirmed there, and our files are enough to take it away.
    let (done, kept) = (n.k.dir.join("done-way.json"), n.k.dir.join("kept.json"));
    std::fs::rename(&done, &kept).unwrap();
    assert!(n.k.look(&NONE).unwrap().undo == [Thing::Way] && refused(n.k.show_back(Thing::Way)).contains("still speaks LACP"));
    // Nor is it lost when the second one comes in again there, and nobody says that it was measured.
    let c = n.show("eno2").unwrap();
    let p = n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&cards), &c.sum, 60, Some(20), "ana", &|_| Ok(())).unwrap().unwrap();
    n.k.reached(&p.id).unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    let (c, p) = step();
    assert_eq!(c.steps.len(), 1);
    n.k.confirm(&p.id, "ana").unwrap();
    assert!(n.files() == group && n.road().one.unwrap().quiet.is_none());
    std::fs::remove_file(&done).unwrap();
    says(zero, 71);
    let c = n.k.show_back(Thing::Way).unwrap();
    assert!(c.steps.len() == 3 && c.dark == Some(oxhive_keeper::proto::Dark { quiet: None }), "{c:?}");
    std::fs::rename(&kept, &done).unwrap();
    says(a, 63);
    // What the switch takes is what it took the first time, when the node had nothing else.
    assert!(n.road().one.unwrap().quiet.is_some_and(|q| (2..5).contains(&q)));

    // The second one: not in the 3 seconds in which the kernel still waits, and only with nobody at the other end.
    for (who, mine) in [(a, 191), (a, 71), (zero, 199), (zero, 135)] {
        says(who, mine);
        assert!(refused(n.k.show_back(Thing::Way)).contains("still speaks LACP"), "{who} {mine}");
    }
    says(zero, 71);
    assert!(!n.road().one.unwrap().heard);
    let (c, p) = step();
    assert!(c.steps.len() == 3 && c.dark.is_some_and(|d| d.quiet.is_some_and(|q| q >= 2)) && c.arrival.as_ref().is_some_and(|a| a.link == "eno1"), "{c:?}");
    // Nobody confirms this one: the group is there again, and it can be taken away another time.
    n.k.drop_it(&p.id, "ana").unwrap();
    assert_eq!(n.files(), group);
    says(zero, 71);
    let (_, p) = step();
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!((n.files().len(), n.road().card.as_deref(), n.road().one), (1, Some("eno1"), None));
    assert!(n.k.look(&NONE).unwrap().undo.is_empty());
}

/// The switch was taken out of LACP before: there is nobody to wait for, and it is one step.
#[test]
fn without_a_switch_that_speaks_lacp_it_goes_at_once() {
    let (a, zero) = ("02:00:00:00:aa:01", "00:00:00:00:00:00");
    let mut n = Node::new("one-step");
    n.mode = Mode::Lacp;
    std::fs::write(n.dir.join("switch"), "said").and_then(|()| std::fs::write(n.dir.join("said"), lacp(a, [("eno2", "1", a, 63, 61), ("eno1", "1", a, 63, 61)]))).unwrap();
    let p = n.make(&n.show("eno2").unwrap()).unwrap().unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    n.put("/proc/net/bonding/oxnode0", &lacp(zero, [("eno2", "1", zero, 71, 1), ("eno1", "2", zero, 71, 1)]));
    let c = n.k.show_back(Thing::Way).unwrap();
    // Nobody was in a cluster, so nobody measured it.
    assert!(c.steps.len() == 4 && c.dark == Some(oxhive_keeper::proto::Dark { quiet: None }) && c.warnings.iter().any(|w| w.contains("not known how long")), "{c:?}");
    let p = n.k.back(Thing::Way, &c.sum, 60, None, "ana", &|_| Ok(())).unwrap().unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!(n.files().len(), 1);
}

/// A switch that asks slowly goes on for a minute and a half sending to a card that does not speak LACP any more. So when nobody
/// confirms it, when the cluster does not answer in time and when the node restarts meanwhile, the card of today goes on speaking.
#[test]
fn what_undoes_itself_does_not_stop_speaking_lacp() {
    let a = "02:00:00:00:aa:01";
    let speaks = lacp(a, [("eno2", "1", a, 63, 61), ("eno1", "1", a, 63, 61)]);
    let cards = Cards { card: "eno1".into(), with: "eno2".into(), mode: Mode::Lacp };
    for how in ["nobody", "undone", "restart", "half undone"] {
        let mut n = Node::new(&format!("quiet-{}", how.replace(' ', "-")));
        n.mode = Mode::Lacp;
        std::fs::write(n.dir.join("switch"), "said").and_then(|()| std::fs::write(n.dir.join("said"), &speaks)).unwrap();
        let c = n.show("eno2").unwrap();
        let p = n.k.make_it(Thing::Way, &c.points, &NONE, &[], Some(&cards), &c.sum, 60, Some(3), "ana", &|_| Ok(())).unwrap().unwrap();
        std::fs::write(n.dir.join("calls"), "").unwrap();
        let journal = n.k.dir.join("journal.json");
        let of_before = || { let mut j: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap(); j["boot"] = "another".into(); std::fs::write(&journal, j.to_string()).unwrap(); };
        match how {
            "nobody" => n.k.watch(&p.id).unwrap(),
            "undone" => assert!(n.k.drop_it(&p.id, "ana").unwrap().is_empty()),
            // The power went and came: nothing was heard yet when the service looks.
            _ => {
                let zero = "00:00:00:00:00:00";
                n.put("/proc/net/bonding/oxnode0", &lacp(zero, [("eno2", "1", zero, 71, 1), ("eno1", "2", zero, 71, 1)]));
                of_before();
                if how == "half undone" {
                    std::fs::remove_file(n.k.host.at(&format!("{NET}/04-oxhive-node-2.network"))).unwrap();
                }
                assert_eq!(n.k.recover().unwrap(), None);
            }
        }
        assert_eq!(n.files(), ["04-oxhive-node-1.network", "05-oxhive-node.netdev", "05-oxhive-node.network", "10-oxhive.network"], "{how}");
        let calls = std::fs::read_to_string(n.dir.join("calls")).unwrap();
        assert_eq!(calls.lines().collect::<Vec<_>>(), ["ip link set dev eno2 nomaster", "reload"], "{how}: only the other card comes out");
        n.put("/proc/net/bonding/oxnode0", speaks.split("\nSlave Interface: eno2").next().unwrap());
        let bond = n.k.host.text("/proc/net/bonding/oxnode0") + &speaks[speaks.find("\nSlave Interface: eno1").unwrap()..];
        n.put("/proc/net/bonding/oxnode0", &bond);
        let seen = n.k.look(&NONE).unwrap();
        assert!(seen.pending.is_none() && seen.undo == [Thing::Way] && !seen.points.iter().any(|p| p.id.starts_with("way.")), "{how}: {seen:?}");
        assert!(seen.last[0].left.is_empty() && seen.last[0].stays.as_ref().is_some_and(|s| s.contains("eno1 alone")), "{how}: {:?}", seen.last);
        let r = seen.way.unwrap();
        assert_eq!((r.card.as_deref(), r.addresses.join(" ").as_str(), r.one.map(|o| o.heard)), (Some("oxnode0"), "192.0.2.10/24", Some(true)), "{how}");
        assert!(refused(n.k.show_back(Thing::Way)).contains("still speaks LACP with eno1"), "{how}: the node would be left without an answer");
        // Nothing takes it away afterwards by itself, nor a restart of the service.
        n.k.tend().unwrap();
        assert_eq!((n.k.recover().unwrap(), n.files().len()), (None, 4), "{how}");
        n.leave_the_group();
    }
}

/// The one that came out comes in again. systemd-networkd believes that it never went, and leaves it out.
#[test]
fn a_card_that_came_out_of_the_group_comes_in_again() {
    let a = "02:00:00:00:aa:01";
    let mut n = Node::new("again");
    n.mode = Mode::Lacp;
    std::fs::write(n.dir.join("switch"), "said").and_then(|()| std::fs::write(n.dir.join("said"), lacp(a, [("eno2", "1", a, 63, 61), ("eno1", "1", a, 63, 61)]))).unwrap();
    let calls = || { let l = std::fs::read_to_string(n.dir.join("calls")).unwrap(); std::fs::write(n.dir.join("calls"), "").unwrap(); l };
    let p = n.make(&n.show("eno2").unwrap()).unwrap().unwrap();
    assert_eq!(calls(), "reload\n", "the first time it comes in by itself");
    n.k.drop_it(&p.id, "ana").unwrap();
    assert_eq!(n.road().group.len(), 1);
    calls();
    let p = n.make(&n.show("eno2").unwrap()).unwrap().unwrap();
    assert_eq!(calls(), "reload\nip link set dev eno2 down\nip link set dev eno2 master oxnode0\n");
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!(n.road().group.len(), 2);
}

/// The card of today has no cable when the other one has to come out: it would be the last way that is left.
#[test]
fn the_other_card_waits_inside_until_the_first_has_a_cable() {
    let a = "02:00:00:00:aa:01";
    let mut n = Node::new("last-way");
    n.mode = Mode::Lacp;
    let speaks = lacp(a, [("eno2", "1", a, 63, 61), ("eno1", "1", a, 63, 61)]);
    std::fs::write(n.dir.join("switch"), "said").and_then(|()| std::fs::write(n.dir.join("said"), &speaks)).unwrap();
    let p = n.make(&n.show("eno2").unwrap()).unwrap().unwrap();
    let without = speaks.replace("eno1\nMII Status: up", "eno1\nMII Status: down");
    n.put("/proc/net/bonding/oxnode0", &without);
    n.k.drop_it(&p.id, "ana").unwrap();
    assert_eq!((n.files().len(), n.k.host.text("/proc/net/bonding/oxnode0")), (4, without));
    n.put("/proc/net/bonding/oxnode0", &speaks);
    n.k.tend().unwrap();
    assert_eq!(n.road().group.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["eno1"]);
}

#[test]
fn cards_that_are_not_equal_cannot_work_at_once() {
    let mut n = Node::new("unequal");
    for (file, text, why) in [("speed", "10000\n", "have to be equal"), ("speed", "-1\n", "eno2 does not say its speed"), ("duplex", "half\n", "eno2 does not say its speed")] {
        n.mode = Mode::Lacp;
        n.put(&format!("/sys/class/net/eno2/{file}"), text);
        assert!(refused(n.show("eno2")).contains(why) && n.road().others[0].not_lacp.as_ref().is_some_and(|w| w.contains(why)), "{why}: {:?}", n.road());
        n.mode = Mode::Backup;
        assert!(n.show("eno2").is_ok(), "one of them can wait");
        n.put("/sys/class/net/eno2/speed", "1000\n");
        n.put("/sys/class/net/eno2/duplex", "full\n");
    }
    n.mode = Mode::Lacp;
    assert!(n.show("eno2").is_ok());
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
