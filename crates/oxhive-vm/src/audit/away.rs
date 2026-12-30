//! The records sent to a log server as they are written: syslog over TLS (RFC 5424 and 5425).
//!
//! The files of the log are the queue, so nothing waits for the other end. Syslog answers nothing:
//! a record counts as arrived when the connection it went through is still good a while later, and
//! after a cut everything from the last one of those is sent again. Repeated ones have the same
//! number and the same hash.

use super::*;
use crate::audit_api::utc;
use crate::oidc::fetch::{Reach, certificate, check_ca, dial, resolve, trust};
use anyhow::anyhow;
use rustls::pki_types::ServerName;
use std::collections::VecDeque;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

/// The one that was given to syslog over TLS.
pub const PORT: u16 = 6514;
const CONNECT: Duration = Duration::from_secs(10);
/// Without an answer of the other computer to what was sent, the system gives the connection up.
const SILENT: Duration = Duration::from_secs(30);
/// Longer than that: by then, what was sent has been received.
const SURE: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(45) };
/// Between one attempt and the next, twice as much each time.
const AGAIN: (Duration, Duration) = if cfg!(test) { (Duration::from_millis(50), Duration::from_millis(200)) } else { (Duration::from_secs(1), Duration::from_secs(60)) };
const NOTE_EVERY: Duration = Duration::from_secs(5);
const PART: usize = 256 << 10;
/// "log audit" in RFC 5424.
const FACILITY: u8 = 13;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub host: String,
    pub port: u16,
    /// The certificate of its authority in PEM, if it is not one that everybody knows.
    #[serde(default)]
    pub ca: String,
}

impl Server {
    pub fn check(&self) -> anyhow::Result<()> {
        ensure!(!self.host.contains('*') && crate::tls::check_name(&self.host).is_ok(), "the name of the log server is not valid: write a name like logs.example.com, or an address");
        ensure!(self.port > 0, "the port is a number from 1 to 65535");
        ensure!(self.ca.len() <= 64 << 10, "the certificate of the authority is too long");
        if !self.ca.is_empty() {
            check_ca(&self.ca)?;
        }
        Ok(())
    }
}

/// What outlives a restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Sent {
    /// The last record that arrived for sure.
    seq: u64,
    hash: String,
    last: Option<u64>,
    /// Since when nothing arrives.
    since: Option<u64>,
    /// Records whose turn to go came before they could be sent.
    lost: u64,
}

#[derive(Default)]
struct Now {
    server: Option<Server>,
    damaged: Option<String>,
    sent: Sent,
    /// The last one given to the connection.
    out: u64,
    connected: bool,
    why: Option<String>,
}

#[derive(Default)]
pub struct Away {
    now: Mutex<Now>,
    changed: Notify,
    /// There is one more record.
    pub(super) wrote: Notify,
}

/// Where to go on reading: a file, and how far into it.
struct Place {
    first: u64,
    at: u64,
}

#[derive(Default)]
struct Part {
    bytes: Vec<u8>,
    last: Option<Head>,
    lost: u64,
}

/// `after` is the last record that was sent.
fn seek(list: &[(u64, PathBuf)], after: &Head) -> anyhow::Result<(Option<Place>, u64)> {
    let Some((oldest, _)) = list.first() else { return Ok((None, 0)) };
    if after.seq == 0 {
        return Ok((Some(Place { first: *oldest, at: 0 }), 0));
    }
    let Some((first, path)) = list.iter().rev().find(|(f, _)| *f <= after.seq) else {
        return Ok((Some(Place { first: *oldest, at: 0 }), oldest - 1 - after.seq));
    };
    let mut at = 0;
    for line in std::fs::read(path)?.split_inclusive(|b| *b == b'\n') {
        at += line.len() as u64;
        if line.starts_with(after.hash.as_bytes()) && !after.hash.is_empty() {
            return Ok((Some(Place { first: *first, at }), 0));
        }
    }
    // The log is not the one that was sent: the last part of what there is goes whole, and there it is seen.
    Ok((list.last().map(|(first, _)| Place { first: *first, at: 0 }), 0))
}

