//! How the node is set up and how it should be. `oxhive-keeper` looks and repairs; here is what a site
//! decided, since when each thing differs, and what somebody chose to keep. The design is in docs/SETUP.md.

use crate::api::App;
use crate::audit::note;
use crate::auth::{Identity, Second};
use crate::error::{Error, Result};
use crate::manager::{Manager, write_atomic};
use crate::passkeys::At;
use crate::tasks::now;
use crate::tls::Certs;
use crate::users_api::{Proof, me};
use axum::{Extension, Json, Router, body::{Body, to_bytes}, extract::{Path, Request, State}, http::{StatusCode, header}, routing::{get, post, put}};
use oxhive_keeper::client;
use oxhive_keeper::proto::{Ask, Change, Fault, Pending, Point, SOCKET, Seen, Thing, Want};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path as FilePath, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(900);
/// While somebody is looking at the page.
const FRESH: Duration = Duration::from_secs(10);
const TO_LOOK: Duration = Duration::from_secs(40);
/// It makes the change, tries it and, if it does not work, puts all back.
const TO_CHANGE: Duration = Duration::from_secs(80);
/// To open another connection and come back.
const TO_CONFIRM: u64 = 180;
const MOST_REASON: usize = 300;
/// With less, whoever renews it should already have done it.
const LEFT: i64 = 14 * 86400;
/// What needs the second factor of whoever asks. For another node, it is asked for before sending it.
pub const PROVED: [&str; 2] = ["/setup/make", "/setup/back"];

/// Something that differs and somebody wants so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Exception {
    /// Only while it is this. If it changes again, it is told again.
    is: String,
    reason: String,
    by: String,
    at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Since {
    is: String,
    at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    want: Want,
    /// Who wrote it, and when. Null: nobody yet.
    by: Option<String>,
    at: Option<u64>,
    exceptions: BTreeMap<String, Exception>,
    since: BTreeMap<String, Since>,
}

impl Kept {
    /// Since when each thing differs, as far as it was seen. What is not known says nothing.
    fn follow(&mut self, points: &[Point], at: u64) -> bool {
        let before = self.since.clone();
        for p in points {
            match p.good {
                Some(true) => { self.since.remove(&p.id); }
                Some(false) if self.since.get(&p.id).is_none_or(|s| s.is != p.is) => { self.since.insert(p.id.clone(), Since { is: p.is.clone(), at }); }
                _ => {}
            }
        }
        before != self.since
    }

    fn view(&self, points: &[Point]) -> Vec<Value> {
        points.iter().map(|p| {
            let mut v = json!(p);
            let wrong = p.good == Some(false);
            v["since"] = json!(self.since.get(&p.id).filter(|_| wrong).map(|s| s.at));
            let e = self.exceptions.get(&p.id).filter(|_| wrong);
            v["kept"] = json!(e.map(|e| json!({ "holds": e.is == p.is, "is": e.is, "reason": e.reason, "by": e.by, "at": e.at })));
            v
        }).collect()
    }
}

pub struct Setup {
    socket: RwLock<PathBuf>,
    file: PathBuf,
    /// None if its file is damaged: then it is not written over.
    kept: Mutex<Option<Kept>>,
    seen: Mutex<Option<(std::result::Result<Seen, Fault>, Instant)>>,
    turn: tokio::sync::Mutex<()>,
}

const DAMAGED: &str = "The file with how this node should be (setup.json) is damaged, so it is not changed. Restore it from a backup, or remove it to begin again";

impl Setup {
    pub fn load(data: &FilePath) -> Self {
        let file = data.join("setup.json");
        let kept = match std::fs::read(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Kept::default()),
            Err(_) => None,
            Ok(b) => serde_json::from_slice::<Kept>(&b).ok().filter(|k| k.want.check().is_ok()),
        };
        if kept.is_none() {
            eprintln!("Warning: {DAMAGED}");
        }
        Self { socket: RwLock::new(SOCKET.into()), file, kept: Mutex::new(kept), seen: Mutex::default(), turn: Default::default() }
    }

    fn kept(&self) -> MutexGuard<'_, Option<Kept>> {
        self.kept.lock().unwrap()
    }

    fn want(&self) -> Want {
        self.kept().as_ref().map(|k| k.want.clone()).unwrap_or_default()
    }

    /// First on the disk.
    fn edit(&self, f: impl FnOnce(&mut Kept) -> Result<()>) -> Result<()> {
        let mut kept = self.kept();
        let mut next = kept.clone().ok_or_else(|| Error::conflict(DAMAGED))?;
        f(&mut next)?;
        write_atomic(&self.file, &serde_json::to_vec_pretty(&next)?)?;
        *kept = Some(next);
        Ok(())
    }

    fn follow(&self, points: &[Point]) {
        let changes = self.kept().as_mut().is_some_and(|k| k.clone().follow(points, now()));
        if changes && let Err(e) = self.edit(|k| { k.follow(points, now()); Ok(()) }) {
            eprintln!("Warning: since when the node differs is not written down: {}", e.message);
        }
    }
}

