//! One browser that looks at a machine, over a WebSocket.
//!
//! From the browser, in binary and little endian: `1, key, down`; `2, buttons, x: u16, y: u16`
//! (from 0 to 65535 on each side); `3, buttons, dx: i16, dy: i16`; `4, number: u32` when a picture
//! is drawn; `5` to release everything;
//! `6, …` a piece of a file, of 64 KiB at most; `7, how many, (finger, x: u16, y: u16)…` all the fingers on
//! the screen of an Android. To the browser: `1` a picture (see `encode`), `2, x, y, w,
//! h: u16, RGBA` the shape of the pointer, `3` when the guest has not said any, and `7` a piece of
//! sound (see `sound`). The rest is JSON.

use super::encode::{Encoder, STILL};
use super::flow::Flow;
use super::{News, Place, Taken};
use crate::api::App;
use crate::audit::{Audit, Draft, Outcome};
use crate::error::{Error, Result};
use crate::users_api::me;
use axum::{
    Extension,
    extract::{Path, State, WebSocketUpgrade, ws::{CloseFrame, Message, WebSocket}},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// How often it is checked that whoever looks still may, and that somebody is there.
const CHECK: Duration = Duration::from_secs(2);
const SILENCE: Duration = Duration::from_secs(45);
pub const PING: Duration = Duration::from_secs(15);
/// What is told when it is not heard any more. It may be there again, as a laptop that slept.
pub const SILENT: &str = "This browser stopped answering, so the connection was closed";
/// With room for a text of the clipboard, which JSON may make longer.
const MAX_MESSAGE: usize = 3 << 20;
/// In the whole node.
const MAX_OPEN: usize = 100;
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// The permission with which a long visit began: it is asked again while it lasts.
#[derive(Clone)]
pub struct Visit {
    pub audit: Arc<Audit>,
    pub draft: Draft,
    pub still: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Visit {
    /// One record for all the time that it lasts.
    pub async fn seen(&self) {
        self.audit.watched(self.draft.clone()).await;
    }

    async fn used(&self) {
        self.audit.watched(Draft { action: "console.input".into(), ..self.draft.clone() }).await;
    }

    async fn did(&self, action: &str, fields: &[(&str, serde_json::Value)]) {
        let d = Draft { action: action.into(), ..self.draft.clone() };
        let d = fields.iter().fold(d, |d, (k, v)| d.field(k, v.clone()));
        self.audit.event(d, Outcome::Ok).await;
    }
}

/// Browsers let any page open a WebSocket to anywhere, with the cookies of there, and only say who
/// opens it. Whoever has a token is not a browser.
pub fn same_site(h: &HeaderMap) -> Result<()> {
    let text = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok());
    let own = match (text(header::ORIGIN), text(header::HOST)) {
        (None, _) => crate::users_api::bearer(h).is_some(),
        (Some(o), host) => {
            h.get("sec-fetch-site").is_some_and(|v| v == "same-origin")
                || o.split_once("://").is_some_and(|(_, o)| host.is_some_and(|h| h.eq_ignore_ascii_case(o)))
        }
    };
    if own { Ok(()) } else { Err(Error { status: StatusCode::FORBIDDEN, message: "This can only be opened from the page of Oxhive".into() }) }
}

pub async fn console(State(app): State<App>, Path(id): Path<u32>, headers: HeaderMap, ws: WebSocketUpgrade, Extension(visit): Extension<Visit>) -> Result<Response> {
    if !me().is_remote() {
        same_site(&headers)?;
    }
    app.manager.view(id)?;
    let user = me().user.clone();
    let ws = ws.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).write_buffer_size(0);
    Ok(ws.on_upgrade(move |socket| async move {
        let _one = One::new();
        let place = if OPEN.load(Ordering::Relaxed) > MAX_OPEN { Err(Error::conflict("Too many screens are open on this node")) } else { app.manager.sit(id, &user).await };
        match place {
            Ok(p) => attend(socket, p, visit).await,
            Err(e) => {
                let mut socket = socket;
                // Whether pictures now and then can take its place.
                let runs = app.manager.view(id).is_ok_and(|v| v.is_running());
                let _ = socket.send(Message::Text(json!({ "t": "none", "why": e.message, "pictures": runs }).to_string().into())).await;
                let _ = socket.send(Message::Close(None)).await;
            }
        }
    }))
}

