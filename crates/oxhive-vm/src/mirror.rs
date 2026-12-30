//! The mirror of the drives of the system, as `oxhive-mirror` keeps it: how it is, and changing one of its drives.
//! That service checks everything again: here goes only which drive, and what was seen of it. docs/ISO.md has the design.

use crate::api::App;
use crate::error::Result;
use crate::manager::Manager;
use crate::passkeys::At;
use crate::setup::{proved, said};
use crate::users_api::{Proof, me};
use axum::{Json, Router, extract::State, http::StatusCode, routing::{get, post}};
use oxhive_mirror::proto::{Ask, Grave, SOCKET, State as Seen};
use oxhive_node::client;
use oxhive_node::proto::Fault;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const WHO: &str = "the service that keeps the mirror (oxhive-mirror)";
/// It looks at every drive before it says yes.
const LIMIT: Duration = Duration::from_secs(40);
/// For the alerts, that are asked often and wait for nothing.
const SHORT: Duration = Duration::from_secs(8);
/// The image writes it when it installs. Without it, there is no mirror to speak of.
const MADE: &str = "/etc/oxhive/mirror.json";

pub struct Mirror {
    socket: RwLock<PathBuf>,
}

impl Default for Mirror {
    fn default() -> Self {
        Self { socket: RwLock::new(SOCKET.into()) }
    }
}

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/drives/mirror", get(view))
        .route("/drives/mirror/put", post(put))
        .route("/drives/mirror/out", post(out))
        .route("/drives/mirror/check", post(check))
        .route("/drives/mirror/even", post(even))
        .route("/drives/mirror/pace", post(pace))
        .route("/drives/mirror/blink", post(blink))
}

impl Manager {
    pub fn use_mirror(&self, socket: PathBuf) {
        *self.mirror.socket.write().unwrap() = socket;
    }

    async fn ask_mirror(&self, ask: Ask, limit: Duration) -> std::result::Result<Value, Fault> {
        let socket = self.mirror.socket.read().unwrap().clone();
        tokio::task::spawn_blocking(move || client::ask_to::<Value>(WHO, &socket, &ask, limit)).await.unwrap_or_else(|_| Err(Fault::Failed("the mirror of the system could not be asked".into())))
    }

    /// `state` is `ok`, `none` (this node was not installed with one) or `error`.
    pub(crate) async fn mirror_view(&self) -> Value {
        match self.ask_mirror(Ask::State {}, LIMIT).await {
            Ok(v) => json!({ "state": "ok", "data": v }),
            Err(Fault::Absent(_)) if !made() => json!({ "state": "none" }),
            Err(e) => json!({ "state": "error", "message": e.to_string() }),
        }
    }

    /// For the alerts. None: this node has no mirror.
    pub(crate) async fn mirror_notices(&self) -> Option<Vec<Value>> {
        match self.ask_mirror(Ask::State {}, SHORT).await {
            Ok(v) => Some(match serde_json::from_value::<Seen>(v) {
                Ok(s) => notices(&s),
                Err(_) => vec![silent("its answer is not understood")],
            }),
            Err(Fault::Absent(_)) if !made() => None,
            Err(e) => Some(vec![silent(&e.to_string())]),
        }
    }
}

fn made() -> bool {
    // One that cannot be looked at is there.
    !matches!(Path::new(MADE).try_exists(), Ok(false))
}

fn silent(why: &str) -> Value {
    json!({ "subject": "silent", "title": "It is not known how the drives of the system are", "detail": format!("If one of them fails now, nobody says it: {why}. On the node, journalctl -u oxhive-mirror says more."), "critical": false })
}

