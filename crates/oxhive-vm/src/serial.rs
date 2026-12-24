//! The serial port of each machine, as text: what servers write while they start and where they
//! let one in when nothing else works. It is read from the start, so that who opens it later finds
//! what was said, up to a limit.

use crate::api::App;
use crate::error::{Error, Result};
use crate::qmp::Endpoint;
use crate::screen::{Visit, Watch, same_site, watch};
use crate::users_api::me;
use axum::{
    Extension,
    extract::{Path, State, WebSocketUpgrade, ws::{Message, WebSocket}},
    http::HeaderMap,
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, watch as signal};

/// Name of its connection in QEMU.
pub const CHARDEV: &str = "text";
/// What is remembered of each machine.
const KEPT: usize = 256 << 10;
const MAX_PIECE: usize = 32 << 10;
const MAX_LOOKING: usize = 16;

/// The one of a machine.
#[derive(Default)]
pub struct Serial(Mutex<Option<Arc<Line>>>);

pub struct Line {
    past: Mutex<Past>,
    /// How much was said in all; goes up with each piece.
    told: signal::Sender<u64>,
    to_guest: mpsc::Sender<Vec<u8>>,
    looking: AtomicUsize,
}

#[derive(Default)]
struct Past {
    bytes: VecDeque<u8>,
    end: u64,
}

impl Past {
    fn add(&mut self, b: &[u8]) -> u64 {
        self.bytes.extend(b);
        let extra = self.bytes.len().saturating_sub(KEPT);
        self.bytes.drain(..extra);
        self.end += b.len() as u64;
        self.end
    }

    /// From there on, and where it ends. What was already forgotten is skipped.
    fn since(&self, from: u64) -> (Vec<u8>, u64) {
        let first = self.end - self.bytes.len() as u64;
        let at = from.max(first);
        let b: Vec<u8> = self.bytes.iter().skip((at - first) as usize).take(MAX_PIECE).copied().collect();
        let to = at + b.len() as u64;
        (b, to)
    }
}

impl Serial {
    pub fn line(&self) -> Option<Arc<Line>> {
        self.0.lock().unwrap().clone().filter(|l| !l.over())
    }

    /// Listens to it, if it was not already.
    pub async fn follow(&self, at: impl Future<Output = Option<Endpoint>>) {
        if self.line().is_some() {
            return;
        }
        let Some(ep) = at.await else { return };
        let io = match ep {
            Endpoint::Tcp(port) => tokio::net::TcpStream::connect(("127.0.0.1", port)).await.map(|s| Box::new(s) as Box<dyn crate::screen::Wire>),
            #[cfg(unix)]
            Endpoint::Unix(path) => tokio::net::UnixStream::connect(path).await.map(|s| Box::new(s) as _),
            #[cfg(not(unix))]
            Endpoint::Unix(_) => return,
        };
        let Ok(io) = io else { return };
        let mut now = self.0.lock().unwrap();
        // Another one may have been faster; QEMU keeps the first.
        if now.as_ref().is_none_or(|l| l.over()) {
            // It is the same machine: what was said before is still worth reading.
            let past = now.take().map(|l| std::mem::take(&mut *l.past.lock().unwrap())).unwrap_or_default();
            *now = Some(Line::new(io, past));
        }
    }

    /// Leaves QEMU, and forgets.
    pub fn close(&self) {
        *self.0.lock().unwrap() = None;
    }
}

impl Line {
    fn new(io: impl AsyncRead + AsyncWrite + Send + 'static, past: Past) -> Arc<Self> {
        let (to_guest, mut said) = mpsc::channel::<Vec<u8>>(64);
        let line = Arc::new(Self { told: signal::channel(past.end).0, past: Mutex::new(past), to_guest, looking: AtomicUsize::new(0) });
        // When nobody has the line any more, this one ends too.
        let weak = Arc::downgrade(&line);
        let mut told = line.told.subscribe();
        tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(io);
            let hears = async {
                let mut b = vec![0; 8192];
                while let Ok(n @ 1..) = r.read(&mut b).await {
                    let Some(l) = weak.upgrade() else { return };
                    let end = l.past.lock().unwrap().add(&b[..n]);
                    l.told.send_replace(end);
                }
            };
            // A guest that does not read holds up whoever writes, and not what it says.
            let says = async {
                while let Some(m) = said.recv().await {
                    if w.write_all(&m).await.is_err() {
                        return;
                    }
                }
                std::future::pending().await
            };
            let forgotten = async { while told.changed().await.is_ok() {} };
            tokio::select! { _ = hears => {} _ = says => {} _ = forgotten => {} }
        });
        line
    }

    fn over(&self) -> bool {
        self.to_guest.is_closed()
    }
}

struct Looks(Arc<Line>);

impl Drop for Looks {
    fn drop(&mut self) {
        self.0.looking.fetch_sub(1, Ordering::Relaxed);
    }
}

