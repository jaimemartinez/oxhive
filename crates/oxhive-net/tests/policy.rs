//! Compiler, explanation and independent simulator have to agree.

mod common;

use common::{Body, Frame, Nft, in_block};
use oxhive_net::explain::{Query, Verdict};
use oxhive_net::model::*;
use oxhive_net::plan::{LinkKind, NodeState};
use oxhive_net::{compile, explain, plan};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};
use std::collections::BTreeMap;

const VMS: [&str; 5] = ["a", "b", "c", "d", "e"];
const GROUPS: [&str; 3] = ["g0", "g1", "g2"];
const NODES: [&str; 3] = ["n0", "n1", "n2"];

fn kind(i: usize, which: u8) -> Kind {
    let all = NODES.map(String::from);
    let nic = |name: &str| all.iter().map(|n| (n.clone(), name.to_string())).collect::<BTreeMap<_, _>>();
    match which {
        0 => Kind::Local { node: "n0".into() },
        1 => Kind::Vxlan { vni: 100 + i as u32, nodes: all.to_vec() },
        2 => Kind::Vlan { vlan: Some(10 + i as u16), interfaces: nic("eno1") },
        _ => Kind::Vlan { vlan: None, interfaces: nic(&format!("ens{i}")) },
    }
}

fn service() -> impl Strategy<Value = Service> {
    select(vec!["tcp/443", "tcp/80-443", "udp/53", "icmp", "tcp/1-65535"]).prop_map(|s| s.parse().unwrap())
}

fn source() -> impl Strategy<Value = Source> {
    let cidrs = vec!["10.0.0.0/24", "10.0.1.0/25", "10.0.0.10", "0.0.0.0/0", "203.0.113.0/24"];
    prop_oneof![
        3 => select(GROUPS.to_vec()).prop_map(|g| Source::Group(g.into())),
        1 => select(cidrs).prop_map(|c| Source::Cidr(c.parse().unwrap())),
    ]
}

/// Small valid declarations, so that matches are frequent.
fn desired() -> impl Strategy<Value = Desired> {
    let nets = prop::collection::vec(0u8..4, 1..4);
    // Every fourth card, on average, is that of a router and as many serve DHCP.
    let ports = prop::collection::vec((any::<bool>(), 0u8..3, 0u8..16), VMS.len() * 3);
    let rules = prop::collection::vec((source(), select(GROUPS.to_vec()), prop::collection::vec(service(), 1..3)), 0..5);
    let groups = prop::collection::vec(subsequence(VMS.to_vec(), 0..=VMS.len()), GROUPS.len());
    (nets, ports, groups, rules).prop_map(|(kinds, picks, groups, rules)| {
        let mut d = Desired::default();
        for (i, n) in NODES.iter().enumerate() {
            d.nodes.push(Node { name: n.to_string(), ip: [192, 168, 50, 1 + i as u8].into(), mtu: 1500 });
        }
        for (i, k) in kinds.iter().enumerate() {
            let cidrs = vec![format!("10.0.{i}.0/24").parse().unwrap()];
            d.networks.push(Network { name: format!("net{i}"), kind: kind(i, *k), cidrs, mtu: None, gateway: None, ipv6: None, dhcp: None, door: None, fronts: vec![] });
        }
        for (j, vm) in VMS.iter().enumerate() {
            for i in 0..kinds.len() {
                let (present, ips, flags) = picks[j * 3 + i];
                if present {
                    let ip = |k: usize| [10, 0, i as u8, (10 + j * 10 + k) as u8].into();
                    d.ports.push(Port {
                        vm: vm.to_string(),
                        name: None,
                        network: format!("net{i}"),
                        mac: Mac([0x52, 0x54, 0, 0, i as u8, j as u8]),
                        ips: (0..ips as usize).map(ip).collect(),
                        any_address: flags & 3 == 3,
                        dhcp_server: flags & 12 == 12,
                        plug: (flags & 1 == 1).then(|| Plug { node: NODES[j % 2].into(), owner: 990, cable: false }),
                        moved: None,
                        // Without changing what gets through.
                        limit: (flags & 5 == 5).then_some(100),
                    });
                }
            }
        }
        for (name, vms) in GROUPS.iter().zip(groups) {
            let vms = vms.into_iter().filter(|v| d.ports.iter().any(|p| p.vm == *v)).map(String::from).collect();
            d.groups.push(Group { name: name.to_string(), vms });
        }
        for (i, (from, to, services)) in rules.into_iter().enumerate() {
            d.rules.push(Rule { name: format!("r{i}"), from, to: to.into(), services });
        }
        d
    })
}

