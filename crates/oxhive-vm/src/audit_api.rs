//! Records each request in a single place, and the routes that show the log.

use crate::api::App;
use crate::audit::actions::{self, Action, Class};
use crate::audit::away::Server;
use crate::audit::{self, Actor, Audit, Doing, Draft, Entry, Head, Machine, Outcome, clean, plain, verify};
use crate::auth::{Auth, BUSY, Identity, Login, WRONG_CODE};
use crate::error::{Error, Result};
use crate::join::Joined;
use crate::manager::Manager;
use crate::remote::{Forward, Unsettled};
use crate::users::Company;
use crate::tasks::now;
use crate::users_api::{Proof, me, prove};
use crate::passkeys::At;
use axum::{
    Json, RequestExt,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Query, connect_info::MockConnectInfo, RawPathParams, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::net::{IpAddr, SocketAddr};
use std::ops::ControlFlow;
use std::sync::Arc;

const PAGE: usize = 100;
/// The other computer may be restarted without an alert.
const TOLD_AFTER: u64 = 900;
pub const NOT_RECORDED: &str = "x-oxhive-not-recorded";

impl From<&Identity> for Actor {
    fn from(who: &Identity) -> Self {
        let user = who.user.clone();
        match &who.token {
            // Only `remote` makes these, with the name that was given here to that node.
            _ if who.is_remote() => {
                let (user, node) = user.split_once('@').unwrap_or_default();
                Self::Node { user: user.into(), node: node.into() }
            }
            Some(token) => Self::Token { user, token: token.clone() },
            None => Self::User { user },
        }
    }
}

/// Behind a proxy it is that of the proxy, unless it is on the list of the trusted ones: what the others say about
/// somebody else could come from anybody.
pub fn address(req: &Request) -> Option<IpAddr> {
    let e = req.extensions();
    let from = e.get::<ConnectInfo<SocketAddr>>().map(|c| c.0).or_else(|| e.get::<MockConnectInfo<SocketAddr>>().map(|c| c.0));
    from.map(|a| a.ip().to_canonical())
}

/// A request that has already been let in or refused, by its route.
pub struct Asked<'a> {
    pub app: &'a App,
    pub who: &'a Identity,
    pub method: &'a str,
    pub path: &'a str,
    pub params: &'a RawPathParams,
    pub from: Option<IpAddr>,
    /// What it asks of another node, if it is for one.
    pub forward: Option<Forward>,
}