/// In both directions, bytes as they are. What there is to tell goes apart, in JSON.
pub async fn text(State(app): State<App>, Path(id): Path<u32>, headers: HeaderMap, ws: WebSocketUpgrade, Extension(visit): Extension<Visit>) -> Result<Response> {
    if !me().is_remote() {
        same_site(&headers)?;
    }
    let line = app.manager.text(id).await;
    if let Err(e) = &line
        && e.status == axum::http::StatusCode::NOT_FOUND
    {
        return Err(line.err().unwrap());
    }
    Ok(ws.max_message_size(64 << 10).on_upgrade(async move |mut socket| {
        let line = line.and_then(|l| if l.looking.fetch_add(1, Ordering::Relaxed) >= MAX_LOOKING {
            drop(Looks(l));
            Err(Error::conflict("Too many people have this text console open"))
        } else {
            Ok(Looks(l))
        });
        match line {
            Ok(l) => attend(socket, l, visit).await,
            Err(e) => {
                let _ = socket.send(Message::Text(json!({ "t": "none", "why": e.message }).to_string().into())).await;
                let _ = socket.send(Message::Close(None)).await;
            }
        }
    }))
}

async fn attend(socket: WebSocket, line: Looks, visit: Visit) {
    let line = &line.0;
    let (mut tx, mut rx) = socket.split();
    let state = Watch::default();
    let hears = async {
        while let Some(Ok(m)) = rx.next().await {
            state.heard();
            if let Message::Binary(b) = m {
                state.used();
                // It waits for a guest that is slow to read.
                if line.to_guest.send(b.into()).await.is_err() {
                    break;
                }
            }
        }
        ""
    };
    let shows = async {
        let (mut told, mut at) = (line.told.subscribe(), 0);
        loop {
            told.borrow_and_update();
            let (b, to) = line.past.lock().unwrap().since(at);
            at = to;
            let sent = if !b.is_empty() {
                tx.send(Message::Binary(b.into())).await
            } else if line.over() {
                return "The machine was shut down";
            } else {
                match tokio::time::timeout(Duration::from_secs(15), told.changed()).await {
                    // Letters that come one by one travel together.
                    Ok(Ok(())) => { tokio::time::sleep(Duration::from_millis(5)).await; Ok(()) }
                    Ok(Err(_)) => return "The machine was shut down",
                    Err(_) => tx.send(Message::Ping(Default::default())).await,
                }
            };
            if sent.is_err() {
                return "";
            }
        }
    };
    let gone = line.to_guest.closed();
    let why = tokio::select! {
        w = hears => w,
        w = shows => w,
        w = watch(&state, &visit) => w,
        _ = async { gone.await; tokio::time::sleep(Duration::from_millis(300)).await } => "The machine was shut down",
    };
    state.end(&visit).await;
    let bye = async {
        if !why.is_empty() {
            let _ = tx.send(Message::Text(json!({ "t": "end", "why": why }).to_string().into())).await;
        }
        let _ = tx.send(Message::Close(None)).await;
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), bye).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_up_to_a_limit() {
        let mut p = Past::default();
        assert_eq!(p.since(0), (vec![], 0));
        p.add(b"hello ");
        p.add(b"world");
        assert_eq!(p.since(0), (b"hello world".to_vec(), 11));
        assert_eq!(p.since(6), (b"world".to_vec(), 11));
        assert_eq!(p.since(11), (vec![], 11));
        for _ in 0..100 {
            p.add(&[b'x'; 10_000]);
        }
        assert_eq!(p.bytes.len(), KEPT);
        let (b, to) = p.since(3);
        assert_eq!((b.len(), to), (MAX_PIECE, 11 + 1_000_000 - KEPT as u64 + MAX_PIECE as u64), "it goes on from what is left");
    }

    #[tokio::test]
    async fn follows_and_lets_go() {
        let (ours, mut guest) = tokio::io::duplex(64);
        let line = Line::new(ours, Past::default());
        let mut told = line.told.subscribe();
        guest.write_all(b"login: ").await.unwrap();
        told.changed().await.unwrap();
        assert_eq!(line.past.lock().unwrap().since(0).0, b"login: ");
        line.to_guest.send(b"root\n".to_vec()).await.unwrap();
        let mut b = [0; 5];
        guest.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"root\n");
        // Nobody has it: the port is free for another one.
        drop((line, told));
        assert_eq!(tokio::time::timeout(Duration::from_secs(2), guest.read(&mut b)).await.unwrap().unwrap(), 0);
    }

    #[tokio::test]
    async fn a_guest_that_does_not_read_is_still_heard() {
        let (ours, mut guest) = tokio::io::duplex(16);
        let line = Line::new(ours, Past::default());
        while line.to_guest.try_send(vec![b'x'; 1000]).is_ok() {
            tokio::task::yield_now().await;
        }
        guest.write_all(b"still here").await.unwrap();
        let mut told = line.told.subscribe();
        while line.past.lock().unwrap().end < 10 {
            tokio::time::timeout(Duration::from_secs(2), told.changed()).await.unwrap().unwrap();
        }
        drop(guest);
        tokio::time::timeout(Duration::from_secs(2), line.to_guest.closed()).await.unwrap();
        assert!(line.over());
    }
}