fn nft(d: &Desired, node: &str) -> Nft {
    Nft::parse(&compile(d, node).unwrap().rules.render())
}

fn frame(d: &Desired, p: &Port, ip: &str, body: Body) -> Frame {
    Frame {
        bridge: d.network(&p.network).unwrap().bridge(),
        iif: p.tap(),
        oif: String::new(),
        mac: p.mac.to_string(),
        ip: ip.into(),
        body,
        state: "new",
    }
}

fn ip_body(s: Service) -> Body {
    match s {
        Service::Tcp(p, _) => Body::Ip("tcp", 40000, p),
        Service::Udp(p, _) => Body::Ip("udp", 40000, p),
        Service::Icmp => Body::Ip("icmp", 0, 0),
    }
}

/// Addresses a port may use: all of its own, or a sample of the network falling on
/// both sides of the blocks used by the rules.
fn addresses(d: &Desired, p: &Port) -> Vec<String> {
    if !p.ips.is_empty() {
        return p.ips.iter().map(|i| i.to_string()).collect();
    }
    let third = p.mac.0[4];
    // An address fixed for one VM cannot be used by another; those next to it can.
    let free = |ip: &String| !d.ports.iter().any(|o| o.vm != p.vm && o.ips.iter().any(|i| i.to_string() == *ip));
    [10, 77, 200].iter().filter_map(|h| (*h..h + 10).map(|h| format!("10.0.{third}.{h}")).find(free)).collect()
}

/// The intent, read straight from the declaration.
fn intended(d: &Desired, src_vm: Option<&str>, ip: &str, dst: &Port, s: Service) -> bool {
    let member = |g: &str, vm: &str| d.groups.iter().any(|x| x.name == g && x.vms.contains(vm));
    d.rules.iter().any(|r| {
        let from = match &r.from {
            Source::Group(g) => src_vm.is_some_and(|vm| member(g, vm)),
            Source::Cidr(c) => in_block(ip, &c.to_string()),
            Source::Cidr6(_) => false,
        };
        from && member(&r.to, &dst.vm) && r.services.iter().any(|x| x.covers(s))
    })
}

fn expected(outcomes: &[bool]) -> Verdict {
    match (outcomes.iter().any(|x| *x), outcomes.iter().all(|x| *x)) {
        (_, true) => Verdict::Allowed,
        (true, _) => Verdict::DependsOnIp,
        _ => Verdict::Blocked,
    }
}

