//! Routes of the company account: signing in with it, linking it and its settings.

use crate::api::App;
use crate::audit::{Actor, Doing, Draft, Outcome, actions, note};
use crate::audit_api::{Arrival, End as Told, arrived, company};
use crate::auth::{Entered, Login, Second, WRONG_CODE, Witness};
use crate::error::{Error, Result};
use crate::passkeys::{Assertion, At};
use crate::oidc::{self, Answer, CALLBACK, Config, FLOW_SECS, Flow, Half, Purpose};
use crate::tasks::now;
use crate::tls::Secured;
use crate::api::needs_second;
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

    /// For the audit log.
    fn told(self) -> Told {
        Told::Failed(match self {
            End::Expired => "expired or begun in another browser",
            End::Refused => "refused by the provider",
            End::Busy => "too many attempts",
            End::Failed => "not accepted",
            End::NoAccess => "disabled or without a rule",
            End::Taken => "linked to another user",
            End::Code => return Told::NeedsCode,
        })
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
        arrived(&app.tasks.audit, addr.ip(), Arrival::default(), End::Expired.told()).await;
        return back(&format!("#/signin/{}", End::Expired.word()), vec![]);
    };
    let done = set_cookie(secure, "", 0);
    let (to, browser) = (flow.to.clone(), browser.to_string());
    // Apart from the connection, like with a password: whoever hangs up is recorded too.
    let auth = app.auth.clone();
    let all = tokio::spawn(async move {
        let mut a = Arrival { linking: if let Purpose::Link(me, _) = &flow.purpose { Some(me.user.clone()) } else { None }, ..Default::default() };
        let end = arrive(&app, addr.ip(), &flow, &answer, &browser, &mut a).await;
        let told = match &end {
            Ok(Some(_)) => Some(Told::In),
            // It already has its own.
            _ if a.recorded => None,
            Ok(None) => None,
            Err(e) => Some(e.told()),
        };
        if let Some(t) = told {
            arrived(&app.tasks.audit, addr.ip(), a, t).await;
        }
        end
    });
    match all.await.unwrap_or(Err(End::Failed)) {
        Ok(Some(token)) => back(&to, vec![secure.set_cookie(&token, auth.longest()), done]),
        Ok(None) => back("#/account", vec![done]),
        Err(End::Code) => back("#/signin/code", vec![]),
        Err(e) => back(&format!("#/signin/{}", e.word()), vec![done]),
    }
}

/// Returns the session, or nothing if it was only to link an account.
async fn arrive(app: &App, ip: IpAddr, flow: &Flow, answer: &Answer, browser: &str, seen: &mut Arrival) -> std::result::Result<Option<String>, End> {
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
    seen.who = Some(who.clone());
    let (audit, from) = (app.tasks.audit.clone(), Some(ip.to_canonical().to_string()));
    if let Purpose::Link(me, hash) = &flow.purpose {
        let (me, hash, user) = (me.clone(), hash.clone(), me.user.clone());
        let draft = company(Draft { from, ..Draft::new(actions::COMPANY_LINK, Actor::User { user: user.clone() }) }, &who);
        let entry = audit.begin(draft, true).await;
        if entry.seq.is_none() {
            return Err(End::Failed);
        }
        let linked = tokio::task::spawn_blocking(move || auth.link(&me, &hash, &who, revision)).await.unwrap_or_else(|e| Err(e.into()));
        let (outcome, why) = match &linked {
            Ok(true) => (Outcome::Ok, None),
            Ok(false) => (Outcome::Failed, Some("linked to another user")),
            Err(_) => (Outcome::Failed, Some("not accepted")),
        };
        entry.finish(outcome, None, None, why.map(|w| ("why".to_string(), w.into())).into_iter().collect()).await;
        seen.recorded = true;
        if !linked.map_err(failed)? {
            return Err(End::Taken);
        }
        Doing::told().run(async { app.tasks.spawn("link own user to a company account", None, &user, async { Ok(()) }) }).await;
        return Ok(None);
    }
    let log = Witness { audit, from };
    match tokio::task::spawn_blocking(move || auth.enter(&proven, &Second::default(), revision, &log)).await.map_err(|e| failed(e.into()))?.map_err(failed)? {
        Entered::Ok(token, name, created) => {
            if created {
                Doing::told().run(async { app.tasks.spawn(&format!("create user {name} from the company account"), None, "oxhive", async { Ok(()) }) }).await;
            }
            seen.user = Some(name);
            Ok(Some(token))
        }
        Entered::NeedsCode(name, _) => {
            seen.user = Some(name.clone());
            app.auth.oidc.wait_for_code(browser, Half { name, who, to: flow.to.clone(), revision, until: now() + CODE_SECS });
            Err(End::Code)
        }
        Entered::NoAccess(name) => {
            seen.user = name;
            Err(End::NoAccess)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Code {
    #[serde(default)]
    code: String,
    #[serde(default)]
    passkey: Option<Assertion>,
}

/// The second factor of this server, for those who already came back from the provider. Without
/// any it says what there is to choose from.
async fn code(State(app): State<App>, ConnectInfo(addr): Address, secure: Secured, At(at): At, headers: HeaderMap, Json(b): Json<Code>) -> Result<Response> {
    let browser = browser(&headers, secure).unwrap_or_default().to_string();
    let Some(half) = app.auth.oidc.half(&browser) else {
        arrived(&app.tasks.audit, addr.ip(), Arrival::default(), End::Expired.told()).await;
        return Err(Error { status: StatusCode::UNAUTHORIZED, message: "The time to enter the code ran out: sign in again".into() });
    };
    let (auth, to, audit) = (app.auth.clone(), half.to.clone(), app.tasks.audit.clone());
    let all = tokio::spawn(async move {
        let a = Arrival { user: Some(half.name.clone()), who: Some(half.who.clone()), second_factor: true, ..Default::default() };
        let done = tokio::task::spawn_blocking(move || auth.enter_with_code(&half.name, &half.who, &Second { code: b.code, passkey: b.passkey, at, browser: None }, half.revision)).await?;
        let (a, end) = match &done {
            Ok(Login::Ok(_)) => (a, Told::In),
            // Nothing was tried yet.
            Ok(Login::NeedsCode(_)) => return done,
            Err(e) if e.status == StatusCode::TOO_MANY_REQUESTS => (a, End::Busy.told()),
            Err(e) if e.message != WRONG_CODE => (a, End::Failed.told()),
            _ => (a, Told::Failed("wrong code")),
        };
        arrived(&audit, addr.ip(), a, end).await;
        done
    });
    let token = match all.await?? {
        Login::Ok(token) => token,
        Login::NeedsCode(passkey) => return Ok(needs_second(passkey)),
    };
    app.auth.oidc.end_half(&browser);
    let cookies = [secure.set_cookie(&token, app.auth.longest()), set_cookie(secure, "", 0)].map(|c| (header::SET_COOKIE, c));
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
    for (k, v) in [("issuer", json!(new.issuer)), ("address_of_oxhive", json!(new.address)), ("rules", json!(new.rules.len())), ("own_authority", json!(!new.ca.is_empty()))] {
        note(k, v);
    }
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
