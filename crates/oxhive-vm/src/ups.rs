//! The battery of the node. A server of Network UPS Tools (NUT), in this node, in a NAS or in a firewall, says how it
//! is, and this module only reads it. On battery for too long, or with little left, the node shuts its machines down
//! and goes off by itself. Not knowing how the battery is never switches anything off, unless it was already in use.

use crate::api::App;
use crate::audit::{Actor, Draft, Outcome};
use crate::error::{Error, Result};
use crate::manager::{Manager, write_atomic};
use crate::passkeys::At;
use crate::setup::proved;
use crate::tasks::Tasks;
use crate::users_api::{Proof, me};
use axum::{Json, Router, extract::State, http::StatusCode, routing::{get, put}};
use oxhive_keeper::proto::Power;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const FILE: &str = "ups.json";
const EVERY: Duration = Duration::from_secs(5);
const LIMIT: Duration = Duration::from_secs(4);
/// Of the whole conversation, which are some lines.
const MOST: u64 = 64 << 10;
/// Little battery has to be said twice: one strange answer switches nothing off.
const TWICE: u32 = 2;
/// Until the order is given again, if the node did not take it.
const AGAIN: Duration = Duration::from_secs(30);
const LOST: u64 = 60;

/// Where the battery is asked for, and what to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpsWatch {
    /// The name or address of the server of NUT.
    host: String,
    /// 3493 if it is not given.
    #[serde(default = "usual")]
    port: u16,
    /// What that server calls it.
    name: String,
    /// Minutes on battery until the node goes off. Null: only when little battery is left.
    #[serde(default)]
    minutes: Option<u32>,
    /// Whether the node goes off. Without it, it is only told.
    off: bool,
}

fn usual() -> u16 {
    3493
}

/// The same letters as in the settings of NUT. Nothing else ever goes into a line that is sent.
fn word(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl UpsWatch {
    fn check(&self) -> Result<()> {
        let host = (1..=253).contains(&self.host.len()) && self.host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b));
        let why = if !host { "The server is a name or an address, like 192.0.2.10" }
            else if self.port == 0 { "The port goes from 1 to 65535" }
            else if !word(&self.name) { "The name of the UPS has letters, digits, '.', '-' or '_'" }
            else if self.minutes.is_some_and(|m| !(1..=1440).contains(&m)) { "The minutes go from 1 to 1440" }
            else { return Ok(()) };
        Err(Error::bad(why))
    }
}

/// What the battery says of itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Reading {
    on_battery: bool,
    /// It says that little is left, or that whoever feeds from it has to go off now.
    low: bool,
    /// It has to be changed.
    replace: bool,
    /// Percent.
    charge: Option<u8>,
    /// Seconds that are left, as it reckons them.
    left: Option<u64>,
}

/// From the words of `ups.status`. `None` if they say neither one thing nor the other: a driver that starts, for example.
fn reading(status: &str, charge: Option<&str>, left: Option<&str>) -> Option<Reading> {
    let has = |w: &str| status.split_whitespace().any(|x| x == w);
    let (battery, forced) = (has("OB"), has("FSD"));
    if !battery && !forced && !has("OL") {
        return None;
    }
    let number = |t: Option<&str>| t.and_then(|t| t.trim().parse::<f64>().ok()).filter(|n| n.is_finite() && *n >= 0.0);
    // Little battery while it charges is no hurry.
    Some(Reading { on_battery: battery || forced, low: forced || battery && has("LB"), replace: has("RB"), charge: number(charge).map(|n| n.min(100.0) as u8), left: number(left).map(|n| n.min(864_000.0) as u64) })
}

/// The last word of `VAR name what "value"`.
fn value<'a>(line: &'a str, name: &str, what: &str) -> Option<&'a str> {
    line.strip_prefix(&format!("VAR {name} {what} \""))?.strip_suffix('"')
}

struct Talk(BufReader<tokio::io::Take<TcpStream>>);

impl Talk {
    async fn with(w: &UpsWatch) -> std::result::Result<Self, String> {
        let s = TcpStream::connect((w.host.trim_matches(['[', ']']), w.port)).await.map_err(|e| format!("cannot connect: {e}"))?;
        Ok(Self(BufReader::new(s.take(MOST))))
    }

    async fn line(&mut self) -> std::result::Result<String, String> {
        let mut out = String::new();
        let n = self.0.read_line(&mut out).await.map_err(|e| format!("it cut the answer: {e}"))?;
        if n == 0 || !out.ends_with('\n') { Err("it ended without an answer, or it is not a server of NUT".into()) } else { Ok(out.trim_end().into()) }
    }

