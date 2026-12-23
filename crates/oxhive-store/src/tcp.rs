//! TCP transport. Accepts ONLY loopback: it neither encrypts nor authenticates. Between
//! machines, messages will travel over the encrypted channel of the cluster module.

use crate::proto::{Lease, NodeId, Request, Response, Transport};
use crate::replica::Replica;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_FRAME: usize = 1 << 20;
const MAX_CONNECTIONS: usize = 32;
const QUEUE: usize = 256;
const CONNECT: Duration = Duration::from_secs(1);
const REPLY: Duration = Duration::from_secs(10);

fn require_loopback(addr: SocketAddr) -> io::Result<()> {
    if addr.ip().is_loopback() {
        return Ok(());
    }
    Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{addr} is not loopback: this transport is not encrypted")))
}

fn write_frame(s: &mut TcpStream, msg: &impl Serialize) -> io::Result<()> {
    let body = postcard::to_stdvec(msg).map_err(io::Error::other)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::other("message too large"));
    }
    let mut out = Vec::with_capacity(body.len() + 36);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(blake3::hash(&body).as_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out)
}

fn read_frame<T: DeserializeOwned>(s: &mut TcpStream) -> io::Result<T> {
    let mut head = [0; 36];
    s.read_exact(&mut head)?;
    let len = u32::from_le_bytes(head[..4].try_into().expect("4 bytes")) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::other("message too large"));
    }
    let mut body = vec![0; len];
    s.read_exact(&mut body)?;
    if blake3::hash(&body).as_bytes() != &head[4..] {
        return Err(io::Error::other("corrupted message"));
    }
    postcard::from_bytes(&body).map_err(io::Error::other)
}

pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    require_loopback(addr)?;
    TcpListener::bind(addr)
}

/// Serves writers. Does not return.
pub fn serve(listener: TcpListener, replica: Arc<Mutex<Replica>>) -> io::Result<()> {
    require_loopback(listener.local_addr()?)?;
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        let Ok((mut stream, peer)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if require_loopback(peer).is_err() || active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);
        let (replica, active) = (replica.clone(), active.clone());
        std::thread::spawn(move || {
            let _ = stream.set_nodelay(true);
            while let Ok((id, lease, req)) = read_frame::<(u64, Lease, Request)>(&mut stream) {
                // If another thread died halfway through a request, the replica is not used any further.
                let resp = match replica.lock() {
                    Ok(mut r) => r.handle(lease, req),
                    Err(_) => Response::Failed("replica out of service after an internal error".into()),
                };
                if write_frame(&mut stream, &(id, resp)).is_err() {
                    break;
                }
            }
            active.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

type Outgoing = (Instant, u64, Lease, Request);

pub struct TcpTransport {
    nodes: BTreeMap<NodeId, SyncSender<Outgoing>>,
    inbox: Mutex<Receiver<(NodeId, u64, Response)>>,
    start: Instant,
}

impl TcpTransport {
    pub fn new(nodes: BTreeMap<NodeId, SocketAddr>) -> io::Result<Self> {
        nodes.values().try_for_each(|a| require_loopback(*a))?;
        let (tx, inbox) = channel();
        let nodes = nodes.into_iter().map(|(node, addr)| {
            let (queue, jobs) = sync_channel(QUEUE);
            let tx = tx.clone();
            std::thread::spawn(move || worker(node, addr, jobs, tx));
            (node, queue)
        });
        Ok(Self { nodes: nodes.collect(), inbox: Mutex::new(inbox), start: Instant::now() })
    }
}

/// One thread per replica, so a dead one does not slow the rest. Ends when the queue closes.
fn worker(node: NodeId, addr: SocketAddr, jobs: Receiver<Outgoing>, tx: Sender<(NodeId, u64, Response)>) {
    let mut conn: Option<TcpStream> = None;
    for (queued, id, lease, req) in jobs {
        // After a while without a connection, stale requests are pointless: they were resent already.
        if queued.elapsed() > REPLY {
            continue;
        }
        let exchange = || -> io::Result<(u64, Response)> {
            let s = match &mut conn {
                Some(s) => s,
                None => {
                    let s = TcpStream::connect_timeout(&addr, CONNECT)?;
                    s.set_nodelay(true)?;
                    s.set_read_timeout(Some(REPLY))?;
                    s.set_write_timeout(Some(REPLY))?;
                    conn.insert(s)
                }
            };
            write_frame(s, &(id, lease, req))?;
            read_frame(s)
        };
        match exchange() {
            Ok((id, resp)) => {
                if tx.send((node, id, resp)).is_err() {
                    return;
                }
            }
            Err(_) => conn = None,
        }
    }
}

impl Transport for TcpTransport {
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request) {
        // With a full queue the message is lost, as in any network.
        if let Some(q) = self.nodes.get(&node) {
            let _ = q.try_send((Instant::now(), id, lease, req));
        }
    }

    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)> {
        self.inbox.get_mut().unwrap_or_else(PoisonError::into_inner).recv_timeout(timeout).ok()
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}