fn notices(s: &Seen) -> Vec<Value> {
    let title = |what: &str| match what {
        "gone" => "The system is on only one drive",
        "filling" => "A drive of the system is being filled",
        "start" => "The node may not start from one of its drives",
        "lost" => "Something of the system can no longer be read",
        "weak" => "A drive of the system does not take all that is written to it",
        "apart" => "The two drives of the system were used one without the other",
        "old" => "An old drive of the system is connected",
        "differs" => "The two drives of the system are not the same",
        "stopped" => "The change of a drive of the system stopped",
        _ => "The drives of the system need a look",
    };
    // Of the same thing in two drives, two alerts. Their names go in addresses.
    let of = |d: &str| d.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
    s.says.iter().map(|w| json!({ "subject": if w.of.is_empty() { w.what.clone() } else { format!("{}-{}", w.what, of(&w.of)) }, "title": title(&w.what), "detail": format!("{}.", w.text), "critical": w.grave == Grave::Critical })).collect()
}

async fn view(State(app): State<App>) -> Json<Value> {
    Json(app.manager.mirror_view().await)
}

/// What the service does when it is told, and why it does not.
async fn tell(app: &App, ask: Ask) -> Result<()> {
    app.manager.ask_mirror(ask, LIMIT).await.map_err(said)?;
    // Its drives are others from now on.
    let m: Arc<Manager> = app.manager.clone();
    tokio::spawn(async move { m.read_drives().await });
    Ok(())
}

/// A drive for the mirror, as it was shown.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorPut {
    id: String,
    /// The one that the drive had when it was shown.
    seal: String,
    /// What was asked for to accept that what it has is erased.
    #[serde(default)]
    words: String,
    /// The one that it takes the place of, if that one is still in use.
    #[serde(default)]
    old: Option<String>,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

async fn put(State(app): State<App>, At(at): At, Json(b): Json<MirrorPut>) -> Result<StatusCode> {
    proved(&app, me(), b.proof.split(at).1).await?;
    tell(&app, Ask::Put { id: b.id, seal: b.seal, words: b.words, old: b.old }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorOut {
    id: String,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

async fn out(State(app): State<App>, At(at): At, Json(b): Json<MirrorOut>) -> Result<StatusCode> {
    proved(&app, me(), b.proof.split(at).1).await?;
    tell(&app, Ask::Out { id: b.id }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorCheck {
    /// Without it, the one that is going on waits for another time.
    on: bool,
}

async fn check(State(app): State<App>, Json(b): Json<MirrorCheck>) -> Result<StatusCode> {
    tell(&app, Ask::Check { on: b.on }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorEven {
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

async fn even(State(app): State<App>, At(at): At, Json(b): Json<MirrorEven>) -> Result<StatusCode> {
    proved(&app, me(), b.proof.split(at).1).await?;
    tell(&app, Ask::Even {}).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorPace {
    /// As fast as the drives can. Without it, slowly enough for the machines not to notice.
    fast: bool,
}

async fn pace(State(app): State<App>, Json(b): Json<MirrorPace>) -> Result<StatusCode> {
    tell(&app, Ask::Pace { fast: b.fast }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorBlink {
    id: String,
}

async fn blink(State(app): State<App>, Json(b): Json<MirrorBlink>) -> Result<StatusCode> {
    tell(&app, Ask::Blink { id: b.id }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thing_is_an_alert_of_its_own() {
        let s: Seen = serde_json::from_value(json!({ "places": 2, "size": 1, "safe": false, "halves": [], "others": [], "least": 1, "work": null, "change": null, "check": { "last": null, "found": 0, "paused": false }, "says": [
            { "what": "gone", "of": "", "grave": "critical", "text": "A drive failed" }, { "what": "start", "of": "S/1 a", "grave": "warning", "text": "x" }, { "what": "start", "of": "S2", "grave": "warning", "text": "x" }, { "what": "new", "of": "", "grave": "note", "text": "x" }] })).unwrap();
        let n = notices(&s);
        assert_eq!(n.iter().map(|n| n["subject"].as_str().unwrap()).collect::<Vec<_>>(), ["gone", "start-S1a", "start-S2", "new"]);
        assert_eq!((&n[0]["critical"], &n[1]["critical"], &n[0]["detail"]), (&json!(true), &json!(false), &json!("A drive failed.")));
    }
}
