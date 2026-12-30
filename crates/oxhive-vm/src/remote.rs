//! Managing other nodes from the web interface of this one, and being managed from theirs.
//! The whole design and what a compromised node could do are in `docs/NODES.md`.
//!
//! It is the same API: the origin passes the request on through the channel of `nodes.rs`, and the
//! managed node checks it against its own `RULES`. Nothing here decides what a role may do.

use crate::api::{Accepted, App, CSRF_HEADER};
use crate::audit::note;
use crate::audit_api::NOT_RECORDED;
use crate::auth::Identity;
use crate::error::{Error, Result};
use crate::manager::{Manager, write_atomic};
use crate::model::is_safe_name;
use crate::nodes::{Link, Nodes, Peer};
use crate::screen::{Visit, same_site};
use crate::tasks::Task;
use crate::tls::Ends;
use crate::users::{self, Access, Role};
use crate::users_api::{Need, RULES, me, rule_of};
use axum::{
    Json, Router,
    body::{Body, Bytes, HttpBody},
    extract::{ConnectInfo, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, uri::PathAndQuery},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use hyper::upgrade::OnUpgrade;
use hyper::{body::Incoming, client::conn::http1 as client, server::conn::http1 as server, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tower::Service;

/// Agreed in the TLS handshake, so a node of another version is told apart before asking it
/// anything. Migrations agree nothing, as always.
pub const PROTOCOL: &[u8] = b"oxhive-manage/1";
/// Who asks and with what role, said by the origin.
const USER: &str = "oxhive-user";
const ROLE: &str = "oxhive-role";
/// In every answer, the role that the managed node gives to the origin, or `none`.
const GRANTED: &str = "oxhive-granted";
/// Under this name the origin looks at the state of the others.
const ITSELF: &str = "oxhive";

/// The longest silence in the middle of a body.
const IDLE: Duration = Duration::from_secs(60);
/// Until the answer begins. Checking a migration takes up to a minute.
const ANSWER: Duration = Duration::from_secs(90);
/// The same after sending a large file, which has to reach the disk.
const STORED: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_secs(5);
const KEEP_OPEN: Duration = Duration::from_secs(20);
const MAX_ANSWER: u64 = 64 << 20;
/// The audit log takes up more when it is told in words.
const MAX_EXPORT: u64 = 1 << 30;
const MAX_STATE: usize = 4 << 20;
const MAX_ERROR: usize = 64 << 10;
/// Requests of the browsers waiting for one node, and connections that one node may have here.
const MAX_WAITING: usize = 24;
const MAX_ATTENDED: usize = 48;

pub type Attend = Arc<dyn Fn(Peer, Link) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

pub struct Remote {
    grants_file: PathBuf,
    /// What each node may do here at most. Whoever is not here, nothing.
    grants: RwLock<BTreeMap<String, Role>>,
    changed: watch::Sender<()>,
    managed_file: PathBuf,
    /// The nodes that let this one manage them the last time, so that one that is off after a
    /// restart shows as unreachable instead of disappearing.
    managed: Mutex<BTreeSet<String>>,
    others: Mutex<HashMap<String, Arc<Other>>>,
    pub attend: OnceLock<Attend>,
}

/// What this node knows of another one.
struct Other {
    idle: Mutex<Vec<(Instant, Wire)>>,
    waiting: Arc<Semaphore>,
    attended: Arc<Semaphore>,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    role: Option<Role>,
    slots: [Slot; KINDS.len()],
}

#[derive(Default)]
struct Slot {
    busy: bool,
    asked: Option<Instant>,
    good: Option<(Instant, Value)>,
    fault: Option<Fault>,
}

#[derive(Clone, Debug)]
pub struct Fault {
    /// `lost`, `version`, `denied` or `bad`.
    kind: &'static str,
    message: String,
    /// It may have got there: it is not known whether it was done.
    sent: bool,
}

fn fault(kind: &'static str, message: impl Into<String>) -> Fault {
    Fault { kind, message: message.into(), sent: false }
}

/// A connection that ends with whoever holds it.
struct Wire {
    send: client::SendRequest<Body>,
    task: tokio::task::AbortHandle,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Remote {
    pub fn load(data: &std::path::Path) -> anyhow::Result<Self> {
        let (grants_file, managed_file) = (data.join("managers.json"), data.join("managed.json"));
        let grants = match std::fs::read(&grants_file) {
            // Without it nobody manages this node, but its machines have to be started and shut down.
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                eprintln!("Warning: no other node may manage this one until it is allowed again, because {} is damaged: {e}", grants_file.display());
                BTreeMap::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        // Only a memory: without it the nodes are asked again.
        let managed = std::fs::read(&managed_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Self {
            grants_file,
            grants: RwLock::new(grants),
            changed: watch::channel(()).0,
            managed_file,
            managed: Mutex::new(managed),
            others: Default::default(),
            attend: OnceLock::new(),
        })
    }

    pub fn granted(&self, fingerprint: &str) -> Option<Role> {
        self.grants.read().unwrap().get(fingerprint).copied()
    }

    /// From this moment on, also for what is under way.
    pub fn grant(&self, fingerprint: &str, role: Option<Role>) -> Result<()> {
        let mut grants = self.grants.write().unwrap();
        let mut new = grants.clone();
        match role {
            Some(r) => new.insert(fingerprint.into(), r),
            None => new.remove(fingerprint),
        };
        if new != *grants {
            write_atomic(&self.grants_file, &serde_json::to_vec_pretty(&new)?)?;
            *grants = new;
        }
        drop(grants);
        self.changed.send_replace(());
        Ok(())
    }

    /// No longer paired: pairing again must not bring anything back.
    pub fn forget(&self, fingerprint: &str) -> Result<()> {
        self.grant(fingerprint, None)?;
        self.remember(fingerprint, false);
        self.reconnect(fingerprint);
        Ok(())
    }

    /// Its address may be another one.
    pub fn reconnect(&self, fingerprint: &str) {
        self.others.lock().unwrap().remove(fingerprint);
    }

    fn remember(&self, fingerprint: &str, yes: bool) {
        let mut all = self.managed.lock().unwrap();
        let changed = if yes { all.insert(fingerprint.into()) } else { all.remove(fingerprint) };
        if changed && let Err(e) = serde_json::to_vec(&*all).map_err(Into::into).and_then(|b| write_atomic(&self.managed_file, &b)) {
            eprintln!("Could not save which nodes are managed from here: {e:#}");
        }
    }

    fn other(&self, fingerprint: &str) -> Arc<Other> {
        self.others.lock().unwrap().entry(fingerprint.into()).or_insert_with(|| Arc::new(Other::new())).clone()
    }
}

// ---- Which routes travel ----

/// The rule of a route, chosen as the router does: what is written out wins over a parameter.
fn rule(method: &Method, path: &str) -> Option<(&'static str, &'static Need)> {
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let fits = |p: &str| {
        let p: Vec<&str> = p[1..].split('/').collect();
        (p.len() == parts.len() && p.iter().zip(&parts).all(|(p, x)| p == x || p.starts_with('{') && !x.is_empty())).then(|| p.iter().map(|p| p.starts_with('{')).collect::<Vec<_>>())
    };
    RULES.iter().filter(|(m, ..)| *m == method.as_str()).filter_map(|(_, p, n)| Some((fits(p)?, *p, n))).min_by(|a, b| a.0.cmp(&b.0)).map(|(_, p, n)| (p, n))
}

/// Whether a request is one of those that one node may pass on to another. What it takes is
/// decided by `authorize` at the managed node; this only keeps the rest from travelling.
fn travels(method: &Method, path: &str) -> bool {
    let strange = |s: &str| matches!(s, "." | "..") || s.to_ascii_lowercase().contains("%2e") || s.contains('\\');
    path.len() <= 1024 && !path.split('/').any(strange) && !matches!(rule(method, path), None | Some((_, Need::Session | Need::Users | Need::Person(_) | Need::Here(_))))
}

/// A request for another node, as it is told in the audit log of this one.
pub struct Forward {
    pub node: String,
    pub pattern: &'static str,
    pub params: Vec<(&'static str, String)>,
    /// How the machine is called there, if it is known.
    pub machine: Option<String>,
    /// The one it takes there, if that node has the same table.
    pub role: Role,
}

impl Forward {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str())
    }
}

/// In the answer to what may or may not have been done.
#[derive(Clone)]
pub struct Unsettled;

/// `None` when nothing is going to be sent.
pub fn forward(app: &App, method: &str, path: &str) -> Option<Forward> {
    let (node, rest) = path.strip_prefix("/api").unwrap_or(path).strip_prefix("/at/")?.split_once('/')?;
    let (peer, path, method) = (app.manager.nodes.peer(node).ok()?, format!("/{rest}"), method.parse().ok()?);
    let (pattern, need) = rule(&method, &path).filter(|_| travels(&method, &path))?;
    let plain = |s: &str| url::form_urlencoded::parse(format!("v={}", s.replace('+', "%2B").replace('&', "%26")).as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default();
    let params: Vec<_> = pattern.split('/').zip(path.split('/')).filter_map(|(p, v)| Some((p.strip_prefix('{')?.strip_suffix('}')?, plain(v)))).collect();
    let role = match need {
        Need::Some(r) | Need::Node(r) | Need::Create(r) | Need::Vm(r) | Need::FromVm(r) | Need::Backup(r) => *r,
        _ => Role::Viewer,
    };
    let id = params.iter().find(|(k, _)| *k == "id" && pattern.starts_with("/vms/")).and_then(|(_, v)| v.parse::<u32>().ok());
    let other = app.manager.nodes.remote.other(&peer.fingerprint);
    let known = other.known.lock().unwrap();
    let vms = known.slots[VMS].good.as_ref().and_then(|(_, v)| v.as_array());
    let machine = vms.zip(id).and_then(|(all, id)| all.iter().find(|m| m["id"] == id)?["settings"]["name"].as_str().map(str::to_owned));
    drop(known);
    Some(Forward { node: peer.name, pattern, params, machine, role })
}

// ---- The managed node ----

/// Who makes a request that came from another node. Only `attend` puts it, never a header.
#[derive(Clone)]
pub struct Caller(pub Identity, /** Its node. */ pub String);

/// The lesser of what the origin says and what was granted to it. The name of the node is the one
/// given here when pairing, not one that it chooses.
fn caller(h: &HeaderMap, node: &str, most: Role) -> Option<Identity> {
    let text = |name: &str| h.get(name)?.to_str().ok();
    let user = text(USER).filter(|u| *u == ITSELF || users::check_name(u).is_ok())?;
    let role: Role = serde_json::from_value(json!(text(ROLE)?)).ok()?;
    // The node on its own only looks: what is done has somebody's name.
    let most = if user == ITSELF { Role::Viewer } else { most };
    // Without a session: nothing that is only done at the browser of this node.
    Some(Identity { user: format!("{user}@{node}"), access: Access { role: role.min(most), vms: None }.into(), session: None, token: None })
}

fn refusal(status: StatusCode, message: impl Into<String>) -> Response {
    Error { status, message: message.into() }.into_response()
}

fn role_name(r: Option<Role>) -> &'static str {
    match r {
        None => "none",
        Some(Role::Viewer) => "viewer",
        Some(Role::Operator) => "operator",
        Some(Role::Administrator) => "administrator",
    }
}

/// Lets paired nodes manage this one, as far as it was granted to each.
pub fn open(manager: &Arc<Manager>, app: Router) {
    let m = manager.clone();
    let _ = manager.nodes.remote.attend.set(Arc::new(move |peer, link| Box::pin(attend(m.clone(), app.clone(), peer, link))));
}

async fn attend(manager: Arc<Manager>, app: Router, peer: Peer, link: Link) {
    let remote = &manager.nodes.remote;
    let Ok(_place) = remote.other(&peer.fingerprint).attended.clone().try_acquire_owned() else { return };
    let mut changed = remote.changed.subscribe();
    let mut last = remote.granted(&peer.fingerprint);
    let from = Ends::of(link.0.get_ref().get_ref().0);
    let service = service_fn(|req: hyper::Request<Incoming>| {
        let (manager, app, fingerprint) = (&manager, app.clone(), &peer.fingerprint);
        async move {
            // Looked up each time, so that a change applies at once.
            let peer = manager.nodes.peer(fingerprint).ok();
            let most = peer.as_ref().and_then(|p| manager.nodes.remote.granted(&p.fingerprint));
            let mut res = match peer.zip(most) {
                Some((peer, most)) => answer(app, &peer, from, most, req).await,
                None => refusal(StatusCode::FORBIDDEN, "That node does not let this one manage it"),
            };
            res.headers_mut().insert(GRANTED, HeaderValue::from_static(role_name(most)));
            Ok::<_, Infallible>(res)
        }
    });
    let conn = server::Builder::new().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(75)).serve_connection(TokioIo::new(link.0), service).with_upgrades();
    let less = async {
        while changed.changed().await.is_ok() {
            let now = remote.granted(&peer.fingerprint);
            if now < last {
                return;
            }
            last = now;
        }
    };
    // What was half done, such as an upload, is cut; tasks already started go on.
    tokio::select! {
        _ = conn => {}
        _ = less => {}
    }
}

async fn answer(mut app: Router, node: &Peer, from: Option<Ends>, most: Role, req: hyper::Request<Incoming>) -> Response {
    let Some(who) = caller(req.headers(), &node.name, most) else { return refusal(StatusCode::BAD_REQUEST, "It does not say who asks") };
    let path = req.uri().path().strip_prefix("/api").unwrap_or_default();
    if !travels(req.method(), path) {
        return refusal(StatusCode::NOT_FOUND, "That node does not do this for others. It may be running another version");
    }
    // Nothing else of what arrived goes on.
    let (mut parts, body) = req.into_parts();
    let live = live(&parts.method, parts.uri.path()).then(|| parts.extensions.remove::<OnUpgrade>()).flatten();
    let body = Body::new(body);
    let (empty, rest) = (body.is_end_stream(), Arc::new(tokio::sync::Mutex::new(body.into_data_stream())));
    let read = stream::unfold(rest.clone(), |s| async move {
        let next = s.lock().await.next().await;
        next.map(|c| (c, s))
    }).fuse();
    let mut req = Request::new(if empty { Body::empty() } else { patient(Body::from_stream(read), u64::MAX, IDLE * 2, None) });
    (*req.method_mut(), *req.uri_mut()) = (parts.method, parts.uri);
    if let Some(kind) = parts.headers.get(header::CONTENT_TYPE) {
        req.headers_mut().insert(header::CONTENT_TYPE, kind.clone());
    }
    // It is against other sites in a browser, and here there is none.
    req.headers_mut().insert(CSRF_HEADER, HeaderValue::from_static("1"));
    req.extensions_mut().insert(Caller(who, node.fingerprint.clone()));
    if let Some(on) = live {
        req.extensions_mut().insert(on);
        upgrade_headers(&parts.headers, req.headers_mut());
    }
    if let Some(e) = from {
        req.extensions_mut().insert(ConnectInfo(e.there));
        req.extensions_mut().insert(e);
    }
    let res = app.call(req).await.unwrap_or_else(|e| match e {});
    if !empty && !res.status().is_success() {
        // Hanging up on somebody who is still sending would take the reason with it.
        tokio::spawn(tokio::time::timeout(POLL, async move { while matches!(rest.lock().await.next().await, Some(Ok(_))) {} }));
    }
    res
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// Null for nothing. It has to be written out.
    #[serde(deserialize_with = "Option::deserialize")]
    role: Option<Role>,
}

pub async fn grant(State(app): State<App>, Path(fingerprint): Path<String>, Json(g): Json<Grant>) -> Result<Accepted> {
    let name = app.manager.nodes.peer(&fingerprint)?.name;
    note("name", name.as_str());
    note("role", role_name(g.role));
    app.manager.nodes.remote.grant(&fingerprint, g.role)?;
    let action = match g.role {
        Some(r) => format!("let node {name} manage this one as {}", role_name(Some(r))),
        None => format!("stop node {name} from managing this one"),
    };
    Ok(app.run(&action, None, |_| async { Ok(()) }))
}

// ---- Bodies ----

/// When a body last moved, and whether it has ended.
type Pace = Arc<Mutex<(Instant, u64, bool)>>;

/// Passed on as it comes, without keeping it, up to a size and without long silences. Whoever reads it may ask again after its
/// end, as they can with the body of a browser: `unfold` alone would panic.
fn patient(body: Body, most: u64, silence: Duration, pace: Option<Pace>) -> Body {
    if body.is_end_stream() {
        return Body::empty();
    }
    let next = move |state: Option<(axum::body::BodyDataStream, u64)>| {
        let pace = pace.clone();
        async move {
            let (mut body, seen) = state?;
            let stop = |m: &str| Some((Err(std::io::Error::other(m.to_string())), None));
            match tokio::time::timeout(silence, body.next()).await {
                Err(_) => stop("the other side went silent"),
                Ok(None) => {
                    if let Some(p) = pace {
                        *p.lock().unwrap() = (Instant::now(), seen, true);
                    }
                    None
                }
                Ok(Some(Err(e))) => stop(&e.to_string()),
                Ok(Some(Ok(chunk))) => {
                    let seen = seen + chunk.len() as u64;
                    if seen > most {
                        return stop("the answer is too long");
                    }
                    if let Some(p) = pace {
                        *p.lock().unwrap() = (Instant::now(), seen, false);
                    }
                    Some((Ok::<Bytes, _>(chunk), Some((body, seen))))
                }
            }
        }
    };
    Body::from_stream(stream::unfold(Some((body.into_data_stream(), 0)), next).fuse())
}

/// Without what could disguise it in the page.
fn tidy(s: &str) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    s.chars().map(|c| if odd(c) { ' ' } else { c }).take(1000).collect()
}

// ---- The node where the user is ----

impl Other {
    fn new() -> Self {
        Self { idle: Default::default(), waiting: Arc::new(Semaphore::new(MAX_WAITING)), attended: Arc::new(Semaphore::new(MAX_ATTENDED)), known: Default::default() }
    }

    async fn dial(nodes: &Nodes, peer: &Peer) -> std::result::Result<Wire, Fault> {
        let link = nodes.connect_as(peer, Some(PROTOCOL)).await.map_err(|e| {
            let no_common = e.chain().any(|c| format!("{c:?}").contains("NoApplicationProtocol"));
            if no_common { fault("version", format!("{} manages nodes in a way that this version does not know: update this node", peer.name)) } else { fault("lost", tidy(&format!("{e:#}"))) }
        })?;
        if link.0.get_ref().get_ref().1.alpn_protocol() != Some(PROTOCOL) {
            return Err(fault("version", format!("{} runs a version that cannot be managed from another node: update it", peer.name)));
        }
        let lost = |_: hyper::Error| fault("lost", format!("{}: the connection was lost", peer.name));
        let (send, conn) = client::Builder::new().max_buf_size(64 << 10).handshake(TokioIo::new(link.0)).await.map_err(lost)?;
        Ok(Wire { send, task: tokio::spawn(conn.with_upgrades()).abort_handle() })
    }

    fn spare(&self) -> Option<Wire> {
        let mut idle = self.idle.lock().unwrap();
        idle.retain(|(since, w)| since.elapsed() < KEEP_OPEN && !w.send.is_closed());
        idle.pop().map(|(_, w)| w)
    }

    /// Sends a request and returns the beginning of its answer.
    async fn ask(self: &Arc<Self>, nodes: &Nodes, peer: &Peer, who: (&str, Role), place: Option<OwnedSemaphorePermit>, req: Request) -> std::result::Result<hyper::Response<Incoming>, Fault> {
        let (parts, body) = req.into_parts();
        let pace: Pace = Arc::new(Mutex::new((Instant::now(), 0, body.is_end_stream())));
        // Only what changes nothing and has nothing to send can be asked twice.
        let again = parts.method == Method::GET && body.is_end_stream();
        let mut body = Some(patient(body, u64::MAX, IDLE, Some(pace.clone())));
        let mut spare = self.spare();
        loop {
            let used = spare.is_some();
            let mut wire = match spare.take() {
                Some(w) => w,
                None => Self::dial(nodes, peer).await?,
            };
            let mut req = Request::new(body.take().unwrap_or_default());
            (*req.method_mut(), *req.uri_mut()) = (parts.method.clone(), parts.uri.clone());
            let h = req.headers_mut();
            h.insert(header::HOST, HeaderValue::from_static("oxhive-node"));
            h.insert(USER, HeaderValue::from_str(who.0).map_err(|_| fault("bad", "strange user name"))?);
            h.insert(ROLE, HeaderValue::from_static(role_name(Some(who.1))));
            if let Some(kind) = parts.headers.get(header::CONTENT_TYPE) {
                h.insert(header::CONTENT_TYPE, kind.clone());
            }
            if live(&parts.method, parts.uri.path()) {
                upgrade_headers(&parts.headers, h);
            }
            let quiet = async {
                loop {
                    let (at, sent, over) = *pace.lock().unwrap();
                    let left = (if !over { IDLE } else if sent > 1 << 20 { STORED } else { ANSWER }).saturating_sub(at.elapsed());
                    if left.is_zero() {
                        return;
                    }
                    tokio::time::sleep(left).await;
                }
            };
            let asked = async {
                wire.send.ready().await?;
                wire.send.send_request(req).await
            };
            let answer = tokio::select! {
                r = asked => r.map_err(|_| if used { "the connection was lost".to_string() } else { "it did not accept the connection: is this node paired there too?".to_string() }),
                _ = quiet => Err("it does not answer".into()),
            };
            match answer {
                Ok(res) => {
                    let (this, name) = (self.clone(), GRANTED);
                    let role = res.headers().get(name).and_then(|v| serde_json::from_value(json!(v.to_str().ok()?)).ok());
                    self.known.lock().unwrap().role = role;
                    tokio::spawn(async move {
                        // Ready again when its answer has been read whole; an abandoned one closes it.
                        let ready = wire.send.ready().await.is_ok();
                        drop(place);
                        let mut idle = this.idle.lock().unwrap();
                        if ready && idle.len() < 4 {
                            idle.push((Instant::now(), wire));
                        }
                    });
                    if role.is_none() {
                        return Err(fault("denied", format!("{} does not let this node manage it", peer.name)));
                    }
                    return Ok(res);
                }
                Err(_) if used && again => self.idle.lock().unwrap().clear(),
                Err(e) => return Err(Fault { sent: true, ..fault("lost", format!("{}: {}", peer.name, tidy(&e))) }),
            }
        }
    }
}

impl Remote {
    /// For what this node does on its own in the name of a user, who administers it.
    pub(crate) async fn send(&self, nodes: &Nodes, node: &str, user: &str, req: Request) -> std::result::Result<Response, String> {
        let peer = nodes.peer(node).map_err(|e| e.to_string())?;
        let res = self.other(&peer.fingerprint).ask(nodes, &peer, (user, Role::Administrator), None, req).await.map_err(|f| f.message)?;
        Ok(res.map(Body::new))
    }
}

/// Passes a request on to another node, as whoever makes it.
pub async fn proxy(State(app): State<App>, req: Request) -> Response {
    pass_on(&app, req).await.unwrap_or_else(IntoResponse::into_response)
}

async fn pass_on(app: &App, mut req: Request) -> Result<Response> {
    let (node, rest) = req.uri().path().strip_prefix("/at/").and_then(|p| p.split_once('/')).ok_or_else(|| Error::not_found("Unknown route"))?;
    let peer = app.manager.nodes.peer(node)?;
    let path = format!("/{rest}");
    if !travels(req.method(), &path) {
        return Err(Error { status: StatusCode::FORBIDDEN, message: format!("This can only be done from the web interface of {}", peer.name) });
    }
    let query = req.uri().query().map_or(String::new(), |q| format!("?{q}"));
    let target: PathAndQuery = format!("/api{path}{query}").parse().map_err(|_| Error::bad("Strange address"))?;
    *req.uri_mut() = target.into();
    // The other node does not know this person: the second factor is asked for here.
    if req.method() != Method::GET && crate::setup::PROVED.contains(&path.as_str()) {
        req = crate::setup::prove_here(app, req).await?;
    }
    let (me, changes) = (me(), req.method() != Method::GET);
    let mut near = None;
    if live(req.method(), &path) && req.headers().contains_key(header::UPGRADE) {
        same_site(req.headers())?;
        near = req.extensions_mut().remove::<OnUpgrade>().zip(req.extensions().get::<Visit>().cloned());
    }
    let bad = |message: String| Error { status: StatusCode::BAD_GATEWAY, message };
    let other = app.manager.nodes.remote.other(&peer.fingerprint);
    let place = other.waiting.clone().try_acquire_owned().map_err(|_| bad(format!("{} has too many requests waiting", peer.name)))?;
    // The log of this node says it too, in words of its own.
    let unsettled = |e: Error| {
        note("why", "the answer was lost or not understood");
        let mut res = e.into_response();
        res.extensions_mut().insert(Unsettled);
        res
    };
    let role = me.access.role_everywhere().ok_or_else(|| Error { status: StatusCode::FORBIDDEN, message: "Other nodes only know the built-in roles, over everything".into() })?;
    let res = match other.ask(&app.manager.nodes, &peer, (&me.user, role), Some(place), req).await {
        Ok(r) => r,
        Err(f) if f.sent && changes => return Ok(unsettled(bad(format!("{}. If it had already received this, it may have done it", f.message)))),
        Err(f) => {
            let denied = f.kind == "denied";
            note("why", if denied { "it does not let this node manage it" } else { "it was not reached" });
            return Err(Error { status: if denied { StatusCode::FORBIDDEN } else { StatusCode::BAD_GATEWAY }, message: f.message });
        }
    };
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        let Some((near, visit)) = near else { return Err(bad(format!("{} sent an answer that is not understood", peer.name))) };
        return Ok(tunnel(near, visit, res));
    }
    let unrecorded = res.headers().contains_key(NOT_RECORDED);
    let mut out = relay(&peer.name, &path, changes, res).await.or_else(|(e, done)| if done && changes { Ok(unsettled(e)) } else { Err(e) })?;
    if unrecorded {
        out.headers_mut().insert(NOT_RECORDED, HeaderValue::from_static("1"));
    }
    Ok(out)
}

