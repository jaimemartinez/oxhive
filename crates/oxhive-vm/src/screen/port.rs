//! The port of the tools inside, held for as long as the machine runs. Whoever looks at the screen
//! comes to it and leaves without the guest seeing it close: the agent of Windows that finds nobody
//! when it starts uses a whole processor from then on, and it ends when somebody comes.
//!
//! While nobody looks, what the guest says is read and thrown away, one piece at a time.

use super::{Door, Opening, Wire, tools};
use crate::agent::{Line, line_of};
use crate::qmp::Endpoint;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, WriteHalf};
use tokio::sync::mpsc;

/// The one of a machine.
#[derive(Default)]
pub struct Port {
    held: Mutex<Held>,
    /// QEMU only attends one connection: two may not try at once.
    turn: tokio::sync::Mutex<()>,
}

#[derive(Default)]
enum Held {
    #[default]
    No,
    /// The machine with this process was started without it.
    Missing(u32),
    Yes(mpsc::Sender<DuplexStream>),
}

/// Where it is, from the list of QEMU, even if nobody has opened it inside yet.
pub fn place(chardevs: &Value, socket: &Path) -> Option<Endpoint> {
    let mut c = chardevs.as_array()?.iter().find(|c| c["label"] == tools::CHARDEV)?.clone();
    c["frontend-open"] = true.into();
    match line_of(&json!([c]), tools::CHARDEV, socket) {
        Line::Open(at) => Some(at),
        _ => None,
    }
}

async fn open(at: Endpoint) -> Option<Box<dyn Wire>> {
    match at {
        Endpoint::Tcp(p) => tokio::net::TcpStream::connect(("127.0.0.1", p)).await.ok().map(|s| Box::new(s) as _),
        #[cfg(unix)]
        Endpoint::Unix(p) => tokio::net::UnixStream::connect(p).await.ok().map(|s| Box::new(s) as _),
        #[cfg(not(unix))]
        Endpoint::Unix(_) => None,
    }
}

impl Port {
    fn settled(&self, pid: u32) -> bool {
        match &*self.held.lock().unwrap() {
            Held::No => false,
            Held::Missing(p) => *p == pid,
            Held::Yes(to) => !to.is_closed(),
        }
    }

    /// Takes it, if it was not held already. `at` is `None` if QEMU does not answer.
    pub async fn hold(&self, pid: u32, at: impl Future<Output = Option<Option<Endpoint>>>) {
        if self.settled(pid) {
            return;
        }
        let _turn = self.turn.lock().await;
        if self.settled(pid) {
            return;
        }
        let now = match at.await {
            None => return,
            Some(None) => Held::Missing(pid),
            Some(Some(at)) => {
                let Some(io) = open(at).await else { return };
                let (to, visits) = mpsc::channel(4);
                tokio::spawn(keep(io, visits));
                Held::Yes(to)
            }
        };
        *self.held.lock().unwrap() = now;
    }

    /// For whoever looks, unless the machine has none.
    pub fn door(self: &Arc<Self>) -> Option<Door> {
        if matches!(*self.held.lock().unwrap(), Held::Missing(_)) {
            return None;
        }
        let this = self.clone();
        Some(Box::new(move || -> Opening {
            let (ours, theirs) = tokio::io::duplex(64 << 10);
            let taken = matches!(&*this.held.lock().unwrap(), Held::Yes(to) if to.try_send(theirs).is_ok());
            Box::pin(async move { taken.then(|| Box::new(ours) as Box<dyn Wire>) })
        }))
    }

    /// The machine has ended.
    pub fn close(&self) {
        *self.held.lock().unwrap() = Held::No;
    }
}

/// The one who looks now, and whether the guest has already answered its greeting: what was said
/// before is not for it, and could begin halfway.
type Visitor = tokio::sync::Mutex<Option<(WriteHalf<DuplexStream>, bool)>>;

/// Until QEMU closes it or the machine is forgotten.
async fn keep(io: impl AsyncRead + AsyncWrite, mut visits: mpsc::Receiver<DuplexStream>) {
    let (mut r, mut w) = tokio::io::split(io);
    let visitor = Visitor::default();
    let hears = async {
        while let Ok(Some(chunk)) = piece(&mut r).await {
            let mut v = visitor.lock().await;
            if let Some((to, greeted)) = v.as_mut() {
                *greeted |= tools::is_greeting(&chunk[8..]);
                if *greeted && to.write_all(&chunk).await.is_err() {
                    *v = None;
                }
            }
        }
    };
    let says = async {
        while let Some(new) = visits.recv().await {
            let (mut from, to) = tokio::io::split(new);
            *visitor.lock().await = Some((to, false));
            // What the guest still expects of the last message.
            let mut left = 0usize;
            while let Ok(Some(chunk)) = piece(&mut from).await {
                if left == 0 {
                    left = tools::length(&chunk[8..]);
                }
                left = left.saturating_sub(chunk.len() - 8);
                if w.write_all(&chunk).await.is_err() {
                    return;
                }
            }
            *visitor.lock().await = None;
            // It left in the middle of a message: without its end, the guest would take the next one for it.
            if w.write_all(&[tools::filler(left), tools::goodbye()].concat()).await.is_err() {
                return;
            }
        }
    };
    tokio::select! { _ = hears => {} _ = says => {} }
}

