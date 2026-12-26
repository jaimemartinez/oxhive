//! Local API. Everything but `/healthz` needs the token.

use crate::compile::compile;
use crate::engine::{Applied, Engine, Guard, Options, Preview};
use crate::error::{Error, Result, read as body};
use crate::explain::{Explanation, Query, explain};
use crate::host::Host;
use crate::manage::{AllAgreed, Change, Impact, Limits, Machines, Overview, Plugged, Spans};
use crate::model::{Desired, Service};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use std::path::Path;
use std::sync::Arc;

pub type DynHost = Box<dyn Host>;
pub type SpawnGuard = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct App {
    pub engine: Arc<Engine<DynHost>>,
    pub token: Arc<str>,
    pub guard: SpawnGuard,
    pub limits: Limits,
    /// Of the program that shares the connections to the services.
    pub front: Arc<Path>,
}

pub fn random_hex(bytes: usize) -> Result<String> {
    let mut b = vec![0; bytes];
    getrandom::fill(&mut b).map_err(|e| Error::internal(e.to_string()))?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

/// Reads the token, or creates it if missing. On Unix, rejects a file others can read.
pub fn load_token(path: &Path) -> Result<String> {
    let mut create = std::fs::OpenOptions::new();
    create.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o600);
    match create.open(path) {
        Ok(mut f) => std::io::Write::write_all(&mut f, random_hex(32)?.as_bytes()).inspect_err(|_| {
            // Half of one would be refused from then on.
            let _ = std::fs::remove_file(path);
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path)?.permissions()) & 0o077 != 0 {
        return Err(Error::conflict(format!("Other users can read {}; protect it with chmod 600", path.display())));
    }
    let t = std::fs::read_to_string(path)?.trim().to_string();
    if t.len() < 32 || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::conflict(format!("The token in {} must be at least 32 characters long", path.display())));
    }
    Ok(t)
}

/// No shortcuts: timing does not reveal how many characters match.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn auth(State(app): State<App>, req: Request, next: Next) -> Response {
    let given = req.headers().get(header::AUTHORIZATION).and_then(|h| h.as_bytes().strip_prefix(b"Bearer "));
    if given.is_some_and(|t| same(t, app.token.as_bytes())) {
        return next.run(req).await;
    }
    (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "Missing or invalid token" }))).into_response()
}

/// The only routes for the VM manager. Whoever serves them has to check who is calling.
pub fn vm_routes() -> Router<App> {
    Router::new()
        .route("/v1/vm/state", get(vm_state))
        .route("/v1/vm/ports", put(vm_ports))
        .route("/v1/vm/outside", put(vm_outside))
        .route("/v1/vm/shared", get(vm_spanning).put(vm_share))
        .route("/v1/vm/door", get(vm_door).put(vm_open))
        .route("/v1/vm/fronts", get(vm_fronts))
        .route("/v1/vm/preview", post(vm_preview))
        .route("/v1/vm/change", post(vm_change))
        .route("/v1/vm/explain", post(vm_explain))
        .route("/v1/vm/follow", post(vm_follow))
        .route("/v1/vm/talks", get(vm_talks))
        .route("/v1/vm/seen", get(vm_seen_where).put(vm_turn_seen))
        .route("/v1/vm/seen/read", post(vm_seen))
        .route("/v1/vm/seen/forget", post(vm_forget_seen))
        .route("/v1/vm/draft", put(vm_write_draft))
        .route("/v1/vm/draft/read", post(vm_draft))
        .route("/v1/vm/past", get(vm_past))
        .route("/v1/vm/confirm", post(confirm))
        .route("/v1/vm/revert", post(revert))
}

pub fn router(app: App) -> Router {
    vm_routes()
        .route("/v1/plan", post(plan))
        .route("/v1/simulate", post(simulate))
        .route("/v1/explain", post(explain_route))
        .route("/v1/apply", post(apply))
        .route("/v1/confirm", post(confirm))
        .route("/v1/revert", post(revert))
        .fallback(|| async { (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "Not found" }))) })
        .layer(middleware::from_fn_with_state(app.clone(), auth))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app)
}

/// System commands block: keep them off the network thread, and do not cancel them
/// halfway if the client disconnects.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<Json<T>> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error::internal(e.to_string()))?.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanBody {
    desired: Desired,
}

async fn plan(State(app): State<App>, s: String) -> Result<Json<Preview>> {
    let b: PlanBody = body(&s)?;
    b.desired.check_members()?;
    blocking(move || app.engine.preview(&b.desired)).await
}

/// What it would do on an empty node, without querying the system.
pub fn simulated(desired: &Desired, node: &str) -> Result<Preview> {
    let cfg = compile(desired, node)?;
    let p = crate::plan::plan(&Default::default(), &cfg.state);
    let mut warnings = p.warnings;
    warnings.extend(desired.warnings());
    Ok(Preview { steps: p.steps, warnings, risks: vec![], taps: cfg.taps })
}