// ---- What stays open ----

/// The routes that turn into a connection in both directions.
fn live(method: &Method, path: &str) -> bool {
    *method == Method::GET && rule(method, path.strip_prefix("/api").unwrap_or(path)).is_some_and(|(p, _)| matches!(p, "/vms/{id}/console" | "/vms/{id}/serial"))
}

/// Nothing else of what the browser says travels.
fn upgrade_headers(from: &HeaderMap, to: &mut HeaderMap) {
    for name in [header::CONNECTION, header::UPGRADE, header::SEC_WEBSOCKET_KEY, header::SEC_WEBSOCKET_VERSION] {
        if let Some(v) = from.get(&name) {
            to.insert(name, v.clone());
        }
    }
}

/// Carries bytes between the browser and the other node, which checks for itself who may go on.
/// Here, that whoever opened it still has a session.
fn tunnel(near: OnUpgrade, visit: Visit, mut far: hyper::Response<Incoming>) -> Response {
    let mut answer = StatusCode::SWITCHING_PROTOCOLS.into_response();
    let h = answer.headers_mut();
    h.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    if let Some(v) = far.headers().get(header::SEC_WEBSOCKET_ACCEPT) {
        h.insert(header::SEC_WEBSOCKET_ACCEPT, v.clone());
    }
    tokio::spawn(async move {
        let both = async { Some((near.await.ok()?, hyper::upgrade::on(&mut far).await.ok()?)) };
        let Ok(Some((near, far))) = tokio::time::timeout(ANSWER, both).await else { return };
        let (mut near, mut far) = (TokioIo::new(near), TokioIo::new(far));
        let watch = async {
            let mut round = 0u32;
            while (visit.still)() {
                tokio::time::sleep(Duration::from_secs(2)).await;
                round += 1;
                if round.is_multiple_of(15) {
                    visit.seen().await;
                }
            }
        };
        tokio::select! {
            _ = tokio::io::copy_bidirectional_with_sizes(&mut near, &mut far, 4096, 64 << 10) => {}
            _ = watch => {}
        }
        visit.seen().await;
    });
    answer
}

