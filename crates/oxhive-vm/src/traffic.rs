//! "Why does this not arrive?". What the network module knows is asked to it; here is only what it cannot know, which is
//! the cards that are not of its networks.

use crate::api::App;
use crate::error::{Error, Result};
use crate::audit::actions::Action;
use crate::manager::Manager;
use crate::manager::captures::NewCapture;
use crate::model::Network;
use crate::networks::{Question, settled};
use crate::users_api::me;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::Json;
use oxhive_box::proto::{BoxNetwork, State as BoxState, View, is_box};
use oxhive_trace::proto::{Pair, Reply, Service, Tried};
use serde_json::{Map, Value, json};
use std::net::IpAddr;
use tokio::io::AsyncReadExt;

/// How long somebody has to try the connection.
const TRY: u64 = 20;

/// A machine or a container of this node: what is needed of it here.
struct End {
    id: u32,
    /// In a step, whether it is on.
    on: (&'static str, String),
    cards: Vec<Card>,
    /// Why, if it has no cards.
    none: &'static str,
}

enum Card {
    /// How a port of it is reached, by the service that is asked about.
    Nat(Vec<(String, String)>),
    Bridge(String),
    Named,
}

impl End {
    async fn of(app: &App, id: u32) -> Result<Self> {
        if is_box(id) {
            // They may be of a moment ago, and without its module nobody knows whether it is on.
            let heard = app.manager.look_at_boxes().await;
            let v = app.manager.known_box(id).ok_or_else(|| Error::not_found(format!("There is no container {id} on this node")))?;
            return Ok(Self::container(&v, heard.is_ok()));
        }
        let v = app.manager.view(id).map_err(|_| Error::not_found(format!("There is no machine {id} on this node")))?;
        let cards = v.settings().networks.iter().map(|c| match &c.network {
            Network::User { forwards } => Card::Nat(forwards.iter().map(|f| (format!("tcp/{}", f.guest), format!("from the node itself, at 127.0.0.1:{}. For others to reach it, connect the machine to a network", f.host))).collect()),
            Network::Bridge { bridge, .. } => Card::Bridge(bridge.clone()),
            Network::Named { .. } => Card::Named,
        });
        Ok(Self {
            id,
            on: if v.is_running() { ("passes", "The machine is on".into()) } else { ("stops", "The machine is off".into()) },
            cards: cards.collect(),
            none: if v.isolated().is_some() { "It was isolated, so its cards are not connected to anything" } else { "It has no network card" },
        })
    }

    fn container(v: &View, heard: bool) -> Self {
        let cards = v.settings.networks.iter().map(|c| match c {
            BoxNetwork::Nat { ports } => Card::Nat(ports.iter().map(|p| (format!("{}/{}", p.protocol.name(), p.guest), match p.open {
                true => format!("at the address of the node, on its port {}", p.host),
                false => format!("from the node itself, at 127.0.0.1:{}. For others to reach it, open the port or connect the container to a network", p.host),
            })).collect()),
            BoxNetwork::Named { .. } => Card::Named,
        });
        let on = match v.state {
            _ if !heard => ("unknown", "It is not known whether the container is on: what runs the containers does not answer".into()),
            BoxState::Running => ("passes", "The container is on".into()),
            BoxState::Paused => ("stops", "The container is paused, because the drive of the node is almost full".into()),
            BoxState::Stopped => ("stops", "The container is off".into()),
        };
        Self { id: v.id, on, cards: cards.collect(), none: "It has no network card" }
    }

    /// Whether the network module knows something of it.
    fn named(&self) -> bool {
        self.cards.iter().any(|c| matches!(c, Card::Named))
    }

    fn step(&self, what: &str, state: &str, detail: impl Into<String>) -> Value {
        step(what, state, self.id, detail.into())
    }

