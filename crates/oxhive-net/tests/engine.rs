//! Apply, rollback and API against a simulated node that fails where told to.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use oxhive_net::api::{App, DynHost, load_token, router};
use oxhive_net::engine::{Engine, Options};
use oxhive_net::host::{Env, Host, Iface, Raw, parse};
use oxhive_net::model::*;
use oxhive_net::plan::{LinkKind, NodeState, Step};
use oxhive_net::{Desired, Error, Result, compile};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

#[derive(Default)]
struct Fake {
    state: NodeState,
    env: Env,
    /// Step (counting from 1) that fails, once only.
    fail_at: Option<usize>,
    /// The kernel says yes but ignores this kind of step.
    ignore_up: bool,
    ran: usize,
}

#[derive(Clone, Default)]
struct FakeHost(Arc<Mutex<Fake>>);

impl Host for FakeHost {
    fn read(&self, _: &BTreeSet<String>) -> Result<(NodeState, Env)> {
        let f = self.0.lock().unwrap();
        Ok((f.state.clone(), f.env.clone()))
    }
    fn run(&self, steps: &[Step]) -> Result<()> {
        let mut f = self.0.lock().unwrap();
        for s in steps {
            if let Some(n) = f.fail_at.as_mut() {
                *n -= 1;
                if *n == 0 {
                    f.fail_at = None;
                    return Err(Error::internal("induced failure"));
                }
            }
            f.ran += 1;
            if !(f.ignore_up && matches!(s, Step::SetUp { up: true, .. })) {
                s.apply_to(&mut f.state);
            }
        }
        Ok(())
    }
    fn facts(&self, _: &BTreeSet<String>) -> std::collections::BTreeMap<String, oxhive_net::cards::Facts> {
        Default::default()
    }
}

struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("oxhive-net-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn example() -> Desired {
    Desired::from_json(include_str!("../example.json")).unwrap()
}

/// The whole physical interface as a switch port.
fn untagged() -> Desired {
    let mut d = example();
    let Kind::Vlan { vlan, .. } = &mut d.networks[1].kind else { panic!() };
    *vlan = None;
    d
}

fn setup() -> (Dir, FakeHost, Engine<FakeHost>) {
    let (dir, host) = (Dir::new(), FakeHost::default());
    let iface = Iface { mtu: 1500, up: true, ..Iface::default() };
    let mut f = host.0.lock().unwrap();
    f.env.ifaces = [("eno1".to_string(), iface.clone()), ("eno2".to_string(), iface)].into();
    f.env.addresses.insert([192, 0, 2, 11].into(), "eno1".into());
    drop(f);
    let e = Engine { host: host.clone(), dir: dir.0.clone(), node: "node-a".into() };
    (dir, host, e)
}

fn no_guard(_: &str) -> Result<()> {
    panic!("no watcher is needed without a risk")
}

fn state(h: &FakeHost) -> NodeState {
    h.0.lock().unwrap().state.clone()
}

#[test]
fn applying_twice_does_nothing() {
    let (_d, h, e) = setup();
    assert!(e.apply(&example(), &Options::default(), &no_guard).unwrap().changed);
    assert_eq!(state(&h), compile(&example(), "node-a").unwrap().state);
    let ran = h.0.lock().unwrap().ran;
    let again = e.apply(&example(), &Options::default(), &no_guard).unwrap();
    assert!(!again.changed && again.warnings.iter().any(|w| w.contains("not encrypted")));
    assert_eq!(h.0.lock().unwrap().ran, ran);
}

