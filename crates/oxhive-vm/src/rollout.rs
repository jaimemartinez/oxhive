//! The same version on several nodes, one after another, through maintenance. It stops by itself at the
//! first problem: a node that did not go well is worth looking at before touching the next one.
//!
//! What is being done is on the disk before it is done, because this node restarts too, the last one.

use crate::api::{App, CSRF_HEADER};
use crate::audit_api::BROKEN;
use crate::auth::Identity;
use crate::error::{Error, Result};
use crate::manager::write_atomic;
use crate::remote::Caller;
use crate::tasks::now;
use crate::users::{Access, Role};
use crate::users_api::me;
use axum::{Json, Router, body::{Body, to_bytes}, extract::{Request, State}, http::{HeaderValue, Method, StatusCode, header}};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tower::Service;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Waiting,
    /// The package goes to it, and it checks it.
    Sending,
    /// Its machines are moving away.
    Emptying,
    Updating,
    /// Its maintenance is ending.
    Ending,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Part {
    /// Its fingerprint; null is this one.
    node: Option<String>,
    name: String,
    stage: Stage,
    /// Its maintenance was begun from here, so it is ended from here.
    ours: bool,
    why: Option<String>,
    /// Who was going to lose some machine when it was emptied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    people: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum How {
    Running,
    /// Somebody asked for it: it ends the node that it was doing.
    Stopping,
    Stopped,
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rollout {
    version: String,
    /// Who asked for it. If they lose the permission it stops.
    user: String,
    /// Empty each node first, where there is high availability.
    maintenance: bool,
    state: How,
    why: Option<String>,
    started: u64,
    ended: Option<u64>,
    nodes: Vec<Part>,
}

#[derive(Clone, Debug)]
struct No {
    /// Without one it did not answer.
    status: Option<u16>,
    message: String,
}

impl From<No> for String {
    fn from(n: No) -> Self {
        n.message
    }
}

/// The nodes as the coordinator sees them.
trait Net: Sync {
    fn ask(&self, node: &Option<String>, method: Method, path: &str, body: Option<Value>) -> impl Future<Output = std::result::Result<Value, No>> + Send;
    fn send(&self, node: &Option<String>) -> impl Future<Output = std::result::Result<Value, No>> + Send;
    fn allowed(&self) -> bool;
    fn save(&self, r: &Rollout) -> std::result::Result<(), String>;
    fn asked_to_stop(&self) -> bool;
    fn wait(&self, d: Duration) -> impl Future<Output = ()> + Send;
}

const LOOK: Duration = Duration::from_secs(3);
/// How many looks in a row without an answer: a node restarts its modules in much less.
const SILENT: u32 = 200;
const TO_UPDATE: u32 = 1200;
const TO_EMPTY: u32 = 2400;
/// How many plans are asked for while something is not known. Each one already waits 20 s for it.
const TO_DECIDE: u32 = 15;
/// How many looks in a row at replicated disks that are not complete and say the same. While they are copied it changes.
const TO_SETTLE: u32 = 2400;

type Step<T = ()> = std::result::Result<T, String>;

async fn state(n: &impl Net, node: &Option<String>) -> Step<Value> {
    let v = n.ask(node, Method::GET, "/updates", None).await?;
    if v["state"] == "ok" { Ok(v["data"].clone()) } else { Err(v["message"].as_str().unwrap_or("it cannot be updated from here").into()) }
}

/// Everything that can be known before touching any of them.
async fn fits(n: &impl Net, node: &Option<String>, version: &str) -> Step {
    let v = state(n, node).await?;
    let (installed, phase) = (&v["installed"]["version"], v["job"]["phase"].as_str().unwrap_or_default());
    if installed == version { return Ok(()) }
    if ["installing", "restarting", "undoing", "returning"].contains(&phase) { return Err("another update is under way on it".into()) }
    if phase == "stuck" { return Err("its last update did not go well and needs a person".into()) }
    if v["keys"] == 0 { return Err("it trusts no key, so it would not take the package".into()) }
    Ok(())
}

/// `None` without high availability.
async fn maintenance(n: &impl Net, node: &Option<String>) -> Step<Option<(u64, Option<String>)>> {
    let v = n.ask(node, Method::GET, "/ha", None).await?;
    match v["ha"]["state"].as_str() {
        Some("absent") => Ok(None),
        Some("ok") => {
            let d = &v["ha"]["data"];
            let id = d["node"].as_u64().ok_or("the answer of its high availability is not understood")?;
            // RULE: until it has read the cluster it says that nothing is in maintenance, and that is not an end.
            if id == 0 { return Err("its high availability has just started and has not read the cluster yet".into()) }
            Ok(Some((id, d["maintenance"][id.to_string()]["phase"].as_str().map(str::to_owned))))
        }
        _ => Err(format!("its high availability does not answer: {}", v["ha"]["message"].as_str().unwrap_or("?"))),
    }
}

/// Why a node did not take the package. The first versions failed with any that another node sent them, and only knew how to say
/// that something had failed.
fn taken(e: No) -> String {
    if e.status == Some(500) && e.message == BROKEN {
        "it failed while the package was arriving. Its version is probably one of the first, which do not take it from another node: update it once on its own page, and after that it can be done from here".into()
    } else {
        e.message
    }
}

/// Until every replicated disk that this node knows of is complete, with what it waits for in its reason. The node before has just
/// restarted, and what was written meanwhile is not in its copies: without this one too, there may be none left that has it.
async fn whole(n: &impl Net, r: &mut Rollout, i: usize) -> Step {
    let node = r.nodes[i].node.clone();
    let (mut first, mut left) = (None, TO_SETTLE);
    let end = loop {
        let why = match n.ask(&node, Method::GET, "/storage/replicated", None).await {
            // A version from before them.
            Err(e) if e.status == Some(404) => break Ok(()),
            Err(e) => Some(format!("it is not known how its replicated disks are: {}", e.message)),
            Ok(v) => {
                let disks = || v["locations"].as_array().into_iter().flatten().flat_map(|l| l["disks"].as_array().into_iter().flatten());
                let at = |d: &Value| (d["disk"]["id"].as_u64(), d["state"]["at"].as_u64());
                // RULE: what is known of a disk may be of up to a minute ago, from before the last node restarted. So each one is looked at again.
                let seen: &Vec<_> = first.get_or_insert_with(|| disks().map(at).collect());
                let bad = disks().find(|d| d["state"]["safety"] != "complete").map(|d| (d, d["state"]["words"].as_str().unwrap_or("it is not known how it is").trim_end_matches('.')));
                let old = disks().find(|d| seen.contains(&at(d))).map(|d| (d, "it is being looked at again"));
                bad.or(old).map(|(d, words)| format!("waiting until its replicated disks are complete. {}: {words}", d["disk"]["label"].as_str().unwrap_or("One of them")))
            }
        };
        let Some(why) = why else { break Ok(()) };
        left = if r.nodes[i].why.as_ref() == Some(&why) { left - 1 } else { TO_SETTLE };
        if n.asked_to_stop() { break Err("somebody asked to stop while its replicated disks were not complete".into()) }
        if left == 0 { break Err(format!("nothing changed in two hours {why}")) }
        if left == TO_SETTLE {
            r.nodes[i].why = Some(why);
            n.save(r)?;
        }
        n.wait(LOOK).await;
    };
    if r.nodes[i].why.take().is_some() && end.is_ok() { n.save(r)? }
    end
}

/// Written down before the step is made.
fn to(n: &impl Net, r: &mut Rollout, i: usize, stage: Stage) -> Step {
    r.nodes[i].stage = stage;
    n.save(r)
}

async fn one(n: &impl Net, r: &mut Rollout, i: usize) -> Step {
    let (node, version) = (r.nodes[i].node.clone(), r.version.clone());
    if !matches!(r.nodes[i].stage, Stage::Updating | Stage::Ending) {
        fits(n, &node, &version).await?;
        let v = state(n, &node).await?;
        if v["installed"]["version"] == version.as_str() && !r.nodes[i].ours {
            return Ok(());
        }
        if v["installed"]["version"] != version.as_str() {
            if v["ready"]["version"] != version.as_str() {
                to(n, r, i, Stage::Sending)?;
                n.send(&node).await.map_err(taken)?;
            }
            let v = state(n, &node).await?;
            if v["ready"]["data"] != v["installed"]["data"] {
                return Err("there is no way back from this version there, so it has to be updated on its own page".into());
            }
            if r.maintenance { empty(n, r, i).await? }
            // Another node may have failed since the first look.
            whole(n, r, i).await?;
            to(n, r, i, Stage::Updating)?;
            match n.ask(&node, Method::POST, "/updates/start", Some(json!({ "version": version }))).await {
                // Without an answer it may have begun: that is seen by looking at it.
                Err(e) if e.status.is_some() => return Err(e.message),
                _ => {}
            }
        }
    }
    if r.nodes[i].stage != Stage::Ending { updated(n, &node, &version).await? }
    if r.nodes[i].ours {
        to(n, r, i, Stage::Ending)?;
        // Its high availability has just restarted too.
        let mut left = 60;
        loop {
            let done = match maintenance(n, &node).await {
                Ok(Some((_, None))) => break,
                Ok(Some((id, Some(_)))) => n.ask(&node, Method::DELETE, &format!("/ha/maintenance/{id}"), None).await.map(drop).map_err(String::from),
                Ok(None) => Err("its high availability is no longer there".into()),
                Err(e) => Err(e),
            };
            left -= 1;
            if left == 0 { return Err(format!("it was updated, but its maintenance does not end{}", done.err().map_or(String::new(), |e| format!(": {e}")))) }
            n.wait(LOOK).await;
        }
        r.nodes[i].ours = false;
    }
    Ok(())
}

async fn empty(n: &impl Net, r: &mut Rollout, i: usize) -> Step {
    let node = r.nodes[i].node.clone();
    let mut left = 20;
    let known = loop {
        match maintenance(n, &node).await {
            Err(_) if left > 0 => left -= 1,
            r => break r?,
        }
        n.wait(LOOK).await;
    };
    let Some((_, phase)) = known else { return Ok(()) };
    if phase.is_none() {
        let mut left = TO_DECIDE;
        let plan = loop {
            let plan = n.ask(&node, Method::POST, "/ha/plan", None).await?;
            let texts = |k: &str| plan[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
            let no = [texts("blockers"), texts("risks")].concat();
            if !no.is_empty() { return Err(format!("it cannot be emptied: {}", no.join(". "))) }
            let unknown: Vec<&str> = plan["undecided"].as_array().into_iter().flatten().filter_map(|d| d["text"].as_str()).collect();
            if unknown.is_empty() { break plan }
            left -= 1;
            if left == 0 { return Err(format!("it cannot be emptied, because it is not known {}", unknown.join(", nor "))) }
            n.wait(LOOK).await;
        };
        // RULE: nobody is asked here whether a machine may stop. The steps say it in every version, also those without `stops`.
        let stops: Vec<&str> = plan["steps"].as_array().into_iter().flatten().filter(|s| s["how"] == "restart").filter_map(|s| s["text"].as_str()).collect();
        if !stops.is_empty() {
            return Err(format!("machines would have to be shut down to empty it, and an update of all the nodes does not do that: {}. Empty it on its own page, where that is accepted, and begin again", stops.join(". ")));
        }
        // Before, so that it is known after a cut. Ending one that did not begin does no harm.
        r.nodes[i].ours = true;
        r.nodes[i].people = plan["people"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        to(n, r, i, Stage::Emptying)?;
        n.ask(&node, Method::POST, "/ha/maintenance", Some(json!({ "plan": plan["id"] }))).await?;
    }
    for _ in 0..TO_EMPTY {
        // One that somebody ended meanwhile is not ours to begin again.
        match maintenance(n, &node).await {
            Ok(Some((_, Some(p)))) if p == "ready" => return Ok(()),
            Ok(Some((_, None))) => return Err("its maintenance was ended while it was emptying".into()),
            _ => n.wait(LOOK).await,
        }
    }
    Err("its machines did not move away in two hours".into())
}

async fn updated(n: &impl Net, node: &Option<String>, version: &str) -> Step {
    let mut silent = 0;
    for _ in 0..TO_UPDATE {
        match state(n, node).await {
            Err(e) => {
                silent += 1;
                if silent > SILENT { return Err(format!("it does not answer since its update began: {e}")) }
            }
            Ok(v) => {
                silent = 0;
                let (j, why) = (&v["job"], v["job"]["why"].as_str().unwrap_or("it did not say why"));
                match j["phase"].as_str() {
                    Some("done") if v["installed"]["version"] == version => return Ok(()),
                    Some("returned") => return Err(format!("the version did not work there, and it went back: {why}")),
                    Some("stuck") => return Err(format!("the update did not go well there and needs a person: {why}")),
                    Some("done" | "idle") => return Err("the update did not begin there".into()),
                    _ => {}
                }
            }
        }
        n.wait(LOOK).await;
    }
    Err("the update did not end in an hour".into())
}

fn end(n: &impl Net, mut r: Rollout, how: How, why: Option<String>) -> Step<Rollout> {
    (r.state, r.why, r.ended) = (how, why, Some(now()));
    n.save(&r)?;
    Ok(r)
}

async fn run(n: &impl Net, mut r: Rollout) -> Step<Rollout> {
    // With the first one still untouched, all of them are looked at.
    if r.nodes.iter().all(|p| p.stage == Stage::Waiting) {
        for i in 0..r.nodes.len() {
            if let Err(e) = fits(n, &r.nodes[i].node.clone(), &r.version).await {
                r.nodes[i].why = Some(e);
                let why = format!("{} cannot be updated now, so none was touched", r.nodes[i].name);
                return end(n, r, How::Stopped, Some(why));
            }
        }
    }
    for i in 0..r.nodes.len() {
        if r.nodes[i].stage == Stage::Done { continue }
        let begun = r.nodes[i].stage != Stage::Waiting;
        let ready = if begun || n.asked_to_stop() { Ok(()) } else { whole(n, &mut r, i).await };
        if !begun && n.asked_to_stop() { return end(n, r, How::Stopped, Some("somebody asked for it".into())) }
        if !begun && !n.allowed() {
            let why = format!("{} may no longer do it", r.user);
            return end(n, r, How::Stopped, Some(why));
        }
        let went = match ready {
            Ok(()) => one(n, &mut r, i).await,
            no => no,
        };
        match went {
            Ok(()) => to(n, &mut r, i, Stage::Done)?,
            Err(e) => {
                r.nodes[i].stage = Stage::Failed;
                r.nodes[i].why = Some(if r.nodes[i].ours { format!("{e}. It is still in maintenance") } else { e });
                let why = format!("{} did not go well, and the ones after it were not touched", r.nodes[i].name);
                return end(n, r, How::Stopped, Some(why));
            }
        }
    }
    end(n, r, How::Done, None)
}

// ---- The real ones ----

/// Kept by the manager.
#[derive(Default)]
pub struct Rollouts {
    /// To ask this node as any other is asked.
    router: OnceLock<Router>,
    now: Mutex<Option<Rollout>>,
}

struct Real {
    app: App,
    user: String,
    version: String,
}

pub fn folder(app: &App) -> PathBuf {
    app.manager.data.join("updates")
}

fn file(app: &App) -> PathBuf {
    app.manager.data.join("rollout.json")
}

impl Real {
    async fn go(&self, node: &Option<String>, method: Method, target: &str, kind: Option<&'static str>, body: Body) -> std::result::Result<Value, No> {
        let no = |message: String| No { status: None, message };
        let mut req = Request::new(body);
        (*req.method_mut(), *req.uri_mut()) = (method, format!("/api{target}").parse().map_err(|_| no("strange address".into()))?);
        if let Some(k) = kind { req.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(k)); }
        let res = match node {
            Some(f) => self.app.manager.nodes.remote.send(&self.app.manager.nodes, f, &self.user, req).await.map_err(no)?,
            None => {
                let mut router = self.app.manager.rollouts.router.get().cloned().ok_or_else(|| no("it is still starting".into()))?;
                req.headers_mut().insert(CSRF_HEADER, HeaderValue::from_static("1"));
                // Of no other node: nothing that has to stay open can be asked so.
                req.extensions_mut().insert(Caller(Identity { user: self.user.clone(), access: Access { role: Role::Administrator, vms: None }.into(), session: None, token: None }, String::new()));
                router.call(req).await.unwrap_or_else(|e| match e {})
            }
        };
        let status = res.status();
        let bytes = tokio::time::timeout(Duration::from_secs(60), to_bytes(res.into_body(), 8 << 20)).await.map_err(|_| no("it did not finish its answer".into()))?.map_err(|e| no(e.to_string()))?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if status.is_success() { return Ok(v) }
        let message = v["error"].as_str().map_or_else(|| if status == StatusCode::NOT_FOUND { "it runs a version that cannot be updated from here".into() } else { format!("it answered {status}") }, str::to_owned);
        Err(No { status: Some(status.as_u16()), message })
    }
}

impl Net for Real {
    async fn ask(&self, node: &Option<String>, method: Method, path: &str, body: Option<Value>) -> std::result::Result<Value, No> {
        let (kind, body) = body.map_or((None, Body::empty()), |b| (Some("application/json"), b.to_string().into()));
        self.go(node, method, path, kind, body).await
    }

    async fn send(&self, node: &Option<String>) -> std::result::Result<Value, No> {
        let gone = |_| No { status: None, message: "the package is no longer on this node: choose it again".into() };
        let dir = folder(&self.app);
        let (package, signature) = (dir.join(format!("{}.deb", self.version)), dir.join(format!("{}.minisig", self.version)));
        let (bytes, signature) = (tokio::fs::read(package).await.map_err(gone)?, tokio::fs::read_to_string(signature).await.map_err(gone)?);
        let q = format!("/updates/package?size={}&signature={}", bytes.len(), crate::updates::quoted(&signature));
        self.go(node, Method::PUT, &q, Some("application/octet-stream"), bytes.into()).await
    }

    fn allowed(&self) -> bool {
        may(&self.app, &self.user)
    }

    fn save(&self, r: &Rollout) -> std::result::Result<(), String> {
        let mut r = r.clone();
        let mut seen = self.app.manager.rollouts.now.lock().unwrap();
        // What a person asked meanwhile is not lost.
        if r.state == How::Running && seen.as_ref().is_some_and(|s| s.state == How::Stopping) { r.state = How::Stopping }
        write_atomic(&file(&self.app), &serde_json::to_vec_pretty(&r).map_err(|e| e.to_string())?).map_err(|e| format!("it could not be written down: {e:#}"))?;
        *seen = Some(r);
        Ok(())
    }

    fn asked_to_stop(&self) -> bool {
        self.app.manager.rollouts.now.lock().unwrap().as_ref().is_some_and(|r| r.state == How::Stopping)
    }

    fn wait(&self, d: Duration) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(d)
    }
}

/// Still administers the whole node.
fn may(app: &App, user: &str) -> bool {
    app.auth.users().iter().any(|u| u["name"] == user && u["disabled"] != true && u["access"]["role"] == "administrator" && u["access"]["vms"].is_null())
}

fn go(app: &App, r: Rollout) {
    let net = Real { app: app.clone(), user: r.user.clone(), version: r.version.clone() };
    tokio::spawn(async move {
        if let Err(e) = run(&net, r).await {
            eprintln!("The update of several nodes stopped: {e}");
            if let Some(r) = net.app.manager.rollouts.now.lock().unwrap().as_mut() {
                (r.state, r.why) = (How::Stopped, Some(e));
            }
        }
    });
}

/// With the server ready. What was under way goes on.
pub fn open(app: &App, router: Router) {
    let _ = app.manager.rollouts.router.set(router);
    let read = std::fs::read(file(app)).ok().and_then(|b| serde_json::from_slice::<Rollout>(&b).ok());
    *app.manager.rollouts.now.lock().unwrap() = read.clone();
    if let Some(r) = read.filter(|r| matches!(r.state, How::Running | How::Stopping)) {
        go(app, r);
    }
}

pub fn busy(app: &App) -> bool {
    app.manager.rollouts.now.lock().unwrap().as_ref().is_some_and(|r| matches!(r.state, How::Running | How::Stopping))
}

pub fn view(app: &App) -> Value {
    let mut v = json!(*app.manager.rollouts.now.lock().unwrap());
    if !me().access.rules() {
        v["nodes"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut).for_each(|n| drop(n.remove("people")));
    }
    v
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRollout {
    version: String,
    /// The fingerprints of the others, in order. This node is always the last one.
    nodes: Vec<String>,
    /// Empty each one first, where there is high availability.
    maintenance: bool,
}

pub async fn start(State(app): State<App>, Json(b): Json<NewRollout>) -> Result<StatusCode> {
    let user = me().user.clone();
    if !may(&app, &user) {
        return Err(Error::conflict("Several nodes are updated by a user of this one that administers it whole"));
    }
    if !folder(&app).join(format!("{}.deb", crate::updates::plain(&b.version)?)).is_file() {
        return Err(Error::conflict("That package is no longer on this node: choose it again"));
    }
    let part = |node: Option<String>, name: String| Part { node, name, stage: Stage::Waiting, ours: false, why: None, people: vec![] };
    let mut nodes = vec![];
    for f in b.nodes {
        let p = app.manager.nodes.peer(&f)?;
        if nodes.iter().any(|x: &Part| x.node.as_ref() == Some(&p.fingerprint)) { return Err(Error::bad("The same node is there twice")) }
        nodes.push(part(Some(p.fingerprint), p.name));
    }
    nodes.push(part(None, app.manager.node()["hostname"].as_str().unwrap_or("this node").into()));
    let r = Rollout { version: b.version, user: user.clone(), maintenance: b.maintenance, state: How::Running, why: None, started: now(), ended: None, nodes };
    {
        let mut seen = app.manager.rollouts.now.lock().unwrap();
        if seen.as_ref().is_some_and(|r| matches!(r.state, How::Running | How::Stopping)) {
            return Err(Error::conflict("Several nodes are already being updated"));
        }
        write_atomic(&file(&app), &serde_json::to_vec_pretty(&r)?)?;
        *seen = Some(r.clone());
    }
    go(&app, r);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn stop(State(app): State<App>) -> Result<StatusCode> {
    let mut seen = app.manager.rollouts.now.lock().unwrap();
    let r = seen.as_mut().filter(|r| matches!(r.state, How::Running | How::Stopping)).ok_or_else(|| Error::conflict("Nothing is being updated"))?;
    r.state = How::Stopping;
    write_atomic(&file(&app), &serde_json::to_vec_pretty(&*r)?)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Clone, Default)]
    struct One {
        installed: String,
        ready: bool,
        /// Looks until it ends, and how.
        left: u32,
        phase: String,
        breaks: bool,
        maintenance: Option<&'static str>,
        blockers: Vec<&'static str>,
        /// It would shut a machine down.
        stops: bool,
        /// Plans in which something is not known yet.
        late: u32,
        lost: bool,
        /// What it says when the package arrives, if it does not take it.
        refuses: Option<(u16, &'static str)>,
        /// Looks until its high availability has read the cluster.
        blank: u32,
    }

    #[derive(Default)]
    struct World {
        nodes: BTreeMap<String, One>,
        log: Vec<String>,
        disk: Option<Rollout>,
        saves: usize,
        cut: Option<usize>,
        stop: bool,
        /// Of a disk that is in all of them, where there is one: when somebody last looked at it, how many answers are still of before the
        /// last node restarted, and how many after them say that it is being copied.
        disk_at: Option<u64>,
        stale: u32,
        behind: u32,
        /// What it says does not change, or it cannot be asked.
        still: bool,
        mute: Option<u16>,
        waited: Vec<String>,
    }

    struct Fake(Mutex<World>);

    fn no(status: u16, m: &str) -> No {
        No { status: Some(status), message: m.into() }
    }

    impl Net for Fake {
        async fn ask(&self, node: &Option<String>, method: Method, path: &str, _: Option<Value>) -> std::result::Result<Value, No> {
            let mut w = self.0.lock().unwrap();
            let w = &mut *w;
            let name = node.clone().unwrap_or("me".into());
            if method != Method::GET { w.log.push(format!("{name} {method} {path}")) }
            let o = w.nodes.get_mut(&name).unwrap();
            if o.lost { return Err(No { status: None, message: "it does not answer".into() }) }
            Ok(match path {
                "/storage/replicated" => {
                    if let Some(status) = w.mute { return Err(no(status, "it says nothing of them")) }
                    let Some(at) = &mut w.disk_at else { return Ok(json!({ "running": false, "locations": [] })) };
                    let copied = if w.stale > 0 { w.stale -= 1; true } else { *at += 1; w.behind == 0 };
                    if !copied && !w.still { w.behind -= 1 }
                    let state = if copied { json!({ "safety": "complete", "words": "2 complete copies.", "at": at }) } else { json!({ "safety": "at_risk", "words": format!("Copying {} MiB.", w.behind), "at": at }) };
                    json!({ "running": true, "locations": [{ "disks": [] }, { "disks": [{ "disk": { "id": 7, "label": "db-0" }, "state": state }] }] })
                }
                "/updates" => {
                    if o.phase == "restarting" {
                        if o.left > 0 { o.left -= 1; return Err(No { status: None, message: "restarting".into() }) }
                        if o.breaks { o.phase = "returned".into() } else { (o.phase, o.installed, o.ready, o.blank) = ("done".into(), "2".into(), false, 2) }
                    }
                    json!({ "state": "ok", "data": { "installed": { "version": o.installed, "data": 1 }, "ready": o.ready.then(|| json!({ "version": "2", "data": 1 })), "keys": 1, "job": { "phase": o.phase, "why": "x" } } })
                }
                "/ha" if o.blank > 0 => {
                    o.blank -= 1;
                    json!({ "ha": { "state": "ok", "data": { "node": 0, "maintenance": {} } } })
                }
                "/ha" => {
                    let seen = o.maintenance;
                    if seen == Some("draining") { o.maintenance = Some("ready") }
                    json!({ "ha": { "state": "ok", "data": { "node": 1, "maintenance": seen.map_or(json!({}), |p| json!({ "1": { "phase": p } })) } } })
                }
                "/ha/plan" => {
                    let late = o.late > 0;
                    o.late = o.late.saturating_sub(1);
                    let steps = if o.stops { json!([{ "id": 1, "how": "restart", "text": "shut down db (1) and start it on b" }]) } else { json!([]) };
                    json!({ "id": "p", "blockers": o.blockers, "risks": [], "steps": steps, "people": [format!("db (100): somebody would lose it, from {name}")], "undecided": if late { json!([{ "id": 1, "text": "whether db (1) can be moved" }]) } else { json!([]) } })
                }
                "/ha/maintenance" => { (o.maintenance, o.blank) = (Some("draining"), 1); Value::Null }
                "/ha/maintenance/1" => { o.maintenance = None; Value::Null }
                "/updates/start" => {
                    if !o.ready { return Err(no(409, "it is not there")) }
                    assert_eq!(o.maintenance, Some("ready"), "{name} is not empty yet");
                    assert_eq!((w.stale, w.behind), (0, 0), "{name} would restart with a disk that is not complete");
                    if w.disk_at.is_some() { (w.stale, w.behind) = (3, 5) }
                    (o.phase, o.left) = ("restarting".into(), 3);
                    Value::Null
                }
                p => panic!("{p}"),
            })
        }
        async fn send(&self, node: &Option<String>) -> std::result::Result<Value, No> {
            let mut w = self.0.lock().unwrap();
            let o = w.nodes.get_mut(node.as_deref().unwrap_or("me")).unwrap();
            if let Some((status, m)) = o.refuses { return Err(no(status, m)) }
            o.ready = true;
            Ok(Value::Null)
        }
        fn allowed(&self) -> bool {
            true
        }
        fn save(&self, r: &Rollout) -> std::result::Result<(), String> {
            let mut w = self.0.lock().unwrap();
            w.saves += 1;
            if w.cut.is_some_and(|c| w.saves > c) { return Err("cut".into()) }
            w.waited.extend(r.nodes.iter().filter(|p| p.stage != Stage::Failed).filter_map(|p| Some(format!("{}: {}", p.name, p.why.as_ref()?))));
            w.disk = Some(r.clone());
            Ok(())
        }
        fn asked_to_stop(&self) -> bool {
            self.0.lock().unwrap().stop
        }
        async fn wait(&self, _: Duration) {
            tokio::task::yield_now().await;
        }
    }

    fn world(change: impl FnOnce(&mut World)) -> (Fake, Rollout) {
        let one = One { installed: "1".into(), phase: "idle".into(), ..One::default() };
        let mut w = World { nodes: ["a", "b", "me"].map(|n| (n.to_string(), one.clone())).into(), ..World::default() };
        change(&mut w);
        let part = |n: &str| Part { node: (n != "me").then(|| n.into()), name: n.into(), stage: Stage::Waiting, ours: false, why: None, people: vec![] };
        let r = Rollout { version: "2".into(), user: "ana".into(), maintenance: true, state: How::Running, why: None, started: 0, ended: None, nodes: ["a", "b", "me"].map(part).into() };
        w.disk = Some(r.clone());
        (Fake(Mutex::new(w)), r)
    }

    #[tokio::test]
    async fn one_after_another_and_this_one_last() {
        let (f, r) = world(|_| {});
        let r = run(&f, r).await.unwrap();
        let w = f.0.into_inner().unwrap();
        assert!(r.state == How::Done && r.nodes.iter().all(|p| p.stage == Stage::Done && !p.ours), "{r:?}");
        assert!(w.nodes.values().all(|o| o.installed == "2" && o.maintenance.is_none()));
        assert!(r.nodes.iter().all(|n| n.people == [format!("db (100): somebody would lose it, from {}", n.name)]), "{r:?}");
        let starts: Vec<&str> = w.log.iter().filter(|l| l.ends_with("/updates/start")).map(|l| l.split(' ').next().unwrap()).collect();
        assert_eq!(starts, ["a", "b", "me"]);
    }

    /// Its high availability restarts with the update, and at first it says that nothing is in maintenance.
    #[tokio::test]
    async fn an_answer_of_before_reading_the_cluster_ends_no_maintenance() {
        let (f, mut r) = world(|w| {
            let a = w.nodes.get_mut("a").unwrap();
            (a.maintenance, a.blank, a.installed) = (Some("ready"), 3, "2".into());
        });
        (r.nodes[0].stage, r.nodes[0].ours) = (Stage::Ending, true);
        one(&f, &mut r, 0).await.unwrap();
        assert!(!r.nodes[0].ours && f.0.lock().unwrap().nodes["a"].maintenance.is_none());
        // Nor while it is emptied, and with one that never reads it nothing begins.
        f.0.lock().unwrap().nodes.get_mut("b").unwrap().blank = 3;
        empty(&f, &mut r, 1).await.unwrap();
        assert_eq!(f.0.lock().unwrap().nodes["b"].maintenance, Some("ready"));
        f.0.lock().unwrap().nodes.get_mut("me").unwrap().blank = u32::MAX;
        assert!(empty(&f, &mut r, 2).await.unwrap_err().contains("has not read the cluster yet") && !r.nodes[2].ours);
    }

    #[tokio::test]
    async fn stops_at_the_first_problem() {
        let (f, r) = world(|w| w.nodes.get_mut("b").unwrap().breaks = true);
        let r = run(&f, r).await.unwrap();
        let w = f.0.into_inner().unwrap();
        assert_eq!(r.nodes.iter().map(|p| p.stage).collect::<Vec<_>>(), [Stage::Done, Stage::Failed, Stage::Waiting]);
        assert!(r.state == How::Stopped && r.nodes[1].why.as_ref().unwrap().contains("went back") && r.nodes[1].why.as_ref().unwrap().contains("still in maintenance"), "{r:?}");
        assert!(!w.log.iter().any(|l| l.starts_with("me ")) && w.nodes["b"].maintenance == Some("ready"));

        let (f, r) = world(|w| w.nodes.get_mut("a").unwrap().blockers = vec!["db cannot move"]);
        let r = run(&f, r).await.unwrap();
        assert!(r.nodes[0].why.as_ref().unwrap().contains("db cannot move") && f.0.into_inner().unwrap().nodes["a"].maintenance.is_none(), "{r:?}");

        // Nobody accepted here that a machine stops, nor is what is not known taken for that.
        let (f, r) = world(|w| w.nodes.get_mut("a").unwrap().stops = true);
        let r = run(&f, r).await.unwrap();
        assert!(r.nodes[0].why.as_ref().unwrap().contains("shut down db (1)") && !f.0.into_inner().unwrap().log.iter().any(|l| l.ends_with("/ha/maintenance")), "{r:?}");
        let (f, r) = world(|w| w.nodes.get_mut("a").unwrap().late = u32::MAX);
        let r = run(&f, r).await.unwrap();
        assert!(r.nodes[0].why.as_ref().unwrap().contains("not known whether db (1) can be moved") && !f.0.into_inner().unwrap().log.iter().any(|l| l.ends_with("/ha/maintenance")), "{r:?}");
        let (f, r) = world(|w| w.nodes.get_mut("a").unwrap().late = 3);
        assert_eq!(run(&f, r).await.unwrap().state, How::Done);
    }

    #[tokio::test]
    async fn a_node_that_does_not_take_the_package_says_what_to_do() {
        // As the first versions answer. Any other reason is told as it came.
        for (refuses, told) in [((500, "Internal failure"), "update it once on its own page"), ((500, "there is no room"), "there is no room"), ((409, "it was signed with a key that this node does not trust"), "does not trust")] {
            let (f, r) = world(|w| w.nodes.get_mut("a").unwrap().refuses = Some(refuses));
            let r = run(&f, r).await.unwrap();
            let why = r.nodes[0].why.as_deref().unwrap();
            assert!(r.state == How::Stopped && why.contains(told) && !why.contains("Internal failure"), "{r:?}");
            // It was not emptied for nothing, and the others were not touched.
            assert!(f.0.into_inner().unwrap().log.is_empty());
        }
    }

    #[tokio::test]
    async fn looks_at_all_of_them_before_touching_any() {
        let (f, r) = world(|w| w.nodes.get_mut("b").unwrap().lost = true);
        let r = run(&f, r).await.unwrap();
        assert!(r.state == How::Stopped && r.why.unwrap().contains("none was touched") && f.0.into_inner().unwrap().log.is_empty());
    }

    #[tokio::test]
    async fn a_person_can_stop_it_between_nodes() {
        let (f, r) = world(|w| w.stop = true);
        let r = run(&f, r).await.unwrap();
        assert!(r.state == How::Stopped && f.0.into_inner().unwrap().log.is_empty());
    }

    #[tokio::test]
    async fn waits_between_nodes_until_the_replicated_disks_are_complete() {
        let (f, r) = world(|w| (w.disk_at, w.behind) = (Some(1), 2));
        let r = run(&f, r).await.unwrap();
        let w = f.0.into_inner().unwrap();
        assert!(r.state == How::Done && r.nodes.iter().all(|p| p.why.is_none()) && w.nodes.values().all(|o| o.installed == "2"), "{r:?}");
        // It says for what in each node, also in the first one, and that the answer was of before.
        for (name, words) in [("a", "Copying 1 MiB"), ("b", "being looked at again"), ("b", "Copying 4 MiB"), ("me", "Copying 4 MiB")] {
            assert!(w.waited.iter().any(|l| l.starts_with(&format!("{name}: waiting")) && l.contains("db-0") && l.contains(words)), "{name} {words}: {:?}", w.waited);
        }

        // Nothing is touched while one is not, nor while nobody knows.
        for change in [|w: &mut World| (w.disk_at, w.behind, w.still) = (Some(1), 1, true), |w: &mut World| w.mute = Some(502)] {
            let (f, r) = world(change);
            let r = run(&f, r).await.unwrap();
            assert!(r.state == How::Stopped && r.nodes[0].stage == Stage::Failed && r.nodes[0].why.as_ref().unwrap().contains("nothing changed in two hours"), "{r:?}");
            assert!(f.0.into_inner().unwrap().log.is_empty());
        }
        // One from before there were any does not have the question.
        let (f, r) = world(|w| w.mute = Some(404));
        assert_eq!(run(&f, r).await.unwrap().state, How::Done);
    }

    /// Between nodes it is not a failure. In one that is already empty it is, because it stays so.
    #[tokio::test]
    async fn a_person_can_stop_it_while_it_waits_for_the_disks() {
        for emptied in [false, true] {
            let (f, mut r) = world(|w| (w.disk_at, w.behind, w.still) = (Some(1), 1, true));
            if emptied {
                (r.nodes[0].stage, r.nodes[0].ours) = (Stage::Emptying, true);
                let mut w = f.0.lock().unwrap();
                let a = w.nodes.get_mut("a").unwrap();
                (a.maintenance, a.ready) = (Some("ready"), true);
            }
            let (ended, ()) = tokio::join!(run(&f, r), async { f.0.lock().unwrap().stop = true });
            let r = ended.unwrap();
            assert!(r.state == How::Stopped && f.0.lock().unwrap().log.is_empty(), "{r:?}");
            let (stage, why) = (r.nodes[0].stage, r.nodes[0].why.clone().unwrap_or_default());
            assert!(if emptied { stage == Stage::Failed && why.contains("asked to stop") && why.contains("still in maintenance") } else { stage == Stage::Waiting && why.is_empty() }, "{r:?}");
        }
    }

    /// This node restarts in the middle, and could do it at any other moment.
    #[tokio::test]
    async fn goes_on_after_a_cut_at_any_moment() {
        for (breaks, disk_at) in [(false, None), (true, None), (false, Some(1)), (true, Some(1))] {
            let (f, r) = world(|w| { w.nodes.get_mut("b").unwrap().breaks = breaks; w.disk_at = disk_at });
            run(&f, r).await.unwrap();
            let saves = f.0.into_inner().unwrap().saves;
            for cut in 0..saves {
                let (f, r) = world(|w| { w.nodes.get_mut("b").unwrap().breaks = breaks; w.disk_at = disk_at; w.cut = Some(cut) });
                assert!(run(&f, r).await.is_err());
                let disk = { let mut w = f.0.lock().unwrap(); w.cut = None; w.disk.clone().unwrap() };
                let r = run(&f, disk).await.unwrap();
                let w = f.0.into_inner().unwrap();
                if breaks {
                    assert!(r.state == How::Stopped && w.nodes["me"].installed == "1" && w.nodes["me"].maintenance.is_none(), "cut at {cut}: {r:?}");
                } else if r.state == How::Done {
                    assert!(w.nodes.values().all(|o| o.installed == "2" && o.maintenance.is_none()), "cut at {cut}: {r:?}");
                } else {
                    // Only if it is not known whether it had been asked: then it stops, with nothing touched after.
                    assert!(r.nodes.iter().any(|p| p.why.as_deref().is_some_and(|w| w.contains("did not begin"))), "cut at {cut}: {r:?}");
                }
            }
        }
    }
}
