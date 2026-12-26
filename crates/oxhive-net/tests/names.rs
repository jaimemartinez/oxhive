//! Names of the machines of a network, and what its filter lets reach whoever knows them.

mod common;

use common::{Body, Frame, Nft};
use oxhive_net::giver::{Asked, Table, answer};
use oxhive_net::names::{Found, answers, failed, fitted, gave_up, resolve};
use oxhive_net::{Desired, compile};
use std::net::Ipv4Addr;

const WEB: [u8; 6] = [0x52, 0x54, 0, 0, 0, 1];

fn desired(dns: &str) -> Desired {
    let d = r#"{ "nodes": [{"name":"a","ip":"0.0.0.0"}],
        "networks": [{"name":"lan","kind":{"local":{"node":"a"}},"cidrs":["10.4.0.0/24"],"dhcp":{"names":true,"dns":[DNS]}}],
        "ports": [
          {"vm":"vm-1","name":"Web","network":"lan","mac":"52:54:00:00:00:01","ips":["10.4.0.1"]},
          {"vm":"vm-2","name":"db.prod","network":"lan","mac":"52:54:00:00:00:02","ips":["10.4.0.2"]},
          {"vm":"vm-3","name":"example.com","network":"lan","mac":"52:54:00:00:00:03","ips":["10.4.0.3"]},
          {"vm":"vm-4","name":"twin","network":"lan","mac":"52:54:00:00:00:04","ips":["10.4.0.4"]},
          {"vm":"vm-5","name":"TWIN","network":"lan","mac":"52:54:00:00:00:05","ips":["10.4.0.5"]}] }"#;
    Desired::from_json(&d.replace("DNS", dns)).unwrap()
}

fn table(dns: &str) -> Table {
    let d = desired(dns);
    Table::of(&d, &d.networks[0]).unwrap()
}