struct One;
impl One {
    fn new() -> Self {
        OPEN.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for One {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
enum Said {
    /// Whether the page is seen. While it is not, nothing is sent.
    Show { on: bool },
    /// The room there is for the picture, for a guest that can follow it.
    Size { w: u16, h: u16 },
    /// Everything without loss.
    Exact { on: bool },
    Ask,
    Answer { yes: bool },
    /// For the clipboard of the machine.
    Put { text: String },
    /// What was copied inside.
    Fetch,
    /// A file for the machine, whose pieces come when it says that it wants it.
    File { name: String, size: u64 },
    /// Whether it wants to hear the machine.
    Sound { on: bool },
    #[serde(rename = "file-stop")]
    FileStop,
    /// Which files an Android has in its downloads, and a piece of one, for the person to keep.
    Files,
    Piece { name: String, at: u64 },
    /// Those that an Android has instead of keys.
    Button { name: Button },
    /// Typed as it is.
    Write { text: String },
    /// Quarters of a turn.
    Turn { to: u8 },
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Button {
    Back,
    Home,
    Recent,
    Power,
    Louder,
    Quieter,
    Paste,
}

impl Button {
    /// As Android calls it in `KeyEvent`.
    fn code(self) -> u32 {
        match self {
            Button::Home => 3,
            Button::Back => 4,
            Button::Louder => 24,
            Button::Quieter => 25,
            Button::Power => 26,
            Button::Recent => 187,
            Button::Paste => 279,
        }
    }
}

/// Of a visit that lasts: when the browser was last heard, and whether it did something.
pub struct Watch {
    used: AtomicBool,
    heard: Mutex<tokio::time::Instant>,
}

impl Default for Watch {
    fn default() -> Self {
        Self { used: false.into(), heard: Mutex::new(tokio::time::Instant::now()) }
    }
}

impl Watch {
    pub fn heard(&self) {
        *self.heard.lock().unwrap() = tokio::time::Instant::now();
    }

    pub fn is_silent(&self) -> bool {
        self.heard.lock().unwrap().elapsed() > SILENCE
    }

    pub fn used(&self) {
        self.used.store(true, Ordering::Relaxed);
    }

    pub async fn end(&self, visit: &Visit) {
        if self.used.load(Ordering::Relaxed) {
            visit.used().await;
        }
        visit.seen().await;
    }
}

/// Ends when it has to be closed from here, with the reason for the person, if there is any.
pub async fn watch(w: &Watch, visit: &Visit) -> &'static str {
    let mut round = 0u32;
    loop {
        tokio::time::sleep(CHECK).await;
        if !(visit.still)() {
            return "Your permission to see this machine has ended";
        }
        if w.is_silent() {
            return SILENT;
        }
        if w.used.swap(false, Ordering::Relaxed) {
            visit.used().await;
        }
        round += 1;
        if round.is_multiple_of(15) {
            visit.seen().await;
        }
    }
}

struct Shared {
    flow: Mutex<Flow>,
    shown: AtomicBool,
    exact: AtomicBool,
    watch: Watch,
    reply: Mutex<Option<serde_json::Value>>,
    wake: Arc<Notify>,
}

async fn attend(socket: WebSocket, place: Place, visit: Visit) {
    let (mut tx, mut rx) = socket.split();
    let shared = Shared { flow: Mutex::new(Flow::new(Instant::now())), shown: true.into(), exact: false.into(), watch: Watch::default(), reply: Mutex::default(), wake: place.wake.clone() };
    let hears = async {
        while let Some(Ok(m)) = rx.next().await {
            shared.watch.heard();
            match m {
                Message::Binary(b) => {
                    if !quick(&b, &place, &shared) {
                        return "It is not understood what this browser says";
                    }
                }
                Message::Text(t) => match serde_json::from_str(&t) {
                    Ok(s) => {
                        obey(s, &place, &shared, &visit).await;
                        shared.wake.notify_one();
                    }
                    Err(_) => return "It is not understood what this browser says",
                },
                Message::Close(_) => return "",
                Message::Ping(_) | Message::Pong(_) => {}
            }
        }
        ""
    };
    let shows = show(&mut tx, &place, &shared, &visit);
    let why = tokio::select! {
        w = hears => w.to_string(),
        w = watch(&shared.watch, &visit) => w.to_string(),
        w = shows => w,
    };
    shared.watch.end(&visit).await;
    drop(place);
    let bye = async {
        if !why.is_empty() {
            let _ = tx.send(Message::Text(json!({ "t": "end", "why": why }).to_string().into())).await;
        }
        let _ = tx.send(Message::Close(Some(CloseFrame { code: 1000, reason: "".into() }))).await;
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), bye).await;
}

/// False for what no page of ours would send.
fn quick(b: &[u8], place: &Place, shared: &Shared) -> bool {
    let done = match *b {
        [1, code, down @ (0 | 1)] => place.key(code, down == 1),
        [2, buttons, a, b, c, d] => place.point(buttons, u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])),
        [3, buttons, a, b, c, d] => place.push(buttons, i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])),
        [4, a, b, c, d] => {
            shared.flow.lock().unwrap().drawn(u32::from_le_bytes([a, b, c, d]), Instant::now());
            shared.wake.notify_one();
            return true;
        }
        [6, ref piece @ ..] => {
            shared.watch.used();
            return place.piece(piece);
        }
        // From a page of before, which does not say when.
        [7, ref fingers @ ..] => place.touch(fingers, None),
        [9, a, b, c, d] => {
            place.clock(u32::from_le_bytes([a, b, c, d]));
            return true;
        }
        [9, a, b, c, d, ref fingers @ ..] => place.touch(fingers, Some(u32::from_le_bytes([a, b, c, d]))),
        [8, a, b, c, d, e, f, g, h] => place.scroll(u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]), i16::from_le_bytes([e, f]), i16::from_le_bytes([g, h])),
        [5] => {
            place.release();
            return true;
        }
        _ => return false,
    };
    if done {
        shared.flow.lock().unwrap().touch(Instant::now());
        // It may be waiting because of a film.
        shared.wake.notify_one();
        shared.watch.used();
    }
    true
}