    fn way(&self, next: Value) -> Value {
        way(vec![self.step("card", self.on.0, &self.on.1), next])
    }
}

/// The same words as those of the module (`follow.rs`).
fn step(what: &str, state: &str, id: u32, detail: String) -> Value {
    json!({ "what": what, "state": state, "detail": detail, "vm": format!("vm-{id}"), "rule": null })
}

fn way(steps: Vec<Value>) -> Value {
    let state = ["stops", "unknown", "passes"].into_iter().find(|s| steps.iter().any(|x| x["state"] == *s)).unwrap_or("unknown");
    let steps: Vec<_> = match steps.iter().position(|s| s["state"] == "stops") {
        Some(i) => steps.into_iter().take(i + 1).collect(),
        None => steps,
    };
    json!({ "network": null, "state": state, "steps": steps })
}

/// By the cards of a machine that the module does not have: NAT and the switches of the node.
fn others(from: Option<&End>, to: Option<&End>, service: &str) -> Vec<Value> {
    let Some(v) = to.or(from) else { return vec![] };
    v.cards.iter().filter_map(|c| Some(v.way(match c {
        Card::Named => return None,
        Card::Nat(ports) if to.is_some() => v.step("address", "stops", match ports.iter().find(|(s, _)| s == service) {
            Some((_, how)) => format!("It is behind NAT, and this port is only reached {how}"),
            None => "It is behind NAT, where nobody can call it. Connect it to a network".into(),
        }),
        Card::Nat(_) => v.step("leaving", "passes", "It goes out by NAT, with the address of the node"),
        Card::Bridge(b) => v.step("network", "unknown", format!("It {} {b}, a switch of the node that Oxhive does not manage, so what is let through there is not known", if to.is_some() { "is on" } else { "goes out by" })),
    }))).collect()
}

fn summary(state: &str) -> &'static str {
    match state {
        "stops" => "It stops here",
        "passes" => "Oxhive lets it out. What is left is the network outside and whoever has that address",
        _ => "Nothing that Oxhive knows stops it, but it does not know everything",
    }
}

/// The address is of a network of the machine, which sends it there, and not by its NAT or by a switch of the node.
fn there(module: &Value) -> bool {
    module["ways"].as_array().is_some_and(|w| w.iter().any(|w| w["own"] == true))
}

/// The way that goes furthest is the answer, wherever it is known from.
fn together(module: Option<Value>, mut own: Vec<Value>) -> Value {
    let furthest = |s: &Value| ["passes", "unknown", "stops"].iter().position(|x| s == x).unwrap_or(1);
    let Some(mut m) = module else {
        own.sort_by_key(|w| furthest(&w["state"]));
        let state = own[0]["state"].clone();
        return json!({ "summary": summary(state.as_str().unwrap_or_default()), "state": state, "ways": own });
    };
    let before = furthest(&m["state"]);
    if let Some(ways) = m["ways"].as_array_mut() {
        ways.extend(own);
        ways.sort_by_key(|w| furthest(&w["state"]));
        if let Some(state) = ways.first().map(|w| w["state"].clone()).filter(|s| furthest(s) < before) {
            m["summary"] = json!(summary(state.as_str().unwrap_or_default()));
            m["state"] = state;
        }
    }
    m
}

pub async fn follow(State(app): State<App>, Json(q): Json<Question>) -> Result<Json<Value>> {
    Ok(Json(find(&app, &q).await?))
}

async fn find(app: &App, q: &Question) -> Result<Value> {
    let id = |s: &str| s.strip_prefix("vm-").and_then(|n| n.parse::<u32>().ok());
    let (a, b) = (id(&q.from), id(&q.to));
    if a.is_some() && a == b {
        return Err(Error::bad("The source and the destination are the same machine"));
    }
    let from = if let Some(id) = a { Some(End::of(app, id).await?) } else { None };
    let to = if let Some(id) = b { Some(End::of(app, id).await?) } else { None };
    if let Some(v) = [&from, &to].into_iter().flatten().find(|v| v.cards.is_empty()) {
        return Ok(together(None, vec![way(vec![v.step("card", "stops", v.none)])]));
    }
    let own = others(from.as_ref(), to.as_ref(), &q.service);
    let named = |v: &Option<End>| v.as_ref().is_none_or(End::named);
    if !(named(&from) && named(&to)) && !own.is_empty() {
        return Ok(together(None, own));
    }
    if let Some(v) = from.as_ref().filter(|v| !v.named()) {
        return Ok(together(None, vec![way(vec![v.step("network", "stops", "They share no network. Connect them to a common one")])]));
    }
    let body = json!({ "from": q.from, "to": q.to, "service": q.service });
    let (m, changing) = settled(app, "/v1/vm/follow", &body).await?;
    let own = if to.is_none() && there(&m) { vec![] } else { own };
    let mut all = together(Some(m), own);
    if changing {
        all["changing"] = json!(true);
    }
    Ok(all)
}