/// The answer of another node, reduced to what the page expects. An error says whether what was
/// asked may have been done.
async fn relay(node: &str, path: &str, changes: bool, res: hyper::Response<Incoming>) -> std::result::Result<Response, (Error, bool)> {
    let (status, not_ours) = (res.status(), || (Error { status: StatusCode::BAD_GATEWAY, message: format!("{node} sent an answer that is not understood") }, true));
    let kind = res.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let (name, size) = (res.headers().get(header::CONTENT_DISPOSITION).cloned(), res.headers().get(header::CONTENT_LENGTH).cloned());
    let body = Body::new(res.into_body());
    if status.is_success() {
        // Only what the interface uses: a page of another node must never run as one of this.
        let kind = match kind.as_deref().map(|k| k.split(';').next().unwrap_or_default().trim()) {
            Some("application/json") => "application/json",
            Some("image/png") => "image/png",
            Some(k @ ("text/csv" | "application/x-ndjson")) if path == "/audit/export" => {
                let (kind, end) = if k == "text/csv" { ("text/csv; charset=utf-8", "csv") } else { ("application/x-ndjson", "jsonl") };
                let name = format!("attachment; filename=\"oxhive-audit-{node}.{end}\"");
                return Ok(([(header::CONTENT_TYPE, kind.to_string()), (header::CONTENT_DISPOSITION, name)], patient(body, MAX_EXPORT, IDLE, None)).into_response());
            }
            // Files of the machines, with whatever name and contents their guests gave them.
            Some("application/octet-stream") if path.starts_with("/backups/") && path.contains("/files/") || path.starts_with("/vms/") && path.ends_with("/export/file") || path.starts_with("/networks/captures/") => {
                let name = name.filter(|n| n.as_bytes().starts_with(b"attachment;")).unwrap_or(HeaderValue::from_static("attachment"));
                let mut out = ([(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream")), (header::CONTENT_DISPOSITION, name)], patient(body, u64::MAX, IDLE, None)).into_response();
                if let Some(size) = size {
                    out.headers_mut().insert(header::CONTENT_LENGTH, size);
                }
                return Ok(out);
            }
            Some("text/csv") if path == "/advice/report" => {
                let name = format!("attachment; filename=\"oxhive-report-{node}.csv\"");
                return Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, name)], patient(body, MAX_ANSWER, IDLE, None)).into_response());
            }
            // The browser never takes it for a page.
            Some("text/plain") if path == "/metrics" => "text/plain; version=0.0.4; charset=utf-8",
            None => return Ok(status.into_response()),
            _ => return Err(not_ours()),
        };
        // The side of the page is made with these, whichever node it is about.
        if let Some((.., clean)) = KINDS[..HEALTH].iter().find(|(name, ..)| !changes && path[1..] == **name) {
            let body = tokio::time::timeout(POLL, axum::body::to_bytes(body, MAX_STATE)).await.ok().and_then(|r| r.ok()).ok_or_else(not_ours)?;
            serde_json::from_slice(&body).ok().and_then(clean).ok_or_else(not_ours)?;
            return Ok((status, [(header::CONTENT_TYPE, kind)], body).into_response());
        }
        return Ok((status, [(header::CONTENT_TYPE, kind)], patient(body, MAX_ANSWER, IDLE, None)).into_response());
    }
    if !status.is_client_error() && !status.is_server_error() {
        return Err(not_ours());
    }
    let text = tokio::time::timeout(POLL, axum::body::to_bytes(body, MAX_ERROR)).await.ok().and_then(|r| r.ok()).unwrap_or_default();
    let message = match serde_json::from_slice::<Value>(&text) {
        Ok(v) if v["error"].is_string() => tidy(v["error"].as_str().unwrap_or_default()),
        _ => tidy(&String::from_utf8_lossy(&text)),
    };
    // A 401 would look like the end of the session here.
    let status = if status == StatusCode::UNAUTHORIZED { StatusCode::BAD_GATEWAY } else { status };
    Err((Error { status, message: if message.trim().is_empty() { format!("{node} refused, without saying why") } else { message } }, false))
}

