//! Client for the QEMU guest agent (line-delimited JSON over a virtio-serial port).
//!
//! On the other side is the guest, which may be hung or hostile: every wait has a limit, every
//! reply a maximum size, and what it says is only text for people. Nothing may depend on it.

use crate::qmp::Endpoint;
use anyhow::{Context, bail};
use serde::Serialize;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Name of its connection in QEMU.
pub const CHARDEV: &str = "agent";
/// To prove that somebody answers now, and not to something asked before.
const SYNC: Duration = Duration::from_secs(3);
/// Most that is read for one request, counting whatever was left from before.
const MAX_BYTES: usize = 1 << 20;
const MAX_TEXT: usize = 120;
const MAX_ADDRESSES: usize = 32;

/// What QEMU knows about the agent of a machine.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// The running QEMU was started without the device.
    Missing,
    /// Nobody has opened it inside the guest.
    Closed,
    Open(Endpoint),
}

#[derive(Debug)]
pub enum Failure {
    /// Nothing intelligible came in time.
    Silent(String),
    /// The agent answered that it cannot or will not.
    Refused(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Silent(_) => f.write_str("the guest agent does not answer"),
            Self::Refused(why) => write!(f, "the guest agent refused: {why}"),
        }
    }
}

pub fn socket_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("agent.sock")
}

/// From the reply to `query-chardev`. The address is asked to QEMU and not written down: that way
/// it is right for a machine that came from another node or was started by another version.
pub fn line(chardevs: &Value, vm_dir: &Path) -> Line {
    line_of(chardevs, CHARDEV, &socket_path(vm_dir))
}