fn question(name: &str, kind: u16) -> Vec<u8> {
    let mut m = vec![7, 9, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for l in name.split('.') {
        m.push(l.len() as u8);
        m.extend(l.as_bytes());
    }
    m.push(0);
    m.extend([kind.to_be_bytes(), [0, 1]].concat());
    m
}

/// The code of an answer, how many things it says and the last bytes of what it says.
fn said(m: &[u8], t: &Table) -> (u8, u8, Vec<u8>) {
    match resolve(m, t) {
        Some(Found::Reply(r)) => {
            assert!(answers(m, &r) && r[2] & 1 == m[2] & 1);
            (r[3] & 15, r[7], if r[7] > 0 { r[m.len() + 12..].to_vec() } else { vec![] })
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn machines_find_each_other_and_nobody_takes_a_name_of_the_outside() {
    let t = table("\"192.0.2.53\"");
    let ip = |n: u8| (0, 1, vec![10, 4, 0, n]);
    assert_eq!(said(&question("web.lan.internal", 1), &t), ip(1));
    assert_eq!(said(&question("WEB.Lan.Internal", 1), &t), ip(1));
    assert_eq!(said(&question("web", 1), &t), ip(1));
    assert_eq!(said(&question("db.prod.lan.internal", 1), &t), ip(2));
    assert_eq!(said(&question("web.lan.internal", 28), &t), (0, 0, vec![]), "it exists, and has no IPv6");
    assert_eq!(said(&question("nobody.lan.internal", 1), &t), (3, 0, vec![]));
    assert_eq!(said(&question("twin.lan.internal", 1), &t), (3, 0, vec![]), "two machines have it");
    assert_eq!(said(&question("1.0.4.10.in-addr.arpa", 12), &t), (0, 1, b"\x03web\x03lan\x08internal\x00".to_vec()));
    assert_eq!(said(&question("9.0.4.10.in-addr.arpa", 12), &t).0, 3);

    // A machine may be called like something of the outside, but only inside is it that.
    assert_eq!(said(&question("example.com.lan.internal", 1), &t), ip(3));
    for name in ["example.com", "www.example.com", "db.prod", "weblan.internal", "1.2.0.192.in-addr.arpa", "com"] {
        assert_eq!(resolve(&question(name, 1), &t), Some(Found::Elsewhere), "{name}");
        assert_eq!(said(&question(name, 1), &table("")).0, 5, "{name}, with nobody to ask");
    }
    // A label with a dot inside is not two labels.
    let mut odd = question("webxlan.internal", 1);
    odd[12 + 4] = b'.';
    assert_eq!(resolve(&odd, &t), Some(Found::Elsewhere));

    // With what most systems add to say how much fits.
    let mut long = question("web.lan.internal", 1);
    long[11] = 1;
    long.extend([0, 0, 41, 5, 0, 0, 0, 0, 0, 0, 0]);
    let Some(Found::Reply(r)) = resolve(&long, &t) else { panic!() };
    assert_eq!((r[7], r[11], &r[r.len() - 11..][..3]), (1, 1, &[0, 0, 41][..]));
}

#[test]
fn what_comes_back_is_only_taken_if_it_was_asked() {
    let q = question("www.example.com", 1);
    let mut good = failed(&q).unwrap();
    assert!(answers(&q, &good) && gave_up(&good));
    good[3] = 0x80;
    assert!(!gave_up(&good));
    for (i, what) in [(0, "another number"), (2, "a question"), (14, "another name")] {
        let mut bad = good.clone();
        bad[i] ^= if i == 2 { 0x80 } else { 1 };
        assert!(!answers(&q, &bad), "{what}");
    }
    good.resize(900, 0);
    let cut = fitted(&q, good.clone(), 1472);
    assert!(cut.len() == q.len() && cut[2] & 2 == 2 && answers(&q, &cut), "it does not say that it is cut");
    good.truncate(500);
    assert_eq!(fitted(&q, good.clone(), 1472), good);
}

#[test]
fn only_a_question_of_a_known_card_is_read_and_nothing_odd_breaks_it() {
    let t = table("");
    let frame = |to: [u8; 4], port: u16, m: &[u8]| {
        let udp = [&40000u16.to_be_bytes()[..], &port.to_be_bytes(), &((m.len() + 8) as u16).to_be_bytes(), &[0, 0], m].concat();
        let ip = [&[0x45, 0], &((udp.len() + 20) as u16).to_be_bytes()[..], &[0, 0, 0, 0, 64, 17, 0, 0], &[10, 4, 0, 1], &to, &udp].concat();
        [&t.mac.0[..], &WEB, &[8, 0], &ip].concat()
    };
    let q = question("db.prod.lan.internal", 1);
    let good = frame(t.ip.octets(), 53, &q);
    let a = Asked::of(&good, &t).unwrap();
    assert_eq!((&a.message, a.card.0, t.ip), (&q, WEB, Ipv4Addr::new(10, 4, 0, 254)));
    assert!(answer(&good, &t).is_none());
    let r = a.frame(&[1, 2, 3], &t);
    assert_eq!((&r[..6], &r[6..12]), (&WEB[..], &t.mac.0[..]));
    assert_eq!((&r[26..34], &r[34..38], &r[42..]), (&[10, 4, 0, 254, 10, 4, 0, 1][..], &[0, 53, 0x9c, 0x40][..], &[1, 2, 3][..]));
    assert!(Asked::of(&frame([10, 4, 0, 2], 53, &q), &t).is_none() && Asked::of(&frame(t.ip.octets(), 54, &q), &t).is_none());
    let mut stranger = good.clone();
    stranger[11] = 77;
    assert!(Asked::of(&stranger, &t).is_none());

    let read = |f: &[u8]| drop(Asked::of(f, &t).map(|a| (resolve(&a.message, &t), failed(&a.message))));
    for n in 0..good.len() {
        read(&good[..n]);
        for x in [0, 0x3f, 0x40, 0xc0, 0xff] {
            let mut b = good.clone();
            b[n] = x;
            read(&b);
        }
    }
    for n in 0..q.len() {
        assert!(resolve(&q[..n], &t).is_none());
    }
}

#[test]
fn between_nodes_the_machines_of_the_others_are_found_too() {
    let card = |vm: u8, name: &str| serde_json::json!({ "mac": format!("52:54:00:00:00:{vm:02x}"), "ips": [format!("10.9.0.{vm}")], "name": name });
    let of = |cards: serde_json::Value, names: bool| {
        let d = serde_json::json!({
            "nodes": [{ "name": "a", "ip": "0.0.0.0" }],
            "networks": [{ "name": "red", "cidrs": ["10.9.0.0/24"], "kind": { "shared": {
                "node": "a", "key": "01".repeat(32), "port": 14790, "id": "7".repeat(32), "vni": 7, "names": names, "dns": ["192.0.2.53"],
                "peers": [{ "name": "b", "key": "02".repeat(32), "cards": cards }] } } }],
            "ports": [{ "vm": "vm-1", "name": "web", "network": "red", "mac": "52:54:00:00:00:01", "ips": ["10.9.0.1"] }],
        });
        Desired::from_json(&d.to_string()).unwrap()
    };
    let table = |d: &Desired| Table::of(d, &d.networks[0]).unwrap();
    let d = of(serde_json::json!([card(2, "db"), card(3, "WEB")]), true);
    let t = table(&d);
    assert_eq!(said(&question("db.red.internal", 1), &t), (0, 1, vec![10, 9, 0, 2]));
    assert_eq!(said(&question("web.red.internal", 1), &t).0, 3, "there is another one on the other node");
    assert!(d.warnings().iter().any(|w| w.contains("are called web")));
    assert_eq!((&t.dns, t.ask.len()), (&vec![t.ip], 1));
    // While it moves, a machine is on both nodes, and it is still one.
    assert_eq!(said(&question("web.red.internal", 1), &table(&of(serde_json::json!([card(1, "web")]), true))), (0, 1, vec![10, 9, 0, 1]));
    // Without names, machines are told who to ask, and what is written is as before.
    let d = of(serde_json::json!([]), false);
    let t = table(&d);
    assert!(t.zone.is_none() && t.dns == t.ask.iter().copied().chain(["192.0.2.53".parse().unwrap()]).collect::<Vec<_>>());
    assert!(!serde_json::to_string(&d.networks).unwrap().contains("names"));
}

#[test]
fn nobody_answers_in_the_place_of_the_node() {
    let d = desired("");
    let nft = Nft::parse(&compile(&d, "a").unwrap().rules.render());
    let (mac, ip) = d.networks[0].giver().unwrap();
    let (mac, ip) = (mac.to_string(), ip.to_string());
    let tap = |i: usize| d.ports[i].tap();
    let goes = |iif: &str, oif: &str, mac: &str, ip: &str, body: Body, state: &'static str| {
        nft.crosses(&Frame { bridge: "oxb-lan".into(), iif: iif.into(), oif: oif.into(), mac: mac.into(), ip: ip.into(), to: None, body, state })
    };
    let (web, db, node) = ("52:54:00:00:00:01", "52:54:00:00:00:02", "oxd-lan");
    let dns = || Body::Ip("udp", 40000, 53);
    assert!(goes(&tap(0), node, web, "10.4.0.1", dns(), "new"));
    assert!(!goes(&tap(0), node, web, "10.4.0.2", dns(), "new") && !goes(&tap(0), node, web, "10.4.0.1", Body::Ip("tcp", 40000, 22), "new"));
    // As the node itself: neither its address nor its card.
    let answers = || Body::Ip("udp", 53, 40000);
    for state in ["new", "established"] {
        assert!(!goes(&tap(1), &tap(0), db, &ip, answers(), state) && !goes(&tap(1), &tap(0), &mac, &ip, answers(), state));
    }
    assert!(!goes(&tap(1), &tap(0), db, &ip, Body::Arp { mac: db.into() }, "new"));
    // The node is only that: it does not speak as a machine, nor of anything else.
    let known = |ip: &str, body| goes(node, &tap(0), &mac, ip, body, "established");
    assert!(known(&ip, answers()) && !known("10.4.0.2", answers()) && !known(&ip, Body::Ip("tcp", 53, 40000)));
}