// ---- The state of all of them ----

type Clean = fn(Value) -> Option<Value>;

/// What is asked of each node, how often, and what makes sense of it. The second one tells whether
/// the node is there.
const KINDS: [(&str, Duration, Clean); 8] = [
    ("node", Duration::from_secs(2), clean_node),
    ("vms", Duration::from_secs(2), clean_vms),
    ("tasks", Duration::from_secs(2), clean_tasks),
    ("alerts", Duration::from_secs(15), Some),
    ("modules", Duration::from_secs(15), Some),
    ("nodes", Duration::from_secs(15), Some),
    ("backups", Duration::from_secs(15), clean_backups),
    ("storage", Duration::from_secs(15), clean_storage),
];
const VMS: usize = 1;
/// The ones that are only good while they are recent.
const HEALTH: usize = 3;

/// What is known now of every paired node. It never waits for them: whatever is old is asked again
/// for the next time, once at a time.
pub async fn fleet(State(app): State<App>) -> Json<Value> {
    let nodes = &app.manager.nodes;
    let list: Vec<Value> = nodes
        .peers()
        .into_iter()
        .map(|peer| {
            let other = nodes.remote.other(&peer.fingerprint);
            if peer.address.is_some() {
                renew(&app.manager, &peer, &other);
            }
            let managed = nodes.remote.managed.lock().unwrap().contains(&peer.fingerprint);
            other.view(&peer, managed)
        })
        .collect();
    Json(json!({ "nodes": list }))
}