/// The next whole lines, ready to be sent. Nothing if there are no more.
fn next(dir: &Path, place: &mut Option<Place>, after: &Head, host: &str) -> anyhow::Result<Part> {
    let mut part = Part::default();
    loop {
        // Before reading: if there is a later file, nothing else is written in this one.
        let list = files(dir)?;
        if place.is_none() {
            (*place, part.lost) = seek(&list, after)?;
        }
        let Some(p) = place else { return Ok(part) };
        let Some((_, path)) = list.iter().find(|(f, _)| *f == p.first) else {
            *place = None;
            return Ok(part);
        };
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        if size < p.at {
            *place = None;
            return Ok(part);
        }
        file.seek(std::io::SeekFrom::Start(p.at))?;
        let mut bytes = vec![];
        (&mut file).take(PART as u64).read_to_end(&mut bytes)?;
        if bytes.len() == PART && !bytes.contains(&b'\n') {
            file.read_to_end(&mut bytes)?;
        }
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        p.at += whole as u64;
        for line in bytes[..whole].split(|b| *b == b'\n') {
            if let Some(head) = message(&mut part.bytes, host, line) {
                part.last = Some(head);
            }
        }
        if part.last.is_some() {
            return Ok(part);
        }
        if whole == 0 {
            let Some((later, _)) = list.iter().find(|(f, _)| *f > p.first) else { return Ok(part) };
            *p = Place { first: *later, at: 0 };
        }
    }
}

/// One record as syslog, with its length before. The line of the log goes as it is, so that the chain can be followed there too.
fn message(out: &mut Vec<u8>, host: &str, line: &[u8]) -> Option<Head> {
    let (hash, r) = parse(line)?;
    let severity = if matches!(r.outcome, Some(Outcome::Refused | Outcome::Failed)) { 4 } else { 6 };
    let id: String = r.action.chars().filter(char::is_ascii_graphic).take(32).collect();
    let head = format!("<{}>1 {} {host} oxhive - {} - ", FACILITY * 8 + severity, utc(r.at), if id.is_empty() { "-" } else { &id });
    out.extend(format!("{} ", head.len() + line.len()).bytes());
    out.extend(head.bytes());
    out.extend(line);
    Some(Head { seq: r.seq, hash: hash.into() })
}

/// How this node calls itself there.
fn hostname() -> String {
    let name: String = sysinfo::System::host_name().unwrap_or_default().chars().filter(char::is_ascii_graphic).take(255).collect();
    if name.is_empty() { "-".into() } else { name }
}

/// So that a computer that is gone is noticed, also when there is nothing to send.
fn notice_silence(_tcp: &TcpStream) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use rustix::net::sockopt;
        sockopt::set_tcp_user_timeout(_tcp, SILENT.as_millis() as u32)?;
        sockopt::set_tcp_keepidle(_tcp, Duration::from_secs(15))?;
        sockopt::set_tcp_keepintvl(_tcp, Duration::from_secs(5))?;
        sockopt::set_socket_keepalive(_tcp, true)?;
    }
    Ok(())
}

impl Away {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Since when it does not arrive, for the alerts.
    pub fn since(&self) -> Option<u64> {
        let now = self.now();
        now.server.as_ref().and(now.sent.since)
    }

    /// Whether what was sent up to `out` arrived, by the ones that have been long enough on their way.
    fn settle(&self, way: &mut VecDeque<(Instant, Head)>) -> bool {
        let mut sure = None;
        while way.front().is_some_and(|(at, _)| at.elapsed() >= SURE) {
            sure = way.pop_front();
        }
        let Some((_, head)) = sure else { return false };
        let mut now = self.now();
        (now.sent.seq, now.sent.hash) = (head.seq, head.hash);
        (now.sent.last, now.sent.since, now.why) = (Some(crate::tasks::now()), None, None);
        true
    }
}

