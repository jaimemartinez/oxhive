//! Routes of the passkeys: getting in with one alone, and those of one's own account.

use crate::api::App;
use crate::audit::note;
use crate::audit_api::with_passkey;
use crate::error::Result;
use crate::passkeys::{Assertion, At, NewPasskey};
use crate::tls::Secured;
use crate::users_api::{Address, Proof, change, me};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, State},
    http::{StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};

/// Open to anybody, like the one of the passwords.
pub fn open() -> Router<App> {
    Router::new().route("/login/passkey", post(async |State(a): State<App>, At(at): At| a.auth.begin_passkey(at.as_ref()).map(Json)).put(enter))
}

async fn enter(State(app): State<App>, ConnectInfo(addr): Address, secure: Secured, At(at): At, Json(b): Json<Assertion>) -> Result<Response> {
    // Apart from the connection, like with a password: whoever hangs up is recorded too.
    let known = app.auth.clone();
    let all = tokio::spawn(async move {
        let auth = app.auth.clone();
        let done = tokio::task::spawn_blocking(move || auth.enter_with_passkey(addr.ip(), &b, at.as_ref())).await?;
        with_passkey(&app, addr.ip(), &done).await;
        done
    });
    let (token, user) = all.await??;
    let cookies = std::iter::once(secure.set_cookie(&token, known.longest())).chain(known.know_browser(&user, false, secure));
    Ok((AppendHeaders(cookies.map(|c| (header::SET_COOKIE, c)).collect::<Vec<_>>()), Json(json!({ "user": user }))).into_response())
}

pub async fn list(State(app): State<App>, At(at): At) -> Json<Value> {
    Json(app.auth.passkeys(&me(), at.as_ref()))
}

pub async fn begin_proof(State(app): State<App>, At(at): At) -> Result<Json<Value>> {
    Ok(Json(app.auth.begin_proof(&me(), at.as_ref())?))
}

pub async fn require(State(app): State<App>, ConnectInfo(addr): Address, At(at): At, Json(b): Json<Proof>) -> Result<Json<Value>> {
    let (password, second) = b.split(at);
    let codes = change(&app, move |auth, me| Ok(("make own passkeys the second factor".into(), auth.require_passkeys(addr.ip(), me, &password, &second)?))).await?;
    Ok(Json(json!({ "recovery": codes })))
}

pub async fn begin(State(app): State<App>, ConnectInfo(addr): Address, At(at): At, Json(b): Json<Proof>) -> Result<Json<Value>> {
    let (auth, me, (password, second)) = (app.auth.clone(), me(), b.split(at));
    Ok(Json(tokio::task::spawn_blocking(move || auth.begin_add_passkey(addr.ip(), &me, &password, &second)).await??))
}

pub async fn add(State(app): State<App>, At(at): At, Json(b): Json<NewPasskey>) -> Result<StatusCode> {
    change(&app, move |auth, me| Ok(("add a passkey".into(), auth.add_passkey(me, b, at.as_ref())?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(State(app): State<App>, ConnectInfo(addr): Address, Path(id): Path<String>, Json(b): Json<Proof>) -> Result<StatusCode> {
    let all = app.auth.passkeys(&me(), None);
    if let Some(k) = all["items"].as_array().into_iter().flatten().find(|k| k["id"] == id) {
        note("name", k["name"].clone());
    }
    let (password, _) = b.split(None);
    change(&app, move |auth, me| Ok(("remove a passkey".into(), auth.remove_passkey(addr.ip(), me, &password, &id)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}