/// The published version refuses a port with anything that it does not know, and with it all the networks.
#[test]
fn what_an_earlier_version_does_not_know_is_written_beside() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Before {
        vm: String,
        name: Option<String>,
        network: String,
        mac: String,
        #[serde(default)]
        ips: Vec<String>,
        #[serde(default)]
        any_address: bool,
        #[serde(default)]
        dhcp_server: bool,
        plug: Option<serde_json::Value>,
        moved: Option<u64>,
    }
    let (d, _h, e) = setup();
    let mut limited = example();
    assert!(limited.ports.len() > 1);
    limited.ports[0].limit = Some(100);
    e.apply(&limited, &Options::default(), &no_guard).unwrap();
    let file = d.0.join("applied.json");
    let mut text: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let ports: Vec<Before> = serde_json::from_value(text["desired"]["ports"].clone()).unwrap();
    assert_eq!(ports.len(), limited.ports.len());
    assert_eq!(e.current().unwrap().unwrap().desired, limited);
    assert!(!e.apply(&limited, &Options::default(), &no_guard).unwrap().changed);
    // What that one writes afterwards has no limits, and that is all that is lost.
    text.as_object_mut().unwrap().remove("limits").unwrap();
    std::fs::write(&file, text.to_string()).unwrap();
    limited.ports[0].limit = None;
    assert_eq!(e.current().unwrap().unwrap().desired, limited);
}

#[test]
fn failure_at_any_step_restores_the_previous_state() {
    let mut other = example();
    other.networks[0].kind = Kind::Vxlan { vni: 200, nodes: vec!["node-a".into(), "node-b".into()] };
    other.rules.clear();
    for start in [None, Some(example())] {
        let mut n = 0;
        loop {
            n += 1;
            let (_d, h, e) = setup();
            if let Some(s) = &start {
                e.apply(s, &Options::default(), &no_guard).unwrap();
            }
            let before = state(&h);
            h.0.lock().unwrap().fail_at = Some(n);
            let r = e.apply(&other, &Options::default(), &no_guard);
            if h.0.lock().unwrap().fail_at.is_some() {
                r.unwrap();
                break; // the plan has fewer than n steps: all of them were tried
            }
            let m = r.unwrap_err().to_string();
            assert!(m.contains("the previous state has been restored"), "{m}");
            assert_eq!(state(&h), before, "failure at step {n}");
            // And nothing is left that prevents trying again.
            e.apply(&other, &Options::default(), &no_guard).unwrap();
        }
        assert!(n > 3);
    }
}

#[test]
fn a_silent_failure_is_detected_and_undone() {
    let (_d, h, e) = setup();
    h.0.lock().unwrap().ignore_up = true;
    let m = e.apply(&example(), &Options::default(), &no_guard).unwrap_err().to_string();
    assert!(m.contains("not in the expected state"), "{m}");
    assert_eq!(state(&h), NodeState::default());
}

fn protect(h: &FakeHost) {
    h.0.lock().unwrap().env.protected.insert("eno2".into(), "carries the default route".into());
}

const RISK: Options = Options { accept_risk: true, always_confirm: false, confirm_secs: 2 };

#[test]
fn management_interface_needs_explicit_consent() {
    let (_d, h, e) = setup();
    protect(&h);
    let m = e.apply(&untagged(), &Options::default(), &no_guard).unwrap_err().to_string();
    assert!(m.contains("eno2 carries the default route"), "{m}");
    assert_eq!(state(&h), NodeState::default());
    // A tagged VLAN on top does not take it over: not a risk.
    e.apply(&example(), &Options::default(), &no_guard).unwrap();
}

#[test]
fn unconfirmed_change_is_reverted_and_confirmed_one_stays() {
    let (_d, h, e) = setup();
    protect(&h);
    let id = Mutex::new(String::new());
    let guard = |i: &str| {
        *id.lock().unwrap() = i.into();
        Ok(())
    };
    let p = e.apply(&untagged(), &RISK, &guard).unwrap().pending.unwrap();
    assert_eq!(p.id, *id.lock().unwrap());
    assert!(state(&h).attached.contains_key("eno2"));
    // Its time runs out before anybody undoes it: it does not look like one that was kept.
    std::thread::sleep(std::time::Duration::from_millis(3100));
    let late = e.pending().unwrap().expect("until it is undone");
    assert!(late.seconds == 0 && late.id == p.id && e.confirm(&p.id).is_err());
    e.watch(&p.id).unwrap();
    assert!(e.pending().unwrap().is_none() && state(&h) == NodeState::default());

    let p = e.apply(&untagged(), &RISK, &guard).unwrap().pending.unwrap();
    let m = e.apply(&example(), &Options::default(), &no_guard).unwrap_err().to_string();
    assert!(m.contains("unconfirmed"), "{m}");
    e.watch(&p.id).unwrap();
    assert_eq!(state(&h), NodeState::default());
    assert!(e.confirm(&p.id).is_err(), "already undone");
    assert!(e.current().unwrap().is_none());

    let p = e.apply(&untagged(), &RISK, &guard).unwrap().pending.unwrap();
    assert!(e.confirm("otro").is_err());
    e.confirm(&p.id).unwrap();
    e.watch(&p.id).unwrap(); // does nothing
    assert!(state(&h).attached.contains_key("eno2"));

    // A later change that leaves that interface alone does not ask again, and the
    // whole network can be put back after a reboot.
    let mut more = untagged();
    more.rules.clear();
    e.apply(&more, &Options::default(), &no_guard).unwrap();
    h.0.lock().unwrap().state = NodeState::default();
    assert!(e.restore().unwrap().unwrap().changed);
    assert!(state(&h).attached.contains_key("eno2"));
}

