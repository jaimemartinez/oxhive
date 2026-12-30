//! How the node is set up and how it should be. `oxhive-keeper` looks and repairs; here is what a site
//! decided, since when each thing differs, and what somebody chose to keep. The design is in docs/SETUP.md.

use crate::alone::{self, Alone, Way};
use crate::api::App;
use crate::audit::note;
use crate::auth::{Identity, Second};
use crate::error::{Error, Result};
use crate::manager::careful::{mark, still};
use crate::manager::{Manager, write_atomic};
use crate::passkeys::At;
use crate::tasks::now;
use crate::tls::{Certs, Ends};
use crate::users_api::{Proof, me};
use axum::{Extension, Json, Router, body::{Body, to_bytes}, extract::{Path, Request, State}, http::{StatusCode, header}, routing::{get, post, put}};
use oxhive_keeper::client;
use oxhive_keeper::proto::{Ask, Cards, Change, Fault, Mode, Pending, Point, SOCKET, Seen, Thing, Want};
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
const TO_CHANGE: Duration = Duration::from_secs(110);
/// To open another connection and come back.
const TO_CONFIRM: u64 = 180;
const MOST_REASON: usize = 300;
/// With less, whoever renews it should already have done it.
const LEFT: i64 = 14 * 86400;
/// What needs the second factor of whoever asks. For another node, it is asked for before sending it.
pub const PROVED: [&str; 8] = ["/setup/make", "/setup/back", "/setup/power", "/setup/parts", "/ups/watch", "/drives/mirror/put", "/drives/mirror/out", "/drives/mirror/even"];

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
    /// Of this node and not of the definition, which may be of several. Apart, because a version of before it refuses a `want` with a field that it does not know.
    zone: Option<String>,
    /// Who wrote it, and when. Null: nobody yet.
    by: Option<String>,
    at: Option<u64>,
    exceptions: BTreeMap<String, Exception>,
    since: BTreeMap<String, Since>,
}

impl Kept {
    /// `zone`: one that somebody chooses now.
    fn wanted(&self, zone: Option<String>) -> Want {
        Want { zone: zone.or_else(|| self.zone.clone()), ..self.want.clone() }
    }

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
            Ok(b) => serde_json::from_slice::<Kept>(&b).ok().filter(|k| k.wanted(None).check().is_ok()),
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
        self.want_with(None)
    }

    fn want_with(&self, zone: Option<String>) -> Want {
        self.kept().as_ref().map(|k| k.wanted(zone)).unwrap_or_default()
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

    pub(crate) async fn ask_keeper<T: DeserializeOwned + Send + 'static>(&self, ask: Ask, limit: Duration) -> std::result::Result<T, Fault> {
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

    /// For the alerts. None if nobody can say it now.
    pub(crate) fn clock_notices(&self) -> Option<Vec<Value>> {
        let seen = self.setup.seen.lock().unwrap();
        let (Ok(s), at) = seen.as_ref()? else { return None };
        let kept = self.setup.kept().clone().unwrap_or_default();
        (at.elapsed() < 3 * EVERY).then(|| clock_said(&kept.view(&s.points)))?
    }

    /// Names that this node has to find: with other servers of names they are tried.
    fn names_needed(&self) -> Vec<String> {
        let hosts = self.nodes.peers().into_iter().filter_map(|p| Some(p.address?.rsplit_once(':')?.0.to_string()));
        hosts.filter(|h| h.parse::<IpAddr>().is_err() && oxhive_keeper::proto::is_host(h)).collect()
    }
}

/// Of the points as the page shows them. One that somebody keeps so is no alert.
fn clock_said(points: &[Value]) -> Option<Vec<Value>> {
    let p = points.iter().find(|p| p["id"] == "time.synced")?;
    if p["good"].as_bool()? || p["kept"]["holds"] == true {
        return Some(vec![]);
    }
    let why = p["unfixed"].as_str().map(|w| format!(" Why: {w}.")).unwrap_or_default();
    let detail = format!("{}.{why} {} The page of how the node should be says what to do.", p["is"].as_str().unwrap_or_default(), p["why"].as_str().unwrap_or_default());
    Some(vec![json!({ "subject": "time", "title": "Nothing keeps the clock of this node in time", "detail": detail })])
}