async fn obey(said: Said, place: &Place, shared: &Shared, visit: &Visit) {
    match said {
        Said::Show { on } => {
            shared.shown.store(on, Ordering::Relaxed);
            shared.wake.notify_one();
        }
        Said::Exact { on } => shared.exact.store(on, Ordering::Relaxed),
        Said::Size { w, h } => drop(place.resize(w, h)),
        Said::Ask => place.ask(),
        // How long it was is recorded, and what it said is not.
        Said::Put { text } => {
            if place.put(&text) {
                visit.did("console.clipboard", &[("to", "the machine".into()), ("bytes", text.len().into())]).await;
            }
        }
        Said::Fetch => drop(place.fetch()),
        Said::File { name, size } => match place.file(&name, size) {
            Ok(name) => visit.did("console.file", &[("name", name.into()), ("bytes", size.into())]).await,
            Err(why) => *shared.reply.lock().unwrap() = Some(json!({ "t": "file", "why": why })),
        },
        Said::Sound { on } => place.listen(on),
        Said::FileStop => place.stop_file(),
        Said::Files => drop(place.files()),
        Said::Piece { name, at } => {
            if place.piece_of(&name, at) && at == 0 {
                visit.did("console.taken", &[("name", name.into())]).await;
            }
        }
        Said::Button { name } => act(place.button(name.code()), shared),
        Said::Write { text } => act(place.write(&text), shared),
        Said::Turn { to } => act(place.turn(to), shared),
        Said::Answer { yes } => {
            if place.answer(yes) {
                visit.did("console.give", &[]).await;
            }
        }
    }
}

/// As with a key: what comes next is worth a picture at once.
fn act(done: bool, shared: &Shared) {
    if done {
        shared.flow.lock().unwrap().touch(Instant::now());
        shared.watch.used();
    }
}

type Sink = futures_util::stream::SplitSink<WebSocket, Message>;