#[test]
fn without_a_watcher_a_risky_change_is_not_applied() {
    let (_d, h, e) = setup();
    protect(&h);
    e.apply(&untagged(), &RISK, &|_| Err(Error::internal("out of memory"))).unwrap_err();
    assert_eq!(state(&h), NodeState::default());
    e.apply(&example(), &Options::default(), &no_guard).unwrap();
}

/// The process dies halfway: simulated with a panic while running.
#[test]
fn a_crash_in_the_middle_is_undone_on_next_start() {
    struct Crash(FakeHost);
    impl Host for Crash {
        fn read(&self, m: &BTreeSet<String>) -> Result<(NodeState, Env)> {
            self.0.read(m)
        }
        fn run(&self, steps: &[Step]) -> Result<()> {
            self.0.run(&steps[..steps.len() / 2])?;
            panic!("process death (induced)")
        }
        fn facts(&self, names: &BTreeSet<String>) -> std::collections::BTreeMap<String, oxhive_net::cards::Facts> {
            self.0.facts(names)
        }
    }
    let (dir, h, e) = setup();
    let dying = Engine { host: Crash(h.clone()), dir: dir.0.clone(), node: "node-a".into() };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = dying.apply(&example(), &Options::default(), &no_guard);
    }));
    assert!(r.is_err());
    assert_ne!(state(&h), NodeState::default());
    assert_eq!(e.recover().unwrap(), None);
    assert_eq!(state(&h), NodeState::default());
}

#[test]
fn foreign_things_are_never_taken_over() {
    let reject = |d: &Desired, change: &dyn Fn(&mut Fake), want: &str| {
        let (_d, h, e) = setup();
        change(&mut h.0.lock().unwrap());
        let m = e.apply(d, &RISK, &no_guard).unwrap_err().to_string();
        assert!(m.contains(want), "expected {want:?} in {m:?}");
        assert_eq!(h.0.lock().unwrap().ran, 0);
    };
    let iface = |master: Option<&str>, mtu| Iface { mtu, master: master.map(Into::into), up: true, ..Iface::default() };
    reject(&example(), &|f| drop(f.env.ifaces.insert("oxb-internal".into(), iface(None, 1500))), "Oxhive did not create");
    reject(&example(), &|f| f.env.foreign_table = true, "not Oxhive's");
    reject(&example(), &|f| drop(f.env.ifaces.remove("eno2")), "no interface eno2");
    reject(&example(), &|f| f.env.addresses.clear(), "not have the declared IP 192.0.2.11");
    reject(&example(), &|f| drop(f.env.ifaces.insert("eno1".into(), iface(None, 1499))), "1500 is needed");
    reject(&untagged(), &|f| drop(f.env.ifaces.insert("eno2".into(), iface(Some("vmbr0"), 1500))), "already belongs to vmbr0");
}

#[test]
fn a_switch_with_running_vms_is_not_deleted() {
    let (_d, h, e) = setup();
    e.apply(&example(), &Options::default(), &no_guard).unwrap();
    h.0.lock().unwrap().env.members.insert("oxb-internal".into(), vec!["oxt123".into()]);
    let empty = Desired { nodes: example().nodes, ..Desired::default() };
    let m = e.apply(&empty, &Options::default(), &no_guard).unwrap_err().to_string();
    assert!(m.contains("has machines connected"), "{m}");
}