fn service(text: &str) -> Option<Service> {
    match text.split_once('/') {
        Some(("tcp", p)) => p.parse().ok().map(Service::Tcp),
        Some(("udp", p)) => p.parse().ok().map(Service::Udp),
        None if text == "icmp" => Some(Service::Icmp),
        _ => None,
    }
}

/// For the audit log, before it is written: of what somebody typed here only stays what is known to be a machine, one of
/// its networks, an address or a port. The rest could be anything, also a password in the wrong field. `far`: it is for
/// another node, whose machines are not known here, and that one writes its own.
pub fn only_known(manager: &Manager, action: &Action, far: bool, fields: &mut Map<String, Value>) {
    if !matches!(action.path, "/networks/try" | "/networks/captures" | "/networks/captures/{capture}" | "/networks/captures/{capture}/stop" | "/networks/seen/{network}" | "/networks/drafts/{rule}") {
        return;
    }
    let machine = fields.get("machine").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()).and_then(|id| manager.view(id).ok());
    let end = |s: &str| s.parse::<IpAddr>().is_ok() || s.strip_prefix("vm-").and_then(|n| n.parse::<u32>().ok()).is_some_and(|id| far || manager.view(id).is_ok() || manager.has_box(id));
    let has = |m: &crate::manager::VmView, n: &str| m.settings().networks.iter().any(|c| matches!(&c.network, Network::Named { network, .. } if network == n));
    let seen = action.path == "/networks/seen/{network}";
    for (name, v) in fields.iter_mut() {
        let known = match (name.as_str(), &*v) {
            ("from" | "to", Value::String(s)) => end(s),
            ("service", Value::String(s)) => service(s).is_some(),
            // One without machines has nothing to see.
            ("network", Value::String(s)) if seen => manager.list().iter().any(|m| has(m, s)) || manager.box_on(s),
            ("network", Value::String(s)) => machine.as_ref().is_some_and(|m| has(m, s)),
            // Its name is the number of the machine, the network and when it began.
            ("capture", Value::String(s)) if far => s.split_once('-').zip(s.rsplit_once('-')).is_some_and(|((id, _), (_, at))| [id, at].iter().all(|n| n.parse::<u64>().is_ok())),
            ("capture", Value::String(s)) => manager.has_capture(s),
            ("machine" | "seconds" | "mib", v) => v.is_u64(),
            ("whole" | "on", v) => v.is_boolean(),
            // Written by this program and not by whoever asks.
            ("node" | "at" | "asked", _) => true,
            _ => false,
        };
        if !known {
            *v = crate::nodes::NOT_KNOWN.into();
        }
    }
}

/// What one packet showed, up to where it was seen. It never says why a system did not answer, which is not known.
fn told(t: &Tried) -> (&'static str, String) {
    let nobody = t.has_address == Some(false);
    let address = if nobody { ". The machine that is called does not say that the address is its own either: look at the address inside it" } else { "" };
    let dropped = t.dropped.as_ref().map(|d| {
        let note = if d.note.is_empty() { "a rule without a note" } else { &d.note };
        if d.table.starts_with("oxhive") {
            format!("dropped by the firewall of Oxhive: {note}")
        } else {
            format!("dropped by a rule that is not of Oxhive, in {} of the table {} of this node: {note}", d.chain, d.table)
        }
    });
    // Of several attempts, one that arrives shows more than one that does not.
    let also = dropped.as_ref().filter(|_| t.reply.is_some() || t.arrived == Some(true)).map_or(String::new(), |d| format!(". Another attempt was {d}"));
    match t.reply {
        Some(Reply::Yes) => return ("passes", format!("It arrived and was answered{also}")),
        Some(Reply::Refused) => return ("stops", format!("It arrived, and was answered that nothing listens there: look at the program, or at a firewall inside that refuses{also}")),
        None => {}
    }
    if t.arrived == Some(true) {
        return ("stops", format!("It arrived at the card of the machine, which answered nothing: look at its own firewall and at its program{address}{also}"));
    }
    if let Some(d) = dropped {
        return ("stops", format!("It was {d}"));
    }
    match (t.left, t.arrived) {
        (Some(true), Some(_)) => ("unknown", format!("It left, and was not seen at the card of the other machine. No rule was seen that dropped it{address}")),
        (Some(true), None) => ("unknown", "It left, and no answer came back".into()),
        (Some(false), _) => ("unknown", format!("Nothing left the machine for there in {} seconds. Either nobody tried, or its system did not send it, which it does not if nobody has the address that it calls{address}", t.seconds)),
        (None, _) => ("unknown", format!("Nothing arrived from there in {} seconds. Either nobody tried, or it stops before this node{address}", t.seconds)),
    }
}