impl Manager {
    pub fn use_keeper(&self, socket: PathBuf) {
        *self.setup.socket.write().unwrap() = socket;
    }

    async fn ask_keeper<T: DeserializeOwned + Send + 'static>(&self, ask: Ask, limit: Duration) -> std::result::Result<T, Fault> {
        let socket = self.setup.socket.read().unwrap().clone();
        tokio::task::spawn_blocking(move || client::ask(&socket, &ask, limit)).await.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())))
    }

    /// One at a time, and none if there is one of less than `fresh` ago.
    async fn look_at_setup(&self, fresh: Duration) {
        let _turn = self.setup.turn.lock().await;
        if self.setup.seen.lock().unwrap().as_ref().is_some_and(|(_, at)| at.elapsed() < fresh) {
            return;
        }
        let r = self.ask_keeper::<Seen>(Ask::Look { want: self.setup.want() }, TO_LOOK).await;
        if let Ok(s) = &r {
            self.setup.follow(&s.points);
        }
        *self.setup.seen.lock().unwrap() = Some((r, Instant::now()));
    }

    pub async fn follow_setup(self: Arc<Self>) {
        loop {
            self.look_at_setup(Duration::ZERO).await;
            tokio::time::sleep(EVERY).await;
        }
    }

    /// Names that this node has to find: with other servers of names they are tried.
    fn names_needed(&self) -> Vec<String> {
        let hosts = self.nodes.peers().into_iter().filter_map(|p| Some(p.address?.rsplit_once(':')?.0.to_string()));
        hosts.filter(|h| h.parse::<IpAddr>().is_err() && oxhive_keeper::proto::is_host(h)).collect()
    }
}

fn said(f: Fault) -> Error {
    let m = f.to_string();
    let mut c = m.chars();
    Error::conflict(c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect::<String>()))
}

/// The one that browsers are shown, which this module has and the keeper does not.
fn certificate(v: &Value, clock: i64) -> Point {
    let c = &v["certificate"];
    let ends = c["ends"].as_i64();
    let (is, good) = match ends {
        _ if v.is_null() => ("This node does not serve HTTPS itself", Some(true)),
        None => ("There is none yet", Some(false)),
        Some(e) if e <= clock => ("Expired", Some(false)),
        Some(e) if e - clock < LEFT && v["by"] != "self" => ("About to expire", Some(false)),
        Some(_) => ("Valid", Some(true)),
    };
    let mut p = Point {
        id: "certificate.web".into(), what: "Certificate of this page".into(), is: is.into(), should: "Valid, and renewed in time".into(), good,
        why: "With one that expired browsers refuse to open the page, and whoever gets used to passing over that warning will also pass over an attack.".into(),
        notes: vec![], fix: false, unfixed: None,
    };
    if good == Some(false) {
        p.unfixed = Some("it is renewed on its own page".into());
    }
    p.notes.extend(v["problem"].as_str().map(String::from));
    p
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/setup", get(view))
        .route("/setup/definition", put(define))
        .route("/setup/kept/{point}", put(keep).delete(forget))
        .route("/setup/show", post(show))
        .route("/setup/make", post(make))
        .route("/setup/confirm", post(confirm))
        .route("/setup/drop", post(drop_it))
        .route("/setup/back/show", post(show_back))
        .route("/setup/back", post(back))
}

