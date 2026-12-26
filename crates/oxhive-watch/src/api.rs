//! HTTP API and the tasks behind it. Everything except `/healthz` needs a token, also on
//! loopback: the names and states of the machines are not for every user of the node.

use crate::added::{Added, Store};
use crate::engine::Engine;
use crate::metrics;
use crate::notify::Sender;
use crate::source::{Observation, Sources};
use crate::{INTERVAL, now, random_hex, write_private};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::task::AbortHandle;

/// Beyond this, the last look no longer counts as data.
const FRESH: Duration = Duration::from_secs(4 * INTERVAL);

pub struct Watch {
    engine: Mutex<Engine>,
    last: Mutex<Option<(Instant, Observation)>>,
    started: Instant,
    file: PathBuf,
    /// What is on disk, so as not to write the same again.
    saved: tokio::sync::Mutex<Vec<u8>>,
    added: tokio::sync::Mutex<Store>,
    /// Who delivers to each destination.
    couriers: Mutex<BTreeMap<String, AbortHandle>>,
}

impl Watch {
    /// Takes up where the previous process left off.
    pub fn open(mut engine: Engine, file: PathBuf) -> Arc<Self> {
        let (added, good, notes) = Store::open(file.with_file_name("destinations.json"), &engine.destinations());
        notes.iter().for_each(|n| eprintln!("Warning: {n}"));
        engine.notes.extend(notes);
        // Before what was waiting for them is read.
        good.into_iter().for_each(|d| engine.add(d));
        let saved = std::fs::read(&file).unwrap_or_default();
        if !saved.is_empty() && let Err(e) = engine.restore(&saved) {
            let aside = file.with_extension(format!("damaged-{}", now()));
            let kept = std::fs::rename(&file, &aside).is_ok();
            let note = format!("The record of previous alerts was damaged ({e}); it starts again{}.", if kept { " and the old one was set aside" } else { "" });
            eprintln!("Warning: {note}");
            engine.notes.push(note);
        }
        Arc::new(Self { engine: Mutex::new(engine), last: Mutex::new(None), started: Instant::now(), file, saved: tokio::sync::Mutex::new(saved), added: tokio::sync::Mutex::new(added), couriers: Mutex::default() })
    }

    pub fn engine(&self) -> std::sync::MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A full drive is precisely when alerts matter: without the file, it goes on in memory.
    pub async fn save(&self) {
        let mut saved = self.saved.lock().await;
        let bytes = self.engine().save();
        if *saved == bytes {
            return;
        }
        let file = self.file.clone();
        let (result, bytes) = tokio::task::spawn_blocking(move || (write_private(&file, &bytes), bytes)).await.expect("writing does not panic");
        const NOTE: &str = "The alerts cannot be saved to disk";
        let mut e = self.engine();
        let noted = e.notes.iter().any(|n| n.starts_with(NOTE));
        match result {
            Ok(()) => {
                *saved = bytes;
                e.notes.retain(|n| !n.starts_with(NOTE));
            }
            Err(err) if !noted => {
                eprintln!("Warning: {NOTE}: {err:#}");
                e.notes.push(format!("{NOTE}, so a restart would forget them: {err:#}"));
            }
            Err(_) => {}
        }
    }

    pub async fn observed(&self, obs: Observation) {
        self.engine().tick(&obs);
        *self.last.lock().unwrap() = Some((Instant::now(), obs));
        self.save().await;
    }