impl Asked<'_> {
    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    fn action(&self) -> Option<&'static Action> {
        if let Some(f) = &self.forward {
            return actions::find(self.method, f.pattern, f.param("action"));
        }
        actions::find(self.method, self.path, self.param("action"))
    }

    fn draft(&self, action: Option<&Action>) -> Draft {
        let mut d = Draft::new(action.map_or(actions::REFUSED, |a| a.id), self.who.into());
        d.from = self.from.map(|a| a.to_string());
        if let Some((f, a)) = self.forward.as_ref().zip(action) {
            d.action = actions::ASK.into();
            d = d.field("at", f.node.as_str()).field("asked", a.id);
            for (k, v) in &f.params {
                match (k, v.parse::<u32>()) {
                    (&"id", Ok(id)) if f.pattern.starts_with("/vms/{id}") => {
                        d = d.field("machine", id);
                        d = f.machine.iter().fold(d, |d, name| d.field("machine_name", name.as_str()));
                    }
                    _ => d = d.field(k, v.as_str()),
                }
            }
            return d;
        }
        let of_vm = self.path.starts_with("/vms/{id}");
        for (k, v) in self.params {
            match k {
                "id" if of_vm => {
                    d.vm = v.parse().ok().map(|id| {
                        let name = self.app.manager.view(id).ok().map(|v| clean(&v.settings().name));
                        Machine { id, name }
                    })
                }
                // What was typed there is not a route of this node.
                "path" if self.path == actions::ELSEWHERE => {}
                k => d = d.field(k, v),
            }
        }
        if action.is_none() { d.field("route", format!("{} {}", self.method, self.path)) } else { d }
    }

    /// For something that goes on after its answer.
    pub fn watched(&self) -> Option<Draft> {
        self.action().filter(|a| a.class == Class::Watched).map(|a| self.draft(Some(a)))
    }

    /// Another node may say as many names of users as it likes, but it is still one.
    fn origin(&self) -> &str {
        self.who.user.find('@').map_or(&self.who.user, |i| &self.who.user[i..])
    }

    /// Asked for by somebody known who may not do it.
    pub async fn refused(&self, e: &Error) {
        let hidden = e.status == StatusCode::NOT_FOUND && self.method != "GET";
        if (hidden || e.status == StatusCode::FORBIDDEN) && self.app.tasks.audit.allows(&format!("refused {}", self.origin())) {
            let action = self.action().filter(|a| !a.todo.is_empty());
            self.app.tasks.audit.event(self.draft(action), Outcome::Refused).await;
        }
    }

    /// `anyone`: open to whoever has an account, so there is a limit to what it leaves written.
    pub async fn recorded<F>(self, anyone: bool, req: Request, run: impl FnOnce(Request) -> F) -> Response
    where
        F: Future<Output = Response> + Send + 'static,
    {
        let audit = &self.app.tasks.audit;
        let far = self.path == actions::ELSEWHERE;
        let Some(action) = self.action() else {
            if self.method == "GET" {
                return run(req).await;
            }
            if far {
                // Nothing is sent: that node is not known, or this is only done from its own page.
                let res = run(req).await;
                if res.status() == StatusCode::FORBIDDEN {
                    self.refused(&Error { status: res.status(), message: String::new() }).await;
                }
                return res;
            }
            return Error { status: StatusCode::FORBIDDEN, message: "This route is not open to anyone".into() }.into_response();
        };
        // Being strict is up to the node that does it.
        let strict = action.class == Class::Strict && !far;
        // That node will refuse it, as many times as it is asked.
        let anyone = anyone || self.forward.as_ref().is_some_and(|f| self.who.access.role_everywhere().is_none_or(|r| r < f.role));
        match action.class {
            Class::Quiet => return run(req).await,
            Class::Watched => {
                let draft = self.draft(Some(action));
                let res = run(req).await;
                if res.status().is_success() || res.status() == StatusCode::SWITCHING_PROTOCOLS {
                    audit.watched(draft).await;
                }
                return res;
            }
            Class::Normal | Class::Strict => {}
        }
        let mut draft = self.draft(Some(action));
        let req = match keep(req, action, &mut draft).await {
            Ok(r) => r,
            Err(res) => return res,
        };
        crate::traffic::only_known(&self.app.manager, action, far, &mut draft.fields);
        only_nodes(action, &mut draft.fields);
        self.only_there(action, far, &mut draft.fields);
        if let Some(to) = draft.fields.get("node").and_then(Value::as_str).filter(|_| far) {
            let to = self.app.manager.nodes.known(to);
            draft = draft.field("to", to);
        }
        let within = !anyone || audit.allows(&format!("account {}", self.origin()));
        if !within && strict {
            return Error { status: StatusCode::TOO_MANY_REQUESTS, message: "Too many changes; wait a minute".into() }.into_response();
        }
        let (audit, work) = (audit.clone(), run(req));
        // Apart from the connection, from the first record to the last: if the client leaves, it
        // ends all the same.
        let all = tokio::spawn(async move {
            let (actor, from) = (draft.actor.clone(), draft.from.clone());
            let entry = if within { audit.begin(draft, strict).await } else { audit.nothing() };
            let lost = entry.seq.is_none();
            if lost && strict {
                let message = "This cannot be done now, because it could not be recorded in the audit log".into();
                return Error { status: StatusCode::SERVICE_UNAVAILABLE, message }.into_response();
            }
            let doing = Doing::new(actor, from, Some(entry));
            // On its own, so that a panic has a result too.
            let mut res = tokio::spawn(doing.clone().run(work)).await.unwrap_or_else(|_| broken());
            let status = res.status();
            let known = res.extensions().get::<Unsettled>().is_none();
            doing.finish(known.then(|| outcome(status)), status.as_u16()).await;
            if lost {
                res.headers_mut().insert(NOT_RECORDED, HeaderValue::from_static("1"));
            }
            res
        });
        all.await.unwrap_or_else(|_| broken())
    }
}

/// What the versions of before tell of a panic: see `rollout::taken`.
pub(crate) const BROKEN: &str = "Internal failure";

/// Something here failed in a way that nobody expected. Whoever asked may be on the page of another node, and why is only in the log of this one.
fn broken() -> Response {
    let node = sysinfo::System::host_name().unwrap_or_else(|| "this node".into());
    Error { status: StatusCode::INTERNAL_SERVER_ERROR, message: format!("Oxhive failed inside on {node}. The reason is in its log, vm.log: open Logs on that node") }.into_response()
}

pub fn outcome(status: StatusCode) -> Outcome {
    match status {
        StatusCode::FORBIDDEN => Outcome::Refused,
        s if s.is_client_error() || s.is_server_error() => Outcome::Failed,
        _ => Outcome::Ok,
    }
}

impl Asked<'_> {
    /// The same where a place, an image or a user of here is named. Another node writes its own, and here it is not known what it has.
    fn only_there(&self, action: &Action, far: bool, fields: &mut Map<String, Value>) {
        let manager = &self.app.manager;
        for (name, v) in fields.iter_mut() {
            let there = |s: &str| match name.as_str() {
                "location" | "locations" | "disks.*.location" | "grants.*.on.location" => !far && manager.is_location(s),
                "iso" | "settings.iso" => !far && manager.is_iso(s),
                "os" | "settings.os" => crate::systems::find(s).is_some(),
                "person" => self.app.auth.exists(s),
                "name" if action.path.starts_with("/users/{name}") => self.app.auth.exists(s),
                _ => true,
            };
            let not = |v: &Value| v.as_str().is_some_and(|s| !there(s));
            match v {
                Value::Array(l) => l.iter_mut().filter(|v| not(v)).for_each(|v| *v = crate::nodes::NOT_KNOWN.into()),
                v if not(v) => *v = crate::nodes::NOT_KNOWN.into(),
                _ => {}
            }
        }
    }
}