/// `state` is `ok`, `absent` (nobody looks) or `error`.
async fn view(State(app): State<App>, https: Option<Extension<Arc<Certs>>>) -> Json<Value> {
    let m = &app.manager;
    m.look_at_setup(FRESH).await;
    let clock = now() as i64;
    let web = certificate(&https.map_or(Value::Null, |Extension(c)| c.view(clock)), clock);
    m.setup.follow(std::slice::from_ref(&web));
    let seen = m.setup.seen.lock().unwrap().as_ref().map(|(r, at)| (r.clone(), at.elapsed().as_secs()));
    let kept = m.setup.kept().clone();
    let k = kept.clone().unwrap_or_default();
    let definition = json!({ "ntp": k.want.ntp, "dns": k.want.dns, "ksm": k.want.ksm, "by": k.by, "at": k.at });
    let mut out = match seen {
        Some((Ok(mut s), age)) => {
            s.points.push(web);
            json!({ "state": "ok", "points": k.view(&s.points), "last": s.last, "undo": s.undo,
                // The seconds that were left when it was asked.
                "pending": s.pending.map(|mut p| { p.seconds = p.seconds.saturating_sub(age); p }) })
        }
        Some((Err(Fault::Absent(m)), _)) => json!({ "state": "absent", "message": m }),
        Some((Err(e), _)) => json!({ "state": "error", "message": e.to_string() }),
        None => json!({ "state": "error", "message": "The node has not been looked at yet" }),
    };
    (out["definition"], out["problem"]) = (definition, json!(kept.is_none().then_some(DAMAGED)));
    Json(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeDefinition {
    ntp: Vec<String>,
    dns: Vec<IpAddr>,
    ksm: Option<bool>,
}

async fn define(State(app): State<App>, Json(d): Json<NodeDefinition>) -> Result<StatusCode> {
    let want = Want { ntp: d.ntp, dns: d.dns, ksm: d.ksm };
    want.check().map_err(|e| said(Fault::Refused(e))).map_err(|e| Error::bad(e.message))?;
    let who = me().user.clone();
    app.manager.setup.edit(|k| { (k.want, k.by, k.at) = (want, Some(who), Some(now())); Ok(()) })?;
    app.manager.look_at_setup(Duration::ZERO).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeepSo {
    /// How it was when it was decided.
    is: String,
    reason: String,
}

async fn keep(State(app): State<App>, Path(point): Path<String>, Json(b): Json<KeepSo>) -> Result<StatusCode> {
    let reason = b.reason.trim();
    if reason.is_empty() || reason.chars().count() > MOST_REASON || reason.chars().any(char::is_control) {
        return Err(Error::bad(format!("Write the reason, in one line of up to {MOST_REASON} characters")));
    }
    let who = me().user.clone();
    app.manager.setup.edit(|k| {
        // Only what was seen to differ, and as it was seen.
        let s = k.since.get(&point).ok_or_else(|| Error::not_found("That does not differ"))?;
        if s.is != b.is { return Err(Error::conflict("It changed meanwhile. Look at it again")) }
        k.exceptions.insert(point.clone(), Exception { is: b.is, reason: reason.into(), by: who, at: now() });
        Ok(())
    })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forget(State(app): State<App>, Path(point): Path<String>) -> Result<StatusCode> {
    app.manager.setup.edit(|k| k.exceptions.remove(&point).map(drop).ok_or_else(|| Error::not_found("Nobody decided to keep it")))?;
    Ok(StatusCode::NO_CONTENT)
}

fn thing(name: &str) -> Result<Thing> {
    serde_json::from_value(json!(name)).map_err(|_| Error::bad("Unknown thing"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupChoice {
    /// `time`, `names`, `ssh`, `updates`, `kernel`, `services` or `firewall`.
    thing: String,
    points: Vec<String>,
}

async fn show(State(app): State<App>, Json(b): Json<SetupChoice>) -> Result<Json<Change>> {
    let ask = Ask::Show { thing: thing(&b.thing)?, points: b.points, want: app.manager.setup.want(), names: app.manager.names_needed() };
    Ok(Json(app.manager.ask_keeper(ask, TO_LOOK).await.map_err(said)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MakeChange {
    thing: String,
    points: Vec<String>,
    /// Of what was shown: another change is refused.
    sum: String,
    /// The time to confirm it. 180 without it.
    seconds: Option<u64>,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

/// Someone at the browser and, if they have a second factor, with it in the hand.
async fn proved(app: &App, who: Arc<Identity>, second: Second) -> Result<()> {
    if who.token.is_some() {
        return Err(Error { status: StatusCode::FORBIDDEN, message: "The system of the node is only changed from the browser, not with a token".into() });
    }
    // Their node asked them.
    if who.is_remote() {
        return Ok(());
    }
    let auth = app.auth.clone();
    tokio::task::spawn_blocking(move || auth.prove_second(&who, &second)).await?
}

/// Before a request goes to another node. The proof stays here.
pub async fn prove_here(app: &App, req: Request) -> Result<Request> {
    let (mut parts, body) = req.into_parts();
    let at = <At as axum::extract::FromRequestParts<()>>::from_request_parts(&mut parts, &()).await.unwrap_or(At(None)).0;
    let bytes = to_bytes(body, 64 << 10).await.map_err(|_| Error::bad("The request is too long"))?;
    let bad = || Error::bad("The request is not understood");
    let mut v: Value = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    let proof = v.as_object_mut().ok_or_else(bad)?.remove("proof");
    let proof: Proof = proof.map(serde_json::from_value).transpose().map_err(|_| bad())?.unwrap_or_default();
    proved(app, me(), proof.split(at).1).await?;
    parts.headers.remove(header::CONTENT_LENGTH);
    Ok(Request::from_parts(parts, Body::from(v.to_string())))
}

async fn make(State(app): State<App>, At(at): At, Json(b): Json<MakeChange>) -> Result<Json<Option<Pending>>> {
    proved(&app, me(), b.proof.split(at).1).await?;
    let ask = Ask::Make { thing: thing(&b.thing)?, points: b.points, want: app.manager.setup.want(), names: app.manager.names_needed(), sum: b.sum, seconds: b.seconds.unwrap_or(TO_CONFIRM), by: me().user.clone() };
    changed(&app, ask).await.map(Json)
}

/// Whatever it answered, how the node is has to be seen again.
async fn changed<T: DeserializeOwned + Send + 'static>(app: &App, ask: Ask) -> Result<T> {
    let r = app.manager.ask_keeper(ask, TO_CHANGE).await;
    app.manager.look_at_setup(Duration::ZERO).await;
    r.map_err(said)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitingChange {
    id: String,
}

async fn confirm(State(app): State<App>, Json(b): Json<WaitingChange>) -> Result<StatusCode> {
    changed::<()>(&app, Ask::Confirm { id: b.id, by: me().user.clone() }).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn drop_it(State(app): State<App>, Json(b): Json<WaitingChange>) -> Result<StatusCode> {
    left(changed(&app, Ask::Drop { id: b.id, by: me().user.clone() }).await?);
    Ok(StatusCode::NO_CONTENT)
}

/// The page tells it too, from how the last change ended.
fn left(what: Vec<String>) {
    if !what.is_empty() {
        note("left", what.join("; "));
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowBack {
    thing: String,
}

async fn show_back(State(app): State<App>, Json(b): Json<ShowBack>) -> Result<Json<Change>> {
    Ok(Json(app.manager.ask_keeper(Ask::Showback { thing: thing(&b.thing)? }, TO_LOOK).await.map_err(said)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackChange {
    thing: String,
    sum: String,
    /// Until it is undone if nobody confirms it. Only counts for what can cut the way to the node.
    seconds: Option<u64>,
    #[serde(default)]
    proof: Proof,
}

async fn back(State(app): State<App>, At(at): At, Json(b): Json<BackChange>) -> Result<Json<Option<Pending>>> {
    proved(&app, me(), b.proof.split(at).1).await?;
    changed(&app, Ask::Back { thing: thing(&b.thing)?, sum: b.sum, seconds: b.seconds.unwrap_or(TO_CONFIRM), by: me().user.clone() }).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(is: &str, good: Option<bool>) -> Point {
        Point { id: "ssh.root".into(), what: String::new(), is: is.into(), should: String::new(), good, why: String::new(), notes: vec![], fix: true, unfixed: None }
    }

    #[test]
    fn a_reason_counts_only_for_what_was_seen() {
        let mut k = Kept::default();
        assert!(k.follow(&[point("a", Some(false))], 5) && !k.follow(&[point("a", Some(false))], 9));
        k.exceptions.insert("ssh.root".into(), Exception { is: "a".into(), reason: "r".into(), by: "ana".into(), at: 6 });
        let v = &k.view(&[point("a", Some(false))])[0];
        assert_eq!((&v["since"], &v["kept"]["holds"]), (&json!(5), &json!(true)));
        // It changed again: it is told again, with what was decided then.
        assert!(k.follow(&[point("b", Some(false))], 12));
        let v = &k.view(&[point("b", Some(false))])[0];
        assert_eq!((&v["since"], &v["kept"]["holds"], &v["kept"]["is"]), (&json!(12), &json!(false), &json!("a")));
        // Not knowing for a while is not being well.
        assert!(!k.follow(&[point("Not known", None)], 20));
        assert!(k.follow(&[point("c", Some(true))], 21) && k.since.is_empty());
    }

    #[test]
    fn a_damaged_file_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("oxhive-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = Setup::load(&dir);
        s.edit(|k| { k.want.ntp = vec!["time.example.com".into()]; Ok(()) }).unwrap();
        assert_eq!(Setup::load(&dir).want().ntp, ["time.example.com"]);
        for bad in ["{", r#"{"want":{"ntp":["a b"]}}"#] {
            std::fs::write(dir.join("setup.json"), bad).unwrap();
            let s = Setup::load(&dir);
            s.follow(&[point("a", Some(false))]);
            assert!(s.edit(|_| Ok(())).is_err());
            assert_eq!(std::fs::read_to_string(dir.join("setup.json")).unwrap(), bad);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_certificate_is_told_in_time() {
        let at = |ends: i64, own: bool| certificate(&json!({ "by": if own { "self" } else { "files" }, "certificate": { "ends": ends } }), 1_000_000).good;
        assert_eq!((at(999_999, false), at(1_000_000 + LEFT - 1, false), at(1_000_000 + LEFT, false)), (Some(false), Some(false), Some(true)));
        assert_eq!(at(1_000_000 + LEFT - 1, true), Some(true), "the node renews its own");
        assert_eq!(certificate(&Value::Null, 0).good, Some(true));
    }
}