    async fn ask(&mut self, what: &str) -> std::result::Result<String, String> {
        self.0.get_mut().get_mut().write_all(format!("{what}\n").as_bytes()).await.map_err(|e| format!("it cut the question: {e}"))?;
        self.line().await
    }
}

/// What it says now. What it answers is never repeated, but for the names of what it has.
async fn read(w: &UpsWatch) -> std::result::Result<Reading, String> {
    let work = async {
        let mut t = Talk::with(w).await?;
        let get = |what: &str| format!("GET VAR {} {what}", w.name);
        let first = t.ask(&get("ups.status")).await?;
        let Some(status) = value(&first, &w.name, "ups.status").map(str::to_owned) else {
            return Err(match first.split_whitespace().nth(1).filter(|_| first.starts_with("ERR ")) {
                Some("UNKNOWN-UPS") => {
                    let names = names(&mut t, w).await;
                    if names.is_empty() { format!("it has no UPS called {}", w.name) } else { format!("it has no UPS called {}, but it has: {}", w.name, names.join(", ")) }
                }
                Some("ACCESS-DENIED") => "it does not let this node read it: allow the address of this node there".into(),
                Some("DATA-STALE" | "DRIVER-NOT-CONNECTED") => "it has lost its UPS: look at the cable, and at its driver".into(),
                _ => "its answer is not understood, or it is not a server of NUT".into(),
            });
        };
        // Not every one knows these.
        let (charge, left) = (t.ask(&get("battery.charge")).await?, t.ask(&get("battery.runtime")).await?);
        let _ = t.ask("LOGOUT").await;
        reading(&status, value(&charge, &w.name, "battery.charge"), value(&left, &w.name, "battery.runtime")).ok_or_else(|| "it does not say yet whether there is current".into())
    };
    tokio::time::timeout(LIMIT, work).await.unwrap_or_else(|_| Err("it does not answer".into()))
}

async fn names(t: &mut Talk, w: &UpsWatch) -> Vec<String> {
    let mut out = vec![];
    if t.ask("LIST UPS").await.is_ok_and(|l| l == "BEGIN LIST UPS") {
        while let Ok(l) = t.line().await {
            let Some(name) = l.strip_prefix("UPS ").and_then(|l| l.split(' ').next()) else { break };
            if word(name) && name != w.name && out.len() < 8 {
                out.push(name.to_owned());
            }
        }
    }
    out
}

/// What is known, from one answer to the next.
#[derive(Default)]
struct Seen {
    last: Option<Reading>,
    /// When it said it.
    at: Option<Instant>,
    /// Why it does not say it now.
    error: Option<String>,
    /// Since when it is on battery. It goes on counting if the server stops answering then: it may have gone off itself.
    since: Option<Instant>,
    low: u32,
    /// When the node was told to go off.
    told: Option<Instant>,
    /// Why it did not take it.
    refused: Option<String>,
}