pub(crate) fn said(f: impl std::fmt::Display) -> Error {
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
    let definition = json!({ "ntp": k.want.ntp, "dns": k.want.dns, "ksm": k.want.ksm, "zone": k.zone, "by": k.by, "at": k.at, "revision": mark(&k.want) });
    let mut out = match seen {
        Some((Ok(mut s), age)) => {
            s.points.push(web);
            json!({ "state": "ok", "points": k.view(&s.points), "last": s.last, "undo": s.undo, "way": s.way,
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
    let want = Want { ntp: d.ntp, dns: d.dns, ksm: d.ksm, zone: None };
    want.check().map_err(|e| said(Fault::Refused(e))).map_err(|e| Error::bad(e.message))?;
    let who = me().user.clone();
    app.manager.setup.edit(|k| {
        still(&k.want)?;
        (k.want, k.by, k.at) = (want, Some(who), Some(now()));
        Ok(())
    })?;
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
    /// `time`, `names`, `ssh`, `updates`, `kernel`, `services`, `firewall` or `way`.
    thing: String,
    points: Vec<String>,
    /// Only for `way`, whose only point is `way.cards`.
    cards: Option<WayCards>,
    /// For `time.zone`: the one that is chosen, as `Europe/Madrid`, or `UTC`.
    zone: Option<String>,
}

/// It is chosen by itself, so that nothing else goes with it unseen.
fn choosing(points: &[String], zone: Option<String>) -> Result<Option<String>> {
    if zone.is_some() && points != ["time.zone"] {
        return Err(Error::bad("A time zone is chosen by itself, for time.zone"));
    }
    Ok(zone)
}

/// Two cards for the way to the node: the one that it uses now, and the one that comes in.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WayCards {
    card: String,
    with: String,
    /// `backup` without it.
    #[serde(default)]
    mode: WayMode,
}

/// `backup`: the new one works and the other one waits. `lacp`: both at once, and the switch needs those ports in one group.
#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum WayMode {
    #[default]
    Backup,
    Lacp,
}

fn both(c: &Option<WayCards>) -> bool {
    c.as_ref().is_some_and(|c| matches!(c.mode, WayMode::Lacp))
}

impl From<WayCards> for Cards {
    fn from(c: WayCards) -> Self {
        Self { card: c.card, with: c.with, mode: match c.mode { WayMode::Backup => Mode::Backup, WayMode::Lacp => Mode::Lacp } }
    }
}

/// The exact change, and what this node cannot know by looking at itself.
#[derive(Serialize)]
struct Shown {
    #[serde(flatten)]
    change: Change,
    /// Of the way to the node: the seconds that it may take to know whether the change is right.
    #[serde(skip_serializing_if = "Option::is_none")]
    wait: Option<u64>,
    /// What its cluster would do meanwhile.
    #[serde(skip_serializing_if = "Option::is_none")]
    cluster: Option<Alone>,
}

async fn shown(app: &App, change: Change, both: bool) -> Json<Shown> {
    let way = change.thing == Thing::Way;
    let cluster = if way { alone::look(app, Way { both, dark: change.dark }).await } else { None };
    Json(Shown { wait: way.then(|| cluster.as_ref().and_then(|c| c.within).unwrap_or(change.patience().as_secs())), cluster, change })
}

/// Before the way to the node is touched, also to put it back. Undoing by itself is never held up.
async fn alone_too(app: &App, thing: Thing, accept: Option<&str>, way: Way) -> Result<Option<u64>> {
    if thing == Thing::Way { alone::check(app, accept, way).await } else { Ok(None) }
}

async fn show(State(app): State<App>, Json(b): Json<SetupChoice>) -> Result<Json<Shown>> {
    let both = both(&b.cards);
    let ask = Ask::Show { thing: thing(&b.thing)?, want: app.manager.setup.want_with(choosing(&b.points, b.zone)?), points: b.points, names: app.manager.names_needed(), cards: b.cards.map(Into::into) };
    let change = app.manager.ask_keeper(ask, TO_LOOK).await.map_err(said)?;
    Ok(shown(&app, change, both).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MakeChange {
    thing: String,
    points: Vec<String>,
    cards: Option<WayCards>,
    /// The same that was shown.
    zone: Option<String>,
    /// Of what was shown: another change is refused.
    sum: String,
    /// The time to confirm it. 180 without it.
    seconds: Option<u64>,
    /// Of `way` in a cluster: the `cluster.accept` that was shown, if there was one.
    accept: Option<String>,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

/// Someone at the browser and, if they have a second factor, with it in the hand.
pub(crate) async fn proved(app: &App, who: Arc<Identity>, second: Second) -> Result<()> {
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
    // Before the second factor: a code is only good once.
    let within = alone_too(&app, thing(&b.thing)?, b.accept.as_deref(), Way { both: both(&b.cards), dark: None }).await?;
    proved(&app, me(), b.proof.split(at).1).await?;
    let (setup, zone) = (&app.manager.setup, choosing(&b.points, b.zone)?);
    if zone.is_some() && setup.kept().is_none() {
        return Err(Error::conflict(DAMAGED));
    }
    let ask = Ask::Make { thing: thing(&b.thing)?, points: b.points, want: setup.want_with(zone.clone()), names: app.manager.names_needed(), sum: b.sum, seconds: b.seconds.unwrap_or(TO_CONFIRM), by: me().user.clone(), cards: b.cards.map(Into::into), within };
    let Some(zone) = zone else { return waited(app, ask, within).await.map(Json) };
    let r = app.manager.ask_keeper(ask, TO_CHANGE).await.map_err(said);
    if r.is_ok() {
        app.manager.setup.edit(|k| { k.zone = Some(zone); Ok(()) })?;
    }
    app.manager.look_at_setup(Duration::ZERO).await;
    r.map(Json)
}

/// A change of the way in a cluster. The keeper undoes it by itself if it is not told in time that a majority
/// answers, so it does not matter what falls meanwhile, and here it is only undone a little before.
async fn waited(app: App, ask: Ask, within: Option<u64>) -> Result<Option<Pending>> {
    let Some(s) = within else { return changed(&app, ask).await };
    let (by, end) = (me().user.clone(), Instant::now() + Duration::from_secs(s));
    // Whoever asked may be cut off by the change itself.
    let work = tokio::spawn(async move {
        let Some(p) = changed::<Option<Pending>>(&app, ask).await? else { return Ok(None) };
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() { break }
            if app.modules.decides(left.min(Duration::from_secs(1))).await {
                return changed(&app, Ask::Reached { id: p.id }).await.map(Some);
            }
            tokio::time::sleep(left.min(Duration::from_millis(200))).await;
        }
        let left = changed::<Vec<String>>(&app, Ask::Drop { id: p.id.clone(), by }).await;
        let (waits, last) = match app.manager.setup.seen.lock().unwrap().as_ref() {
            Some((Ok(v), _)) => (v.pending.as_ref().is_some_and(|x| x.id == p.id), v.last.iter().find(|l| l.thing == Thing::Way).cloned()),
            _ => (true, None),
        };
        let mut said = format!("This node did not reach its cluster again in {s} seconds");
        match left {
            // The keeper has the same time, and may have undone it a moment before.
            Err(e) if waits || last.is_none() => said += &format!(", and the change is being undone: {}", e.message),
            r => {
                said += ", so the change was undone";
                said.extend(last.as_ref().and_then(|l| l.stays.as_ref()).map(|x| format!(". {x}")));
                let l = r.unwrap_or_else(|_| last.map(|l| l.left).unwrap_or_default());
                if !l.is_empty() {
                    said += &format!(". This is not as it was: {}", l.join("; "));
                }
            }
        }
        Err(Error::conflict(said))
    });
    work.await?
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

/// Whether this request proves that the node is reached through what changed.
fn proves(through: &[IpAddr], ends: Option<Ends>) -> Result<()> {
    if through.is_empty() {
        return Ok(());
    }
    let own = |a: IpAddr| through.contains(&a.to_canonical());
    if ends.is_some_and(|e| own(e.here.ip()) && !own(e.there.ip())) {
        return Ok(());
    }
    let l: Vec<String> = through.iter().map(ToString::to_string).collect();
    Err(Error::conflict(format!("This page came another way, so it does not prove that the node is reached through what changed. Open it from another computer at {}, without a proxy, and confirm it there. If nobody does, the change is undone", l.join(" or "))))
}

async fn confirm(State(app): State<App>, ends: Option<Extension<Ends>>, Json(b): Json<WaitingChange>) -> Result<StatusCode> {
    app.manager.look_at_setup(Duration::ZERO).await;
    let through = match app.manager.setup.seen.lock().unwrap().as_ref() {
        Some((Ok(s), _)) => s.pending.as_ref().filter(|p| p.id == b.id).map(|p| p.through.clone()).unwrap_or_default(),
        Some((Err(f), _)) => return Err(said(f.clone())),
        None => vec![],
    };
    proves(&through, ends.map(|Extension(e)| e))?;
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

async fn show_back(State(app): State<App>, Json(b): Json<ShowBack>) -> Result<Json<Shown>> {
    let change = app.manager.ask_keeper(Ask::Showback { thing: thing(&b.thing)? }, TO_LOOK).await.map_err(said)?;
    Ok(shown(&app, change, false).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackChange {
    thing: String,
    sum: String,
    /// Until it is undone if nobody confirms it. Only counts for what can cut the way to the node.
    seconds: Option<u64>,
    /// Of `way` in a cluster: the `cluster.accept` that was shown, if there was one.
    accept: Option<String>,
    #[serde(default)]
    proof: Proof,
}

async fn back(State(app): State<App>, At(at): At, Json(b): Json<BackChange>) -> Result<Json<Option<Pending>>> {
    let of = thing(&b.thing)?;
    // What it does is known by the keeper, and if it is not what was shown it does not do it.
    let dark = if of == Thing::Way { app.manager.ask_keeper::<Change>(Ask::Showback { thing: of }, TO_LOOK).await.map_err(said)?.dark } else { None };
    let within = alone_too(&app, of, b.accept.as_deref(), Way { both: false, dark }).await?;
    proved(&app, me(), b.proof.split(at).1).await?;
    let (m, thing) = (&app.manager, thing(&b.thing)?);
    let r = waited(app.clone(), Ask::Back { thing, sum: b.sum, seconds: b.seconds.unwrap_or(TO_CONFIRM), by: me().user.clone(), within }, within).await?;
    // What was chosen was undone with it: it is not what this node should be any more.
    let left = thing == Thing::Time && matches!(&*m.setup.seen.lock().unwrap(), Some((Ok(s), _)) if s.points.iter().any(|p| p.id == "time.zone" && p.good == Some(false)));
    if left && m.setup.want().zone.is_some() {
        m.setup.edit(|k| { k.zone = None; Ok(()) })?;
        m.look_at_setup(Duration::ZERO).await;
    }
    Ok(Json(r))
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
        // As the installer leaves it, and beside what was there.
        s.edit(|k| { k.zone = Some("Asia/Kolkata".into()); Ok(()) }).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join("setup.json")).unwrap()).unwrap();
        assert_eq!((&v["zone"], &v["want"]), (&json!("Asia/Kolkata"), &json!({ "ntp": ["time.example.com"], "dns": [], "ksm": null })), "a version of before does not find it in `want`");
        std::fs::write(dir.join("setup.json"), r#"{"zone":"UTC"}"#).unwrap();
        assert_eq!(Setup::load(&dir).want(), Want { zone: Some("UTC".into()), ..Want::default() });
        for bad in ["{", r#"{"want":{"ntp":["a b"]}}"#, r#"{"zone":"../etc"}"#] {
            std::fs::write(dir.join("setup.json"), bad).unwrap();
            let s = Setup::load(&dir);
            s.follow(&[point("a", Some(false))]);
            assert!(s.edit(|_| Ok(())).is_err());
            assert_eq!(std::fs::read_to_string(dir.join("setup.json")).unwrap(), bad);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_who_comes_through_the_change_proves_it() {
        let own: Vec<IpAddr> = vec!["192.0.2.10".parse().unwrap()];
        let ends = |here: &str, there: &str| Some(Ends { here: here.parse().unwrap(), there: there.parse().unwrap() });
        assert!(proves(&own, ends("192.0.2.10:8443", "198.51.100.7:4000")).is_ok() && proves(&[], None).is_ok());
        assert!(proves(&own, ends("[::ffff:192.0.2.10]:8443", "[::ffff:198.51.100.7]:4000")).is_ok());
        for bad in [None, ends("127.0.0.1:8080", "127.0.0.1:4000"), ends("203.0.113.5:8443", "198.51.100.7:4000"), ends("192.0.2.10:8443", "192.0.2.10:4000")] {
            assert!(proves(&own, bad).unwrap_err().message.contains("192.0.2.10"));
        }
    }

    #[test]
    fn a_time_zone_is_chosen_alone() {
        let of = |points: &[&str], zone: Option<&str>| choosing(&points.iter().map(|p| p.to_string()).collect::<Vec<_>>(), zone.map(String::from)).is_ok();
        assert!(of(&["time.zone"], Some("UTC")) && of(&["ssh.root"], None));
        assert!(!of(&["time.zone", "time.synced"], Some("UTC")) && !of(&["ssh.root"], Some("UTC")) && !of(&[], Some("UTC")));
    }

    #[test]
    fn a_clock_that_nobody_keeps_is_told() {
        let p = |good, is: &str| Point { id: "time.synced".into(), what: "The clock".into(), is: is.into(), should: "In time with a server".into(), good, why: "Because.".into(), notes: vec![], fix: false, unfixed: None };
        let mut k = Kept::default();
        let said = |k: &Kept, good, is: &str| clock_said(&k.view(&[p(good, is)])).map(|n| n.len());
        assert_eq!((said(&k, Some(true), "In time"), said(&k, Some(false), "Not in time yet"), said(&k, None, "?")), (Some(0), Some(1), None));
        assert_eq!(clock_said(&[]), None, "without that point nothing is known");
        k.exceptions.insert("time.synced".into(), Exception { is: "Not in time yet".into(), reason: "no Internet".into(), by: "ana".into(), at: 1 });
        assert_eq!((said(&k, Some(false), "Not in time yet"), said(&k, Some(false), "Nobody keeps it in time")), (Some(0), Some(1)), "only for what was seen");
    }

    #[test]
    fn a_certificate_is_told_in_time() {
        let at = |ends: i64, own: bool| certificate(&json!({ "by": if own { "self" } else { "files" }, "certificate": { "ends": ends } }), 1_000_000).good;
        assert_eq!((at(999_999, false), at(1_000_000 + LEFT - 1, false), at(1_000_000 + LEFT, false)), (Some(false), Some(false), Some(true)));
        assert_eq!(at(1_000_000 + LEFT - 1, true), Some(true), "the node renews its own");
        assert_eq!(certificate(&Value::Null, 0).good, Some(true));
    }
}
