//! Real transport over TCP: who gets in, who does not, and what hostile messages do.

use oxhive_cluster::storage;
use oxhive_cluster::identity::{Identity, Invite, random_bytes, generate_keys};
use oxhive_cluster::model::{Capacity, NodeSpec, Secret};
use oxhive_cluster::node::{Settings, Node};
use oxhive_cluster::noise::{NoiseTransport, serve, join_cluster};
use oxhive_cluster::transport::{Request, Transport, Response};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TIMEOUT: Duration = Duration::from_secs(3);

fn data(name: &str, address: String) -> NodeSpec {
    NodeSpec { name: name.into(), address, domain: "a".into(), capacity: Capacity::default() }
}

async fn founder() -> (tempfile::TempDir, Arc<Node>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    founder_at(listener, address).await
}

async fn founder_at(listener: TcpListener, address: String) -> (tempfile::TempDir, Arc<Node>) {
    let dir = tempfile::tempdir().unwrap();
    let me = Arc::new(Identity::founder(data("one", address)));
    let path = dir.path().join("r");
    storage::create(&path).unwrap();
    let settings = Settings { probe_interval: Duration::from_millis(50), ..Default::default() };
    let n = Node::open(me.clone(), &path, Arc::new(NoiseTransport(me)), settings).await.unwrap();
    tokio::spawn(serve(listener, n.clone()));
    let t = Instant::now();
    while !n.has_quorum() || n.status().nodes.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (dir, n)
}