impl Seen {
    fn hear(&mut self, r: std::result::Result<Reading, String>, at: Instant) {
        match r {
            Ok(r) => {
                self.since = r.on_battery.then(|| self.since.unwrap_or(at));
                self.low = if r.low { self.low + 1 } else { 0 };
                if !r.on_battery {
                    (self.told, self.refused) = (None, None);
                }
                (self.last, self.at, self.error) = (Some(r), Some(at), None);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Why the node has to go off now.
    fn enough(&self, w: &UpsWatch, at: Instant) -> Option<String> {
        let since = self.since?;
        if !w.off || self.told.is_some_and(|t| at.duration_since(t) < AGAIN) {
            return None;
        }
        if self.low >= TWICE {
            return Some("The UPS says that little battery is left".into());
        }
        let m = w.minutes?;
        (at.duration_since(since) >= Duration::from_secs(u64::from(m) * 60)).then(|| format!("The node has been on battery for {m} {}", if m == 1 { "minute" } else { "minutes" }))
    }

    fn view(&self, at: Instant) -> Value {
        let ago = |t: Option<Instant>| t.map(|t| at.saturating_duration_since(t).as_secs());
        let state = match (&self.last, &self.error) {
            _ if self.since.is_some() => "battery",
            (_, Some(_)) => "unknown",
            (None, None) => "waiting",
            _ => "mains",
        };
        json!({ "state": state, "reading": self.last, "seen": ago(self.at), "error": self.error, "on_battery_for": ago(self.since), "told": ago(self.told), "refused": self.refused })
    }

    /// For the alerts.
    fn notices(&self, w: &UpsWatch, at: Instant) -> Vec<Value> {
        let mut out = vec![];
        if self.since.is_some() {
            let then = match (w.off, w.minutes) {
                _ if self.told.is_some() && self.refused.is_none() => "The node is going off.".into(),
                (false, _) => "The node does not go off by itself: it was chosen so.".into(),
                (true, None) => "Its machines are shut down and it goes off when little battery is left.".into(),
                (true, Some(m)) => format!("Its machines are shut down and it goes off after {m} minutes on battery, or before if little is left."),
            };
            let detail = [Some(then), self.refused.as_ref().map(|r| format!("It could not go off: {r}.")), self.error.as_ref().map(|e| format!("The UPS does not answer now: {e}."))].into_iter().flatten().collect::<Vec<_>>().join(" ");
            out.push(json!({ "subject": "battery", "title": "The node is on battery", "detail": detail, "critical": true }));
        } else if let Some(e) = self.error.as_ref().filter(|_| self.at.is_none_or(|t| at.saturating_duration_since(t).as_secs() >= LOST)) {
            out.push(json!({ "subject": "silent", "title": "It is not known how the UPS is", "detail": format!("{}: {e}. If the current goes now, the node does not know it and does not go off in time.", w.host) }));
        }
        if self.last.as_ref().is_some_and(|r| r.replace) {
            out.push(json!({ "subject": "replace", "title": "The battery of the UPS has to be changed", "detail": "The UPS says it. Without a good battery the node falls at the first power cut." }));
        }
        out
    }
}

#[derive(Default)]
pub struct Ups {
    seen: Mutex<Seen>,
    /// One that cannot be read is told, and is not written over.
    watch: Mutex<Option<std::result::Result<Option<UpsWatch>, String>>>,
    bell: tokio::sync::Notify,
}

fn load(data: &Path) -> std::result::Result<Option<UpsWatch>, String> {
    match std::fs::read(data.join(FILE)) {
        Ok(b) => serde_json::from_slice::<UpsWatch>(&b).ok().filter(|w| w.check().is_ok()).map(Some).ok_or_else(|| "The file of the UPS (ups.json) is damaged, or of a later version".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("The file of the UPS (ups.json) cannot be read: {e}")),
    }
}

impl Manager {
    fn ups_watch(&self) -> std::result::Result<Option<UpsWatch>, String> {
        self.ups.watch.lock().unwrap().get_or_insert_with(|| load(&self.data)).clone()
    }

    fn set_ups(&self, w: Option<UpsWatch>, first: Option<Reading>) -> Result<()> {
        let mut now = self.ups.watch.lock().unwrap();
        let file = self.data.join(FILE);
        match &w {
            Some(w) => write_atomic(&file, &serde_json::to_vec_pretty(w)?)?,
            None => match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(anyhow::Error::from(e).into()),
                _ => {}
            },
        }
        *now = Some(Ok(w));
        let mut seen = Seen::default();
        if let Some(r) = first {
            seen.hear(Ok(r), Instant::now());
        }
        *self.ups.seen.lock().unwrap() = seen;
        self.ups.bell.notify_one();
        Ok(())
    }

    pub(crate) fn ups_view(&self) -> Value {
        let (watch, problem) = match self.ups_watch() { Ok(w) => (w, None), Err(e) => (None, Some(e)) };
        let now = watch.as_ref().map(|_| self.ups.seen.lock().unwrap().view(Instant::now()));
        json!({ "watch": watch, "problem": problem, "now": now })
    }

    pub(crate) fn ups_notices(&self) -> Vec<Value> {
        match self.ups_watch() {
            Ok(None) => vec![],
            Ok(Some(w)) => self.ups.seen.lock().unwrap().notices(&w, Instant::now()),
            Err(e) => vec![json!({ "subject": "silent", "title": "It is not known how the UPS is", "detail": format!("{e}. Write it again on the page of the node, in UPS.") })],
        }
    }

    pub async fn follow_ups(self: Arc<Self>, tasks: Arc<Tasks>) {
        loop {
            if let Ok(Some(w)) = self.ups_watch() {
                let r = read(&w).await;
                let at = Instant::now();
                // Somebody may have changed it while it was asked.
                let why = if self.ups_watch() == Ok(Some(w.clone())) {
                    let mut s = self.ups.seen.lock().unwrap();
                    let before = s.since.is_some();
                    s.hear(r, at);
                    if before != s.since.is_some() {
                        println!("{}", if before { "The current is back" } else { "The node is on battery" });
                    }
                    s.enough(&w, at).inspect(|_| s.told = Some(at))
                } else { None };
                if let Some(why) = why {
                    self.go_off(&tasks, why).await;
                }
            }
            let _ = tokio::time::timeout(EVERY, self.ups.bell.notified()).await;
        }
    }

    async fn go_off(&self, tasks: &Arc<Tasks>, why: String) {
        eprintln!("{why}. The node goes off");
        let r = self.power(Power::Off, "the UPS".into()).await;
        let refused = r.err().map(|e| e.message);
        let d = Draft::new("node.battery", Actor::System).field("why", why);
        let d = match &refused { Some(r) => d.field("refused", r.clone()), None => d };
        tasks.audit.event(d, if refused.is_some() { Outcome::Failed } else { Outcome::Ok }).await;
        self.ups.seen.lock().unwrap().refused = refused;
    }
}

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/ups", get(view).delete(forget))
        .route("/ups/watch", put(watch))
}

/// `watch` is null if there is none. `now.state` is `mains`, `battery`, `unknown` or `waiting`.
async fn view(State(app): State<App>) -> Json<Value> {
    Json(app.manager.ups_view())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewUpsWatch {
    watch: UpsWatch,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

async fn watch(State(app): State<App>, At(at): At, Json(b): Json<NewUpsWatch>) -> Result<StatusCode> {
    b.watch.check()?;
    // Whoever says where the battery is can switch the node off.
    proved(&app, me(), b.proof.split(at).1).await?;
    let first = read(&b.watch).await.map_err(|e| Error::conflict(format!("Nothing was changed. The server of the UPS: {e}")))?;
    app.manager.set_ups(Some(b.watch), Some(first))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forget(State(app): State<App>) -> Result<StatusCode> {
    app.manager.set_ups(None, None)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(port: u16, minutes: Option<u32>) -> UpsWatch {
        UpsWatch { host: "127.0.0.1".into(), port, name: "ups".into(), minutes, off: true }
    }

    #[test]
    fn what_its_words_mean() {
        let r = |s: &str| reading(s, Some("87.5"), Some("1200"));
        assert_eq!(r("OL CHRG LB"), Some(Reading { charge: Some(87), left: Some(1200), ..Reading::default() }));
        assert!(r("OB DISCHRG").is_some_and(|r| r.on_battery && !r.low) && r("OB LB").is_some_and(|r| r.low) && r("OL FSD").is_some_and(|r| r.on_battery && r.low) && r("OL RB").is_some_and(|r| r.replace && !r.on_battery));
        assert_eq!((r("WAIT"), r(""), r("OBX LBX")), (None, None, None));
        assert_eq!(reading("OL", Some("x"), Some("-3")), Some(Reading::default()));
        assert_eq!((value("VAR ups ups.status \"OL\"", "ups", "ups.status"), value("VAR other ups.status \"OL\"", "ups", "ups.status")), (Some("OL"), None));
    }

    #[test]
    fn the_node_goes_off_only_with_reason() {
        let (t, w) = (Instant::now(), at(1, Some(5)));
        let after = |s: u64| t + Duration::from_secs(s);
        let on = |battery, low| Ok(Reading { on_battery: battery, low, ..Reading::default() });
        let mut s = Seen::default();
        // Not knowing is no reason, for as long as it lasts.
        s.hear(Err("x".into()), t);
        assert!(s.enough(&w, after(90_000)).is_none() && s.notices(&w, after(90_000))[0]["subject"] == "silent");
        s.hear(on(true, false), t);
        assert!(s.enough(&w, after(299)).is_none());
        // The current comes back, and the count begins again.
        s.hear(on(false, false), after(290));
        s.hear(on(true, false), after(300));
        assert!(s.enough(&w, after(599)).is_none());
        // Its server went off with the rest.
        s.hear(Err("x".into()), after(400));
        assert!(s.enough(&w, after(600)).unwrap().contains("5 minutes"));
        assert_eq!(s.view(after(600))["state"], "battery");
        assert!(s.enough(&UpsWatch { off: false, ..w.clone() }, after(9000)).is_none() && s.enough(&at(1, None), after(9000)).is_none());
        // One strange answer is not enough.
        s.hear(on(true, true), after(410));
        assert!(s.enough(&w, after(411)).is_none());
        s.hear(on(true, true), after(415));
        assert!(s.enough(&at(1, None), after(415)).unwrap().contains("little battery"));
        s.told = Some(after(415));
        assert!(s.enough(&w, after(420)).is_none() && s.enough(&w, after(446)).is_some(), "it is asked again if it is still here");
    }

    #[test]
    fn what_is_written_is_checked() {
        assert!(at(3493, None).check().is_ok());
        for bad in [UpsWatch { name: "a b".into(), ..at(1, None) }, UpsWatch { name: "a\nFSD x".into(), ..at(1, None) }, UpsWatch { host: "a/b".into(), ..at(1, None) }, at(0, None), at(1, Some(0))] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    /// A server of NUT made up.
    async fn server(says: &'static [(&'static str, &'static str)]) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                let mut s = BufReader::new(s);
                tokio::spawn(async move {
                    let mut line = String::new();
                    while s.read_line(&mut line).await.is_ok_and(|n| n > 0) {
                        let said = says.iter().find(|(q, _)| *q == line.trim_end()).map_or("ERR VAR-NOT-SUPPORTED\n", |(_, a)| a);
                        s.get_mut().write_all(said.as_bytes()).await.unwrap();
                        line.clear();
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn it_is_read_as_nut_says_it() {
        let port = server(&[("GET VAR ups ups.status", "VAR ups ups.status \"OB DISCHRG\"\n"), ("GET VAR ups battery.charge", "VAR ups battery.charge \"64\"\n"), ("LOGOUT", "OK Goodbye\n")]).await;
        assert_eq!(read(&at(port, None)).await, Ok(Reading { on_battery: true, charge: Some(64), ..Reading::default() }));
        let port = server(&[("GET VAR ups ups.status", "ERR UNKNOWN-UPS\n"), ("LIST UPS", "BEGIN LIST UPS\nUPS qnap \"A\"\nUPS b;c \"B\"\nEND LIST UPS\n")]).await;
        assert_eq!(read(&at(port, None)).await, Err("it has no UPS called ups, but it has: qnap".into()));
        for (says, want) in [("ERR ACCESS-DENIED\n", "allow the address"), ("ERR DATA-STALE\n", "cable"), ("SSH-2.0-S3CRET\n", "not understood"), ("VAR ups ups.status \"WAIT\"\n", "yet"), ("x", "answer")] {
            let port = server(Box::leak(Box::new([("GET VAR ups ups.status", says)]))).await;
            let why = read(&at(port, None)).await.unwrap_err();
            assert!(why.contains(want) && !why.contains("S3CRET"), "{why}");
        }
    }

    /// `packaging/trial/ups.sh` starts it, with a battery that goes from one state to the next.
    #[tokio::test]
    #[ignore = "needs a server of NUT, see packaging/trial/ups.sh"]
    async fn a_real_server_of_nut() {
        let port = std::env::var("OXHIVE_TEST_NUT").expect("its port").parse().unwrap();
        let w = UpsWatch { name: "rack".into(), ..at(port, None) };
        let (mut s, mut seen, begun) = (Seen::default(), vec![], Instant::now());
        while s.enough(&w, Instant::now()).is_none() {
            assert!(begun.elapsed() < Duration::from_secs(120), "{seen:?}");
            let r = match read(&w).await {
                Ok(r) => r,
                // Its driver has just started: nothing is known yet, and nothing is done.
                Err(e) if seen.is_empty() && e.contains("does not say yet") => {
                    println!("{e}");
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            println!("{r:?}");
            if seen.last() != Some(&r) {
                seen.push(r.clone());
            }
            s.hear(Ok(r), Instant::now());
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert!(seen.iter().any(|r| !r.on_battery && r.charge == Some(100) && r.left == Some(1800)), "{seen:?}");
        assert!(seen.iter().any(|r| r.on_battery && !r.low && r.charge == Some(61)), "{seen:?}");
        assert!(seen.last().is_some_and(|r| r.low && r.left == Some(70)), "{seen:?}");
        assert_eq!(read(&at(port, None)).await, Err("it has no UPS called ups, but it has: rack".into()));
        let gone = std::process::Command::new("sudo").args(["pkill", "-9", "-x", "upsd"]).status().unwrap();
        assert!(gone.success());
        s.hear(read(&w).await, Instant::now());
        assert!(s.error.is_some() && s.enough(&w, Instant::now()).is_some(), "its server went off, and the battery was low");
    }
}
