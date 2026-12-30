//! The encrypted connections with the other nodes, and the transport of the writers over them.
//!
//! Each node keeps one connection to each of the others of a location for what it asks, and
//! answers on the ones that they open. A lost connection loses its messages, as in any network.

use crate::api::{Disk, DiskState, Pool, PutAside};
use crate::keeper::{Job, Keeper};
use crate::notes::Note;
use crate::node::{Identity, Places, agreed, fingerprint};
use crate::proto::{Lease, NodeId, Request, Response, Transport};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{self, AlertDescription};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const MAX_FRAME: usize = 32 << 20;
const QUEUE: usize = 256;
const CONNECT: Duration = Duration::from_secs(3);
/// Something is said at least this often, and it is over if nothing is heard in `SILENCE`.
const PING: Duration = Duration::from_millis(1000);
const SILENCE: Duration = Duration::from_millis(4000);
/// Until then, that there is no connection yet says nothing about the other node.
const FIRST: Duration = Duration::from_secs(15);

/// What the nodes say to each other. They are not all updated at once, so an earlier version hears a later one:
///
/// - What is not understood is ignored, and refused if it is a question. So a later version may add variants, always at the end, here
///   and in `Call`, `Reply`, `Request` and `Response`, and has to know what to do when it is refused.
/// - These go by position. What is already in them never changes, nor what is inside: a test has their bytes. Something else needs another variant.
/// - What is described in `api` goes as JSON (`plain`), where a field that is not known is ignored. Whoever adds one gives it a default.
/// - Anything else needs another number in `node::PROTOCOL`.
#[derive(Debug, Serialize, Deserialize)]
pub enum Msg {
    /// The first one: which location all the rest is about.
    Hello { pool: String },
    Ask(u64, Lease, Request),
    Answer(u64, Response),
    /// About a disk, to the node that may be using it.
    Call(u64, Call),
    Reply(u64, Reply),
    /// What this node knows, for whoever knows less.
    News(#[serde(with = "plain")] News),
    Ping,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Call {
    /// Whether some machine or tool has this disk open there.
    InUse(u64),
    /// Write down this disk.
    Keep(#[serde(with = "plain")] Disk),
    /// Keep this note, or send the one with this name.
    Put(Note),
    Get(String),
    /// Part of a disk, from the node that is using it.
    Read { disk: u64, block: u64, count: u32 },
    /// What was put aside, from the node that is using the disk. Only for those that keep the history: the rest do not know it.
    Asides(u64),
    TakeAside { disk: u64, pieces: Vec<(u64, u64)> },
    DiscardAside { disk: u64, pieces: Vec<(u64, u64)> },
    /// Not to let anybody there take this disk for a while, as it is about to be deleted, or to let them again. `No` if nobody had it, as in `InUse`.
    Hold { disk: u64, on: bool },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Yes,
    No,
    Note(Option<Note>),
    Data(#[serde(with = "serde_bytes")] Vec<u8>),
    Failed(String),
    Asides(#[serde(with = "plain")] Vec<PutAside>),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct News {
    #[serde(deserialize_with = "known")]
    pub pool: Option<Pool>,
    #[serde(deserialize_with = "each_known")]
    pub disks: Vec<Disk>,
    /// Of those that this node takes care of.
    #[serde(deserialize_with = "each_known")]
    pub states: Vec<DiskState>,
    pub problem: Option<String>,
    pub free: u64,
    pub total: u64,
    pub scrubbed: Option<u64>,
    pub damaged: u64,
}

/// As JSON inside a message that goes by position.
mod plain {
    use super::*;

    pub fn serialize<T: Serialize, S: serde::Serializer>(v: &T, s: S) -> Result<S::Ok, S::Error> {
        serde_bytes::serialize(&serde_json::to_vec(v).map_err(serde::ser::Error::custom)?, s)
    }

    pub fn deserialize<'a, T: DeserializeOwned, D: serde::Deserializer<'a>>(d: D) -> Result<T, D::Error> {
        let b: Vec<u8> = serde_bytes::deserialize(d)?;
        serde_json::from_slice(&b).map_err(serde::de::Error::custom)
    }
}

/// The one that there is, if it is understood.
fn known<'a, T: DeserializeOwned, D: serde::Deserializer<'a>>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// Those that are understood: one that a later version describes in another way does not hide the rest.
fn each_known<'a, T: DeserializeOwned, D: serde::Deserializer<'a>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// What the daemon does with what others say.
pub trait Attend: Send + Sync + 'static {
    /// The slot of that node in the location, if it belongs to it.
    fn slot(&self, pool: &str, fingerprint: &str) -> Option<NodeId>;
    fn keeper(&self, pool: &str) -> Option<Arc<Keeper>>;
    fn call(self: Arc<Self>, pool: &str, from: NodeId, call: Call) -> Reply;
    fn news(self: Arc<Self>, pool: &str, from: NodeId, news: News);
    /// What to say to a node that has just connected.
    fn tell(&self, pool: &str) -> News;
}

enum Waiter {
    Writer(Sender<(NodeId, u64, Response)>, u64),
    Call(Sender<Reply>),
}

/// The connection for what this node asks another one.
pub struct Link {
    pub slot: NodeId,
    connected: AtomicBool,
    /// Whether it has ever been, and since when it is tried.
    met: AtomicBool,
    since: Instant,
    tx: Mutex<Option<mpsc::Sender<Msg>>>,
    waiting: Mutex<HashMap<u64, Waiter>>,
    next: AtomicU64,
    closed: AtomicBool,
    close: Notify,
    /// Why there is no connection.
    pub why: Mutex<String>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why there is no connection with a node, after its name. `had`: it had let this one in.
fn cause(e: &io::Error, had: bool) -> String {
    if let Some(rustls::Error::AlertReceived(AlertDescription::NoApplicationProtocol)) = e.get_ref().and_then(|e| e.downcast_ref()) {
        return "has another version of Oxhive, which cannot keep replicated disks together with the one of this node: install the same one in both".into();
    }
    match e.kind() {
        io::ErrorKind::ConnectionRefused => "does not answer: its service of replicated disks is not running".into(),
        io::ErrorKind::TimedOut | io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable => "does not answer: it is off or there is no network to it".into(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe if had => "closed the connection: its service of replicated disks stopped, or it left the location".into(),
        // That is how `answer` refuses who is not of the location.
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe => "is on, but it is not in this location yet, or does not have this node in it".into(),
        _ => format!("does not answer ({e})"),
    }
}

impl Link {
    pub fn open(slot: NodeId, address: String, peer: String, pool: String, me: Arc<Identity>, attend: Arc<dyn Attend>) -> Arc<Self> {
        let link = Arc::new(Self {
            slot,
            connected: AtomicBool::new(false),
            met: AtomicBool::new(false),
            since: Instant::now(),
            tx: Mutex::new(None),
            waiting: Default::default(),
            next: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            close: Notify::new(),
            why: Mutex::new("has not been contacted yet".into()),
        });
        let l = link.clone();
        tokio::spawn(async move {
            while !l.closed.load(Ordering::Acquire) {
                let end = tokio::select! {
                    r = l.run(&address, &peer, &pool, &me, &attend) => r.err(),
                    _ = l.close.notified() => None,
                };
                let had = l.connected.swap(false, Ordering::AcqRel);
                *lock(&l.tx) = None;
                // Whoever waits for an answer to a call finds out now.
                lock(&l.waiting).clear();
                *lock(&l.why) = end.map_or("closed the connection".into(), |e| cause(&e, had));
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
        link
    }

    async fn run(&self, address: &str, peer: &str, pool: &str, me: &Arc<Identity>, attend: &Arc<dyn Attend>) -> io::Result<()> {
        let config = me.client(peer).map_err(io::Error::other)?;
        let open = async {
            let tcp = TcpStream::connect(address).await?;
            tcp.set_nodelay(true)?;
            let name = ServerName::try_from("oxhive-node").map_err(io::Error::other)?;
            TlsConnector::from(Arc::new(config)).connect(name, tcp).await
        };
        let tls = tokio::time::timeout(CONNECT, open).await.map_err(|_| io::Error::other("timed out"))??;
        if !agreed(tls.get_ref().1.alpn_protocol()) {
            return Err(io::Error::other("something else listens there"));
        }
        let (r, w) = tokio::io::split(tls);
        let (tx, rx) = mpsc::channel(QUEUE);
        let _ = tx.try_send(Msg::Hello { pool: pool.into() });
        let _ = tx.try_send(Msg::News(attend.tell(pool)));
        let read = async {
            let mut r = BufReader::with_capacity(1 << 18, r);
            loop {
                let body = tokio::time::timeout(SILENCE, receive(&mut r)).await.map_err(|_| io::Error::other("no answer"))??;
                if !self.connected.swap(true, Ordering::AcqRel) {
                    // It has let us in: from here on it is worth sending things.
                    *lock(&self.tx) = Some(tx.clone());
                    self.met.store(true, Ordering::Release);
                }
                match understand(&body) {
                    // As if it had not come, and at once.
                    Heard::Answer(id) => _ = lock(&self.waiting).remove(&id),
                    Heard::Known(Msg::Answer(id, resp)) => {
                        // With the lock taken until it is handed over: see `close`.
                        let mut waiting = lock(&self.waiting);
                        if let Some(Waiter::Writer(to, theirs)) = waiting.remove(&id) {
                            let _ = to.send((self.slot, theirs, resp));
                        }
                    }
                    Heard::Known(Msg::Reply(id, reply)) => {
                        if let Some(Waiter::Call(to)) = lock(&self.waiting).remove(&id) {
                            let _ = to.send(reply);
                        }
                    }
                    _ => {}
                }
            }
        };
        tokio::select! {
            r = read => r,
            r = write(w, rx) => r,
        }
    }

    /// Nothing that was asked here is answered after this: another connection with the same node comes next, and a
    /// writer counts on the answers of each replica coming in the order in which it gave them.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        lock(&self.waiting).clear();
        self.close.notify_one();
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// For the first time.
    pub fn connecting(&self) -> bool {
        !self.met.load(Ordering::Acquire) && self.young()
    }

    /// The other end may be starting too.
    pub fn young(&self) -> bool {
        self.since.elapsed() < FIRST
    }

    /// With a full queue or no connection the message is lost.
    fn post(&self, waiter: Option<Waiter>, msg: impl FnOnce(u64) -> Msg) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let Some(tx) = lock(&self.tx).clone() else { return };
        if let Some(w) = waiter {
            lock(&self.waiting).insert(id, w);
        }
        if tx.try_send(msg(id)).is_err() {
            lock(&self.waiting).remove(&id);
        }
    }

    pub fn ask(&self, to: &Sender<(NodeId, u64, Response)>, id: u64, lease: Lease, req: Request) {
        self.post(Some(Waiter::Writer(to.clone(), id)), |n| Msg::Ask(n, lease, req));
    }

    /// Asks and waits. `None` if there is no answer.
    pub fn call(&self, call: Call, limit: Duration) -> Option<Reply> {
        let (tx, rx) = channel();
        self.post(Some(Waiter::Call(tx)), |n| Msg::Call(n, call));
        rx.recv_timeout(limit).ok()
    }

    pub fn news(&self, news: News) {
        self.post(None, |_| Msg::News(news));
    }
}

async fn write(w: impl AsyncWrite + Unpin, mut rx: mpsc::Receiver<Msg>) -> io::Result<()> {
    let mut w = BufWriter::with_capacity(1 << 18, w);
    loop {
        let msg = match rx.try_recv() {
            Ok(m) => m,
            Err(_) => {
                tokio::time::timeout(SILENCE, w.flush()).await.map_err(|_| io::Error::other("the connection is stuck"))??;
                match tokio::time::timeout(PING, rx.recv()).await {
                    Ok(Some(m)) => m,
                    Ok(None) => return Ok(()),
                    Err(_) => Msg::Ping,
                }
            }
        };
        tokio::time::timeout(SILENCE, send(&mut w, &msg)).await.map_err(|_| io::Error::other("the connection is stuck"))??;
    }
}

async fn send(w: &mut (impl AsyncWrite + Unpin), msg: &impl Serialize) -> io::Result<()> {
    let body = postcard::to_stdvec(msg).map_err(io::Error::other)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::other("message too large"));
    }
    w.write_u32_le(body.len() as u32).await?;
    w.write_all(&body).await
}

async fn receive(r: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let len = r.read_u32_le().await? as usize;
    if len > MAX_FRAME {
        return Err(io::Error::other("message too large"));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    Ok(body)
}

/// Either what was said or, if it is not known here, what kind of thing it was.
#[derive(Debug)]
enum Heard {
    Known(Msg),
    /// A question that has to be refused with this.
    Question(Msg),
    /// The answer to what was asked with this number.
    Answer(u64),
    Other,
}

fn understand(body: &[u8]) -> Heard {
    if let Ok(m) = postcard::from_bytes(body) {
        return Heard::Known(m);
    }
    const WHY: &str = "this node has another version of Oxhive, which does not know what it was asked";
    // Those that carry a number have it first.
    match postcard::take_from_bytes::<(u32, u64)>(body) {
        Ok(((1, id), _)) => Heard::Question(Msg::Answer(id, Response::Failed(WHY.into()))),
        Ok(((3, id), _)) => Heard::Question(Msg::Reply(id, Reply::Failed(WHY.into()))),
        Ok(((2 | 4, id), _)) => Heard::Answer(id),
        _ => Heard::Other,
    }
}

/// Answers the paired nodes; anybody else does not get past the handshake.
pub async fn serve(listener: TcpListener, me: Arc<Identity>, attend: Arc<dyn Attend>) -> io::Result<()> {
    let acceptor = TlsAcceptor::from(Arc::new(me.server().map_err(io::Error::other)?));
    // Only for those who have not said yet who they are.
    let (room, places) = (Arc::new(tokio::sync::Semaphore::new(256)), Arc::new(Places::default()));
    loop {
        let place = room.clone().acquire_owned().await.map_err(io::Error::other)?;
        let Ok((tcp, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (acceptor, attend, me, places) = (acceptor.clone(), attend.clone(), me.clone(), places.clone());
        tokio::spawn(async move {
            let _ = tcp.set_nodelay(true);
            let Ok(Ok(tls)) = tokio::time::timeout(CONNECT, acceptor.accept(tcp)).await else { return };
            let seen = tls.get_ref().1.peer_certificates().and_then(|c| c.first()).map(|c| fingerprint(c));
            if let Some(peer) = seen.filter(|_| agreed(tls.get_ref().1.alpn_protocol())) {
                let Some(_taken) = places.take(&peer) else { return };
                drop(place);
                let _ = answer(tls, &peer, &me, attend).await;
            }
        });
    }
}

async fn answer(tls: tokio_rustls::server::TlsStream<TcpStream>, peer: &str, me: &Identity, attend: Arc<dyn Attend>) -> io::Result<()> {
    let (r, w) = tokio::io::split(tls);
    let mut r = BufReader::with_capacity(1 << 18, r);
    let hello = tokio::time::timeout(SILENCE, receive(&mut r)).await.map_err(io::Error::other)??;
    let Heard::Known(Msg::Hello { pool }) = understand(&hello) else { return Ok(()) };
    let (tx, rx) = mpsc::channel(QUEUE * 4);
    let _ = tx.try_send(Msg::Ping);
    let read = async {
        loop {
            let body = tokio::time::timeout(SILENCE, receive(&mut r)).await.map_err(io::Error::other)??;
            // At every message: it may have been unpaired or taken out of the location.
            let Some(slot) = attend.slot(&pool, peer).filter(|_| me.trusts(peer)) else { return Err(io::Error::other("not a member")) };
            let tx = tx.clone();
            match understand(&body) {
                Heard::Question(no) => _ = tx.try_send(no),
                Heard::Known(Msg::Ask(id, lease, req)) => match attend.keeper(&pool) {
                    // If its queue is full it is not reading: the answer is lost and it will ask again.
                    Some(k) => k.send(Job::Ask(lease, req, Box::new(move |resp| _ = tx.try_send(Msg::Answer(id, resp))))),
                    None => _ = tx.try_send(Msg::Answer(id, Response::Failed("this node does not keep that location".into()))),
                },
                Heard::Known(Msg::Call(id, call)) => {
                    let (attend, pool) = (attend.clone(), pool.clone());
                    tokio::task::spawn_blocking(move || _ = tx.try_send(Msg::Reply(id, attend.call(&pool, slot, call))));
                }
                Heard::Known(Msg::News(n)) => {
                    let (attend, pool) = (attend.clone(), pool.clone());
                    tokio::task::spawn_blocking(move || attend.news(&pool, slot, n)).await.map_err(io::Error::other)?;
                }
                _ => {}
            }
        }
    };
    tokio::select! {
        r = read => r,
        r = write(w, rx) => r,
    }
}

pub type Links = Arc<RwLock<BTreeMap<NodeId, Arc<Link>>>>;

/// How a writer reaches the replicas.
pub struct Lines {
    me: NodeId,
    keeper: Option<Arc<Keeper>>,
    links: Links,
    tx: Sender<(NodeId, u64, Response)>,
    rx: Receiver<(NodeId, u64, Response)>,
    start: Instant,
}

impl Lines {
    pub fn new(me: NodeId, keeper: Option<Arc<Keeper>>, links: Links) -> Self {
        let (tx, rx) = channel();
        Self { me, keeper, links, tx, rx, start: Instant::now() }
    }
}

impl Transport for Lines {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        if node == self.me {
            let tx = self.tx.clone();
            if let Some(k) = &self.keeper {
                k.send(Job::Ask(lease, req, Box::new(move |r| _ = tx.send((node, id, r)))));
            }
        } else if let Some(l) = self.links.read().unwrap_or_else(PoisonError::into_inner).get(&node) {
            l.ask(&self.tx, id, lease, req);
        }
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        if timeout.is_zero() { self.rx.try_recv().ok() } else { self.rx.recv_timeout(timeout).ok() }
    }

    fn reachable(&self, node: NodeId) -> bool {
        node == self.me && self.keeper.is_some() || self.links.read().unwrap_or_else(PoisonError::into_inner).get(&node).is_some_and(|l| l.connected())
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the library of the connections says is not for the person who reads it.
    #[test]
    fn a_node_that_refuses_is_told_in_words() {
        let eof = io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed connection: https://docs.rs/rustls");
        assert!(cause(&eof, false).contains("not in this location yet"));
        assert!(cause(&eof, true).contains("stopped"));
        let other = io::Error::new(io::ErrorKind::InvalidData, rustls::Error::AlertReceived(AlertDescription::NoApplicationProtocol));
        assert!(cause(&other, false).contains("another version"));
    }

    fn disk() -> Disk {
        serde_json::from_value(serde_json::json!({ "format": 1, "id": 9, "pool": "p", "label": "l", "size_gib": 1, "rules": { "copies": 1, "failures": 0 }, "at": { "nodes": [1], "witness": null }, "created": 5, "deleted": false })).unwrap()
    }

    /// A node that is not updated yet reads these. If this fails, what has to change is not the test: see `Msg`.
    #[test]
    fn what_goes_by_position_does_not_change() {
        use crate::Key;
        use crate::proto::{Found, Item, Standing};
        let lease = Lease { vol: 1, epoch: 2, nonce: 3 };
        let ask = |r| Msg::Ask(300, lease, r);
        let answer = |r| Msg::Answer(7, r);
        let key = Key { epoch: 4, version: 5 };
        let standing = Standing { suspicion: 1, healthy: true, sealed: 2 };
        let note = Note { name: "n".into(), epoch: 1, turn: 2, text: "t".into() };
        let all: &[(Msg, &[u8])] = &[
            (Msg::Hello { pool: "p1".into() }, &[0, 2, b'p', b'1']),
            (ask(Request::Prepare { blocks: 8, guard: Some(9) }), &[1, 0xac, 2, 1, 2, 3, 0, 8, 1, 9]),
            (ask(Request::Peek), &[1, 0xac, 2, 1, 2, 3, 1]),
            (ask(Request::Inventory { from: 6 }), &[1, 0xac, 2, 1, 2, 3, 2, 6]),
            (ask(Request::Write { items: vec![Item { block: 6, key, data: Some(vec![7, 8]) }, Item { block: 7, key, data: None }], joining: true }), &[1, 0xac, 2, 1, 2, 3, 3, 2, 6, 4, 5, 1, 2, 7, 8, 7, 4, 5, 0, 1]),
            (ask(Request::Seal { suspicion: 6 }), &[1, 0xac, 2, 1, 2, 3, 4, 6]),
            (ask(Request::Beat), &[1, 0xac, 2, 1, 2, 3, 5]),
            (ask(Request::Read { blocks: vec![6, 7] }), &[1, 0xac, 2, 1, 2, 3, 6, 2, 6, 7]),
            (ask(Request::Scrub { bytes: 6 }), &[1, 0xac, 2, 1, 2, 3, 7, 6]),
            (ask(Request::Rehearse), &[1, 0xac, 2, 1, 2, 3, 8]),
            (answer(Response::Ok(standing)), &[2, 7, 0, 1, 1, 2]),
            (answer(Response::Inventory { standing, blocks: vec![(6, key, true)], next: Some(9) }), &[2, 7, 1, 1, 1, 2, 1, 6, 4, 5, 1, 1, 9]),
            (answer(Response::Written), &[2, 7, 2]),
            (answer(Response::Blocks(vec![None, Some(Found { key, data: Some(vec![9]) })])), &[2, 7, 3, 2, 0, 1, 4, 5, 1, 1, 9]),
            (answer(Response::Peeked { promised: 1, nonce: 2, guard: 3, sealed: 4, healthy: true, lost: 5, stored: 6 }), &[2, 7, 4, 1, 2, 3, 4, 1, 5, 6]),
            (answer(Response::Scrubbed { read: 1, lost: vec![2] }), &[2, 7, 5, 1, 1, 2]),
            (answer(Response::Fenced { epoch: 1 }), &[2, 7, 6, 1]),
            (answer(Response::Outdated { guard: 1 }), &[2, 7, 7, 1]),
            (answer(Response::NotReady), &[2, 7, 8]),
            (answer(Response::NoSpace), &[2, 7, 9]),
            (answer(Response::Failed("x".into())), &[2, 7, 10, 1, b'x']),
            (Msg::Call(7, Call::InUse(1)), &[3, 7, 0, 1]),
            (Msg::Call(7, Call::Put(note.clone())), &[3, 7, 2, 1, b'n', 1, 2, 1, b't']),
            (Msg::Call(7, Call::Get("n".into())), &[3, 7, 3, 1, b'n']),
            (Msg::Call(7, Call::Read { disk: 1, block: 2, count: 3 }), &[3, 7, 4, 1, 2, 3]),
            (Msg::Call(7, Call::Asides(1)), &[3, 7, 5, 1]),
            (Msg::Call(7, Call::TakeAside { disk: 1, pieces: vec![(2, 3)] }), &[3, 7, 6, 1, 1, 2, 3]),
            (Msg::Call(7, Call::DiscardAside { disk: 1, pieces: vec![(2, 3)] }), &[3, 7, 7, 1, 1, 2, 3]),
            (Msg::Call(7, Call::Hold { disk: 1, on: true }), &[3, 7, 8, 1, 1]),
            (Msg::Reply(7, Reply::Yes), &[4, 7, 0]),
            (Msg::Reply(7, Reply::No), &[4, 7, 1]),
            (Msg::Reply(7, Reply::Note(Some(note))), &[4, 7, 2, 1, 1, b'n', 1, 2, 1, b't']),
            (Msg::Reply(7, Reply::Data(vec![5])), &[4, 7, 3, 1, 5]),
            (Msg::Reply(7, Reply::Failed("x".into())), &[4, 7, 4, 1, b'x']),
            (Msg::Reply(7, Reply::Asides(vec![])), &[4, 7, 5, 2, b'[', b']']),
            (Msg::Ping, &[6]),
        ];
        for (msg, bytes) in all {
            assert_eq!(postcard::to_stdvec(msg).unwrap(), *bytes, "{msg:?}");
            assert!(matches!(understand(bytes), Heard::Known(m) if format!("{m:?}") == format!("{msg:?}")), "{msg:?}");
        }
        // Those with JSON inside, whose length comes first.
        for (msg, start) in [(Msg::Call(7, Call::Keep(disk())), &[3, 7, 1][..]), (Msg::News(News::default()), &[5][..])] {
            let b = postcard::to_stdvec(&msg).unwrap();
            let (_, json) = postcard::take_from_bytes::<u64>(&b[start.len()..]).unwrap();
            assert!(b.starts_with(start) && json.starts_with(b"{") && json.ends_with(b"}"), "{msg:?}");
        }
    }

    /// Kinds that are not known: a question is refused, an answer is as if it had not come, and the rest is ignored.
    #[test]
    fn what_a_later_version_says_is_refused_or_ignored() {
        assert!(matches!(understand(&[1, 0xac, 2, 1, 2, 3, 99, 1]), Heard::Question(Msg::Answer(300, Response::Failed(_)))));
        assert!(matches!(understand(&[3, 0xac, 2, 99, 1]), Heard::Question(Msg::Reply(300, Reply::Failed(_)))));
        assert!(matches!(understand(&[2, 0xac, 2, 99, 1]), Heard::Answer(300)));
        assert!(matches!(understand(&[4, 0xac, 2, 99, 1]), Heard::Answer(300)));
        for other in [&[99, 1, 2][..], &[], &[5, 1, 2]] {
            assert!(matches!(understand(other), Heard::Other), "{other:?}");
        }
        // Something more after what is known.
        assert!(matches!(understand(&[0, 2, b'p', b'1', 7, 7]), Heard::Known(Msg::Hello { pool }) if pool == "p1"));
    }

    /// With fields that are not known in every place, and with a disk, a state and a location that are something else.
    #[test]
    fn news_of_a_later_version_are_read_as_far_as_they_are_known() {
        let mut d = serde_json::to_value(disk()).unwrap();
        d["more"] = 1.into();
        d["at"]["more"] = 1.into();
        let state = serde_json::json!({ "id": 9, "more": [1], "safety": "a_new_one", "words": "w", "done": null, "left": null, "used_by": "n2", "at": 3 });
        let pool = serde_json::json!({ "id": "p", "name": "p", "rev": 2, "more": {}, "members": [{ "more": 1, "slot": 1, "fingerprint": "f", "name": "n", "address": "a:1", "witness": false }] });
        let read = |v: serde_json::Value| {
            let mut b = vec![5];
            b.extend(postcard::to_stdvec(&serde_bytes::ByteBuf::from(serde_json::to_vec(&v).unwrap())).unwrap());
            match understand(&b) {
                Heard::Known(Msg::News(n)) => n,
                other => panic!("{other:?}"),
            }
        };
        let n = read(serde_json::json!({ "more": 1, "pool": pool, "disks": [{ "format": 2, "parts": [] }, d], "states": [7, state], "free": 5, "total": 6 }));
        assert_eq!((n.disks, n.free, n.total, n.damaged), (vec![disk()], 5, 6, 0));
        assert_eq!((n.states.len(), n.states[0].safety, n.states[0].words.as_str()), (1, crate::api::Safety::Unknown, "w"));
        assert_eq!(n.pool.unwrap().members[0].slot, 1);
        let n = read(serde_json::json!({ "pool": { "id": 5 }, "free": 5 }));
        assert!(n.pool.is_none() && n.free == 5);
    }

    /// What was asked in a connection that is replaced by another one is not answered any more.
    #[test]
    fn a_closed_connection_answers_nothing() {
        let (to, from) = channel();
        let (tx, _rx) = mpsc::channel(4);
        let link = Link {
            slot: 2,
            connected: AtomicBool::new(true),
            met: AtomicBool::new(true),
            since: Instant::now(),
            tx: Mutex::new(Some(tx)),
            waiting: Default::default(),
            next: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            close: Notify::new(),
            why: Default::default(),
        };
        link.ask(&to, 7, Lease { vol: 1, epoch: 1, nonce: 1 }, Request::Beat);
        assert_eq!(lock(&link.waiting).len(), 1);
        drop(to);
        link.close();
        assert!(lock(&link.waiting).is_empty());
        assert!(from.recv().is_err(), "nobody is left that could answer");
    }
}