async fn simulate(State(app): State<App>, s: String) -> Result<Json<Preview>> {
    let b: PlanBody = body(&s)?;
    b.desired.check_members()?;
    simulated(&b.desired, &app.engine.node).map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExplainBody {
    /// Without a declaration, the last applied one is used.
    desired: Option<Desired>,
    from: String,
    to: String,
    service: Service,
}

async fn explain_route(State(app): State<App>, s: String) -> Result<Json<Explanation>> {
    let b: ExplainBody = body(&s)?;
    blocking(move || {
        let desired = match b.desired {
            Some(d) => d,
            None => app.engine.current()?.ok_or_else(|| Error::conflict("No network has been applied yet"))?.desired,
        };
        explain(&desired, &Query { from: b.from, to: b.to, service: b.service })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyBody {
    desired: Desired,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    accept_risk: bool,
    #[serde(default = "default_secs")]
    confirm_secs: u64,
}

fn default_secs() -> u64 {
    60
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum ApplyReply {
    Preview(Preview),
    Applied(Applied),
}

async fn apply(State(app): State<App>, s: String) -> Result<Json<ApplyReply>> {
    let b: ApplyBody = body(&s)?;
    b.desired.check_members()?;
    blocking(move || {
        if b.dry_run {
            return app.engine.preview(&b.desired).map(ApplyReply::Preview);
        }
        let opts = Options { accept_risk: b.accept_risk, always_confirm: false, confirm_secs: b.confirm_secs };
        let guard: Guard = &*app.guard;
        app.engine.apply(&b.desired, &opts, guard).map(ApplyReply::Applied)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmBody {
    id: String,
}

async fn confirm(State(app): State<App>, s: String) -> Result<Json<serde_json::Value>> {
    let b: ConfirmBody = body(&s)?;
    blocking(move || app.engine.confirm(&b.id).map(|()| serde_json::json!({ "confirmed": true }))).await
}

async fn revert(State(app): State<App>) -> Result<Json<serde_json::Value>> {
    blocking(move || app.engine.revert().map(|r| serde_json::json!({ "reverted": r }))).await
}

async fn vm_state(State(app): State<App>) -> Result<Json<Overview>> {
    blocking(move || app.engine.overview(&app.limits)).await
}

async fn vm_ports(State(app): State<App>, s: String) -> Result<Json<Vec<Plugged>>> {
    let m: Machines = body(&s)?;
    blocking(move || app.engine.sync(&m, &app.limits)).await
}

async fn vm_outside(State(app): State<App>, s: String) -> Result<Json<crate::outside::Reply>> {
    let all = body(&s)?;
    blocking(move || app.engine.outside(&all, &app.limits)).await
}

async fn vm_spanning(State(app): State<App>) -> Result<Json<Spans>> {
    blocking(move || app.engine.spanning(&app.limits)).await
}

async fn vm_share(State(app): State<App>, s: String) -> Result<Json<Spans>> {
    let all: AllAgreed = body(&s)?;
    blocking(move || app.engine.share(&all, &app.limits)).await
}

async fn vm_door(State(app): State<App>) -> Result<Json<crate::door::Status>> {
    blocking(move || app.engine.see_door()).await
}

async fn vm_fronts(State(app): State<App>) -> Result<Json<crate::front::Status>> {
    blocking(move || app.engine.fronts(&app.front)).await
}

async fn vm_open(State(app): State<App>, s: String) -> Result<Json<crate::door::Status>> {
    let ask = body(&s)?;
    blocking(move || app.engine.open_door(&ask)).await
}

async fn vm_preview(State(app): State<App>, s: String) -> Result<Json<Impact>> {
    let c: Change = body(&s)?;
    blocking(move || app.engine.preview_change(&c, &app.limits)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeBody {
    change: Change,
    #[serde(default)]
    accept_risk: bool,
    #[serde(default = "default_secs")]
    confirm_secs: u64,
}

async fn vm_change(State(app): State<App>, s: String) -> Result<Json<Applied>> {
    let b: ChangeBody = body(&s)?;
    blocking(move || app.engine.change(&b.change, &app.limits, b.accept_risk, b.confirm_secs, &*app.guard)).await
}

async fn vm_talks(State(app): State<App>) -> Result<Json<crate::talks::Talks>> {
    blocking(move || app.engine.talks()).await
}

async fn vm_seen_where(State(app): State<App>) -> Result<Json<Vec<String>>> {
    blocking(move || app.engine.seen_where()).await
}

async fn vm_turn_seen(State(app): State<App>, s: String) -> Result<Json<Vec<String>>> {
    let t = body(&s)?;
    blocking(move || app.engine.turn_seen(&t)).await
}

async fn vm_seen(State(app): State<App>, s: String) -> Result<Json<crate::seen::Seen>> {
    let a = body(&s)?;
    blocking(move || app.engine.seen(&a)).await
}

async fn vm_forget_seen(State(app): State<App>, s: String) -> Result<Json<Vec<String>>> {
    let a = body(&s)?;
    blocking(move || app.engine.forget_seen(&a)).await
}

async fn vm_draft(State(app): State<App>, s: String) -> Result<Json<crate::draft::View>> {
    let a = body(&s)?;
    blocking(move || app.engine.draft(&a)).await
}

async fn vm_write_draft(State(app): State<App>, s: String) -> Result<Json<crate::draft::View>> {
    let w = body(&s)?;
    blocking(move || app.engine.write_draft(&w)).await
}

async fn vm_past(State(app): State<App>) -> Result<Json<Vec<crate::draft::Past>>> {
    blocking(move || app.engine.past_rules()).await
}

async fn vm_follow(State(app): State<App>, s: String) -> Result<Json<crate::follow::Followed>> {
    let q: Query = body(&s)?;
    blocking(move || app.engine.follow(&q, &app.limits)).await
}

async fn vm_explain(State(app): State<App>, s: String) -> Result<Json<Explanation>> {
    let q: Query = body(&s)?;
    // Also a change that nobody has kept yet: it is what the filter does now.
    blocking(move || explain(&app.engine.settled()?.ok_or_else(|| Error::conflict("There are no networks yet"))?.desired, &q)).await
}
