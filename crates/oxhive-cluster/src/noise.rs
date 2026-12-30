//! Node-to-node transport: Noise IKpsk2 over TCP. Each node has a static key and the cluster a
//! shared one; there are no certificates and nothing that expires.
//!
//! Frame: length (u16, big endian) and Noise message. A logical message spans several frames and
//! starts with its total length (u32), already encrypted.

use crate::identity::{INVITE_ID_LEN, Identity, Invite, generate_keys};
use crate::model::{PublicKey, NodeSpec, Peer, Secret};
use crate::node::Node;
use crate::transport::{Channel, TransportError, BoxFut, Request, Transport, Response};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use snow::{Builder, HandshakeState, TransportState};
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::timeout;

pub const PATTERN: &str = "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
pub const MAX_MESSAGE: usize = 8 * 1024 * 1024;
const MAX_FRAME: usize = 65535;
const MAX_PLAIN: usize = MAX_FRAME - 16;
const MAX_HANDSHAKE: usize = 512;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Then it is begun again, so that a node that was off is not waited for longer than this once it is back.
const OPENING: Duration = Duration::from_secs(1);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HANDSHAKES: usize = 64;
const MAX_CONNECTIONS: usize = 1024;
/// Modes: sent in clear, but authenticated by the Noise prologue.
const NODE: u8 = 1;
const INVITEE: u8 = 2;

fn invalid(m: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m)
}

fn prologue(mode: u8) -> [u8; 16] {
    let mut p = *b"oxhive-cluster1\0";
    p[15] = mode;
    p
}

async fn read_frame(s: &mut TcpStream, max: usize) -> io::Result<Vec<u8>> {
    let n = s.read_u16().await? as usize;
    if n > max {
        return Err(invalid("frame too large"));
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    Ok(b)
}

fn handshake_step(h: &mut HandshakeState, payload: &[u8]) -> io::Result<Vec<u8>> {
    let mut b = vec![0; MAX_HANDSHAKE];
    let n = h.write_message(payload, &mut b).map_err(invalid)?;
    let mut frame = (n as u16).to_be_bytes().to_vec();
    frame.extend(&b[..n]);
    Ok(frame)
}

struct Connection {
    s: TcpStream,
    noise: TransportState,
}

impl Connection {
    async fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() > MAX_MESSAGE {
            return Err(invalid("message too large"));
        }
        let plain = [&(data.len() as u32).to_be_bytes()[..], data].concat();
        let mut out = Vec::with_capacity(plain.len() + 64);
        let mut b = vec![0; MAX_FRAME];
        for chunk in plain.chunks(MAX_PLAIN) {
            let n = self.noise.write_message(chunk, &mut b).map_err(invalid)?;
            out.extend((n as u16).to_be_bytes());
            out.extend(&b[..n]);
        }
        self.s.write_all(&out).await
    }

    async fn receive(&mut self) -> io::Result<Vec<u8>> {
        let mut b = vec![0; MAX_FRAME];
        let mut total = None;
        let mut data = vec![];
        loop {
            let frame = read_frame(&mut self.s, MAX_FRAME).await?;
            let n = self.noise.read_message(&frame, &mut b).map_err(invalid)?;
            let mut plain = &b[..n];
            let total = match total {
                Some(t) => t,
                None => {
                    let (l, rest) = plain.split_first_chunk::<4>().ok_or_else(|| invalid("message without a length"))?;
                    plain = rest;
                    let t = u32::from_be_bytes(*l) as usize;
                    if t > MAX_MESSAGE {
                        return Err(invalid("message too large"));
                    }
                    *total.insert(t)
                }
            };
            data.extend(plain);
            if data.len() == total {
                return Ok(data);
            }
            // An empty frame makes no progress: accepting it would let the loop spin forever.
            if data.len() > total || plain.is_empty() {
                return Err(invalid("inconsistent length"));
            }
        }
    }

    async fn send_json(&mut self, v: &impl Serialize) -> io::Result<()> {
        self.send(&serde_json::to_vec(v)?).await
    }

    async fn receive_json<T: DeserializeOwned>(&mut self) -> io::Result<T> {
        serde_json::from_slice(&self.receive().await?).map_err(|_| invalid("unintelligible message"))
    }
}