/// Ends with the reason that there is to tell, if any.
async fn show(tx: &mut Sink, place: &Place, shared: &Shared, visit: &Visit) -> String {
    let mut encoder = Encoder::new();
    let mut ping = Instant::now();
    loop {
        // What wakes it from now on may change what is about to be read.
        let wake = shared.wake.notified();
        let (open, want, pause) = {
            let phone = place.is_phone().then(|| { let p = place.hub.picture.read().unwrap(); p.w * p.h });
            let (mut f, exact) = (shared.flow.lock().unwrap(), shared.exact.load(Ordering::Relaxed));
            f.lively = phone;
            let pause = f.pause(Instant::now()).filter(|_| !exact);
            (f.open() && pause.is_none() && shared.shown.load(Ordering::Relaxed), f.want(exact), pause)
        };
        let News { marks, shape, state, text, taken, file, sounds, over } = place.news(open);
        let mut out = vec![];
        let reply = shared.reply.lock().unwrap().take();
        out.extend([state, file, reply].into_iter().flatten().map(|s| Message::Text(s.to_string().into())));
        if let Some(s) = shape {
            let mut b = vec![3];
            if let Some(s) = s {
                b = vec![2];
                [s.x, s.y, s.w, s.h].iter().for_each(|v| b.extend(v.to_le_bytes()));
                b.extend(&s.rgba);
            }
            out.push(Message::Binary(b.into()));
        }
        if let Some(t) = text {
            // Before it leaves.
            visit.did("console.clipboard", &[("to", "the person".into()), ("bytes", t.len().into())]).await;
            out.push(Message::Text(json!({ "t": "text", "text": t }).to_string().into()));
        }
        match taken {
            None => {}
            Some(Taken::Files(all)) => {
                let list: Vec<_> = all.iter().map(|(name, size)| json!({ "name": name, "size": size })).collect();
                out.push(Message::Text(json!({ "t": "files", "list": list }).to_string().into()));
            }
            Some(Taken::Piece(None)) => out.push(Message::Text(json!({ "t": "files", "gone": true }).to_string().into())),
            Some(Taken::Piece(Some(p))) => out.push(Message::Binary([&[8][..], &p.size.to_le_bytes(), &p.at.to_le_bytes(), &p.data].concat().into())),
        }
        out.extend(sounds.into_iter().map(|b| Message::Binary(b.to_vec().into())));
        if ping.elapsed() >= PING {
            ping = Instant::now();
            out.push(Message::Ping(Default::default()));
        }
        for m in out {
            if tx.send(m).await.is_err() {
                return String::new();
            }
        }
        if let Some(why) = over {
            return why;
        }
        let owed = open && marks.is_none() && encoder.owes().is_some_and(|t| t <= Instant::now());
        if marks.is_some() || owed {
            let hub = place.hub.clone();
            let marks = marks.unwrap_or_default();
            // What a film may take is counted from here: making its picture is part of the time of that picture.
            let began = Instant::now();
            let made = tokio::task::spawn_blocking(move || {
                let p = hub.picture.read().unwrap();
                let f = encoder.frame(&p, &marks, want, Instant::now());
                drop(p);
                (encoder, f)
            });
            let Ok((e, frame)) = made.await else { return "The picture could not be made".into() };
            encoder = e;
            if let Some(f) = frame {
                {
                    let (mut flow, now) = (shared.flow.lock().unwrap(), Instant::now());
                    flow.sent(f.number, f.bytes.len(), now);
                    flow.film(f.moving, began);
                }
                if tx.send(Message::Binary(f.bytes.into())).await.is_err() {
                    return String::new();
                }
            }
            continue;
        }
        let mut rest = PING.saturating_sub(ping.elapsed()).max(Duration::from_millis(1));
        if open && let Some(t) = encoder.owes() {
            rest = rest.min(t.saturating_duration_since(Instant::now()).max(STILL / 20));
        }
        if let Some(p) = pause {
            rest = rest.min(p.max(Duration::from_millis(1)));
        }
        if place.waiting() {
            rest = rest.min(Duration::from_secs(1));
        }
        let _ = tokio::time::timeout(rest, wake).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_page_opens_it() {
        let check = |l: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            l.iter().for_each(|(k, v)| drop(h.insert(header::HeaderName::try_from(*k).unwrap(), v.parse().unwrap())));
            same_site(&h).is_ok()
        };
        assert!(check(&[("origin", "https://node:8443"), ("host", "node:8443")]));
        assert!(check(&[("origin", "https://node"), ("host", "inside:80"), ("sec-fetch-site", "same-origin")]));
        assert!(check(&[("authorization", "Bearer x")]));
        assert!(!check(&[("origin", "https://evil"), ("host", "node")]) && !check(&[("origin", "null"), ("host", "null")]));
        assert!(!check(&[("origin", "https://node.evil"), ("host", "node")]) && !check(&[("host", "node")]) && !check(&[]));
        assert!(!check(&[("origin", "https://other.node"), ("host", "node"), ("sec-fetch-site", "same-site")]));
    }
}