/// Where a node is named, only what can be one stays.
fn only_nodes(action: &Action, fields: &mut Map<String, Value>) {
    let several = action.path.starts_with("/networks/shared") || action.path == "/updates/nodes";
    // In a cluster they are numbers.
    let one = |v: &Value| v.as_str().is_none_or(|s| crate::nodes::is_fingerprint(s) || s.parse::<u16>().is_ok());
    for (name, v) in fields.iter_mut() {
        match (name.as_str(), v) {
            ("node" | "fingerprint", v) if !one(v) => *v = crate::nodes::NOT_KNOWN.into(),
            ("nodes" | "members" | "change.members", Value::Array(l)) if several => l.iter_mut().filter(|v| !one(v)).for_each(|v| *v = crate::nodes::NOT_KNOWN.into()),
            ("nodes" | "members" | "change.members", v) if several && !one(v) => *v = crate::nodes::NOT_KNOWN.into(),
            _ => {}
        }
    }
}

/// Takes from the body only the fields of the catalogue. One that cannot be read leaves none:
/// what is wrong with it is for the route to say, and never for the log, because it may quote it.
async fn keep(req: Request, action: &'static Action, d: &mut Draft) -> std::result::Result<Request, Response> {
    if action.body.is_empty() {
        return Ok(req);
    }
    let (parts, body) = req.with_limited_body().into_parts();
    let bytes = to_bytes(body, usize::MAX).await.map_err(|_| Error { status: StatusCode::PAYLOAD_TOO_LARGE, message: "The request is too large or incomplete".into() }.into_response())?;
    if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
        for f in action.body {
            let (name, only_whether) = f.strip_suffix('?').map_or((*f, false), |n| (n, true));
            let (name, no_text) = name.strip_suffix('#').map_or((name, false), |n| (n, true));
            let (name, words) = name.split_once('=').map_or((name, None), |(n, words)| (n, Some(words)));
            match pick(&v, name) {
                Some(found) if no_text && !no_words(&found) => {}
                Some(found) if words.is_some_and(|w| !w.split('|').any(|w| found == w)) => drop(d.fields.insert(name.into(), crate::nodes::NOT_KNOWN.into())),
                Some(found) if only_whether => drop(d.fields.insert(name.into(), (!found.is_null()).into())),
                // A parameter of the route is what counts, not what the body says.
                Some(found) if !d.fields.contains_key(name) => d.fields.extend(plain(&crate::audit::kinds::only(action, name, found)).map(|v| (name.into(), v))),
                _ => {}
            }
        }
    }
    Ok(Request::from_parts(parts, Body::from(bytes)))
}

/// A number or a yes, or a list of them.
fn no_words(v: &Value) -> bool {
    v.is_number() || v.is_boolean() || v.as_array().is_some_and(|l| l.iter().all(|v| v.is_number() || v.is_boolean()))
}

fn pick(v: &Value, path: &str) -> Option<Value> {
    let (first, rest) = path.split_once('.').map_or((path, None), |(a, b)| (a, Some(b)));
    let found = match (first, rest) {
        ("*", Some(rest)) => return Some(v.as_array()?.iter().map(|v| pick(v, rest).unwrap_or_default()).collect()),
        _ => v.get(first)?,
    };
    rest.map_or_else(|| Some(found.clone()), |r| pick(found, r))
}

const PASSKEY: &str = "with a passkey";

/// The name of whoever does not get in is only kept if it exists.
pub async fn signed_in(app: &App, from: IpAddr, user: &str, with_code: bool, result: &Result<Login>) {
    let audit = &app.tasks.audit;
    let nobody = || Actor::Nobody { claims: app.auth.exists(user).then(|| user.to_string()) };
    let (action, actor, outcome, origin) = match result {
        Ok(Login::Ok(_)) => (actions::LOGIN, Actor::User { user: user.into() }, Outcome::Ok, format!("logins of {user}")),
        Ok(Login::NeedsCode(_)) => ("session.code", nobody(), Outcome::Ok, format!("logins of {user}")),
        Err(_) => (actions::LOGIN, nobody(), Outcome::Failed, "failed logins".into()),
    };
    if !audit.allows(&origin) {
        return;
    }
    let mut d = Draft { from: Some(from.to_canonical().to_string()), ..Draft::new(action, actor) };
    if let Err(e) = result {
        let why = if e.status == StatusCode::TOO_MANY_REQUESTS { "too many attempts" } else if e.message == WRONG_CODE { "wrong code" } else if e.message == BUSY { "too many at once" } else { "wrong user or password" };
        d = d.field("why", why);
    } else if with_code {
        d = d.field("second_factor", true);
    }
    audit.event(d, outcome).await;
}