/// Connects and checks that the other end is exactly the holder of `peer.key`.
async fn connect(peer: &Peer, private: &Secret, psk: &Secret, mode: u8, payload: &[u8]) -> io::Result<Connection> {
    let mut s = TcpStream::connect(&peer.address).await?;
    s.set_nodelay(true)?;
    let prologue = prologue(mode);
    let mut h = Builder::new(PATTERN.parse().map_err(invalid)?)
        .prologue(&prologue)
        .and_then(|b| b.local_private_key(&private.0))
        .and_then(|b| b.remote_public_key(&peer.key.0))
        .and_then(|b| b.psk(2, &psk.0))
        .and_then(|b| b.build_initiator())
        .map_err(invalid)?;
    let mut out = vec![mode];
    out.extend(handshake_step(&mut h, payload)?);
    s.write_all(&out).await?;
    let frame = read_frame(&mut s, MAX_HANDSHAKE).await?;
    h.read_message(&frame, &mut [0; MAX_HANDSHAKE]).map_err(|_| invalid("the other node does not have the expected keys"))?;
    Ok(Connection { s, noise: h.into_transport_mode().map_err(invalid)? })
}

pub struct NoiseTransport(pub Arc<Identity>);

impl Transport for NoiseTransport {
    fn channel(&self, _target: u64, peer: &Peer) -> Box<dyn Channel> {
        Box::new(NoiseChannel { me: self.0.clone(), peer: peer.clone(), conn: None, opening: JoinSet::new() })
    }
}

struct NoiseChannel {
    me: Arc<Identity>,
    peer: Peer,
    conn: Option<Connection>,
    /// One at most. It goes on after a request that could not wait for it: openraft gives each one less than 0.2 s, and between
    /// nodes that are far from each other, connecting takes longer than that.
    opening: JoinSet<io::Result<(Connection, Duration)>>,
}

/// The connection, and how long it took.
async fn open(me: Arc<Identity>, peer: Peer) -> io::Result<(Connection, Duration)> {
    let began = Instant::now();
    let c = timeout(OPENING, connect(&peer, &me.private, &me.psk, NODE, &[])).await??;
    Ok((c, began.elapsed()))
}

async fn ask(c: &mut Connection, bytes: &[u8]) -> io::Result<Response> {
    c.send(bytes).await?;
    c.receive_json().await
}

