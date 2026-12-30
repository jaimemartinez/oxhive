//! Real transport over TCP: who gets in, who does not, and what hostile messages do.

use oxhive_cluster::storage;
use oxhive_cluster::identity::{Identity, Invite, random_bytes, generate_keys};
use oxhive_cluster::model::{Capacity, NodeSpec, Secret};
use oxhive_cluster::node::{Settings, Node};
use oxhive_cluster::noise::{NoiseTransport, serve, join_cluster};
use oxhive_cluster::transport::{Request, Transport, Response};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TIMEOUT: Duration = Duration::from_secs(3);

fn data(name: &str, address: String) -> NodeSpec {
    NodeSpec { name: name.into(), address, domain: "a".into(), capacity: Capacity::default() }
}

async fn founder() -> (tempfile::TempDir, Arc<Node>) {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let me = Arc::new(Identity::founder(data("one", listener.local_addr().unwrap().to_string())));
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

/// The address of something that leads there, and takes that long to let each thing through, in both directions.
async fn far(to: String, delay: Duration) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = l.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((near, _)) = l.accept().await {
            let ((a, b), (c, d)) = (near.into_split(), TcpStream::connect(&to).await.unwrap().into_split());
            for (mut from, mut into) in [(a, d), (c, b)] {
                tokio::spawn(async move {
                    let mut buffer = vec![0; 65536];
                    while let Ok(n @ 1..) = from.read(&mut buffer).await {
                        tokio::time::sleep(delay).await;
                        if into.write_all(&buffer[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    address
}

/// Of the 0.25 s between two messages of the leader, openraft leaves three quarters for each. Connecting and asking take 0.24 s here.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_is_reached_although_connecting_takes_longer_than_a_request_can_wait() {
    let (_d, n) = founder().await;
    let inv = n.create_invite(Duration::from_secs(60)).unwrap();
    let two = join_cluster(&inv, data("two", "127.0.0.1:9".into()), 0).await.unwrap();
    let mut peer = n.identity().peer();
    peer.address = far(peer.address.clone(), Duration::from_millis(60)).await;
    let mut c = NoiseTransport(Arc::new(two)).channel(1, &peer);
    let mut answers = 0;
    for _ in 0..40 {
        answers += usize::from(c.call(&Request::Probe, Duration::from_millis(187)).await.is_ok());
    }
    assert!(answers > 0, "it never answered");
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