/// With a passkey alone. Whoever does not get in has said no name.
pub async fn with_passkey(app: &App, from: IpAddr, result: &Result<(String, String)>) {
    let audit = &app.tasks.audit;
    let (actor, outcome, origin) = match result {
        Ok((_, user)) => (Actor::User { user: user.clone() }, Outcome::Ok, format!("logins of {user}")),
        Err(_) => (Actor::Nobody { claims: None }, Outcome::Failed, "failed logins".into()),
    };
    if !audit.allows(&origin) {
        return;
    }
    let mut d = Draft { from: Some(from.to_canonical().to_string()), ..Draft::new(actions::LOGIN, actor) }.field("by", PASSKEY);
    if let Err(e) = result {
        d = d.field("why", if e.status == StatusCode::TOO_MANY_REQUESTS { "too many attempts" } else { "passkey not accepted" });
    }
    audit.event(d, outcome).await;
}

const DIRECTORY: &str = "with the directory";

/// Somebody who gave the password of the directory.
#[derive(Default)]
pub struct Entrance {
    pub user: Option<String>,
    /// Only once the directory has proved it. What was typed is not kept.
    pub who: Option<Company>,
    pub second_factor: bool,
}

/// `end` is whether they are in, or only asked for the code; or why not.
pub async fn by_directory(audit: &Arc<Audit>, from: IpAddr, e: &Entrance, end: std::result::Result<bool, &'static str>) {
    let user = e.user.clone().unwrap_or_default();
    let nobody = || Actor::Nobody { claims: e.user.clone() };
    let (action, actor, outcome, origin) = match end {
        Ok(true) => (actions::LOGIN, Actor::User { user: user.clone() }, Outcome::Ok, format!("logins of {user}")),
        Ok(false) => ("session.code", nobody(), Outcome::Ok, format!("logins of {user}")),
        Err(_) => (actions::LOGIN, nobody(), Outcome::Failed, "failed logins".into()),
    };
    if !audit.allows(&origin) {
        return;
    }
    let mut d = Draft { from: Some(from.to_canonical().to_string()), ..Draft::new(action, actor) }.field("by", DIRECTORY);
    if let Some(who) = &e.who {
        d = company(d, who);
    }
    if e.second_factor {
        d = d.field("second_factor", true);
    }
    if let Err(why) = end {
        d = d.field("why", why);
    }
    audit.event(d, outcome).await;
}

/// Somebody who went to the company provider and came back.
#[derive(Default)]
pub struct Arrival {
    /// Who asked to link their own user, if it was for that.
    pub linking: Option<String>,
    pub user: Option<String>,
    /// Only once the provider has proved it. Even so, its text is of others.
    pub who: Option<Company>,
    pub second_factor: bool,
    /// It has its record already.
    pub recorded: bool,
}