    pub async fn run(self: Arc<Self>, sources: Sources) {
        let mut every = tokio::time::interval(Duration::from_secs(INTERVAL));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            self.observed(sources.observe().await).await;
        }
    }

    pub fn attend(self: &Arc<Self>, name: &str, sender: Sender) {
        let task = tokio::spawn(self.clone().deliver(name.into(), sender)).abort_handle();
        self.couriers.lock().unwrap_or_else(|e| e.into_inner()).insert(name.into(), task);
    }

    /// Those added from the page. One that fails is told, and does not stop the rest.
    pub fn attend_added(self: &Arc<Self>) {
        let all = self.engine().added();
        for d in all {
            match d.sender() {
                Ok(s) => self.attend(d.name(), s),
                Err(e) => self.engine().notes.push(format!("Nobody is told at the destination {}, added from the page: {e:#}", d.name())),
            }
        }
    }

    /// Returns its name and what is shown of where it goes.
    pub async fn add(self: &Arc<Self>, mut new: Added) -> Result<(String, String), String> {
        new.check()?;
        new.reach().await?;
        let d = new.check()?;
        let sender = d.sender().map_err(|_| "That destination cannot be used: check its server")?;
        let (name, target) = (d.name().to_owned(), d.target());
        let mut store = self.added.lock().await;
        if store.has(&name) || self.engine().destinations().contains(&name) {
            return Err(format!("There is already a destination called {name}"));
        }
        store.add(&new).await?;
        self.engine().add(d);
        self.attend(&name, sender);
        Ok((name, target))
    }

    /// `None` if there is none.
    pub async fn remove(&self, name: &str) -> Option<Result<(), String>> {
        let mut store = self.added.lock().await;
        if !self.engine().added().iter().any(|d| d.name() == name) {
            let file = self.engine().destinations().iter().any(|d| d == name);
            return file.then(|| Err("That destination is written in the file of the node, and it is changed there".into()));
        }
        if let Err(e) = store.remove(name).await {
            return Some(Err(e));
        }
        if let Some(t) = self.couriers.lock().unwrap_or_else(|e| e.into_inner()).remove(name) {
            t.abort();
        }
        self.engine().remove(name);
        Some(Ok(()))
    }

    /// One per destination: a slow one does not hold up the others.
    pub async fn deliver(self: Arc<Self>, name: String, sender: Sender) {
        loop {
            let due = self.engine().next(&name, now());
            let Some(item) = due else {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            };
            let result = sender.send(&item.message, now()).await;
            if let Err(f) = &result {
                eprintln!("Warning: could not notify {name}: {}", f.text);
            }
            let noise = random_hex(1).ok().and_then(|h| u8::from_str_radix(&h, 16).ok()).unwrap_or(0);
            self.engine().delivered(&name, &item.message.id, result, now(), f64::from(noise) / 255.0);
            self.save().await;
        }
    }

    fn fresh(&self) -> Option<Observation> {
        self.last.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < FRESH).map(|(_, o)| o.clone())
    }

    /// If it stops looking, the supervisor must restart it.
    fn healthy(&self) -> bool {
        self.last.lock().unwrap().as_ref().map_or(self.started, |l| l.0).elapsed() < Duration::from_secs(120)
    }
}

type App = State<Arc<Watch>>;

async fn require_token(State(token): State<Arc<str>>, r: Request, next: Next) -> Response {
    let given = r.headers().get(header::AUTHORIZATION).and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
    if token.is_empty() || !given.is_some_and(|g| bool::from(g.ct_eq(token.as_bytes()))) {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], "missing or wrong token\n").into_response();
    }
    next.run(r).await
}

/// Only the metrics, with a token that is good for nothing else: the one other machines get.
pub fn metrics_router(watch: Arc<Watch>, token: &str) -> Router {
    Router::new()
        .route("/metrics", get(async |State(w): App| {
            let obs = w.fresh();
            ([(header::CONTENT_TYPE, metrics::CONTENT_TYPE)], metrics::render(&w.engine(), obs.as_ref(), now()))
        }))
        .route_layer(from_fn_with_state(Arc::<str>::from(token), require_token))
        .with_state(watch)
}

/// What other modules of the node want to be told, with a token that is good for nothing else.
pub fn notices_router(watch: Arc<Watch>, token: &str) -> Router {
    Router::new()
        .route("/v1/notices", post(async |State(w): App, Json(n): Json<Notice>| {
            let r = w.engine().notice(None, &n.title, &n.text, now());
            done(&w, r).await
        }))
        // Another route and not a field: a version that ignored the field would tell everybody.
        .route("/v1/notices/{destination}", post(async |State(w): App, Path(to): Path<String>, Json(n): Json<Notice>| {
            if !w.engine().destinations().contains(&to) {
                return refuse(StatusCode::NOT_FOUND, NO_SUCH.into());
            }
            let r = w.engine().notice(Some(&to), &n.title, &n.text, now());
            done(&w, r).await
        }))
        .route_layer(from_fn_with_state(Arc::<str>::from(token), require_token))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(watch)
}