fn check_flows(d: &Desired, s: Service) -> Result<(), TestCaseError> {
    let filters: BTreeMap<_, _> = NODES.iter().map(|n| (*n, nft(d, n))).collect();
    for src in &d.ports {
        for dst in d.ports.iter().filter(|p| p.vm != src.vm) {
            let q = Query { from: src.vm.clone(), to: dst.vm.clone(), service: s };
            let e = explain(d, &q).unwrap();
            if src.network != dst.network {
                continue;
            }
            let net = d.network(&src.network).unwrap();
            let path = e.paths.iter().find(|p| p.network.as_ref() == Some(&net.name)).unwrap();
            let mut outcomes = Vec::new();
            for ip in addresses(d, src) {
                let want = intended(d, Some(&src.vm), &ip, dst, s);
                let mut f = frame(d, src, &ip, ip_body(s));
                // Same node.
                f.oif = dst.tap();
                prop_assert_eq!(filters["n0"].accepts("forward", &f), want, "{} → {} {}", ip, dst.vm, s);
                // Different nodes.
                if let (Some(u0), Some(u1)) = (net.uplink("n0"), net.uplink("n1")) {
                    f.oif = u0;
                    prop_assert!(filters["n0"].accepts("forward", &f));
                    (f.iif, f.oif) = (u1, dst.tap());
                    prop_assert_eq!(filters["n1"].accepts("forward", &f), want);
                }
                outcomes.push(want);
            }
            prop_assert_eq!(path.verdict, expected(&outcomes), "{:?}", path);
            if path.verdict == Verdict::Allowed {
                // The quoted rule exists and is enough on its own.
                let mut only = d.clone();
                only.rules.retain(|r| Some(&r.name) == path.rule.as_ref());
                prop_assert_eq!(only.rules.len(), 1);
                prop_assert!(addresses(d, src).iter().all(|ip| intended(&only, Some(&src.vm), ip, dst, s)));
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn filter_and_explanation_match_the_intent(d in desired(), s in select(vec!["tcp/443", "tcp/80", "tcp/22", "udp/53", "icmp"])) {
        check_flows(&d, s.parse().unwrap())?;
    }

    #[test]
    fn outside_traffic_matches_the_intent(d in desired(), ip in select(vec!["203.0.113.9", "10.0.0.99", "8.8.8.8"])) {
        let s = Service::Tcp(443, 443);
        for p in &d.ports {
            let net = d.network(&p.network).unwrap();
            let physical = matches!(net.kind, Kind::Vlan { .. });
            let q = |from: &str, to: &str| explain(&d, &Query { from: from.into(), to: to.into(), service: s }).unwrap();
            let e = q(ip, &p.vm);
            let path = e.paths.iter().find(|x| x.network.as_ref() == Some(&net.name)).unwrap();
            let want = physical && intended(&d, None, ip, p, s);
            prop_assert_eq!(path.verdict == Verdict::Allowed, want);
            if physical {
                let mut f = frame(&d, p, ip, ip_body(s));
                f.mac = "02:00:00:00:00:99".into();
                (f.iif, f.oif) = (net.uplink("n2").unwrap(), p.tap());
                prop_assert_eq!(nft(&d, "n2").accepts("forward", &f), want);
            }
            let out = q(&p.vm, ip);
            let path = out.paths.iter().find(|x| x.network.as_ref() == Some(&net.name)).unwrap();
            prop_assert_eq!(path.verdict == Verdict::Allowed, physical);
        }
    }

    /// Not even with allow-all rules or an established connection.
    #[test]
    fn spoofed_frames_never_leave_a_port(d in desired(), established: bool) {
        let filter = nft(&d, "n0");
        let state = if established { "established" } else { "new" };
        for p in &d.ports {
            let net = d.network(&p.network).unwrap();
            let own = addresses(&d, p)[0].clone();
            let mut outs: Vec<_> = d.ports.iter().filter(|q| q.network == p.network).map(Port::tap).collect();
            outs.extend(net.uplink("n0"));
            let reserved: Vec<String> = d.ports.iter().filter(|q| q.network == p.network && q.vm != p.vm).flat_map(|q| &q.ips).map(|i| i.to_string()).collect();
            let theirs = d.ports.iter().find(|q| q.network == p.network && q.vm != p.vm).map(|q| q.mac.to_string());
            for oif in outs {
                let mut f = Frame { oif, state, ..frame(&d, p, &own, Body::Ip("tcp", 1, 443)) };
                let arp = |mac: &str| Body::Arp { mac: mac.into() };
                let mac = p.mac.to_string();
                for ip in ["10.9.9.9", "0.0.0.0", "10.0.0.250"].into_iter().chain(reserved.iter().map(String::as_str)) {
                    let of_another = reserved.iter().any(|r| r == ip);
                    if !of_another && (p.any_address || (p.ips.is_empty() && p.network == "net0" && ip.starts_with("10.0.0."))) {
                        continue;
                    }
                    prop_assert!(!filter.accepts("forward", &Frame { ip: ip.into(), ..f.clone() }), "should be blocked");
                    let sent = filter.accepts("forward", &Frame { ip: ip.into(), body: arp(&mac), ..f.clone() });
                    prop_assert_eq!(sent, ip == "0.0.0.0", "ARP from {}", ip); // legitimate probe
                }
                // Not even a router may pass for another VM: the rules know them by their MAC.
                for other in theirs.iter().cloned().chain((!p.any_address).then(|| "52:54:00:00:09:09".to_string())) {
                    prop_assert!(!filter.accepts("forward", &Frame { mac: other.clone(), ..f.clone() }), "should be blocked");
                    prop_assert!(!filter.accepts("forward", &Frame { body: arp(&other), ..f.clone() }), "should be blocked");
                }
                prop_assert!(filter.accepts("forward", &Frame { body: arp(&mac), ..f.clone() }), "its own ARP");
                f.body = Body::Other;
                prop_assert!(!filter.accepts("forward", &f));
            }
        }
    }

    /// Asking is always possible, and only those with permission answer.
    #[test]
    fn dhcp_works_and_only_from_allowed_servers(d in desired()) {
        let filter = nft(&d, "n0");
        for a in &d.ports {
            for b in d.ports.iter().filter(|b| b.network == a.network && b.vm != a.vm) {
                let ask = Frame { oif: b.tap(), ..frame(&d, a, "0.0.0.0", Body::Ip("udp", 68, 67)) };
                prop_assert_eq!(filter.accepts("forward", &ask), b.dhcp_server);
                for port in [67, 1067] {
                    let answer = Frame { oif: b.tap(), ..frame(&d, a, &addresses(&d, a)[0], Body::Ip("udp", port, 68)) };
                    prop_assert_eq!(filter.accepts("forward", &answer), a.dhcp_server);
                }
            }
            if let Some(uplink) = d.network(&a.network).unwrap().uplink("n0") {
                let f = Frame { iif: uplink, oif: a.tap(), ..frame(&d, a, "10.0.0.1", Body::Ip("udp", 67, 68)) };
                prop_assert!(filter.accepts("forward", &f), "from the server of the physical network");
            }
        }
    }

    #[test]
    fn replies_pass_and_foreign_traffic_is_untouched(d in desired()) {
        let filter = nft(&d, "n0");
        for a in &d.ports {
            let f = frame(&d, a, &addresses(&d, a)[0], Body::Ip("tcp", 443, 40000));
            for b in d.ports.iter().filter(|b| b.network == a.network && b.vm != a.vm) {
                let reply = Frame { oif: b.tap(), state: "established", ..f.clone() };
                prop_assert!(filter.accepts("forward", &reply));
                prop_assert!(!filter.accepts("forward", &Frame { state: "invalid", ..reply }), "should be blocked");
            }
            let foreign = Frame { bridge: "br0".into(), iif: "x".into(), oif: "y".into(), body: Body::Other, ..f.clone() };
            for hook in ["forward", "input", "output"] {
                prop_assert!(filter.accepts(hook, &foreign));
            }
            prop_assert!(!filter.accepts("input", &f));
            prop_assert!(!filter.accepts("output", &f));
            // Something plugged into the switch without being declared talks to nobody.
            prop_assert!(!filter.accepts("forward", &Frame { iif: "intruder".into(), oif: a.tap(), ..f.clone() }), "should be blocked");
            prop_assert!(!filter.accepts("forward", &Frame { oif: "intruder".into(), ..f }), "should be blocked");
        }
    }

    #[test]
    fn compile_is_deterministic_and_ignores_order(d in desired()) {
        let mut r = d.clone();
        r.nodes.reverse();
        r.networks.reverse();
        r.ports.reverse();
        r.ports.iter_mut().for_each(|p| p.ips.reverse());
        r.groups.reverse();
        r.rules.reverse();
        for n in NODES {
            let (a, b) = (compile(&d, n).unwrap(), compile(&r, n).unwrap());
            prop_assert_eq!(a.rules.render(), b.rules.render());
            prop_assert_eq!(a, b);
        }
    }

    #[test]
    fn plan_converges_is_idempotent_and_never_leaves_a_switch_unfiltered(a in desired(), b in desired()) {
        for n in NODES {
            let (from, to) = (compile(&a, n).unwrap().state, compile(&b, n).unwrap().state);
            for (from, to) in [(NodeState::default(), from.clone()), (from.clone(), to), (from, NodeState::default())] {
                let steps = plan(&from, &to).steps;
                let mut s = from.clone();
                for step in &steps {
                    step.apply_to(&mut s);
                    prop_assert!(s.filter.is_some() || s.links.is_empty());
                    // Whatever is attached hangs from something that already exists.
                    prop_assert!(s.links.values().filter_map(|l| l.master.as_ref()).chain(s.attached.values()).all(|m| s.links.contains_key(m)));
                }
                prop_assert_eq!(&s, &to);
                prop_assert_eq!(plan(&s, &to).steps, vec![]);
                prop_assert_eq!(plan(&to, &to).steps, vec![]);
            }
        }
    }

    #[test]
    fn every_name_is_ours_and_fits(d in desired()) {
        for n in NODES {
            let c = compile(&d, n).unwrap();
            for name in c.state.links.keys().chain(c.taps.iter().map(|t| &t.name)) {
                prop_assert!(name.len() <= 15 && name.starts_with("ox"), "{}", name);
            }
            for step in plan(&NodeState::default(), &c.state).steps {
                let cmd = step.command().1;
                prop_assert!(cmd.lines().filter(|l| l.contains("table ")).all(|l| l.contains("oxhive_net")));
            }
        }
    }

    #[test]
    fn parsers_never_panic_and_round_trip(s in "[ -~]{0,24}", n: u32, len in 0u8..=32) {
        let _ = (s.parse::<Mac>(), s.parse::<Cidr>(), s.parse::<Service>());
        let base = if len == 0 { 0 } else { n & (u32::MAX << (32 - len)) };
        let text = format!("{}/{len}", std::net::Ipv4Addr::from(base));
        let c: Cidr = text.parse().unwrap();
        prop_assert_eq!(c.to_string().parse::<Cidr>().unwrap(), c);
    }
}

fn example() -> Desired {
    Desired::from_json(include_str!("../example.json")).unwrap()
}

#[test]
fn example_is_explained_in_plain_words() {
    let ask = |from: &str, to: &str, s: &str| {
        explain(&example(), &Query { from: from.into(), to: to.into(), service: s.parse().unwrap() }).unwrap()
    };
    let e = ask("web-1", "db-1", "tcp/5432");
    assert_eq!(e.verdict, Verdict::Allowed);
    assert!(e.summary.starts_with("YES") && e.summary.contains("'web-to-db'"), "{}", e.summary);
    let e = ask("db-1", "web-1", "tcp/22");
    assert_eq!(e.verdict, Verdict::Blocked);
    assert!(e.summary.contains("the entrance to web-1") && e.summary.contains("by default"), "{}", e.summary);
    let e = ask("203.0.113.7", "db-1", "tcp/5432");
    assert!(e.summary.contains("not connected to any physical network"), "{}", e.summary);
}

#[test]
fn a_member_without_ports_is_only_a_warning_and_the_gateway_is_reserved() {
    let mut d = example();
    d.groups[0].vms.insert("ghost".into());
    d.validate().unwrap();
    assert!(d.warnings().iter().any(|w| w.contains("\"ghost\"")));
    d.networks[0].gateway = Some([10, 10, 0, 1].into());
    d.ports[0].ips.clear();
    let from = |d: &Desired| {
        let f = frame(d, &d.ports[0], "10.10.0.1", Body::Ip("tcp", 1, 5432));
        Nft::parse(&compile(d, "node-a").unwrap().rules.render()).accepts("forward", &Frame { oif: d.ports[1].tap(), ..f })
    };
    assert!(!from(&d));
    d.ports[0].ips = vec![[10, 10, 0, 1].into()];
    assert!(from(&d), "it is its own");

    // A rule for an address that the source can never use is not a "depends".
    d.ports[0].ips.clear();
    d.rules = vec![Rule { from: Source::Cidr("10.10.0.1".parse().unwrap()), ..d.rules[0].clone() }];
    let (from, to) = (d.ports[0].vm.clone(), d.ports[1].vm.clone());
    assert_eq!(explain(&d, &Query { from, to, service: d.rules[0].services[0] }).unwrap().verdict, Verdict::Blocked);
}

#[test]
fn vxlan_accounts_for_overhead_and_warns_about_encryption() {
    let c = compile(&example(), "node-a").unwrap();
    let vx = &c.state.links["oxx-internal"];
    assert_eq!(vx.mtu, 1450);
    assert!(matches!(vx.kind, LinkKind::Vxlan { vni: 100, .. }));
    assert_eq!(vx.peers.len(), 1);
    let p = plan(&NodeState::default(), &c.state);
    assert!(p.warnings.iter().any(|w| w.contains("not encrypted")));
    let text = c.rules.render();
    assert!(text.contains("udp dport 14789 ip saddr != { 192.0.2.12 } counter drop"), "{text}");
}

type Mutation = Box<dyn Fn(&mut Desired)>;

#[test]
fn validation_rejects_each_mistake() {
    let cases: Vec<(&str, Mutation)> = vec![
        ("Invalid network name", Box::new(|d| d.networks[0].name = "much-too-long".into())),
        ("Invalid network name", Box::new(|d| d.networks[0].name = "a;b".into())),
        ("Invalid machine name", Box::new(|d| d.ports[0].vm = "a\"b".into())),
        ("Invalid machine name", Box::new(|d| d.ports[0].vm = "10.0.0.1".into())),
        ("Invalid rule name", Box::new(|d| d.rules[0].name = "x\" accept".into())),
        ("Invalid group name", Box::new(|d| d.groups[0].name = "\u{e9}".into())),
        ("between 1 and 4094", Box::new(|d| d.networks[1].kind = kind_vlan(4095, "eno1"))),
        ("between 1 and 4094", Box::new(|d| d.networks[1].kind = kind_vlan(0, "eno1"))),
        ("Invalid physical interface", Box::new(|d| d.networks[1].kind = kind_vlan(5, "eno1 up"))),
        ("Invalid physical interface", Box::new(|d| d.networks[1].kind = kind_vlan(5, "-batch"))),
        ("Invalid physical interface", Box::new(|d| d.networks[1].kind = kind_vlan(5, "oxb-internal"))),
        ("The VNI of", Box::new(|d| d.networks[0].kind = Kind::Vxlan { vni: 1 << 24, nodes: vec!["node-a".into()] })),
        ("same VNI", Box::new(|d| {
            let n = Network { name: "other".into(), cidrs: vec!["10.99.0.0/24".parse().unwrap()], ..d.networks[0].clone() };
            d.networks.push(n);
        })),
        ("same VLAN", Box::new(|d| {
            let n = Network { name: "other".into(), cidrs: vec!["10.99.0.0/24".parse().unwrap()], ..d.networks[1].clone() };
            d.networks.push(n);
        })),
        ("VXLAN adds 50", Box::new(|d| d.networks[0].mtu = Some(1451))),
        ("overlap", Box::new(|d| d.networks[1].cidrs = vec!["10.10.0.128/25".parse().unwrap()])),
        ("outside the network", Box::new(|d| d.ports[0].ips = vec![[10, 99, 0, 1].into()])),
        ("broadcast", Box::new(|d| d.ports[0].ips = vec![[10, 10, 0, 255].into()])),
        ("Duplicate MAC", Box::new(|d| d.ports[0].mac = d.ports[1].mac)),
        ("does not identify", Box::new(|d| d.ports[0].mac = Mac([1, 0, 0, 0, 0, 1]))),
        ("Duplicate IP", Box::new(|d| d.ports[0].ips = d.ports[1].ips.clone())),
        ("two ports", Box::new(|d| d.ports.push(Port { mac: Mac([2, 0, 0, 0, 0, 9]), ips: vec![], ..d.ports[0].clone() }))),
        ("group that does not exist", Box::new(|d| d.rules[0].to = "nobody".into())),
        ("Invalid machine name", Box::new(|d| d.groups[0].vms.extend(["a b".to_string()]))),
        ("gateway 10.10.1.1", Box::new(|d| d.networks[0].gateway = Some([10, 10, 1, 1].into()))),
        ("needs an IP", Box::new(|d| d.nodes[0].ip = [0, 0, 0, 0].into())),
        ("node that does not exist", Box::new(|d| drop(d.nodes.pop()))),
        ("IP of node", Box::new(|d| d.nodes[0].ip = [10, 10, 0, 9].into())),
    ];
    example().validate().unwrap();
    for (want, change) in cases {
        let mut d = example();
        change(&mut d);
        let e = d.validate().expect_err(want).to_string();
        assert!(e.contains(want), "expected {want:?} in {e:?}");
        assert!(compile(&d, "node-a").is_err());
    }
}

fn kind_vlan(id: u16, nic: &str) -> Kind {
    Kind::Vlan { vlan: Some(id), interfaces: [("node-a".to_string(), nic.to_string())].into() }
}

#[test]
fn json_is_strict() {
    for bad in [
        r#"{"nodes":[],"net":1}"#,
        r#"{"nodes":[{"name":"a","ip":"192.0.2.1","mtu":1500,"x":1}]}"#,
        r#"{"nodes":[],"networks":[{"name":"a","cidrs":["10.0.0.1/24"],"kind":{"local":{"node":"a"}}}]}"#,
        r#"{"nodes":[],"networks":[{"name":"a","cidrs":[],"kind":{"local":{"node":"a","vni":3}}}]}"#,
    ] {
        assert!(Desired::from_json(bad).is_err(), "{bad}");
    }
    for bad in ["tcp/0", "tcp/65536", "tcp/9-1", "tcp/+1", "sctp/1", "tcp", "icmp/1", "tcp/1 accept"] {
        assert!(bad.parse::<Service>().is_err(), "{bad}");
    }
}

#[test]
fn a_network_has_ipv6_only_if_it_says_so() {
    let mut d = Desired::from_json(include_str!("../example.json")).unwrap();
    let text = |d: &Desired| compile(d, "node-a").unwrap().rules.render();
    assert!(!text(&d).contains("ip6 saddr") && text(&d).contains("IPv4 and ARP only"), "without it, the filter does not change");
    let six = |s: &str| serde_json::from_str::<Six>(s).unwrap();
    d.networks[0].ipv6 = Some(six(r#"{"cidr":"2001:db8:1::/64","router":"fe80::1"}"#));
    d.validate().unwrap();
    let t = text(&d);
    assert!(t.contains("IP and ARP only") && t.contains("ether type ip6 counter drop comment \"this network has no IPv6\""), "{t}");

    assert!(!t.contains("ipv6-icmp"), "nft only knows that name where there is a list of protocols: {t}");

    let mac: Mac = "52:54:00:00:00:01".parse().unwrap();
    assert_eq!(d.networks[0].ipv6.as_ref().unwrap().of(mac).map(|a| a.to_string()), ["2001:db8:1:0:5054:ff:fe00:1", "fe80::5054:ff:fe00:1"]);
    for (bad, why) in [
        (r#"{"cidr":"2001:db8:1::/48"}"#, "has to be a /64"),
        (r#"{"cidr":"fe80::/64"}"#, "has to be a /64"),
        (r#"{"cidr":"ff02::/64"}"#, "has to be a /64"),
        (r#"{"cidr":"::/64"}"#, "has to be a /64"),
        (r#"{"cidr":"2001:db8:1::/64","router":"2001:db8:2::1"}"#, "IPv6 router"),
        (r#"{"cidr":"2001:db8:1::/64","router":"fe80::"}"#, "IPv6 router"),
    ] {
        d.networks[0].ipv6 = Some(six(bad));
        let e = d.validate().unwrap_err().to_string();
        assert!(e.contains(why), "{bad}: {e}");
    }
    assert!(serde_json::from_str::<Six>(r#"{"cidr":"2001:db8:1::1/64"}"#).unwrap_err().to_string().contains("did you mean 2001:db8:1::/64"));
    let same = Some(six(r#"{"cidr":"2001:db8:1::/64"}"#));
    (d.networks[0].ipv6, d.networks[1].ipv6) = (same.clone(), same);
    assert!(d.validate().unwrap_err().to_string().contains("the same IPv6 block"));
}
