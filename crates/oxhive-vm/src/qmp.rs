//! Minimal client for QMP, the QEMU control protocol (line-delimited JSON).
//! One connection is kept per VM, because QEMU serves only one client at a time.

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};

#[cfg(target_os = "linux")]
mod devices;
#[cfg(target_os = "linux")]
mod sockets;
mod screen;

/// For what somebody is waiting to see, or has another way out.
const QUICK: Duration = Duration::from_secs(5);
const QUICK_COMMANDS: [&str; 7] = ["query-status", "query-name", "query-blockstats", "query-chardev", "screendump", "input-send-event", "quit"];
/// Anything else may have to wait for the disks, which on a busy node take their time.
const PATIENT: Duration = Duration::from_secs(60);
/// They go over the tables of the whole disk: some seconds for each 100 GiB that it has.
const LONG: Duration = Duration::from_secs(900);
const LONG_COMMANDS: [&str; 2] = ["transaction", "blockdev-snapshot-delete-internal-sync"];

/// Of one line. The longest that QEMU has reason to say describes all the disks with all their snapshots, and is far shorter.
/// What it says is kept here before it is understood, so it cannot be as long as it likes.
const LONGEST: usize = 16 << 20;
/// To read what is left when nothing more is asked. It may never stop talking.
const LAST_WORDS: Duration = Duration::from_secs(2);
/// Many more disks than any machine has.
const MOST_ERRORS: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Endpoint {
    /// Port on 127.0.0.1 (Windows).
    Tcp(u16),
    /// Unix socket inside the data folder.
    Unix(String),
}

/// QEMU answered with an error. Any other failure is not knowing what it did.
#[derive(Debug)]
pub struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

const CLOSED: &str = "QEMU closed the connection";

fn gone(e: std::io::Error) -> anyhow::Error {
    if crate::nodes::is_cut(&e) { anyhow::anyhow!(CLOSED) } else { e.into() }
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

struct Client {
    rx: BufReader<ReadHalf<Box<dyn Stream>>>,
    /// What has come of the next line. It stays if whoever reads it is called off.
    line: Vec<u8>,
    tx: WriteHalf<Box<dyn Stream>>,
    /// Somebody left while a question was being written: what is written next would be read as its end.
    halfway: bool,
    #[cfg(target_os = "linux")]
    sockets: Option<sockets::Sockets>,
    /// It said that its guest or a person switched it off.
    off: bool,
    /// It said that a device is no longer there, or that its guest took or gave back memory.
    unplugged: bool,
    /// Disks on which it paused its guest, and why.
    errors: Vec<(String, String)>,
    /// Of what was asked last. QEMU gives whoever connects next the answer that somebody who left
    /// was waiting for, and from then on each one would be taken for that of the next question.
    asked: String,
}

/// Never the same, not even in another server.
fn number() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static START: LazyLock<u128> = LazyLock::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    format!("{}-{:x}-{}", std::process::id(), *START, NEXT.fetch_add(1, Ordering::Relaxed))
}