impl Channel for NoiseChannel {
    fn call<'a>(&'a mut self, p: &'a Request, limit: Duration) -> BoxFut<'a, Result<Response, TransportError>> {
        Box::pin(async move {
            let bytes = serde_json::to_vec(p).map_err(|e| TransportError::Unreachable(e.to_string()))?;
            let began = Instant::now();
            // The connection leaves the channel while in use: if this is cancelled halfway, it is dropped.
            let previous = self.conn.take();
            let mut delivered = false;
            let attempt = async {
                if let Some(mut c) = previous {
                    // It may have been closed for inactivity. Only openraft reuses channels, and its messages
                    // are safe to repeat.
                    if let Ok(r) = ask(&mut c, &bytes).await {
                        return Ok((c, Some(r)));
                    }
                }
                // Begun by an earlier request, so of openraft too: it may have been closed since.
                let mut earlier = !self.opening.is_empty();
                loop {
                    if self.opening.is_empty() {
                        self.opening.spawn(open(self.me.clone(), self.peer.clone()));
                    }
                    let (mut c, took) = match self.opening.join_next().await {
                        Some(Ok(Ok(x))) => x,
                        Some(Ok(Err(e))) if earlier || e.kind() == io::ErrorKind::TimedOut => {
                            earlier = false;
                            continue;
                        }
                        Some(Ok(Err(e))) => return Err(e),
                        _ => return Err(io::Error::other("the connection could not be opened")),
                    };
                    // Opening it is two round trips and an answer is one. Without time for it, it is kept for the next request.
                    if limit.saturating_sub(began.elapsed()) < took * 3 / 4 {
                        return Ok((c, None));
                    }
                    delivered = true;
                    match ask(&mut c, &bytes).await {
                        Ok(r) => return Ok((c, Some(r))),
                        Err(_) if earlier => earlier = false,
                        Err(e) => return Err(e),
                    }
                }
            };
            let failure = match timeout(limit, attempt).await {
                Ok(Ok((c, r))) => {
                    self.conn = Some(c);
                    match r {
                        Some(r) => return Ok(r),
                        None => "it connected too late for this request".into(),
                    }
                }
                Ok(Err(e)) => e.to_string(),
                Err(_) => "timed out".into(),
            };
            Err(if delivered { TransportError::NoResponse(failure) } else { TransportError::Unreachable(failure) })
        })
    }
}

/// Serves connections from other nodes until cancelled.
pub async fn serve(listener: TcpListener, node: Arc<Node>) {
    let handshakes = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    // Cancelling this task also cancels the open connections.
    let mut tasks = JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        let s = match listener.accept().await {
            Ok((s, _)) => s,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // Those not yet identified have their own quota and cannot crowd out the nodes.
        let (Ok(handshake), Ok(slot)) = (handshakes.clone().try_acquire_owned(), connections.clone().try_acquire_owned())
        else {
            continue;
        };
        let node = node.clone();
        tasks.spawn(async move {
            let _slot = slot;
            let _ = s.set_nodelay(true);
            let incoming = timeout(HANDSHAKE_TIMEOUT, receive_handshake(s, &node)).await;
            drop(handshake);
            match incoming {
                Ok(Ok(Incoming::Node { conn, key, first })) => handle(conn, key, first, &node).await,
                Ok(Ok(Incoming::Invitee { conn, key, data })) => admit(conn, key, data, &node).await,
                Ok(Err(e)) if e.kind() == io::ErrorKind::PermissionDenied => node.warn_rejected(&e.to_string()),
                _ => {}
            }
        });
    }
}

enum Incoming {
    Node { conn: Connection, key: PublicKey, first: Request },
    Invitee { conn: Connection, key: PublicKey, data: Newcomer },
}

#[derive(Serialize, Deserialize)]
struct Newcomer {
    #[serde(flatten)]
    data: NodeSpec,
    /// Of an earlier cluster. An earlier version does not say it, nor looks at it.
    #[serde(default)]
    highest_epoch: u64,
}