pub enum End {
    In,
    NeedsCode,
    /// One of a few words of ours, never what the provider or the browser say.
    Failed(&'static str),
}

pub fn company(d: Draft, who: &Company) -> Draft {
    d.field("issuer", who.issuer.as_str()).field("subject", who.subject.as_str())
}

pub async fn arrived(audit: &Arc<Audit>, from: IpAddr, a: Arrival, end: End) {
    let user = a.user.unwrap_or_default();
    let (known, nobody) = (|| Actor::User { user: user.clone() }, || Actor::Nobody { claims: Some(user.clone()).filter(|u| !u.is_empty()) });
    let (action, actor, outcome, origin) = match (&end, a.linking) {
        (End::In, _) => (actions::LOGIN, known(), Outcome::Ok, format!("logins of {user}")),
        (End::NeedsCode, _) => (actions::COMPANY_CODE, nobody(), Outcome::Ok, format!("logins of {user}")),
        (End::Failed(_), Some(user)) => (actions::COMPANY_LINK, Actor::User { user }, Outcome::Failed, "failed logins".into()),
        (End::Failed(_), None) => (actions::LOGIN, nobody(), Outcome::Failed, "failed logins".into()),
    };
    if !audit.allows(&origin) {
        return;
    }
    let mut d = Draft { from: Some(from.to_canonical().to_string()), ..Draft::new(action, actor) };
    if action == actions::LOGIN {
        d = d.field("by", "with the company account");
    }
    if let Some(who) = &a.who {
        d = company(d, who);
    }
    if a.second_factor {
        d = d.field("second_factor", true);
    }
    if let End::Failed(why) = end {
        d = d.field("why", why);
    }
    audit.event(d, outcome).await;
}

/// So that each record says how the machine was called.
pub fn know_names(audit: &Audit, manager: &Arc<Manager>) {
    let names = Arc::downgrade(manager);
    audit.know_names(move |id| names.upgrade()?.name_of(id));
}

/// Whoever had access to a machine loses it before its number is free. It is done even without a
/// record: the opposite would give them the next one.
pub fn forget_vm(audit: &Arc<Audit>, auth: &Auth, id: u32) -> Result<()> {
    let (users, rules) = auth.listing(id);
    if users.is_empty() && rules == 0 {
        return auth.forget_vm(id);
    }
    let draft = Draft { vm: Some(audit.machine(id)), ..Draft::new(actions::FORGET, Actor::System) };
    let entry = audit.begin_now(draft.field("users", users).field("rules", rules), true);
    let done = auth.forget_vm(id);
    entry.finish_now(if done.is_ok() { Outcome::Ok } else { Outcome::Failed }, None, None, Map::new());
    done
}

/// The network service took it out of its groups, so that the next one with its number is not let in.
pub fn left_groups(audit: &Arc<Audit>, id: u32, name: Option<String>, groups: Vec<String>) {
    let machine = Machine { id, name: name.map(|n| clean(&n)) };
    let draft = Draft { vm: Some(machine), ..Draft::new(actions::LEFT, Actor::System) };
    audit.begin_now(draft.field("groups", groups), true).finish_now(Outcome::Ok, None, None, Map::new());
}

/// The same in a network between nodes, where the groups have cards.
pub fn cards_left_groups(audit: &Arc<Audit>, network: String, groups: Vec<String>, cards: Vec<String>) {
    let draft = Draft::new(actions::TIDIED, Actor::System).field("name", network).field("cards", cards).field("groups", groups);
    audit.begin_now(draft, true).finish_now(Outcome::Ok, None, None, Map::new());
}

// ---- Routes ----

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Filter {
    user: Option<String>,
    /// Its id, or the start of several, like `vm.`.
    action: Option<String>,
    /// Number or name.
    vm: Option<String>,
    result: Option<String>,
    /// Unix seconds, both included.
    since: Option<u64>,
    until: Option<u64>,
    q: Option<String>,
    /// From the `next` of the previous page.
    before: Option<u64>,
    limit: Option<usize>,
    format: Option<String>,
}

impl Filter {
    fn matches(&self, e: &Entry, text: &str) -> bool {
        let is = |f: &Option<String>, t: &dyn Fn(&str) -> bool| f.as_deref().is_none_or(t);
        let of_vm = |v: &str| {
            let own = e.vm.as_ref().is_some_and(|m| m.id.to_string() == v || m.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(v)));
            own || e.fields.get("new").is_some_and(|n| crate::tasks::numbers(n).iter().any(|n| v.parse() == Ok(*n)))
        };
        let has = |q: &str| {
            let q = q.to_lowercase();
            text.to_lowercase().contains(&q) || e.from.as_deref().is_some_and(|f| f.contains(&q)) || Value::from(e.fields.clone()).to_string().to_lowercase().contains(&q)
        };
        self.before.is_none_or(|b| e.id < b)
            && self.since.is_none_or(|s| e.at >= s)
            && self.until.is_none_or(|u| e.at <= u)
            && is(&self.result, &|r| e.result == r)
            && is(&self.action, &|a| e.action == a || a.ends_with('.') && e.action.starts_with(a))
            && is(&self.user, &|u| e.actor.as_ref().is_some_and(|a| a.user() == Some(u) || matches!(a, Actor::Node { .. }) && a.label() == u))
            && is(&self.vm, &of_vm)
            && is(&self.q, &has)
    }
}

fn shown(e: &Entry, text: String) -> Value {
    let mut v = json!(e);
    v["text"] = text.into();
    v
}

async fn alone<T: Send + 'static>(audit: &Arc<Audit>, f: impl FnOnce(&Audit) -> anyhow::Result<T> + Send + 'static) -> Result<T> {
    let _turn = audit.reading.acquire().await?;
    let audit = audit.clone();
    Ok(tokio::task::spawn_blocking(move || f(&audit)).await??)
}

pub async fn list(State(app): State<App>, Query(f): Query<Filter>) -> Result<Json<Value>> {
    let (first, limit) = (f.before.is_none(), f.limit.unwrap_or(PAGE).clamp(1, 500));
    let mut v = alone(&app.tasks.audit, move |audit| {
        let (mut items, mut next) = (vec![], None);
        audit.read(|e| {
            let text = e.text();
            if f.matches(&e, &text) {
                if items.len() == limit {
                    next = items.last().map(|i: &Value| i["id"].clone());
                    return ControlFlow::Break(());
                }
                items.push(shown(&e, text));
            }
            ControlFlow::Continue(())
        })?;
        Ok(json!({ "items": items, "next": next, "head": audit.head(), "failing": audit.failing() }))
    })
    .await?;
    // The reason is not in the log, only in the tasks that are still remembered.
    for e in v["items"].as_array_mut().into_iter().flatten().filter(|e| e["result"] != "ok") {
        let task = e["task"].as_u64().and_then(|id| app.tasks.get(id)).filter(|t| Some(t.started) >= e["at"].as_u64());
        e["reason"] = json!(task.and_then(|t| t.message));
    }
    if first {
        v["actions"] = actions::all().map(|(id, text)| json!([id, text])).collect();
    }
    Ok(Json(v))
}