async fn probe(me: Identity, server: &Node) -> Result<Response, String> {
    let mut c = NoiseTransport(Arc::new(me)).channel(1, &server.identity().peer());
    c.call(&Request::Probe, TIMEOUT).await.map_err(|e| e.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_members_with_the_right_keys_get_in() {
    let (_d, n) = founder().await;
    let one = n.identity().clone();

    // Legitimate member; several requests over the same channel.
    let inv = n.create_invite(Duration::from_secs(60)).unwrap();
    let two = join_cluster(&inv, data("two", "127.0.0.1:9".into()), 0).await.unwrap();
    assert_eq!((two.psk.clone(), two.seeds[&1].clone()), (one.psk.clone(), one.peer()));
    let mut c = NoiseTransport(Arc::new(two.clone())).channel(1, &one.peer());
    for _ in 0..3 {
        assert!(matches!(c.call(&Request::Knows(two.public), TIMEOUT).await, Ok(Response::Knows(Some(id))) if id == two.id));
    }

    // Wrong cluster key.
    assert!(probe(Identity { psk: Secret(random_bytes()), ..two.clone() }, &n).await.is_err());
    // Right cluster key, but unknown node.
    let (private, public) = generate_keys();
    assert!(probe(Identity { private, public, ..two.clone() }, &n).await.is_err());
    // The one answering is not the node we want.
    let mut peer = one.peer();
    peer.key = generate_keys().1;
    assert!(NoiseTransport(Arc::new(two.clone())).channel(1, &peer).call(&Request::Probe, TIMEOUT).await.is_err());
    // And the legitimate one still gets in.
    assert!(matches!(probe(two, &n).await, Ok(Response::Probe(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn invites_are_single_use_and_expire() {
    let (_d, n) = founder().await;
    let new_node = |s: &str| data(s, format!("{s}:7000"));

    let inv = n.create_invite(Duration::from_secs(60)).unwrap();
    // With another secret there is no entry, and the attempt does not spend the good one.
    let forged = Invite { secret: Secret(random_bytes()), ..inv.clone() };
    assert!(join_cluster(&forged, new_node("bad"), 0).await.is_err());
    // Two at once with the same invite: only one gets in.
    let (a, b) = tokio::join!(join_cluster(&inv, new_node("a"), 0), join_cluster(&inv, new_node("b"), 0));
    assert!(a.is_ok() != b.is_ok());
    assert!(join_cluster(&inv, new_node("c"), 0).await.is_err());

    let short = n.create_invite(Duration::from_millis(100)).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(join_cluster(&short, new_node("d"), 0).await.is_err());
    assert_eq!(n.status().nodes.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn garbage_does_not_bring_the_node_down() {
    let (_d, n) = founder().await;
    let address = n.identity().data.address.clone();
    // Noise, huge frame, unknown mode and a cut halfway.
    for bytes in [&[1, 0, 96, 7, 7, 7][..], &[1, 0xff, 0xff], &[9], b"GET / HTTP/1.1\r\n\r\n", &[]] {
        let mut s = TcpStream::connect(&address).await.unwrap();
        s.write_all(bytes).await.unwrap();
        s.shutdown().await.unwrap();
        let mut r = vec![];
        let _ = tokio::time::timeout(TIMEOUT, s.read_to_end(&mut r)).await.expect("must close");
        assert!(r.is_empty());
    }
    // Those who connect and stay silent use a limited quota and are dropped after 5 s.
    let mut silent = vec![];
    for _ in 0..100 {
        silent.push(TcpStream::connect(&address).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(5500)).await;
    let inv = n.create_invite(Duration::from_secs(60)).unwrap();
    join_cluster(&inv, data("b", "b:1".into()), 0).await.unwrap();
    assert!(n.has_quorum());
}

/// Whatever goes to a node passes through here.
#[derive(Default)]
struct Middle {
    opened: AtomicUsize,
    /// Nothing gets through any more, and nobody is told: as when a server loses its power or its cable.
    dropped: Mutex<Arc<AtomicBool>>,
    /// Nor do the new ones.
    down: AtomicBool,
}

impl Middle {
    async fn before(node: std::net::SocketAddr) -> (Arc<Self>, String) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (m, address) = (Arc::new(Self::default()), l.local_addr().unwrap().to_string());
        let this = m.clone();
        tokio::spawn(async move {
            while let Ok((a, _)) = l.accept().await {
                this.opened.fetch_add(1, Ordering::SeqCst);
                let dropped = if this.down.load(Ordering::SeqCst) { Arc::new(AtomicBool::new(true)) } else { this.dropped.lock().unwrap().clone() };
                tokio::spawn(async move {
                    let b = TcpStream::connect(node).await.unwrap();
                    let ((ar, aw), (br, bw)) = (a.into_split(), b.into_split());
                    tokio::join!(Self::pass(ar, bw, dropped.clone()), Self::pass(br, aw, dropped));
                });
            }
        });
        (m, address)
    }

    async fn pass(mut from: tokio::net::tcp::OwnedReadHalf, mut to: tokio::net::tcp::OwnedWriteHalf, dropped: Arc<AtomicBool>) {
        let mut b = vec![0; 65536];
        loop {
            let n = from.read(&mut b).await.unwrap_or(0);
            if dropped.load(Ordering::SeqCst) {
                // Not even its end.
                return std::future::pending().await;
            }
            if n == 0 || to.write_all(&b[..n]).await.is_err() {
                return;
            }
        }
    }

    /// Those that are open die without a word. `new`: whether the ones opened from now on work.
    fn cut(&self, new: bool) {
        self.down.store(!new, Ordering::SeqCst);
        std::mem::take(&mut *self.dropped.lock().unwrap()).store(true, Ordering::SeqCst);
    }
}

async fn soon(what: &str, limit: Duration, mut f: impl FnMut() -> bool) -> Duration {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "not in {limit:?}: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    t.elapsed()
}

/// The first node behind that, and a second one that votes.
async fn two_nodes() -> (Vec<tempfile::TempDir>, Arc<Middle>, Arc<Node>, Arc<Node>) {
    let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (middle, address) = Middle::before(inner.local_addr().unwrap()).await;
    let (d1, one) = founder_at(inner, address).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let inv = one.create_invite(Duration::from_secs(60)).unwrap();
    let me = Arc::new(join_cluster(&inv, data("two", listener.local_addr().unwrap().to_string()), 0).await.unwrap());
    let d2 = tempfile::tempdir().unwrap();
    let path = d2.path().join("r");
    storage::create(&path).unwrap();
    let settings = Settings { probe_interval: Duration::from_millis(50), election: (Duration::from_secs(20), Duration::from_secs(30)), ..Default::default() };
    let two = Node::open(me.clone(), &path, Arc::new(NoiseTransport(me)), settings).await.unwrap();
    tokio::spawn(serve(listener, two.clone()));
    soon("both vote", Duration::from_secs(20), || one.voters() == 2 && two.has_quorum() && two.voters() == 2).await;
    (vec![d1, d2], middle, one, two)
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_go_by_the_connections_that_there_are() {
    let (_d, middle, _one, two) = two_nodes().await;
    let lease = two.acquire("m", Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = middle.opened.load(Ordering::SeqCst);
    for _ in 0..40 {
        two.renew("m", lease.epoch).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Forty renewals, and as many times or more whether the other one still leads.
    let opened = middle.opened.load(Ordering::SeqCst) - before;
    assert!(opened <= 4, "{opened} connections");
}

/// What is kept does not hide that the other one is gone, nor holds up what comes when it is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_died_without_a_word_is_noticed_as_soon_as_ever() {
    let (_d, middle, one, two) = two_nodes().await;
    let ask = async |c: &mut Box<dyn oxhive_cluster::transport::Channel>, p: &Request| {
        let t = Instant::now();
        (c.call(p, Duration::from_secs(1)).await, t.elapsed())
    };
    let transport = NoiseTransport(Arc::new(two.identity().clone()));
    let mut kept = transport.channel(1, &one.identity().peer());
    assert!(ask(&mut kept, &Request::Probe).await.0.is_ok());
    middle.cut(false);
    let mut new = transport.channel(1, &one.identity().peer());
    let ((k, by_kept), (n, by_new)) = (ask(&mut kept, &Request::Probe).await, ask(&mut new, &Request::Probe).await);
    assert!(k.is_err() && n.is_err() && by_kept < by_new + Duration::from_millis(300), "{by_kept:?} {by_new:?}");
    // The next one does not go by the same.
    middle.cut(true);
    let (r, took) = ask(&mut kept, &Request::Probe).await;
    assert!(r.is_ok() && took < Duration::from_millis(900), "{r:?} {took:?}");

    // A change may have arrived: it is not said again, and it is not told as one that never left.
    middle.cut(true);
    let change = Request::Proposal(oxhive_cluster::transport::Proposal::Maintenance { node: 2, active: true });
    let opened = middle.opened.load(Ordering::SeqCst);
    let (r, _) = ask(&mut kept, &change).await;
    assert!(matches!(r, Err(oxhive_cluster::transport::TransportError::NoResponse(_))), "{r:?}");
    // The node itself goes on by others. Nobody opened one for this.
    assert!(ask(&mut kept, &Request::Probe).await.0.is_ok() && middle.opened.load(Ordering::SeqCst) > opened);
}

/// All that was open is dead, and a new one works: a renewal does not wait for its whole lease.
#[tokio::test(flavor = "multi_thread")]
async fn a_renewal_does_not_stay_with_what_died() {
    let (_d, middle, _one, two) = two_nodes().await;
    let lease = two.acquire("m", Duration::from_secs(20)).await.unwrap();
    middle.cut(true);
    let t = Instant::now();
    while two.renew("m", lease.epoch).await.is_err() {
        assert!(t.elapsed() < Duration::from_secs(12), "it goes on by a dead one");
    }
    println!("renewed again after {:?}", t.elapsed());
}

/// One that was taken out learns it by the connection it had, and changes nothing by it.
#[tokio::test(flavor = "multi_thread")]
async fn who_is_taken_out_does_nothing_by_the_connection_it_had() {
    let (_d, _middle, one, two) = two_nodes().await;
    let mut c = NoiseTransport(Arc::new(two.identity().clone())).channel(1, &one.identity().peer());
    let mark = |active| Request::Proposal(oxhive_cluster::transport::Proposal::Maintenance { node: 1, active });
    assert!(c.call(&mark(true), TIMEOUT).await.is_ok());
    assert!(one.status().nodes.iter().any(|n| n.info.id == 1 && n.info.maintenance));
    one.remove(two.identity().id, "ana").await.unwrap();
    let r = c.call(&mark(false), TIMEOUT).await;
    println!("{r:?}");
    assert!(one.status().nodes.iter().any(|n| n.info.id == 1 && n.info.maintenance), "it was still listened to");
}