#[derive(Deserialize)]
struct Notice {
    title: String,
    text: String,
}

pub fn router(watch: Arc<Watch>, token: &str, metrics_token: &str) -> Router {
    let private = Router::new()
        .route("/v1/alerts", get(alerts))
        .route("/v1/alerts/{key}/accept", post(accept))
        .route("/v1/silences", post(silence))
        .route("/v1/silences/{id}", delete(unsilence))
        .route("/v1/destinations", post(add))
        .route("/v1/destinations/{name}", delete(remove))
        .route("/v1/destinations/{name}/test", post(test))
        .route_layer(from_fn_with_state(Arc::<str>::from(token), require_token))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(watch.clone());
    let health = Router::new()
        .route("/healthz", get(async |State(w): App| if w.healthy() { (StatusCode::OK, "ok") } else { (StatusCode::SERVICE_UNAVAILABLE, "not looking") }))
        .with_state(watch.clone());
    health.merge(private).merge(metrics_router(watch, metrics_token))
}

fn refuse(status: StatusCode, message: String) -> Response {
    (status, Json(json!({ "message": message }))).into_response()
}

async fn alerts(State(w): App) -> Json<Value> {
    let last = w.last.lock().unwrap().as_ref().map(|(t, o)| (t.elapsed() < FRESH, o.clone()));
    let checked = last.as_ref().map(|(_, o)| o.at);
    let sources = last.as_ref().map(|(_, o)| o.sources()).unwrap_or_default();
    let backups = last.as_ref().and_then(|(_, o)| o.vm.ok()?.backups.as_ref().map(|b| b.every_hours.is_some()));
    let mut v = w.engine().view(checked, &sources, backups, now());
    // Whoever shows this must not have to compare clocks.
    v["fresh"] = last.is_some_and(|l| l.0).into();
    Json(v)
}

async fn accept(State(w): App, Path(key): Path<String>) -> Response {
    let r = w.engine().accept(&key, now());
    done(&w, r).await
}

#[derive(Deserialize)]
struct NewSilence {
    target: String,
    minutes: u64,
    #[serde(default)]
    reason: String,
}

async fn silence(State(w): App, Json(s): Json<NewSilence>) -> Response {
    let r = w.engine().silence(&s.target, s.minutes, &s.reason, now()).map(drop);
    done(&w, r).await
}

async fn unsilence(State(w): App, Path(id): Path<u64>) -> Response {
    let r = w.engine().unsilence(id).then_some(()).ok_or_else(|| "That silence no longer exists".into());
    done(&w, r).await
}

async fn test(State(w): App, Path(name): Path<String>) -> Response {
    let r = w.engine().test(&name, now());
    done(&w, r).await
}

const NO_SUCH: &str = "There is no such destination";

async fn add(State(w): App, Json(v): Json<Value>) -> Response {
    let new = match Added::read(&v) {
        Ok(n) => n,
        Err(m) => return refuse(StatusCode::BAD_REQUEST, m),
    };
    // By itself, so that whoever stops waiting does not leave it half done.
    match tokio::spawn(async move { w.add(new).await }).await {
        Ok(Ok((name, target))) => Json(json!({ "name": name, "target": target })).into_response(),
        Ok(Err(m)) => refuse(StatusCode::BAD_REQUEST, m),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "The destination could not be added".into()),
    }
}

async fn remove(State(w): App, Path(name): Path<String>) -> Response {
    let gone = tokio::spawn(async move {
        let r = w.remove(&name).await;
        w.save().await;
        r
    });
    match gone.await {
        Ok(Some(Ok(()))) => StatusCode::NO_CONTENT.into_response(),
        Ok(Some(Err(m))) => refuse(StatusCode::CONFLICT, m),
        Ok(None) => refuse(StatusCode::NOT_FOUND, NO_SUCH.into()),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "The destination could not be removed".into()),
    }
}

async fn done(w: &Watch, r: Result<(), String>) -> Response {
    match r {
        Ok(()) => {
            w.save().await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(m) => refuse(StatusCode::BAD_REQUEST, m),
    }
}