pub async fn check(State(app): State<App>) -> Result<Json<Value>> {
    let report = alone(&app.tasks.audit, |audit| verify(&audit.dir, &[audit.head()])).await?;
    Ok(Json(json!({ "sound": report.sound(), "report": report })))
}

/// The last ones of whoever asks, good or bad.
pub async fn sign_ins(State(app): State<App>) -> Result<Json<Value>> {
    let user = me().user.clone();
    let items = alone(&app.tasks.audit, move |audit| {
        let mut items = vec![];
        audit.read(|e| {
            // Whoever had this name before was somebody else.
            if e.action == "user.create" && e.result == "ok" && e.fields.get("name").is_some_and(|n| *n == user) {
                return ControlFlow::Break(());
            }
            if e.action.starts_with("session.") && e.action != "session.logout" && e.actor.as_ref().and_then(Actor::user) == Some(&user) {
                items.push(json!({ "id": e.id, "at": e.at, "from": e.from, "action": e.action, "result": e.result, "why": e.fields.get("why"), "passkey": e.fields.get("by").is_some_and(|b| b == PASSKEY), "directory": e.fields.get("by").is_some_and(|b| b == DIRECTORY), "company": e.fields.get("by").is_some_and(|b| b != PASSKEY && b != DIRECTORY) || e.action == actions::COMPANY_CODE, "second_factor": e.fields.contains_key("second_factor") }));
            }
            if items.len() < 20 { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
        })?;
        Ok(items)
    })
    .await?;
    Ok(Json(items.into()))
}

/// How far back it is looked for who changed something.
const LOOKED: usize = 50_000;
/// They may leave a machine with other settings without saying which.
const WHOLE: &[&str] = &["snapshot.restore", "vm.restored_back", "vm.connect", "backup.put_back", "vm.delete", "container.snapshot_restore", "container.delete"];

/// What was changed by two people.
#[derive(Clone, Copy)]
pub enum Of<'a> {
    Machine(u32),
    Container(u32),
    Rule(&'a str),
}

/// The answer when both changed the same: nothing is saved, and all that is needed to decide goes in it.
pub async fn clashes(app: &App, of: Of<'_>, joined: &Joined, now: impl Serialize, all: impl Serialize) -> Option<(StatusCode, Json<Value>)> {
    let why = joined.why_not()?;
    let clashes = with_who(app, of, &joined.clashes, |c| (c.field, &c.of, &c.theirs)).await;
    Some((StatusCode::CONFLICT, Json(json!({ "error": why, "clashes": clashes, "theirs": theirs(app, of, joined).await, "now": now, "joined": all }))))
}

/// What others changed and stays.
pub async fn theirs(app: &App, of: Of<'_>, joined: &Joined) -> Vec<Value> {
    with_who(app, of, &joined.theirs, |t| (t.field, &t.of, &t.now)).await
}

/// Each change of a machine, with who made it and when, if whoever asks may know: the audit log is not for everybody, but
/// everybody may know what they did. When the log does not say it for sure, nothing is said.
async fn with_who<T: Serialize>(app: &App, of: Of<'_>, all: &[T], about: impl Fn(&T) -> (&'static str, &Value, &Value)) -> Vec<Value> {
    let mut left: Vec<_> = all.iter().enumerate().map(|(i, x)| { let (field, of, now) = about(x); (i, field, crate::join::mark(field, of), now.clone()) }).collect();
    let mut out: Vec<Value> = all.iter().map(|x| json!(x)).collect();
    if left.is_empty() {
        return out;
    }
    let me = crate::users_api::me();
    let every = me.access.may(crate::access::Permission::AuditView, crate::access::What::Node);
    let who = me.user.clone();
    let mine = move |a: &Actor| match a {
        Actor::User { user } | Actor::Token { user, .. } => *user == who,
        Actor::Node { .. } => a.label() == who,
        _ => false,
    };
    // Containers and rules are written there with what their route calls them.
    let (vm, named) = match of {
        Of::Machine(id) => (Some(id), None),
        Of::Container(id) => (Some(id), Some(("container.", "id", id.to_string()))),
        Of::Rule(id) => (None, Some(("rule.", "rule", id.to_string()))),
    };
    let found = alone(&app.tasks.audit, move |audit| {
        let (mut found, mut count, mut this) = (vec![], 0, false);
        audit.read(|e| {
            count += 1;
            let other = e.fields.get("new").is_some_and(|n| vm.is_some_and(|vm| crate::tasks::numbers(n).contains(&vm)));
            let own = match &named {
                Some((kind, key, id)) => e.action.starts_with(*kind) && e.fields.get(*key).and_then(Value::as_str) == Some(id.as_str()),
                None => e.vm.as_ref().is_some_and(|m| Some(m.id) == vm) || e.action == "backup.put_back",
            };
            if count > LOOKED || left.is_empty() || other || own && e.result != "refused" && WHOLE.contains(&e.action.as_str()) {
                return ControlFlow::Break(());
            }
            if !own || e.result == "refused" {
                return ControlFlow::Continue(());
            }
            // What it changes is only written at its end. The first one of whoever asks is this same request.
            if e.result == "running" {
                let first = !this && e.actor.as_ref().is_some_and(&mine);
                this = true;
                return if first { ControlFlow::Continue(()) } else { ControlFlow::Break(()) };
            }
            let did = |field: &str, mark: &str| match e.action.as_str() {
                "vm.disc" => field == "iso",
                "vm.security" => ["secure_boot", "tpm"].contains(&field),
                _ => e.fields.get("changed").and_then(Value::as_array).is_some_and(|l| l.iter().any(|x| x == mark)),
            };
            left.retain(|(i, field, mark, now)| {
                if !did(field, mark) {
                    return true;
                }
                // What it wrote has to be what is there. If not, something else changed it later. Of these the log does not keep the value.
                let same = e.fields.get(*field).is_none_or(|v| ["tags", "networks", "autostart", "note"].contains(field) || v == now);
                if let Some(actor) = e.actor.as_ref().filter(|_| same) {
                    found.push((*i, actor.label(), mine(actor), e.ended.unwrap_or(e.at)));
                }
                false
            });
            ControlFlow::Continue(())
        })?;
        Ok(found)
    }).await;
    for (i, by, yours, at) in found.unwrap_or_default().into_iter().filter(|f| every || f.2) {
        out[i]["by"] = by.into();
        out[i]["yours"] = yours.into();
        out[i]["at"] = at.into();
    }
    out
}