/// Handwritten samples in the format of iproute2 and nft; the real ones are
/// checked in `tests/netns.rs`.
#[test]
fn node_state_is_read_from_tool_output() {
    let raw = Raw {
        links: r#"[{},
          {"ifname":"lo","mtu":65536,"flags":["LOOPBACK","UP"]},
          {"ifname":"eno1","mtu":1500,"flags":["BROADCAST","UP","LOWER_UP"]},
          {"ifname":"eno1.5","link":"eno1","mtu":1500,"flags":["UP"],"linkinfo":{"info_kind":"vlan","info_data":{"id":5}}},
          {"ifname":"eno2","mtu":1500,"flags":["UP"],"master":"oxb-lan"},
          {"ifname":"oxb-lan","mtu":1500,"flags":["UP"],"ifalias":"oxhive-net","linkinfo":{"info_kind":"bridge"}},
          {"ifname":"oxx-int","mtu":1450,"flags":["UP"],"master":"oxb-lan","ifalias":"oxhive-net","linkinfo":{"info_kind":"vxlan","info_data":{"id":7,"local":"192.0.2.11","port":14789}}},
          {"ifname":"oxb-foreign","mtu":1500,"flags":[],"linkinfo":{"info_kind":"bridge"}},
          {"ifname":"oxtabc","mtu":1500,"flags":["UP"],"master":"oxb-lan","linkinfo":{"info_kind":"tun"}},
          {"ifname":"oxt01","link_type":"ether","mtu":1500,"flags":["UP","LOWER_UP"],"master":"oxb-lan","ifalias":"oxhive-net","linkinfo":{"info_kind":"tun"}},
          {"ifname":"oxt02","link_type":"ether","mtu":1500,"flags":["NO-CARRIER","UP"],"master":"oxb-lan","ifalias":"oxhive-net","linkinfo":{"info_kind":"tun"}}]"#
            .into(),
        owners: [("oxt01".to_string(), 990), ("oxt02".to_string(), 990)].into(),
        addresses: r#"[{"ifname":"lo","addr_info":[{"local":"127.0.0.1","scope":"host"}]},
          {"ifname":"eno1.5","addr_info":[{"local":"192.0.2.11","scope":"global"},{"local":"fe80::1","scope":"link"}]}]"#
            .into(),
        routes: vec![r#"[{"dst":"default","dev":"eno9"},{"dst":"10.0.0.0/8","dev":"tun0"}]"#.into(), String::new()],
        fdb: r#"[{"mac":"00:00:00:00:00:00","ifname":"oxx-int","dst":"192.0.2.12","state":"permanent"},
          {"mac":"52:54:00:00:00:01","ifname":"oxx-int","dst":"192.0.2.13"}]"#
            .into(),
        tables: vec![(
            r#"{"nftables":[{"metainfo":{}},{"table":{"family":"bridge","name":"oxhive_net"}},
              {"chain":{"family":"bridge","table":"oxhive_net","name":"h_00ff"}},
              {"chain":{"family":"bridge","table":"oxhive_net","name":"reenvio"}},
              {"rule":{"family":"bridge","table":"oxhive_net","chain":"reenvio","expr":[]}}]}"#
                .into(),
            "table bridge oxhive_net {}".into(),
        )],
        mesh: None,
    };
    let (s, env) = parse(&raw, &["eno2".to_string()].into()).unwrap();
    assert_eq!(s.links.keys().collect::<Vec<_>>(), ["oxb-lan", "oxt01", "oxt02", "oxx-int"]);
    assert_eq!((&s.links["oxt01"].kind, &env.in_use), (&LinkKind::Tap { owner: 990 }, &["oxt01".to_string()].into()));
    let vx = &s.links["oxx-int"];
    assert_eq!(vx.kind, LinkKind::Vxlan { vni: 7, local: [192, 0, 2, 11].into(), port: 14789 });
    assert_eq!(vx.peers, [[192, 0, 2, 12].into()].into());
    assert_eq!(s.attached["eno2"], "oxb-lan");
    let f = s.filter.unwrap();
    assert_eq!((f.fingerprint.as_str(), f.counts["bridge/reenvio"]), ("00ff", 1));
    assert!(env.ifaces.contains_key("oxb-foreign") && !env.foreign_table);
    assert_eq!(env.members["oxb-lan"], ["oxtabc"]);
    for i in ["eno1", "eno1.5", "eno9"] {
        assert!(env.protected.contains_key(i), "{i}");
    }
    assert!(!env.protected.contains_key("lo") && !env.protected.contains_key("tun0"));
    // If we did not attach it, it does not show as ours and is never detached.
    assert!(parse(&raw, &BTreeSet::new()).unwrap().0.attached.is_empty());
}