/// Follows a real packet while somebody tries. Nothing is sent in the name of anybody.
pub async fn try_it(State(app): State<App>, Json(q): Json<Question>) -> Result<Json<Value>> {
    let service = service(&q.service).ok_or_else(|| Error::bad("Ask about a single port, for example tcp/443"))?;
    let found = find(&app, &q).await?;
    let look = &found["ways"][0]["look"];
    if look.is_null() {
        return Err(Error::conflict("There is nothing to look at on this node: a machine is off or on another one, its card is not on a network of Oxhive, or its address is not fixed. In that case, ask by the address"));
    }
    let mut pair = look.clone();
    pair["service"] = json!(service);
    let pair: Pair = serde_json::from_value(pair).map_err(|_| Error::conflict("The network module answered something that is not understood"))?;
    let t = app.manager.follow_packet(pair, TRY).await?;
    let (state, detail) = told(&t);
    Ok(Json(json!({ "state": state, "detail": detail, "network": found["ways"][0]["network"], "tried": t })))
}

pub async fn captures(State(app): State<App>) -> Json<Value> {
    Json(app.manager.list_captures())
}

pub async fn capture(State(app): State<App>, Json(c): Json<NewCapture>) -> Result<Json<Value>> {
    let by = me().user.clone();
    app.manager.start_capture(c, &by).await.map(Json)
}

pub async fn stop(State(app): State<App>, Path(id): Path<String>) -> Result<StatusCode> {
    app.manager.stop_capture(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(State(app): State<App>, Path(id): Path<String>) -> Result<StatusCode> {
    app.manager.delete_capture(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Always to be saved: what is inside was said by machines.
pub async fn download(State(app): State<App>, Path(id): Path<String>) -> Result<Response> {
    let (file, size) = app.manager.read_capture(&id)?;
    let parts = futures_util::stream::try_unfold(tokio::fs::File::from_std(file), async |mut f| {
        let mut part = vec![0; 64 << 10];
        let n = f.read(&mut part).await?;
        part.truncate(n);
        std::io::Result::Ok((n > 0).then_some((part, f)))
    });
    let headers = [(header::CONTENT_TYPE, "application/octet-stream".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{id}.pcap\"")), (header::CONTENT_LENGTH, size.to_string())];
    Ok((headers, Body::from_stream(parts)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_trace::proto::Dropped;

    #[test]
    fn it_never_says_more_than_what_was_seen() {
        let t = Tried { left: Some(true), arrived: Some(false), has_address: Some(true), seconds: 20, ..Tried::default() };
        assert!(told(&t).0 == "unknown" && told(&t).1.contains("No rule was seen"));
        let drop = |table: &str| Some(Dropped { table: table.into(), chain: "c".into(), note: "no rule allows it".into() });
        assert_eq!(told(&Tried { dropped: drop("oxhive_net"), ..t.clone() }), ("stops", "It was dropped by the firewall of Oxhive: no rule allows it".into()));
        assert!(told(&Tried { dropped: drop("filter"), ..t.clone() }).1.contains("not of Oxhive"));
        // One that was dropped at first and answered later, is answered.
        let both = told(&Tried { dropped: drop("oxhive_net"), reply: Some(Reply::Yes), ..t.clone() });
        assert!(both.0 == "passes" && both.1.starts_with("It arrived") && both.1.contains("Another attempt was dropped"));
        assert!(told(&Tried { dropped: drop("oxhive_net"), arrived: Some(true), ..t.clone() }).1.starts_with("It arrived"));
        assert!(told(&Tried { arrived: Some(true), has_address: Some(false), ..t.clone() }).1.contains("look at the address inside"));
        assert!(told(&Tried { left: Some(false), ..t.clone() }).1.contains("Either nobody tried"));
        assert!(told(&Tried { left: None, ..t }).1.contains("before this node"));
    }

    #[test]
    fn a_service_is_a_number_or_nothing() {
        assert_eq!((service("tcp/443"), service("udp/53"), service("icmp")), (Some(Service::Tcp(443)), Some(Service::Udp(53)), Some(Service::Icmp)));
        for bad in ["tcp/1-9", "tcp/80; drop", "sctp/1", "tcp", ""] {
            assert_eq!(service(bad), None);
        }
    }
}