pub(crate) fn utc(at: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(at as i64).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", t.year(), t.month() as u8, t.day(), t.hour(), t.minute(), t.second())
}

/// A spreadsheet takes for a formula what starts like one, even between quotes.
fn cell(s: &str) -> String {
    let formula = s.trim_start().starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']) || s.starts_with(['\t', '\r', '\n']);
    format!("\"{}{}\"", if formula { "'" } else { "" }, s.replace('"', "\"\""))
}

const COLUMNS: &str = "id,time,ended,who,kind,address,action,machine,machine_name,result,code,description,details\r\n";

fn csv(e: &Entry, text: &str) -> String {
    let actor = json!(e.actor);
    let cells = [
        e.id.to_string(), utc(e.at), e.ended.map(utc).unwrap_or_default(), e.actor.as_ref().map(Actor::label).unwrap_or_default(),
        actor["kind"].as_str().unwrap_or_default().into(), e.from.clone().unwrap_or_default(), e.action.clone(),
        e.vm.as_ref().map(|m| m.id.to_string()).unwrap_or_default(), e.vm.as_ref().and_then(|m| m.name.clone()).unwrap_or_default(),
        e.result.into(), e.code.map(|c| c.to_string()).unwrap_or_default(), text.into(),
        if e.fields.is_empty() { String::new() } else { Value::from(e.fields.clone()).to_string() },
    ];
    cells.map(|c| cell(&c)).join(",") + "\r\n"
}

