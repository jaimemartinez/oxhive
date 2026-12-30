//! With real connections in the loopback, and machines that fail in the ways that machines do.

use oxhive_front::*;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

const QUICK: Times = Times { connect: Duration::from_millis(300), test: Duration::from_millis(50), counts: Duration::from_millis(100) };

/// Says its name, and then gives back what it gets until the other one ends, and says goodbye.
fn machine(l: TcpListener, name: &'static str) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut all = tokio::task::JoinSet::new();
        while let Ok((mut s, _)) = l.accept().await {
            all.spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = w.write_all(name.as_bytes()).await;
                let _ = tokio::io::copy(&mut r, &mut w).await;
                let _ = w.write_all(b"bye").await;
            });
        }
    })
}

async fn listener() -> (TcpListener, SocketAddr) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    (l, at)
}

async fn free() -> SocketAddr {
    listener().await.1
}

fn service(at: SocketAddr, to: &[(&str, SocketAddr)]) -> Plan {
    let to = to.iter().map(|(vm, at)| Target { vm: vm.to_string(), at: *at }).collect();
    Plan { services: vec![Service { id: "lan/web".into(), at, from: "127.0.0.1".parse().unwrap(), to, proxy: false }] }
}

async fn until(b: &Front, what: &str, ok: impl Fn(&ServiceReport) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let r = b.report();
        if r.services.first().is_some_and(&ok) {
            return;
        }
        assert!(Instant::now() < end, "{what}: {r:#?}");
        sleep(Duration::from_millis(10)).await;
    }
}

async fn call(at: SocketAddr) -> (TcpStream, String) {
    let mut s = TcpStream::connect(at).await.unwrap();
    let mut b = [0; 1];
    let n = timeout(Duration::from_secs(20), s.read(&mut b)).await.expect("no answer").unwrap_or(0);
    (s, String::from_utf8_lossy(&b[..n]).into_owned())
}

fn known(r: &ServiceReport) -> bool {
    r.problem.is_none() && r.to.iter().all(|t| t.good.is_some())
}

#[tokio::test]
async fn connections_are_shared_and_both_ends_can_finish_first() {
    let ((a, a_at), (b, b_at), at) = (listener().await, listener().await, free().await);
    let _m = (machine(a, "a"), machine(b, "b"));
    let bal = Front::new(QUICK);
    bal.follow(&service(at, &[("a", a_at), ("b", b_at)]));
    until(&bal, "tested", known).await;

    let mut open = Vec::new();
    for _ in 0..10 {
        open.push(call(at).await);
    }
    assert_eq!(open.iter().filter(|(_, n)| n == "a").count(), 5, "with all of them open, half to each one");
    assert_eq!(bal.report().services[0].open, 10);

    // It says that it has no more to say, and it still gets everything that is left.
    let (mut s, _) = open.pop().unwrap();
    let much = vec![7u8; 3 << 20];
    let (mut r, mut w) = s.split();
    let mut back = Vec::new();
    let (sent, got) = tokio::join!(
        async {
            w.write_all(&much).await?;
            w.shutdown().await
        },
        r.read_to_end(&mut back)
    );
    sent.unwrap();
    got.unwrap();
    assert_eq!(back.len(), much.len() + 3);
    assert!(back.starts_with(&much) && back.ends_with(b"bye"));

    drop((s, open));
    until(&bal, "all closed", |r| r.open == 0 && r.to.iter().all(|t| t.open == 0)).await;
    assert_eq!(bal.report().services[0].lost, 0);
}

#[tokio::test]
async fn one_that_fails_gets_none_and_nobody_notices() {
    let ((a, a_at), dead, at) = (listener().await, free().await, free().await);
    let _m = machine(a, "a");
    let bal = Front::new(Times { test: Duration::from_secs(600), ..QUICK });
    bal.follow(&service(at, &[("dead", dead), ("a", a_at)]));
    until(&bal, "listens", |r| r.to[1].good == Some(true)).await;
    // The tests do not know it yet: those who call find it out, and go to the other one.
    for _ in 0..8 {
        assert_eq!(call(at).await.1, "a");
    }
    let r = &bal.report().services[0];
    assert_eq!((r.to[0].good, r.to[0].total, r.lost), (Some(false), 0, 0), "{r:#?}");
    assert_eq!(r.to[0].error.as_deref(), Some("Nothing listens at that port"));
}

