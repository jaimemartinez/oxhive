//! Routes of the company account: signing in with it, linking it and its settings.

use crate::api::App;
use crate::auth::{Entered, Login, SESSION_SECS};
use crate::error::{Error, Result};
use crate::oidc::{self, Answer, CALLBACK, Config, FLOW_SECS, Flow, Half, Purpose};
use crate::tasks::now;
use crate::tls::Secured;
use crate::users_api::{Address, change, check_vms, me};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::IpAddr;

/// To type the code of the second factor.
const CODE_SECS: u64 = 300;

/// Open to anybody, like the one of the passwords.
pub fn open() -> Router<App> {
    Router::new()
        .route("/login/company", get(async |State(a): State<App>| Json(a.auth.oidc.public())).post(begin))
        .route("/login/company/code", post(code))
        .route(CALLBACK.strip_prefix("/api").expect("it is under /api"), get(callback))
}

fn cookie_name(secure: Secured) -> &'static str {
    if secure.0 { "__Host-oxhive_signin" } else { "oxhive_signin" }
}

/// Lax, because it has to come back from another site. The one of the session does not.
fn set_cookie(secure: Secured, value: &str, secs: u64) -> String {
    format!("{}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={secs}{}", cookie_name(secure), if secure.0 { "; Secure" } else { "" })
}

fn browser(h: &HeaderMap, secure: Secured) -> Option<&str> {
    let all = h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
    all.into_iter().find_map(|c| c.trim().strip_prefix(cookie_name(secure))?.strip_prefix('='))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    #[serde(default)]
    to: String,
}

async fn leave(app: &App, ip: IpAddr, secure: Secured, purpose: Purpose, to: &str) -> Result<Response> {
    let (url, browser) = app.auth.oidc.begin(ip, purpose, to).await?;
    Ok(([(header::SET_COOKIE, set_cookie(secure, &browser, FLOW_SECS))], Json(json!({ "url": url }))).into_response())
}

async fn begin(State(app): State<App>, ConnectInfo(addr): Address, secure: Secured, Json(b): Json<Start>) -> Result<Response> {
    leave(&app, addr.ip(), secure, Purpose::Enter, &b.to).await
}

/// How it ended, for the page: one of these words, never a text that came from outside.
#[derive(Clone, Copy)]
enum End {
    Expired,
    Refused,
    Busy,
    Failed,
    NoAccess,
    Taken,
    Code,
}

impl End {
    fn word(self) -> &'static str {
        match self {
            End::Expired => "expired",
            End::Refused => "refused",
            End::Busy => "busy",
            End::Failed => "failed",
            End::NoAccess => "noaccess",
            End::Taken => "taken",
            End::Code => "code",
        }
    }
}

/// Always to this same interface.
fn back(page: &str, cookies: Vec<String>) -> Response {
    let cookies = cookies.into_iter().map(|c| (header::SET_COOKIE, c));
    (StatusCode::SEE_OTHER, [(header::LOCATION, format!("/{page}"))], AppendHeaders(cookies.collect::<Vec<_>>())).into_response()
}

async fn callback(State(app): State<App>, ConnectInfo(addr): Address, secure: Secured, headers: HeaderMap, q: std::result::Result<Query<Answer>, QueryRejection>) -> Response {
    let browser = browser(&headers, secure).unwrap_or_default();
    let answer = q.map(|q| q.0).unwrap_or_default();
    // Without a flow of ours nothing is asked of the provider, nor is anything of this browser touched.
    let Some(flow) = app.auth.oidc.take(&answer.state, browser) else {
        return back(&format!("#/signin/{}", End::Expired.word()), vec![]);
    };
    let done = set_cookie(secure, "", 0);
    match arrive(&app, addr.ip(), &flow, &answer, browser).await {
        Ok(Some(token)) => back(&flow.to, vec![secure.set_cookie(&token, SESSION_SECS), done]),
        Ok(None) => back("#/account", vec![done]),
        Err(End::Code) => back("#/signin/code", vec![]),
        Err(e) => back(&format!("#/signin/{}", e.word()), vec![done]),
    }
}