impl Client {
    async fn new(stream: Box<dyn Stream>) -> Result<Self> {
        let (rx, tx) = tokio::io::split(stream);
        let mut c = Self { rx: BufReader::new(rx), line: vec![], tx, halfway: false, #[cfg(target_os = "linux")] sockets: None, off: false, unplugged: false, errors: vec![], asked: String::new() };
        loop {
            let m = c.read().await?;
            if m.get("QMP").is_some() {
                break;
            }
            ensure!(m.get("id").is_some(), "unexpected QMP greeting");
        }
        if let Err(e) = c.execute("qmp_capabilities", None).await? {
            bail!("QMP refused the connection: {e}");
        }
        Ok(c)
    }

    async fn next(&mut self) -> Result<Vec<u8>> {
        loop {
            let got = self.rx.fill_buf().await.map_err(gone)?;
            ensure!(!got.is_empty(), CLOSED);
            let end = got.iter().position(|b| *b == b'\n');
            let n = end.map_or(got.len(), |i| i + 1);
            ensure!(self.line.len() + n <= LONGEST, "QEMU said more than there is any reason to say");
            self.line.extend(&got[..n]);
            self.rx.consume(n);
            if end.is_some() {
                return Ok(std::mem::take(&mut self.line));
            }
        }
    }

    async fn read(&mut self) -> Result<Value> {
        let msg: Value = serde_json::from_slice(&self.next().await?)?;
        self.off |= msg["event"] == "SHUTDOWN" && msg["data"]["reason"] != "guest-panic" && msg["data"]["reason"] != "host-error";
        self.unplugged |= msg["event"] == "DEVICE_DELETED" && msg["data"]["device"].is_string() || msg["event"] == "MEMORY_DEVICE_SIZE_CHANGE";
        if msg["event"] == "BLOCK_IO_ERROR" && msg["data"]["action"] == "stop" && self.errors.len() < MOST_ERRORS {
            let word = |k: &str| msg["data"][k].as_str().unwrap_or_default().chars().take(200).collect::<String>();
            self.errors.push((word("device"), word("reason")));
        }
        Ok(msg)
    }

    /// What it said before ending is still there to be read.
    async fn drain(&mut self) {
        let rest = async { while tokio::time::timeout(Duration::from_millis(200), self.read()).await.is_ok_and(|r| r.is_ok()) {} };
        let _ = tokio::time::timeout(LAST_WORDS, rest).await;
    }

    /// Outer error: broken transport. Inner error: QEMU rejected the command.
    async fn execute(&mut self, cmd: &str, args: Option<Value>) -> Result<Result<Value, String>> {
        let mut req = self.question(cmd);
        if let Some(a) = args {
            req["arguments"] = a;
        }
        self.halfway = true;
        self.tx.write_all(format!("{req}\n").as_bytes()).await.map_err(gone)?;
        self.halfway = false;
        self.reply().await
    }

    fn question(&mut self, cmd: &str) -> Value {
        self.asked = number();
        json!({ "execute": cmd, "id": self.asked })
    }

    async fn reply(&mut self) -> Result<Result<Value, String>> {
        loop {
            let mut msg = self.read().await?;
            if msg.get("id").is_some_and(|id| *id != self.asked) {
                continue;
            }
            if let Some(e) = msg.get("error") {
                return Ok(Err(e["desc"].as_str().unwrap_or("QEMU error").into()));
            }
            // Everything else is an asynchronous event.
            if let Some(r) = msg.get_mut("return") {
                return Ok(Ok(r.take()));
            }
        }
    }
}

/// QEMU has one place for whoever waits while it serves another, such as a server that is ending.
/// The system says at once that it is taken (EAGAIN) instead of waiting. Whoever calls has a limit.
#[cfg(unix)]
async fn patient(path: &str) -> std::io::Result<tokio::net::UnixStream> {
    loop {
        match tokio::net::UnixStream::connect(path).await {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => tokio::time::sleep(Duration::from_millis(50)).await,
            done => return done,
        }
    }
}

async fn connect(ep: &Endpoint) -> Result<Client> {
    let stream: Box<dyn Stream> = match ep {
        Endpoint::Tcp(port) => Box::new(tokio::net::TcpStream::connect(("127.0.0.1", *port)).await?),
        #[cfg(target_os = "linux")]
        Endpoint::Unix(path) => {
            let s = patient(path).await?;
            let sockets = Some(sockets::Sockets::new(&s)?);
            return Ok(Client { sockets, ..Client::new(Box::new(s)).await? });
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        Endpoint::Unix(path) => Box::new(patient(path).await?),
        #[cfg(not(unix))]
        Endpoint::Unix(_) => bail!("Unix sockets are not available on this system"),
    };
    Client::new(stream).await
}

/// Reusable connection. After a transport failure it is dropped and the next command reconnects.
#[derive(Default)]
pub struct Connection(Option<Client>, bool, bool, Errors);

/// Why each disk stopped its machine, since it was last resumed. Only what was said while somebody listened:
/// `query-block` says less, but always.
pub type Errors = std::collections::BTreeMap<String, Reasons>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reasons {
    /// There was no room, or a quota ran out.
    pub full: bool,
    /// What the disk is read from while it arrives could not be read (`oxhive_backup::serve`).
    pub reader: bool,
    pub other: bool,
}

impl Reasons {
    fn add(&mut self, reason: &str) {
        // As the system says them (`strerror`): QEMU has a field only for the first one.
        let full = matches!(reason, "No space left on device" | "Disk quota exceeded");
        let reader = reason == "Cannot send after transport endpoint shutdown";
        (self.full, self.reader, self.other) = (self.full | full, self.reader | reader, self.other | !(full || reader));
    }
}

/// The connection while it is in use. It goes back, answered or not: whoever asks next passes over an answer that comes late. If it were closed, nobody
/// would hear what QEMU says until the next one, and it says only once why it pauses its guest.
struct Lent<'a> {
    home: &'a mut Option<Client>,
    client: Option<Client>,
    /// Not with a file handed over halfway, which only goes away with its connection.
    keeps: bool,
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if self.keeps && self.client.as_ref().is_some_and(|c| !c.halfway) {
            *self.home = self.client.take();
        }
    }
}