fn renew(manager: &Arc<Manager>, peer: &Peer, other: &Arc<Other>) {
    let mut known = other.known.lock().unwrap();
    // One that does not answer is only asked one thing.
    let there = known.slots[VMS].fault.is_none() && known.slots[VMS].good.is_some();
    for (i, (_, every, _)) in KINDS.iter().enumerate() {
        let slot = &mut known.slots[i];
        let every = if slot.fault.is_some() { POLL.max(*every) } else { *every };
        if slot.busy || (!there && i != VMS) || slot.asked.is_some_and(|t| t.elapsed() < every) {
            continue;
        }
        (slot.busy, slot.asked) = (true, Some(Instant::now()));
        let (manager, peer, other) = (manager.clone(), peer.clone(), other.clone());
        tokio::spawn(async move {
            let got = tokio::time::timeout(POLL, other.look(&manager.nodes, &peer, i)).await;
            let got = got.unwrap_or_else(|_| Err(fault("lost", format!("{}: it does not answer", peer.name))));
            let denied = matches!(&got, Err(f) if f.kind == "denied");
            let mut known = other.known.lock().unwrap();
            known.slots[i].busy = false;
            match got {
                Ok(v) => (known.slots[i].good, known.slots[i].fault) = (Some((Instant::now(), v)), None),
                Err(f) => {
                    if denied {
                        // Nor may it be seen any longer.
                        known.slots.iter_mut().for_each(|s| s.good = None);
                    }
                    let at = if denied { VMS } else { i };
                    known.slots[at].fault = Some(f);
                }
            }
            let good = known.slots[i].fault.is_none();
            drop(known);
            // Unless it was unpaired in the meantime.
            if (denied || i == VMS && good) && manager.nodes.peer(&peer.fingerprint).is_ok() {
                manager.nodes.remote.remember(&peer.fingerprint, good && !denied);
            }
        });
    }
}