/// A whole chunk with its header, or nothing if the other one left.
async fn piece(r: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Option<Vec<u8>>> {
    let mut chunk = vec![0; 8];
    if r.read_exact(&mut chunk).await.is_err() {
        return Ok(None);
    }
    let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as usize;
    if size > tools::MAX_SAID {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    chunk.resize(8 + size, 0);
    r.read_exact(&mut chunk[8..]).await?;
    Ok(Some(chunk))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;
    use tools::{Heard, Reader};

    async fn soon<T>(f: impl Future<Output = T>) -> T {
        timeout(Duration::from_secs(5), f).await.expect("it does not come")
    }

    async fn next(r: &mut Reader<impl AsyncRead + Unpin>) -> Heard {
        soon(async { loop { if let Some(h) = r.next().await.unwrap() { return h; } } }).await
    }

    #[tokio::test]
    async fn it_is_read_while_nobody_looks_and_each_one_is_greeted_from_the_beginning() {
        let (qemu, guest) = tokio::io::duplex(4 << 10);
        let (to, visits) = mpsc::channel(4);
        let keeper = tokio::spawn(keep(qemu, visits));
        let (gr, mut gw) = tokio::io::split(guest);
        // More than what fits: if nobody read it, this would not end.
        let caps = tools::tests::caps();
        let secret = caps.give(Some(&"secret ".repeat(20_000)));
        soon(gw.write_all(&secret)).await.unwrap();
        // Half of one, and somebody comes.
        soon(gw.write_all(&secret[..3 * 2056])).await.unwrap();
        let mut gr = gr;
        for n in 0..2 {
            let (ours, theirs) = tokio::io::duplex(64 << 10);
            to.send(theirs).await.unwrap();
            let (r, mut w) = tokio::io::split(ours);
            let mut looks = Reader::new(r);
            let hello = tools::announce(true);
            w.write_all(&hello).await.unwrap();
            let mut b = vec![0; hello.len()];
            soon(gr.read_exact(&mut b)).await.unwrap();
            assert_eq!(b, hello, "visit {n}");
            if n == 0 {
                soon(gw.write_all(&secret[3 * 2056..])).await.unwrap();
            }
            soon(gw.write_all(&[tools::tests::here(true, false), caps.offer()].concat())).await.unwrap();
            assert!(matches!(next(&mut looks).await, Heard::Here { .. }), "what was said before is not for it");
            assert_eq!(next(&mut looks).await, Heard::Copied(true));
            // It leaves in the middle of a piece of a message of several.
            let file = tools::file_piece(1, &[7; 5000]);
            w.write_all(&file[..2056 + 100]).await.unwrap();
            drop((looks, w));
            let mut b = vec![0; file.len()];
            soon(gr.read_exact(&mut b)).await.unwrap();
            assert_eq!(b[..2056], file[..2056]);
            assert!(b[2056..].chunks(2056).all(|c| c[..8] == file[2056..][..8] || c.len() < 2056));
            let bye = tools::goodbye();
            let mut b = vec![0; bye.len()];
            soon(gr.read_exact(&mut b)).await.unwrap();
            assert_eq!(b, bye, "the message is finished before saying goodbye");
        }
        assert!(!keeper.is_finished());
        drop(to);
        soon(keeper).await.unwrap();
    }

    #[tokio::test]
    async fn without_it_nobody_is_asked_twice() {
        let port = Arc::new(Port::default());
        assert!(port.door().unwrap()().await.is_none(), "it is not known yet");
        port.hold(7, async { Some(None) }).await;
        port.hold(7, async { panic!("it was known") }).await;
        assert!(port.door().is_none());
        port.hold(8, async { None }).await;
        port.close();
        assert!(port.door().is_some());
        let list = json!([{ "label": "tools", "filename": "disconnected:unix:/x/tools.sock,server=on", "frontend-open": false }]);
        assert!(matches!(place(&list, Path::new("/x/tools.sock")), Some(Endpoint::Unix(p)) if p == "/x/tools.sock"));
        assert!(place(&json!([{ "label": "text" }]), Path::new("/x")).is_none());
    }
}