/// Returns the session, or nothing if it was only to link an account.
async fn arrive(app: &App, ip: IpAddr, flow: &Flow, answer: &Answer, browser: &str) -> std::result::Result<Option<String>, End> {
    let failed = |e: Error| {
        app.auth.oidc.note(&anyhow::anyhow!(e.message));
        End::Failed
    };
    app.auth.count_attempt(ip).map_err(|_| End::Busy)?;
    let proven = app.auth.oidc.prove(flow, answer).await.map_err(|e| {
        app.auth.oidc.note(&e);
        if answer.error.is_some() { End::Refused } else { End::Failed }
    })?;
    app.auth.attempt_succeeded(ip);
    let (auth, revision, who) = (app.auth.clone(), flow.revision, proven.who.clone());
    if let Purpose::Link(me, hash) = &flow.purpose {
        let (me, hash, user) = (me.clone(), hash.clone(), me.user.clone());
        let linked = tokio::task::spawn_blocking(move || auth.link(&me, &hash, &who, revision)).await.map_err(|e| failed(e.into()))?.map_err(failed)?;
        if !linked {
            return Err(End::Taken);
        }
        app.tasks.spawn("link own user to a company account", None, &user, async { Ok(()) });
        return Ok(None);
    }
    match tokio::task::spawn_blocking(move || auth.enter(&proven, revision)).await.map_err(|e| failed(e.into()))?.map_err(failed)? {
        Entered::Ok(token, created) => {
            if let Some(name) = created {
                app.tasks.spawn(&format!("create user {name} from the company account"), None, "oxhive", async { Ok(()) });
            }
            Ok(Some(token))
        }
        Entered::NeedsCode(name) => {
            app.auth.oidc.wait_for_code(browser, Half { name, who, to: flow.to.clone(), revision, until: now() + CODE_SECS });
            Err(End::Code)
        }
        Entered::NoAccess => Err(End::NoAccess),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Code {
    code: String,
}

/// The second factor of this server, for those who already came back from the provider.
async fn code(State(app): State<App>, secure: Secured, headers: HeaderMap, Json(b): Json<Code>) -> Result<Response> {
    let browser = browser(&headers, secure).unwrap_or_default().to_string();
    let half = app.auth.oidc.half(&browser);
    let half = half.ok_or_else(|| Error { status: StatusCode::UNAUTHORIZED, message: "The time to enter the code ran out: sign in again".into() })?;
    let (auth, to) = (app.auth.clone(), half.to.clone());
    let done = tokio::task::spawn_blocking(move || auth.enter_with_code(&half.name, &half.who, &b.code, half.revision)).await??;
    let Login::Ok(token) = done else {
        return Err(Error { status: StatusCode::UNAUTHORIZED, message: "Enter the code from your authenticator".into() });
    };
    app.auth.oidc.end_half(&browser);
    let cookies = [secure.set_cookie(&token, SESSION_SECS), set_cookie(secure, "", 0)].map(|c| (header::SET_COOKIE, c));
    Ok((AppendHeaders(cookies), Json(json!({ "to": to }))).into_response())
}

// ---- My account ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Password {
    password: String,
}

pub async fn link(State(app): State<App>, ConnectInfo(addr): Address, secure: Secured, Json(b): Json<Password>) -> Result<Response> {
    let (auth, me) = (app.auth.clone(), me());
    let who = me.clone();
    let hash = tokio::task::spawn_blocking(move || auth.begin_link(addr.ip(), &who, &b.password)).await??;
    leave(&app, addr.ip(), secure, Purpose::Link(me, hash), "").await
}

pub async fn unlink(State(app): State<App>, ConnectInfo(addr): Address, Json(b): Json<Password>) -> Result<StatusCode> {
    change(&app, move |auth, me| Ok(("unlink own user from the company account".into(), auth.unlink_own(addr.ip(), me, &b.password)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Administration ----

pub async fn unlink_user(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    change(&app, move |auth, _| Ok((format!("unlink user {name} from the company account"), auth.unlink(&name, None)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn view(State(app): State<App>) -> Result<Json<Value>> {
    Ok(Json(app.auth.oidc.view()?))
}

fn complete(app: &App, new: Config) -> Result<Config> {
    let new = app.auth.oidc.complete(new)?;
    new.rules.iter().try_for_each(|r| check_vms(app, &me().access, &r.access))?;
    Ok(new)
}

pub async fn save(State(app): State<App>, Json(new): Json<Config>) -> Result<StatusCode> {
    let new = complete(&app, new)?;
    change(&app, move |auth, me| Ok(("change the settings of the company account".into(), auth.set_company(Some(new), me)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(State(app): State<App>) -> Result<StatusCode> {
    change(&app, move |auth, me| Ok(("remove the settings of the company account".into(), auth.set_company(None, me)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Of what is on the form, before saving it.
pub async fn check(State(app): State<App>, Json(new): Json<Config>) -> Result<Json<Vec<Value>>> {
    Ok(Json(oidc::check(&complete(&app, new)?).await))
}