impl Other {
    async fn look(self: &Arc<Self>, nodes: &Nodes, peer: &Peer, kind: usize) -> std::result::Result<Value, Fault> {
        let (path, _, clean) = KINDS[kind];
        let mut req = Request::new(Body::empty());
        *req.uri_mut() = format!("/api/{path}").parse().map_err(|_| fault("bad", "strange address"))?;
        // Everyone who sees this may at least look at everything here.
        let res = self.ask(nodes, peer, (ITSELF, Role::Viewer), None, req).await?;
        let odd = || fault("bad", format!("{} sent an answer that is not understood. It may be running another version", peer.name));
        if res.status() != StatusCode::OK {
            return Err(odd());
        }
        let body = axum::body::to_bytes(Body::new(res.into_body()), MAX_STATE).await.map_err(|_| odd())?;
        serde_json::from_slice(&body).ok().and_then(clean).ok_or_else(odd)
    }

    fn view(&self, peer: &Peer, managed: bool) -> Value {
        let known = self.known.lock().unwrap();
        let vms = &known.slots[VMS];
        let state = match (&vms.fault, &vms.good, &peer.address) {
            (.., None) => "unknown",
            (Some(f), ..) => f.kind,
            (None, Some(_), _) => "ok",
            (None, None, _) => "waiting",
        };
        let mut v = json!({
            "fingerprint": peer.fingerprint, "name": peer.name, "address": peer.address, "managed": managed,
            "state": state, "message": vms.fault.as_ref().map(|f| &f.message), "role": known.role,
            "age": vms.good.as_ref().map(|(at, _)| at.elapsed().as_secs()),
        });
        for (i, (name, every, _)) in KINDS.iter().enumerate() {
            let fresh = |at: &Instant| i < HEALTH || at.elapsed() < *every * 4;
            v[*name] = known.slots[i].good.as_ref().filter(|(at, _)| fresh(at)).map_or(Value::Null, |(_, v)| v.clone());
        }
        v
    }
}