impl Connection {
    pub async fn execute(&mut self, ep: &Endpoint, cmd: &str, args: Option<Value>) -> Result<Value> {
        let client = self.0.take();
        let mut lent = Lent { home: &mut self.0, client, keeps: true };
        let (client, keeps) = (&mut lent.client, &mut lent.keeps);
        let limit = if QUICK_COMMANDS.contains(&cmd) { QUICK } else if LONG_COMMANDS.contains(&cmd) { LONG } else { PATIENT };
        let reply = tokio::time::timeout(limit, async {
            let c = match client {
                Some(c) => c,
                None => client.insert(connect(ep).await?),
            };
            #[cfg(target_os = "linux")]
            if cmd == "add-fd" {
                *keeps = false;
                return c.hand_file(args.unwrap_or_default()).await;
            }
            #[cfg(target_os = "linux")]
            let args = {
                *keeps = false;
                let had = args.clone();
                let args = c.hand_over(cmd, args).await?;
                *keeps = args == had;
                args
            };
            let r = c.execute(cmd, args).await;
            #[cfg(target_os = "linux")]
            c.tidy(cmd);
            r
        })
        .await;
        if matches!(reply, Ok(Err(_))) {
            lent.keeps = false;
            if let Some(c) = &mut lent.client {
                // It may have ended before it was asked, with its reason still to be read.
                c.drain().await;
            }
        }
        let client = &mut lent.client;
        self.1 |= client.as_ref().is_some_and(|c| c.off);
        self.2 |= client.as_mut().is_some_and(|c| std::mem::take(&mut c.unplugged));
        for (disk, reason) in client.as_mut().map(|c| std::mem::take(&mut c.errors)).unwrap_or_default() {
            if self.3.len() < MOST_ERRORS || self.3.contains_key(&disk) {
                let (known, before) = { let r = self.3.entry(disk.clone()).or_default(); let before = *r; r.add(&reason); (*r, before) };
                if known.other && !before.other {
                    eprintln!("QEMU paused a machine for an error of its disk {disk:?}: {reason:?}");
                }
            }
        }
        let reply = reply.map_err(|_| anyhow::anyhow!("QEMU did not answer {cmd} in time"))??;
        lent.keeps = true;
        drop(lent);
        // What it says from here on is of what it repeats. If it already failed again, that was said after its answer.
        if cmd == "cont" && reply.is_ok() {
            self.3.clear();
        }
        reply.map_err(|e| Refused(format!("{cmd}: {e}")).into())
    }

    /// Whether a device has gone, or its memory has changed, since the last time this was asked.
    pub fn unplugged(&mut self) -> bool {
        std::mem::take(&mut self.2)
    }

    pub fn errors(&self) -> &Errors {
        &self.3
    }

    /// Of a QEMU that has ended: whether it said that it was being switched off.
    pub async fn switched_off(&mut self) -> bool {
        if let Some(mut c) = self.0.take() {
            c.drain().await;
            self.1 |= c.off;
        }
        std::mem::take(&mut self.1)
    }

    pub fn close(&mut self) {
        (self.0, self.1) = (None, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fake(replies: &'static str) -> Result<Result<Value, String>> {
        let (client, server) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let (rx, mut tx) = tokio::io::split(server);
            let mut rx = BufReader::new(rx).lines();
            tx.write_all(b"{\"QMP\":{}}\n").await.unwrap();
            rx.next_line().await.unwrap();
            tx.write_all(b"{\"return\":{}}\n").await.unwrap();
            rx.next_line().await.unwrap();
            tx.write_all(replies.as_bytes()).await.unwrap();
        });
        Client::new(Box::new(client)).await?.execute("query-status", None).await
    }

    #[tokio::test]
    async fn skips_events_before_the_reply() {
        let r = fake("{\"event\":\"RESUME\"}\n{\"return\":{\"status\":\"running\"}}\n").await.unwrap().unwrap();
        assert_eq!(r["status"], "running");
    }