impl Audit {
    fn away_files(&self) -> (PathBuf, PathBuf) {
        (self.dir.join("away.json"), self.dir.join("sent.json"))
    }

    fn write_beside(&self, path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        if !self.dir.is_dir() {
            std::fs::create_dir_all(&self.dir)?;
            like_parent(&self.dir, 0o700)?;
        }
        write_atomic(path, bytes)?;
        Ok(like_parent(path, 0o600)?)
    }

    fn load_away(&self) {
        let (settings, sent) = self.away_files();
        let server = match std::fs::read(settings) {
            Ok(b) => serde_json::from_slice::<Server>(&b).map(Some).map_err(|e| format!("away.json is damaged: {e}")),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("away.json cannot be read: {e}")),
        };
        // Without it everything that is kept goes again.
        let sent: Sent = std::fs::read(sent).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut now = self.away.now();
        now.damaged = server.as_ref().err().cloned();
        (now.server, now.out, now.sent) = (server.unwrap_or_default(), sent.seq, sent);
        if let Some(why) = &now.damaged {
            eprintln!("Warning: the audit log is not sent to another computer: {why}");
        }
    }

    fn note_sent(&self) {
        let sent = self.away.now().sent.clone();
        if let Err(e) = self.write_beside(&self.away_files().1, json!(sent).to_string().as_bytes()) {
            eprintln!("Warning: it could not be written how much of the audit log was sent: {e:#}");
        }
    }

    /// `None` to send it nowhere. What was written before the change goes to the old one first, if it takes it.
    pub async fn send_to(self: &Arc<Self>, server: Option<Server>) -> anyhow::Result<()> {
        if let Some(s) = &server {
            s.check()?;
        }
        self.let_out(Duration::from_secs(5)).await;
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let path = this.away_files().0;
            match &server {
                Some(s) => this.write_beside(&path, json!(s).to_string().as_bytes())?,
                None => match std::fs::remove_file(&path) {
                    Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                    _ => sync_folder(&this.dir)?,
                },
            }
            {
                let mut now = this.away.now();
                let place = |s: &Option<Server>| s.as_ref().map(|s| (s.host.clone(), s.port));
                if place(&now.server) != place(&server) {
                    // Another one has nothing yet.
                    (now.sent, now.out) = (Sent::default(), 0);
                }
                (now.server, now.damaged, now.why, now.connected) = (server, None, None, false);
            }
            this.note_sent();
            this.away.changed.notify_one();
            Ok(())
        })
        .await?
    }

    /// Until what is written by now has gone, if there is a connection.
    pub async fn let_out(&self, most: Duration) {
        let upto = self.head().seq;
        let gone = async {
            while { let now = self.away.now(); now.connected && now.out < upto } {
                sleep(Duration::from_millis(20)).await;
            }
        };
        let _ = timeout(most, gone).await;
    }

    pub fn away_server(&self) -> Option<Server> {
        self.away.now().server.clone()
    }

    pub fn away_view(&self) -> Value {
        let written = self.head().seq;
        let now = self.away.now();
        let server = now.server.as_ref().map(|s| json!({ "host": s.host, "port": s.port, "own_authority": !s.ca.is_empty() }));
        let gone = if now.connected { now.out } else { now.sent.seq };
        json!({
            "server": server, "damaged": now.damaged, "connected": now.connected, "since": now.sent.since, "why": now.why,
            "last": now.sent.last, "waiting": written.saturating_sub(gone), "lost": now.sent.lost,
        })
    }

    /// For as long as the server runs.
    pub async fn send_away(self: Arc<Self>) {
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || this.load_away()).await;
        let mut wait = AGAIN.0;
        loop {
            let Some(server) = self.away_server() else {
                self.away.changed.notified().await;
                continue;
            };
            let (began, mut arrived) = (Instant::now(), false);
            let why = tokio::select! {
                e = self.converse(&server, &mut arrived) => e,
                _ = self.away.changed.notified() => {
                    wait = AGAIN.0;
                    continue;
                }
            };
            let first = {
                let mut now = self.away.now();
                if now.server.as_ref() != Some(&server) {
                    continue;
                }
                now.connected = false;
                now.out = now.sent.seq;
                now.why = Some(clean(&format!("{why:#}")));
                now.sent.since.is_none().then(|| now.sent.since = Some(crate::tasks::now())).is_some()
            };
            if first {
                eprintln!("Warning: the audit log does not reach {}: {why:#}. It is kept, and it will be sent", server.host);
            }
            let this = self.clone();
            let _ = tokio::task::spawn_blocking(move || this.note_sent()).await;
            wait = if arrived || began.elapsed() > SURE { AGAIN.0 } else { (wait * 2).min(AGAIN.1) };
            tokio::select! {
                _ = sleep(wait) => {}
                _ = self.away.changed.notified() => wait = AGAIN.0,
            }
        }
    }

    /// Sends until something fails, and gives what it was.
    async fn converse(self: &Arc<Self>, server: &Server, arrived: &mut bool) -> anyhow::Error {
        match self.talk(server, arrived).await {
            Err(e) => e,
            Ok(never) => match never {},
        }
    }

    async fn talk(self: &Arc<Self>, server: &Server, arrived: &mut bool) -> anyhow::Result<std::convert::Infallible> {
        let (host, ca) = (server.host.clone(), server.ca.clone());
        let silent = || anyhow!("{} does not answer on port {}", server.host, server.port);
        let config = tokio::task::spawn_blocking(move || trust(&ca)).await??;
        let connect = async {
            let (tcp, _) = dial(&host, server.port, resolve(&host, server.port, Reach::Loopback).await?).await?;
            notice_silence(&tcp)?;
            let name = ServerName::try_from(host.trim_matches(['[', ']']).to_string()).context("that name cannot have a certificate")?;
            tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await.map_err(|e| anyhow!(certificate(&host, &e)))
        };
        let (mut read, mut write) = tokio::io::split(timeout(CONNECT, connect).await.map_err(|_| silent())??);
        let me = hostname();
        let mut after = {
            let mut now = self.away.now();
            // It was changed while this one connected: whoever changed it ends this at once.
            ensure!(now.server.as_ref() == Some(server), "the settings changed");
            (now.connected, now.out) = (true, now.sent.seq);
            Head { seq: now.sent.seq, hash: now.sent.hash.clone() }
        };
        let (mut place, mut way, mut noted, mut due, up) = (None, VecDeque::new(), Instant::now(), false, Instant::now());
        let mut buf = [0; 1024];
        loop {
            let (dir, last, name) = (self.dir.clone(), after.clone(), me.clone());
            let (part, back) = tokio::task::spawn_blocking(move || {
                let part = next(&dir, &mut place, &last, &name);
                (part, place)
            }).await?;
            place = back;
            let part = part.context("the log cannot be read")?;
            if part.lost > 0 {
                self.away.now().sent.lost += part.lost;
                due = true;
            }
            let more = part.last.is_some();
            if let Some(head) = part.last {
                timeout(SILENT, async { write.write_all(&part.bytes).await?; write.flush().await }).await.map_err(|_| silent())?.map_err(|e| anyhow!("{} closed the connection: {e}", server.host))?;
                self.away.now().out = head.seq;
                after = head.clone();
                way.push_back((Instant::now(), head));
            }
            if self.away.settle(&mut way) {
                (*arrived, due) = (true, true);
            } else if !more && way.is_empty() && up.elapsed() >= SURE {
                // Nothing was missing there.
                let mut now = self.away.now();
                due |= now.sent.since.take().is_some();
                now.why = None;
            }
            if due && noted.elapsed() >= NOTE_EVERY {
                (noted, due) = (Instant::now(), false);
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.note_sent()).await?;
            }
            tokio::select! {
                biased;
                r = read.read(&mut buf) => match r {
                    Ok(0) => bail!("{} closed the connection", server.host),
                    // It has nothing to say in this protocol.
                    Ok(_) => {}
                    Err(e) => bail!("{} closed the connection: {e}", server.host),
                },
                _ = std::future::ready(()), if more => {}
                _ = self.away.wrote.notified() => {}
                _ = sleep(SURE.min(Duration::from_secs(1))) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
    use tokio::net::TcpListener;

    /// A log server that keeps what it takes.
    struct Receiver {
        port: u16,
        ca: String,
        got: Arc<Mutex<Vec<String>>>,
        /// Whether it answers.
        open: tokio::sync::watch::Sender<bool>,
    }

    impl Receiver {
        async fn new(name: &str) -> Self {
            let key = rcgen::KeyPair::generate().unwrap();
            let ca = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap().self_signed(&key).unwrap();
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions().unwrap()
                .with_no_client_auth().with_single_cert(vec![ca.der().clone()], PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap()).unwrap();
            let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (port, got, (open, is_open)) = (l.local_addr().unwrap().port(), Arc::new(Mutex::new(vec![])), tokio::sync::watch::channel(true));
            let keeps = got.clone();
            tokio::spawn(async move {
                loop {
                    let (tcp, _) = l.accept().await.unwrap();
                    let (tls, keeps, mut is_open) = (tls.clone(), keeps.clone(), is_open.clone());
                    if !*is_open.borrow() {
                        continue;
                    }
                    tokio::spawn(async move {
                        let Ok(mut s) = tls.accept(tcp).await else { return };
                        let (mut held, mut buf) = (vec![], [0; 4096]);
                        loop {
                            let n = tokio::select! {
                                n = s.read(&mut buf) => n.unwrap_or(0),
                                _ = is_open.wait_for(|o| !*o) => 0,
                            };
                            if n == 0 { return }
                            held.extend_from_slice(&buf[..n]);
                            while let Some(space) = held.iter().position(|b| *b == b' ') {
                                let size: usize = std::str::from_utf8(&held[..space]).unwrap().parse().unwrap();
                                if held.len() < space + 1 + size { break }
                                keeps.lock().unwrap().push(String::from_utf8(held[space + 1..space + 1 + size].to_vec()).unwrap());
                                held.drain(..space + 1 + size);
                            }
                        }
                    });
                }
            });
            Self { port, ca: ca.pem(), got, open }
        }

        fn server(&self) -> Server {
            Server { host: "localhost".into(), port: self.port, ca: self.ca.clone() }
        }

        fn has(&self, text: &str) -> bool {
            self.got.lock().unwrap().iter().any(|m| m.contains(text))
        }
    }

    fn lab() -> (Arc<Audit>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("oxhive-away-{}", crate::auth::random_hex(6).unwrap()));
        (Audit::new(dir.join("audit")), dir)
    }

    fn act(a: &Arc<Audit>, name: &str, outcome: Outcome) {
        a.begin_now(Draft::new("user.delete", Actor::User { user: "ana".into() }).field("name", name), false).finish_now(outcome, None, None, Map::new());
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() { return }
            sleep(Duration::from_millis(20)).await;
        }
        panic!("it did not happen: {what}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_written_arrives_and_what_waited_goes_later() {
        let (a, dir) = lab();
        let r = Receiver::new("localhost").await;
        act(&a, "before", Outcome::Ok);
        let work = tokio::spawn(a.clone().send_away());
        a.send_to(Some(r.server())).await.unwrap();
        until("what there was arrives too", || r.has("before")).await;
        act(&a, "second", Outcome::Refused);
        until("the next one", || r.has("second")).await;
        let first = r.got.lock().unwrap()[0].clone();
        assert!(first.starts_with("<110>1 20") && first.contains(" oxhive - - - "), "{first}");
        assert!(r.got.lock().unwrap().iter().any(|m| m.starts_with("<108>1 ")), "what was refused is a warning");
        until("it counts as arrived", || a.away_view()["last"].is_number() && a.away_view()["waiting"] == 0).await;
        assert!(a.away_view()["since"].is_null() && a.away.since().is_none());
        sleep(SURE * 3).await;

        r.open.send_replace(false);
        until("it is noticed", || a.away_view()["connected"] == false && a.away.since().is_some()).await;
        let began = std::time::Instant::now();
        (0..200).for_each(|n| act(&a, &format!("kept{n}"), Outcome::Ok));
        assert!(began.elapsed() < Duration::from_secs(5), "nothing waits for the other end");
        assert_eq!(a.away_view()["waiting"], 400);
        // The server is started again meanwhile.
        work.abort();
        a.close();
        let a = Audit::new(dir.join("audit"));
        act(&a, "later", Outcome::Ok);
        let work = tokio::spawn(a.clone().send_away());
        until("it remembers", || a.away.since().is_some()).await;
        r.open.send_replace(true);
        until("everything arrives", || r.has("later")).await;
        until("and it is said", || a.away.since().is_none()).await;

        let file = dir.join("received");
        std::fs::write(&file, r.got.lock().unwrap().iter().map(|m| format!("{m}\n")).collect::<String>()).unwrap();
        let report = received(&file, &[a.head()]).unwrap();
        assert!(report.sound() && report.first == Some(1) && report.records == a.head().seq, "{report:?}");
        // One that is missing there is noticed.
        std::fs::write(&file, r.got.lock().unwrap().iter().filter(|m| !m.contains("kept7\"")).map(|m| format!("{m}\n")).collect::<String>()).unwrap();
        assert!(!received(&file, &[]).unwrap().sound());

        a.send_to(None).await.unwrap();
        assert!(a.away_view()["server"].is_null());
        work.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_server_with_a_good_certificate_gets_it() {
        let (a, dir) = lab();
        act(&a, "one", Outcome::Ok);
        let work = tokio::spawn(a.clone().send_away());
        let (other, r) = (Receiver::new("other.example.com").await, Receiver::new("localhost").await);
        for (server, why) in [(other.server(), "for another name"), (Server { ca: String::new(), ..r.server() }, "authority this server does not know")] {
            a.send_to(Some(server)).await.unwrap();
            until(why, || a.away_view()["why"].as_str().is_some_and(|w| w.contains(why))).await;
        }
        assert!(other.got.lock().unwrap().is_empty() && r.got.lock().unwrap().is_empty());
        work.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_goes_on_from_the_last_one_through_the_files() {
        let (a, dir) = lab();
        a.limit(Limits { total: FILES * 4096, days: None });
        let folder = dir.join("audit");
        act(&a, "first", Outcome::Ok);
        let sent = a.head();
        (0..60).for_each(|n| act(&a, &format!("n{n}"), Outcome::Ok));
        assert!(files(&folder).unwrap().len() > 2);
        let read = |after: &Head| {
            let (mut place, mut after, mut lost, mut all) = (None, after.clone(), 0, vec![]);
            loop {
                let p = next(&folder, &mut place, &after, "node").unwrap();
                lost += p.lost;
                all.extend(p.bytes);
                match p.last { Some(h) => after = h, None => return (String::from_utf8(all).unwrap(), after, lost) }
            }
        };
        let (text, last, lost) = read(&sent);
        assert_eq!((last, lost), (a.head(), 0));
        assert!(!text.contains("first") && (0..60).all(|n| text.contains(&format!("\"n{n}\""))));
        // Nothing new, and nothing twice.
        assert!(read(&a.head()).0.is_empty());
        // One that is not in the log: its last file goes whole.
        assert!(!read(&Head { seq: a.head().seq, hash: "0".repeat(64) }).0.is_empty());
        // Its turn to go came first.
        (0..600).for_each(|n| act(&a, &format!("m{n}"), Outcome::Ok));
        let oldest = files(&folder).unwrap()[0].0;
        assert_eq!(read(&sent).2, oldest - 1 - sent.seq);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