async fn receive_handshake(mut s: TcpStream, node: &Node) -> io::Result<Incoming> {
    let deny = |m: &str| io::Error::new(io::ErrorKind::PermissionDenied, m);
    let mode = s.read_u8().await?;
    if mode != NODE && mode != INVITEE {
        return Err(invalid("unknown mode"));
    }
    let prologue = prologue(mode);
    let me = node.identity();
    let mut h = Builder::new(PATTERN.parse().map_err(invalid)?)
        .prologue(&prologue)
        .and_then(|b| b.local_private_key(&me.private.0))
        .and_then(|b| b.build_responder())
        .map_err(invalid)?;
    let frame = read_frame(&mut s, MAX_HANDSHAKE).await?;
    let mut payload = [0; MAX_HANDSHAKE];
    let n = h.read_message(&frame, &mut payload).map_err(invalid)?;
    let key = h.get_remote_static().and_then(|k| k.try_into().ok()).map(PublicKey).ok_or_else(|| invalid("no key"))?;
    let invite: Option<[u8; INVITE_ID_LEN]> = payload[..n].try_into().ok();
    let psk = match (mode, invite) {
        (NODE, _) => me.psk.clone(),
        (_, Some(id)) => node.invite_secret(&id).ok_or_else(|| deny("unknown, used or expired invite"))?,
        _ => return Err(invalid("malformed invite")),
    };
    h.set_psk(2, &psk.0).map_err(invalid)?;
    s.write_all(&handshake_step(&mut h, &[])?).await?;
    let mut conn = Connection { s, noise: h.into_transport_mode().map_err(invalid)? };
    // Until the first message decrypts, nothing proves the other end has the shared key.
    let first_bytes = conn.receive().await?;
    let garbled = |_| invalid("unintelligible message");
    if mode == NODE {
        if node.identify(key).await.is_none() {
            return Err(deny("node with an unknown key"));
        }
        let first = serde_json::from_slice(&first_bytes).map_err(garbled)?;
        return Ok(Incoming::Node { conn, key, first });
    }
    // It is spent here, whatever happens next.
    if !invite.is_some_and(|id| node.spend_invite(&id)) {
        return Err(deny("unknown, used or expired invite"));
    }
    let data = serde_json::from_slice(&first_bytes).map_err(garbled)?;
    Ok(Incoming::Invitee { conn, key, data })
}

async fn handle(mut c: Connection, key: PublicKey, first: Request, node: &Node) {
    let mut p = first;
    loop {
        // Checked on every request: a node may stop being a member.
        let Some(origin) = node.identify(key).await else { return };
        let r = node.handle(origin, p).await;
        if !matches!(timeout(IDLE_TIMEOUT, c.send_json(&r)).await, Ok(Ok(()))) {
            return;
        }
        match timeout(IDLE_TIMEOUT, c.receive_json()).await {
            Ok(Ok(next)) => p = next,
            _ => return,
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Admission {
    Accepted { id: u64, psk: Secret, nodes: BTreeMap<u64, Peer> },
    Rejected(String),
}

async fn admit(mut c: Connection, key: PublicKey, new: Newcomer, node: &Node) {
    let (at, epoch) = (node.view().at().0, new.highest_epoch);
    if epoch > at {
        let why = format!("it started machines with the number {epoch}, in a cluster of before, and this cluster is at {at}: they would not start. Raise this one with `oxhive-cluster go-on-alone --above {epoch}` on one node");
        let _ = timeout(HANDSHAKE_TIMEOUT, c.send_json(&Admission::Rejected(why))).await;
        return;
    }
    let r = match node.admit(new.data, key).await {
        Ok((id, nodes)) => Admission::Accepted { id, psk: node.identity().psk.clone(), nodes },
        Err(e) => Admission::Rejected(e.to_string()),
    };
    let _ = timeout(HANDSHAKE_TIMEOUT, c.send_json(&r)).await;
}

/// Spends an invite and returns this node's identity, not saved yet.
pub async fn join_cluster(inv: &Invite, data: NodeSpec, highest_epoch: u64) -> Result<Identity> {
    data.validate().map_err(anyhow::Error::msg)?;
    let (private, public) = generate_keys();
    let mut c = timeout(HANDSHAKE_TIMEOUT, connect(&inv.peer, &private, &inv.secret, INVITEE, &inv.id))
        .await
        .context("the inviting node does not answer")?
        .context("the inviting node is unreachable or the invite no longer works")?;
    c.send_json(&Newcomer { data: data.clone(), highest_epoch }).await?;
    let r = timeout(Duration::from_secs(20), c.receive_json()).await.context("the inviting node does not answer")?;
    match r.context("the invite no longer works")? {
        Admission::Accepted { id, psk, nodes } => {
            Ok(Identity { id, data, private, public, psk, seeds: nodes })
        }
        Admission::Rejected(m) => bail!("{m}. The invite has been spent: ask for another one"),
    }
}