    /// One that greets well and then says this again and again, whatever it is asked.
    fn one_that_repeats(what: &'static [u8]) -> tokio::io::DuplexStream {
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let (rx, mut tx) = tokio::io::split(server);
            let mut rx = BufReader::new(rx).lines();
            tx.write_all(b"{\"QMP\":{}}\n").await.unwrap();
            rx.next_line().await.unwrap();
            tx.write_all(b"{\"return\":{}}\n").await.unwrap();
            while tx.write_all(what).await.is_ok() {}
        });
        client
    }

    #[tokio::test]
    async fn a_line_without_end_is_not_kept() {
        let mut c = Client::new(Box::new(one_that_repeats(&[b' '; 4096]))).await.unwrap();
        let e = tokio::time::timeout(Duration::from_secs(60), c.execute("query-status", None)).await.expect("it reads for ever").unwrap_err();
        assert!(e.to_string().contains("more than"), "{e}");
        assert!(c.line.len() <= LONGEST);
    }

    #[tokio::test]
    async fn a_long_answer_is_still_read_whole() {
        let (client, server) = tokio::io::duplex(1 << 16);
        let long = "x".repeat(LONGEST / 2);
        let said = format!("{{\"QMP\":{{}}}}\n{{\"return\":{{}}}}\n{{\"return\":\"{long}\"}}\n");
        tokio::spawn(async move {
            let (_rx, mut tx) = tokio::io::split(server);
            tx.write_all(said.as_bytes()).await.unwrap();
            std::future::pending::<()>().await;
        });
        let mut c = Client::new(Box::new(client)).await.unwrap();
        assert_eq!(c.execute("query-status", None).await.unwrap().unwrap().as_str().map(str::len), Some(long.len()));
    }

    #[tokio::test]
    async fn one_that_never_stops_talking_is_left() {
        let event = b"{\"event\":\"BLOCK_IO_ERROR\",\"data\":{\"action\":\"stop\",\"device\":\"a\",\"reason\":\"b\"}}\n";
        let mut c = Client::new(Box::new(one_that_repeats(event))).await.unwrap();
        tokio::time::timeout(LAST_WORDS * 10, c.drain()).await.expect("it listens for ever");
        assert_eq!(c.errors.len(), MOST_ERRORS);
    }

    #[tokio::test]
    async fn the_answer_to_somebody_who_left_is_not_ours() {
        let (client, server) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let (rx, mut tx) = tokio::io::split(server);
            let mut rx = BufReader::new(rx).lines();
            tx.write_all(b"{\"return\":1,\"id\":\"old\"}\n{\"QMP\":{}}\n{\"error\":{\"desc\":\"old\"},\"id\":\"old\"}\n").await.unwrap();
            while let Ok(Some(line)) = rx.next_line().await {
                let q: Value = serde_json::from_str(&line).unwrap();
                tx.write_all(format!("{}\n", json!({ "return": q["execute"], "id": q["id"] })).as_bytes()).await.unwrap();
            }
        });
        let mut c = Client::new(Box::new(client)).await.unwrap();
        for cmd in ["query-status", "query-name"] {
            assert_eq!(c.execute(cmd, None).await.unwrap().unwrap(), cmd);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn waits_for_its_turn_when_the_only_place_is_taken() {
        let path = std::env::temp_dir().join(format!("oxhive-qmp-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let s = tokio::net::UnixSocket::new_stream().unwrap();
        s.bind(&path).unwrap();
        let l = s.listen(1).unwrap();
        let mut others = vec![];
        let e = loop {
            assert!(others.len() < 100, "there was always room");
            match tokio::net::UnixStream::connect(&path).await {
                Ok(c) => others.push(c),
                Err(e) => break e,
            }
        };
        assert_eq!(e.raw_os_error(), Some(11));
        let server = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(others);
            loop {
                let (s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let (rx, mut tx) = tokio::io::split(s);
                    let mut rx = BufReader::new(rx).lines();
                    let _ = tx.write_all(b"{\"QMP\":{}}\n").await;
                    while let Ok(Some(_)) = rx.next_line().await {
                        let _ = tx.write_all(b"{\"return\":{\"status\":\"running\"}}\n").await;
                    }
                });
            }
        });
        let ep = Endpoint::Unix(path.to_string_lossy().into_owned());
        assert_eq!(Connection::default().execute(&ep, "query-status", None).await.unwrap()["status"], "running");
        server.abort();
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn reports_errors_and_disconnects() {
        let e = fake("{\"error\":{\"desc\":\"nope\"}}\n").await.unwrap().unwrap_err();
        assert_eq!(e, "nope");
        assert!(fake("").await.is_err());
    }
}