#[tokio::test]
async fn one_that_comes_back_gets_connections_again() {
    let ((a, a_at), (b, b_at), at) = (listener().await, listener().await, free().await);
    let (_a, mb) = (machine(a, "a"), machine(b, "b"));
    let bal = Front::new(QUICK);
    bal.follow(&service(at, &[("a", a_at), ("b", b_at)]));
    until(&bal, "tested", known).await;
    mb.abort();
    let _ = mb.await;
    until(&bal, "it is out", |r| r.to[1].good == Some(false) && !r.none).await;
    let _b = machine(TcpListener::bind(b_at).await.unwrap(), "b");
    until(&bal, "it is back", |r| r.to[1].good == Some(true) && r.to[1].error.is_none()).await;
    let mut got = Vec::new();
    for _ in 0..4 {
        got.push(call(at).await);
    }
    assert_eq!(got.iter().filter(|(_, n)| n == "b").count(), 2);
}

#[tokio::test]
async fn when_all_fail_all_are_tried_and_it_is_said() {
    let ((a, a_at), dead, at) = (listener().await, free().await, free().await);
    let ma = machine(a, "a");
    let bal = Front::new(Times { test: Duration::from_millis(400), ..QUICK });
    bal.follow(&service(at, &[("a", a_at), ("dead", dead)]));
    ma.abort();
    let _ = ma.await;
    until(&bal, "none", |r| r.none).await;
    let (_, got) = call(at).await;
    assert_eq!(got, "", "it is closed, not left waiting");
    assert_eq!(bal.report().services[0].lost, 1);
    // It works again, and whoever calls does not wait for a test to say so.
    let _a = machine(TcpListener::bind(a_at).await.unwrap(), "a");
    assert_eq!(call(at).await.1, "a");
}

#[tokio::test]
async fn one_that_leaves_ends_what_it_has() {
    let ((a, a_at), (b, b_at), at) = (listener().await, listener().await, free().await);
    let _m = (machine(a, "a"), machine(b, "b"));
    let bal = Front::new(QUICK);
    bal.follow(&service(at, &[("a", a_at)]));
    until(&bal, "tested", known).await;
    let (mut old, n) = call(at).await;
    assert_eq!(n, "a");
    bal.follow(&service(at, &[("b", b_at)]));
    assert_eq!(call(at).await.1, "b");
    old.write_all(b"still").await.unwrap();
    let mut back = [0; 5];
    old.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"still");
    let r = bal.report().services[0].clone();
    assert!(r.to.iter().any(|t| t.vm == "a" && t.leaving && t.open == 1), "{r:#?}");
    drop(old);
    until(&bal, "it is gone", |r| r.to.len() == 1).await;
    // Without the service nobody listens there.
    bal.follow(&Plan::default());
    let end = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(at).await.is_ok() {
        assert!(Instant::now() < end, "it still listens");
        sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn one_that_cuts_at_once_does_not_get_them_all() {
    let ((a, a_at), (cuts, cuts_at), at) = (listener().await, listener().await, free().await);
    let _m = machine(a, "a");
    let _c = tokio::spawn(async move { while cuts.accept().await.is_ok() {} });
    let bal = Front::new(Times { counts: Duration::from_secs(60), ..QUICK });
    bal.follow(&service(at, &[("a", a_at), ("cuts", cuts_at)]));
    until(&bal, "tested", known).await;
    let mut open = Vec::new();
    for _ in 0..20 {
        open.push(call(at).await);
    }
    assert_eq!(open.iter().filter(|(_, n)| n == "a").count(), 10);
}

#[tokio::test]
async fn the_machines_are_told_who_calls_only_when_asked() {
    let ((a, a_at), at) = (listener().await, free().await);
    let bal = Front::new(Times { test: Duration::from_secs(600), ..QUICK });
    let mut plan = service(at, &[("a", a_at)]);
    plan.services[0].proxy = true;
    bal.follow(&plan);
    let (mut test, _) = a.accept().await.unwrap();
    let mut said = String::new();
    test.read_to_string(&mut said).await.unwrap();
    assert_eq!(said, "PROXY UNKNOWN\r\n");
    until(&bal, "tested", known).await;
    let mut s = TcpStream::connect(at).await.unwrap();
    let me = s.local_addr().unwrap();
    s.write_all(b"hello").await.unwrap();
    s.shutdown().await.unwrap();
    let (mut m, _) = a.accept().await.unwrap();
    let mut got = String::new();
    m.read_to_string(&mut got).await.unwrap();
    assert_eq!(got, format!("PROXY TCP4 127.0.0.1 127.0.0.1 {} {}\r\nhello", me.port(), at.port()));
}