pub async fn export(State(app): State<App>, Query(f): Query<Filter>) -> Result<Response> {
    let (mime, name, as_csv) = match f.format.as_deref() {
        Some("csv") => ("text/csv; charset=utf-8", "attachment; filename=\"oxhive-audit.csv\"", true),
        Some("jsonl") | None => ("application/x-ndjson", "attachment; filename=\"oxhive-audit.jsonl\"", false),
        _ => return Err(Error::bad("The format is csv or jsonl")),
    };
    let audit = app.tasks.audit.clone();
    let turn = audit.exporting.clone().try_acquire_owned().map_err(|_| Error::conflict("Another export is still under way"))?;
    let (tx, rx) = tokio::sync::mpsc::channel::<std::result::Result<Vec<u8>, std::io::Error>>(4);
    tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let mut part = if as_csv { COLUMNS.as_bytes().to_vec() } else { vec![] };
        let done = audit.read(|e| {
            let text = e.text();
            if f.matches(&e, &text) {
                part.extend(if as_csv { csv(&e, &text) } else { format!("{}\n", shown(&e, text)) }.into_bytes());
            }
            // It stops when nobody reads the other end.
            if part.len() > 64 << 10 && tx.blocking_send(Ok(std::mem::take(&mut part))).is_err() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
        let _ = tx.blocking_send(done.map(|()| part).map_err(std::io::Error::other));
    });
    let body = Body::from_stream(stream::unfold(rx, async |mut rx| rx.recv().await.map(|part| (part, rx))).fuse());
    Ok(([(header::CONTENT_TYPE, mime), (header::CONTENT_DISPOSITION, name)], body).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAway {
    host: String,
    port: Option<u16>,
    /// Without it, the one that there is stays. Empty for the authorities that everybody knows.
    ca: Option<String>,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlyProof {
    #[serde(default)]
    proof: Proof,
}

/// Where the log is sent, and whether it arrives.
pub async fn away(State(app): State<App>) -> Json<Value> {
    Json(app.tasks.audit.away_view())
}

/// Whoever finds a session open does not stop it.
pub async fn send_away(State(app): State<App>, At(at): At, Json(b): Json<NewAway>) -> Result<StatusCode> {
    prove(&app, b.proof, at).await?;
    let audit = &app.tasks.audit;
    let ca = b.ca.map(|c| c.trim().to_string()).or_else(|| audit.away_server().map(|s| s.ca)).unwrap_or_default();
    let server = Server { host: b.host.trim().to_ascii_lowercase(), port: b.port.unwrap_or(audit::away::PORT), ca };
    server.check().map_err(|e| Error::bad(format!("{e:#}")))?;
    audit.send_to(Some(server)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn keep_here(State(app): State<App>, At(at): At, Json(b): Json<OnlyProof>) -> Result<StatusCode> {
    prove(&app, b.proof, at).await?;
    app.tasks.audit.send_to(None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// For `oxhive-watch`: enough of the hash to notice later that the log was rewritten, as a number
/// because that is all a metric can be.
pub fn feed(audit: &Audit) -> Value {
    let Head { seq, hash } = audit.head();
    json!({ "records": seq, "check": hash.get(..12).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0), "failing": audit.failing().is_some(), "away": audit.away.since().filter(|s| now().saturating_sub(*s) >= TOLD_AFTER) })
}

// ---- From the command line ----

fn operator() -> Actor {
    let name = ["SUDO_USER", "USER", "USERNAME"].iter().find_map(|v| std::env::var(v).ok()).filter(|n| !n.is_empty());
    Actor::Command { user: clean(&name.unwrap_or_else(|| "unknown".into())) }
}

/// With the server stopped. What cannot be recorded is not done.
pub fn from_command<T>(audit: &Arc<Audit>, action: &str, fields: &[(&str, Value)], work: impl FnOnce() -> Result<T>) -> Result<T> {
    let draft = fields.iter().fold(Draft::new(action, operator()), |d, (k, v)| d.field(k, v.clone()));
    audit.limit(audit::Limits::NONE);
    let entry = audit.begin_now(draft, true);
    if entry.seq.is_none() {
        return Err(Error::conflict(format!("It could not be recorded in the audit log, so nothing was changed: {}", audit.failing().unwrap_or_default())));
    }
    let done = work();
    entry.finish_now(if done.is_ok() { Outcome::Ok } else { Outcome::Failed }, None, None, Map::new());
    audit.close();
    done
}

/// `812` and its hash, or just the start of it: `812:3fa9c1d2e4b5`.
pub fn parse_head(s: &str) -> std::result::Result<Head, String> {
    let (seq, hash) = s.split_once(':').ok_or("it is NUMBER:HASH")?;
    let hash = hash.to_ascii_lowercase();
    if !(12..=64).contains(&hash.len()) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the hash has between 12 and 64 hexadecimal digits".into());
    }
    Ok(Head { seq: seq.parse().map_err(|_| "the number of the record is not valid")?, hash })
}

/// Prints the result and says whether all is well. `received` is a file of a log server, in the place of the log of this node.
pub fn verify_command(dir: &std::path::Path, known: Option<Head>, received: Option<&std::path::Path>) -> anyhow::Result<bool> {
    let r = match received {
        Some(file) => audit::received(file, known.as_slice())?,
        None => audit::verify(dir, known.as_slice())?,
    };
    let head = r.head.clone().unwrap_or_default();
    println!("{} records in {} files, from {} to {}", r.records, r.files, r.first.unwrap_or(0), head.seq);
    if let Some(since) = r.since {
        println!("Since {}{}", utc(since), if r.pruned { "; the ones before were deleted to make room" } else { "" });
    }
    if r.torn > 0 || r.unfinished {
        println!("{} lines cut by a crash", r.torn + u64::from(r.unfinished));
    }
    for p in &r.problems {
        println!("PROBLEM: {p}");
    }
    println!("{}", if r.sound() { "The chain is whole" } else { "THE LOG WAS CHANGED OR DAMAGED" });
    println!("Last record: {}:{}", head.seq, head.hash);
    Ok(r.sound())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failure_inside_says_which_node_and_where_to_look() {
        let gone = tokio::spawn(async { panic!("on purpose") }).await.unwrap_or_else(|_| broken());
        let status = gone.status();
        let said = String::from_utf8(to_bytes(gone.into_body(), 4096).await.unwrap().to_vec()).unwrap();
        let node = sysinfo::System::host_name().unwrap();
        assert!(status == 500 && said.contains(&node) && said.contains("vm.log"), "{said}");
    }
}