// What the page takes for granted. Anything else, and the node counts as not understood: it must
// not break the page for the rest.

#[derive(Deserialize)]
#[allow(dead_code)]
struct NodeShape {
    hostname: Option<String>,
    os: Option<String>,
    uptime: u64,
    cores: u32,
    cpu_percent: f32,
    memory_total: u64,
    memory_used: u64,
    version: String,
}

fn clean_node(v: Value) -> Option<Value> {
    let n = NodeShape::deserialize(&v).ok()?;
    (n.version.len() < 64).then_some(v)
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct MachineShape {
    id: u32,
    status: String,
    cpu_percent: f32,
    memory_used: u64,
    started: Option<u64>,
    macs: Vec<String>,
    disks: Vec<DiskShape>,
    settings: SettingsShape,
    backup: Option<ProgressShape>,
    clone: Option<ProgressShape>,
    migration: Option<MoveShape>,
    disk_move: Option<ProgressShape>,
    folder_trouble: Option<Vec<String>>,
    export: Option<ExportShape>,
    problem: Option<String>,
    agent: Option<GuestShape>,
    // Not from an older one.
    numbers: Option<Vec<u32>>,
    changes: Option<Vec<String>>,
    detached: Option<Vec<DetachedShape>>,
    unsettled: Option<UnsettledShape>,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct DetachedShape {
    disk: DiskShape,
    since: u64,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct UnsettledShape {
    leaving: Vec<String>,
    absent: Vec<String>,
    disc_held: bool,
    memory_mib: Option<u64>,
    cores: Option<u32>,
}
/// What the guest says may be anything, but it has to be this.
#[derive(Deserialize)]
#[allow(dead_code)]
struct GuestShape {
    state: String,
    os: Option<String>,
    kernel: Option<String>,
    hostname: Option<String>,
    addresses: Vec<AddressShape>,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct AddressShape {
    card: u32,
    ip: String,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct DiskShape {
    size_gib: u64,
    number: Option<u32>,
    place: Option<PlaceShape>,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct PlaceShape {
    location: String,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct SettingsShape {
    name: String,
    cores: u32,
    memory_mib: u64,
    networks: Vec<CardShape>,
    folders: Option<Vec<FolderShape>>,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct FolderShape {
    name: String,
    write: bool,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct CardShape {
    mode: String,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct ProgressShape {
    done: u64,
    total: u64,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct ExportShape {
    stage: String,
    name: String,
    size: Option<u64>,
    done: u64,
    total: u64,
}
#[derive(Deserialize)]
#[allow(dead_code)]
struct MoveShape {
    stage: String,
    node: String,
    done: u64,
    total: u64,
}

fn clean_vms(v: Value) -> Option<Value> {
    let all = Vec::<MachineShape>::deserialize(&v).ok()?;
    let ids: BTreeSet<u32> = all.iter().map(|m| m.id).collect();
    let good = |m: &MachineShape| is_safe_name(&m.settings.name, 63) && m.settings.memory_mib > 0 && m.status.len() < 32;
    (ids.len() == all.len() && all.iter().all(good)).then_some(v)
}

fn clean_tasks(v: Value) -> Option<Value> {
    let mut all = Vec::<Task>::deserialize(&v).ok()?;
    all.truncate(60);
    for t in &mut all {
        (t.action, t.user) = (tidy(&t.action), tidy(&t.user));
        let text = |s: &mut Option<String>| *s = s.as_deref().map(tidy);
        [&mut t.message, &mut t.about, &mut t.place].into_iter().for_each(text);
        t.progress.iter_mut().for_each(|p| text(&mut p.doing));
        // The page sends it to that node as it comes: only one of the requests that there are.
        let plain = |c: &String| c.bytes().all(|b| b.is_ascii_alphanumeric() || b" /._-%~".contains(&b)) && c.matches(' ').count() == 1 && !c.to_ascii_lowercase().replace("%2e", ".").contains("..") && rule_of(c).is_some_and(|(m, r, _)| r.ends_with("/cancel") || (*m, *r) == ("DELETE", "/downloads/{name}"));
        t.cancel = t.cancel.take().filter(plain);
    }
    serde_json::to_value(all).ok()
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct LocationShape {
    name: Option<String>,
    ready: bool,
    problem: Option<String>,
    warnings: Vec<String>,
}

fn clean_storage(v: Value) -> Option<Value> {
    Vec::<LocationShape>::deserialize(&v).ok().map(|_| v)
}

/// Only the ones with a problem: there may be thousands, and this is for the summary.
fn clean_backups(mut v: Value) -> Option<Value> {
    let wrong = |b: &Value| b["verified"]["damaged"].as_u64().is_some_and(|n| n > 0) || b["copy"]["state"] == "failed" || b["trial"]["outcome"] == "failed";
    v["unreadable"].as_array()?;
    v["items"].as_array_mut()?.retain(wrong);
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine of another node has the same number as one of here, so the interface takes the
    /// address from the machine (`vm.url`, `vm.href`) and the rest from the node (`S.base`).
    #[test]
    fn the_interface_always_says_which_node() {
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/ui")).unwrap() {
            let path = entry.unwrap().path();
            for (n, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
                for wrong in ["`/vms", "\"/vms", "`/api/vms", "`#/vm/", "\"#/vm/", "`/backups/${", "`/isos/${", "`/imports/${", "`/networks", "`/storage", "api(\"/storage", "run(\"/storage", "api(\"/networks", "api(\"/isos", "api(\"/imports", "`/audit", "api(\"/audit", "`/api/audit"] {
                    assert!(!line.contains(wrong), "{}:{}: {wrong}", path.display(), n + 1);
                }
            }
        }
    }

    /// The machines of the node still have to be started and shut down.
    #[test]
    fn a_damaged_list_of_who_manages_lets_nobody() {
        let dir = std::env::temp_dir().join(format!("oxhive-managers-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("managers.json"), r#"{"aa":"administrator""#).unwrap();
        let r = Remote::load(&dir).unwrap();
        assert!(r.granted("aa").is_none());
        r.grant("bb", Some(Role::Viewer)).unwrap();
        assert_eq!(Remote::load(&dir).unwrap().granted("bb"), Some(Role::Viewer));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_what_is_open_to_other_nodes_travels() {
        let get = |p: &str| travels(&Method::GET, p);
        assert!(get("/vms") && get("/vms/100") && get("/vms/100/screen") && get("/backups/copy") && get("/me"));
        assert!(travels(&Method::PUT, "/isos/a.iso") && travels(&Method::DELETE, "/backups/previous"));
        for (method, path, need) in RULES {
            let open = !matches!(need, Need::Session | Need::Users | Need::Person(_) | Need::Here(_));
            assert_eq!(travels(&method.parse().unwrap(), &path.replace(['{', '}', '*'], "")), open, "{method} {path}");
        }
        for bad in ["", "/", "vms", "/vms/", "/vms/100/", "/isos/", "//vms", "/login", "/vms/100/nothing", "/isos/..", "/isos/.", "/isos/%2e%2E", "/isos/a\\b", "/at/x/vms", "/fleet", "/users", "/account/tokens", "/nodes/x", "/backups/key/first"] {
            for m in ["GET", "POST", "PUT", "DELETE"] {
                assert!(!travels(&m.parse().unwrap(), bad), "{m} {bad}");
            }
        }
        assert!(!travels(&Method::PATCH, "/vms/100") && !travels(&Method::HEAD, "/vms"));
        assert!(!get(&format!("/tasks/{}", "1".repeat(2000))));
    }

    #[test]
    fn a_caller_never_gets_more_than_was_granted_nor_another_name() {
        let ask = |user: &str, role: &str, most| {
            let mut h = HeaderMap::new();
            h.insert(USER, HeaderValue::from_bytes(user.as_bytes()).unwrap());
            h.insert(ROLE, HeaderValue::from_str(role).unwrap());
            caller(&h, "pve", most)
        };
        for (said, most, role) in [("administrator", Role::Viewer, Role::Viewer), ("viewer", Role::Administrator, Role::Viewer), ("operator", Role::Operator, Role::Operator)] {
            let who = ask("ana", said, most).unwrap();
            assert_eq!((who.user.as_str(), who.access.role_everywhere().unwrap(), who.session), ("ana@pve", role, None));
        }
        for bad in ["", "Ana", "ana@other", "a b", "ana\u{202e}", &"a".repeat(33)] {
            assert!(ask(bad, "viewer", Role::Viewer).is_none(), "{bad:?}");
        }
        assert!(ask("ana", "root", Role::Viewer).is_none());
        assert!(caller(&HeaderMap::new(), "pve", Role::Viewer).is_none());
    }

    #[test]
    fn strange_states_are_not_understood() {
        let vm = json!({ "id": 100, "status": "running", "cpu_percent": 1.5, "memory_used": 1, "started": 5, "macs": ["a"], "disks": [{ "size_gib": 1 }],
            "settings": { "name": "web", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "user" }], "new": 1 }, "backup": null, "clone": null, "migration": null });
        assert_eq!(clean_vms(json!([vm])).unwrap()[0], vm, "what is new is kept");
        let without = |path: &str, with: Value| {
            let mut v = vm.clone();
            *v.pointer_mut(path).unwrap() = with;
            clean_vms(json!([v]))
        };
        for (path, with) in [("/id", json!("../1")), ("/settings", json!(null)), ("/settings/name", json!("a\u{202e}b")), ("/settings/memory_mib", json!(0)), ("/disks", json!({})), ("/backup", json!(1)), ("/memory_used", json!(null))] {
            assert!(without(path, with).is_none(), "{path}");
        }
        assert!(clean_vms(json!([vm, vm])).is_none() && clean_vms(json!({})).is_none());
        assert_eq!(tidy("a\r\nb\u{202e}c"), "a  b c");
        // How to stop a task goes from the page to that node, so it is one of the requests that stop something.
        let task = |cancel: &str| clean_tasks(json!([{ "id": 1, "action": "move disk 0", "vm": 100, "user": "a", "started": 1, "ended": null, "state": "running", "message": null, "about": "we\nb",
            "progress": { "done": 1, "total": 2, "doing": "a\u{202e}b" }, "cancel": cancel }])).unwrap()[0].clone();
        let t = task("POST /vms/100/move/cancel");
        assert_eq!((&t["about"], &t["progress"]["doing"], &t["cancel"]), (&json!("we b"), &json!("a b"), &json!("POST /vms/100/move/cancel")));
        for bad in ["DELETE /vms/100", "POST /vms/100/power/stop", "POST /vms/../cancel", "GET /tasks", "POST /vms/100/move/cancel?x", "DELETE /downloads/a b", "DELETE /downloads/%2E."] {
            assert!(task(bad)["cancel"].is_null(), "{bad}");
        }
        let old = json!([{ "id": 1, "action": "start", "vm": 100, "user": "a", "started": 1, "ended": 2, "state": "ok", "message": null }]);
        assert_eq!(clean_tasks(old.clone()).unwrap(), old, "an earlier version says no more than this");
        assert!(clean_backups(json!([])).is_none() && clean_backups(json!({ "items": 1, "unreadable": [] })).is_none());
    }
}