/// The same for another port, with its name in QEMU and its socket.
pub fn line_of(chardevs: &Value, name: &str, socket: &Path) -> Line {
    let Some(c) = chardevs.as_array().into_iter().flatten().find(|c| c["label"] == name) else { return Line::Missing };
    if c["frontend-open"] != true {
        return Line::Closed;
    }
    let port = || c["filename"].as_str()?.split_once("tcp:127.0.0.1:")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok();
    match port() {
        Some(p) => Line::Open(Endpoint::Tcp(p)),
        None => Line::Open(Endpoint::Unix(socket.to_string_lossy().into_owned())),
    }
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

struct Pipe {
    io: Box<dyn Stream>,
    buf: Vec<u8>,
}

impl Pipe {
    async fn open(ep: &Endpoint) -> anyhow::Result<Self> {
        let io: Box<dyn Stream> = match ep {
            Endpoint::Tcp(port) => Box::new(tokio::net::TcpStream::connect(("127.0.0.1", *port)).await?),
            #[cfg(unix)]
            Endpoint::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
            #[cfg(not(unix))]
            Endpoint::Unix(_) => bail!("Unix sockets are not available on this system"),
        };
        Ok(Self { io, buf: vec![] })
    }

    /// `left` is what may still be read.
    async fn next(&mut self, left: &mut usize) -> anyhow::Result<Vec<u8>> {
        let mut seen = 0;
        loop {
            if let Some(i) = self.buf[seen..].iter().position(|b| *b == b'\n') {
                let rest = self.buf.split_off(seen + i + 1);
                return Ok(std::mem::replace(&mut self.buf, rest));
            }
            seen = self.buf.len();
            let mut chunk = [0; 8192];
            let n = self.io.read(&mut chunk).await?;
            if n == 0 {
                bail!("the connection was closed");
            }
            *left = left.checked_sub(n).context("it does not stop sending")?;
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    /// Sends `id` and whatever goes after it, and discards everything until the id comes back.
    async fn sync(&mut self, more: &str, left: &mut usize) -> anyhow::Result<()> {
        let id = u32::from_str_radix(&crate::auth::random_hex(4)?, 16)?;
        // The first byte makes the agent forget a request that was cut short.
        let mut out = vec![0xff];
        out.extend(format!("{}\n{more}", json!({ "execute": "guest-sync-delimited", "arguments": { "id": id } })).bytes());
        self.io.write_all(&out).await?;
        loop {
            let l = self.next(left).await?;
            let from = l.iter().rposition(|b| *b == 0xff).map_or(0, |i| i + 1);
            if serde_json::from_slice::<Value>(&l[from..]).is_ok_and(|v| v["return"] == id) {
                return Ok(());
            }
        }
    }

    async fn reply(&mut self, left: &mut usize) -> anyhow::Result<Result<Value, String>> {
        let l = self.next(left).await?;
        let mut v: Value = serde_json::from_slice(&l).context("it is not JSON")?;
        if let Some(e) = v.get("error") {
            return Ok(Err(text(&e["desc"]).unwrap_or_else(|| "no reason given".into())));
        }
        Ok(Ok(v.get_mut("return").context("it is not a reply")?.take()))
    }
}

fn request(cmd: &str, args: Option<Value>) -> String {
    let mut r = json!({ "execute": cmd });
    if let Some(a) = args {
        r["arguments"] = a;
    }
    format!("{r}\n")
}

/// The only connection with the agent of a machine, because QEMU serves one at a time. It is
/// dropped after anything strange.
#[derive(Default)]
pub struct Connection(Option<(Endpoint, Pipe)>);

impl Connection {
    /// Leaves the connection ready for one request.
    async fn ready(&mut self, ep: &Endpoint, left: &mut usize) -> anyhow::Result<Pipe> {
        if let Some((_, mut p)) = self.0.take().filter(|(at, _)| at == ep)
            && p.sync("", left).await.is_ok()
        {
            return Ok(p);
        }
        let mut p = Pipe::open(ep).await?;
        p.sync("", left).await?;
        Ok(p)
    }

    /// `limit` is for the command itself, once somebody has answered.
    pub async fn call(&mut self, ep: &Endpoint, cmd: &str, args: Option<Value>, limit: Duration) -> Result<Value, Failure> {
        let silent = |why: String| Failure::Silent(format!("{cmd}: {why}"));
        let mut left = MAX_BYTES;
        let ready = tokio::time::timeout(SYNC, self.ready(ep, &mut left)).await;
        let mut p = ready.map_err(|_| silent("no answer".into()))?.map_err(|e| silent(format!("{e:#}")))?;
        let ask = async {
            p.io.write_all(request(cmd, args).as_bytes()).await?;
            p.reply(&mut left).await
        };
        let reply = tokio::time::timeout(limit, ask).await.map_err(|_| silent("not finished in time".into()))?;
        let reply = reply.map_err(|e| silent(format!("{e:#}")))?;
        self.0 = Some((ep.clone(), p));
        reply.map_err(Failure::Refused)
    }

    /// Sends the command without waiting first for a sign of life, so that an agent that is still
    /// busy with something else finds it as soon as it ends.
    pub async fn insist(&mut self, ep: &Endpoint, cmd: &str, limit: Duration) -> Result<Value, Failure> {
        let old = self.0.take().filter(|(at, _)| at == ep).map(|(_, p)| p);
        let ask = async {
            let mut left = MAX_BYTES;
            let mut p = match old {
                Some(p) => p,
                None => Pipe::open(ep).await?,
            };
            p.sync(&request(cmd, None), &mut left).await?;
            anyhow::Ok((p.reply(&mut left).await?, p))
        };
        let (reply, p) = tokio::time::timeout(limit, ask)
            .await
            .map_err(|_| Failure::Silent(format!("{cmd}: not finished in time")))?
            .map_err(|e| Failure::Silent(format!("{cmd}: {e:#}")))?;
        self.0 = Some((ep.clone(), p));
        reply.map_err(Failure::Refused)
    }

    /// For commands that only answer if they fail.
    pub async fn send(&mut self, ep: &Endpoint, cmd: &str, args: Value) -> Result<(), Failure> {
        match self.call(ep, "guest-ping", None, SYNC).await {
            // One without that command would be strange, but it did answer.
            Ok(_) | Err(Failure::Refused(_)) => {}
            Err(e) => return Err(e),
        }
        let Some((_, mut p)) = self.0.take() else { return Err(Failure::Silent(cmd.into())) };
        let sent = tokio::time::timeout(SYNC, p.io.write_all(request(cmd, Some(args)).as_bytes())).await;
        if !matches!(sent, Ok(Ok(()))) {
            return Err(Failure::Silent(format!("{cmd}: could not be sent")));
        }
        match tokio::time::timeout(Duration::from_millis(1500), p.reply(&mut MAX_BYTES.clone())).await {
            Ok(Ok(Err(why))) => Err(Failure::Refused(why)),
            _ => Ok(()),
        }
    }

    pub fn close(&mut self) {
        self.0 = None;
    }
}

// ---- What the guest says about itself ----

/// A short single line without characters that could make it look like something else.
pub fn text(v: &Value) -> Option<String> {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}');
    let s: String = v.as_str()?.trim().chars().filter(|c| !hidden(*c)).take(MAX_TEXT).collect();
    Some(s).filter(|s| !s.is_empty())
}

/// The agent reads the name of its system from a file, and of one between single quotes it gives a part, with the first quote.
fn unquoted(v: &Value) -> Option<String> {
    text(v).map(|s| s.trim_matches(['\'', '"', ' ']).to_string()).filter(|s| !s.is_empty())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Address {
    /// Position of its network card in the machine.
    pub card: usize,
    pub ip: IpAddr,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Info {
    pub os: Option<String>,
    pub kernel: Option<String>,
    pub hostname: Option<String>,
    pub addresses: Vec<Address>,
    /// Bytes received and sent by its cards since it started, if it says so.
    #[serde(skip)]
    pub traffic: Option<(u64, u64)>,
}

/// Addresses in the cards that the machine really has, the IPv4 ones first. The rest (containers,
/// tunnels) means nothing outside the guest.
pub fn addresses(interfaces: &Value, macs: &[String]) -> Vec<Address> {
    let mut out = vec![];
    for i in interfaces.as_array().into_iter().flatten() {
        let mac = i["hardware-address"].as_str().unwrap_or_default().to_ascii_lowercase().replace('-', ":");
        let Some(card) = macs.iter().position(|m| *m == mac) else { continue };
        for a in i["ip-addresses"].as_array().into_iter().flatten() {
            let Some(ip) = a["ip-address"].as_str().and_then(|a| a.parse::<IpAddr>().ok()) else { continue };
            let local = match ip {
                IpAddr::V4(v4) => v4.is_link_local(),
                // The second one is what the NAT of QEMU gives, and it leads nowhere.
                IpAddr::V6(v6) => [0xfe80, 0xfec0].contains(&(v6.segments()[0] & 0xffc0)),
            };
            let a = Address { card, ip };
            if !(local || ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || out.contains(&a)) {
                out.push(a);
            }
            if out.len() == MAX_ADDRESSES {
                break;
            }
        }
    }
    out.sort_by_key(|a| (a.card, a.ip.is_ipv6()));
    out.truncate(MAX_ADDRESSES);
    out
}

/// Of the cards that the machine really has, each one once: a bridge inside the guest has the
/// address of its card, and counts the same again.
pub fn traffic(interfaces: &Value, macs: &[String]) -> Option<(u64, u64)> {
    let mut found = vec![None; macs.len()];
    for i in interfaces.as_array()? {
        let mac = i["hardware-address"].as_str().unwrap_or_default().to_ascii_lowercase().replace('-', ":");
        let Some(card) = macs.iter().position(|m| *m == mac).filter(|c| found[*c].is_none()) else { continue };
        found[card] = i["statistics"]["rx-bytes"].as_u64().zip(i["statistics"]["tx-bytes"].as_u64());
    }
    // With one missing, the sum would be of something else each time.
    let all = found.into_iter().collect::<Option<Vec<_>>>().filter(|a| !a.is_empty())?;
    all.into_iter().try_fold((0u64, 0u64), |s, t| Some((s.0.checked_add(t.0)?, s.1.checked_add(t.1)?)))
}

/// Windows 11 goes on calling itself Windows 10 where the agent reads its name. What tells them apart is the number of its build.
fn system_name(os: &Value) -> Option<String> {
    let name = ["pretty-name", "name", "id"].into_iter().find_map(|k| unquoted(&os[k]))?;
    let build = text(&os["kernel-release"]).and_then(|k| k.parse::<u32>().ok());
    Some(match name.strip_prefix("Windows 10") {
        Some(rest) if build.is_some_and(|b| b >= 22000) => format!("Windows 11{rest}"),
        _ => name,
    })
}

/// Asks for everything there is to show. What the agent refuses is left empty.
pub async fn describe(c: &mut Connection, ep: &Endpoint, macs: &[String]) -> Result<Info, Failure> {
    let mut ask = async |cmd: &str| match c.call(ep, cmd, None, SYNC).await {
        Err(Failure::Refused(_)) => Ok(Value::Null),
        r => r,
    };
    let os = ask("guest-get-osinfo").await?;
    let name = system_name(&os);
    let hostname = text(&ask("guest-get-host-name").await?["host-name"]);
    let interfaces = ask("guest-network-get-interfaces").await?;
    Ok(Info {
        os: name,
        kernel: text(&os["kernel-release"]),
        hostname,
        addresses: addresses(&interfaces, macs),
        traffic: traffic(&interfaces, macs),
    })
}

/// A file system inside the guest that can fill up.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Room {
    /// Where its programs see it: `/`, `/srv` or `C:\`.
    pub path: String,
    pub used: u64,
    /// What whoever is not the administrator of the guest may fill, as `df` counts it.
    pub total: u64,
}

const MAX_ROOMS: usize = 16;
/// They are made full and stay so.
const FIXED: [&str; 7] = ["squashfs", "erofs", "cramfs", "iso9660", "udf", "cdfs", "romfs"];

/// From the reply to `guest-get-fsinfo`. One that is mounted in several places counts once, by its shortest path.
/// Nothing at all if its agent is too old to say how full they are, which is not that there are none.
pub fn rooms(all: &Value) -> Option<Vec<Room>> {
    let all = all.as_array()?;
    let mut found: Vec<(Option<String>, Room)> = vec![];
    for f in all {
        let kind = f["type"].as_str().unwrap_or_default().to_ascii_lowercase();
        let (Some(path), Some(used), Some(total)) = (text(&f["mountpoint"]), f["used-bytes"].as_u64(), f["total-bytes"].as_u64()) else { continue };
        // Windows has partitions of its own without a letter, almost full since they were made.
        if FIXED.contains(&kind.as_str()) || total == 0 || path == "System Reserved" {
            continue;
        }
        let (name, new) = (text(&f["name"]), Room { path, used: used.min(total), total });
        match found.iter_mut().find(|(n, r)| name.is_some() && *n == name && r.total == new.total) {
            Some((_, r)) if (r.path.len(), &r.path) <= (new.path.len(), &new.path) => {}
            Some((_, r)) => *r = new,
            None => found.push((name, new)),
        }
    }
    if found.is_empty() && !all.is_empty() && all.iter().all(|f| f["used-bytes"].is_null()) {
        return None;
    }
    let mut out: Vec<Room> = found.into_iter().map(|(_, r)| r).collect();
    // If they do not all fit, the ones that are left out are those with the most to spare.
    out.sort_by_key(|r| std::cmp::Reverse(u128::from(r.used) * 1000 / u128::from(r.total)));
    out.truncate(MAX_ROOMS);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Some(out)
}

/// How far a system got in its start, as its own service manager sees it.
#[derive(Clone, Debug, PartialEq)]
pub enum Services {
    Starting,
    Up,
    /// Some did not start.
    Degraded,
    /// It answers, but it does not say more.
    Unknown,
}

/// Puts the clock of the guest right. The agent refuses in systems without `hwclock`, like the
/// cloud images of Ubuntu 24.04, although it only needs it for the other clock: there, `date` does it.
pub async fn set_time(c: &mut Connection, ep: &Endpoint, now: impl Fn() -> Duration) -> Result<(), Failure> {
    let limit = Duration::from_secs(10);
    match c.call(ep, "guest-set-time", Some(json!({ "time": now().as_nanos() as i64 })), limit).await {
        Err(Failure::Refused(_)) => {
            let t = now();
            let run = json!({ "path": "date", "arg": ["-u", "-s", format!("@{}.{:03}", t.as_secs(), t.subsec_millis())] });
            c.call(ep, "guest-exec", Some(run), limit).await.map(drop)
        }
        other => other.map(drop),
    }
}

/// Runs a harmless command in the guest: only for hidden test machines, which are deleted.
pub async fn services(c: &mut Connection, ep: &Endpoint) -> Result<Services, Failure> {
    let run = json!({ "path": "systemctl", "arg": ["is-system-running"], "capture-output": true });
    let pid = match c.call(ep, "guest-exec", Some(run), SYNC).await {
        Ok(mut v) => v["pid"].take(),
        Err(Failure::Refused(_)) => return Ok(Services::Unknown),
        Err(e) => return Err(e),
    };
    for _ in 0..10 {
        let v = match c.call(ep, "guest-exec-status", Some(json!({ "pid": pid })), SYNC).await {
            Ok(v) => v,
            Err(Failure::Refused(_)) => return Ok(Services::Unknown),
            Err(e) => return Err(e),
        };
        if v["exited"] == true {
            // In base64, to not bring a decoder for four words.
            return Ok(match v["out-data"].as_str() {
                Some("cnVubmluZwo=") => Services::Up,
                Some("ZGVncmFkZWQK") => Services::Degraded,
                Some("c3RhcnRpbmcK" | "aW5pdGlhbGl6aW5nCg==") => Services::Starting,
                _ => Services::Unknown,
            });
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Ok(Services::Unknown)
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, BufReader};

    /// How the agent behaves.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Mood {
        Good,
        /// Accepts the connection and never says anything.
        Mute,
        /// Sends without end and without line breaks.
        Flood,
        /// The same, in lines that look like replies.
        Chatter,
        /// Answers the synchronisation and hangs with everything else.
        Stuck,
        /// Answers with something that is not a reply.
        Garbage,
        /// Closes as soon as somebody speaks.
        Rude,
        /// Freezes, but takes no order to go on until its mood changes.
        Clings,
        /// As a Windows with its drive busy: a while to freeze, and another one to go on.
        Slow,
    }

    #[derive(Default)]
    pub struct State {
        pub frozen: bool,
        pub commands: Vec<String>,
        pub time: Option<i64>,
        /// It refuses to change it, as without `hwclock`.
        pub no_hwclock: bool,
        /// What a script says in it, which then ends well. Until then it has no address.
        pub renewed: Option<String>,
        /// Its file systems, if they are not the usual one.
        pub mounts: Option<Value>,
        /// Its memory, in blocks of 128 MiB: the number of each one and whether it is on.
        pub blocks: std::collections::BTreeMap<u64, bool>,
        /// Those that do not turn on.
        pub stuck: Vec<u64>,
    }

    /// A guest agent as seen through the socket of QEMU: one client at a time.
    pub struct Agent {
        pub port: u16,
        pub state: Arc<Mutex<State>>,
        pub mood: Arc<Mutex<Mood>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl Agent {
        pub async fn new(mood: Mood) -> Self {
            let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = l.local_addr().unwrap().port();
            let (state, mood) = (Arc::new(Mutex::new(State::default())), Arc::new(Mutex::new(mood)));
            let (s, m) = (state.clone(), mood.clone());
            let task = tokio::spawn(async move {
                loop {
                    let (io, _) = l.accept().await.unwrap();
                    let _ = serve(io, &s, &m).await;
                }
            });
            Self { port, state, mood, task }
        }

        pub fn endpoint(&self) -> Endpoint {
            Endpoint::Tcp(self.port)
        }

        pub fn set(&self, mood: Mood) {
            *self.mood.lock().unwrap() = mood;
        }

        pub fn frozen(&self) -> bool {
            self.state.lock().unwrap().frozen
        }

        pub fn saw(&self, cmd: &str) -> bool {
            self.state.lock().unwrap().commands.iter().any(|c| c == cmd)
        }
    }

    async fn serve(io: tokio::net::TcpStream, state: &Mutex<State>, mood: &Mutex<Mood>) -> anyhow::Result<()> {
        let (rx, mut tx) = io.into_split();
        let mut rx = BufReader::new(rx);
        // What the previous client did not wait for.
        tx.write_all(b"{\"return\": {\"stale\": true}}\n").await?;
        loop {
            let mut l = vec![];
            if rx.read_until(b'\n', &mut l).await? == 0 {
                return Ok(());
            }
            let from = l.iter().rposition(|b| *b == 0xff).map_or(0, |i| i + 1);
            let v: Value = serde_json::from_slice(&l[from..])?;
            let cmd = v["execute"].as_str().unwrap().to_string();
            let mood = *mood.lock().unwrap();
            let sync = cmd == "guest-sync-delimited";
            match mood {
                Mood::Mute => continue,
                Mood::Rude => return Ok(()),
                Mood::Flood => loop { tx.write_all(&[b'x'; 4096]).await? },
                Mood::Chatter => loop { tx.write_all(&b"{\"return\": 7}\n".repeat(300)).await? },
                Mood::Garbage if !sync => { tx.write_all(b"\x00[[[{{{\n").await?; continue }
                Mood::Stuck if !sync => continue,
                Mood::Clings if cmd == "guest-fsfreeze-thaw" => continue,
                Mood::Slow if cmd == "guest-fsfreeze-freeze" => tokio::time::sleep(Duration::from_secs(12)).await,
                Mood::Slow if cmd == "guest-fsfreeze-thaw" => tokio::time::sleep(Duration::from_secs(4)).await,
                _ => {}
            }
            if !sync {
                state.lock().unwrap().commands.push(cmd.clone());
            }
            let answer = {
                let mut s = state.lock().unwrap();
                match cmd.as_str() {
                    "guest-sync-delimited" => Ok(v["arguments"]["id"].clone()),
                    "guest-fsfreeze-status" => Ok(json!(if s.frozen { "frozen" } else { "thawed" })),
                    "guest-fsfreeze-thaw" => Ok(json!(if std::mem::take(&mut s.frozen) { 2 } else { 0 })),
                    _ if s.frozen => Err("Command has been disabled: the agent is in frozen state"),
                    "guest-fsfreeze-freeze" => { s.frozen = true; Ok(json!(2)) }
                    "guest-ping" => Ok(json!({})),
                    "guest-get-osinfo" => Ok(json!({ "id": "fake", "pretty-name": "Fake\u{202e} Linux\n1.0", "kernel-release": "6.1" })),
                    "guest-get-host-name" => Ok(json!({ "host-name": "x".repeat(5000) })),
                    "guest-network-get-interfaces" if s.renewed.is_some() => Ok(json!([])),
                    "guest-network-get-interfaces" => Ok(json!([
                        { "name": "lo", "hardware-address": "00:00:00:00:00:00", "ip-addresses": [{ "ip-address": "127.0.0.1" }] },
                        { "name": "eth0", "hardware-address": "52:54:00:00:00:64", "ip-addresses": [{ "ip-address": "fe80::1" }, { "ip-address": "fec0::1" }, { "ip-address": "2001:db8::5" }, { "ip-address": "192.0.2.5" }, { "ip-address": "<b>" }] },
                        { "name": "docker0", "hardware-address": "02:42:00:00:00:01", "ip-addresses": [{ "ip-address": "172.17.0.1" }] },
                    ])),
                    "guest-get-fsinfo" if s.mounts.is_some() => Ok(s.mounts.clone().unwrap_or_default()),
                    "guest-get-memory-block-info" if !s.blocks.is_empty() => Ok(json!({ "size": 128 << 20 })),
                    "guest-get-memory-blocks" => Ok(s.blocks.iter().map(|(i, on)| json!({ "phys-index": i, "online": on, "can-offline": true })).collect()),
                    "guest-set-memory-blocks" => {
                        for b in v["arguments"]["mem-blks"].as_array().unwrap() {
                            let i = b["phys-index"].as_u64().unwrap();
                            if !s.stuck.contains(&i) {
                                *s.blocks.get_mut(&i).unwrap() = b["online"] == true;
                            }
                        }
                        Ok(json!([]))
                    }
                    "guest-get-fsinfo" => Ok(json!([{ "name": "vdb1", "mountpoint": "/srv", "type": "ext4", "used-bytes": 3u64 << 30, "total-bytes": 4u64 << 30, "disk": [{ "serial": "disk2", "bus-type": "virtio" }] }])),
                    "guest-get-time" => Ok(json!(s.time.unwrap_or(0))),
                    "guest-set-time" if s.no_hwclock => Err("this feature or command is not currently supported"),
                    "guest-set-time" => { s.time = v["arguments"]["time"].as_i64(); Ok(json!({})) }
                    "guest-fstrim" => Ok(json!({ "paths": [{ "path": "/", "trimmed": 3 << 20, "minimum": 0 }, { "path": "/boot", "error": "no" }] })),
                    "guest-exec" if v["arguments"]["path"] == "date" => {
                        let at = v["arguments"]["arg"][2].as_str().and_then(|a| a.strip_prefix('@')?.parse::<f64>().ok());
                        s.time = at.map(|t| (t * 1e9) as i64);
                        Ok(json!({ "pid": 8 }))
                    }
                    "guest-exec" => Ok(json!({ "pid": 7 })),
                    "guest-exec-status" if s.renewed.is_some() => {
                        use base64::{Engine, engine::general_purpose::STANDARD};
                        Ok(json!({ "exited": true, "exitcode": 0, "out-data": STANDARD.encode(s.renewed.as_deref().unwrap_or_default()) }))
                    }
                    "guest-exec-status" => Ok(json!({ "exited": true, "exitcode": 1, "out-data": "ZGVncmFkZWQK" })),
                    // It answers nothing when it goes well.
                    "guest-shutdown" => continue,
                    _ => Err("The command has not been found"),
                }
            };
            let line = match answer {
                Ok(v) => json!({ "return": v }),
                Err(e) => json!({ "error": { "class": "GenericError", "desc": e } }),
            };
            if sync {
                tx.write_all(&[0xff]).await?;
            }
            tx.write_all(format!("{line}\n").as_bytes()).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Agent, Mood};
    use super::*;
    use std::time::Instant;

    const QUICK: Duration = Duration::from_millis(500);

    #[test]
    fn asks_qemu_where_the_agent_is() {
        let dir = Path::new("d");
        let with = |file: &str, open: bool| line(&json!([{ "label": "compat_monitor0", "filename": "tcp:127.0.0.1:1", "frontend-open": true }, { "label": "agent", "filename": file, "frontend-open": open }]), dir);
        assert_eq!(line(&json!([{ "label": "vga" }]), dir), Line::Missing);
        assert_eq!(line(&Value::Null, dir), Line::Missing);
        assert_eq!(with("disconnected:tcp:127.0.0.1:50123,server=on", false), Line::Closed);
        assert_eq!(with("disconnected:tcp:127.0.0.1:50123,server=on", true), Line::Open(Endpoint::Tcp(50123)));
        assert_eq!(with("tcp:127.0.0.1:50123,server=on <-> 127.0.0.1:9", true), Line::Open(Endpoint::Tcp(50123)));
        assert_eq!(with("unix:/x/agent.sock,server=on", true), Line::Open(Endpoint::Unix(dir.join("agent.sock").to_string_lossy().into())));
    }

    #[tokio::test]
    async fn describes_the_guest_as_harmless_text() {
        let (a, mut c) = (Agent::new(Mood::Good).await, Connection::default());
        let macs = ["52:54:00:10:00:64".to_string(), "52:54:00:00:00:64".to_string()];
        for _ in 0..2 {
            let i = describe(&mut c, &a.endpoint(), &macs).await.unwrap();
            assert_eq!((i.os.as_deref(), i.kernel.as_deref()), (Some("Fake Linux1.0"), Some("6.1")));
            assert_eq!(i.hostname.unwrap().len(), MAX_TEXT);
            let ips: Vec<_> = i.addresses.iter().map(|a| (a.card, a.ip.to_string())).collect();
            assert_eq!(ips, [(1, "192.0.2.5".into()), (1, "2001:db8::5".into())]);
        }
        // Reuses its connection, and recovers it if it is lost.
        assert!(c.0.is_some());
        c.0.as_mut().unwrap().1.io.shutdown().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(describe(&mut c, &a.endpoint(), &macs).await.is_ok());
        assert!(matches!(c.call(&a.endpoint(), "guest-nothing", None, QUICK).await, Err(Failure::Refused(_))));
        assert_eq!(services(&mut c, &a.endpoint()).await.unwrap(), Services::Degraded);
    }

    #[tokio::test]
    async fn a_hostile_agent_only_loses_its_turn() {
        for mood in [Mood::Mute, Mood::Flood, Mood::Chatter, Mood::Stuck, Mood::Garbage, Mood::Rude] {
            let (a, mut c) = (Agent::new(mood).await, Connection::default());
            let begun = Instant::now();
            let r = c.call(&a.endpoint(), "guest-ping", None, QUICK).await;
            assert!(matches!(r, Err(Failure::Silent(_))), "{mood:?}: {r:?}");
            assert!(begun.elapsed() < SYNC + QUICK + Duration::from_secs(1), "{mood:?}");
            assert!(c.0.is_none(), "{mood:?}: the connection cannot be trusted any more");
            assert!(matches!(c.send(&a.endpoint(), "guest-shutdown", json!({})).await, Err(Failure::Silent(_))), "{mood:?}");
            assert!(!a.saw("guest-shutdown"));
            a.set(Mood::Good);
            assert!(c.call(&a.endpoint(), "guest-ping", None, QUICK).await.is_ok(), "{mood:?}: it is heard again");
        }
        let nobody = Endpoint::Tcp(1);
        assert!(matches!(Connection::default().call(&nobody, "guest-ping", None, QUICK).await, Err(Failure::Silent(_))));
    }

    /// What the agent of Gentoo answers, whose name is between single quotes in its file.
    #[test]
    fn the_name_of_a_system_has_no_quotes_left() {
        assert_eq!(["'Gentoo", "\"Void\"", "Debian GNU/Linux 12 (bookworm)", "'"].map(|n| unquoted(&json!(n))), [Some("Gentoo".into()), Some("Void".into()), Some("Debian GNU/Linux 12 (bookworm)".into()), None]);
    }

    #[test]
    fn how_full_its_file_systems_are() {
        let fs = |name: &str, path: &str, kind: &str, used: u64, total: u64| json!({ "name": name, "mountpoint": path, "type": kind, "used-bytes": used, "total-bytes": total, "disk": [] });
        let said = |v: Value| rooms(&v).map(|l| l.into_iter().map(|r| (r.path, r.used, r.total)).collect::<Vec<_>>());
        // The same disk seen in two places, a disc, a package, and one that says more than it has.
        let linux = json!([fs("sda1", "/var/lib/x", "btrfs", 5, 10), fs("sda1", "/", "btrfs", 5, 10), fs("sr0", "/media", "iso9660", 7, 7), fs("loop0", "/snap/a", "squashfs", 1, 1), fs("sdb1", "/srv\u{202e}\n", "ext4", 12, 10), fs("sdc1", "/empty", "xfs", 0, 0)]);
        assert_eq!(said(linux), Some(vec![("/".into(), 5, 10), ("/srv".into(), 10, 10)]));
        let windows = json!([fs("\\\\?\\Volume{1}\\", "C:\\", "NTFS", 30, 100), fs("\\\\?\\Volume{2}\\", "System Reserved", "NTFS", 99, 100), fs("\\\\?\\Volume{3}\\", "D:\\", "CDFS", 5, 5)]);
        assert_eq!(said(windows), Some(vec![("C:\\".into(), 30, 100)]));
        // One of an agent from before 3.0, and what is no list.
        assert_eq!(said(json!([{ "name": "vda1", "mountpoint": "/", "type": "ext4", "disk": [] }])), None);
        assert_eq!((said(json!([])), said(json!({ "a": 1 }))), (Some(vec![]), None));
        let many: Vec<_> = (0..500u64).map(|i| fs(&format!("d{i}"), &format!("/{i}"), "ext4", i, 1000)).collect();
        let l = rooms(&json!(many)).unwrap();
        assert!(l.len() == MAX_ROOMS && l.iter().all(|r| r.used >= 484), "the fullest ones stay");
        assert!(rooms(&json!([fs("a", "/", "ext4", u64::MAX, u64::MAX)])).is_some());
    }

    #[test]
    fn a_windows_11_is_not_called_windows_10() {
        let name = |pretty: &str, build: &str| system_name(&json!({ "id": "mswindows", "name": "Microsoft Windows", "pretty-name": pretty, "kernel-release": build }));
        // As each one said it, installed from its disc.
        for (pretty, build, is) in [
            ("Windows 10 Enterprise Evaluation", "26100", "Windows 11 Enterprise Evaluation"),
            ("Windows 10 Enterprise Evaluation", "19045", "Windows 10 Enterprise Evaluation"),
            ("Windows Server 2025 Standard Evaluation", "26100", "Windows Server 2025 Standard Evaluation"),
            ("Windows 10 Pro", "", "Windows 10 Pro"),
        ] {
            assert_eq!(name(pretty, build).as_deref(), Some(is));
        }
        assert_eq!(system_name(&json!({ "id": "alpine" })).as_deref(), Some("alpine"));
        assert_eq!(system_name(&Value::Null), None);
    }

    #[test]
    fn text_from_the_guest_is_one_short_line() {
        assert_eq!(text(&json!("  a\u{0}\u{1b}[31mb\u{200b}\n ")), Some("a[31mb".into()));
        assert_eq!((text(&json!("\n")), text(&json!(7)), text(&Value::Null)), (None, None, None));
        let many: Vec<_> = (0..500).map(|i| json!({ "ip-address": format!("10.0.{}.{}", i / 250, i % 250 + 1) })).collect();
        let all = json!([{ "hardware-address": "52-54-00-00-00-64", "ip-addresses": many }]);
        assert_eq!(addresses(&all, &["52:54:00:00:00:64".into()]).len(), MAX_ADDRESSES);
        assert!(addresses(&json!({ "a": 1 }), &["".into()]).is_empty());
    }
}
