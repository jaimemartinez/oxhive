//! Restarting and switching off the node. Whoever asks sees before what it takes with it, and what is half done
//! holds it up. The machines are shut down in order by the system, as with the button of the computer.

use crate::api::App;
use crate::auth::Identity;
use crate::error::{Error, Result};
use crate::manager::Manager;
use crate::passkeys::At;
use crate::setup::{proved, said};
use crate::tasks::State as TaskState;
use crate::users_api::{Proof, me};
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use oxhive_keeper::proto::{Ask, Power};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

const TO_BEGIN: Duration = Duration::from_secs(40);

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/setup/power", get(before).post(go))
}

#[derive(Debug, PartialEq, Serialize)]
struct NodePowerMachine {
    id: u64,
    name: String,
    /// High availability starts it on another node.
    protected: bool,
}

/// What it takes with it.
#[derive(Serialize)]
struct NodePower {
    /// Those that are on, or paused.
    machines: Vec<NodePowerMachine>,
    /// Tasks that are half done. With them it is refused, unless it is said that it does not matter.
    tasks: Vec<String>,
    /// What the rest of its cluster would lose.
    cluster: Option<String>,
}

fn machines(own: &Value) -> Vec<NodePowerMachine> {
    let on = |m: &&Value| m["state"] == "running";
    own["machines"].as_array().into_iter().flatten().filter(on).map(|m| NodePowerMachine { id: m["id"].as_u64().unwrap_or_default(), name: m["name"].as_str().unwrap_or("?").into(), protected: m["marked"] == true }).collect()
}

/// Whether the others are still a majority without this node. `None`: nothing is lost, or there is no cluster.
fn left_without(cluster: &Value) -> Option<String> {
    let c = &cluster["data"];
    if cluster["state"] == "absent" {
        return None;
    }
    let (me, Some(nodes)) = (&c["id"], c["nodes"].as_array().filter(|_| cluster["state"] == "ok")) else {
        return Some("The cluster does not answer on this node, so it is not known whether the others go on without it".into());
    };
    let missing = |n: &Value| c["missing"].as_array().is_some_and(|l| l.contains(&n["name"]));
    let voters: Vec<&Value> = nodes.iter().filter(|n| n["voter"] == true).collect();
    if voters.len() < 2 || !voters.iter().any(|n| n["id"] == *me) {
        return None;
    }
    let rest = voters.iter().filter(|n| n["id"] != *me && !missing(n)).count();
    (rest <= voters.len() / 2).then(|| format!("Without this node, {rest} of the {} nodes that decide in the cluster are left, and that is not a majority. Until it is back, the others end their protected machines and nothing of the cluster can be changed", voters.len()))
}

async fn seen(app: &App) -> NodePower {
    let tasks = app.tasks.list().into_iter().filter(|t| matches!(t.state, TaskState::Running)).map(|t| t.vm.map_or(t.action.clone(), |vm| format!("{} ({vm})", t.action))).collect();
    let cluster = if app.modules.in_cluster() { left_without(&app.modules.shared().await) } else { None };
    NodePower { machines: machines(&app.manager.ha_list()), tasks, cluster }
}

async fn before(State(app): State<App>) -> Json<NodePower> {
    Json(seen(&app).await)
}

fn nothing_half_done(tasks: &[String]) -> Result<()> {
    if tasks.is_empty() { Ok(()) } else { Err(Error::conflict(format!("This is half done: {}. Wait until it ends, or say that it does not matter", tasks.join(", ")))) }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodePowerChange {
    /// `restart` or `off`.
    how: String,
    /// Also with tasks half done.
    #[serde(default)]
    anyway: bool,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

async fn go(State(app): State<App>, At(at): At, Json(b): Json<NodePowerChange>) -> Result<StatusCode> {
    let how = match b.how.as_str() {
        "restart" => Power::Restart,
        "off" => Power::Off,
        _ => return Err(Error::bad("The node can only be told to restart or to switch off")),
    };
    // Before the second factor: a code is only good once.
    if !b.anyway {
        nothing_half_done(&seen(&app).await.tasks)?;
    }
    let who: std::sync::Arc<Identity> = me();
    let by = who.user.clone();
    proved(&app, who, b.proof.split(at).1).await?;
    app.manager.power(how, by).await?;
    Ok(StatusCode::NO_CONTENT)
}

impl Manager {
    /// It answers when the system has taken the order, which is before anything ends.
    pub(crate) async fn power(&self, how: Power, by: String) -> Result<()> {
        self.ask_keeper::<()>(Ask::Power { how, by }, TO_BEGIN).await.map_err(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn it_says_when_the_others_are_left_without_a_majority() {
        let of = |voters: usize, missing: &[&str]| {
            let nodes: Vec<Value> = (1..=voters).map(|i| json!({ "id": i, "name": format!("n{i}"), "voter": true })).collect();
            left_without(&json!({ "state": "ok", "data": { "id": 1, "nodes": nodes, "missing": missing } }))
        };
        assert_eq!((of(1, &[]), of(3, &[]), of(5, &["n2"])), (None, None, None));
        assert!(of(2, &[]).is_some() && of(3, &["n2"]).unwrap().contains("1 of the 3") && of(4, &["n4"]).is_some());
        assert!(left_without(&json!({ "state": "error" })).unwrap().contains("not known"));
        assert_eq!(left_without(&json!({ "state": "absent" })), None);
    }

    #[test]
    fn it_tells_the_machines_that_are_on() {
        let own = json!({ "machines": [{ "id": 1, "name": "a", "state": "running", "marked": true }, { "id": 2, "name": "b", "state": "off" }, { "id": 3, "name": "c", "state": "running" }] });
        let m = machines(&own);
        assert_eq!(m.iter().map(|m| (m.id, m.protected)).collect::<Vec<_>>(), [(1, true), (3, false)]);
        assert!(nothing_half_done(&[]).is_ok() && nothing_half_done(&["back up (100)".into()]).unwrap_err().message.contains("back up (100)"));
    }
}
