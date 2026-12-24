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
    assert!(m.contains("has VMs connected"), "{m}");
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
    let app = router(App { engine, token: token.as_str().into(), guard: Arc::new(|_| Ok(())), limits: Default::default() });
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
    let vm = ["/v1/vm/preview", "/v1/vm/change", "/v1/vm/explain", "/v1/vm/confirm", "/v1/vm/revert", "/v1/vm/ports", "/v1/vm/state"];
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
}