#[tokio::test]
async fn api_requires_the_token_except_for_health() {
    let (dir, _h, e) = setup();
    let host: DynHost = Box::new(e.host);
    let engine = Arc::new(Engine { host, dir: e.dir, node: e.node });
    let token = load_token(&dir.0.join("token")).unwrap();
    assert_eq!(load_token(&dir.0.join("token")).unwrap(), token);
    let app = router(App { engine, token: token.as_str().into(), guard: Arc::new(|_| Ok(())), limits: Default::default(), front: std::path::Path::new("/nowhere").into() });
    let call = async |method: &str, uri: &str, auth: Option<String>, body: String| {
        let mut r = Request::builder().method(method).uri(uri);
        if let Some(a) = auth {
            r = r.header("authorization", a);
        }
        let r = app.clone().oneshot(r.body(Body::from(body)).unwrap()).await.unwrap();
        let status = r.status();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8(b.to_vec()).unwrap())
    };
    let body = |extra: &str| format!(r#"{{"desired":{}{extra}}}"#, include_str!("../example.json"));
    let good = || Some(format!("Bearer {token}"));
    assert_eq!(call("GET", "/healthz", None, String::new()).await.0, StatusCode::OK);
    let vm = ["/v1/vm/preview", "/v1/vm/change", "/v1/vm/explain", "/v1/vm/follow", "/v1/vm/confirm", "/v1/vm/revert", "/v1/vm/ports", "/v1/vm/outside", "/v1/vm/state", "/v1/vm/talks"];
    for uri in ["/v1/plan", "/v1/simulate", "/v1/explain", "/v1/apply", "/v1/confirm", "/v1/revert", "/nothing"].into_iter().chain(vm) {
        for bad in [None, Some("Bearer ".into()), Some(token.clone()), Some(format!("Bearer {token}x")), Some("Bearer ".to_string() + &"g".repeat(64))] {
            assert_eq!(call("POST", uri, bad, body("")).await.0, StatusCode::UNAUTHORIZED, "{uri}");
        }
    }
    let q = r#","from":"web-1","to":"db-1","service":"tcp/5432""#;
    let (s, b) = call("POST", "/v1/explain", good(), body(q)).await;
    assert!(s == StatusCode::OK && b.contains("web-to-db"), "{b}");
    let (s, b) = call("POST", "/v1/apply", good(), body(r#","dry_run":true"#)).await;
    assert!(s == StatusCode::OK && b.contains("create"), "{b}");
    let (s, b) = call("POST", "/v1/apply", good(), body("")).await;
    assert!(s == StatusCode::OK && b.contains(r#""changed":true"#), "{b}");
    let (s, b) = call("POST", "/v1/plan", good(), body("")).await;
    assert!(s == StatusCode::OK && b.contains(r#""steps":[]"#), "{b}");
    let (s, b) = call("POST", "/v1/apply", good(), "{".into()).await;
    assert!(s == StatusCode::BAD_REQUEST && b.contains("Invalid JSON"), "{b}");

    // Only what is wrong and where, for whoever wrote it.
    let said = async |what: &str, from: &str, to: &str| {
        let text = body(q).replacen(from, to, 1);
        assert!(text.contains(to), "{what}");
        let (s, b) = call("POST", "/v1/explain", good(), text).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{what}: {b}");
        serde_json::from_str::<serde_json::Value>(&b).unwrap()["error"].as_str().unwrap().to_string()
    };
    assert_eq!(said("the question", r#""service":"tcp/5432""#, r#""service":"https""#).await, r#"Invalid service: "https". Use tcp/443, udp/5000-5010 or icmp"#);
    let rule = |services: &str| format!(r#""rules":[{{"name":"web-in","from":{{"group":"x"}},"to":"y","services":[{services}]}}],"#);
    let with = |services: &str| format!(r#"{{"desired":{{"nodes":[],{}"networks":[]}},"from":"a","to":"b","service":"icmp"}}"#, rule(services));
    let (s, b) = call("POST", "/v1/explain", good(), with(r#""tcp/22","https""#)).await;
    assert!(s == StatusCode::BAD_REQUEST && b.contains(r#""error":"Rule web-in: Invalid service: \"https\". Use tcp/443, udp/5000-5010 or icmp""#), "{b}");
    let (_, b) = call("POST", "/v1/explain", good(), with("1")).await;
    assert!(b.contains("Invalid JSON: desired.rules[0].services[0]: invalid type"), "{b}");
    // While somebody changes the networks there is no answer: neither what was nor what will be.
    let q = || call("POST", "/v1/vm/explain", good(), r#"{"from":"web-1","to":"db-1","service":"tcp/5432"}"#.into());
    let busy = std::fs::File::create(dir.0.join("lock")).unwrap();
    busy.lock().unwrap();
    assert!(tokio::time::timeout(std::time::Duration::from_millis(300), q()).await.is_err());
    // Nor does it wait for ever for a change that hangs.
    let (s, b) = tokio::time::timeout(std::time::Duration::from_secs(20), q()).await.unwrap();
    assert!(s == StatusCode::CONFLICT && b.contains("are being changed. Ask again"), "{b}");
    drop(busy);
    let (s, b) = q().await;
    assert!(s == StatusCode::OK && b.contains("web-to-db"), "{b}");
}

// ---- Groups of cards ----

/// The network goes over both cards, of which `eno3` was turned off.
fn grouped(mode: &str, preferred: Option<&str>) -> Desired {
    let mut d = example();
    d.bonds = vec![serde_json::from_value(serde_json::json!({ "name": "up", "node": "node-a", "cards": ["eno2", "eno3"], "mode": mode, "preferred": preferred })).unwrap()];
    let Kind::Vlan { interfaces, .. } = &mut d.networks[1].kind else { panic!() };
    interfaces.insert("node-a".into(), "oxn-up".into());
    d
}

fn with_three() -> (Dir, FakeHost, Engine<FakeHost>) {
    let (dir, h, e) = setup();
    {
        let mut f = h.0.lock().unwrap();
        f.env.ifaces.insert("eno3".into(), Iface { mtu: 1500, ..Iface::default() });
        f.state.cards = [("eno1", true), ("eno2", true), ("eno3", false)].map(|(n, u)| (n.to_string(), u)).into();
    }
    (dir, h, e)
}

#[test]
fn a_failure_in_a_group_of_cards_leaves_every_card_as_it_was() {
    let starts = [None, Some(example()), Some(grouped("backup", None)), Some(grouped("backup", Some("eno2")))];
    for (from, to) in starts.iter().flat_map(|s| [grouped("lacp", None), grouped("backup", Some("eno3")), example()].map(|t| (s, t))) {
        let mut n = 0;
        loop {
            n += 1;
            let (_d, h, e) = with_three();
            if let Some(s) = from {
                e.apply(s, &Options::default(), &no_guard).unwrap();
            }
            let before = state(&h);
            h.0.lock().unwrap().fail_at = Some(n);
            let r = e.apply(&to, &Options::default(), &no_guard);
            if h.0.lock().unwrap().fail_at.is_some() {
                r.unwrap();
                break;
            }
            r.unwrap_err();
            assert_eq!(state(&h), before, "failure at step {n}, from {from:?}");
        }
        // Reached from anywhere, it is the same.
        let (_d, h, e) = with_three();
        e.apply(&to, &Options::default(), &no_guard).unwrap();
        let want = compile(&to, "node-a").unwrap().state;
        assert_eq!((&state(&h).links, &state(&h).joined), (&want.links, &want.joined));
        assert!(!e.apply(&to, &Options::default(), &no_guard).unwrap().changed);
    }
}

#[test]
fn a_card_in_use_is_not_put_in_a_group() {
    let reject = |change: &dyn Fn(&mut Env), want: &str| {
        let (_d, h, e) = with_three();
        change(&mut h.0.lock().unwrap().env);
        let m = e.apply(&grouped("backup", None), &RISK, &no_guard).unwrap_err().to_string();
        assert!(m.contains(want), "expected {want:?} in {m:?}");
        assert_eq!(h.0.lock().unwrap().ran, 0);
    };
    reject(&|v| drop(v.protected.insert("eno3".into(), "carries the default route".into())), "the node needs it");
    reject(&|v| drop(v.keepers.insert("eno3".into(), "netplan, in /etc/netplan".into())), "kept by netplan");
    reject(&|v| drop(v.uppers.insert("eno3".into(), vec!["eno3.7".into()])), "used by eno3.7");
    reject(&|v| v.ifaces.get_mut("eno3").unwrap().master = Some("bond0".into()), "already belongs to bond0");
    reject(&|v| drop(v.ifaces.remove("eno3")), "no interface eno3");
    let mut both = grouped("backup", None);
    both.networks.push(Network { name: "other".into(), kind: Kind::Vlan { vlan: Some(9), interfaces: [("node-a".to_string(), "eno3".to_string())].into() }, cidrs: vec!["10.99.0.0/24".parse().unwrap()], mtu: None, gateway: None, ipv6: None, dhcp: None, door: None, fronts: vec![] });
    assert!(both.validate().unwrap_err().to_string().contains("eno3 is used by network other"));
    let mut gone = grouped("backup", None);
    gone.bonds.clear();
    assert!(gone.validate().unwrap_err().to_string().contains("which does not exist"));
}

#[test]
fn a_node_that_starts_without_a_card_makes_the_rest() {
    let (_d, h, e) = with_three();
    e.apply(&grouped("backup", Some("eno3")), &Options::default(), &no_guard).unwrap();
    let cards = {
        let mut f = h.0.lock().unwrap();
        f.state = NodeState { cards: f.state.cards.clone(), ..NodeState::default() };
        f.env.ifaces.remove("eno3");
        f.state.cards.remove("eno3");
        f.env.ifaces.clone()
    };
    let a = e.restore().unwrap().unwrap();
    assert!(a.warnings.iter().any(|w| w.contains("eno3 of the group oxn-up is not on this node")), "{:?}", a.warnings);
    assert_eq!(state(&h).joined.keys().collect::<Vec<_>>(), ["eno2"]);
    // Other changes go on being possible, and it is still declared for when it comes back.
    let mut more = grouped("backup", Some("eno3"));
    more.rules.clear();
    e.apply(&more, &Options::default(), &no_guard).unwrap();
    h.0.lock().unwrap().env.ifaces.insert("eno3".into(), cards["eno2"].clone());
    assert!(e.apply(&more, &Options::default(), &no_guard).unwrap().changed);
    assert!(state(&h).joined["eno3"].preferred);

    // One without groups: only its network waits.
    let (_d, h, e) = with_three();
    e.apply(&example(), &Options::default(), &no_guard).unwrap();
    {
        let mut f = h.0.lock().unwrap();
        f.state = NodeState::default();
        f.env.ifaces.remove("eno2");
    }
    e.restore().unwrap();
    let made = state(&h).links;
    assert!(made.contains_key("oxb-internal") && made.contains_key("oxb-public") && !made.contains_key("oxv-public"), "{made:?}");
}

#[test]
fn a_card_that_was_off_is_turned_on_unless_another_program_keeps_it() {
    let (_d, h, e) = with_three();
    {
        let mut f = h.0.lock().unwrap();
        f.env.ifaces.get_mut("eno2").unwrap().up = false;
        f.state.cards.insert("eno2".into(), false);
    }
    let p = e.preview(&example()).unwrap();
    let at = |f: &dyn Fn(&Step) -> bool| p.steps.iter().position(f);
    let on = at(&|s| *s == Step::Turn { iface: "eno2".into(), on: true }).expect("it is said");
    assert!(on < at(&|s| matches!(s, Step::Create { name, .. } if name == "oxv-public")).unwrap(), "a VLAN cannot work before its card");
    h.0.lock().unwrap().env.keepers.insert("eno2".into(), "netplan, in /etc/netplan".into());
    let p = e.preview(&example()).unwrap();
    assert!(!p.steps.iter().any(|s| matches!(s, Step::Turn { .. })) && p.warnings.iter().any(|w| w.contains("only netplan")), "{p:?}");
}

/// After a power cut the clock may say anything and the kernel has nothing of the change.
#[test]
fn a_change_does_not_outlive_the_node() {
    let (dir, h, e) = with_three();
    e.apply(&example(), &Options::default(), &no_guard).unwrap();
    let long = Options { confirm_secs: 3600, ..RISK };
    protect(&h);
    let id = e.apply(&untagged(), &long, &|_| Ok(())).unwrap().pending.unwrap().id;
    let file = dir.0.join("change.json");
    let mut j: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    j["boot"] = "another".into();
    std::fs::write(&file, serde_json::to_vec(&j).unwrap()).unwrap();
    h.0.lock().unwrap().state = NodeState::default();
    assert!(e.pending().unwrap().is_none() && e.confirm(&id).is_err());
    assert_eq!(e.recover().unwrap(), None);
    assert_eq!(state(&h), NodeState::default(), "there was nothing to undo");
    e.restore().unwrap();
    assert_eq!(state(&h).links, compile(&example(), "node-a").unwrap().state.links);
}

#[test]
fn groups_are_read_from_tool_output() {
    let raw = Raw {
        links: r#"[{"ifname":"eno1","link_type":"ether","mtu":1500,"flags":["UP"]},
          {"ifname":"eno2","link_type":"ether","mtu":1500,"flags":["UP"],"master":"oxn-up"},
          {"ifname":"eno3","link_type":"ether","mtu":1500,"flags":["UP"],"master":"oxn-up"},
          {"ifname":"eno4","link_type":"ether","mtu":1500,"flags":[]},
          {"ifname":"oxn-up","link_type":"ether","mtu":1500,"flags":["UP","LOWER_UP"],"ifalias":"oxhive-net","linkinfo":{"info_kind":"bond","info_data":{"mode":"active-backup","primary":"eno3"}}},
          {"ifname":"bond0","link_type":"ether","mtu":1500,"flags":["UP"],"linkinfo":{"info_kind":"bond","info_data":{"mode":"802.3ad"}}},
          {"ifname":"oxv-public","link":"oxn-up","mtu":1500,"flags":["UP"],"ifalias":"oxhive-net","linkinfo":{"info_kind":"vlan","info_data":{"id":20}}}]"#
            .into(),
        ..Raw::default()
    };
    let (s, env) = parse(&raw, &["eno2", "eno3"].map(String::from).into()).unwrap();
    assert_eq!(s.links["oxn-up"].kind, LinkKind::Bond { mode: BondMode::Backup });
    assert!(!s.joined["eno2"].preferred && s.joined["eno3"].preferred && s.attached.is_empty());
    assert_eq!((s.cards["eno4"], s.cards["eno1"]), (false, true));
    assert!(env.linked.contains("oxn-up") && env.ifaces["bond0"].physical);
    assert_eq!(env.uppers["oxn-up"], ["oxv-public"]);
}

#[test]
fn after_a_reboot_the_network_comes_back_with_the_drive_full() {
    let (d, h, e) = setup();
    e.apply(&example(), &Options::default(), &no_guard).unwrap();
    let want = state(&h);
    h.0.lock().unwrap().state = NodeState::default();
    // What is written goes first to these names.
    let saved: Vec<_> = std::fs::read_dir(&d.0).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    let blocked: Vec<_> = saved.iter().cloned().chain([d.0.join("change.json")]).map(|p| p.with_extension("tmp")).collect();
    for b in &blocked {
        std::fs::create_dir_all(b).unwrap();
    }
    assert!(e.restore().unwrap().unwrap().changed);
    assert_eq!(state(&h), want);
    // Something new is still refused, and nothing is touched.
    let mut other = example();
    other.rules.clear();
    assert!(e.apply(&other, &Options::default(), &no_guard).is_err());
    assert_eq!(state(&h), want);
}
